//! The chat history: each command, kept as it's sent, and Saambha's reply once it comes, by the
//! conversation it's in, in a SQLite database of its own (schema.sql). Each conversation's summary
//! (title, times, whether it was answered) is kept apart from its exchanges, so the sidebar never
//! reads them and a chat reads only the page it shows.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::agent::Usage;
use crate::agent::reply::Reply;

mod startup;

pub use startup::{export, open};

/// A command and its reply (none yet while it runs), as the legacy history kept it, one JSON object a
/// line: what's imported and exported.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Where it is in the history, which its reply and changes find it by.
    #[serde(skip)]
    pub id: i64,
    pub time: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
    /// What was spoken.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reply: String,
    /// Only shown in the chat.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub details: String,
    pub session: String,
    /// Whether Saambha sent it itself (a task's timer, the prompt it restarted with), not the user: then
    /// only its reply is shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    /// The command offered next (see reply::Reply).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next: String,
    /// The steps the agent took on the way to the reply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    /// What the run took, if the harness said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// The title the model gave the conversation, on its first exchange (only in JSON lines: the
    /// database keeps it with the conversation).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The conversation this exchange was had in, if it's a copy made by branching.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub origin: String,
}

impl Entry {
    pub fn exchange(time: f64, said: &str, reply: &str, details: &str, session: &str) -> Entry {
        Entry { id: 0, time, said: said.into(), reply: reply.into(), details: details.into(), session: session.into(), automatic: false, next: String::new(), steps: Vec::new(), usage: None, title: String::new(), origin: String::new() }
    }
}

/// A conversation, as the sidebar knows it without reading its exchanges.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub session: String,
    /// The title the model gave it ("" till then).
    pub title: String,
    /// When its first and latest commands were sent.
    pub first_at: f64,
    pub last_at: f64,
    /// Whether its first exchange has a reply.
    pub first_answered: bool,
}

/// Some of a conversation's exchanges in a row, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub entries: Vec<Entry>,
    /// When the exchange just before them was, if there's one.
    pub earlier: Option<f64>,
    /// Whether there are exchanges after them.
    pub later: bool,
}

/// What was said in an exchange, without what was done on the way.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    /// Whether Saambha said [said] itself (then it's "").
    pub automatic: bool,
    pub said: String,
    pub reply: String,
    pub details: String,
}

impl Page {
    /// What the page before this one is read from, if there's one.
    pub fn before(&self) -> Option<i64> {
        self.earlier.and(self.entries.first()).map(|entry| entry.id)
    }
}

/// How the database is used.
#[derive(Clone, Debug)]
pub struct Tuning {
    /// How long a command waits for another holding the database.
    pub busy: Duration,
    /// How much of the database SQLite keeps in memory, in KiB.
    pub cache_kib: u64,
}

pub struct ChatHistory {
    db: Mutex<Connection>,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
}

/// The first exchange of the conversation ?1.
const FIRST: &str = "conversation_id = (SELECT id FROM conversations WHERE session = ?1) ORDER BY id LIMIT 1";

/// An exchange's columns, as entry() reads them; an automatic command isn't read, as it's never shown.
const EXCHANGE: &str = "e.id, e.asked_at, e.automatic, CASE WHEN e.automatic = 0 THEN e.said ELSE '' END, e.reply, e.details, \
                        e.next_command, e.steps_json, e.usage_json, e.origin";

impl ChatHistory {
    /// Keeps [said] (the user's, or Saambha's own if [automatic]) as it's sent in [conversation]: the
    /// exchange's id, which answered() goes by.
    pub fn asked(&self, said: &str, automatic: bool, conversation: &str) -> i64 {
        let time = (self.clock)();
        let kept = self.write(|tx| {
            let id: i64 = tx.query_row(
                "INSERT INTO conversations(session, first_at, last_at) VALUES (?1, ?2, ?2) \
                 ON CONFLICT(session) DO UPDATE SET last_at = excluded.last_at RETURNING id",
                params![conversation, time], |row| row.get(0))?;
            tx.query_row("INSERT INTO exchanges(conversation_id, asked_at, automatic, said) VALUES (?1, ?2, ?3, ?4) RETURNING id",
                         params![id, time, automatic, said], |row| row.get(0))
        });
        kept.unwrap_or_else(|e| {
            log::error!("Can't keep the command in the chat history: {e}");
            0
        })
    }

