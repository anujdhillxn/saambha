//! Saambha's SQLite database (HIST-1, HIST-2), with the chat history, the artifacts and the scheduled tasks
//! in it: opened as it is, or made if there's none.

use std::error::Error;
use std::fs::DirBuilder;
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use tempfile::NamedTempFile;

const SCHEMA: &str = include_str!("database.sql");
const VERSION: i64 = 5;
/// The oldest SQLite with the schema's STRICT tables (and RETURNING).
const OLDEST_SQLITE: i32 = 3_037_000;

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
        if !path.exists() {
            create(path, dir, tuning).map_err(|e| format!("Can't make Saambha's database {}: {e}", path.display()))?;
        }
        // Checked before connect() sets the journal mode, which would write to a database of another version.
        let checked = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(failed)?;
        checked.busy_timeout(tuning.busy).map_err(failed)?;
        match version(&checked).map_err(failed)? {
            VERSION => {}
            other => return Err(format!("Saambha's database {} is version {other}, which this Saambha can't read", path.display())),
        }
        drop(checked);
        Ok(Database(Mutex::new(connect(path, tuning).map_err(failed)?)))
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

fn version(db: &Connection) -> rusqlite::Result<i64> {
    db.pragma_query_value(None, "user_version", |row| row.get(0))
}

/// Makes an empty database at [path], in [dir], unless another start makes it first. It's only there once
/// it's whole, so one without a version is never Saambha's.
fn create(path: &Path, dir: &Path, tuning: &Tuning) -> Result<(), Box<dyn Error>> {
    let file = NamedTempFile::new_in(dir)?;
    let mut db = connect(file.path(), tuning)?;
    let tx = db.transaction()?;
    tx.execute_batch(SCHEMA)?;
    tx.pragma_update(None, "user_version", VERSION)?;
    tx.commit()?;
    drop(db);
    match file.persist_noclobber(path) {
        Err(e) if e.error.kind() != ErrorKind::AlreadyExists => Err(e.error.into()),
        _ => Ok(()),
    }
}

/// Opens the database at [path] as [tuning] says, each change on disk before it's done (before, say,
/// the command that shuts the PC down).
fn connect(path: &Path, tuning: &Tuning) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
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
        assert_eq!((version(&db).unwrap(), schema(&db)), (5, published()));
    }

    // HIST-1
    #[test]
    fn a_database_another_program_left_in_wal_mode_opens_with_its_history() {
        let dir = tempfile::tempdir().unwrap();
        open_in(&dir).unwrap().asked("hello", false, "a");
        Connection::open(dir.path().join("saambha.sqlite3")).unwrap().pragma_update(None, "journal_mode", "WAL").unwrap();

        assert_eq!(open_in(&dir).unwrap().entries()[0].said, "hello");
    }

    // HIST-2
    #[test]
    fn a_database_of_another_version_is_refused_by_name_and_left_as_it_is() {
        for other in [4, 6, -1] {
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

    // HIST-2
    #[test]
    fn a_database_without_a_version_is_refused_by_name_and_left_as_it_is() {
        let populated = "CREATE TABLE other (x TEXT); INSERT INTO other VALUES ('kept');";
        for made in ["", "VACUUM;", "PRAGMA journal_mode = WAL;", populated, &format!("PRAGMA journal_mode = WAL; {populated}")] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("saambha.sqlite3");
            Connection::open(&path).unwrap().execute_batch(made).unwrap();
            let before = std::fs::read(&path).unwrap();

            let why = open_in(&dir).err().unwrap();

            assert!(why.contains("version 0") && why.contains(&path.display().to_string()), "{made}: {why}");
            assert!(std::fs::read(&path).unwrap() == before, "{made}: the database changed");
        }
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

        let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|file| file.unwrap().file_name()).collect();
        assert_eq!(files, ["saambha.sqlite3"]);
    }
}
