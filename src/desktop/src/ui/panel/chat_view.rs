use std::{cell::{Cell, RefCell}, rc::Rc};

use gtk::glib;
use gtk::prelude::*;

use crate::history::Page;
use crate::ui::chat::{self, Row};
use crate::ui::column::Column;
use crate::ui::theme;

use super::listing::task_title;
use super::widgets::{bubble, clear, taken};
use super::window::Window;
use super::{CHAT_BATCH, PLACEHOLDER, Component, Panel, Scope, Server, Shown, Step, Watching};

/// The most exchanges the chat holds at a time.
const KEPT: usize = crate::settings::HISTORY_KEPT_PAGES * crate::settings::HISTORY_PAGE;

pub(super) struct ChatView {
    pub server: Server,
    pub chat: gtk::Box,
    pub working: gtk::Box,
    pub working_on: RefCell<Vec<Step>>,
    pub watching: gtk::Box,
    pub watching_on: RefCell<Vec<Watching>>,
    pub window: Rc<RefCell<Window>>,
    scroller: gtk::ScrolledWindow,
    pub stick: Rc<Cell<bool>>,
    anchor: Cell<Option<f64>>,
    loading: Cell<bool>,
    reading: RefCell<Option<tokio::task::AbortHandle>>,
    scope: Rc<Scope>,
}

impl Drop for ChatView {
    fn drop(&mut self) {
        // Cancel even a read still queued on the blocking pool. An executing SQLite call runs out.
        if let Some(read) = self.reading.take() { read.abort(); }
    }
}

struct Chat {
    server: Server,
    scroller: gtk::ScrolledWindow,
    window: Window,
}

impl Component<Rc<ChatView>> for Chat {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Rc<ChatView>) {
        let chat = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["chat"]).spacing(theme::SPACE_S).build();
        let working = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        let watching = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        chat.append(&working);
        chat.append(&watching);
        // Return free pages only once GTK has disposed of the old tree.
        #[cfg(target_env = "gnu")]
        chat.add_weak_ref_notify_local(|| {
            glib::idle_add_local_once(|| unsafe { libc::malloc_trim(0); });
        });
        let root = Column::new(&chat);
        let content = Rc::new(ChatView {
            server: self.server, chat, working, watching, working_on: Default::default(), watching_on: Default::default(),
            scroller: self.scroller, window: Rc::new(RefCell::new(self.window)), stick: Rc::new(Cell::new(true)),
            anchor: Cell::default(), loading: Cell::default(), reading: RefCell::default(), scope,
        });
        ChatView::connect(&content);
        (root.upcast(), content)
    }
}

impl Panel {
    pub(super) fn mount(&self, window: Window) -> Rc<ChatView> {
        let chat = self.content.show(Chat { server: self.server.clone(), scroller: self.scroller.clone(), window });
        clear(&self.pinned);
        chat
    }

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
            let chat = self.content().unwrap();
            let grown = chat.window.borrow_mut().grow(page.clone(), rows.clone());
            if let Some(from) = grown {
                chat.build_at_end(from);
                let gone = chat.window.borrow_mut().trim_start(KEPT);
                chat.let_go_above(&gone);
                return;
            }
            // built again from the same exchange, the same distance from the end in view
            let from = {
                let window = chat.window.borrow();
                window.rows.get(window.built).map(|(id, _)| *id)
            };
            let adjustment = self.scroller.vadjustment();
            let from_end = adjustment.upper() - adjustment.value();
            let stick = chat.stick.get();
            let chat = self.reset_chat(Window::new(session, page, rows), run_task, from);
            chat.stick.set(stick);
            if !stick { chat.anchor.set(Some(from_end)); }
            return;
        }
        self.reset_chat(Window::new(session, page, rows), run_task, None);
        self.scroll_to_end();
    }

    /// Shows [window] afresh: its rows from exchange [from] on, else its latest batch, and
    /// the rows before as the chat needs them.
    fn reset_chat(self: &Rc<Self>, window: Window, run_task: Option<String>, from: Option<i64>) -> Rc<ChatView> {
        let start = from.and_then(|from| window.rows.iter().position(|(id, _)| *id == from))
            .unwrap_or(window.rows.len().saturating_sub(CHAT_BATCH));
        let empty = window.rows.is_empty();
        let content = self.mount(window);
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
            let pinned = self.pinned.clone();
            content.scope.defer(move || pinned.remove(&back));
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
            content.chat.prepend(&empty);
        }
        content.window.borrow_mut().built = start;
        content.build_at_end(start);
        let (width, height) = (self.scroller.width().min(theme::CONVERSATION_WIDEST), self.scroller.height());
        if width > 0 && height > 0 {
            while content.chat.measure(gtk::Orientation::Vertical, width).1 <= height && content.build_older() {}
        }
        content
    }
}

