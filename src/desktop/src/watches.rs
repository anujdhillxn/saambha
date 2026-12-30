//! Background commands being watched (`saambha watches start <command>`), each stopped on its own without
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
    show: Box<dyn Fn(Vec<Watching>) + Send + Sync>,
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
        Arc::new(Watches { show: Box::new(move |watching| status.set_watching(watching)), entries: Mutex::default() })
    }

    /// Starts tracking a watched [command] for [conversation].
    pub fn start(self: &Arc<Self>, conversation: &str, command: &str) -> Watch {
        let stop = Arc::new(Notify::new());
        let mut entries = self.entries.lock().unwrap();
        entries.0 += 1;
        let id = entries.0;
        entries.1.push(Entry {
            id,
            conversation: conversation.to_string(),
            command: command.to_string(),
            stop: stop.clone(),
        });
        self.publish(&entries.1);
        Watch { watches: self.clone(), id, stop }
    }

    /// Stops only the watched command [id]: whether there's one.
    pub fn stop(&self, id: u64) -> bool {
        let mut entries = self.entries.lock().unwrap();
        let Some(at) = entries.1.iter().position(|entry| entry.id == id) else { return false };
        entries.1.remove(at).stop.notify_one();
        self.publish(&entries.1);
        true
    }

    /// Called with [entries] still locked, so that snapshots are published in the order of the changes.
    fn publish(&self, entries: &[Entry]) {
        let watching = entries.iter()
            .map(|e| Watching { id: e.id, conversation: e.conversation.clone(), command: e.command.clone() })
            .collect();
        (self.show)(watching);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut entries = self.watches.entries.lock().unwrap();
        entries.1.retain(|entry| entry.id != self.id);
        self.watches.publish(&entries.1);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Weak, mpsc};

    use super::*;

    fn watches() -> (Arc<Status>, Arc<Watches>) {
        let status = Arc::new(Status::new());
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

        assert!(watches.stop(a.id));
        assert!(stopped(&a) && !stopped(&b));
        assert!(!watches.stop(a.id), "it's gone already");

        assert!(watches.stop(b.id));
        assert!(stopped(&b));
    }

    /// Makes [change] to a watched "first", with another watch starting on another thread between [change]'s
    /// snapshot being taken and shown: the commands shown in the end.
    fn shown_after_racing(change: fn(&Arc<Watches>, Watch) -> Vec<Watch>) -> Vec<String> {
        let shown = Arc::new(Mutex::new(Vec::new()));
        let racing = Arc::new(AtomicBool::new(false));
        let (rivals, rival) = mpsc::channel();
        let watches = Arc::new_cyclic(|watches: &Weak<Watches>| {
            let (watches, shown, racing) = (watches.clone(), shown.clone(), racing.clone());
            let show = move |watching| {
                if racing.swap(false, Ordering::SeqCst) {
                    let watches = watches.upgrade().unwrap();
                    // Waiting for a rival that the lock keeps out would never end.
                    let let_in = watches.entries.try_lock().is_ok();
                    let rival = std::thread::spawn(move || watches.start("c1", "rival"));
                    while let_in && !rival.is_finished() {
                        std::thread::yield_now();
                    }
                    rivals.send(rival).unwrap();
                }
                *shown.lock().unwrap() = watching;
            };
            Watches { show: Box::new(show), entries: Mutex::default() }
        });
        let first = watches.start("c1", "first");

        racing.store(true, Ordering::SeqCst);
        let _held = change(&watches, first);
        let _rival = rival.recv().unwrap().join().unwrap();

        let shown = shown.lock().unwrap();
        shown.iter().map(|watching: &Watching| watching.command.clone()).collect()
    }

    #[test]
    fn a_change_racing_a_start_never_shows_an_older_snapshot_over_it() {
        let after_start = shown_after_racing(|watches, first| vec![first, watches.start("c1", "second")]);
        assert_eq!(after_start, ["first", "second", "rival"]);

        let after_stop = shown_after_racing(|watches, first| {
            watches.stop(first.id);
            vec![first]
        });
        assert_eq!(after_stop, ["rival"]);

        let after_finish = shown_after_racing(|_, first| {
            drop(first);
            Vec::new()
        });
        assert_eq!(after_finish, ["rival"]);
    }
}
