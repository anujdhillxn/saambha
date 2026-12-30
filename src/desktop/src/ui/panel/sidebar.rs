use std::rc::Rc;

use gtk::{glib, prelude::*};

use crate::status::{Watching, Work};
use crate::ui::icon;
use crate::ui::theme;

use super::{Panel, Scope, Server, Shown};
use super::listing::{Mark, working_rows};
use super::widgets::{fitted, refill, step, watch_row, working_or_stop};

/// What the sidebar shows, picked on the rail left of it.
#[derive(Clone, Copy, PartialEq, Default)]
pub(super) enum Section {
    #[default]
    Conversations,
    Tasks,
    Artifacts,
    Settings,
}

impl Section {
    pub(super) const ALL: [Section; 4] = [Section::Conversations, Section::Tasks, Section::Artifacts, Section::Settings];

    pub(super) fn name(self) -> &'static str {
        match self {
            Section::Conversations => "Conversations",
            Section::Tasks => "Tasks",
            Section::Artifacts => "Artifacts",
            Section::Settings => "Settings",
        }
    }

    pub(super) fn icon(self) -> icon::Strokes {
        match self {
            Section::Conversations => icon::CHATS,
            Section::Tasks => icon::TASKS,
            Section::Artifacts => icon::ARTIFACTS,
            Section::Settings => icon::SETTINGS,
        }
    }
}

pub(super) fn list(empty: &str) -> gtk::ListBox {
    let list = gtk::ListBox::builder().css_classes(["conversations"]).build();
    say_empty(&list, empty);
    list
}

pub(super) fn say_empty(list: &gtk::ListBox, empty: &str) {
    list.set_placeholder(Some(&fitted(gtk::Label::builder().label(empty).css_classes(["empty"]).margin_top(theme::SPACE_L)
        .wrap(true).justify(gtk::Justification::Center).build())));
}

/// Takes the rows out of [list], leaving what it says when empty, which remove_all takes out too.
pub(super) fn remove_rows(list: &gtk::ListBox) {
    while let Some(row) = list.row_at_index(0) {
        list.remove(&row);
    }
}

/// How tall [row] is in [list].
pub(super) fn row_height(list: &gtk::ListBox, row: &gtk::ListBoxRow) -> i32 {
    list.append(row); // styled only in it
    let height = row.measure(gtk::Orientation::Vertical, -1).1;
    list.remove(row);
    height
}

pub(super) fn on_activate<T: 'static>(scope: &Scope, list: &gtk::ListBox, handle: &Rc<T>, open: impl Fn(&T, usize) + 'static) {
    let activated = list.connect_row_activated(glib::clone!(#[weak] handle, move |_, row| open(&handle, row.index() as usize)));
    scope.listen(list, activated);
}

pub(super) fn select(list: &gtk::ListBox, at: Option<usize>) {
    match at.and_then(|at| list.row_at_index(at as i32)) {
        Some(row) => list.select_row(Some(&row)),
        None => list.unselect_all(),
    }
}

/// The widget for [mark] on the sidebar entry for [sessions]; watches are stopped from their own rows.
pub(super) fn row_mark(server: &Server, mark: Mark, sessions: Vec<String>) -> Option<gtk::Widget> {
    match mark {
        Mark::Idle => return None,
        Mark::Watched => return Some(working_or_stop(false).upcast()),
        Mark::Running => {}
    }
    let button = working_or_stop(true);
    let server = server.clone();
    button.connect_clicked(move |button| {
        if !sessions.is_empty() {
            for session in &sessions {
                server.stop(Some(session));
            }
            button.add_css_class("stopping"); // pulses until the run ends and its mark goes
            button.set_sensitive(false);
        }
    });
    Some(button.upcast())
}

impl super::ChatView {
    /// Lists live activity under the command: tool steps as the agent takes them, plus a working indicator
    /// row for the current task (e.g. "Thinking" or "Compacting") when neither a tool nor a draft is active.
    pub(super) fn show_working(&self, work: Option<&Work>) {
        let rows = working_rows(work, self.draft.get_visible());
        if *self.working_on.borrow() == rows {
            return;
        }
        refill(&self.working);
        for taken in &rows {
            if taken.note {
                self.working.append(&fitted(gtk::Label::builder().label(&taken.what).xalign(0.0).hexpand(true)
                    .wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build()));
            } else {
                self.working.append(&step(&taken.what, taken.done));
            }
        }
        self.working.set_visible(!rows.is_empty());
        *self.working_on.borrow_mut() = rows;
    }

    /// Lists [watches] running in this conversation, each with a hover-to-stop working indicator; none, and nothing's shown.
    pub(super) fn show_watching(&self, watches: &[Watching]) {
        if *self.watching_on.borrow() == watches {
            return;
        }
        refill(&self.watching);
        for watch in watches {
            let (server, id) = (self.server.clone(), watch.id);
            self.watching.append(&watch_row(&watch.command, move || { server.services.stop_watch(id); }));
        }
        self.watching.set_visible(!watches.is_empty());
        *self.watching_on.borrow_mut() = watches.to_vec();
    }
}

impl Panel {
    pub(super) fn toggle_details(&self) {
        let Some(Shown::Task { name, .. }) = &*self.shown.borrow() else { return };
        let mut collapsed = self.collapsed.load().unwrap_or_default();
        if !collapsed.remove(name) {
            collapsed.insert(name.clone());
        }
        self.collapsed.save(&collapsed);
        self.fold(name);
    }

    /// Shows the card of task [name], or folds it away, as last left, with the toggle to do the other.
    pub(super) fn fold(&self, name: &str) {
        let collapsed = self.collapsed.load().unwrap_or_default().contains(name);
        self.pinned.set_visible(!collapsed);
        self.header.task_details(Some(collapsed));
    }
}

/// Accessible label for an accordion toggle controlling [count] nested agent conversations.
fn accordion_accessible_label(count: usize, running: bool) -> String {
    let noun = if count == 1 { "subtask" } else { "subtasks" };
    if running { format!("{count} {noun} · Running") } else { format!("{count} {noun}") }
}

/// Says whether what [toggle], with [chevron], folds away is shown.
pub(super) fn set_expanded(toggle: &gtk::Button, chevron: &gtk::Label, expanded: bool) {
    chevron.set_label(if expanded { "▾" } else { "▸" });
    toggle.update_state(&[gtk::accessible::State::Expanded(Some(expanded))]);
}

/// A compact disclosure toggle button for nested subtask conversations, returning the button and its chevron label.
pub(super) fn accordion_toggle(count: usize, running: bool, expanded: bool, compact: bool, parent_label: &str) -> (gtk::Button, gtk::Label) {
    let chevron = gtk::Label::default();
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
    set_expanded(&button, &chevron, expanded);
    (button, chevron)
}

/// Marks [button] as on, or not.
pub(super) fn mark_on(button: &gtk::Button, on: bool) {
    if on { button.add_css_class("on") } else { button.remove_css_class("on") }
}

pub(super) fn mark_pressed(button: &gtk::Button, on: bool) {
    mark_on(button, on);
    button.update_state(&[gtk::accessible::State::Pressed(if on { gtk::AccessibleTristate::True } else { gtk::AccessibleTristate::False })]);
}
