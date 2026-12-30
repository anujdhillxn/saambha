//! The commands run in the background (`"async": true`), by their ids: how each is going, what it came
//! to, and what stops it (specs/command.md).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::Notify;

/// How a command is going.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    /// Its reply, as a command run while the client waits returns it.
    Done(Value),
    Failed(String),
    Cancelled,
}

struct Entry {
    state: State,
    /// Whether it's a command on the desktop, which the desktop's stop stops.
    desktop: bool,
    stop: Arc<Notify>,
}

#[derive(Default)]
pub struct Commands {
    entries: Mutex<(u64, HashMap<String, Entry>)>,
}

impl Commands {
    /// A command started, on the [desktop] or not, that [stop] stops: its id.
    pub fn start(&self, desktop: bool, stop: Arc<Notify>) -> String {
        let mut entries = self.entries.lock().unwrap();
        entries.0 += 1;
        let id = format!("run-{}", entries.0);
        entries.1.insert(id.clone(), Entry { state: State::Running, desktop, stop });
        id
    }

    /// The command [id] came to [state], unless it was cancelled first: whether it did.
    pub fn finish(&self, id: &str, state: State) -> bool {
        let mut entries = self.entries.lock().unwrap();
        let running = entries.1.get_mut(id).filter(|entry| entry.state == State::Running);
        running.map(|entry| entry.state = state).is_some()
    }

    /// Stops the command [id] if it's running: whether there's one.
    pub fn cancel(&self, id: &str) -> bool {
        let mut entries = self.entries.lock().unwrap();
        let Some(entry) = entries.1.get_mut(id) else { return false };
        if entry.state == State::Running {
            entry.state = State::Cancelled;
            entry.stop.notify_one();
        }
        true
    }

    /// Stops the desktop's commands running, as its stop does.
    pub fn cancel_desktop(&self) {
        for entry in self.entries.lock().unwrap().1.values_mut().filter(|entry| entry.desktop && entry.state == State::Running) {
            entry.state = State::Cancelled;
            entry.stop.notify_one();
        }
    }

    /// The command [id] as GET /commands/{id} shows it, if there's one.
    pub fn get(&self, id: &str) -> Option<Value> {
        let entries = self.entries.lock().unwrap();
        Some(match &entries.1.get(id)?.state {
            State::Running => json!({"id": id, "status": "running"}),
            State::Done(result) => json!({"id": id, "status": "done", "result": result}),
            State::Failed(error) => json!({"id": id, "status": "failed", "error": error}),
            State::Cancelled => json!({"id": id, "status": "cancelled"}),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_runs_until_it_finishes_and_a_cancelled_one_stays_cancelled() {
        let commands = Commands::default();
        let (done, cancelled) = (commands.start(true, Arc::default()), commands.start(true, Arc::default()));
        assert_eq!(commands.get(&done), Some(json!({"id": done, "status": "running"})));

        assert!(commands.finish(&done, State::Done(json!({"text": "Hi"}))));
        assert!(commands.cancel(&cancelled));
        assert!(!commands.finish(&cancelled, State::Done(json!({"text": "Late"}))));
        assert!(commands.cancel(&done)); // already finished: left as it was

        assert_eq!(commands.get(&done), Some(json!({"id": done, "status": "done", "result": {"text": "Hi"}})));
        assert_eq!(commands.get(&cancelled), Some(json!({"id": cancelled, "status": "cancelled"})));
        assert_eq!(commands.get("run-99"), None);
        assert!(!commands.cancel("run-99"));
    }

    #[test]
    fn the_desktops_stop_cancels_only_its_commands() {
        let commands = Commands::default();
        let (desktop, other) = (commands.start(true, Arc::default()), commands.start(false, Arc::default()));

        commands.cancel_desktop();

        assert_eq!(commands.get(&desktop).unwrap()["status"], "cancelled");
        assert_eq!(commands.get(&other).unwrap()["status"], "running");
    }

    #[tokio::test]
    async fn cancelling_stops_the_command() {
        let commands = Commands::default();
        let stop = Arc::new(Notify::new());
        let id = commands.start(true, stop.clone());

        commands.cancel(&id);

        assert!(futures_util::FutureExt::now_or_never(stop.notified()).is_some());
    }
}
