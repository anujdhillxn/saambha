//! Opening the history (HIST-1, HIST-2): the database as it is, or a new one, or one imported once
//! from the legacy JSON lines, verified before it's kept and the legacy file archived after. And
//! exporting it back as JSON lines (HIST-3).

use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{DirBuilder, File, OpenOptions};
use std::hash::Hasher;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params};

use super::{ChatHistory, Entry, Tuning, connect, each, refused, write_line};

const SCHEMA: &str = include_str!("schema.sql");
const VERSION: i64 = 1;
/// The oldest SQLite with the schema's STRICT tables (and RETURNING).
const OLDEST_SQLITE: i32 = 3_037_000;
const PRIVATE: u32 = 0o600;

/// The history in [database], made if there's none: from the legacy history at [legacy] if there's one
/// (which is then archived beside it), else empty. Waits for any other start on it to finish first.
/// What can't be opened as it should be is an error saying why, and nothing is replaced or combined.
pub fn open(legacy: &Path, database: &Path, tuning: &Tuning, clock: impl Fn() -> f64 + Send + Sync + 'static) -> Result<ChatHistory, String> {
    if rusqlite::version_number() < OLDEST_SQLITE {
        return Err(format!("The chat history needs SQLite 3.37 or later, and this is {}", rusqlite::version()));
    }
    let dir = database.parent().ok_or_else(|| format!("The chat history's database {} has no folder", database.display()))?;
    DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("Can't make the chat history's folder {}: {e}", dir.display()))?;
    let _lock = lock(&suffixed(database, ".lock"))?;
    let archive = suffixed(legacy, ".pre-sqlite");
    if !database.exists() && archive.exists() {
        return Err(format!("The chat history's database {} is missing, but {} says it was moved there: restore the database, \
                            or move the archive back to {} to import it again", database.display(), archive.display(), legacy.display()));
    }
    let failed = |e: rusqlite::Error| format!("Can't open the chat history's database {}: {e}", database.display());
    let mut db = connect(database, tuning, OpenFlags::default()).map_err(failed)?;
    std::fs::set_permissions(database, std::fs::Permissions::from_mode(PRIVATE)).map_err(|e| format!("Can't keep {} private: {e}", database.display()))?;
    match version(&db).map_err(failed)? {
        0 if legacy.exists() => {
            let imported = import(&mut db, legacy)
                .map_err(|why| format!("Can't import the chat history from {}: {why}. It's left as it was, to import once that's fixed", legacy.display()))?;
            drop(db);
            db = connect(database, tuning, OpenFlags::default()).map_err(failed)?;
            check(&db, database)?;
            let (version, kept) = version(&db).and_then(|version| Ok((version, count(&db)?))).map_err(failed)?;
            if (version, kept) != (VERSION, imported) {
                return Err(format!("The chat history imported into {} doesn't read back as it was kept: {} is left as it was", database.display(), legacy.display()));
            }
            archive_legacy(legacy, &archive)?;
        }
        0 => {
            let tx = empty(&mut db).map_err(failed)?;
            tx.pragma_update(None, "user_version", VERSION).and_then(|()| tx.commit()).map_err(failed)?;
        }
        VERSION => {
            check(&db, database)?;
            if legacy.exists() && same_file(legacy, &archive) {
                // archived by linking it, then stopped before it was unlinked
                remove(legacy)?;
            } else if legacy.exists() {
                settle(&db, legacy, &archive)?;
            }
        }
        other => return Err(format!("The chat history's database {} is version {other}, which this Saambha can't read", database.display())),
    }
    Ok(ChatHistory { db: Mutex::new(db), clock: Box::new(clock) })
}

/// Writes the history in [database] to [out] as legacy JSON lines, oldest first, changing nothing.
pub fn export(database: &Path, tuning: &Tuning, out: &mut dyn Write) -> Result<(), String> {
    if !database.exists() {
        return Err(format!("There's no chat history at {}: Saambha makes it when it first starts", database.display()));
    }
    let failed = |e: rusqlite::Error| format!("Can't read the chat history's database {}: {e}", database.display());
    let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(failed)?;
    db.busy_timeout(tuning.busy).map_err(failed)?;
    match version(&db).map_err(failed)? {
        VERSION => check(&db, database)?,
        other => return Err(format!("The chat history's database {} is version {other}, which this Saambha can't read", database.display())),
    }
    each(&db, |entry| write_line(out, &entry).map_err(|e| format!("Can't write the chat history out: {e}")))
}

