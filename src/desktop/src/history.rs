//! The chat history: each command, kept as it's sent, and Saambha's reply once it comes, with the
//! conversation it's in, one JSON object per line.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::agent::Usage;
use crate::agent::reply::Reply;

/// A command and its reply (none yet while it runs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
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
    /// The title the model gave the conversation, kept on its first exchange.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The conversation this exchange was had in, if it's a copy made by branching.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub origin: String,
}

impl Entry {
    pub fn exchange(time: f64, said: &str, reply: &str, details: &str, session: &str) -> Entry {
        Entry { time, said: said.into(), reply: reply.into(), details: details.into(), session: session.into(), automatic: false, next: String::new(), steps: Vec::new(), usage: None, title: String::new(), origin: String::new() }
    }
}

/// A conversation's exchanges, oldest first, and its id (its [session] in the history).
#[derive(Clone, Debug, PartialEq)]
pub struct Conversation {
    pub session: String,
    pub entries: Vec<Entry>,
}

pub struct ChatHistory {
    path: PathBuf,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
    /// Held while the file is written, so an exchange added isn't lost to an entry being changed.
    writing: Mutex<()>,
    /// The entries and grouped conversations as last read, and the file's size and time then: tasks
    /// run as processes of their own and write to the file too, so it's read again when either changes.
    read: Mutex<Option<(Stamp, Cached)>>,
}

#[derive(Clone)]
struct Cached {
    entries: Arc<Vec<Entry>>,
    conversations: Arc<Vec<Conversation>>,
}

/// A file's size and when it was last changed.
type Stamp = (u64, SystemTime);

impl ChatHistory {
    pub fn new(path: PathBuf, clock: impl Fn() -> f64 + Send + Sync + 'static) -> ChatHistory {
        ChatHistory { path, clock: Box::new(clock), writing: Mutex::new(()), read: Mutex::new(None) }
    }

    /// Keeps [said] (the user's, or Saambha's own if [automatic]) as it's sent in [conversation]: its time,
    /// which answered() goes by.
    pub fn asked(&self, said: &str, automatic: bool, conversation: &str) -> f64 {
        let time = (self.clock)();
        self.write(&Entry { automatic, ..Entry::exchange(time, said, "", "", conversation) });
        time
    }

    /// Keeps [reply] to what was asked at [time] in [conversation], and the [steps] and [usage] it took.
    pub fn answered(&self, conversation: &str, time: f64, reply: &Reply, steps: Vec<String>, usage: Option<Usage>) {
        let mut answer = Some((reply, steps, usage));
        let kept = self.rewrite(|entry| {
            if entry.session != conversation || entry.time != time {
                return false;
            }
            let Some((reply, steps, usage)) = answer.take() else { return false };
            (entry.reply, entry.details, entry.next, entry.steps, entry.usage) = (reply.summary.clone(), reply.details.clone(), reply.next.clone(), steps, usage);
            true
        });
        if !kept {
            log::warn!("Not keeping the reply in the history: what it answers isn't there");
        }
    }

    /// Every exchange, oldest first.
    pub fn entries(&self) -> Vec<Entry> {
        self.cached().entries.as_ref().clone()
    }

    /// The entries and grouped conversations, read again only if the file has changed since it was last.
    fn cached(&self) -> Cached {
        let stamp = std::fs::metadata(&self.path).ok().and_then(|meta| Some((meta.len(), meta.modified().ok()?)));
        let mut read = self.read.lock().unwrap();
        if let (Some(stamp), Some((last, cached))) = (stamp, read.as_ref()) && stamp == *last {
            return cached.clone();
        }
        let entries: Vec<Entry> = std::fs::read_to_string(&self.path).map(|text| text.lines().filter_map(read_line).collect()).unwrap_or_default();
        let conversations = Arc::new(group(&entries));
        let cached = Cached { entries: Arc::new(entries), conversations };
        *read = stamp.map(|stamp| (stamp, cached.clone()));
        cached
    }

    /// The conversations, the latest first, shared from the cache until the file changes.
    pub fn conversations(&self) -> Arc<Vec<Conversation>> {
        self.cached().conversations
    }

    /// Copies the conversation [from], with its title, as [to]'s beginning: a branch of it.
    pub fn branch(&self, from: &str, to: &str) {
        for entry in self.entries().into_iter().filter(|entry| entry.session == from) {
            let origin = if entry.origin.is_empty() { from.into() } else { entry.origin };
            self.write(&Entry { session: to.into(), origin, ..entry });
        }
    }

