use std::cell::OnceCell;
use std::collections::HashMap;

use gtk::pango;

use crate::artifact_chats::Chats;
use crate::artifacts::Listed;
use crate::listings::{Kind, Listing};

use super::*;
use super::faded::Faded;
use super::finder::Finder;
use super::listing::{Category, ListedConversation, ListedSubtask, Mark, SidebarRow, heading, order_conversations, page_rows, sought};
use super::paginator::{Paged, Paginator, subtask_page};
use super::reveal::{Reveal, row_menu, toggle_shown};
use super::sidebar::{accordion_toggle, list, on_activate, row_height, row_mark, say_empty, select, set_expanded};
use super::widgets::{fitted, menu_item};

/// Inputs and panel callbacks for mounting the Conversations list.
pub(super) struct ConversationList {
    pub server: Server,
    pub finder: Finder,
    pub pins: Saved<HashSet<String>>,
    pub opened: Box<dyn Fn()>,
    pub delete: Box<dyn Fn(String, String)>,
    /// Given a conversation and an artifact's slug.
    pub open_in_artifact: Box<dyn Fn(String, String)>,
}

/// What the list is drawn from, kept to draw it again as it's searched and its categories are checked.
#[derive(Default)]
struct Given {
    activity: Activity,
    conversations: Vec<Listing>,
    /// Each artifact's conversations, by its slug.
    chats: HashMap<String, Chats>,
    /// Those to open a conversation in, in order.
    artifacts: Vec<Listed>,
    current: Option<String>,
}

/// The panel's handle for updating Conversations and resolving pending deletions.
pub(super) struct Conversations {
    ui: ConversationList,
    list: gtk::ListBox,
    paged: Paged,
    given: RefCell<Given>,
    /// How tall a conversation's row and a heading are, once measured.
    heights: OnceCell<(i32, i32)>,
    /// The rows of the page shown, in display order.
    listed: RefCell<Vec<SidebarRow>>,
    /// Sessions pinned across restarts, saved in [ConversationList::pins].
    pinned: RefCell<HashSet<String>>,
    /// Sessions hidden until Undo or permanent deletion on toast dismissal.
    pending: RefCell<HashSet<String>>,
    /// Parents whose subtask rows are shown.
    expanded: RefCell<HashSet<String>>,
    /// The page of its subtasks each parent is on, the first if it's not here.
    subtask_pages: RefCell<HashMap<String, usize>>,
    /// The paginators listed, by their parents.
    subtask_pagers: RefCell<HashMap<String, Paginator>>,
    /// All subtask sessions, even under collapsed parents; neither pinnable nor deletable.
    nested: RefCell<HashSet<String>>,
}

const NONE_YET: &str = "No conversations yet";