    /// Keeps [reply] to the exchange [id] in [conversation], and the [steps] and [usage] it took. One
    /// whose conversation was deleted meanwhile isn't kept.
    pub fn answered(&self, conversation: &str, id: i64, reply: &Reply, steps: Vec<String>, usage: Option<Usage>) {
        let steps = serde_json::to_string(&steps).expect("steps as JSON");
        let usage = usage.map(|usage| serde_json::to_string(&usage).expect("usage as JSON"));
        let kept = self.write(|tx| {
            let changed = tx.execute(
                "UPDATE exchanges SET reply = ?1, details = ?2, next_command = ?3, steps_json = ?4, usage_json = ?5 \
                 WHERE id = ?6 AND conversation_id = (SELECT id FROM conversations WHERE session = ?7)",
                params![reply.summary, reply.details, reply.next, steps, usage, id, conversation])?;
            if changed == 1 {
                first_answered(tx, conversation)?;
            }
            Ok(changed == 1)
        });
        match kept {
            Ok(true) => {}
            Ok(false) => log::warn!("Not keeping the reply in the history: what it answers isn't there"),
            Err(e) => log::error!("Can't keep the reply in the chat history: {e}"),
        }
    }

    /// Whether [conversation] has anything in the history.
    pub fn has(&self, conversation: &str) -> bool {
        self.read(|db| db.query_row("SELECT 1 FROM conversations WHERE session = ?1", [conversation], |_| Ok(())).optional())
            .is_some_and(|found| found.is_some())
    }

    /// Every conversation's summary, the latest first.
    pub fn summaries(&self) -> Vec<Summary> {
        self.read(|db| {
            let mut query = db.prepare_cached("SELECT session, title, first_at, last_at, first_answered FROM conversations ORDER BY last_at DESC, id ASC")?;
            query.query_map([], |row| Ok(Summary {
                session: row.get(0)?, title: row.get(1)?, first_at: row.get(2)?, last_at: row.get(3)?, first_answered: row.get(4)?,
            }))?.collect()
        }).unwrap_or_default()
    }

    /// What the user started [conversation] with, if they did (not Saambha itself).
    pub fn first_said(&self, conversation: &str) -> Option<String> {
        self.read(|db| {
            db.prepare_cached(&format!("SELECT said, automatic FROM exchanges WHERE {FIRST}"))?
                .query_row([conversation], |row| (!row.get::<_, bool>(1)?).then(|| row.get(0)).transpose()).optional()
        }).flatten().flatten()
    }

    /// The reply (spoken, and shown) to [conversation]'s first exchange, if it has one.
    pub fn first_reply(&self, conversation: &str) -> Option<(String, String)> {
        self.read(|db| {
            db.prepare_cached(&format!("SELECT reply, details FROM exchanges WHERE {FIRST}"))?
                .query_row([conversation], |row| Ok((row.get(0)?, row.get(1)?))).optional()
        }).flatten()
    }

    /// [conversation]'s latest [size] exchanges before the exchange [before] (None: its latest).
    pub fn page(&self, conversation: &str, before: Option<i64>, size: usize) -> Page {
        self.read(|db| {
            let mut query = db.prepare_cached(&format!(
                "SELECT {EXCHANGE} FROM exchanges e WHERE e.conversation_id = (SELECT id FROM conversations WHERE session = ?1) \
                 AND e.id < ?2 ORDER BY e.id DESC LIMIT ?3"))?;
            // One more than the page, for when the exchange before it was.
            let mut entries: Vec<Entry> = query.query_map(params![conversation, before.unwrap_or(i64::MAX), size as i64 + 1], |row| entry(row, conversation))?
                .collect::<rusqlite::Result<_>>()?;
            let earlier = (entries.len() > size).then(|| entries.pop().expect("one more than the page").time);
            entries.reverse();
            Ok(Page { entries, earlier, later: before.is_some() })
        }).unwrap_or_default()
    }

