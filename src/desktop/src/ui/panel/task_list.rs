use std::collections::HashMap;

use crate::ui::view::TaskListing;

use super::*;
use super::faded::Faded;
use super::listing::{ListedTask, of_a_task};
use super::sidebar::{list, on_activate, remove_rows, row_mark, select};

/// Inputs and panel callback for mounting Tasks and updating its rail button.
pub(super) struct TaskList {
    pub server: Server,
    pub button: gtk::Button,
    /// The dot on the Tasks button while any task is unread.
    pub mark: gtk::Box,
    pub open: Box<dyn Fn(&str)>,
}

/// The panel's handle for updating Tasks and marking runs seen.
pub(super) struct Tasks {
    list: gtk::ListBox,
    /// Tasks in display order, including the sessions belonging to each.
    listed: RefCell<Vec<ListedTask>>,
    /// Latest finished run seen per task, kept across restarts in [Self::seen_file].
    seen: RefCell<HashMap<String, f64>>,
    seen_file: Saved<HashMap<String, f64>>,
    ui: TaskList,
}

impl Component<Rc<Tasks>> for TaskList {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Rc<Tasks>) {
        let seen_file = Saved::new(glib::user_data_dir().join("saambha/tasks_seen.json"));
        let list = list("No tasks yet");
        let tasks = Rc::new(Tasks { list: list.clone(), listed: RefCell::default(), ui: self,
            seen: RefCell::new(seen_file.load().unwrap_or_default()), seen_file });
        on_activate(&scope, &list, &tasks, |tasks, index| {
            let name = tasks.listed.borrow().get(index).map(|t| t.name.clone());
            if let Some(name) = name { (tasks.ui.open)(&name); }
        });
        (list.upcast(), tasks)
    }
}

impl Tasks {
    pub(super) fn contains(&self, session: &str) -> bool { of_a_task(&self.listed.borrow(), session) }

    pub(super) fn mark_seen(&self, name: &str) {
        let last = self.listed.borrow().iter().find(|t| t.name == name).and_then(|t| t.last);
        if let Some(last) = last {
            self.seen.borrow_mut().insert(name.to_string(), last);
            self.seen_file.save(&self.seen.borrow());
            self.listed.borrow_mut().clear(); // to draw it again, without its dot
        }
    }

    /// Lists the tasks: each one's name, when its latest run finished (or that it's running or paused), a dot
    /// if a run finished since it was last opened, and a switch for its timer.
    pub(super) fn update(&self, activity: &Activity, tasks: Vec<TaskListing>, current: Option<&str>, viewing: Option<&str>) {
        let listed: Vec<_> = tasks.into_iter().map(|task| ListedTask::of(task, activity)).collect();
        let unread = listed.iter().any(|task| task.last.is_some_and(|last| self.unseen(&task.name, last)));
        self.ui.mark.set_visible(unread);
        let tasks_button = &self.ui.button;
        tasks_button.set_tooltip_text(Some(if unread { "Tasks: something new" } else { "Tasks" }));
        if unread {
            tasks_button.update_property(&[gtk::accessible::Property::Description("Has unread tasks")]);
        } else {
            tasks_button.reset_property(gtk::AccessibleProperty::Description);
        }
        if *self.listed.borrow() != listed {
            remove_rows(&self.list);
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
                if let Some(mark) = row_mark(&self.ui.server, *mark, running_sessions.clone()) {
                    row.append(&mark);
                }
                if let Some(on) = on {
                    let switch = gtk::Switch::builder().active(*on).valign(gtk::Align::Center).tooltip_text("Runs on its schedule").build();
                    let (server, name) = (self.ui.server.clone(), name.clone());
                    switch.connect_state_set(move |_, on| {
                        server.set_task_on(&name, on);
                        glib::Propagation::Proceed
                    });
                    row.append(&switch);
                }
                let row = gtk::ListBoxRow::builder().child(&row).build();
                row.update_property(&[gtk::accessible::Property::Label(name)]);
                self.list.append(&row);
            }
            *self.listed.borrow_mut() = listed;
        }
        let at = viewing
            .and_then(|viewing| self.listed.borrow().iter().position(|task| task.name == viewing))
            .or_else(|| current.and_then(|current| self.listed.borrow().iter().position(|task| task.sessions.iter().any(|s| s == current))));
        select(&self.list, at);
    }

    /// Whether the task [name] has said something, at [last], since it was last looked at.
    fn unseen(&self, name: &str, last: f64) -> bool {
        self.seen.borrow().get(name).is_none_or(|seen| last > *seen)
    }
}