impl Component<Rc<Conversations>> for ConversationList {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Rc<Conversations>) {
        let list = list(NONE_YET);
        let rows = Rc::new_cyclic(|rows: &std::rc::Weak<Conversations>| Conversations {
            paged: Paged::new(&scope, "Conversations", &list, glib::clone!(#[strong] rows, move || if let Some(rows) = rows.upgrade() { rows.draw(); })),
            given: RefCell::default(), heights: OnceCell::new(), subtask_pages: RefCell::default(), subtask_pagers: RefCell::default(),
            pinned: RefCell::new(self.pins.load().unwrap_or_default()), ui: self, list: list.clone(),
            listed: RefCell::default(), pending: RefCell::default(), expanded: RefCell::default(), nested: RefCell::default(),
        });
        on_activate(&scope, &list, &rows, |rows, index| {
            let session = rows.listed.borrow().get(index).and_then(session).map(str::to_owned);
            if let Some(session) = session {
                rows.ui.server.resume(&session);
                (rows.ui.opened)();
            }
        });
        rows.ui.finder.on_change(glib::clone!(#[weak] rows, move || rows.draw()));
        (rows.paged.root.clone().upcast(), rows)
    }
}

impl Conversations {
    pub(super) fn nested(&self, session: &str) -> bool { self.nested.borrow().contains(session) }

    pub(super) fn hide(&self, session: &str) { self.pending.borrow_mut().insert(session.into()); }
    pub(super) fn restore(&self, session: &str) { self.pending.borrow_mut().remove(session); }

    pub(super) fn commit(&self, session: &str) {
        self.restore(session);
        self.unpin(session);
        if let Err(why) = self.ui.server.services.delete_conversation(session) {
            log::warn!("{session} isn't deleted: {why:?}");
        }
    }

    pub(super) fn unpin(&self, session: &str) {
        let mut pinned = self.pinned.borrow_mut();
        if pinned.remove(session) { self.ui.pins.save(&pinned); }
    }

    pub(super) fn toggle_pin(self: &Rc<Self>, session: &str) {
        {
            let mut pinned = self.pinned.borrow_mut();
            if !pinned.remove(session) {
                pinned.insert(session.to_string());
            }
            self.ui.pins.save(&pinned);
        }
        self.draw();
    }

    /// Lists those of [conversations] searched for in the checked categories, [chats] being each artifact's by its slug,
    /// [current] (a session) selected. Their menus offer to open them in [artifacts].
    pub(super) fn update(self: &Rc<Self>, activity: &Activity, conversations: Vec<Listing>, chats: HashMap<String, Chats>, artifacts: Vec<Listed>, current: Option<&str>) {
        *self.nested.borrow_mut() = conversations.iter().flat_map(|l| l.subtasks.iter().map(|a| a.session.clone())).collect();
        self.given.replace(Given { activity: activity.clone(), conversations, chats, artifacts, current: current.map(String::from) });
        self.draw();
    }

    /// Lists the page shown of what was last given, changing only the rows that differ.
    fn draw(self: &Rc<Self>) {
        let given = self.given.borrow();
        let (categories, query) = (self.ui.finder.categories(), self.ui.finder.query());
        let top = order_conversations(sought(&given.conversations, &given.chats, &categories, &query), &self.pinned.borrow(), &self.pending.borrow());
        if top.is_empty() {
            say_empty(&self.list, if categories == Category::DEFAULT && query.is_empty() { NONE_YET } else { "No matching conversations" });
        }
        let shown = self.paged.fit(top.len(), |at, first| {
            let (conversation, heading_height) = self.heights();
            conversation + if heading(&top, at, first).is_some() { heading_height } else { 0 }
        });
        let now = glib::DateTime::now_local().expect("the time now");
        let rows = page_rows(&top, shown, &self.expanded.borrow(), &self.subtask_pages.borrow(), &given.activity, |time| chat::when(time, &now));
        let before = self.listed.take();
        let kept = before.iter().zip(&rows).take_while(|(a, b)| a == b).count();
        let kept_after = before[kept..].iter().rev().zip(rows[kept..].iter().rev()).take_while(|(a, b)| a == b).count();
        for _ in kept..before.len() - kept_after {
            self.list.remove(&self.list.row_at_index(kept as i32).expect("a row listed"));
        }
        for (at, row) in rows.iter().enumerate().take(rows.len() - kept_after).skip(kept) {
            self.list.insert(&self.row(row), at as i32);
        }
        self.subtask_pagers.borrow_mut().retain(|parent, pager| {
            let listed = rows.iter().any(|row| matches!(row, SidebarRow::SubtaskPages(listed) if listed == parent));
            if listed && let Some((parent, _)) = top.iter().find(|(l, _)| l.session == *parent) {
                let (_, page, pages) = subtask_page(parent.subtasks.len(), self.subtask_pages.borrow().get(&parent.session).copied().unwrap_or(0));
                pager.show(page, pages);
            }
            listed
        });
        let at = given.current.as_deref().and_then(|id| rows.iter().position(|row| session(row) == Some(id)));
        *self.listed.borrow_mut() = rows;
        select(&self.list, at);
    }

    /// How tall a conversation's row and a heading are, whatever they say.
    fn heights(self: &Rc<Self>) -> (i32, i32) {
        *self.heights.get_or_init(|| {
            let conversation = ListedConversation { session: String::new(), title: "Title".into(), agent: None, when: "00:00".into(), mark: Mark::Idle,
                                                    pinned: false, kind: Kind::Own, subtask_count: 0, subtasks_running: false };
            let height = |row| row_height(&self.list, &self.row(&row));
            (height(SidebarRow::Conversation(conversation)), height(SidebarRow::Heading("Recent")))
        })
    }

    fn row(self: &Rc<Self>, row: &SidebarRow) -> gtk::ListBoxRow {
        match row {
            SidebarRow::Heading(label) => {
                let heading = gtk::Label::builder().label(*label).css_classes(["section-label"]).xalign(0.0).build();
                gtk::ListBoxRow::builder().child(&heading).selectable(false).activatable(false).css_classes(["section-heading"]).build()
            }
            SidebarRow::Conversation(conversation) => self.conversation(conversation),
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
                gtk::ListBoxRow::builder().child(&row).build()
            }
            SidebarRow::SubtaskPages(parent) => {
                let pager = Paginator::new("Subtasks", glib::clone!(#[weak(rename_to = rows)] self, #[strong] parent, move |page| {
                    rows.subtask_pages.borrow_mut().insert(parent.clone(), page);
                    rows.draw();
                }));
                let row = gtk::ListBoxRow::builder().child(&pager.root).selectable(false).activatable(false).focusable(false).css_classes(["pages"]).build();
                self.subtask_pagers.borrow_mut().insert(parent.clone(), pager);
                row
            }
        }
    }

    fn conversation(self: &Rc<Self>, listed: &ListedConversation) -> gtk::ListBoxRow {
        let ListedConversation { session, title, agent, when, mark, pinned, subtask_count, subtasks_running, .. } = listed;
        let (has_menu, kind_icon) = (listed.has_menu(), listed.kind_icon());
        let row = gtk::Box::builder().spacing(theme::GAP).build();
        let listed = gtk::ListBoxRow::builder().child(&row).build();
        let reveal = Reveal::on(&listed);
        let text = named(title, agent.as_deref());
        let meta = gtk::Box::builder().spacing(theme::SPACE_XS).height_request(theme::ROW_CONTROL).build();
        meta.append(&gtk::Label::builder().label(when).css_classes(["when"]).xalign(0.0).hexpand(kind_icon.is_none()).valign(gtk::Align::Center).build());
        if let Some((strokes, name)) = kind_icon {
            let icon = icon::new(strokes);
            icon.set_accessible_role(gtk::AccessibleRole::Img);
            icon.update_property(&[gtk::accessible::Property::Label(name)]);
            icon.add_css_class("kind");
            // The spare width goes here so the controls stay at the row's end.
            icon.set_hexpand(true);
            icon.set_halign(gtk::Align::Start);
            meta.append(&icon);
        }
        if *subtask_count > 0 {
            meta.append(&self.toggle(&reveal, session, title, *subtask_count, *subtasks_running));
        }
        if has_menu {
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
        listed
    }

    /// The toggle, shown by [reveal], of the [count] subtasks of [session], any of them [running] or not.
    fn toggle(self: &Rc<Self>, reveal: &Rc<Reveal>, session: &str, title: &str, count: usize, running: bool) -> gtk::Button {
        let (toggle, chevron) = accordion_toggle(count, running, self.expanded.borrow().contains(session), true, title);
        let session = session.to_string();
        reveal.then(glib::clone!(#[weak] toggle, #[weak(rename_to = rows)] self, #[strong] session, move |row| {
            toggle.set_visible(toggle_shown(row, rows.expanded.borrow().contains(&session), running));
        }));
        toggle.connect_clicked(glib::clone!(#[weak(rename_to = rows)] self, #[weak] reveal, move |toggle| {
            let expanded = !rows.expanded.borrow_mut().remove(&session);
            if expanded { rows.expanded.borrow_mut().insert(session.clone()); }
            set_expanded(toggle, &chevron, expanded);
            reveal.changed();
            rows.draw();
        }));
        toggle
    }