    /// [conversation]'s first [size] exchanges from the exchange [from] on, up to the exchange [to] if
    /// it's given.
    pub fn forwards(&self, conversation: &str, from: i64, to: Option<i64>, size: usize) -> Page {
        self.read(|db| {
            let mut query = db.prepare_cached(&format!(
                "SELECT {EXCHANGE} FROM exchanges e WHERE e.conversation_id = (SELECT id FROM conversations WHERE session = ?1) \
                 AND e.id >= ?2 ORDER BY e.id LIMIT ?3"))?;
            // One more than the page, for whether there are more after it.
            let mut entries: Vec<Entry> = query.query_map(params![conversation, from, size as i64 + 1], |row| entry(row, conversation))?
                .collect::<rusqlite::Result<_>>()?;
            let more = entries.len() > size;
            entries.truncate(size);
            let ends = entries.iter().position(|entry| to.is_some_and(|to| entry.id > to));
            let later = more || ends.is_some();
            entries.truncate(ends.unwrap_or(entries.len()));
            let earlier = db.prepare_cached(
                "SELECT asked_at FROM exchanges WHERE conversation_id = (SELECT id FROM conversations WHERE session = ?1) \
                 AND id < ?2 ORDER BY id DESC LIMIT 1")?
                .query_row(params![conversation, from], |row| row.get(0)).optional()?;
            Ok(Page { entries, earlier, later })
        }).unwrap_or_default()
    }

    /// What was said in [conversation], the latest first, to [keep] until it says it has enough.
    pub fn backwards(&self, conversation: &str, mut keep: impl FnMut(Said) -> bool) {
        self.read(|db| {
            let mut query = db.prepare_cached(
                "SELECT automatic, CASE WHEN automatic = 0 THEN said ELSE '' END, reply, details FROM exchanges \
                 WHERE conversation_id = (SELECT id FROM conversations WHERE session = ?1) ORDER BY id DESC")?;
            let mut rows = query.query([conversation])?;
            while let Some(row) = rows.next()? {
                let said = Said { automatic: row.get(0)?, said: row.get(1)?, reply: row.get(2)?, details: row.get(3)? };
                if !keep(said) {
                    break;
                }
            }
            Ok(())
        });
    }

    /// Copies the conversation [from], with its title, as [to]'s beginning: a branch of it.
    pub fn branch(&self, from: &str, to: &str) {
        let copied = self.write(|tx| {
            let Some(id) = tx.query_row(
                "INSERT INTO conversations(session, title, first_at, last_at, first_answered) \
                 SELECT ?2, title, first_at, last_at, first_answered FROM conversations WHERE session = ?1 RETURNING id",
                params![from, to], |row| row.get::<_, i64>(0)).optional()? else { return Ok(()) };
            tx.execute(
                "INSERT INTO exchanges(conversation_id, asked_at, automatic, said, reply, details, next_command, steps_json, usage_json, origin) \
                 SELECT ?1, asked_at, automatic, said, reply, details, next_command, steps_json, usage_json, CASE WHEN origin = '' THEN ?2 ELSE origin END \
                 FROM exchanges WHERE conversation_id = (SELECT id FROM conversations WHERE session = ?2) ORDER BY id",
                params![id, from])?;
            Ok(())
        });
        if let Err(e) = copied {
            log::error!("Can't branch {from} in the chat history: {e}");
        }
    }

