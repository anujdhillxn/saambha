//! The chat history: each command, kept as it's sent, and Saambha's reply once it comes, with the
//! conversation it's in, one JSON object per line.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::agent::Usage;
use crate::agent::reply::Reply;

/// A command and its reply (none yet while it runs). Lines written before conversations were kept have
/// none, and mark where a new one started instead.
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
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
    #[serde(default, skip_serializing)]
    pub new_conversation: bool,
}

impl Entry {
    pub fn exchange(time: f64, said: &str, reply: &str, details: &str, session: &str) -> Entry {
        Entry { time, said: said.into(), reply: reply.into(), details: details.into(), session: session.into(), automatic: false, next: String::new(), steps: Vec::new(), usage: None, new_conversation: false }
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
    writing: std::sync::Mutex<()>,
}

impl ChatHistory {
    pub fn new(path: PathBuf, clock: impl Fn() -> f64 + Send + Sync + 'static) -> ChatHistory {
        ChatHistory { path, clock: Box::new(clock), writing: std::sync::Mutex::new(()) }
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
        let Ok(text) = std::fs::read_to_string(&self.path) else { return Vec::new() };
        text.lines().filter_map(read).filter(|entry| !entry.new_conversation).collect()
    }

    /// The conversations, the latest first. Lines from before conversations were kept form conversations
    /// between their new-conversation marks, each with an id of its own (the harnesses won't know them).
    pub fn conversations(&self) -> Vec<Conversation> {
        let Ok(text) = std::fs::read_to_string(&self.path) else { return Vec::new() };
        let mut conversations: Vec<Conversation> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut unkept: Option<String> = None;
        for entry in text.lines().filter_map(read) {
            if entry.new_conversation {
                unkept = None;
                continue;
            }
            let session = match entry.session.as_str() {
                "" => unkept.get_or_insert_with(|| format!("history-{}", entry.time as i64)).clone(),
                session => session.to_string(),
            };
            let at = *index.entry(session.clone()).or_insert_with(|| {
                conversations.push(Conversation { session, entries: Vec::new() });
                conversations.len() - 1
            });
            conversations[at].entries.push(entry);
        }
        conversations.sort_by(|a, b| b.entries.last().unwrap().time.total_cmp(&a.entries.last().unwrap().time));
        conversations
    }

    /// Copies the conversation [from] as [to]'s beginning: a branch of it.
    pub fn branch(&self, from: &str, to: &str) {
        for entry in self.entries().into_iter().filter(|entry| entry.session == from) {
            self.write(&Entry { session: to.into(), ..entry });
        }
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
            let Some(mut entry) = read(line).filter(|entry| !entry.new_conversation) else { return line.to_string() };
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
fn read(line: &str) -> Option<Entry> {
    match serde_json::from_str(line.trim_matches('\0')) {
        Ok(entry) => Some(entry),
        Err(_) => {
            log::warn!("Leaving out a line of the chat history that can't be read: {:?}", line.chars().take(200).collect::<String>());
            None
        }
    }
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
    fn nothing_said_yet() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(history(&dir).0.entries(), []);
        assert_eq!(history(&dir).0.conversations(), []);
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
    fn lines_from_before_sessions_are_conversations_between_their_marks() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = history(&dir);
        std::fs::create_dir_all(dir.path().join("saambha")).unwrap();
        std::fs::write(dir.path().join("saambha/history.jsonl"), concat!(
            r#"{"time": 1.5, "said": "play music", "reply": "Playing"}"#, "\n",
            r#"{"time": 2.5, "said": "merge?", "reply": "Merge.", "details": "More."}"#, "\n",
            r#"{"time": 3.5, "new_conversation": true}"#, "\n",
            r#"{"time": 4.5, "said": "louder", "reply": "Done"}"#, "\n",
        )).unwrap();
        add(&history, "hi", false, &reply("Hi", ""), "s1", Vec::new(), None);

        assert_eq!(history.entries()[..2], [Entry::exchange(1.5, "play music", "Playing", "", ""), Entry::exchange(2.5, "merge?", "Merge.", "More.", "")]);
        assert_eq!(sessions(&history.conversations()), [("s1", vec!["hi"]), ("history-4", vec!["louder"]), ("history-1", vec!["play music", "merge?"])]);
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
}