    /// The menu button at the end of the time line of the row for [session], shown by [reveal], offering to pin or unpin
    /// it, branch it or delete it, without opening it, or to open it in an artifact.
    fn row_menu(self: &Rc<Self>, reveal: &Rc<Reveal>, session: &str, title: &str, pinned: bool) -> gtk::Button {
        let (rows, session, title) = (Rc::downgrade(self), session.to_string(), title.to_string());
        row_menu(reveal, "Conversation menu", move |menu| {
            let Some(rows) = rows.upgrade() else { return Vec::new() };
            let pin = menu_item(icon::PIN, if pinned { "Unpin" } else { "Pin" },
                                if pinned { "Unpin this conversation" } else { "Pin this conversation to the top" });
            let branch = menu_item(icon::BRANCH, "Branch", "Carry on in a copy of this conversation");
            let delete = menu_item(icon::DELETE, "Delete", "Delete this conversation");
            delete.add_css_class("danger");
            rows.on_pick(&pin, menu, glib::clone!(#[strong] session, move |rows| rows.toggle_pin(&session)));
            rows.on_pick(&branch, menu, glib::clone!(#[strong] session, move |rows| {
                let (rows, server, session) = (Rc::downgrade(rows), rows.ui.server.clone(), session.clone());
                glib::spawn_future_local(async move {
                    if server.branch(&session).await && let Some(rows) = rows.upgrade() {
                        (rows.ui.opened)();
                    }
                });
            }));
            rows.on_pick(&delete, menu, glib::clone!(#[strong] session, #[strong] title, move |rows| (rows.ui.delete)(session.clone(), title.clone())));
            let mut items: Vec<gtk::Widget> = vec![pin.clone().upcast(), branch.clone().upcast()];
            if let Some((trigger, submenu)) = rows.open_in_artifact(menu, &session) {
                for sibling in [&pin, &branch, &delete] {
                    let motion = gtk::EventControllerMotion::new();
                    motion.connect_enter(glib::clone!(#[weak] submenu, move |_, _, _| submenu.popdown()));
                    sibling.add_controller(motion);
                }
                items.push(trigger);
            }
            items.push(delete.upcast());
            items
        })
    }

    fn open_in_artifact(self: &Rc<Self>, menu: &gtk::Popover, session: &str) -> Option<(gtk::Widget, gtk::Popover)> {
        let given = self.given.borrow();
        if given.artifacts.is_empty() { return None }
        let listed = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let toggle = menu_item(icon::ARTIFACTS, "Open in artifact", "Move this conversation to an artifact, and open it there");
        toggle.update_property(&[gtk::accessible::Property::Label("Open in artifact")]);
        let chevron = gtk::Label::builder().label("›").hexpand(true).halign(gtk::Align::End).build();
        toggle.child().and_downcast::<gtk::Box>().expect("its icon and name").append(&chevron);

        let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true)
            .width_request(theme::SIDEBAR_WIDTH).max_content_height(theme::MODEL_LIST_HEIGHT).child(&listed).build();
        // autohide=false keeps pointer motion reaching sibling items in the parent menu so hovering them closes the submenu.
        let submenu = gtk::Popover::builder().child(&scroll).css_classes(["menu"]).position(gtk::PositionType::Right)
            .autohide(false).has_arrow(false).build();
        submenu.set_parent(&toggle);
        toggle.connect_destroy(glib::clone!(#[weak] submenu, move |_| submenu.unparent()));
        toggle.connect_unmap(glib::clone!(#[weak] submenu, move |_| submenu.popdown()));

        let mut first = None;
        for Listed { slug, title, .. } in &given.artifacts {
            let label = fitted(gtk::Label::builder().label(title).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
            let item = gtk::Button::builder().child(&label).css_classes(["item"]).tooltip_text(title).build();
            item.update_property(&[gtk::accessible::Property::Label(title)]);
            self.on_pick(&item, menu, glib::clone!(#[to_owned] session, #[strong] slug, #[weak] submenu, move |rows| {
                submenu.popdown();
                (rows.ui.open_in_artifact)(session.clone(), slug.clone());
            }));
            if first.is_none() { first = Some(item.clone()); }
            listed.append(&item);
        }

        let hover = gtk::EventControllerMotion::new();
        hover.connect_enter(glib::clone!(#[weak] submenu, move |_, _, _| submenu.popup()));
        toggle.add_controller(hover);
        toggle.connect_clicked(glib::clone!(#[weak] submenu, move |_| {
            if submenu.is_visible() { submenu.popdown(); } else { submenu.popup(); }
        }));
        let first = first.expect("at least one artifact");
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(#[weak] submenu, #[weak] first, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
            if key == gtk::gdk::Key::Right {
                submenu.popup();
                first.grab_focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }));
        toggle.add_controller(keys);
        let sub_keys = gtk::EventControllerKey::new();
        sub_keys.connect_key_pressed(glib::clone!(#[weak] submenu, #[weak] toggle, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
            if matches!(key, gtk::gdk::Key::Left | gtk::gdk::Key::Escape) {
                submenu.popdown();
                toggle.grab_focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }));
        submenu.add_controller(sub_keys);
        Some((toggle.upcast(), submenu))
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
        SidebarRow::Heading(_) | SidebarRow::SubtaskPages(_) => None,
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
