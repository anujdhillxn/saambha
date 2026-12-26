//! Saambha's SQLite database (HIST-1, HIST-2), with the chat history and the artifacts in it: opened as it
//! is, made if there's none, or brought up to the latest schema.

use std::ffi::OsString;
use std::fs::{DirBuilder, File};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

/// What each schema version adds to the one before, from version 1.
const SCHEMA: [&str; 3] = [include_str!("database/history.sql"), include_str!("database/artifacts.sql"), include_str!("database/artifact_data.sql")];
const VERSION: i64 = SCHEMA.len() as i64;
/// The oldest SQLite with the schema's STRICT tables (and RETURNING).
const OLDEST_SQLITE: i32 = 3_037_000;
/// The largest page a SQLite database can have, in bytes.
const LARGEST_PAGE: u64 = 65_536;
const LEGACY_NAME: &str = "history.sqlite3";

/// How the database is used.
#[derive(Clone, Debug)]
pub struct Tuning {
    /// How long a command waits for another holding the database.
    pub busy: Duration,
    /// How much of the database SQLite keeps in memory, in KiB.
    pub cache_kib: u64,
}

pub struct Database(Mutex<Connection>);

impl Database {
    /// The database at [path], made empty if there's none. One Saambha can't use is an error naming it,
    /// and is left as it was.
    pub fn open(path: &Path, tuning: &Tuning) -> Result<Database, String> {
        if rusqlite::version_number() < OLDEST_SQLITE {
            return Err(format!("Saambha's database needs SQLite 3.37 or later, and this is {}", rusqlite::version()));
        }
        let dir = path.parent().ok_or_else(|| format!("Saambha's database {} has no folder", path.display()))?;
        DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("Can't make the folder of Saambha's database {}: {e}", dir.display()))?;
        let failed = |e: rusqlite::Error| format!("Can't open Saambha's database {}: {e}", path.display());
        let unreadable = |version: i64| format!("Saambha's database {} is version {version}, which this Saambha can't read", path.display());
        create_if_missing(path, dir, tuning).map_err(|e| format!("Can't make Saambha's database {}: {e}", path.display()))?;
        // Checked before connect() sets the journal mode, which would write to a database Saambha can't use.
        match version_as_it_is(path).map_err(|e| format!("Can't read Saambha's database {}: {e}", path.display()))? {
            1..=VERSION => {}
            other => return Err(unreadable(other)),
        }
        let mut db = connect(path, tuning, OpenFlags::default()).map_err(failed)?;
        upgrade(&mut db).map_err(failed)?;
        match version(&db).map_err(failed)? {
            VERSION => Ok(Database(Mutex::new(db))),
            other => Err(unreadable(other)),
        }
    }

    pub fn read<T>(&self, query: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Option<T> {
        query(&self.0.lock().unwrap()).inspect_err(|e| log::error!("Can't read Saambha's database: {e}")).ok()
    }

    /// Makes [change] in one transaction, kept on disk once it returns: all of it, or on an error none.
    pub fn write<T>(&self, change: impl FnOnce(&Transaction) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        let mut db = self.0.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = change(&tx)?;
        tx.commit()?;
        Ok(changed)
    }
}