    /// Titles [conversation] [title], and the branches copied from it since: on the first exchange of
    /// each, had in [conversation].
    pub fn titled(&self, conversation: &str, title: &str) {
        let mut begun = std::collections::HashSet::new();
        let kept = self.rewrite(|entry| {
            let first = begun.insert(entry.session.clone());
            let had_in = if entry.origin.is_empty() { &entry.session } else { &entry.origin };
            if !first || had_in != conversation {
                return false;
            }
            entry.title = title.into();
            true
        });
        if !kept {
            log::warn!("Not keeping the conversation's title: what it's from isn't there");
        }
    }

    /// Erases every exchange of [session] from the history: whether any were removed.
    pub fn delete(&self, session: &str) -> bool {
        let _writing = self.writing.lock().unwrap();
        let Ok(text) = std::fs::read_to_string(&self.path) else { return false };
        let mut removed = false;
        let lines: Vec<&str> = text.lines().filter(|line| {
            let matches = read_line(line).is_some_and(|entry| entry.session == session);
            if matches {
                removed = true;
            }
            !matches
        }).collect();
        if !removed {
            return false;
        }
        let body = if lines.is_empty() { String::new() } else { lines.join("\n") + "\n" };
        let rewritten = self.path.with_extension("jsonl.new");
        let written = std::fs::write(&rewritten, body).and_then(|()| std::fs::rename(&rewritten, &self.path));
        if let Err(e) = written {
            log::error!("Can't delete {session} from the chat history in {}: {e}", self.path.display());
            return false;
        }
        *self.read.lock().unwrap() = None;
        true
    }

    /// Changes the details of the exchange at [time] in [session] with [change] (None: leave them): whether
    /// it did.
    pub fn change_details(&self, session: &str, time: f64, change: impl FnOnce(&str) -> Option<String>) -> bool {
        let mut change = Some(change);
        self.rewrite(|entry| {
            if entry.session != session || entry.time != time {
                return false;
            }
            let Some(details) = change.take().and_then(|change| change(&entry.details)) else { return false };
            entry.details = details;
            true
        })
    }

    /// Rewrites the history with each entry as [change] leaves it, if it changed any (said by returning
    /// true): whether it did.
    fn rewrite(&self, mut change: impl FnMut(&mut Entry) -> bool) -> bool {
        let _writing = self.writing.lock().unwrap();
        let Ok(text) = std::fs::read_to_string(&self.path) else { return false };
        let mut changed = false;
        let lines: Vec<String> = text.lines().map(|line| {
            let Some(mut entry) = read_line(line) else { return line.to_string() };
            if !change(&mut entry) {
                return line.to_string();
            }
            changed = true;
            serde_json::to_string(&entry).expect("an entry as JSON")
        }).collect();
        if !changed {
            return false;
        }
        let rewritten = self.path.with_extension("jsonl.new");
        let written = std::fs::write(&rewritten, lines.join("\n") + "\n").and_then(|()| std::fs::rename(&rewritten, &self.path));
        if let Err(e) = written {
            log::error!("Can't change the chat history in {}: {e}", self.path.display());
            return false;
        }
        true
    }

    fn write(&self, entry: &Entry) {
        let _writing = self.writing.lock().unwrap();
        let written = (|| {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let mut file = OpenOptions::new().create(true).append(true).open(&self.path)?;
            writeln!(file, "{}", serde_json::to_string(entry).expect("an entry as JSON"))?;
            file.sync_all() // on disk before, say, the command that shuts the PC down
        })();
        if let Err(e) = written {
            log::error!("Can't write the chat history to {}: {e}", self.path.display());
        }
    }
}

/// The entry on [line], or None if it can't be read. A crash mid-write can leave a line padded with
/// NUL bytes, ahead of the entry.
fn read_line(line: &str) -> Option<Entry> {
    match serde_json::from_str(line.trim_matches('\0')) {
        Ok(entry) => Some(entry),
        Err(_) => {
            log::warn!("Leaving out a line of the chat history that can't be read: {:?}", line.chars().take(200).collect::<String>());
            None
        }
    }
}

