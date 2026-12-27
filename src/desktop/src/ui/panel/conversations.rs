use std::collections::HashMap;

use crate::artifact_chats::Chats;
use crate::ui::view::Listing;

use super::*;
use super::faded::Faded;
use super::finder::Finder;
use super::listing::{ListedConversation, ListedSubtask, SidebarRow, order_conversations, sought};
use super::reveal::{Reveal, row_menu, toggle_shown};
use super::sidebar::{accordion_toggle, list, on_activate, remove_rows, row_mark, say_empty, select};
use super::widgets::menu_item;

/// Inputs and panel callbacks for mounting the Conversations list.
pub(super) struct ConversationList {
    pub server: Server,
    pub finder: Finder,
    pub pins: Saved<HashSet<String>>,
    pub opened: Box<dyn Fn()>,
    pub refresh: Box<dyn Fn()>,
    pub delete: Box<dyn Fn(String, String)>,
}

/// What the list is drawn from, kept to draw it again as it's searched and filtered.
#[derive(Default)]
struct Given {
    activity: Activity,
    conversations: Vec<Listing>,
    /// Each artifact's conversations, by its slug.
    chats: HashMap<String, Chats>,
    current: Option<String>,
}

/// The panel's handle for updating Conversations and resolving pending deletions.
pub(super) struct Conversations {
    ui: ConversationList,
    list: gtk::ListBox,
    given: RefCell<Given>,
    /// Headings, conversations and expanded subtasks in display order.
    listed: RefCell<Vec<SidebarRow>>,
    /// Sessions pinned across restarts, saved in [ConversationList::pins].
    pinned: RefCell<HashSet<String>>,
    /// Sessions hidden until Undo or permanent deletion on toast dismissal.
    pending: RefCell<HashSet<String>>,
    /// Parents whose subtask rows are shown.
    expanded: RefCell<HashSet<String>>,
    /// All subtask sessions, even under collapsed parents; neither pinnable nor deletable.
    nested: RefCell<HashSet<String>>,
}

const NONE_YET: &str = "No conversations yet";

impl Component<Rc<Conversations>> for ConversationList {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Rc<Conversations>) {
        let list = list(NONE_YET);
        let rows = Rc::new(Conversations {
            pinned: RefCell::new(self.pins.load().unwrap_or_default()), ui: self, list: list.clone(),
            given: RefCell::default(), listed: RefCell::default(), pending: RefCell::default(), expanded: RefCell::default(), nested: RefCell::default(),
        });
        on_activate(&scope, &list, &rows, |rows, index| {
            let session = rows.listed.borrow().get(index).and_then(session).map(str::to_owned);
            if let Some(session) = session {
                rows.ui.server.resume(&session);
                (rows.ui.opened)();
            }
        });
        rows.ui.finder.on_change(glib::clone!(#[weak] rows, move || rows.draw()));
        (list.upcast(), rows)
    }
}

impl Conversations {
    pub(super) fn nested(&self, session: &str) -> bool { self.nested.borrow().contains(session) }

    pub(super) fn hide(&self, session: &str) { self.pending.borrow_mut().insert(session.into()); }
    pub(super) fn hidden(&self, session: &str) -> bool { self.pending.borrow().contains(session) }
    pub(super) fn restore(&self, session: &str) { self.pending.borrow_mut().remove(session); }

    pub(super) fn commit(&self, session: &str) {
        self.restore(session);
        let mut pinned = self.pinned.borrow_mut();
        if pinned.remove(session) { self.ui.pins.save(&pinned); }
        drop(pinned);
        self.ui.server.services.delete_conversation(session);
    }

    pub(super) fn toggle_pin(&self, session: &str) {
        {
            let mut pinned = self.pinned.borrow_mut();
            if !pinned.remove(session) {
                pinned.insert(session.to_string());
            }
            self.ui.pins.save(&pinned);
        }
        (self.ui.refresh)();
    }

    /// Lists those of [conversations] searched and filtered for, [chats] being each artifact's by its slug,
    /// [current] (a session) selected.
    pub(super) fn update(self: &Rc<Self>, activity: &Activity, conversations: Vec<Listing>, chats: HashMap<String, Chats>, current: Option<&str>) {
        *self.nested.borrow_mut() = conversations.iter().flat_map(|l| l.subtasks.iter().map(|a| a.session.clone())).collect();
        self.given.replace(Given { activity: activity.clone(), conversations, chats, current: current.map(String::from) });
        self.draw();
    }

