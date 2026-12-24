use std::rc::Rc;

use gtk::prelude::*;
use gtk::glib;

use crate::status::{Watching, Work};
use crate::ui::chat;
use crate::ui::icon;
use crate::ui::server::{Listing, TaskListing};
use crate::ui::theme;

use super::Panel;
use super::faded::Faded;
use super::listing::{ListedConversation, ListedSubtask, ListedTask, Mark, SidebarRow, order_conversations, task_title, working_rows};
use super::reveal::{Reveal, menu_shown, toggle_shown};
use super::widgets::{clear, menu_item, step, watch_row, working_or_stop};

/// What the sidebar shows, picked on the rail left of it.
#[derive(Clone, Copy, PartialEq, Default)]
pub(super) enum Section {
    #[default]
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
            let (panel, server, session) = (Rc::downgrade(panel), panel.server.clone(), session.clone());
            glib::spawn_future_local(async move {
                if server.branch(&session).await && let Some(panel) = panel.upgrade() {
                    panel.state.viewing.replace(None);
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

}

impl super::ChatView {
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

}

impl Panel {
    /// Shows the card of task [name], or folds it away, as last left, with the toggle to do the other.
    pub(super) fn fold(&self, name: &str) {
        let collapsed = self.collapsed.load().unwrap_or_default().contains(name);
        self.pinned.set_visible(!collapsed);
        self.toggle.set_child(Some(&icon::new(if collapsed { icon::EXPAND } else { icon::COLLAPSE })));
        self.toggle.set_tooltip_text(Some(if collapsed { "Show the task's details" } else { "Hide the task's details" }));
    }
}

const ROW_MENU: &str = "Conversation menu";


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

/// Marks [button] as on, or not.
pub(super) fn mark_on(button: &gtk::Button, on: bool) {
    if on { button.add_css_class("on") } else { button.remove_css_class("on") }
}
