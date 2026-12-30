use std::{cell::{Cell, RefCell}, rc::Rc};

use gtk::glib;
use gtk::prelude::*;
use json_blocks::saved;
use json_blocks_gtk::Host;

use crate::history::Page;
use crate::refs::Source;
use crate::status::Waiting;
use crate::ui::chat::{self, Row};
use crate::ui::column::Column;
use crate::ui::theme;

use crate::listings::task_title;
use super::drafts::Draft;
use super::live::{self, Keeper};
use super::message_bar::{Kind, Message};
use super::widgets::{bubble, clear, refill, taken};
use super::window::{Edge, Window};
use super::{CHAT_BATCH, Component, Panel, PanelState, Scope, Server, Shown, Step, Watching};

/// The most exchanges the chat holds at a time.
const KEPT: usize = crate::settings::HISTORY_KEPT_PAGES * crate::settings::HISTORY_PAGE;

pub(super) struct ChatView {
    pub server: Server,
    state: Rc<PanelState>,
    pub chat: gtk::Box,
    pub draft: gtk::Box,
    showing: RefCell<Option<crate::status::Draft>>,
    /// The messages that wait to run, after those of [window], and why they can't be given to the run going on.
    waiting: gtk::Box,
    waiting_on: RefCell<(Vec<Waiting>, Option<String>)>,
    pub working: gtk::Box,
    pub working_on: RefCell<Vec<Step>>,
    pub watching: gtk::Box,
    pub watching_on: RefCell<Vec<Watching>>,
    pub window: Rc<RefCell<Window>>,
    scroller: gtk::ScrolledWindow,
    paging: Rc<RefCell<Paging>>,
    /// Whether its messages can be branched from.
    pub branchable: Cell<bool>,
    pub(super) scope: Rc<Scope>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Position {
    #[default]
    End,
    Free,
    FromEnd(f64),
    /// Newest first (a task's runs), so it never follows the end.
    Fixed,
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
        if !matches!(self.position, Position::FromEnd(_) | Position::Fixed) {
            self.position = if latest { Position::End } else { Position::Free };
        }
    }

    fn preserve(&self, distance: f64, removed: f64) -> Position {
        match self.position {
            Position::End | Position::Fixed => self.position,
            Position::Free => Position::FromEnd(distance - removed),
            Position::FromEnd(old) => Position::FromEnd(old - removed),
        }
    }

    fn resized(&mut self, upper: f64, end: f64) -> Option<f64> {
        match self.position {
            Position::End => Some(end),
            Position::Free | Position::Fixed => None,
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
    state: Rc<PanelState>,
    scroller: gtk::ScrolledWindow,
    window: Window,
}

impl Component<Rc<ChatView>> for Chat {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Rc<ChatView>) {
        let chat = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["chat"]).spacing(theme::SPACE_S).build();
        let working = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        let watching = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        let draft = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["draft"]).visible(false).build();
        let waiting = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_S).visible(false).build();
        chat.append(&waiting);
        chat.append(&working);
        chat.append(&draft);
        chat.append(&watching);
        // Return free pages only once GTK has disposed of the old tree.
        #[cfg(target_env = "gnu")]
        chat.add_weak_ref_notify_local(|| {
            glib::idle_add_local_once(|| unsafe { libc::malloc_trim(0); });
        });
        let root = Column::scrolled(&chat);
        let content = Rc::new(ChatView {
            server: self.server, state: self.state, chat, draft, showing: Default::default(), waiting, waiting_on: Default::default(), working, watching, working_on: Default::default(), watching_on: Default::default(),
            scroller: self.scroller, window: Rc::new(RefCell::new(self.window)), paging: Default::default(), branchable: Cell::default(), scope,
        });
        ChatView::connect(&content);
        (root.upcast(), content)
    }
}

impl Panel {
    pub(super) fn mount(&self, window: Window) -> Rc<ChatView> {
        let chat = self.content.show(Chat { server: self.server.clone(), state: self.state.clone(), scroller: self.scroller.clone(), window });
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
        let to = self.window.borrow().rows.len();
        let widgets = self.build(from..to, self.waiting.prev_sibling());
        self.window.borrow_mut().widgets.extend(widgets);
    }

