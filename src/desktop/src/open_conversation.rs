//! The conversation open in the chat, which it keeps showing; a spoken command carries it on only while
//! it has been used lately.

use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use tokio::sync::watch;

pub struct OpenConversation {
    path: PathBuf,
    ttl: f64,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
    changed: watch::Sender<()>,
}

impl OpenConversation {
    /// Lets a spoken command carry the conversation on only within [ttl] seconds of when it was last opened
    /// or used, by [clock] (seconds since the epoch).
    pub fn new(path: PathBuf, ttl: f64, clock: impl Fn() -> f64 + Send + Sync + 'static) -> OpenConversation {
        OpenConversation { path, ttl, clock: Box::new(clock), changed: watch::Sender::default() }
    }

    /// Told each time one is opened or closed.
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// The conversation the chat shows, however long it has gone unused.
    pub fn shown(&self) -> Option<String> {
        Some(std::fs::read_to_string(&self.path).ok()?.trim().to_string()).filter(|id| !id.is_empty())
    }

    /// The conversation a spoken command carries on: the one shown, unless it has gone unused for a while
    /// (then the command starts a new one).
    pub fn get(&self) -> Option<String> {
        let saved = std::fs::metadata(&self.path).ok()?.modified().ok()?;
        let saved = saved.duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
        if (self.clock)() - saved > self.ttl {
            log::info!("The conversation went unused for {}s: a command starts a new one", self.ttl);
            return None;
        }
        self.shown()
    }

    pub fn open(&self, conversation: &str) {
        // Swapped in whole, as the chat reads it any time: written in place, it'd be empty for a moment.
        let dir = self.path.parent().expect("a file in a folder");
        let saved = std::fs::create_dir_all(dir).and_then(|_| tempfile::NamedTempFile::new_in(dir))
            .and_then(|mut file| std::io::Write::write_all(&mut file, conversation.as_bytes()).map(|_| file))
            .and_then(|file| file.persist(&self.path).map(|_| ()).map_err(|e| e.error));
        if let Err(e) = saved {
            log::error!("Can't keep the open conversation in {}: {e}", self.path.display());
        }
        self.changed.send_replace(());
    }

    /// Closes the open conversation: the chat shows New conversation, and the next command starts one.
    pub fn close(&self) {
        let _ = std::fs::remove_file(&self.path);
        self.changed.send_replace(());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::SystemTime;

    use super::*;

    fn now() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
    }

    fn open(dir: &tempfile::TempDir, clock: Arc<AtomicU64>) -> OpenConversation {
        OpenConversation::new(dir.path().join("saambha/conversation"), 3600.0, move || clock.load(Ordering::SeqCst) as f64)
    }

    #[test]
    fn none_is_open_at_first() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(open(&dir, Arc::new(AtomicU64::new(now()))).get(), None);
    }

    #[test]
    fn the_conversation_opened_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let open = open(&dir, Arc::new(AtomicU64::new(now())));

        open.open("c1");

        assert_eq!(open.get().as_deref(), Some("c1"));
    }

    #[test]
    fn one_unused_for_a_while_is_not_carried_on_but_still_shown() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicU64::new(now()));
        let open = open(&dir, clock.clone());
        open.open("c1");

        clock.store(now() + 3601, Ordering::SeqCst);

        assert_eq!(open.get(), None);
        assert_eq!(open.shown().as_deref(), Some("c1"));
        assert_eq!(open.shown().as_deref(), Some("c1"));
    }

    #[test]
    fn opening_one_again_never_shows_none_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let open = Arc::new(open(&dir, Arc::new(AtomicU64::new(now()))));
        open.open("c1");
        let writer = { let open = open.clone(); std::thread::spawn(move || for _ in 0..2000 { open.open("c1") }) };

        while !writer.is_finished() {
            assert_eq!(open.shown().as_deref(), Some("c1"));
        }
        writer.join().unwrap();
    }

    #[test]
    fn a_closed_conversation_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let open = open(&dir, Arc::new(AtomicU64::new(now())));
        open.open("c1");

        open.close();

        assert_eq!((open.get(), open.shown()), (None, None));
    }
}
