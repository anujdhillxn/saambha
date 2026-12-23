use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::history::Page;
use crate::ui::chat::{self, Row};
use crate::ui::theme;

use super::listing::task_title;
use super::widgets::{bubble, clear, taken};
use super::window::Window;
use super::{CHAT_BATCH, PLACEHOLDER, Panel, Shown};

/// The most exchanges the chat holds at a time.
const KEPT: usize = crate::settings::HISTORY_KEPT_PAGES * crate::settings::HISTORY_PAGE;

impl Panel {
    /// Shows [page] of a conversation (as [rows]), with a back link to [run_task] if it's a scheduled
    /// task's run conversation. If it's the one shown, it's what the chat holds read again: what's new
    /// is added, and if anything held changed, it's built again with the same exchange in view.
    pub(super) fn show_chat(self: &Rc<Self>, page: Page, rows: Vec<(i64, Row)>, run_task: Option<String>) {
        let session = page.entries.first().map(|entry| entry.session.clone()).unwrap_or_default();
        if !page.later {
            let next = page.entries.last().map(|entry| entry.next.clone()).unwrap_or_default();
            self.placeholder.set_label(&if next.is_empty() { PLACEHOLDER.to_string() } else { next.clone() });
            *self.next.borrow_mut() = next;
        }
        let shown = Shown::Conversation { session: session.clone(), run_task: run_task.clone() };
        let same = !session.is_empty() && self.shown.borrow().as_ref() == Some(&shown);
        *self.shown.borrow_mut() = Some(shown);
        if same {
            let grown = self.window.borrow_mut().grow(page.clone(), rows.clone());
            if let Some(from) = grown {
                self.build_at_end(from);
                let gone = self.window.borrow_mut().trim_start(KEPT);
                self.let_go_above(&gone);
                return;
            }
            // built again from the same exchange, the same distance from the end in view
            let from = {
                let window = self.window.borrow();
                window.rows.get(window.built).map(|(id, _)| *id)
            };
            let adjustment = self.scroller.vadjustment();
            let from_end = adjustment.upper() - adjustment.value();
            self.reset_chat(Window::new(session, page, rows), run_task, from);
            if !self.stick.get() {
                self.anchor.set(Some(from_end));
            }
            return;
        }
        self.reset_chat(Window::new(session, page, rows), run_task, None);
        self.scroll_to_end();
    }

