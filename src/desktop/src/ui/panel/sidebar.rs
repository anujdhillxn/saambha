use std::collections::HashSet;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::glib;

use crate::status::{Activity, Step, Watching, Work};
use crate::ui::chat;
use crate::ui::icon;
use crate::ui::server::{Listing, TaskListing};
use crate::ui::theme;

use super::Panel;
use super::faded::Faded;
use super::widgets::{clear, menu_item, step, watch_row, working_or_stop};

/// What the sidebar shows, picked on the rail left of it.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Section {
    Conversations,
    Tasks,
    Agents,
    Settings,
}

impl Section {
    pub(super) const ALL: [Section; 4] = [Section::Conversations, Section::Tasks, Section::Agents, Section::Settings];

    pub(super) fn name(self) -> &'static str {
        match self {
            Section::Conversations => "Conversations",
            Section::Tasks => "Tasks",
            Section::Agents => "Agents",
            Section::Settings => "Settings",
        }
    }

    pub(super) fn icon(self) -> icon::Strokes {
        match self {
            Section::Conversations => icon::CHATS,
            Section::Tasks => icon::TASKS,
            Section::Agents => icon::AGENTS,
            Section::Settings => icon::SETTINGS,
        }
    }
}

/// A task as listed in the sidebar.
#[derive(PartialEq)]
pub(super) struct ListedTask {
    pub(super) name: String,
    /// Its run conversations, oldest first, then the agents' tasks they started.
    pub(super) sessions: Vec<String>,
    /// Those of [sessions] running now.
    pub(super) running_sessions: Vec<String>,
    /// When its latest finished run ran.
    pub(super) last: Option<f64>,
    /// Whether its timer is on, if it has one.
    pub(super) on: Option<bool>,
    pub(super) running: bool,
    pub(super) mark: Mark,
    pub(super) description: String,
}

impl ListedTask {
    /// [listing] as the sidebar lists it, running while it or any of its conversations is.
    pub(super) fn of(listing: TaskListing, activity: &Activity) -> ListedTask {
        let TaskListing { task, last, subtasks } = listing;
        let sessions: Vec<String> = task.runs.into_iter().chain(subtasks).collect();
        let running_sessions: Vec<String> = sessions.iter().filter(|session| activity.running.contains(*session)).cloned().collect();
        let running = task.running || !running_sessions.is_empty();
        let mark = Mark::of_many(activity, &sessions, running);
        ListedTask { name: task.name, sessions, running_sessions, last, on: task.on, running, mark, description: task.about.description }
    }
}

/// Whether [session] is one of [tasks]': those are kept, neither pinned nor deleted.
pub(super) fn of_a_task(tasks: &[ListedTask], session: &str) -> bool {
    tasks.iter().any(|task| task.sessions.iter().any(|s| s == session))
}

/// A conversation as listed in the sidebar.
#[derive(Debug, PartialEq)]
pub(super) struct ListedConversation {
    pub(super) session: String,
    pub(super) title: String,
    /// The agent whose task it is, if it's a standalone agent conversation.
    pub(super) agent: Option<String>,
    /// When it last said something.
    pub(super) time: f64,
    pub(super) mark: Mark,
    pub(super) pinned: bool,
    /// Number of subtask conversations nested under this parent.
    pub(super) subtask_count: usize,
    /// Whether any subtask conversation nested under this parent is running.
    pub(super) subtasks_running: bool,
    /// Whether this parent's subtask accordion is expanded.
    pub(super) expanded: bool,
}

/// A subtask conversation listed under its expanded parent in the sidebar.
#[derive(Debug, PartialEq)]
pub(super) struct ListedSubtask {
    pub(super) session: String,
    /// The agent it's handed to, if it's an agent's.
    pub(super) agent: Option<String>,
    pub(super) title: String,
    pub(super) running: bool,
    pub(super) mark: Mark,
}

/// A row in the sidebar's Conversations list: a section heading, a conversation, or a nested subtask.
#[derive(Debug, PartialEq)]
pub(super) enum SidebarRow {
    Heading(&'static str),
    Conversation(ListedConversation),
    Subtask(ListedSubtask),
}

/// The mark on a sidebar entry: none, a working indicator while only watched commands run in its conversation, or a
/// working indicator that stops the run under the pointer while one goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mark {
    Idle,
    Watched,
    Running,
}

impl Mark {
    /// The mark for [session], [running] if a run goes on in it.
    pub(super) fn of(activity: &Activity, session: Option<&str>, running: bool) -> Mark {
        let watched = session.is_some_and(|session| !activity.watching_in(session).is_empty());
        match (running, watched) {
            (true, _) => Mark::Running,
            (false, true) => Mark::Watched,
            (false, false) => Mark::Idle,
        }
    }

