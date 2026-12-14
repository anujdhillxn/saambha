use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::history::Entry;
use crate::ui::chat::Row;
use crate::ui::theme;

use super::sidebar::task_title;
use super::widgets::{bubble, clear, taken};
use super::{CHAT_BATCH, PLACEHOLDER, Panel, Shown};

impl Panel {
    /// Shows [entries] (as [rows]), with a back link to [run_task] if it's a scheduled task's run conversation.
    pub(super) fn show_chat(self: &Rc<Self>, entries: Vec<Entry>, mut rows: Vec<Row>, run_task: Option<String>) {
        let shown = Shown::Conversation { entries, run_task: run_task.clone() };
        if self.shown.borrow().as_ref() == Some(&shown) {
            return;
        }
        let (next, session) = match &shown {
            Shown::Conversation { entries, .. } => (
                entries.last().map(|entry| entry.next.clone()).unwrap_or_default(),
                entries.first().map(|entry| entry.session.clone()).unwrap_or_default(),
            ),
            Shown::Task { .. } => unreachable!(),
        };
        self.placeholder.set_label(&if next.is_empty() { PLACEHOLDER.to_string() } else { next.clone() });
        *self.next.borrow_mut() = next;
        let same = self.shown.borrow().as_ref().is_some_and(|prev| match prev {
            Shown::Conversation { entries, run_task: prev_task } => {
                !session.is_empty()
                    && entries.first().is_some_and(|entry| entry.session == session)
                    && prev_task == &run_task
            }
            Shown::Task { .. } => false,
        });
        let prior = self.shown_rows.borrow().clone();
        if same && rows.len() >= prior.len() && rows[..prior.len()] == prior[..] {
            *self.shown.borrow_mut() = Some(shown);
            let mut after = self.working.prev_sibling();
            for row in rows[prior.len()..].iter().cloned() {
                if let Some(widget) = self.row(row, &session) {
                    self.chat.insert_child_after(&widget, after.as_ref());
                    after = Some(widget);
                }
            }
            *self.shown_rows.borrow_mut() = rows;
            return;
        }
        *self.shown.borrow_mut() = Some(shown);
        *self.shown_rows.borrow_mut() = rows.clone();
        let latest = rows.split_off(rows.len().saturating_sub(CHAT_BATCH));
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
        if latest.is_empty() {
            let empty = gtk::Label::builder()
                .label("Your commands and Saambha's replies show up here")
                .css_classes(["empty"])
                .wrap(true)
                .justify(gtk::Justification::Center)
                .vexpand(true)
                .build();
            self.chat.append(&empty);
        }
        for row in latest {
            if let Some(widget) = self.row(row, &session) {
                self.chat.append(&widget);
            }
        }
        self.chat.append(&self.working);
        self.chat.append(&self.watching);
        *self.older.borrow_mut() = (session, rows);
        // the rows before, till they fill the chat
        let (width, height) = (self.scroller.width().min(theme::CONVERSATION_WIDEST), self.scroller.height());
        if width > 0 && height > 0 {
            while self.chat.measure(gtk::Orientation::Vertical, width).1 <= height && self.build_older() {}
        }
        self.scroll_to_end();
    }

    /// Builds the rows before those the chat shows, a batch of them, keeping what's in view where it is.
    /// Deferred off layout signals so GTK doesn't drop the resize queued inside size_allocate.
    pub(super) fn show_older(self: &Rc<Self>) {
        if self.older.borrow().1.is_empty() || self.loading.replace(true) {
            return;
        }
        let panel = self.clone();
        glib::idle_add_local_once(move || {
            panel.loading.set(false);
            let adjustment = panel.scroller.vadjustment();
            let from_end = adjustment.upper() - adjustment.value();
            if !panel.build_older() {
                return;
            }
            if !panel.stick.get() {
                panel.anchor.set(Some(from_end));
            }
        });
    }

    /// Builds the rows before those the chat shows, a batch of them; none left, and it says so.
    fn build_older(&self) -> bool {
        let (session, batch) = {
            let mut older = self.older.borrow_mut();
            let at = older.1.len().saturating_sub(CHAT_BATCH);
            (older.0.clone(), older.1.split_off(at))
        };
        let built = !batch.is_empty();
        let mut after: Option<gtk::Widget> = None;
        for row in batch {
            if let Some(widget) = self.row(row, &session) {
                self.chat.insert_child_after(&widget, after.as_ref());
                after = Some(widget);
            }
        }
        built
    }

    /// The widget [row] of [session] shows as, if any.
    fn row(&self, row: Row, session: &str) -> Option<gtk::Widget> {
        Some(match row {
            Row::When(time) => gtk::Label::builder().label(time).css_classes(["when"]).build().upcast(),
            Row::Said(text) => bubble("said", &text).upcast(),
            Row::Steps(steps, usage) => taken(&steps, usage.as_ref()).upcast(),
            Row::Reply(text) => bubble("reply", &text).upcast(),
            Row::Details(text, time) => {
                let component = crate::agent::reply::component(&text)?;
                crate::ui::blocks::widget(&component, &self.actions(session, time))
            }
        })
    }

    /// What using the reply at [time] in [session] does: ticking a check changes it in the history, and
    /// submitting choices does too, then sends the answer as the user's command. What's shown changes
    /// with them, so the reply isn't drawn again for it.
    fn actions(&self, session: &str, time: f64) -> Rc<crate::ui::blocks::Actions> {
        let (server, shown, shown_rows, stick, session) =
            (self.server.clone(), self.shown.clone(), self.shown_rows.clone(), self.stick.clone(), session.to_string());
        let changed = Rc::new(move |details: String| {
            if let Some(Shown::Conversation { entries, .. }) = shown.borrow_mut().as_mut() {
                for entry in entries.iter_mut().filter(|entry| entry.time == time) {
                    entry.details = details.clone();
                }
            }
            for row in shown_rows.borrow_mut().iter_mut() {
                if let Row::Details(text, at) = row && *at == time {
                    *text = details.clone();
                }
            }
        });
        let (done, choose) = ((server.clone(), session.clone(), changed.clone()), (server, session, changed, stick));
        Rc::new(crate::ui::blocks::Actions {
            done: Box::new(move |path, ticked| {
                let (server, session, changed) = &done;
                if let Some(details) = server.set_done(session, time, path, ticked) {
                    changed(details);
                }
            }),
            choose: Box::new(move |path, chosen| {
                let (server, session, changed, stick) = &choose;
                let Some((details, answer)) = server.choose(session, time, path, chosen) else { return };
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