    /// Shows [window] afresh: its rows from exchange [from] on, else its latest batch, and
    /// the rows before as the chat needs them.
    fn reset_chat(self: &Rc<Self>, window: Window, run_task: Option<String>, from: Option<i64>) {
        let start = from.and_then(|from| window.rows.iter().position(|(id, _)| *id == from))
            .unwrap_or(window.rows.len().saturating_sub(CHAT_BATCH));
        let empty = window.rows.is_empty();
        *self.window.borrow_mut() = window;
        clear(&self.chat);
        clear(&self.pinned);
        self.toggle.set_visible(false);
        if let Some(name) = run_task {
            let back = gtk::Button::builder()
                .label(format!("← {}", task_title(&name)))
                .css_classes(["task-back"])
                .halign(gtk::Align::Start)
                .build();
            back.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| {
                let last = panel.tasks_listed.borrow().iter().find(|t| t.name == name).and_then(|t| t.last);
                panel.open_task(&name, last);
            }));
            self.pinned.append(&back);
            self.pinned.set_visible(true);
        } else {
            self.pinned.set_visible(false);
        }
        if empty {
            let empty = gtk::Label::builder()
                .label("Your commands and Saambha's replies show up here")
                .css_classes(["empty"])
                .wrap(true)
                .justify(gtk::Justification::Center)
                .vexpand(true)
                .build();
            self.chat.append(&empty);
        }
        self.chat.append(&self.working);
        self.chat.append(&self.watching);
        self.window.borrow_mut().built = start;
        self.build_at_end(start);
        // the rows before, till they fill the chat
        let (width, height) = (self.scroller.width().min(theme::CONVERSATION_WIDEST), self.scroller.height());
        if width > 0 && height > 0 {
            while self.chat.measure(gtk::Orientation::Vertical, width).1 <= height && self.build_older() {}
        }
    }

    /// Builds the rows the chat holds from [from] on, after those built.
    fn build_at_end(&self, from: usize) {
        let (session, rows) = {
            let window = self.window.borrow();
            (window.session.clone(), window.rows[from..].to_vec())
        };
        let mut after = self.working.prev_sibling();
        let mut widgets = Vec::new();
        for (_, row) in rows {
            let widget = self.row(row, &session);
            if let Some(widget) = &widget {
                self.chat.insert_child_after(widget, after.as_ref());
                after = Some(widget.clone());
            }
            widgets.push(widget);
        }
        self.window.borrow_mut().widgets.extend(widgets);
    }

    /// Builds the rows before those the chat shows, a batch of them, keeping what's in view where it is.
    /// Deferred off layout signals so GTK doesn't drop the resize queued inside size_allocate.
    pub(super) fn show_older(self: &Rc<Self>) {
        let nothing = {
            let window = self.window.borrow();
            window.built == 0 && window.before().is_none()
        };
        if nothing || self.loading.replace(true) {
            return;
        }
        glib::idle_add_local_once(glib::clone!(#[weak(rename_to = panel)] self, move || {
            panel.loading.set(false);
            let adjustment = panel.scroller.vadjustment();
            let from_end = adjustment.upper() - adjustment.value();
            if panel.build_older() && !panel.stick.get() {
                panel.anchor.set(Some(from_end));
            }
        }));
    }

    /// Builds the rows before those the chat shows, a batch of them: whether there were any held. With
    /// none left, the page before is read, and they're built once it's there.
    fn build_older(self: &Rc<Self>) -> bool {
        let (session, batch, before) = {
            let window = self.window.borrow();
            let at = window.built.saturating_sub(CHAT_BATCH);
            (window.session.clone(), window.rows[at..window.built].to_vec(), window.before())
        };
        if batch.is_empty() {
            if let Some(before) = before {
                self.read_older(session, before);
            }
            return false;
        }
        let mut after: Option<gtk::Widget> = None;
        let mut widgets = Vec::new();
        for (_, row) in batch {
            let widget = self.row(row, &session);
            if let Some(widget) = &widget {
                self.chat.insert_child_after(widget, after.as_ref());
                after = Some(widget.clone());
            }
            widgets.push(widget);
        }
        let mut window = self.window.borrow_mut();
        window.built -= widgets.len();
        window.widgets.splice(0..0, widgets);
        true
    }

    /// Reads the page of [session]'s exchanges before the exchange [before], off the main loop, then
    /// builds the rows before those the chat shows, letting go of the latest past what it keeps, unless
    /// it moved on meanwhile.
    fn read_older(self: &Rc<Self>, session: String, before: i64) {
        if self.reading.replace(true) {
            return;
        }
        let (panel, server) = (Rc::downgrade(self), self.server.clone());
        glib::spawn_future_local(async move {
            let page = server.older(&session, before).await;
            let Some(panel) = panel.upgrade() else { return };
            panel.reading.set(false);
            let gone = {
                let mut window = panel.window.borrow_mut();
                if window.session != session || window.before() != Some(before) {
                    return;
                }
                let now = glib::DateTime::now_local().expect("the time now");
                let rows = chat::tagged(&page.entries, page.earlier, &now);
                window.prepend(page, rows);
                window.trim_end(KEPT)
            };
            // what's in view stays the same distance from the end, less what's let go below it
            let adjustment = panel.scroller.vadjustment();
            let from_end = adjustment.upper() - adjustment.value() - height(&gone);
            gone.iter().for_each(|widget| panel.chat.remove(widget));
            if panel.build_older() && !panel.stick.get() {
                panel.anchor.set(Some(from_end));
            }
        });
    }

    /// Reads the page of exchanges after those the chat holds, once scrolled down to them, off the main
    /// loop, then builds their rows, letting go of the earliest past what it keeps.
    pub(super) fn show_newer(self: &Rc<Self>) {
        let (session, after) = {
            let window = self.window.borrow();
            (window.session.clone(), window.after())
        };
        let Some(after) = after else { return };
        if self.reading.replace(true) {
            return;
        }
        let (panel, server) = (Rc::downgrade(self), self.server.clone());
        glib::spawn_future_local(async move {
            let page = server.newer(&session, after).await;
            let Some(panel) = panel.upgrade() else { return };
            panel.reading.set(false);
            let from = {
                let mut window = panel.window.borrow_mut();
                if window.session != session || window.after() != Some(after) {
                    return;
                }
                let now = glib::DateTime::now_local().expect("the time now");
                let rows = chat::tagged(&page.entries, window.entries.last().map(|entry| entry.time), &now);
                window.append(page, rows)
            };
            panel.build_at_end(from);
            let gone = panel.window.borrow_mut().trim_start(KEPT);
            panel.let_go_above(&gone);
        });
    }

    /// Takes [gone], rows let go above what's in view, out of the chat, keeping what's in view where it is.
    fn let_go_above(&self, gone: &[gtk::Widget]) {
        if gone.is_empty() {
            return;
        }
        let adjustment = self.scroller.vadjustment();
        let value = adjustment.value() - height(gone);
        gone.iter().for_each(|widget| self.chat.remove(widget));
        if !self.stick.get() {
            self.scroll_to(&adjustment, value.max(0.0));
        }
    }

    /// The widget [row] of [session] shows as, if any.
    fn row(&self, row: Row, session: &str) -> Option<gtk::Widget> {
        Some(match row {
            Row::When(time) => gtk::Label::builder().label(time).css_classes(["when"]).build().upcast(),
            Row::Said(text) => bubble("said", &text).upcast(),
            Row::Steps(steps, usage) => taken(&steps, usage.as_ref()).upcast(),
            Row::Reply(text) => bubble("reply", &text).upcast(),
            Row::Details(text, exchange) => {
                let component = crate::agent::reply::component(&text)?;
                crate::ui::blocks::widget(&component, &self.actions(session, exchange))
            }
        })
    }

    /// What using the reply [exchange] in [session] does: ticking a check changes it in the history, and
    /// submitting choices does too, then sends the answer as the user's command. What's shown changes
    /// with them, so the reply isn't drawn again for it.
    fn actions(&self, session: &str, exchange: i64) -> Rc<crate::ui::blocks::Actions> {
        let (server, window, stick, session) = (self.server.clone(), Rc::downgrade(&self.window), self.stick.clone(), session.to_string());
        let changed = Rc::new(move |details: String| {
            if let Some(window) = window.upgrade() { window.borrow_mut().change_details(exchange, &details); }
        });
        let (done, choose) = ((server.clone(), session.clone(), changed.clone()), (server, session, changed, stick));
        Rc::new(crate::ui::blocks::Actions {
            done: Box::new(move |path, ticked| {
                let (server, session, changed) = &done;
                if let Some(details) = server.set_done(session, exchange, path, ticked) {
                    changed(details);
                }
            }),
            choose: Box::new(move |path, chosen| {
                let (server, session, changed, stick) = &choose;
                let Some((details, answer)) = server.choose(session, exchange, path, chosen) else { return };
                changed(details);
                stick.set(true);
                let (server, session) = (server.clone(), session.clone());
                glib::spawn_future_local(async move { server.send_command(Some(&session), &answer, crate::services::Source::Typed).await });
            }),
        })
    }

    /// Sets [adjustment] to [value] and re-queues the viewport's allocation off layout signals:
    /// calling `set_value` inside `GtkViewport::size_allocate` drops the viewport's `queue_allocate`,
    /// leaving the rendered scroll offset behind the adjustment's value.
    pub(super) fn scroll_to(&self, adjustment: &gtk::Adjustment, value: f64) {
        adjustment.set_value(value);
        if let Some(viewport) = self.scroller.child() {
            glib::idle_add_local_full(glib::Priority::HIGH_IDLE, glib::clone!(#[weak] viewport, #[upgrade_or] glib::ControlFlow::Break, move || {
                viewport.queue_allocate();
                glib::ControlFlow::Break
            }));
        }
    }

    /// Scrolls to the end and sticks there as the chat grows.
    pub(super) fn scroll_to_end(&self) {
        self.anchor.set(None);
        self.stick.set(true);
        let adjustment = self.scroller.vadjustment();
        adjustment.set_value(end(&adjustment));
    }
}

