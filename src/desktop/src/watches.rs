//! Background commands being watched (`saambha watch <command>`), each stopped on its own without
//! affecting chat runs.

use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::status::{Status, Watching};

struct Entry {
    id: u64,
    conversation: String,
    command: String,
    stop: Arc<Notify>,
}

pub struct Watches {
    status: Arc<Status>,
    entries: Mutex<(u64, Vec<Entry>)>,
}

/// A watched command, for as long as it's held.
pub struct Watch {
    watches: Arc<Watches>,
    pub id: u64,
    pub stop: Arc<Notify>,
}

impl Watches {
    pub fn new(status: Arc<Status>) -> Arc<Watches> {
        Arc::new(Watches { status, entries: Mutex::default() })
    }

    /// Starts tracking a watched [command] for [conversation].
    pub fn start(self: &Arc<Self>, conversation: &str, command: &str) -> Watch {
        let stop = Arc::new(Notify::new());
        let id = {
            let mut entries = self.entries.lock().unwrap();
            entries.0 += 1;
            let id = entries.0;
            entries.1.push(Entry {
                id,
                conversation: conversation.to_string(),
                command: command.to_string(),
                stop: stop.clone(),
            });
            id
        };
        self.publish();
        Watch { watches: self.clone(), id, stop }
    }

    /// Stops only the watched command [id].
    pub fn stop(&self, id: u64) {
        if let Some(entry) = self.entries.lock().unwrap().1.iter().find(|entry| entry.id == id) {
            entry.stop.notify_one();
        }
    }

    fn publish(&self) {
        let watching = self.entries.lock().unwrap().1.iter()
            .map(|e| Watching { id: e.id, conversation: e.conversation.clone(), command: e.command.clone() })
            .collect();
        self.status.set_watching(watching);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.watches.entries.lock().unwrap().1.retain(|entry| entry.id != self.id);
        self.watches.publish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watches() -> (Arc<Status>, Arc<Watches>) {
        let status = Arc::new(Status::new(std::time::Duration::from_secs(5)));
        (status.clone(), Watches::new(status))
    }

    #[test]
    fn publishes_active_watches_until_each_ends() {
        let (status, watches) = watches();
        let a = watches.start("c1", "echo a");
        let b = watches.start("c1", "echo b");
        assert_eq!(status.activity().watching, [
            Watching { id: a.id, conversation: "c1".into(), command: "echo a".into() },
            Watching { id: b.id, conversation: "c1".into(), command: "echo b".into() },
        ]);

        drop(a);
        assert_eq!(status.activity().watching, [
            Watching { id: b.id, conversation: "c1".into(), command: "echo b".into() },
        ]);
        drop(b);
        assert!(status.activity().watching.is_empty());
    }

    #[tokio::test]
    async fn stops_only_the_watch_asked() {
        let (_, watches) = watches();
        let (a, b) = (watches.start("c1", "sleep 10"), watches.start("c1", "sleep 20"));
        let stopped = |w: &Watch| futures_util::FutureExt::now_or_never(w.stop.notified()).is_some();

        watches.stop(a.id);
        assert!(stopped(&a) && !stopped(&b));

        watches.stop(b.id);
        assert!(stopped(&b));
    }
}
