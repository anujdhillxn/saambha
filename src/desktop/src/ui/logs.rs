//! The log window: Saambha's log, following it as it grows while the window's open.

use futures_util::StreamExt;
use gtk::glib;
use gtk::prelude::*;

use crate::ui::server::Server;
use crate::ui::theme;

const KEEP: i32 = 2_000_000; // characters shown, the oldest dropped beyond that
const NAME: &str = "logs";

/// Opens the log window, or brings it forward if it's open.
pub fn open(app: &gtk::Application, server: &Server) {
    if let Some(window) = opened(app) {
        window.present();
        return;
    }
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .name(NAME)
        .title("Saambha logs")
        .default_width(theme::LOGS_WIDTH)
        .default_height(theme::LOGS_HEIGHT)
        .child(&log(server))
        .build();
    window.present();
}

/// Has the log window, if it's open, show [server]'s log instead.
pub fn show(app: &gtk::Application, server: &Server) {
    if let Some(window) = opened(app) {
        window.set_child(Some(&log(server)));
    }
}

fn opened(app: &gtk::Application) -> Option<gtk::Window> {
    app.windows().into_iter().find(|window| window.widget_name() == NAME)
}

/// [server]'s log, followed till it's gone.
fn log(server: &Server) -> gtk::ScrolledWindow {
    let view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(theme::EDGE)
        .right_margin(theme::EDGE)
        .top_margin(theme::SPACE_M)
        .bottom_margin(theme::SPACE_M)
        .css_classes(["log"])
        .build();
    let mut log = server.follow_log();
    let following = glib::spawn_future_local({
        let view = view.downgrade();
        async move {
            while let Some((text, view)) = log.next().await.zip(view.upgrade()) {
                append(&view, &text);
            }
        }
    });
    view.connect_destroy(move |_| following.abort());
    gtk::ScrolledWindow::builder().child(&view).build()
}

fn append(view: &gtk::TextView, text: &str) {
    if text.is_empty() {
        return;
    }
    let buffer = view.buffer();
    let adjustment = view.vadjustment().expect("a scrolled view");
    let at_end = adjustment.value() + adjustment.page_size() >= adjustment.upper() - 4.0;
    buffer.insert(&mut buffer.end_iter(), text);
    let extra = buffer.char_count() - KEEP;
    if extra > 0 {
        buffer.delete(&mut buffer.start_iter(), &mut buffer.iter_at_offset(extra));
    }
    if at_end {
        // don't yank the view away from what's being read
        let end = buffer.mark("end").unwrap_or_else(|| buffer.create_mark(Some("end"), &buffer.end_iter(), false));
        view.scroll_to_mark(&end, 0.0, false, 0.0, 1.0);
    }
}