impl ChatView {
    fn connect(chat: &Rc<Self>) {
        // The rows before those shown, once scrolled up to, or while what's shown doesn't fill the chat;
        // and those after, once scrolled down to, if they were let go.
        chat.scope.listen(&chat.scroller, chat.scroller.connect_edge_reached(glib::clone!(#[weak] chat, move |_, edge| match edge {
            gtk::PositionType::Top => chat.show_older(),
            gtk::PositionType::Bottom => chat.show_newer(),
            _ => {}
        })));
        let adjustment = chat.scroller.vadjustment();
        chat.scope.listen(&adjustment, adjustment.connect_changed(glib::clone!(#[weak] chat, move |adjustment| {
            if adjustment.upper() <= adjustment.page_size() {
                chat.show_older();
            }
        })));
        // As the chat grows, its end stays in view if it was, and otherwise what's in view stays.
        chat.scope.listen(&adjustment, adjustment.connect_upper_notify(glib::clone!(#[weak] chat, move |adjustment| {
            if chat.stick.get() {
                chat.scroll_to(adjustment, end(adjustment));
            } else if let Some(from_end) = chat.anchor.take() {
                chat.scroll_to(adjustment, adjustment.upper() - from_end);
            }
        })));
        chat.scope.listen(&adjustment, adjustment.connect_page_size_notify(glib::clone!(#[weak] chat, move |adjustment| {
            if chat.stick.get() {
                chat.scroll_to(adjustment, end(adjustment));
            }
        })));
        chat.scope.listen(&adjustment, adjustment.connect_value_changed(glib::clone!(#[weak] chat, move |adjustment| {
            chat.stick.set(adjustment.value() >= end(adjustment) - 1.0 && !chat.window.borrow().later);
        })));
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
    fn show_older(self: &Rc<Self>) {
        let nothing = {
            let window = self.window.borrow();
            window.built == 0 && window.before().is_none()
        };
        if nothing || self.loading.replace(true) {
            return;
        }
        self.scope.spawn(glib::clone!(#[weak(rename_to = chat)] self, async move {
            chat.loading.set(false);
            let adjustment = chat.scroller.vadjustment();
            let from_end = adjustment.upper() - adjustment.value();
            if chat.build_older() && !chat.stick.get() {
                chat.anchor.set(Some(from_end));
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
        if self.reading.borrow().is_some() { return; }
        let read = self.server.older(&session, before);
        self.reading.replace(Some(read.abort_handle()));
        let chat = Rc::downgrade(self);
        self.scope.spawn(async move {
            let page = read.await.unwrap_or_default();
            let Some(chat) = chat.upgrade() else { return };
            chat.reading.take();
            let gone = {
                let mut window = chat.window.borrow_mut();
                if window.before() != Some(before) {
                    return;
                }
                let now = glib::DateTime::now_local().expect("the time now");
                let rows = chat::tagged(&page.entries, page.earlier, &now);
                window.prepend(page, rows);
                window.trim_end(KEPT)
            };
            // what's in view stays the same distance from the end, less what's let go below it
            let adjustment = chat.scroller.vadjustment();
            let from_end = adjustment.upper() - adjustment.value() - height(&gone);
            gone.iter().for_each(|widget| chat.chat.remove(widget));
            if chat.build_older() && !chat.stick.get() {
                chat.anchor.set(Some(from_end));
            }
        });
    }

    /// Reads the page of exchanges after those the chat holds, once scrolled down to them, off the main
    /// loop, then builds their rows, letting go of the earliest past what it keeps.
    fn show_newer(self: &Rc<Self>) {
        let (session, after) = {
            let window = self.window.borrow();
            (window.session.clone(), window.after())
        };
        let Some(after) = after else { return };
        if self.reading.borrow().is_some() { return; }
        let read = self.server.newer(&session, after);
        self.reading.replace(Some(read.abort_handle()));
        let chat = Rc::downgrade(self);
        self.scope.spawn(async move {
            let page = read.await.unwrap_or_default();
            let Some(chat) = chat.upgrade() else { return };
            chat.reading.take();
            let from = {
                let mut window = chat.window.borrow_mut();
                if window.after() != Some(after) {
                    return;
                }
                let now = glib::DateTime::now_local().expect("the time now");
                let rows = chat::tagged(&page.entries, window.entries.last().map(|entry| entry.time), &now);
                window.append(page, rows)
            };
            chat.build_at_end(from);
            let gone = chat.window.borrow_mut().trim_start(KEPT);
            chat.let_go_above(&gone);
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
    fn scroll_to(&self, adjustment: &gtk::Adjustment, value: f64) {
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
fn end(adjustment: &gtk::Adjustment) -> f64 {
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