    /// Titles [conversation] [title], and the branches copied from it since: those whose first exchange
    /// was had in it.
    pub fn titled(&self, conversation: &str, title: &str) {
        let titled = self.write(|tx| tx.execute(
            "UPDATE conversations SET title = ?1 WHERE session = ?2 \
             OR ?2 = (SELECT origin FROM exchanges WHERE conversation_id = conversations.id ORDER BY id LIMIT 1)",
            params![title, conversation]));
        match titled {
            Ok(0) => log::warn!("Not keeping the conversation's title: what it's from isn't there"),
            Ok(_) => {}
            Err(e) => log::error!("Can't keep the conversation's title: {e}"),
        }
    }

    /// Erases [session] and its exchanges from the history: whether it was there.
    pub fn delete(&self, session: &str) -> bool {
        self.write(|tx| tx.execute("DELETE FROM conversations WHERE session = ?1", [session])).map_or_else(|e| {
            log::error!("Can't delete {session} from the chat history: {e}");
            false
        }, |deleted| deleted > 0)
    }

    /// Changes the details of the exchange [id] in [session] with [change] (None: leave them): whether
    /// it did.
    pub fn change_details(&self, session: &str, id: i64, change: impl FnOnce(&str) -> Option<String>) -> bool {
        let changed = self.write(|tx| {
            let found: Option<String> = tx.query_row(
                "SELECT details FROM exchanges WHERE id = ?1 AND conversation_id = (SELECT id FROM conversations WHERE session = ?2)",
                params![id, session], |row| row.get(0)).optional()?;
            let Some(details) = found.and_then(|details| change(&details)) else { return Ok(false) };
            tx.execute("UPDATE exchanges SET details = ?1 WHERE id = ?2", params![details, id])?;
            first_answered(tx, session)?;
            Ok(true)
        });
        changed.unwrap_or_else(|e| {
            log::error!("Can't change the chat history: {e}");
            false
        })
    }

    /// Every exchange, oldest first, as export() writes them.
    #[cfg(test)]
    pub fn entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        each(&self.db.lock().unwrap(), |entry| {
            entries.push(entry);
            Ok(())
        }).unwrap();
        entries
    }

    fn read<T>(&self, query: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Option<T> {
        query(&self.db.lock().unwrap()).inspect_err(|e| log::error!("Can't read the chat history: {e}")).ok()
    }

    /// Makes [change] in one transaction, kept on disk once it returns: all of it, or on an error none.
    fn write<T>(&self, change: impl FnOnce(&Transaction) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = change(&tx)?;
        tx.commit()?;
        Ok(changed)
    }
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

/// Marks whether [session]'s first exchange has a reply.
fn first_answered(tx: &Transaction, session: &str) -> rusqlite::Result<usize> {
    tx.execute(
        "UPDATE conversations SET first_answered = (SELECT reply <> '' OR details <> '' FROM exchanges \
         WHERE conversation_id = conversations.id ORDER BY id LIMIT 1) WHERE session = ?1",
        [session])
}

/// The exchange of [session] on [row], of the EXCHANGE columns.
fn entry(row: &rusqlite::Row, session: &str) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        time: row.get(1)?,
        automatic: row.get(2)?,
        said: row.get(3)?,
        reply: row.get(4)?,
        details: row.get(5)?,
        next: row.get(6)?,
        steps: json(7, &row.get::<_, String>(7)?)?,
        usage: row.get::<_, Option<String>>(8)?.map(|usage| json(8, &usage)).transpose()?,
        origin: row.get(9)?,
        session: session.into(),
        title: String::new(),
    })
}

/// What the JSON in column [at] holds.
fn json<T: serde::de::DeserializeOwned>(at: usize, text: &str) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|e| rusqlite::Error::FromSqlConversionFailure(at, rusqlite::types::Type::Text, Box::new(e)))
}

