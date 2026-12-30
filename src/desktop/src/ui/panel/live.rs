//! Follows the file of a live ref (see refs) while it's drawn, and keeps what it comes to hold.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{gio, glib};
use json_blocks::Slot;
use json_blocks_gtk::SlotHandle;

use crate::refs::{self, Reply, Source};
use crate::ui::server::Server;

/// The least time between two changes to a file told of, in ms: GLib's own, 800, shows.
const RATE_LIMIT: i32 = 20;

/// Reads the file [source] is, each time it changes, till [handle]'s slot is no longer drawn: what's valid
/// is drawn there, then kept by [keeper]. Changes while it's being read are read once, after.
pub(super) fn follow(source: Source, handle: SlotHandle, keeper: Rc<Keeper>) {
    let Source { path, modified, .. } = source;
    // Told of a file renamed onto it too, as it's its folder that's watched.
    let monitor = gio::File::for_path(&path).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
    let monitor = match monitor {
        Ok(monitor) => monitor,
        Err(e) => return log::warn!("Can't follow {path}: {e}"),
    };
    monitor.set_rate_limit(RATE_LIMIT);
    let changed = Rc::new(tokio::sync::Notify::new());
    monitor.connect_changed(glib::clone!(#[strong] changed, move |_, _, _, _| changed.notify_one()));
    if refs::modified(&path).is_some_and(|now| now != modified) {
        changed.notify_one(); // while it wasn't drawn
    }
    let handle = Rc::new(handle);
    let reading = glib::spawn_future_local(glib::clone!(#[strong] handle, async move {
        loop {
            changed.notified().await;
            match keeper.server.read_ref(&path).await {
                Ok(slot) => {
                    handle.refill(&slot);
                    // Apart from the reading, so the next change isn't drawn only once this one's kept.
                    if keeper.add(handle.path(), slot) {
                        glib::spawn_future_local(keeper.clone().keep());
                    }
                }
                Err(why) => log::debug!("Keeping what a live ref showed: {why}"),
            }
        }
    }));
    handle.connect_gone(move || {
        monitor.cancel();
        reading.abort();
    });
}

/// Keeps the reply [exchange] in [session] in the history as it's used and its live refs' files change, and
/// tells [changed] its details then, never older ones than it was told.
pub(super) struct Keeper {
    server: Server,
    session: String,
    exchange: i64,
    reply: Arc<Reply>,
    /// Whether keep is running.
    keeping: Cell<bool>,
    /// Whether there's been more to keep since it last began a write.
    more: Cell<bool>,
    changed: Box<dyn Fn(String)>,
}

impl Keeper {
    pub fn new(server: Server, session: &str, exchange: i64, changed: impl Fn(String) + 'static) -> Rc<Keeper> {
        let reply = server.services.replies.get(exchange);
        Rc::new(Keeper { server, session: session.into(), exchange, reply, keeping: Cell::new(false), more: Cell::new(false), changed: Box::new(changed) })
    }

    pub fn set_done(&self, path: &[usize], done: bool) {
        if let Some(details) = self.server.services.set_done(&self.session, self.exchange, path, done) {
            (self.changed)(details);
        }
    }

    /// The answer to send as the user's command, if [chosen] is one to the choices at [path].
    pub fn choose(&self, path: &[usize], chosen: &[String]) -> Option<String> {
        let (details, answer) = self.server.services.choose(&self.session, self.exchange, path, chosen)?;
        (self.changed)(details);
        Some(answer)
    }

    /// Has [slot], drawn at [path], to keep: whether keep is to be run for it, as it isn't already.
    fn add(&self, path: &[usize], slot: Slot) -> bool {
        self.reply.add(path, slot);
        self.more.set(true);
        !self.keeping.replace(true)
    }

    /// Keeps what's to be, and all that comes meanwhile in one write after. What can't be kept (its
    /// conversation is deleted, say) is left for the next write there's a reason for.
    async fn keep(self: Rc<Self>) {
        while self.more.replace(false) {
            if let Some(details) = self.server.keep(&self.session, self.exchange).await {
                (self.changed)(details);
            }
        }
        self.keeping.set(false);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::pin::pin;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use futures_util::poll;
    use json_blocks::{Component, saved};
    use serde_json::json;
    use tokio::runtime::{Builder, Handle};

    use super::*;
    use crate::services::fakes::{World, world};

    const LONGEST: Duration = Duration::from_secs(5);

    /// A live ref's slot at [path], holding a check of [text].
    fn slot(path: &str, text: &str) -> Slot {
        let json = json!({"type": "ref", "path": path, "live": true, "modified": 1, "snapshot": {"type": "check", "done": false, "text": text}});
        let Some(Component::Slot(slot)) = saved::from_json(&json.to_string()) else { panic!("a slot") };
        slot
    }

    /// The keeper of a reply that's a live ref holding "one", and all it told of.
    fn keeper(w: &World) -> (Rc<Keeper>, Rc<RefCell<Vec<String>>>) {
        let history = &w.services.history;
        let id = history.asked("Show it", false, "s");
        let details = saved::to_json(&Component::Slot(slot("/a.json", "one"))).unwrap();
        history.answered("s", id, &crate::agent::reply::Reply { details, ..crate::agent::reply::plain("") }, crate::history::Took::default());
        let settings = crate::settings::Settings::new(w.dir.path(), w.dir.path(), |_| None).unwrap();
        let told = Rc::<RefCell<Vec<String>>>::default();
        let changed = { let told = told.clone(); move |details: String| told.borrow_mut().push(saved::as_text(&details)) };
        (Keeper::new(Server::new(w.services.clone(), Handle::current(), &settings), "s", id, changed), told)
    }

    fn kept(w: &World) -> String {
        saved::as_text(&w.services.history.page("s", None, 1).entries[0].details)
    }

    // COMP-6
    #[tokio::test]
    async fn what_a_live_ref_shows_can_be_ticked_before_its_kept() {
        let w = world();
        let (keeper, told) = keeper(&w);
        assert!(keeper.add(&[], slot("/a.json", "two")));

        keeper.set_done(&[5], true); // nothing's there
        keeper.set_done(&[], true);
        keeper.clone().keep().await;

        assert_eq!((told.borrow().last().unwrap().as_str(), kept(&w).as_str()), ("[x] two", "[x] two"));
    }

    // COMP-6
    #[tokio::test]
    async fn a_write_told_of_late_doesnt_undo_a_later_one() {
        let w = world();
        let (keeper, told) = keeper(&w);
        keeper.add(&[], slot("/a.json", "two"));
        let mut keep = pin!(keeper.clone().keep());
        assert!(poll!(&mut keep).is_pending());
        let start = Instant::now();
        while kept(&w) != "[ ] two" {
            assert!(start.elapsed() < LONGEST, "it was never kept");
            std::thread::sleep(Duration::from_millis(1));
        }

        keeper.set_done(&[], true); // before the write is told of
        keep.await;

        assert_eq!(kept(&w), "[x] two");
        assert_eq!(*told.borrow(), ["[x] two", "[x] two"], "by the tick, then the write");
    }

    // COMP-6
    #[tokio::test]
    async fn a_deleted_conversations_reply_isnt_kept_over_and_over() {
        let w = world();
        let (keeper, told) = keeper(&w);
        w.services.history.delete("s");

        for text in ["two", "three"] {
            assert!(keeper.add(&[], slot("/a.json", text)));
            tokio::time::timeout(LONGEST, keeper.clone().keep()).await.expect("it gives up");
        }

        assert!(told.borrow().is_empty(), "{told:?}");
    }

    // COMP-6
    #[tokio::test]
    async fn what_couldnt_be_written_is_kept_with_the_next_write() {
        let w = world();
        let (keeper, told) = keeper(&w);
        let db = rusqlite::Connection::open(w.dir.path().join("saambha.sqlite3")).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        keeper.add(&[], slot("/a.json", "two"));
        tokio::time::timeout(LONGEST, keeper.clone().keep()).await.expect("it gives up");
        assert_eq!((told.borrow().len(), kept(&w).as_str()), (0, "[ ] one"));
        db.execute_batch("COMMIT").unwrap();

        keeper.set_done(&[], true);

        assert_eq!((told.borrow().last().unwrap().as_str(), kept(&w).as_str()), ("[x] two", "[x] two"));
    }

    // COMP-6
    #[test]
    fn updates_while_the_history_is_locked_are_one_write_and_leave_threads_to_read_refs() {
        // The one that writes, and one more.
        let runtime = Builder::new_current_thread().enable_all().max_blocking_threads(2).build().unwrap();
        runtime.block_on(tokio::task::LocalSet::new().run_until(async {
            let w = world();
            let (first, told) = keeper(&w);
            // The chat draws the same reply again.
            let second = Keeper::new(first.server.clone(), "s", first.exchange, |_| {});
            let (locked, is_locked) = mpsc::channel();
            let (unlock, unlocked) = mpsc::channel::<()>();
            let (services, id) = (w.services.clone(), first.exchange);
            let holder = std::thread::spawn(move || services.history.change_details("s", id, |_| {
                locked.send(()).unwrap();
                unlocked.recv().unwrap();
                None
            }));
            is_locked.recv().unwrap();

            for n in 0..50 {
                for keeper in [&first, &second] {
                    if keeper.add(&[], slot("/a.json", &n.to_string())) {
                        tokio::task::spawn_local(keeper.clone().keep());
                    }
                }
                tokio::task::yield_now().await;
            }
            let read = tokio::time::timeout(LONGEST, first.server.read_ref("/a.json")).await;
            unlock.send(()).unwrap();
            holder.join().unwrap();
            assert!(read.is_ok(), "no thread was left to read a ref");
            let start = Instant::now();
            while first.keeping.get() || second.keeping.get() {
                assert!(start.elapsed() < LONGEST, "it's still being kept");
                tokio::time::sleep(Duration::from_millis(1)).await;
            }

            assert_eq!((told.borrow().last().unwrap().as_str(), kept(&w).as_str()), ("[ ] 49", "[ ] 49"));
            assert!(first.reply.write("{}").0 <= 3, "more than two writes before this");
        }));
    }
}