    /// The mark for a task with [sessions], [running] if any run goes on.
    pub(super) fn of_many(activity: &Activity, sessions: &[String], running: bool) -> Mark {
        let watched = sessions.iter().any(|session| !activity.watching_in(session).is_empty());
        match (running, watched) {
            (true, _) => Mark::Running,
            (false, true) => Mark::Watched,
            (false, false) => Mark::Idle,
        }
    }
}

impl Panel {
    /// Lists the tasks: each one's name, when its latest run finished (or that it's running or paused), a dot
    /// if a run finished since it was last opened, and a switch for its timer.
    pub(super) fn show_tasks(&self, tasks: Vec<TaskListing>, current: Option<&str>, viewing: Option<&str>) {
        let listed: Vec<_> = tasks.into_iter().map(|task| ListedTask::of(task, &self.activity.borrow())).collect();
        let unread = listed.iter().any(|task| task.last.is_some_and(|last| self.unseen(&task.name, last)));
        self.tasks_mark.set_visible(unread);
        let [_, tasks_button, ..] = &self.rail;
        tasks_button.set_tooltip_text(Some(if unread { "Tasks: something new" } else { "Tasks" }));
        if unread {
            tasks_button.update_property(&[gtk::accessible::Property::Description("Has unread tasks")]);
        } else {
            tasks_button.reset_property(gtk::AccessibleProperty::Description);
        }
        if *self.tasks_listed.borrow() != listed {
            self.tasks.remove_all();
            let now = glib::DateTime::now_local().expect("the time now");
            for ListedTask { name, running_sessions, last, on, running, mark, description, .. } in &listed {
                let row = gtk::Box::builder().spacing(theme::GAP).build();
                if !description.is_empty() {
                    row.set_tooltip_text(Some(description));
                }
                let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).hexpand(true).build();
                let title = task_title(name);
                text.append(&Faded::new(&title));
                let state = match (running, on, last) {
                    (true, ..) => "Running".to_string(),
                    (_, Some(false), _) => "Paused".to_string(),
                    (_, _, Some(last)) => chat::when(*last, &now),
                    _ => "Not run yet".to_string(),
                };
                text.append(&gtk::Label::builder().label(state).css_classes(["when"]).xalign(0.0).build());
                row.append(&text);
                let unseen = last.is_some_and(|last| self.unseen(name, last));
                if unseen {
                    row.append(&gtk::Label::builder().label("●").css_classes(["unread"]).valign(gtk::Align::Center).tooltip_text("Something new").build());
                }
                if let Some(mark) = self.mark(*mark, running_sessions.clone()) {
                    row.append(&mark);
                }
                if let Some(on) = on {
                    let switch = gtk::Switch::builder().active(*on).valign(gtk::Align::Center).tooltip_text("Runs on its schedule").build();
                    let (server, name) = (self.server.clone(), name.clone());
                    switch.connect_state_set(move |_, on| {
                        server.set_task_on(&name, on);
                        glib::Propagation::Proceed
                    });
                    row.append(&switch);
                }
                let row = gtk::ListBoxRow::builder().child(&row).build();
                row.update_property(&[gtk::accessible::Property::Label(name)]);
                self.tasks.append(&row);
            }
            *self.tasks_listed.borrow_mut() = listed;
        }
        let at = viewing
            .and_then(|viewing| self.tasks_listed.borrow().iter().position(|task| task.name == viewing))
            .or_else(|| current.and_then(|current| self.tasks_listed.borrow().iter().position(|task| task.sessions.iter().any(|s| s == current))));
        match at.and_then(|at| self.tasks.row_at_index(at as i32)) {
            Some(row) => self.tasks.select_row(Some(&row)),
            None => self.tasks.unselect_all(),
        }
    }

    /// Whether the task [name] has said something, at [last], since it was last looked at.
    fn unseen(&self, name: &str, last: f64) -> bool {
        self.seen.borrow().get(name).is_none_or(|seen| last > *seen)
    }

    /// Lists [conversations], [current] (a session) selected.
    pub(super) fn show_conversations(self: &Rc<Self>, conversations: &[Listing], current: Option<&str>) {
        *self.nested_subtasks.borrow_mut() = conversations.iter().flat_map(|l| l.subtasks.iter().map(|a| a.session.clone())).collect();
        let activity = self.activity.borrow();
        let pinned = self.pinned_sessions.borrow();
        let pending = self.pending_deletes.borrow();
        let expanded = self.expanded_conversations.borrow();
        let rows = order_conversations(conversations, &pinned, &pending, &expanded, &activity);
        drop((activity, pinned, pending, expanded));
        if *self.listed.borrow() != rows {
            self.conversations.remove_all();
            let now = glib::DateTime::now_local().expect("the time now");
            for item in &rows {
                match item {
                    SidebarRow::Heading(label) => {
                        let heading = gtk::Label::builder().label(*label).css_classes(["section-label"]).xalign(0.0).build();
                        let row = gtk::ListBoxRow::builder().child(&heading).selectable(false).activatable(false).css_classes(["section-heading"]).build();
                        self.conversations.append(&row);
                    }
                    SidebarRow::Conversation(ListedConversation { session, title, agent, time, mark, pinned, subtask_count, subtasks_running, expanded }) => {
                        let row = gtk::Box::builder().spacing(theme::GAP).build();
                        let listed = gtk::ListBoxRow::builder().child(&row).build();
                        let reveal = Reveal::on(&listed);
                        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).hexpand(true).build();
                        let named = gtk::Box::builder().spacing(theme::SPACE_XS).build();
                        if let Some(agent) = agent {
                            named.append(&gtk::Label::builder().label(agent).css_classes(["agent"]).build());
                        }
                        named.append(&Faded::new(title));
                        text.append(&named);
                        let meta = gtk::Box::builder().spacing(theme::SPACE_XS).height_request(theme::ROW_CONTROL).build();
                        meta.append(&gtk::Label::builder().label(chat::when(*time, &now)).css_classes(["when"]).xalign(0.0).hexpand(true).valign(gtk::Align::Center).build());
                        if *subtask_count > 0 {
                            let (toggle, _) = accordion_toggle(*subtask_count, *subtasks_running, *expanded, true, title);
                            let parent_session = session.clone();
                            toggle.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| {
                                {
                                    let mut expanded = panel.expanded_conversations.borrow_mut();
                                    if !expanded.remove(&parent_session) {
                                        expanded.insert(parent_session.clone());
                                    }
                                }
                                panel.show(None);
                            }));
                            let (expanded, running) = (*expanded, *subtasks_running);
                            reveal.then(glib::clone!(#[weak] toggle, move |row| toggle.set_visible(toggle_shown(row, expanded, running))));
                            meta.append(&toggle);
                        }
                        meta.append(&self.row_menu(&reveal, session, title, *pinned));
                        text.append(&meta);
                        row.append(&text);
                        if *pinned {
                            let pin = icon::new(icon::PIN);
                            pin.add_css_class("pin-mark");
                            pin.set_valign(gtk::Align::Center);
                            row.append(&pin);
                        }
                        if let Some(mark) = self.mark(*mark, vec![session.clone()]) {
                            row.append(&mark);
                        }
                        self.conversations.append(&listed);
                    }
                    SidebarRow::Subtask(ListedSubtask { session, agent, title, running, mark }) => {
                        let row = gtk::Box::builder().spacing(theme::GAP).margin_start(theme::NEST).css_classes(["nested"]).build();
                        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).hexpand(true).build();
                        let named = gtk::Box::builder().spacing(theme::SPACE_XS).build();
                        if let Some(agent) = agent {
                            named.append(&gtk::Label::builder().label(agent).css_classes(["agent"]).build());
                        }
                        named.append(&Faded::new(title));
                        text.append(&named);
                        let state = if *running { "Running" } else { "Finished" };
                        text.append(&gtk::Label::builder()
                            .label(state)
                            .css_classes(["task-run-state", if *running { "running" } else { "finished" }])
                            .xalign(0.0)
                            .build());
                        row.append(&text);
                        if let Some(mark) = self.mark(*mark, vec![session.clone()]) {
                            row.append(&mark);
                        }
                        self.conversations.append(&row);
                    }
                }
            }
            *self.listed.borrow_mut() = rows;
        }
        let at = current.and_then(|current| self.listed.borrow().iter().position(|item| match item {
            SidebarRow::Conversation(c) => c.session == current,
            SidebarRow::Subtask(a) => a.session == current,
            SidebarRow::Heading(_) => false,
        }));
        match at.and_then(|at| self.conversations.row_at_index(at as i32)) {
            Some(row) => self.conversations.select_row(Some(&row)),
            None => self.conversations.unselect_all(),
        }
    }

    /// The menu button at the end of the time line of the row for [session], shown by [reveal], offering to pin or unpin
    /// it, branch it or delete it, without opening it.
    fn row_menu(self: &Rc<Self>, reveal: &Rc<Reveal>, session: &str, title: &str, pinned: bool) -> gtk::Button {
        let button = gtk::Button::builder().child(&icon::new(icon::MENU)).css_classes(["row-menu"]).tooltip_text(ROW_MENU).build();
        button.update_property(&[gtk::accessible::Property::Label(ROW_MENU)]);
        let items = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let pin = menu_item(icon::PIN, if pinned { "Unpin" } else { "Pin" },
                            if pinned { "Unpin this conversation" } else { "Pin this conversation to the top" });
        let branch = menu_item(icon::BRANCH, "Branch", "Carry on in a copy of this conversation");
        let delete = menu_item(icon::DELETE, "Delete", "Delete this conversation");
        delete.add_css_class("danger");
        for item in [&pin, &branch, &delete] {
            items.append(item);
        }
        // Below the button and lined up with its right edge, like the models' popup above the model.
        let menu = gtk::Popover::builder().child(&items).css_classes(["menu"]).position(gtk::PositionType::Bottom)
            .halign(gtk::Align::End).has_arrow(false).build();
        menu.set_parent(&button);
        button.connect_destroy(glib::clone!(#[weak] menu, move |_| menu.unparent()));
        button.connect_clicked(glib::clone!(#[weak] menu, #[weak] reveal, move |_| {
            reveal.set(|row| row.open = true);
            menu.popup();
        }));
        menu.connect_closed(glib::clone!(#[weak] reveal, move |_| reveal.set(|row| row.open = false)));
        reveal.then(glib::clone!(#[weak] button, move |row| button.set_visible(menu_shown(row))));
        let session = session.to_string();
        self.on_pick(&pin, &menu, glib::clone!(#[strong] session, move |panel| panel.toggle_pin(&session)));
        self.on_pick(&branch, &menu, glib::clone!(#[strong] session, move |panel| {
            let (panel, session) = (panel.clone(), session.clone());
            glib::spawn_future_local(async move {
                if panel.server.branch(&session).await {
                    panel.viewing.replace(None);
                    panel.show(None);
                    panel.focus();
                }
            });
        }));
        let title = title.to_string();
        self.on_pick(&delete, &menu, move |panel| panel.delete_conversation(session.clone(), title.clone()));
        button
    }

    /// Does [act] when [item] is picked from [menu], closing it first.
    fn on_pick(self: &Rc<Self>, item: &gtk::Button, menu: &gtk::Popover, act: impl Fn(&Rc<Panel>) + 'static) {
        item.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, #[weak] menu, move |_| {
            menu.popdown();
            act(&panel);
        }));
    }

    /// The widget for [mark] on the sidebar entry for [sessions]; watches are stopped from their own rows.
    fn mark(&self, mark: Mark, sessions: Vec<String>) -> Option<gtk::Widget> {
        match mark {
            Mark::Idle => None,
            Mark::Watched => Some(working_or_stop(false).upcast()),
            Mark::Running => Some(self.running_mark(sessions).upcast()),
        }
    }

    /// The mark on a sidebar entry while a run goes on in [sessions]: a working indicator, a stop button under the pointer.
    fn running_mark(&self, sessions: Vec<String>) -> gtk::Button {
        let button = working_or_stop(true);
        let server = self.server.clone();
        button.connect_clicked(move |button| {
            if !sessions.is_empty() {
                for session in &sessions {
                    server.stop(Some(session));
                }
                button.add_css_class("stopping"); // pulses until the run ends and its mark goes
                button.set_sensitive(false);
            }
        });
        button
    }

    /// Lists live activity under the command: tool steps as the agent takes them, plus a working indicator
    /// row for the current task (e.g. "Thinking" or "Compacting") when no tool step is active.
    pub(super) fn show_working(&self, work: Option<&Work>) {
        let rows = working_rows(work);
        if *self.working_on.borrow() == rows {
            return;
        }
        clear(&self.working);
        for taken in &rows {
            self.working.append(&step(&taken.what, taken.done));
        }
        self.working.set_visible(!rows.is_empty());
        *self.working_on.borrow_mut() = rows;
    }

    /// Lists [watches] running in this conversation, each with a hover-to-stop working indicator; none, and nothing's shown.
    pub(super) fn show_watching(&self, watches: &[Watching]) {
        if *self.watching_on.borrow() == watches {
            return;
        }
        clear(&self.watching);
        for watch in watches {
            let (server, id) = (self.server.clone(), watch.id);
            self.watching.append(&watch_row(&watch.command, move || server.stop_watch(id)));
        }
        self.watching.set_visible(!watches.is_empty());
        *self.watching_on.borrow_mut() = watches.to_vec();
    }

    /// Shows the card of task [name], or folds it away, as last left, with the toggle to do the other.
    pub(super) fn fold(&self, name: &str) {
        let collapsed = self.collapsed.load().unwrap_or_default().contains(name);
        self.pinned.set_visible(!collapsed);
        self.toggle.set_child(Some(&icon::new(if collapsed { icon::EXPAND } else { icon::COLLAPSE })));
        self.toggle.set_tooltip_text(Some(if collapsed { "Show the task's details" } else { "Hide the task's details" }));
    }
}

/// A task's name as a title: "job-search" is "Job search".
pub(super) fn task_title(name: &str) -> String {
    let mut title = name.replace('-', " ");
    if let Some(first) = title.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    title
}

const ROW_MENU: &str = "Conversation menu";

/// What's going on with a conversation's row, which decides which of its controls show.
#[derive(Clone, Copy, Default)]
struct RowState {
    hovered: bool,
    /// Whether focus is on the row or one of its controls, moved there by the keyboard: focus a click
    /// leaves behind doesn't keep the controls shown once the pointer goes.
    focused: bool,
    /// Whether the row's menu is open.
    open: bool,
    /// Whether the focus in the row came by a click, so focus coming back to it (as its menu closes,
    /// by a key or not) isn't the keyboard's either; it ends as focus leaves the row or a key moves it.
    clicked: bool,
    /// Whether a press on the row is being handled, so focus coming in now comes by the click.
    pressing: bool,
}

impl RowState {
    /// A press on the row, before it moves focus.
    fn press(&mut self) {
        self.pressing = true;
        if self.focused {
            self.clicked = true;
            self.focused = false;
        }
    }

    /// The press is handled: a click that never brought focus in leaves no mark.
    fn pressed(&mut self) {
        self.pressing = false;
    }

    fn focus_in(&mut self) {
        self.clicked |= self.pressing;
        self.focused = !self.clicked;
    }

    /// Focus leaves the row; while its menu is open it has only gone to the menu.
    fn focus_out(&mut self) {
        self.focused = false;
        self.clicked &= self.open;
    }

    /// A key that moves focus, pressed while focus is in the row: it's the keyboard's from here.
    fn focus_key(&mut self) {
        if !self.open {
            self.clicked = false;
            self.focused = true;
        }
    }
}

/// Whether a row's menu button shows: while the row is pointed at or its menu open, and while the
/// keyboard is on it, so it can be reached without a pointer.
fn menu_shown(row: RowState) -> bool {
    row.hovered || row.focused || row.open
}

/// Whether a parent row's subtask toggle shows: while the row is pointed at, its subtasks are listed
/// or one of them runs.
fn toggle_shown(row: RowState, expanded: bool, running: bool) -> bool {
    row.hovered || expanded || running
}

type Show = Box<dyn Fn(RowState)>;

/// Follows a row's [RowState], telling its controls whenever it changes.
#[derive(Default)]
struct Reveal {
    state: std::cell::Cell<RowState>,
    shows: std::cell::RefCell<Vec<Show>>,
}

impl Reveal {
    /// Follows [row], as the pointer and keyboard come and go; the row's controllers keep it.
    fn on(row: &gtk::ListBoxRow) -> Rc<Reveal> {
        let reveal = Rc::new(Reveal::default());
        let motion = gtk::EventControllerMotion::new();
        motion.connect_contains_pointer_notify(glib::clone!(#[strong] reveal, move |motion| {
            let hovered = motion.contains_pointer();
            reveal.set(|row| row.hovered = hovered);
        }));
        row.add_controller(motion);
        let click = gtk::GestureClick::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        click.connect_pressed(glib::clone!(#[strong] reveal, move |_, _, _, _| {
            reveal.set(RowState::press);
            // The press moves focus as it's handled, before any idle callback.
            glib::idle_add_local_once(glib::clone!(#[weak] reveal, move || reveal.set(RowState::pressed)));
        }));
        row.add_controller(click);
        // Seen before the key moves focus; a move out of the row then ends it through focus_out.
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        keys.connect_key_pressed(glib::clone!(#[strong] reveal, move |_, key, _, _| {
            use gtk::gdk::Key;
            if [Key::Tab, Key::ISO_Left_Tab, Key::Up, Key::Down, Key::Left, Key::Right].contains(&key) {
                reveal.set(RowState::focus_key);
            }
            glib::Propagation::Proceed
        }));
        row.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        focus.connect_contains_focus_notify(glib::clone!(#[strong] reveal, move |focus| {
            if focus.contains_focus() {
                reveal.set(RowState::focus_in);
            } else {
                reveal.set(RowState::focus_out);
            }
        }));
        row.add_controller(focus);
        reveal
    }

    /// Calls [show] with the row's state, now and whenever it changes.
    fn then(&self, show: impl Fn(RowState) + 'static) {
        show(self.state.get());
        self.shows.borrow_mut().push(Box::new(show));
    }

    fn set(&self, change: impl FnOnce(&mut RowState)) {
        let mut state = self.state.get();
        change(&mut state);
        self.state.set(state);
        for show in self.shows.borrow().iter() {
            show(state);
        }
    }
}

