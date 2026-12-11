//! The agent runs going on: the user's commands and tasks, each in its conversation, each stopped on its
//! own.

use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::status::Status;

struct Entry {
    id: u64,
    conversation: String,
    /// Whether it's the user's command, which the hotkey's and API's stop cut off; tasks run on.
    command: bool,
    stop: Arc<Notify>,
}

pub struct Runs {
    status: Arc<Status>,
    entries: Mutex<(u64, Vec<Entry>)>,
}

/// A run, for as long as it's held.
pub struct Run {
    runs: Arc<Runs>,
    id: u64,
    pub stop: Arc<Notify>,
}

impl Runs {
    pub fn new(status: Arc<Status>) -> Arc<Runs> {
        Arc::new(Runs { status, entries: Mutex::default() })
    }

    /// Starts a run in [conversation].
    pub fn start(self: &Arc<Self>, conversation: &str, command: bool) -> Run {
        let stop = Arc::new(Notify::new());
        let id = {
            let mut entries = self.entries.lock().unwrap();
            entries.0 += 1;
            let id = entries.0;
            entries.1.push(Entry { id, conversation: conversation.to_string(), command, stop: stop.clone() });
            id
        };
        self.publish();
        Run { runs: self.clone(), id, stop }
    }

    /// Stops the runs in [conversation].
    pub fn stop_in(&self, conversation: &str) {
        self.stop_where(|entry| entry.conversation == conversation);
    }

    /// Stops the user's commands.
    pub fn stop_commands(&self) {
        self.stop_where(|entry| entry.command);
    }

    fn stop_where(&self, which: impl Fn(&Entry) -> bool) {
        // a permit, so a run between two asks (a reply sent back to fix) still stops
        self.entries.lock().unwrap().1.iter().filter(|entry| which(entry)).for_each(|entry| entry.stop.notify_one());
    }

    /// The conversations with a run going on.
    fn publish(&self) {
        let mut conversations: Vec<String> = self.entries.lock().unwrap().1.iter().map(|entry| entry.conversation.clone()).collect();
        conversations.sort();
        conversations.dedup();
        self.status.set_running(conversations);
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.runs.entries.lock().unwrap().1.retain(|entry| entry.id != self.id);
        self.runs.publish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs() -> (Arc<Status>, Arc<Runs>) {
        let status = Arc::new(Status::new(std::time::Duration::from_secs(5)));
        (status.clone(), Runs::new(status))
    }

    #[test]
    fn lists_the_conversations_running_until_each_run_ends() {
        let (status, runs) = runs();
        let task = runs.start("t1", false);
        let command = runs.start("c1", true);
        assert_eq!(status.activity().running, ["c1", "t1"]);

        drop(task);
        assert_eq!(status.activity().running, ["c1"]);
        drop(command);
        assert!(status.activity().running.is_empty());
    }

    #[tokio::test]
    async fn stops_only_the_runs_asked() {
        let (_, runs) = runs();
        let (task, command) = (runs.start("t1", false), runs.start("c1", true));
        let stopped = |run: &Run| futures_util::FutureExt::now_or_never(run.stop.notified()).is_some();

        runs.stop_commands();
        assert!(stopped(&command) && !stopped(&task));

        runs.stop_in("t1");
        assert!(stopped(&task));
    }
}