/// Holds the file at [path] locked till it's dropped, once no one else holds it.
fn lock(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).mode(PRIVATE).open(path)
        .map_err(|e| format!("Can't lock the chat history with {}: {e}", path.display()))?;
    // SAFETY: the file's descriptor is open while it's locked.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(format!("Can't lock the chat history with {}: {}", path.display(), std::io::Error::last_os_error()));
    }
    Ok(file)
}

/// [path] with [suffix] after its file name.
fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn version(db: &Connection) -> rusqlite::Result<i64> {
    db.pragma_query_value(None, "user_version", |row| row.get(0))
}

/// How many exchanges [db] holds.
fn count(db: &Connection) -> rusqlite::Result<usize> {
    db.query_row("SELECT count(*) FROM exchanges", [], |row| row.get(0))
}

/// The tables in [db].
fn tables(db: &Connection) -> rusqlite::Result<Vec<String>> {
    db.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?
        .query_map([], |row| row.get(0))?.collect()
}

/// That [db] (at [path]) holds the history's tables and nothing else.
fn check(db: &Connection, path: &Path) -> Result<(), String> {
    let tables = tables(db).map_err(|e| format!("Can't read the chat history's database {}: {e}", path.display()))?;
    if tables != ["conversations", "exchanges"] {
        return Err(format!("The chat history's database {} has tables Saambha doesn't know: {}", path.display(), tables.join(", ")));
    }
    Ok(())
}

/// Starts the history's tables in [db], which has none yet (as one made, or left by an import that
/// stopped half way, has): uncommitted.
fn empty(db: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if version(&tx)? != 0 || !tables(&tx)?.is_empty() {
        return Err(refused("the database isn't new, but has no version"));
    }
    tx.execute_batch(SCHEMA)?;
    Ok(tx)
}

/// Imports every exchange of [legacy] into [db], in the file's order, and keeps them only once they
/// read back as they were and the file hasn't changed meanwhile: how many there were.
fn import(db: &mut Connection, legacy: &Path) -> Result<usize, String> {
    let before = stamp(legacy)?;
    let tx = empty(db).map_err(|e| e.to_string())?;
    let mut lines = Lines::open(legacy)?;
    let mut imported = 0;
    for line in lines.by_ref() {
        let (n, entry) = line?;
        insert(&tx, &entry, n)?;
        imported += 1;
    }
    let read = lines.digest();
    tx.execute("UPDATE conversations SET first_answered = (SELECT reply <> '' OR details <> '' FROM exchanges \
                WHERE conversation_id = conversations.id ORDER BY id LIMIT 1)", []).map_err(|e| e.to_string())?;
    let verified = verify(&tx, legacy)?;
    if verified != read || stamp(legacy)? != before {
        return Err("it changed while it was imported".into());
    }
    tx.pragma_update(None, "user_version", VERSION).and_then(|()| tx.commit()).map_err(|e| e.to_string())?;
    Ok(imported)
}

/// A file's size, when it was last changed and which file it is.
type Stamp = (u64, SystemTime, u64, u64);

fn stamp(path: &Path) -> Result<Stamp, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    Ok((meta.len(), meta.modified().map_err(|e| e.to_string())?, meta.dev(), meta.ino()))
}

/// The exchanges in a legacy history file, read a line at a time, each with its line's number, and a
/// digest of what was read, to tell whether it's read the same again. A line that can't be read
/// without losing what's on it is an error saying which, though not what's on it, which is private. A
/// crash mid-write can leave a line padded with NUL bytes, ahead of the entry.
struct Lines {
    reader: BufReader<File>,
    line: Vec<u8>,
    n: usize,
    digest: std::hash::DefaultHasher,
}

impl Lines {
    fn open(path: &Path) -> Result<Lines, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        Ok(Lines { reader: BufReader::new(file), line: Vec::new(), n: 0, digest: Default::default() })
    }

    /// The digest of what's been read so far.
    fn digest(&self) -> u64 {
        self.digest.finish()
    }
}