    /// The widgets of the rows [range], put in the chat after [after], with room below each message for its buttons.
    fn build(&self, range: std::ops::Range<usize>, mut after: Option<gtk::Widget>) -> Vec<Option<gtk::Widget>> {
        let (session, rows, next) = {
            let window = self.window.borrow();
            (window.session.clone(), window.rows[range.clone()].to_vec(), window.rows.get(range.end).cloned())
        };
        let details = |row: Option<&(i64, Row)>| matches!(row, Some((_, Row::Details(text, _))) if saved::from_json(text).is_some());
        let ends: Vec<bool> = rows.iter().enumerate().map(|(at, (_, row))| match row {
            Row::Said(_) | Row::Details(..) => true,
            Row::Reply(_) => !details(rows.get(at + 1).or(next.as_ref())), // which are of the same message
            Row::When(_) | Row::Steps(..) => false,
        }).collect();
        rows.into_iter().zip(ends).map(|((_, row), ends)| {
            let widget = self.row(row, &session)?;
            if ends {
                widget.set_margin_bottom(theme::MESSAGE_ROOM);
            }
            self.chat.insert_child_after(&widget, after.as_ref());
            after = Some(widget.clone());
            Some(widget)
        }).collect()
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
        let built = self.window.borrow().built;
        if built == 0 {
            self.request(Edge::Older);
            return false;
        }
        let widgets = self.build(built.saturating_sub(CHAT_BATCH)..built, None);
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

    /// Shows the messages [waiting], after the rest: [unsteerable] says why none can be given to the run going on,
    /// if none can.
    pub(super) fn show_waiting(&self, waiting: Vec<Waiting>, unsteerable: Option<String>) {
        if self.waiting_on.borrow().0 != waiting {
            refill(&self.waiting);
            for message in &waiting {
                let bubble = bubble("said", &message.said);
                if !message.given {
                    bubble.add_css_class("waiting");
                }
                bubble.set_margin_bottom(theme::MESSAGE_ROOM);
                self.waiting.append(&bubble);
            }
            self.waiting.set_visible(!waiting.is_empty());
        }
        self.waiting_on.replace((waiting, unsteerable));
    }

    /// The message [widget] is in, if it's in one.
    pub(super) fn message_at(&self, widget: &gtk::Widget) -> Option<Message> {
        let child_of = |within: &gtk::Box| std::iter::successors(Some(widget.clone()), |widget| widget.parent())
            .find(|widget| widget.parent().as_ref() == Some(within.upcast_ref()));
        if let Some(widget) = child_of(&self.waiting) {
            let (waiting, unsteerable) = &*self.waiting_on.borrow();
            let message = &waiting[index(&widget)];
            // One given to the run going on comes after all that's in the history.
            let (kind, branch) = if message.given { (Kind::Said, Some(i64::MAX)) } else { (Kind::Waiting(message.id, unsteerable.clone()), None) };
            return Some(Message { kind, widgets: vec![widget], branch: branch.filter(|_| self.branchable.get()) });
        }
        let widget = child_of(&self.chat)?;
        let window = self.window.borrow();
        let at = window.widgets.iter().position(|built| built.as_ref() == Some(&widget))?;
        let rows = &window.rows[window.built..];
        let branch = |before: i64| self.branchable.get().then_some(before);
        match rows[at].1 {
            Row::Said(_) => Some(Message { kind: Kind::Said, widgets: vec![widget], branch: branch(rows[at].0) }),
            Row::Reply(_) | Row::Details(..) => {
                let of_reply = |(exchange, row): &(i64, Row)| *exchange == rows[at].0 && matches!(row, Row::Reply(_) | Row::Details(..));
                let widgets = rows.iter().zip(&window.widgets).filter(|(row, _)| of_reply(row)).filter_map(|(_, widget)| widget.clone()).collect();
                Some(Message { kind: Kind::Reply, widgets, branch: branch(rows[at].0 + 1) })
            }
            Row::When(_) | Row::Steps(..) => None,
        }
    }

    /// [message] as it's copied: the user's as it was written, a reply as markdown.
    pub(super) fn text(&self, message: &Message) -> String {
        self.draft_of(message).text
    }

    /// [message] as it's put in the input: its text, as it's copied, and the pictures sent with it.
    pub(super) fn draft_of(&self, message: &Message) -> Draft {
        if let Some(widget) = message.widgets.first().filter(|widget| widget.parent().as_ref() == Some(self.waiting.upcast_ref())) {
            return Draft::of(&self.waiting_on.borrow().0[index(widget)].said);
        }
        let window = self.window.borrow();
        let parts: Vec<String> = window.rows[window.built..].iter().zip(&window.widgets)
            .filter(|(_, widget)| widget.as_ref().is_some_and(|widget| message.widgets.contains(widget)))
            .map(|((_, row), _)| match row {
                Row::Said(said) => said.clone(),
                Row::Reply(reply) => reply.clone(),
                Row::Details(details, _) => saved::from_json(details).map(|details| details.markdown()).unwrap_or_default(),
                Row::When(_) | Row::Steps(..) => unreachable!("they're no messages"),
            }).collect();
        let text = parts.join("\n\n");
        if message.kind == Kind::Reply { Draft { text, pictures: Vec::new() } } else { Draft::of(&text) }
    }

    pub(super) fn draft_saved(&self) -> bool {
        self.showing.borrow().as_ref().is_some_and(crate::status::Draft::saved)
    }

    pub(super) fn show_draft(&self, draft: Option<crate::status::Draft>) {
        if *self.showing.borrow() == draft {
            *self.showing.borrow_mut() = draft;
            return;
        }
        refill(&self.draft);
        if let Some(component) = &draft {
            let inert = Host { theme: theme::blocks(), done: Box::new(|_, _| {}), choose: Box::new(|_, _, _| {}), act: Box::new(|_, _, _| {}), slot: Box::new(|_, _| {}), changed: Box::new(|_, _| {}) };
            self.draft.append(&json_blocks_gtk::draw(&component.component, &Rc::new(inert)));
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
                let component = saved::from_json(&text)?;
                json_blocks_gtk::draw(&component, &self.host(session, exchange))
            }
        })
    }

    /// What using the reply [exchange] in [session] does: ticking a check changes it in the history, and
    /// submitting choices does too, then sends the answer as the user's command; an action runs. What a live ref's file
    /// comes to hold while it's drawn does too. What's shown changes with them, so the reply isn't drawn
    /// again for it.
    fn host(&self, session: &str, exchange: i64) -> Rc<Host> {
        let (server, window, paging, session) = (self.server.clone(), Rc::downgrade(&self.window), self.paging.clone(), session.to_string());
        let keeper = Keeper::new(server.clone(), &session, exchange, move |details| {
            if let Some(window) = window.upgrade() { window.borrow_mut().change_details(exchange, &details); }
        });
        Rc::new(Host {
            theme: theme::blocks(),
            done: Box::new(glib::clone!(#[strong] keeper, move |path, ticked| keeper.set_done(path, ticked))),
            choose: Box::new(glib::clone!(#[strong] keeper, #[strong] server, #[strong(rename_to = state)] self.state, move |path, chosen, _| {
                let (server, session, state, paging) = (server.clone(), session.clone(), state.clone(), paging.clone());
                keeper.choose(path, chosen, move |answer| {
                    paging.borrow_mut().position = Position::End;
                    let beside = state.beside(Some(&session));
                    glib::spawn_future_local(async move { server.send_command(beside, Some(&session), &answer, crate::services::Source::Typed).await });
                });
            })),
            act: Box::new(move |action, given, _| drop(server.act(action, given))),
            changed: Box::new(|_, _| {}),
            slot: Box::new(move |slot, handle| {
                if let Some(source) = Source::of(slot) { live::follow(source, handle, keeper.clone()) }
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

    /// Keeps it where it's scrolled to, whatever grows in it.
    pub(super) fn fix(&self) {
        self.paging.borrow_mut().position = Position::Fixed;
    }

    /// Scrolls to the end and sticks there as the chat grows, unless it's fixed.
    pub(super) fn scroll_to_end(&self) {
        if self.paging.borrow().position == Position::Fixed { return; }
        self.paging.borrow_mut().position = Position::End;
        let adjustment = self.scroller.vadjustment();
        adjustment.set_value(end(&adjustment));
    }
}

/// Which child of its parent [widget] is.
fn index(widget: &gtk::Widget) -> usize {
    std::iter::successors(widget.prev_sibling(), |widget| widget.prev_sibling()).count()
}

/// How much of the chat [widgets], rows next to each other in it, take up, with the room below them and the
/// spacing between them and the rest.
fn height(widgets: &[gtk::Widget]) -> f64 {
    let bounds = |widget: &gtk::Widget| widget.get_visible().then(|| widget.parent().and_then(|chat| widget.compute_bounds(&chat))).flatten()
        .map(|b| (f64::from(b.y()), f64::from(b.y() + b.height()) + f64::from(widget.margin_bottom())));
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

    // TASK-3
    #[test]
    fn a_fixed_view_never_follows_the_end() {
        let mut paging = Paging { position: Position::Fixed, ..Paging::default() };
        paging.moved(true);
        assert_eq!(paging.preserve(500., 0.), Position::Fixed);
        assert_eq!(paging.resized(500., 300.), None);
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