fn group(entries: &[Entry]) -> Vec<Conversation> {
    let mut conversations: Vec<Conversation> = Vec::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    for entry in entries {
        let at = *index.entry(entry.session.as_str()).or_insert_with(|| {
            conversations.push(Conversation { session: entry.session.clone(), entries: Vec::new() });
            conversations.len() - 1
        });
        conversations[at].entries.push(entry.clone());
    }
    conversations.sort_by(|a, b| b.entries.last().unwrap().time.total_cmp(&a.entries.last().unwrap().time));
    conversations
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
        add(&history, "jobs", false, &reply("", "before"), "s1", Vec::new(), None);
        now.store(2000, Ordering::SeqCst);
        add(&history, "more", false, &reply("", "other"), "s1", Vec::new(), None);

        assert!(history.change_details("s1", 1000.0, |details| Some(format!("{details}, after"))));
        assert!(!history.change_details("s1", 3000.0, |_| Some("none".into())));
        assert!(!history.change_details("s2", 2000.0, |_| Some("none".into())));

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
        assert_eq!(history.entries()[0], Entry::exchange(1000.0, "play music", "", "", "c1"));

        history.answered("c1", asked, &reply("Playing", "More."), vec!["skill spotify".into()], None);
        history.answered("c1", other, &reply("Not this one", ""), Vec::new(), None);

        assert_eq!(history.entries()[0], Entry { steps: vec!["skill spotify".into()], ..Entry::exchange(1000.0, "play music", "Playing", "More.", "c1") });
        assert_eq!(history.entries()[1], Entry::exchange(1060.0, "louder", "", "", "c2"));
    }

    #[test]
    fn a_branch_starts_with_its_conversation_and_goes_its_own_way() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);
        add(&history, "a1", false, &reply("ok", "before"), "a", Vec::new(), None);
        add(&history, "b1", false, &reply("ok", ""), "b", Vec::new(), None);

        history.branch("a", "c");
        now.store(2000, Ordering::SeqCst);
        add(&history, "c2", false, &reply("ok", ""), "c", Vec::new(), None);
        history.change_details("c", 1000.0, |_| Some("ticked".into()));

        assert_eq!(sessions(&history.conversations()), [("c", vec!["a1", "c2"]), ("a", vec!["a1"]), ("b", vec!["b1"])]);
        let details: Vec<(String, String)> = history.entries().into_iter().map(|e| (e.session, e.details)).collect();
        assert_eq!(details[0], ("a".into(), "before".into()));
        assert_eq!(details[2], ("c".into(), "ticked".into()));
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

        let reread = ChatHistory::new(dir.path().join("saambha/history.jsonl"), || 0.0);
        let titles: Vec<(String, String)> = reread.entries().into_iter().filter(|e| !e.title.is_empty()).map(|e| (e.session, e.said)).collect();
        let first = |session: &str| (session.to_string(), "play some music".to_string());
        assert_eq!(titles, [first("a"), first("b"), first("c"), first("e")]);
    }

    /// Keeps [said] and its [reply] at once.
    fn add(history: &ChatHistory, said: &str, automatic: bool, reply: &Reply, conversation: &str, steps: Vec<String>, usage: Option<Usage>) {
        let time = history.asked(said, automatic, conversation);
        history.answered(conversation, time, reply, steps, usage);
    }

    fn reply(summary: &str, details: &str) -> Reply {
        Reply { summary: summary.into(), details: details.into(), next: String::new(), branch: String::new() }
    }

    /// A history whose clock is moved on by hand, and the clock.
    fn history(dir: &tempfile::TempDir) -> (ChatHistory, Arc<AtomicU64>) {
        let now = Arc::new(AtomicU64::new(1000));
        let clock = now.clone();
        (ChatHistory::new(dir.path().join("saambha/history.jsonl"), move || clock.load(Ordering::SeqCst) as f64), now)
    }

    fn sessions(conversations: &[Conversation]) -> Vec<(&str, Vec<&str>)> {
        conversations.iter().map(|c| (c.session.as_str(), c.entries.iter().map(|e| e.said.as_str()).collect())).collect()
    }

    #[test]
    fn a_reply_finds_what_it_answers_whatever_the_time() {
        let dir = tempfile::tempdir().unwrap();
        let history = ChatHistory::new(dir.path().join("history.jsonl"), || 1_796_881_163.739_027_5);

        let time = history.asked("hi", false, "c1");
        history.answered("c1", time, &reply("Hi", ""), Vec::new(), None);

        assert_eq!(history.entries()[0].reply, "Hi");
    }

    #[test]
    fn what_another_process_writes_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let (chat, _) = history(&dir);
        let (task, _) = history(&dir); // a task's process, with the same file
        add(&chat, "hi", false, &reply("Hi", ""), "c1", Vec::new(), None);
        assert_eq!(sessions(&chat.conversations()), [("c1", vec!["hi"])]);

        add(&task, "jobs", true, &reply("", "None new"), "t1", Vec::new(), None);
        task.change_details("t1", 1000.0, |_| Some("Two new".into()));

        let details: Vec<String> = chat.entries().into_iter().map(|e| e.details).collect();
        assert_eq!(details, ["", "Two new"]);
    }

    #[test]
    fn nothing_said_yet() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(history(&dir).0.entries(), []);
        assert!(history(&dir).0.conversations().is_empty());
    }

    #[test]
    fn conversations_reuses_the_cached_arc_until_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);
        history.asked("hi", false, "c1");

        let first = history.conversations();
        let second = history.conversations();
        assert!(Arc::ptr_eq(&first, &second));

        history.asked("more", false, "c1");
        let third = history.conversations();
        assert!(!Arc::ptr_eq(&first, &third));
        assert_eq!(third[0].entries.len(), 2);
    }

    #[test]
    fn keeps_the_steps_taken() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);

        add(&history, "play music", false, &reply("Playing", ""), "s1", vec!["skill spotify".into(), "bash: spotify play".into()], Some(Usage { cost_usd: 0.01, ..Usage::default() }));

        assert_eq!(history.entries()[0].steps, ["skill spotify", "bash: spotify play"]);
        assert_eq!(history.entries()[0].usage, Some(Usage { cost_usd: 0.01, ..Usage::default() }));
    }

    #[test]
    fn keeps_what_was_said_the_reply_and_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);

        add(&history, "play music", false, &reply("Playing Enter Hallownest", ""), "s1", Vec::new(), None);
        now.store(1060, Ordering::SeqCst);
        add(&history, "say \"hi\"\nthen stop", false, &reply("Hi", "It said hi."), "s1", Vec::new(), None);

        assert_eq!(history.entries(), [
            Entry::exchange(1000.0, "play music", "Playing Enter Hallownest", "", "s1"),
            Entry::exchange(1060.0, "say \"hi\"\nthen stop", "Hi", "It said hi.", "s1"),
        ]);
    }

    #[test]
    fn a_conversation_is_a_sessions_exchanges_and_the_latest_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);
        for (said, session) in [("a1", "a"), ("b1", "b"), ("a2", "a"), ("c1", "c"), ("b2", "b")] {
            add(&history, said, false, &reply("ok", ""), session, Vec::new(), None);
            now.fetch_add(60, Ordering::SeqCst);
        }

        assert_eq!(sessions(&history.conversations()), [("b", vec!["b1", "b2"]), ("c", vec!["c1"]), ("a", vec!["a1", "a2"])]);
    }

    #[test]
    fn an_entry_a_crash_left_padded_with_nothing_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);
        add(&history, "play music", false, &reply("Playing", ""), "s1", Vec::new(), None);
        let path = dir.path().join("saambha/history.jsonl");
        std::fs::write(&path, "\0".repeat(125) + &std::fs::read_to_string(&path).unwrap()).unwrap();

        assert_eq!(history.entries(), [Entry::exchange(1000.0, "play music", "Playing", "", "s1")]);
    }

    #[test]
    fn a_line_that_cant_be_read_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);
        add(&history, "play music", false, &reply("Playing", ""), "s1", Vec::new(), None);
        let path = dir.path().join("saambha/history.jsonl");
        std::fs::write(&path, std::fs::read_to_string(&path).unwrap() + "{\"time\": 1, \"sa\n").unwrap();
        add(&history, "louder", false, &reply("Done", ""), "s1", Vec::new(), None);

        assert_eq!(history.entries().iter().map(|e| e.said.as_str()).collect::<Vec<_>>(), ["play music", "louder"]);
    }

    #[test]
    fn a_conversations_entries_are_deleted_leaving_others_intact() {
        let dir = tempfile::tempdir().unwrap();
        let (history, now) = history(&dir);
        add(&history, "a1", false, &reply("ok", ""), "a", Vec::new(), None);
        now.store(1060, Ordering::SeqCst);
        add(&history, "b1", false, &reply("ok", ""), "b", Vec::new(), None);
        now.store(1120, Ordering::SeqCst);
        add(&history, "a2", false, &reply("ok", ""), "a", Vec::new(), None);

        assert!(!history.delete("missing"));
        assert!(history.delete("a"));
        assert_eq!(sessions(&history.conversations()), [("b", vec!["b1"])]);

        assert!(history.delete("b"));
        assert!(history.conversations().is_empty());
    }
}
