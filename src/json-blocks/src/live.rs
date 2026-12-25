//! Follows the file of a live ref (see Component::Ref) while it's drawn.

use std::pin::Pin;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::component::Component;
use crate::refs::{self, Held, Rules};

/// The live ref at a path among the components drawn has a file that changed, and holds something valid:
/// gives what to draw in its place, if anything (see saved::refresh).
pub type OnRefreshed = Box<dyn Fn(Vec<usize>, Held) -> Pin<Box<dyn Future<Output = Option<Component>>>>>;

/// How a host follows live refs.
pub struct LiveRefs {
    /// The rules as they are each time a file is read.
    pub rules: Box<dyn Fn() -> Rules>,
    pub refreshed: OnRefreshed,
}

/// Reads [file], last [modified] when drawn, each time it changes, till [place], where it's drawn at
/// [path], is gone, and gives [show] what to draw. Changes while it's being read are read once, after.
pub(crate) fn follow(place: &gtk::Box, live: Rc<LiveRefs>, path: Vec<usize>, file: String, modified: u64, show: impl Fn(&Component) + 'static) {
    // Told of a file renamed onto it too, as it's its folder that's watched.
    let monitor = gio::File::for_path(&file).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
    let monitor = match monitor {
        Ok(monitor) => monitor,
        Err(e) => return log::warn!("Can't follow {file}: {e}"),
    };
    let changed = Rc::new(tokio::sync::Notify::new());
    monitor.connect_changed(glib::clone!(#[strong] changed, move |_, _, _, _| changed.notify_one()));
    if refs::modified(&file).is_some_and(|now| now != modified) {
        changed.notify_one(); // while it wasn't drawn
    }
    let reading = glib::spawn_future_local(async move {
        loop {
            changed.notified().await;
            let (file, rules) = (file.clone(), (live.rules)());
            let held = match gio::spawn_blocking(move || refs::read(&file, &rules)).await.expect("reading a ref's file") {
                Ok(held) => held,
                Err(why) => {
                    log::debug!("Keeping what a live ref showed: {why}");
                    continue;
                }
            };
            if let Some(component) = (live.refreshed)(path.clone(), held).await {
                show(&component);
            }
        }
    });
    place.connect_destroy(move |_| {
        monitor.cancel();
        reading.abort();
    });
}
