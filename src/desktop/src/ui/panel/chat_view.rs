use std::{cell::RefCell, rc::Rc};

use gtk::{gio, glib};
use gtk::prelude::*;

use crate::agent::reply::{self, Component as Reply};
use crate::history::Page;
use crate::ui::blocks::Live;
use crate::ui::chat::{self, Row};
use crate::ui::column::Column;
use crate::ui::theme;

use super::listing::task_title;
use super::widgets::{bubble, clear, taken};
use super::window::{Edge, Window};
use super::{CHAT_BATCH, Component, Panel, Scope, Server, Shown, Step, Watching};

/// The most exchanges the chat holds at a time.
const KEPT: usize = crate::settings::HISTORY_KEPT_PAGES * crate::settings::HISTORY_PAGE;

pub(super) struct ChatView {
    pub server: Server,
    pub chat: gtk::Box,
    pub draft: gtk::Box,
    showing: RefCell<Option<crate::status::Draft>>,
    pub working: gtk::Box,
    pub working_on: RefCell<Vec<Step>>,
    pub watching: gtk::Box,
    pub watching_on: RefCell<Vec<Watching>>,
    pub window: Rc<RefCell<Window>>,
    scroller: gtk::ScrolledWindow,
    paging: Rc<RefCell<Paging>>,
    scope: Rc<Scope>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Position {
    #[default]
    End,
    Free,
    FromEnd(f64),
}

#[derive(Default)]
enum Load {
    #[default]
    Idle,
    Queued(Edge),
    Reading { edge: Edge, wanted: Edge, abort: tokio::task::AbortHandle },
}

#[derive(Default)]
struct Paging {
    position: Position,
    load: Load,
}

impl Paging {
    /// One deferred callback or read at a time. The latest edge wins.
    fn request(&mut self, edge: Edge) -> bool {
        match &mut self.load {
            Load::Idle => {
                self.load = Load::Queued(edge);
                true
            }
            Load::Queued(wanted) | Load::Reading { wanted, .. } => {
                *wanted = edge;
                false
            }
        }
    }

    fn wanted(&self) -> Option<Edge> {
        match self.load {
            Load::Idle => None,
            Load::Queued(edge) | Load::Reading { wanted: edge, .. } => Some(edge),
        }
    }

    fn queued(&mut self) -> Edge {
        let Load::Queued(edge) = std::mem::take(&mut self.load) else { unreachable!() };
        edge
    }

    fn reading(&mut self, edge: Edge, abort: tokio::task::AbortHandle) {
        self.load = Load::Reading { edge, wanted: edge, abort };
    }

    fn finish(&mut self) -> Option<Edge> {
        let Load::Reading { edge, wanted, .. } = std::mem::take(&mut self.load) else { unreachable!() };
        (edge != wanted).then_some(wanted)
    }

    fn moved(&mut self, latest: bool) {
        if !matches!(self.position, Position::FromEnd(_)) {
            self.position = if latest { Position::End } else { Position::Free };
        }
    }

    fn preserve(&self, distance: f64, removed: f64) -> Position {
        match self.position {
            Position::End => Position::End,
            Position::Free => Position::FromEnd(distance - removed),
            Position::FromEnd(old) => Position::FromEnd(old - removed),
        }
    }