impl Iterator for Lines {
    type Item = Result<(usize, Entry), String>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            self.line.clear();
            match self.reader.read_until(b'\n', &mut self.line) {
                Ok(0) => return None,
                Ok(_) => {}
                Err(e) => return Some(Err(format!("it can't be read past line {}: {e}", self.n))),
            }
            self.n += 1;
            self.digest.write(&self.line);
            let n = self.n;
            let Ok(line) = std::str::from_utf8(&self.line) else { return Some(Err(format!("line {n} isn't UTF-8 text"))) };
            // as str::lines() ends a line, then the padding a crash leaves at either end
            let line = line.strip_suffix('\n').unwrap_or(line);
            let line = line.strip_suffix('\r').unwrap_or(line).trim_matches('\0');
            if line.trim().is_empty() {
                continue;
            }
            return Some(serde_json::from_str(line).map(|entry| (n, entry))
                .map_err(|e| format!("line {n} isn't an exchange Saambha can read ({:?} error at column {})", e.classify(), e.column())));
        }
    }
}

/// Keeps [entry], from the legacy history's line [n].
fn insert(tx: &Transaction, entry: &Entry, n: usize) -> Result<(), String> {
    let inserted = (|| {
        let found: Option<i64> = tx.query_row("SELECT id FROM conversations WHERE session = ?1", [&entry.session], |row| row.get(0)).optional()?;
        let id = match found {
            Some(_) if !entry.title.is_empty() => return Ok(Err(format!("line {n} has a title, but doesn't start its conversation"))),
            Some(id) => {
                tx.execute("UPDATE conversations SET last_at = ?1 WHERE id = ?2", params![entry.time, id])?;
                id
            }
            None => tx.query_row("INSERT INTO conversations(session, title, first_at, last_at) VALUES (?1, ?2, ?3, ?3) RETURNING id",
                                 params![entry.session, entry.title, entry.time], |row| row.get(0))?,
        };
        tx.execute(
            "INSERT INTO exchanges(conversation_id, asked_at, automatic, said, reply, details, next_command, steps_json, usage_json, origin) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![id, entry.time, entry.automatic, entry.said, entry.reply, entry.details, entry.next,
                    serde_json::to_string(&entry.steps).expect("steps as JSON"),
                    entry.usage.as_ref().map(|usage| serde_json::to_string(usage).expect("usage as JSON")), entry.origin])?;
        Ok(Ok(()))
    })();
    inserted.map_err(|e: rusqlite::Error| format!("line {n} can't be kept: {e}"))?
}

/// That [db] holds what the legacy history [legacy] does, its summaries agree and it's intact: the
/// digest of the history as it was read.
fn verify(db: &Connection, legacy: &Path) -> Result<u64, String> {
    let mut expected: HashMap<String, (f64, f64, bool, String, i64)> = HashMap::new();
    let digest = same(db, legacy, |entry| {
        let answered = !entry.reply.is_empty() || !entry.details.is_empty();
        let summary = expected.entry(entry.session.clone()).or_insert((entry.time, entry.time, answered, entry.title.clone(), 0));
        (summary.1, summary.4) = (entry.time, summary.4 + 1);
    })?;
    let failed = |e: rusqlite::Error| e.to_string();
    let mut query = db.prepare("SELECT session, first_at, last_at, first_answered, title, (SELECT count(*) FROM exchanges WHERE conversation_id = c.id) \
                                FROM conversations c").map_err(failed)?;
    let kept: HashMap<String, (f64, f64, bool, String, i64)> = query
        .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))))
        .and_then(Iterator::collect).map_err(failed)?;
    if kept != expected {
        return Err("its conversations don't read back as they were".into());
    }
    let integrity: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0)).map_err(failed)?;
    let dangling = db.prepare("PRAGMA foreign_key_check").and_then(|mut query| query.exists([])).map_err(failed)?;
    if integrity != "ok" || dangling {
        return Err(format!("the database isn't intact ({integrity})"));
    }
    Ok(digest)
}

/// That [db]'s exchanges read back, in order, as the legacy history [legacy] has them, each handed to
/// [seen]: the digest of the history as it was read.
fn same(db: &Connection, legacy: &Path, mut seen: impl FnMut(&Entry)) -> Result<u64, String> {
    let mut expected = Lines::open(legacy)?;
    each(db, |kept| {
        let (n, entry) = expected.next().ok_or("there are more exchanges than it had")??;
        if (Entry { id: 0, ..kept }) != entry {
            return Err(format!("the exchange on line {n} doesn't read back as it was"));
        }
        seen(&entry);
        Ok(())
    })?;
    match expected.next() {
        Some(_) => Err("there are fewer exchanges than it had".into()),
        None => Ok(expected.digest()),
    }
}

