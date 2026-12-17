//! Opening the history (HIST-1, HIST-2): the database as it is, or a new one.

use std::fs::DirBuilder;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use super::{ChatHistory, Tuning, connect};

const SCHEMA: &str = include_str!("schema.sql");
const VERSION: i64 = 1;
/// The oldest SQLite with the schema's STRICT tables (and RETURNING).
const OLDEST_SQLITE: i32 = 3_037_000;

/// The history in [database], made empty if there's none. One Saambha can't use is an error naming
/// it, and is left as it was.
pub fn open(database: &Path, tuning: &Tuning, clock: impl Fn() -> f64 + Send + Sync + 'static) -> Result<ChatHistory, String> {
    if rusqlite::version_number() < OLDEST_SQLITE {
        return Err(format!("The chat history needs SQLite 3.37 or later, and this is {}", rusqlite::version()));
    }
    let dir = database.parent().ok_or_else(|| format!("The chat history's database {} has no folder", database.display()))?;
    DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("Can't make the chat history's folder {}: {e}", dir.display()))?;
    let failed = |e: rusqlite::Error| format!("Can't open the chat history's database {}: {e}", database.display());
    let fresh = !database.exists();
    // Checked before connect() sets the journal mode, which would write to a database of another version.
    if !fresh {
        let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(failed)?;
        db.busy_timeout(tuning.busy).map_err(failed)?;
        match version(&db).map_err(failed)? {
            0 | VERSION => {}
            other => return Err(format!("The chat history's database {} is version {other}, which this Saambha can't read", database.display())),
        }
    }
    let mut db = connect(database, tuning, OpenFlags::default()).map_err(failed)?;
    if fresh {
        std::fs::set_permissions(database, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("Can't keep {} private: {e}", database.display()))?;
    }
    create(&mut db).map_err(failed)?;
    match version(&db).map_err(failed)? {
        VERSION => Ok(ChatHistory { db: Mutex::new(db), clock: Box::new(clock) }),
        other => Err(format!("The chat history's database {} is version {other}, which this Saambha can't read", database.display())),
    }
}

fn version(db: &Connection) -> rusqlite::Result<i64> {
    db.pragma_query_value(None, "user_version", |row| row.get(0))
}

/// Makes the history's tables in [db] if it has no version yet and nothing in it, as a database just
/// made has (another start may have made them meanwhile, which then stand).
fn create(db: &mut Connection) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let empty: bool = tx.query_row("SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)", [], |row| row.get(0))?;
    if version(&tx)? == 0 && empty {
        tx.execute_batch(SCHEMA)?;
        tx.pragma_update(None, "user_version", VERSION)?;
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tuning() -> Tuning {
        Tuning { busy: std::time::Duration::from_secs(5), cache_kib: 64 }
    }

    fn open_in(dir: &tempfile::TempDir) -> Result<ChatHistory, String> {
        open(&dir.path().join("history.sqlite3"), &tuning(), || 10.0)
    }

    /// The tables and indexes [schema] makes, as SQLite keeps them.
    fn made_by(schema: &str) -> Vec<(String, String, Option<String>)> {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(schema).unwrap();
        db.prepare("SELECT type, name, sql FROM sqlite_schema ORDER BY type, name").unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    // HIST-1
    #[test]
    fn the_schema_is_the_published_one() {
        let published = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../specs/history.sql")).unwrap();
        assert_eq!(made_by(SCHEMA), made_by(&published));
    }

    // HIST-1
    #[test]
    fn a_fresh_profile_starts_empty_and_keeps_its_changes() {
        let dir = tempfile::tempdir().unwrap();
        let history = open_in(&dir).unwrap();
        assert!(history.summaries().is_empty());
        let id = history.asked("hello", false, "a");
        drop(history);

        let history = open_in(&dir).unwrap();
        assert_eq!(history.entries().iter().map(|e| (e.id, e.said.as_str())).collect::<Vec<_>>(), [(id, "hello")]);
        assert_eq!(std::fs::metadata(dir.path().join("history.sqlite3")).unwrap().permissions().mode() & 0o777, 0o600);
    }

    // HIST-1
    #[test]
    fn a_database_in_the_schema_is_shown_however_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("history.sqlite3")).unwrap();
        db.execute_batch(&format!("{SCHEMA}
            PRAGMA user_version = 1;
            INSERT INTO conversations(session, title, first_at, last_at) VALUES ('s', 'Music', 1.0, 2.0);
            INSERT INTO exchanges(conversation_id, asked_at, said, reply) VALUES (1, 1.0, 'play music', 'Playing');")).unwrap();
        drop(db);

        let history = open_in(&dir).unwrap();

        let summaries = history.summaries();
        assert_eq!((summaries.len(), summaries[0].session.as_str()), (1, "s"));
        assert_eq!(history.page("s", None, 10).entries[0].reply, "Playing");
    }

    // HIST-2
    #[test]
    fn a_database_of_another_version_is_refused_by_name_and_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.sqlite3");
        open_in(&dir).unwrap().asked("hello", false, "a");
        Connection::open(&path).unwrap().pragma_update(None, "user_version", 2).unwrap();
        let before = std::fs::read(&path).unwrap();

        let why = open_in(&dir).err().unwrap();

        assert!(why.contains("version 2") && why.contains(&path.display().to_string()), "{why}");
        assert!(std::fs::read(&path).unwrap() == before, "the database changed");
    }

    // HIST-2
    #[test]
    fn a_file_that_isnt_sqlite_is_refused_by_name_and_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.sqlite3");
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
}