/// Accessible label for an accordion toggle controlling [count] nested agent conversations.
fn accordion_accessible_label(count: usize, running: bool) -> String {
    let noun = if count == 1 { "subtask" } else { "subtasks" };
    if running { format!("{count} {noun} · Running") } else { format!("{count} {noun}") }
}

/// A compact disclosure toggle button for nested subtask conversations, returning the button and its chevron label.
pub(super) fn accordion_toggle(count: usize, running: bool, expanded: bool, compact: bool, parent_label: &str) -> (gtk::Button, gtk::Label) {
    let chevron = gtk::Label::new(Some(if expanded { "▾" } else { "▸" }));
    let text = if compact {
        count.to_string()
    } else {
        format!("{count} {}", if count == 1 { "subtask" } else { "subtasks" })
    };
    let content = gtk::Box::builder().spacing(theme::SPACE_XS).build();
    content.append(&chevron);
    content.append(&gtk::Label::new(Some(&text)));
    if running {
        content.append(&gtk::Label::builder().label("●").css_classes(["accordion-running"]).build());
    }
    let button = gtk::Button::builder().child(&content).css_classes(["accordion-toggle"]).build();
    let label = accordion_accessible_label(count, running);
    button.update_property(&[
        gtk::accessible::Property::Label(&label),
        gtk::accessible::Property::Description(parent_label),
    ]);
    button.update_state(&[gtk::accessible::State::Expanded(Some(expanded))]);
    (button, chevron)
}