/// The database [db] is in use, and the legacy history [legacy] is there too: an import that stopped
/// before archiving it, which is archived now if the two agree. Otherwise either could have what the
/// other hasn't, so both are kept for the user to reconcile.
fn settle(db: &Connection, legacy: &Path, archive: &Path) -> Result<(), String> {
    let conflict = |why: &str| format!("Both {} and the chat history's database are there, and {why}: Saambha won't pick one or combine them. \
                                        Keep the one you want (`saambha history-export` writes the database's out) and move the other away",
                                       legacy.display());
    if archive.exists() {
        return Err(conflict(&format!("{} was imported before (an older Saambha wrote it since?)", archive.display())));
    }
    same(db, legacy, |_| ()).map_err(|why| conflict(&format!("they differ: {why}")))?;
    archive_legacy(legacy, archive)
}

/// Moves the imported [legacy] history to [archive] at once, never over another, for good once done.
/// Where the file system can't, it's linked there and then unlinked: a start that finds both the same
/// file finishes it.
fn archive_legacy(legacy: &Path, archive: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("Can't archive {} as {}: {e}", legacy.display(), archive.display());
    let path = |path: &Path| CString::new(path.as_os_str().as_bytes()).map_err(|e| failed(e.into()));
    let (from, to) = (path(legacy)?, path(archive)?);
    // SAFETY: both paths are NUL-terminated strings that outlive the call.
    if unsafe { libc::renameat2(libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_NOREPLACE) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINVAL) {
            return Err(failed(error));
        }
        std::fs::hard_link(legacy, archive).map_err(failed)?;
        std::fs::remove_file(legacy).map_err(failed)?;
    }
    std::fs::set_permissions(archive, std::fs::Permissions::from_mode(PRIVATE)).map_err(failed)?;
    sync_folder(archive).map_err(failed)
}

/// Whether [a] and [b] are the same file.
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// Unlinks [path], for good.
fn remove(path: &Path) -> Result<(), String> {
    std::fs::remove_file(path).and_then(|()| sync_folder(path)).map_err(|e| format!("Can't remove {}: {e}", path.display()))
}