    fn resized(&mut self, upper: f64, end: f64) -> Option<f64> {
        match self.position {
            Position::End => Some(end),
            Position::Free => None,
            Position::FromEnd(distance) => {
                self.position = Position::Free;
                Some(upper - distance)
            }
        }
    }
}

impl Drop for ChatView {
    fn drop(&mut self) {
        if let Load::Reading { abort, .. } = &self.paging.borrow().load { abort.abort(); }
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
        let draft = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["draft"]).visible(false).build();
        chat.append(&working);
        chat.append(&draft);
        chat.append(&watching);
        // Return free pages only once GTK has disposed of the old tree.
        #[cfg(target_env = "gnu")]
        chat.add_weak_ref_notify_local(|| {
            glib::idle_add_local_once(|| unsafe { libc::malloc_trim(0); });
        });
        let root = Column::new(&chat);
        let content = Rc::new(ChatView {
            server: self.server, chat, draft, showing: Default::default(), working, watching, working_on: Default::default(), watching_on: Default::default(),
            scroller: self.scroller, window: Rc::new(RefCell::new(self.window)), paging: Default::default(), scope,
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
            self.composer.offer(next);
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
            let position = chat.paging.borrow().preserve(from_end, 0.0);
            let wanted = chat.paging.borrow().wanted();
            let chat = self.reset_chat(Window::new(session, page, rows), run_task, from);
            chat.restore(position);
            if let Some(edge) = wanted { chat.request(edge); }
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
        self.header.task_details(None);
        if let Some(name) = run_task {
            let back = gtk::Button::builder()
                .label(format!("← {}", task_title(&name)))
                .css_classes(["task-back"])
                .halign(gtk::Align::Start)
                .build();
            back.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| {
                panel.open_task(&name);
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
            gtk::PositionType::Top => chat.request(Edge::Older),
            gtk::PositionType::Bottom => chat.request(Edge::Newer),
            _ => {}
        })));
        let adjustment = chat.scroller.vadjustment();
        chat.scope.listen(&adjustment, adjustment.connect_changed(glib::clone!(#[weak] chat, move |adjustment| {
            if adjustment.upper() <= adjustment.page_size() {
                chat.request(Edge::Older);
            }
        })));
        // As the chat grows, its end stays in view if it was, and otherwise what's in view stays.
        chat.scope.listen(&adjustment, adjustment.connect_upper_notify(glib::clone!(#[weak] chat, move |adjustment| {
            let target = chat.paging.borrow_mut().resized(adjustment.upper(), end(adjustment));
            if let Some(value) = target { chat.scroll_to(adjustment, value); }
        })));
        chat.scope.listen(&adjustment, adjustment.connect_page_size_notify(glib::clone!(#[weak] chat, move |adjustment| {
            if chat.sticking() {
                chat.scroll_to(adjustment, end(adjustment));
            }
        })));
        chat.scope.listen(&adjustment, adjustment.connect_value_changed(glib::clone!(#[weak] chat, move |adjustment| {
            let bottom = end(adjustment);
            chat.paging.borrow_mut().moved(adjustment.value() >= bottom - 1.0 && !chat.window.borrow().later);
            if bottom > 0.0 && adjustment.value() <= 0.0 {
                chat.request(Edge::Older);
            } else if bottom > 0.0 && adjustment.value() >= bottom {
                chat.request(Edge::Newer);
            }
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

    pub(super) fn sticking(&self) -> bool {
        self.paging.borrow().position == Position::End
    }

    fn restore(self: &Rc<Self>, position: Position) {
        self.paging.borrow_mut().position = position;
        if !matches!(position, Position::FromEnd(_)) { return; }
        // Replacing equally tall rows won't emit notify::upper. Settle after layout anyway.
        let first = std::cell::Cell::new(true);
        self.chat.add_tick_callback(glib::clone!(#[weak(rename_to = chat)] self, #[upgrade_or] glib::ControlFlow::Break, move |_, _| {
            if first.replace(false) { return glib::ControlFlow::Continue; }
            let adjustment = chat.scroller.vadjustment();
            if chat.paging.borrow().position == position {
                let target = chat.paging.borrow_mut().resized(adjustment.upper(), end(&adjustment));
                if let Some(value) = target { chat.scroll_to(&adjustment, value); }
            }
            glib::ControlFlow::Break
        }));
    }

    /// Defer mutations out of size_allocate so GTK keeps the resize request.
    fn request(self: &Rc<Self>, edge: Edge) {
        if !self.window.borrow().available(edge) || !self.paging.borrow_mut().request(edge) { return; }
        self.scope.spawn(glib::clone!(#[weak(rename_to = chat)] self, async move {
            let edge = chat.paging.borrow_mut().queued();
            if edge == Edge::Older && chat.window.borrow().built > 0 {
                chat.prepend(Vec::new());
            } else {
                chat.read(edge);
            }
        }));
    }

    fn prepend(self: &Rc<Self>, gone: Vec<gtk::Widget>) {
        let adjustment = self.scroller.vadjustment();
        let position = self.paging.borrow().preserve(adjustment.upper() - adjustment.value(), height(&gone));
        gone.iter().for_each(|widget| self.chat.remove(widget));
        if self.build_older() { self.restore(position); }
    }

    fn build_older(self: &Rc<Self>) -> bool {
        let (session, batch) = {
            let window = self.window.borrow();
            let at = window.built.saturating_sub(CHAT_BATCH);
            (window.session.clone(), window.rows[at..window.built].to_vec())
        };
        if batch.is_empty() {
            self.request(Edge::Older);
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

    fn read(self: &Rc<Self>, edge: Edge) {
        let window = self.window.borrow();
        let Some(id) = window.cursor(edge) else { return };
        let read = match edge {
            Edge::Older => self.server.older(&window.session, id),
            Edge::Newer => self.server.newer(&window.session, id),
        };
        self.paging.borrow_mut().reading(edge, read.abort_handle());
        let chat = Rc::downgrade(self);
        self.scope.spawn(async move {
            let page = read.await;
            let Some(chat) = chat.upgrade() else { return };
            let retry = chat.paging.borrow_mut().finish();
            if let Some(wanted) = retry {
                chat.request(wanted);
                return;
            }
            let Ok(page) = page else { return };
            let mut window = chat.window.borrow_mut();
            if window.cursor(edge) != Some(id) {
                drop(window);
                chat.request(edge);
                return;
            }
            let now = glib::DateTime::now_local().expect("the time now");
            match edge {
                Edge::Older => {
                    let rows = chat::tagged(&page.entries, page.earlier, &now);
                    window.prepend(page, rows);
                    let gone = window.trim_end(KEPT);
                    drop(window);
                    chat.prepend(gone);
                }
                Edge::Newer => {
                    let rows = chat::tagged(&page.entries, window.entries.last().map(|entry| entry.time), &now);
                    let from = window.append(page, rows);
                    drop(window);
                    chat.build_at_end(from);
                    let gone = chat.window.borrow_mut().trim_start(KEPT);
                    chat.let_go_above(&gone);
                }
            }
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
        if !self.sticking() {
            self.scroll_to(&adjustment, value.max(0.0));
        }
    }

    pub(super) fn draft_saved(&self) -> bool {
        self.showing.borrow().as_ref().is_some_and(crate::status::Draft::saved)
    }

    pub(super) fn show_draft(&self, draft: Option<crate::status::Draft>) {
        use crate::ui::blocks;
        if *self.showing.borrow() == draft {
            *self.showing.borrow_mut() = draft;
            return;
        }
        clear(&self.draft);
        if let Some(component) = &draft {
            let inert = blocks::Actions { done: Box::new(|_, _| {}), choose: Box::new(|_, _| {}), live: Box::new(|_, _| {}) };
            self.draft.append(&blocks::widget(&component.component, &Rc::new(inert)));
        }
        self.draft.set_visible(draft.is_some());
        *self.showing.borrow_mut() = draft;
    }

    /// The widget [row] of [session] shows as, if any.
    fn row(&self, row: Row, session: &str) -> Option<gtk::Widget> {
        Some(match row {
            Row::When(time) => gtk::Label::builder().label(time).css_classes(["when"]).build().upcast(),
            Row::Said(text) => bubble("said", &text).upcast(),
            Row::Steps(steps, usage) => taken(&steps, usage.as_ref()).upcast(),
            Row::Reply(text) => bubble("reply", &text).upcast(),
            Row::Details(text, exchange) => {
                let component = reply::component(&text)?;
                crate::ui::blocks::widget(&component, &self.actions(session, exchange))
            }
        })
    }

    /// What using the reply [exchange] in [session] does: ticking a check changes it in the history, and
    /// submitting choices does too, then sends the answer as the user's command. What a live ref's file
    /// comes to hold while it's drawn does too. What's shown changes with them, so the reply isn't drawn
    /// again for it.
    fn actions(&self, session: &str, exchange: i64) -> Rc<crate::ui::blocks::Actions> {
        let (server, window, paging, session) = (self.server.clone(), Rc::downgrade(&self.window), self.paging.clone(), session.to_string());
        let changed = Rc::new(move |details: String| {
            if let Some(window) = window.upgrade() { window.borrow_mut().change_details(exchange, &details); }
        });
        let live = (server.clone(), session.clone(), changed.clone());
        let (done, choose) = ((server.clone(), session.clone(), changed.clone()), (server, session, changed, paging));
        Rc::new(crate::ui::blocks::Actions {
            done: Box::new(move |path, ticked| {
                let (server, session, changed) = &done;
                if let Some(details) = server.set_done(session, exchange, path, ticked) {
                    changed(details);
                }
            }),
            choose: Box::new(move |path, chosen| {
                let (server, session, changed, paging) = &choose;
                let Some((details, answer)) = server.choose(session, exchange, path, chosen) else { return };
                changed(details);
                paging.borrow_mut().position = Position::End;
                let (server, session) = (server.clone(), session.clone());
                glib::spawn_future_local(async move { server.send_command(Some(&session), &answer, crate::services::Source::Typed).await });
            }),
            live: Box::new(move |place, followed| {
                let (server, session, changed) = live.clone();
                follow(place, followed, move |path, file| {
                    let (server, session, changed) = (server.clone(), session.clone(), changed.clone());
                    async move {
                        let (details, component) = server.refresh(&session, exchange, &path, &file).await?;
                        changed(details);
                        component
                    }
                });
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
        self.paging.borrow_mut().position = Position::End;
        let adjustment = self.scroller.vadjustment();
        adjustment.set_value(end(&adjustment));
    }
}

/// Draws what [live]'s file holds, as [read] gives it (None: nothing new), each time it changes, till
/// [place], where it's drawn, is gone. Changes while it's being read are read once, after.
fn follow<R: Future<Output = Option<Reply>>>(place: &gtk::Box, live: Live, read: impl Fn(Vec<usize>, String) -> R + 'static) {
    // Told of a file renamed onto it too, as it's its folder that's watched.
    let monitor = gio::File::for_path(&live.file).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
    let monitor = match monitor {
        Ok(monitor) => monitor,
        Err(e) => return log::warn!("Can't follow {}: {e}", live.file),
    };
    let changed = Rc::new(tokio::sync::Notify::new());
    monitor.connect_changed(glib::clone!(#[strong] changed, move |_, _, _, _| changed.notify_one()));
    if reply::modified(&live.file).is_some_and(|modified| modified != live.modified) {
        changed.notify_one(); // while it wasn't drawn
    }
    let reading = glib::spawn_future_local(async move {
        loop {
            changed.notified().await;
            if let Some(component) = read(live.path.clone(), live.file.clone()).await {
                (live.show)(&component);
            }
        }
    });
    place.connect_destroy(move |_| {
        monitor.cancel();
        reading.abort();
    });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn coalesces_edge_signals_without_losing_a_reversal_during_a_read() {
        let mut paging = Paging::default();
        assert!(paging.request(Edge::Older));
        assert!(!paging.request(Edge::Older));
        assert!(!paging.request(Edge::Newer));
        let edge = paging.queued();
        assert_eq!(edge, Edge::Newer);
        paging.reading(edge, tokio::spawn(async {}).abort_handle());
        assert!(!paging.request(Edge::Older));
        assert_eq!(paging.wanted(), Some(Edge::Older));
        assert_eq!(paging.finish(), Some(Edge::Older));
        assert!(paging.request(Edge::Older));
        let edge = paging.queued();
        paging.reading(edge, tokio::spawn(async {}).abort_handle());
        assert!(!paging.request(Edge::Older));
        assert_eq!(paging.finish(), None);
        assert_eq!(paging.wanted(), None);
    }

    #[test]
    fn refresh_and_layout_clamping_do_not_lose_a_pending_prepend() {
        let mut paging = Paging::default();
        assert_eq!(paging.resized(500., 300.), Some(300.));
        paging.moved(false);
        paging.position = paging.preserve(500., 100.);
        paging.moved(true);
        paging.position = paging.preserve(200., 0.);
        assert_eq!(paging.resized(500., 300.), Some(100.));
        assert_eq!(paging.resized(600., 400.), None);
        paging.moved(true);
        assert_eq!(paging.preserve(200., 0.), Position::End);
    }
}