/// How much of the chat [widgets], rows next to each other in it, take up, with the spacing between
/// them and the rest.
fn height(widgets: &[gtk::Widget]) -> f64 {
    let bounds = |widget: &gtk::Widget| widget.get_visible().then(|| widget.parent().and_then(|chat| widget.compute_bounds(&chat))).flatten()
        .map(|b| (f64::from(b.y()), f64::from(b.y() + b.height())));
    let placed: Vec<(&gtk::Widget, (f64, f64))> = widgets.iter().filter_map(|widget| Some((widget, bounds(widget)?))).collect();
    let Some(&(first, (top, _))) = placed.iter().min_by(|a, b| a.1.0.total_cmp(&b.1.0)) else { return 0.0 };
    let &(last, (_, bottom)) = placed.iter().max_by(|a, b| a.1.1.total_cmp(&b.1.1)).expect("placed");
    let after = std::iter::successors(last.next_sibling(), |w| w.next_sibling()).find_map(|w| bounds(&w));
    let before = std::iter::successors(first.prev_sibling(), |w| w.prev_sibling()).find_map(|w| bounds(&w));
    match (after, before) {
        (Some((next, _)), _) => next - top,
        (None, Some((_, end))) => bottom - end,
        (None, None) => bottom - top,
    }
}

/// The scroll position at the end of [adjustment].
pub(super) fn end(adjustment: &gtk::Adjustment) -> f64 {
    (adjustment.upper() - adjustment.page_size()).max(0.0)
}

/// Where each of [chat]'s rows shown is, down it: its top and its height.
pub(super) fn rows(chat: &gtk::Box) -> Vec<(f64, f64)> {
    let mut rows = Vec::new();
    let mut child = chat.first_child();
    while let Some(row) = child {
        if row.is_visible() && let Some(bounds) = row.compute_bounds(chat) {
            rows.push((f64::from(bounds.y()), f64::from(bounds.height())));
        }
        child = row.next_sibling();
    }
    rows
}