/// Builds the sidebar's Conversations rows: pinned conversations newest-first under "Pinned",
/// followed by unpinned conversations under "Recent" when any are pinned, hiding pending deletes
/// and expanding nested agent conversations only for parents in [expanded].
pub(super) fn order_conversations(
    conversations: &[Listing],
    pinned: &HashSet<String>,
    pending_deletes: &HashSet<String>,
    expanded: &HashSet<String>,
    activity: &Activity,
) -> Vec<SidebarRow> {
    let mut pinned_items = Vec::new();
    let mut recent_items = Vec::new();
    for l in conversations {
        if pending_deletes.contains(&l.session) {
            continue;
        }
        let is_pinned = pinned.contains(&l.session);
        let is_expanded = !l.subtasks.is_empty() && expanded.contains(&l.session);
        let subtasks_running = l.subtasks.iter().any(|a| activity.running.contains(&a.session));
        let target = if is_pinned { &mut pinned_items } else { &mut recent_items };
        target.push(SidebarRow::Conversation(ListedConversation {
            session: l.session.clone(),
            title: l.title.clone(),
            agent: l.agent.clone(),
            time: l.time,
            mark: Mark::of(activity, Some(&l.session), activity.running.contains(&l.session)),
            pinned: is_pinned,
            subtask_count: l.subtasks.len(),
            subtasks_running,
            expanded: is_expanded,
        }));
        if is_expanded {
            for a in &l.subtasks {
                let running = activity.running.contains(&a.session);
                target.push(SidebarRow::Subtask(ListedSubtask {
                    session: a.session.clone(),
                    agent: a.agent.clone(),
                    title: a.title.clone(),
                    running,
                    mark: Mark::of(activity, Some(&a.session), running),
                }));
            }
        }
    }
    let mut rows = Vec::new();
    if !pinned_items.is_empty() {
        rows.push(SidebarRow::Heading("Pinned"));
        rows.extend(pinned_items);
        if !recent_items.is_empty() {
            rows.push(SidebarRow::Heading("Recent"));
            rows.extend(recent_items);
        }
    } else {
        rows.extend(recent_items);
    }
    rows
}