/// Moves the database at [path] there from its old name in the same folder, if only that's there.
pub fn move_legacy(path: &Path) -> Result<(), String> {
    let legacy = path.with_file_name(LEGACY_NAME);
    if path.exists() || !legacy.exists() {
        return Ok(());
    }
    // The database last: cut short, the next start moves it to the sidecars it needs.
    for suffix in ["-wal", "-shm", "-journal", ""] {
        let (from, to) = (with_suffix(&legacy, suffix), with_suffix(path, suffix));
        if from.exists() {
            std::fs::rename(&from, &to).map_err(|e| format!("Can't move {} to {}: {e}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

fn version(db: &Connection) -> rusqlite::Result<i64> {
    db.pragma_query_value(None, "user_version", |row| row.get(0))
}

/// The version of the database at [path], read without changing anything in its folder, and whatever another
/// start is doing to it meanwhile.
fn version_as_it_is(path: &Path) -> Result<i64, Box<dyn std::error::Error>> {
    let readonly = OpenFlags::SQLITE_OPEN_READ_ONLY;
    // Opened rather than looked for first: open, it can be read even once another program removes it.
    match File::open(with_suffix(path, "-wal")) {
        Ok(mut wal) => {
            // SQLite reads a WAL only with a -shm beside it, which it makes or changes: a copy's, then.
            let dir = tempfile::tempdir()?;
            let copy = dir.path().join("database");
            // The WAL first: what's no longer in it is in the database by then.
            std::io::copy(&mut wal, &mut File::create(with_suffix(&copy, "-wal"))?)?;
            std::io::copy(&mut File::open(path)?.take(LARGEST_PAGE), &mut File::create(&copy)?)?;
            first_page_version(&Connection::open_with_flags(copy, readonly)?)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // Immutable, or reading a database in WAL mode would leave a -wal and a -shm beside it.
            let mut uri = reqwest::Url::from_file_path(std::path::absolute(path)?).map_err(|()| "it has no absolute path")?;
            uri.set_query(Some("immutable=1"));
            first_page_version(&Connection::open_with_flags(uri.as_str(), readonly | OpenFlags::SQLITE_OPEN_URI)?)
        }
        Err(e) => Err(e.into()),
    }
}

/// The version in [db]'s first page, even if the file is shorter than that page says, as it is in a copy of
/// only that page, or while another start's change is being written.
fn first_page_version(db: &Connection) -> Result<i64, Box<dyn std::error::Error>> {
    db.pragma_update(None, "writable_schema", true)?;
    Ok(version(db)?)
}

/// Makes an empty database at [path], in [dir], if there's none. It's made under a name of its own, so
/// that one cut short never stands at [path].
fn create_if_missing(path: &Path, dir: &Path, tuning: &Tuning) -> Result<(), Box<dyn std::error::Error>> {
    if path.exists() {
        return Ok(());
    }
    // One start at a time, so what's beside a missing database is no other start's.
    let folder = File::open(dir)?;
    folder.lock()?;
    if path.exists() {
        return Ok(());
    }
    // SQLite would take what a deleted database left for changes to this one.
    for suffix in ["-wal", "-shm", "-journal"] {
        match std::fs::remove_file(with_suffix(path, suffix)) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    let made = tempfile::NamedTempFile::new_in(dir)?;
    let mut db = connect(made.path(), tuning, OpenFlags::default())?;
    let tx = db.transaction()?;
    extend(&tx, 0)?;
    tx.commit()?;
    db.close().map_err(|(_, e)| e)?;
    made.persist_noclobber(path)?;
    Ok(())
}

/// Adds what [db]'s version lacks of the schema (another start may have done it meanwhile, which then stands).
fn upgrade(db: &mut Connection) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let from = version(&tx)?;
    if (1..VERSION).contains(&from) {
        extend(&tx, from as usize)?;
    }
    tx.commit()
}

/// Brings the schema from version [from] to the latest.
fn extend(tx: &Transaction, from: usize) -> rusqlite::Result<()> {
    for added in &SCHEMA[from..] {
        tx.execute_batch(added)?;
    }
    tx.pragma_update(None, "user_version", VERSION)
}

/// Opens the database at [path] as [tuning] says, each change on disk before it's done (before, say,
/// the command that shuts the PC down).
fn connect(path: &Path, tuning: &Tuning, flags: OpenFlags) -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(path, flags)?;
    db.busy_timeout(tuning.busy)?;
    db.pragma_update(None, "foreign_keys", true)?;
    if !db.pragma_query_value(None, "foreign_keys", |row| row.get::<_, bool>(0))? {
        return Err(refused("this SQLite can't enforce foreign keys"));
    }
    db.pragma_update(None, "cache_size", -(tuning.cache_kib as i64))?;
    db.pragma_update_and_check(None, "journal_mode", "DELETE", |row| row.get::<_, String>(0))?;
    db.pragma_update(None, "synchronous", "FULL")?;
    Ok(db)
}

/// An error saying [why] the database isn't used.
fn refused(why: &str) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_MISUSE), Some(why.into()))
}

#[cfg(test)]
pub mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    use super::*;
    use crate::history::ChatHistory;

    /// The database in [dir], as tests use it.
    pub fn database(dir: &Path) -> Arc<Database> {
        Arc::new(Database::open(&dir.join("saambha.sqlite3"), &tuning()).unwrap())
    }

    fn tuning() -> Tuning {
        Tuning { busy: Duration::from_secs(1), cache_kib: 64 }
    }

    fn open_in(dir: &tempfile::TempDir) -> Result<ChatHistory, String> {
        Ok(ChatHistory::new(Arc::new(Database::open(&dir.path().join("saambha.sqlite3"), &tuning())?), || 10.0))
    }

    /// The tables and indexes in [db], as SQLite keeps them.
    fn schema(db: &Connection) -> Vec<(String, String, Option<String>)> {
        db.prepare("SELECT type, name, sql FROM sqlite_schema ORDER BY type, name").unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    fn published() -> Vec<(String, String, Option<String>)> {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../specs/saambha.sql")).unwrap()).unwrap();
        schema(&db)
    }

    /// A database of schema version 1 at [path], with an exchange in it.
    fn version_1(path: &Path) -> Connection {
        let db = Connection::open(path).unwrap();
        db.execute_batch(&format!("{}
            PRAGMA user_version = 1;
            INSERT INTO conversations(session, title, first_at, last_at) VALUES ('s', 'Music', 1.0, 2.0);
            INSERT INTO exchanges(conversation_id, asked_at, said, reply) VALUES (1, 1.0, 'play music', 'Playing');", SCHEMA[0])).unwrap();
        db
    }

    // HIST-1
    #[test]
    fn a_fresh_profile_starts_empty_in_the_published_schema_and_keeps_its_changes() {
        let dir = tempfile::tempdir().unwrap();
        let history = open_in(&dir).unwrap();
        assert!(history.summaries().is_empty());
        let id = history.asked("hello", false, "a");
        drop(history);

        let history = open_in(&dir).unwrap();
        assert_eq!(history.entries().iter().map(|e| (e.id, e.said.as_str())).collect::<Vec<_>>(), [(id, "hello")]);
        let path = dir.path().join("saambha.sqlite3");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let db = Connection::open(path).unwrap();
        assert_eq!((version(&db).unwrap(), schema(&db)), (3, published()));
    }

    // HIST-1, HIST-2
    #[test]
    fn a_version_1_database_is_upgraded_with_its_history_however_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saambha.sqlite3");
        drop(version_1(&path));

        for _ in 0..2 {
            let history = open_in(&dir).unwrap();
            let summaries = history.summaries();
            assert_eq!((summaries.len(), summaries[0].session.as_str(), summaries[0].title.as_str()), (1, "s", "Music"));
            assert_eq!(history.page("s", None, 10).entries[0].reply, "Playing");
        }

        let db = Connection::open(path).unwrap();
        assert_eq!((version(&db).unwrap(), schema(&db)), (3, published()));
    }

    // HIST-2
    #[test]
    fn a_version_2_database_is_upgraded_with_its_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saambha.sqlite3");
        version_1(&path).execute_batch(&format!("{}
            PRAGMA user_version = 2;
            INSERT INTO artifacts VALUES ('a', 2, 6.0);
            INSERT INTO artifact_versions VALUES ('a', 1, 'One', '', '{{}}', 5.0), ('a', 2, 'Two', 'Sub', '{{\"type\":\"text\",\"text\":\"x\"}}', 6.0);", SCHEMA[1])).unwrap();

        assert_eq!(open_in(&dir).unwrap().summaries()[0].title, "Music");

        let db = Connection::open(&path).unwrap();
        assert_eq!((version(&db).unwrap(), schema(&db)), (3, published()));
        let artifacts = crate::artifacts::Artifacts::new(database(dir.path()), 50, || 10.0);
        let kept = artifacts.get("a").unwrap();
        assert_eq!((kept.subtitle.as_str(), &kept.body["text"], kept.data, kept.updated_at, kept.versions), ("Sub", &"x".into(), serde_json::json!({}), 6.0, vec![2, 1]));
        assert_eq!(artifacts.revision("a", 1).unwrap().created_at, 5.0);
        artifacts.delete("a", None).unwrap();
        assert_eq!(artifacts.revision("a", 1), None, "its versions go with it");
    }

    // HIST-2
    #[test]
    fn an_upgrade_that_fails_leaves_the_database_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saambha.sqlite3");
        version_1(&path).execute_batch("CREATE TABLE artifact_versions (other TEXT)").unwrap();
        let before = std::fs::read(&path).unwrap();

        let why = open_in(&dir).err().unwrap();

        assert!(why.contains(&path.display().to_string()), "{why}");
        let db = Connection::open(&path).unwrap();
        assert_eq!(version(&db).unwrap(), 1);
        assert!(std::fs::read(&path).unwrap() == before, "the database changed");
    }

    // HIST-2
    #[test]
    fn a_database_of_another_version_is_refused_by_name_and_left_as_it_is() {
        for other in [4, -1] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("saambha.sqlite3");
            open_in(&dir).unwrap().asked("hello", false, "a");
            Connection::open(&path).unwrap().pragma_update(None, "user_version", other).unwrap();
            let before = std::fs::read(&path).unwrap();

            let why = open_in(&dir).err().unwrap();

            assert!(why.contains(&format!("version {other}")) && why.contains(&path.display().to_string()), "{why}");
            assert!(std::fs::read(&path).unwrap() == before, "the database changed");
        }
    }

    fn files(dir: &Path) -> BTreeMap<OsString, Vec<u8>> {
        std::fs::read_dir(dir).unwrap().map(|file| file.unwrap()).map(|file| (file.file_name(), std::fs::read(file.path()).unwrap())).collect()
    }

    fn use_wal(db: &Connection) {
        db.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0)).unwrap();
    }

    // HIST-2
    #[test]
    fn a_database_without_a_version_is_refused_by_name_and_left_as_it_is() {
        let makes: [fn(&Path); 4] = [
            |path| std::fs::write(path, "").unwrap(),
            |path| Connection::open(path).unwrap().execute_batch("CREATE TABLE notes (text TEXT)").unwrap(),
            |path| use_wal(&Connection::open(path).unwrap()),
            |path| {
                let db = Connection::open(path).unwrap();
                use_wal(&db);
                db.execute_batch("CREATE TABLE notes (text TEXT)").unwrap();
            },
        ];
        for (i, make) in makes.iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            // A name that a URI would have to escape.
            let path = dir.path().join("a?b#c%20 d.sqlite3");
            make(&path);
            let before = files(dir.path());

            let why = Database::open(&path, &tuning()).err().unwrap();

            assert!(why.contains("version 0") && why.contains(&path.display().to_string()), "{i}: {why}");
            assert!(files(dir.path()) == before, "{i}: the folder changed");
        }
    }

    // HIST-2
    #[test]
    fn a_version_only_the_wal_holds_is_the_one_judged() {
        // As a crash would leave it, and without the -shm, as a copy or a restart might.
        for left in [&["", "-wal", "-shm"][..], &["", "-wal"]] {
            let (elsewhere, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let (used, path) = (elsewhere.path().join("used.sqlite3"), dir.path().join("saambha.sqlite3"));
            let db = version_1(&used);
            db.execute_batch("CREATE TABLE filler (data BLOB); INSERT INTO filler VALUES (randomblob(500000));").unwrap();
            use_wal(&db);
            db.pragma_update(None, "user_version", 0).unwrap();
            for suffix in left {
                std::fs::copy(with_suffix(&used, suffix), with_suffix(&path, suffix)).unwrap();
            }
            let before = files(dir.path());

            let why = open_in(&dir).err().unwrap();

            assert!(why.contains("version 0") && why.contains(&path.display().to_string()), "{left:?}: {why}");
            assert!(files(dir.path()) == before, "{left:?}: the folder changed");
        }
    }

    // HIST-1
    #[test]
    fn a_version_is_read_while_another_program_makes_and_removes_the_wal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saambha.sqlite3");
        use_wal(&version_1(&path));

        std::thread::scope(|scope| {
            // Each read starts as a write does, and either side's end, or failure, ends the other: made in
            // here, the sender is dropped by a failed write before the scope waits for the reads.
            let (write, writes) = std::sync::mpsc::sync_channel(0);
            scope.spawn(|| {
                for () in writes.into_iter().take(300) {
                    assert_eq!(version_as_it_is(&path).map_err(|e| e.to_string()), Ok(1));
                }
            });
            while write.send(()).is_ok() {
                Connection::open(&path).unwrap().execute("UPDATE conversations SET title = 'Other'", []).unwrap();
            }
        });
    }

    // HIST-1
    #[test]
    fn a_version_is_read_while_the_file_is_still_growing_to_its_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saambha.sqlite3");
        let page_size: u64 = version_1(&path).pragma_query_value(None, "page_size", |row| row.get(0)).unwrap();
        File::options().write(true).open(&path).unwrap().set_len(page_size).unwrap();

        assert_eq!(version_as_it_is(&path).unwrap(), 1);
    }

    // HIST-1
    #[test]
    fn a_change_cut_short_is_undone_on_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let (used, path) = (dir.path().join("used.sqlite3"), dir.path().join("saambha.sqlite3"));
        let db = version_1(&used);
        // Too small a cache for the change, so that some of it reaches the file before it's committed.
        db.execute_batch("PRAGMA cache_size = 1; BEGIN; UPDATE conversations SET title = 'Cut short';
            CREATE TABLE filler (data BLOB); INSERT INTO filler VALUES (randomblob(500000)), (randomblob(500000));").unwrap();
        for suffix in ["", "-journal"] {
            std::fs::copy(with_suffix(&used, suffix), with_suffix(&path, suffix)).unwrap();
        }

        assert_eq!(open_in(&dir).unwrap().summaries()[0].title, "Music");
    }

    // HIST-1
    #[test]
    fn a_fresh_database_takes_nothing_from_a_deleted_one_and_leaves_other_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (used, path) = (dir.path().join("used.sqlite3"), dir.path().join("saambha.sqlite3"));
        let db = version_1(&used);
        use_wal(&db);
        db.execute("UPDATE conversations SET title = 'In the WAL'", []).unwrap();
        std::fs::copy(with_suffix(&used, "-wal"), with_suffix(&path, "-wal")).unwrap();
        drop(db);
        std::fs::remove_file(&used).unwrap();
        let other = with_suffix(&path, "-new");
        std::fs::write(&other, "mine").unwrap();

        assert!(open_in(&dir).unwrap().summaries().is_empty());

        assert_eq!(files(dir.path()).into_keys().collect::<Vec<_>>(), ["saambha.sqlite3", "saambha.sqlite3-new"]);
        assert_eq!(std::fs::read_to_string(other).unwrap(), "mine");
    }

    // HIST-2
    #[test]
    fn a_file_that_isnt_sqlite_is_refused_by_name_and_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saambha.sqlite3");
        let text = "{\"time\":1.0,\"said\":\"hi\",\"session\":\"a\"}\n".repeat(100);
        std::fs::write(&path, &text).unwrap();

        let why = open_in(&dir).err().unwrap();

        assert!(why.contains(&path.display().to_string()), "{why}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    // HIST-1
    #[test]
    fn starts_at_once_make_one_history() {
        let dir = tempfile::tempdir().unwrap();

        std::thread::scope(|scope| {
            let opened: Vec<_> = (0..4).map(|_| scope.spawn(|| open_in(&dir).map(|history| history.summaries().len()))).collect();
            for opened in opened {
                assert_eq!(opened.join().unwrap(), Ok(0));
            }
        });
    }

    // HIST-1
    #[test]
    fn a_legacy_database_moves_with_what_its_wal_holds() {
        let dir = tempfile::tempdir().unwrap();
        let (used, legacy, path) = (dir.path().join("used.sqlite3"), dir.path().join("history.sqlite3"), dir.path().join("saambha.sqlite3"));
        let db = version_1(&used);
        use_wal(&db);
        db.execute("UPDATE conversations SET title = 'In the WAL'", []).unwrap();
        // As a crash would leave it, its sidecars there.
        for suffix in ["", "-wal", "-shm"] {
            std::fs::copy(with_suffix(&used, suffix), with_suffix(&legacy, suffix)).unwrap();
        }

        move_legacy(&path).unwrap();

        assert!(["", "-wal", "-shm"].iter().all(|suffix| !with_suffix(&legacy, suffix).exists()));
        assert_eq!(open_in(&dir).unwrap().summaries()[0].title, "In the WAL");
    }

    // HIST-1
    #[test]
    fn a_legacy_database_beside_the_database_or_none_moves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (legacy, path) = (dir.path().join("history.sqlite3"), dir.path().join("saambha.sqlite3"));
        move_legacy(&path).unwrap();
        assert!(!path.exists());
        std::fs::write(&legacy, "old").unwrap();
        std::fs::write(&path, "current").unwrap();

        move_legacy(&path).unwrap();

        assert_eq!((std::fs::read_to_string(&legacy).unwrap(), std::fs::read_to_string(&path).unwrap()), ("old".into(), "current".into()));
    }
}