/// Keeps what's changed in the folder [path] is in on disk.
fn sync_folder(path: &Path) -> std::io::Result<()> {
    File::open(path.parent().unwrap_or(Path::new("."))).and_then(|dir| dir.sync_all())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: &str = concat!(
        r#"{"time":1.5,"said":"play music","reply":"Playing","session":"a","title":"Music","steps":["skill spotify"],"usage":{"cost_usd":0.01,"seconds":2.0,"turns":1,"input_tokens":3,"output_tokens":4,"cache_read_tokens":5,"cache_write_tokens":6}}"#, "\n",
        r#"{"time":1.5,"said":"Run jobs","details":"{\"type\":\"text\",\"text\":\"Two\"}","session":"t","automatic":true,"next":"more"}"#, "\n",
        "\0\0", r#"{"time":2.0,"said":"louder","session":"a"}"#, "\n",
        r#"{"time":1.0,"said":"play music","reply":"Playing","session":"b","origin":"a","title":"Music"}"#, "\n",
    );

    struct Profile {
        dir: tempfile::TempDir,
    }

    impl Profile {
        fn new(legacy: Option<&str>) -> Profile {
            let profile = Profile { dir: tempfile::tempdir().unwrap() };
            if let Some(text) = legacy {
                std::fs::write(profile.legacy(), text).unwrap();
            }
            profile
        }

        fn legacy(&self) -> PathBuf {
            self.dir.path().join("history.jsonl")
        }

        fn archive(&self) -> PathBuf {
            self.dir.path().join("history.jsonl.pre-sqlite")
        }

        fn database(&self) -> PathBuf {
            self.dir.path().join("history.sqlite3")
        }

        fn open(&self) -> Result<ChatHistory, String> {
            open(&self.legacy(), &self.database(), &tuning(), || 10.0)
        }

        fn export(&self) -> Result<String, String> {
            let mut out = Vec::new();
            export(&self.database(), &tuning(), &mut out)?;
            Ok(String::from_utf8(out).unwrap())
        }
    }

    fn tuning() -> Tuning {
        Tuning { busy: std::time::Duration::from_secs(5), cache_kib: 64 }
    }

    /// [text]'s lines, as what they hold.
    fn values(text: &str) -> Vec<serde_json::Value> {
        text.lines().map(|line| serde_json::from_str(line.trim_matches('\0')).unwrap()).collect()
    }

    // HIST-1, HIST-3
    #[test]
    fn a_legacy_history_is_imported_once_archived_as_it_was_and_exported_back() {
        let profile = Profile::new(Some(LINES));

        let history = profile.open().unwrap();

        assert!(!profile.legacy().exists());
        assert_eq!(std::fs::read_to_string(profile.archive()).unwrap(), LINES);
        assert_eq!(values(&profile.export().unwrap()), values(LINES));
        let id = history.asked("later", false, "a");
        drop(history);

        let history = profile.open().unwrap();
        assert_eq!(history.entries().len(), 5);
        assert_eq!(history.entries()[4].id, id);
        assert_eq!(std::fs::metadata(profile.database()).unwrap().permissions().mode() & 0o777, 0o600);
    }

    // HIST-3
    #[test]
    fn an_export_seeds_a_fresh_profile() {
        let profile = Profile::new(Some(LINES));
        profile.open().unwrap();
        let exported = profile.export().unwrap();

        let fresh = Profile::new(Some(&exported));
        fresh.open().unwrap();

        assert_eq!(fresh.export().unwrap(), exported);
    }

    // HIST-1
    #[test]
    fn a_fresh_profile_starts_empty() {
        let profile = Profile::new(None);

        assert!(profile.open().unwrap().summaries().is_empty());
        assert!(!profile.archive().exists());
        assert_eq!(profile.export().unwrap(), "");
    }

    // HIST-3
    #[test]
    fn without_a_database_theres_nothing_to_export() {
        let profile = Profile::new(Some(LINES));

        assert!(profile.export().unwrap_err().contains("no chat history"));
        assert!(!profile.database().exists());
    }

    // HIST-2
    #[test]
    fn a_line_that_cant_be_read_stops_the_import_by_its_number_alone() {
        let bad = format!("{LINES}{{\"time\": 3, \"said\": \"private words\n");
        let profile = Profile::new(Some(&bad));

        let why = profile.open().err().unwrap();

        assert!(why.contains("line 5"), "{why}");
        assert!(!why.contains("private"), "{why}");
        assert_eq!(std::fs::read_to_string(profile.legacy()).unwrap(), bad);
        assert!(!profile.archive().exists());

        std::fs::write(profile.legacy(), LINES).unwrap(); // corrected
        assert_eq!(profile.open().unwrap().entries().len(), 4);
    }

    // HIST-2
    #[test]
    fn what_the_database_cant_keep_stops_the_import() {
        for (bad, why) in [
            (r#"{"time":1,"session":"a","colour":"red"}"#, "line 1"),
            (r#"{"time":1,"session":"a","usage":{"cost_usd":0,"seconds":0,"turns":0,"input_tokens":0,"output_tokens":0,"cache_read_tokens":0,"cache_write_tokens":0,"reasoning_tokens":5}}"#, "line 1"),
            (r#"{"time":1,"session":"a"}
{"time":2,"session":"a","title":"Late"}"#, "line 2 has a title"),
        ] {
            let profile = Profile::new(Some(bad));
            let error = profile.open().err().unwrap();
            assert!(error.contains(why), "{error}");
            assert!(profile.legacy().exists());
        }
    }

    // HIST-1
    #[test]
    fn an_import_stopped_before_archiving_is_finished() {
        let profile = Profile::new(Some(LINES));
        profile.open().unwrap();
        std::fs::rename(profile.archive(), profile.legacy()).unwrap(); // as if it stopped before the archive

        assert_eq!(profile.open().unwrap().entries().len(), 4);
        assert!(!profile.legacy().exists() && profile.archive().exists());
    }

    // HIST-1
    #[test]
    fn an_archive_linked_but_not_yet_unlinked_is_finished() {
        let profile = Profile::new(Some(LINES));
        profile.open().unwrap();
        std::fs::hard_link(profile.archive(), profile.legacy()).unwrap(); // as if it stopped between the two

        assert_eq!(profile.open().unwrap().entries().len(), 4);
        assert!(!profile.legacy().exists());
        assert_eq!(std::fs::read_to_string(profile.archive()).unwrap(), LINES);
    }

    // HIST-1
    #[test]
    fn an_archive_is_never_written_over() {
        let profile = Profile::new(Some(LINES));
        std::fs::write(profile.archive(), "an older archive").unwrap();
        std::fs::remove_file(profile.legacy()).unwrap();
        std::fs::write(profile.legacy(), LINES).unwrap();

        assert!(archive_legacy(&profile.legacy(), &profile.archive()).is_err());
        assert_eq!(std::fs::read_to_string(profile.archive()).unwrap(), "an older archive");
        assert!(profile.legacy().exists());
    }

    // HIST-1
    #[test]
    fn a_line_padded_with_nul_at_either_end_is_imported_and_archived_as_it_was() {
        let exchange = r#"{"time":1.0,"said":"hi","session":"a"}"#;
        for padded in [format!("\0\0{exchange}\0\0\n"), format!("{exchange}\0\r\n"), format!("\0{exchange}\0")] {
            let profile = Profile::new(Some(&padded));

            assert_eq!(profile.open().unwrap().entries().len(), 1, "{padded:?}");
            assert_eq!(std::fs::read(profile.archive()).unwrap(), padded.as_bytes());
        }
    }

    // HIST-2
    #[test]
    fn a_nul_inside_a_line_isnt_read_past() {
        let profile = Profile::new(Some("{\"time\":1.0,\0\"said\":\"hi\",\"session\":\"a\"}\n"));

        assert!(profile.open().err().unwrap().contains("line 1"));
        assert!(profile.legacy().exists());
    }

    #[test]
    fn a_long_history_is_read_a_line_at_a_time_the_same_each_time() {
        let profile = Profile::new(Some(&LINES.repeat(500)));
        let read = |profile: &Profile| {
            let mut lines = Lines::open(&profile.legacy()).unwrap();
            let count = lines.by_ref().map(Result::unwrap).count();
            (count, lines.digest(), lines.line.capacity())
        };

        let (count, digest, buffer) = read(&profile);
        assert_eq!(count, 2000);
        assert!(buffer < 4096, "it holds a line at a time, not {buffer} bytes");
        assert_eq!(read(&profile).1, digest);
        std::fs::write(profile.legacy(), LINES.repeat(500).replace("louder", "softer")).unwrap();
        assert_ne!(read(&profile).1, digest);
    }

    // HIST-2
    #[test]
    fn a_legacy_history_beside_a_database_that_differs_is_a_conflict() {
        let profile = Profile::new(Some(LINES));
        profile.open().unwrap().asked("newer", false, "a");
        std::fs::copy(profile.archive(), profile.legacy()).unwrap(); // an older Saambha wrote it again

        let why = profile.open().err().unwrap();

        assert!(why.contains("won't pick"), "{why}");
        assert!(profile.legacy().exists());
        assert!(profile.export().unwrap().contains("newer"));
    }

    // HIST-2
    #[test]
    fn a_missing_database_with_an_archive_isnt_started_afresh() {
        let profile = Profile::new(Some(LINES));
        profile.open().unwrap();
        std::fs::remove_file(profile.database()).unwrap();

        assert!(profile.open().err().unwrap().contains("missing"));
        assert!(!profile.database().exists());
    }

    // HIST-2
    #[test]
    fn a_database_of_another_version_is_refused_and_left_as_it_is() {
        let profile = Profile::new(Some(LINES));
        profile.open().unwrap();
        Connection::open(profile.database()).unwrap().pragma_update(None, "user_version", 2).unwrap();
        let files = || (std::fs::read(profile.database()).unwrap(), std::fs::read(profile.archive()).unwrap());
        let before = files();

        assert!(profile.open().err().unwrap().contains("version 2"));
        assert!(profile.export().unwrap_err().contains("version 2"));
        assert!(files() == before, "the database or the archive changed");
        assert!(!profile.legacy().exists());
    }

    // HIST-1
    #[test]
    fn an_empty_database_left_by_an_interrupted_import_is_imported_into() {
        let profile = Profile::new(Some(LINES));
        Connection::open(profile.database()).unwrap();

        assert_eq!(profile.open().unwrap().entries().len(), 4);
    }

    // HIST-1
    #[test]
    fn starts_at_once_wait_for_each_other() {
        let profile = Profile::new(Some(LINES));

        std::thread::scope(|scope| {
            let opened: Vec<_> = (0..4).map(|_| scope.spawn(|| profile.open().map(|history| history.entries().len()))).collect();
            for opened in opened {
                assert_eq!(opened.join().unwrap(), Ok(4));
            }
        });
    }
}