/// The live activity rows shown below the messages for a running conversation.
pub(super) fn working_rows(work: Option<&Work>) -> Vec<Step> {
    let Some(work) = work else { return Vec::new() };
    let mut rows = work.steps.clone();
    if !rows.iter().any(|s| !s.done) {
        let label = if rows.is_empty() && !work.task.is_empty() {
            work.task.clone()
        } else {
            "Thinking".to_string()
        };
        rows.push(Step { what: label, done: false });
    }
    rows
}

/// Marks [button] as on, or not.
pub(super) fn mark_on(button: &gtk::Button, on: bool) {
    if on { button.add_css_class("on") } else { button.remove_css_class("on") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::server::SubtaskRun;

    #[test]
    fn a_rows_menu_shows_while_pointed_at_focused_or_open() {
        let row = |hovered, focused, open| RowState { hovered, focused, open, ..RowState::default() };
        assert!(!menu_shown(row(false, false, false)));
        assert!(menu_shown(row(true, false, false)));
        assert!(menu_shown(row(false, true, false)));
        assert!(menu_shown(row(false, false, true)), "kept while its menu is open, the pointer gone to it");
    }

    #[test]
    fn only_keyboard_focus_keeps_a_rows_menu_shown() {
        let mut row = RowState::default();
        let click = |row: &mut RowState, takes_focus: bool| {
            row.press();
            if takes_focus {
                row.focus_in();
            }
            row.pressed();
        };
        row.focus_in();
        assert!(menu_shown(row), "tabbed into");
        click(&mut row, false);
        row.open = true;
        row.focus_out();
        row.open = false;
        row.focus_in();
        assert!(!menu_shown(row), "focus back from a menu clicked open while tabbed into, closed by a key");
        row.focus_key();
        assert!(menu_shown(row), "tabbed within the clicked row");
        row.focus_out();
        click(&mut row, true);
        assert!(!menu_shown(row), "clicked into");
        row.focus_key();
        assert!(menu_shown(row), "tabbed within the row clicked into");
        click(&mut row, false);
        assert!(!menu_shown(row), "clicked while tabbed into, so off the row it hides");
        row.focus_out();
        let mut row = RowState::default();
        click(&mut row, false);
        row.focus_in();
        assert!(menu_shown(row), "tabbed into after a click there that never took focus");
        let mut row = RowState { open: true, ..RowState::default() };
        click(&mut row, true);
        row.focus_key();
        assert!(!row.focused, "a key in its open menu isn't the row's");
    }

    #[test]
    fn a_parents_subtask_toggle_shows_while_pointed_at_expanded_or_running() {
        let hovered = RowState { hovered: true, ..RowState::default() };
        let focused = RowState { focused: true, open: true, ..RowState::default() };
        assert!(!toggle_shown(RowState::default(), false, false));
        assert!(!toggle_shown(focused, false, false));
        assert!(toggle_shown(hovered, false, false));
        assert!(toggle_shown(RowState::default(), true, false));
        assert!(toggle_shown(RowState::default(), false, true));
    }

    fn news(subtasks: &[&str]) -> TaskListing {
        let task = crate::tasks::Task { name: "news".into(), on: Some(true), runs: vec!["news-1".into()], running: false, about: Default::default() };
        TaskListing { task, last: Some(1.0), subtasks: subtasks.iter().map(|a| (*a).into()).collect() }
    }

    // TASK-4
    #[test]
    fn a_task_runs_while_an_agents_task_its_run_started_does() {
        let activity = Activity { running: vec!["apply".into()], ..Activity::default() };

        let listed = ListedTask::of(news(&["apply"]), &activity);
        let idle = ListedTask::of(news(&[]), &activity);

        assert_eq!((listed.running, listed.mark, listed.running_sessions), (true, Mark::Running, vec!["apply".to_string()]));
        assert_eq!((idle.running, idle.mark), (false, Mark::Idle));
    }

    // TASK-5
    #[test]
    fn an_agents_task_a_run_started_is_neither_pinned_nor_deleted() {
        let tasks = [ListedTask::of(news(&["apply"]), &Activity::default())];

        assert!(of_a_task(&tasks, "news-1"));
        assert!(of_a_task(&tasks, "apply"));
        assert!(!of_a_task(&tasks, "chat"));
    }

    fn watching(conversation: &str) -> Activity {
        Activity { watching: vec![Watching { id: 1, conversation: conversation.into(), command: "make".into() }], ..Activity::default() }
    }

    #[test]
    fn mark_is_a_plain_working_indicator_while_only_a_watch_runs() {
        assert_eq!(Mark::of(&watching("a"), Some("a"), false), Mark::Watched);
    }

    #[test]
    fn mark_stops_the_run_while_one_goes_on_even_with_a_watch() {
        assert_eq!(Mark::of(&watching("a"), Some("a"), true), Mark::Running);
        assert_eq!(Mark::of(&Activity::default(), Some("a"), true), Mark::Running);
    }

    #[test]
    fn mark_ignores_watches_in_other_conversations() {
        assert_eq!(Mark::of(&watching("b"), Some("a"), false), Mark::Idle);
        assert_eq!(Mark::of(&watching("b"), None, false), Mark::Idle);
    }

    #[test]
    fn working_rows_shows_task_indicator_when_no_steps_yet() {
        let work = Work { conversation: "c1".into(), task: "Thinking".into(), steps: Vec::new() };
        assert_eq!(working_rows(Some(&work)), vec![Step { what: "Thinking".into(), done: false }]);

        let compacting = Work { conversation: "c1".into(), task: "Compacting".into(), steps: Vec::new() };
        assert_eq!(working_rows(Some(&compacting)), vec![Step { what: "Compacting".into(), done: false }]);
    }

    #[test]
    fn working_rows_does_not_duplicate_indicator_while_a_tool_step_runs() {
        let steps = vec![
            Step { what: "skill spotify".into(), done: true },
            Step { what: "bash: playerctl play".into(), done: false },
        ];
        let work = Work { conversation: "c1".into(), task: "Running bash: playerctl play".into(), steps: steps.clone() };
        assert_eq!(working_rows(Some(&work)), steps);
    }

    #[test]
    fn working_rows_appends_thinking_indicator_once_all_steps_finish() {
        let steps = vec![Step { what: "skill spotify".into(), done: true }];
        let work = Work { conversation: "c1".into(), task: "Running skill spotify".into(), steps };
        assert_eq!(working_rows(Some(&work)), vec![
            Step { what: "skill spotify".into(), done: true },
            Step { what: "Thinking".into(), done: false },
        ]);
    }

    #[test]
    fn working_rows_is_empty_when_not_working() {
        assert!(working_rows(None).is_empty());
    }

    fn listing(session: &str, time: f64, subtasks: Vec<SubtaskRun>) -> Listing {
        Listing { session: session.into(), title: session.into(), time, agent: None, subtasks }
    }

    #[test]
    fn order_conversations_groups_pinned_above_recent_and_hides_pending_deletes() {
        let listings = vec![listing("c3", 30.0, vec![]), listing("c2", 20.0, vec![]), listing("c1", 10.0, vec![])];
        let empty = HashSet::new();
        let activity = Activity::default();

        // Without pins, no section headings are inserted.
        let flat = order_conversations(&listings, &empty, &empty, &empty, &activity);
        let flat_sessions: Vec<_> = flat.iter().map(|r| match r {
            SidebarRow::Heading(h) => format!("#{h}"),
            SidebarRow::Conversation(c) => c.session.clone(),
            SidebarRow::Subtask(a) => format!(">{}", a.session),
        }).collect();
        assert_eq!(flat_sessions, ["c3", "c2", "c1"]);

        // Pinning c1 and c3 puts them newest-first under Pinned, with c2 under Recent.
        let pinned: HashSet<String> = ["c1".into(), "c3".into()].into();
        let grouped = order_conversations(&listings, &pinned, &empty, &empty, &activity);
        let grouped_rows: Vec<_> = grouped.iter().map(|r| match r {
            SidebarRow::Heading(h) => format!("#{h}"),
            SidebarRow::Conversation(c) => format!("{}:{}", c.session, c.pinned),
            SidebarRow::Subtask(a) => format!(">{}", a.session),
        }).collect();
        assert_eq!(grouped_rows, ["#Pinned", "c3:true", "c1:true", "#Recent", "c2:false"]);

        // Pending deletes are hidden; if all unpinned are hidden, Recent heading is omitted.
        let pending: HashSet<String> = ["c2".into()].into();
        let hidden = order_conversations(&listings, &pinned, &pending, &empty, &activity);
        let hidden_rows: Vec<_> = hidden.iter().map(|r| match r {
            SidebarRow::Heading(h) => format!("#{h}"),
            SidebarRow::Conversation(c) => c.session.clone(),
            SidebarRow::Subtask(a) => format!(">{}", a.session),
        }).collect();
        assert_eq!(hidden_rows, ["#Pinned", "c3", "c1"]);
    }

    // CHAT-19
    #[test]
    fn order_conversations_collapses_nested_subtasks_by_default_and_expands_on_toggle() {
        let subtasks = vec![
            SubtaskRun { session: "a1".into(), agent: Some("saambha-code".into()), title: "Fix".into(), time: 11.0 },
            SubtaskRun { session: "a2".into(), agent: None, title: "Look up".into(), time: 12.0 },
        ];
        let listings = vec![listing("c2", 20.0, vec![]), listing("c1", 10.0, subtasks)];
        let empty = HashSet::new();
        let activity = Activity { running: vec!["a2".into()], ..Activity::default() };

        // Collapsed by default: nested subtasks are hidden, parent carries count and running flag.
        let collapsed = order_conversations(&listings, &empty, &empty, &empty, &activity);
        assert_eq!(collapsed.len(), 2);
        let SidebarRow::Conversation(parent) = &collapsed[1] else { panic!("expected parent row") };
        assert_eq!((parent.subtask_count, parent.subtasks_running, parent.expanded), (2, true, false));

        // Expanded: nested subtasks appear right under their parent in chronological order.
        let expanded: HashSet<String> = ["c1".into()].into();
        let open = order_conversations(&listings, &empty, &empty, &expanded, &activity);
        let summary: Vec<String> = open.iter().map(|r| match r {
            SidebarRow::Heading(h) => format!("#{h}"),
            SidebarRow::Conversation(c) => format!("{}:{}({})", c.session, c.subtask_count, c.expanded),
            SidebarRow::Subtask(a) => format!(">{}:{}:{}", a.session, a.agent.as_deref().unwrap_or("-"), a.running),
        }).collect();
        assert_eq!(summary, ["c2:0(false)", "c1:2(true)", ">a1:saambha-code:false", ">a2:-:true"]);
    }
}