    fn draw(self: &Rc<Self>) {
        let Given { activity, conversations, chats, current } = &*self.given.borrow();
        let (filters, query) = (self.ui.finder.filters(), self.ui.finder.query());
        let rows = order_conversations(sought(conversations, chats, &filters, &query), &self.pinned.borrow(), &self.pending.borrow(), &self.expanded.borrow(), activity);
        if rows.is_empty() {
            say_empty(&self.list, if filters.is_empty() && query.is_empty() { NONE_YET } else { "No matching conversations" });
        }
        if *self.listed.borrow() != rows {
            remove_rows(&self.list);
            let now = glib::DateTime::now_local().expect("the time now");
            for item in &rows {
                match item {
                    SidebarRow::Heading(label) => {
                        let heading = gtk::Label::builder().label(*label).css_classes(["section-label"]).xalign(0.0).build();
                        let row = gtk::ListBoxRow::builder().child(&heading).selectable(false).activatable(false).css_classes(["section-heading"]).build();
                        self.list.append(&row);
                    }
                    SidebarRow::Conversation(ListedConversation { session, title, agent, time, mark, pinned, menu, subtask_count, subtasks_running, expanded }) => {
                        let row = gtk::Box::builder().spacing(theme::GAP).build();
                        let listed = gtk::ListBoxRow::builder().child(&row).build();
                        let reveal = Reveal::on(&listed);
                        let text = named(title, agent.as_deref());
                        let meta = gtk::Box::builder().spacing(theme::SPACE_XS).height_request(theme::ROW_CONTROL).build();
                        meta.append(&gtk::Label::builder().label(chat::when(*time, &now)).css_classes(["when"]).xalign(0.0).hexpand(true).valign(gtk::Align::Center).build());
                        if *subtask_count > 0 {
                            let (toggle, _) = accordion_toggle(*subtask_count, *subtasks_running, *expanded, true, title);
                            let parent_session = session.clone();
                            toggle.connect_clicked(glib::clone!(#[weak(rename_to = rows)] self, move |_| {
                                {
                                    let mut expanded = rows.expanded.borrow_mut();
                                    if !expanded.remove(&parent_session) {
                                        expanded.insert(parent_session.clone());
                                    }
                                }
                                (rows.ui.refresh)();
                            }));
                            let (expanded, running) = (*expanded, *subtasks_running);
                            reveal.then(glib::clone!(#[weak] toggle, move |row| toggle.set_visible(toggle_shown(row, expanded, running))));
                            meta.append(&toggle);
                        }
                        if *menu {
                            meta.append(&self.row_menu(&reveal, session, title, *pinned));
                        }
                        text.append(&meta);
                        row.append(&text);
                        if *pinned {
                            let pin = icon::new(icon::PIN);
                            pin.add_css_class("pin-mark");
                            row.append(&pin);
                        }
                        if let Some(mark) = row_mark(&self.ui.server, *mark, vec![session.clone()]) {
                            row.append(&mark);
                        }
                        self.list.append(&listed);
                    }
                    SidebarRow::Subtask(ListedSubtask { session, agent, title, running, mark }) => {
                        let row = gtk::Box::builder().spacing(theme::GAP).margin_start(theme::NEST).css_classes(["nested"]).build();
                        let text = named(title, agent.as_deref());
                        let state = if *running { "Running" } else { "Finished" };
                        text.append(&gtk::Label::builder()
                            .label(state)
                            .css_classes(["task-run-state", if *running { "running" } else { "finished" }])
                            .xalign(0.0)
                            .build());
                        row.append(&text);
                        if let Some(mark) = row_mark(&self.ui.server, *mark, vec![session.clone()]) {
                            row.append(&mark);
                        }
                        self.list.append(&row);
                    }
                }
            }
            *self.listed.borrow_mut() = rows;
        }
        let at = current.as_deref().and_then(|id| self.listed.borrow().iter().position(|row| session(row) == Some(id)));
        select(&self.list, at);
    }

    /// The menu button at the end of the time line of the row for [session], shown by [reveal], offering to pin or unpin
    /// it, branch it or delete it, without opening it.
    fn row_menu(self: &Rc<Self>, reveal: &Rc<Reveal>, session: &str, title: &str, pinned: bool) -> gtk::Button {
        let pin = menu_item(icon::PIN, if pinned { "Unpin" } else { "Pin" },
                            if pinned { "Unpin this conversation" } else { "Pin this conversation to the top" });
        let branch = menu_item(icon::BRANCH, "Branch", "Carry on in a copy of this conversation");
        let delete = menu_item(icon::DELETE, "Delete", "Delete this conversation");
        delete.add_css_class("danger");
        let (button, menu) = row_menu(reveal, "Conversation menu", &[&pin, &branch, &delete]);
        let session = session.to_string();
        self.on_pick(&pin, &menu, glib::clone!(#[strong] session, move |rows| rows.toggle_pin(&session)));
        self.on_pick(&branch, &menu, glib::clone!(#[strong] session, move |rows| {
            let (rows, server, session) = (Rc::downgrade(rows), rows.ui.server.clone(), session.clone());
            glib::spawn_future_local(async move {
                if server.branch(&session).await && let Some(rows) = rows.upgrade() {
                    (rows.ui.opened)();
                }
            });
        }));
        let title = title.to_string();
        self.on_pick(&delete, &menu, move |rows| (rows.ui.delete)(session.clone(), title.clone()));
        button
    }

    /// Does [act] when [item] is picked from [menu], closing it first.
    fn on_pick(self: &Rc<Self>, item: &gtk::Button, menu: &gtk::Popover, act: impl Fn(&Rc<Self>) + 'static) {
        item.connect_clicked(glib::clone!(#[weak(rename_to = rows)] self, #[weak] menu, move |_| {
            menu.popdown();
            act(&rows);
        }));
    }
}

fn session(row: &SidebarRow) -> Option<&str> {
    match row {
        SidebarRow::Conversation(c) => Some(&c.session),
        SidebarRow::Subtask(a) => Some(&a.session),
        SidebarRow::Heading(_) => None,
    }
}

fn named(title: &str, agent: Option<&str>) -> gtk::Box {
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).hexpand(true).build();
    let named = gtk::Box::builder().spacing(theme::SPACE_XS).build();
    if let Some(agent) = agent {
        named.append(&gtk::Label::builder().label(agent).css_classes(["agent"]).build());
    }
    named.append(&Faded::new(title));
    text.append(&named);
    text
}