/// Hands each exchange in [db] to [take], in the order they were kept, as the legacy history had them:
/// a conversation's title on its first.
fn each(db: &Connection, mut take: impl FnMut(Entry) -> Result<(), String>) -> Result<(), String> {
    let mut read = || -> rusqlite::Result<Result<(), String>> {
        let mut query = db.prepare(
            "SELECT e.id, e.asked_at, e.automatic, e.said, e.reply, e.details, e.next_command, e.steps_json, e.usage_json, e.origin, c.session, c.title \
             FROM exchanges e JOIN conversations c ON c.id = e.conversation_id ORDER BY e.id")?;
        let mut rows = query.query([])?;
        let mut begun = HashSet::new();
        while let Some(row) = rows.next()? {
            let session: String = row.get(10)?;
            let title = if begun.insert(session.clone()) { row.get(11)? } else { String::new() };
            let mut entry = entry(row, &session)?;
            entry.title = title;
            if let Err(why) = take(entry) {
                return Ok(Err(why));
            }
        }
        Ok(Ok(()))
    };
    read().map_err(|e| e.to_string())?
}

/// Writes [entry] to [out] as a line of the legacy history.
fn write_line(out: &mut dyn Write, entry: &Entry) -> std::io::Result<()> {
    writeln!(out, "{}", serde_json::to_string(entry).expect("an entry as JSON"))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    #[test]
    fn an_exchanges_details_are_changed_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);
        let first = add(&history, "jobs", &reply("", "before"), "s1");
        now.store(2000, Ordering::SeqCst);
        let second = add(&history, "more", &reply("", "other"), "s1");

        assert!(history.change_details("s1", first, |details| Some(format!("{details}, after"))));
        assert!(!history.change_details("s1", second + 1, |_| Some("none".into())));
        assert!(!history.change_details("s2", second, |_| Some("none".into())));

        let details: Vec<String> = history.entries().into_iter().map(|e| e.details).collect();
        assert_eq!(details, ["before, after", "other"]);
    }

    #[test]
    fn a_command_is_kept_as_its_sent_and_its_reply_once_it_comes() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);
        let asked = history.asked("play music", false, "c1");
        now.store(1060, Ordering::SeqCst);
        let other = history.asked("louder", false, "c2");
        assert_eq!(history.entries()[0], Entry { id: asked, ..Entry::exchange(1000.0, "play music", "", "", "c1") });

        history.answered("c1", asked, &reply("Playing", "More."), vec!["skill spotify".into()], None);
        history.answered("c1", other, &reply("Not this one", ""), Vec::new(), None);

        assert_eq!(history.entries()[0], Entry { id: asked, steps: vec!["skill spotify".into()], ..Entry::exchange(1000.0, "play music", "Playing", "More.", "c1") });
        assert_eq!(history.entries()[1], Entry { id: other, ..Entry::exchange(1060.0, "louder", "", "", "c2") });
    }

    #[test]
    fn a_reply_to_a_deleted_conversation_doesnt_bring_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);
        let asked = history.asked("play music", false, "c1");
        history.delete("c1");

        history.answered("c1", asked, &reply("Playing", ""), Vec::new(), None);

        assert!(!history.has("c1"));
        assert_eq!(history.entries(), []);
    }

    #[test]
    fn a_branch_starts_with_its_conversation_and_goes_its_own_way() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);
        add(&history, "a1", &reply("ok", "before"), "a");
        add(&history, "b1", &reply("ok", ""), "b");

        history.branch("a", "c");
        now.store(2000, Ordering::SeqCst);
        add(&history, "c2", &reply("ok", ""), "c");
        let copy = history.page("c", None, 10).entries[0].id;
        history.change_details("c", copy, |_| Some("ticked".into()));
        history.delete("a");

        assert_eq!(sessions(&history), owned(&[("c", vec!["a1", "c2"]), ("b", vec!["b1"])]));
        let copied = &history.page("c", None, 10).entries[0];
        assert_eq!((copied.details.as_str(), copied.origin.as_str()), ("ticked", "a"));
    }

    #[test]
    fn a_title_is_kept_and_branches_keep_it_whenever_it_comes() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);
        history.asked("play some music", false, "a");
        history.asked("play some music", false, "d"); // the same, at the same time, elsewhere
        history.asked("louder", false, "a");

        history.branch("a", "b");
        history.titled("a", "Music playback");
        history.branch("a", "c");
        history.branch("c", "e");

        let titles: Vec<(String, String)> = history.entries().into_iter().filter(|e| !e.title.is_empty()).map(|e| (e.session, e.said)).collect();
        let first = |session: &str| (session.to_string(), "play some music".to_string());
        assert_eq!(titles, [first("a"), first("b"), first("c"), first("e")]);
        assert!(history.summaries().iter().all(|s| (s.session == "d") == s.title.is_empty()));
    }

    #[test]
    fn a_conversation_opens_at_its_latest_page_and_pages_back_without_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir); // every exchange at the same time
        for n in 0..7 {
            add(&history, &format!("m{n}"), &reply("ok", ""), "a");
            add(&history, "elsewhere", &reply("ok", ""), "b");
        }

        let mut page = history.page("a", None, 3);
        let mut said = Vec::new();
        loop {
            said.splice(0..0, page.entries.iter().map(|e| e.said.clone()));
            let Some(before) = page.before() else { break };
            page = history.page("a", Some(before), 3);
        }

        assert_eq!(said, ["m0", "m1", "m2", "m3", "m4", "m5", "m6"]);

        let middle = history.forwards("a", page.entries[0].id + 1, None, 3);
        assert_eq!(middle.entries.iter().map(|e| e.said.as_str()).collect::<Vec<_>>(), ["m1", "m2", "m3"]);
        assert_eq!((middle.earlier, middle.later), (Some(1000.0), true));
        let to = middle.entries[1].id;
        let span = history.forwards("a", middle.entries[0].id, Some(to), 30);
        assert_eq!((span.entries.len(), span.later), (2, true));
        let rest = history.forwards("a", middle.entries[2].id + 1, None, 30);
        assert_eq!((rest.entries.len(), rest.later), (3, false));
        assert_eq!(history.page("a", None, 7).earlier, None);
        assert_eq!(history.page("a", None, 6).earlier, Some(1000.0));
    }

    #[test]
    fn what_saambha_sent_itself_isnt_read_back_but_holds_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);
        add_automatic(&history, "Run the job-search skill", "t1");

        assert_eq!(history.first_said("t1"), None);
        assert_eq!(history.first_reply("t1"), Some(("Found 2".into(), String::new())));
        assert_eq!(history.page("t1", None, 1).entries[0].said, "");
        assert_eq!(history.entries()[0].said, "Run the job-search skill");
    }

    #[test]
    fn a_conversations_summary_follows_its_exchanges() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);
        let first = history.asked("hi", false, "a");
        now.store(1060, Ordering::SeqCst);
        add(&history, "more", &reply("ok", ""), "a");
        let summary = |history: &ChatHistory| history.summaries().into_iter().next().unwrap();
        assert_eq!(summary(&history), Summary { session: "a".into(), title: String::new(), first_at: 1000.0, last_at: 1060.0, first_answered: false });

        history.answered("a", first, &reply("Hi", ""), Vec::new(), None);
        assert!(summary(&history).first_answered);
        assert_eq!(history.first_said("a").as_deref(), Some("hi"));
    }

    #[test]
    fn the_handoff_reads_back_from_the_latest_till_it_has_enough() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);
        for said in ["a1", "a2", "a3"] {
            add(&history, said, &reply("ok", ""), "a");
        }

        let mut read = Vec::new();
        history.backwards("a", |entry| {
            read.push(entry.said);
            read.len() < 2
        });

        assert_eq!(read, ["a3", "a2"]);
    }

    /// Keeps [said] and its [reply] at once: the exchange.
    fn add(history: &ChatHistory, said: &str, reply: &Reply, conversation: &str) -> i64 {
        let id = history.asked(said, false, conversation);
        history.answered(conversation, id, reply, Vec::new(), None);
        id
    }

    fn add_automatic(history: &ChatHistory, said: &str, conversation: &str) {
        let id = history.asked(said, true, conversation);
        history.answered(conversation, id, &self::reply("Found 2", ""), Vec::new(), None);
    }

    fn reply(summary: &str, details: &str) -> Reply {
        Reply { summary: summary.into(), details: details.into(), next: String::new(), branch: String::new() }
    }

    /// A history whose clock is moved on by hand, and the clock.
    fn history(dir: &tempfile::TempDir) -> (ChatHistory, Arc<AtomicU64>) {
        let now = Arc::new(AtomicU64::new(1000));
        let clock = now.clone();
        let tuning = Tuning { busy: Duration::from_secs(1), cache_kib: 64 };
        let history = open(&dir.path().join("history.jsonl"), &dir.path().join("history.jsonl.sqlite3"), &tuning,
                           move || clock.load(Ordering::SeqCst) as f64).unwrap();
        (history, now)
    }

    /// Each conversation, the latest first, with what was said in it.
    fn sessions(history: &ChatHistory) -> Vec<(String, Vec<String>)> {
        history.summaries().into_iter().map(|s| {
            let said = history.page(&s.session, None, 100).entries.into_iter().map(|e| e.said).collect();
            (s.session, said)
        }).collect()
    }

    fn owned(list: &[(&str, Vec<&str>)]) -> Vec<(String, Vec<String>)> {
        list.iter().map(|(session, said)| (session.to_string(), said.iter().map(|s| s.to_string()).collect())).collect()
    }

    #[test]
    fn a_reply_finds_what_it_answers_whatever_the_time() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);
        now.store(1_796_881_163, Ordering::SeqCst);

        add(&history, "hi", &reply("Hi", ""), "c1");

        assert_eq!(history.entries()[0].reply, "Hi");
    }

    #[test]
    fn nothing_said_yet() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);

        assert_eq!(history.entries(), []);
        assert!(history.summaries().is_empty());
        assert_eq!(history.page("c1", None, 30), Page::default());
        assert_eq!(history.first_said("c1"), None);
        assert_eq!(history.forwards("c1", 0, None, 30), Page::default());
    }

    #[test]
    fn keeps_the_steps_taken() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);

        let id = history.asked("play music", false, "s1");
        history.answered("s1", id, &reply("Playing", ""), vec!["skill spotify".into(), "bash: spotify play".into()], Some(Usage { cost_usd: 0.01, ..Usage::default() }));

        assert_eq!(history.entries()[0].steps, ["skill spotify", "bash: spotify play"]);
        assert_eq!(history.entries()[0].usage, Some(Usage { cost_usd: 0.01, ..Usage::default() }));
    }

    #[test]
    fn a_conversation_is_a_sessions_exchanges_and_the_latest_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);
        for (said, session) in [("a1", "a"), ("b1", "b"), ("a2", "a"), ("c1", "c"), ("b2", "b")] {
            add(&history, said, &reply("ok", ""), session);
            now.fetch_add(60, Ordering::SeqCst);
        }

        assert_eq!(sessions(&history), owned(&[("b", vec!["b1", "b2"]), ("c", vec!["c1"]), ("a", vec!["a1", "a2"])]));
    }

    #[test]
    fn a_conversations_entries_are_deleted_leaving_others_intact() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);
        add(&history, "a1", &reply("ok", ""), "a");
        now.store(1060, Ordering::SeqCst);
        add(&history, "b1", &reply("ok", ""), "b");
        now.store(1120, Ordering::SeqCst);
        add(&history, "a2", &reply("ok", ""), "a");

        assert!(!history.delete("missing"));
        assert!(history.delete("a"));
        assert_eq!(history.entries().iter().map(|e| e.said.as_str()).collect::<Vec<_>>(), ["b1"]);

        assert!(history.delete("b"));
        assert!(history.summaries().is_empty());
    }
}
