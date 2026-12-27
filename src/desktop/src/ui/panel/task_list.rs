use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use std::ops::Range;

use crate::ui::view::TaskListing;

use super::*;
use super::faded::Faded;
use super::listing::{ListedTask, of_a_task};
use super::paginator::Paged;
use super::sidebar::{list, on_activate, remove_rows, row_height, row_mark, select};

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
    paged: Paged,
    /// How tall a task's row is, once measured.
    row_height: OnceCell<i32>,
    /// Tasks in display order, including the sessions belonging to each.
    listed: RefCell<Vec<ListedTask>>,
    /// Those of [Self::listed] drawn, none if they're to be drawn again.
    drawn: RefCell<Option<Range<usize>>>,
    /// The one of [Self::listed] viewed, or whose conversation is.
    selected: Cell<Option<usize>>,
    /// Latest finished run seen per task, kept across restarts in [Self::seen_file].
    seen: RefCell<HashMap<String, f64>>,
    seen_file: Saved<HashMap<String, f64>>,
    ui: TaskList,
}

impl Component<Rc<Tasks>> for TaskList {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Rc<Tasks>) {
        let seen_file = Saved::new(glib::user_data_dir().join("saambha/tasks_seen.json"));
        let list = list("No tasks yet");
        let tasks = Rc::new_cyclic(|tasks: &std::rc::Weak<Tasks>| Tasks {
            paged: Paged::new(&scope, "Tasks", &list, glib::clone!(#[strong] tasks, move || if let Some(tasks) = tasks.upgrade() { tasks.draw(); })),
            row_height: OnceCell::new(), drawn: RefCell::default(), selected: Cell::default(),
            list: list.clone(), listed: RefCell::default(), ui: self,
            seen: RefCell::new(seen_file.load().unwrap_or_default()), seen_file });
        on_activate(&scope, &list, &tasks, |tasks, index| {
            let start = tasks.drawn.borrow().as_ref().map_or(0, |drawn| drawn.start);
            let name = tasks.listed.borrow().get(start + index).map(|t| t.name.clone());
            if let Some(name) = name { (tasks.ui.open)(&name); }
        });
        (tasks.paged.root.clone().upcast(), tasks)
    }
}

impl Tasks {
    pub(super) fn contains(&self, session: &str) -> bool { of_a_task(&self.listed.borrow(), session) }

    pub(super) fn mark_seen(&self, name: &str) {
        let last = self.listed.borrow().iter().find(|t| t.name == name).and_then(|t| t.last);
        if let Some(last) = last {
            self.seen.borrow_mut().insert(name.to_string(), last);
            self.seen_file.save(&self.seen.borrow());
            self.drawn.take(); // to draw it again, without its dot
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
            *self.listed.borrow_mut() = listed;
            self.drawn.take();
        }
        let listed = self.listed.borrow();
        self.selected.set(viewing.and_then(|viewing| listed.iter().position(|task| task.name == viewing))
            .or_else(|| current.and_then(|current| listed.iter().position(|task| task.sessions.iter().any(|s| s == current)))));
        drop(listed);
        self.draw();
    }

    /// Lists the page shown of the tasks.
    fn draw(&self) {
        let listed = self.listed.borrow();
        let shown = self.paged.fit(listed.len(), |_, _| *self.row_height.get_or_init(|| row_height(&self.list, &self.row(&listed[0]))));
        if self.drawn.borrow().as_ref() != Some(&shown) {
            remove_rows(&self.list);
            for task in &listed[shown.clone()] {
                self.list.append(&self.row(task));
            }
            self.drawn.replace(Some(shown.clone()));
        }
        select(&self.list, self.selected.get().filter(|at| shown.contains(at)).map(|at| at - shown.start));
    }

    fn row(&self, task: &ListedTask) -> gtk::ListBoxRow {
        let ListedTask { name, running_sessions, last, on, running, mark, description, .. } = task;
        let row = gtk::Box::builder().spacing(theme::GAP).build();
        if !description.is_empty() {
            row.set_tooltip_text(Some(description));
        }
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).hexpand(true).build();
        text.append(&Faded::new(&task_title(name)));
        let state = match (running, on, last) {
            (true, ..) => "Running".to_string(),
            (_, Some(false), _) => "Paused".to_string(),
            (_, _, Some(last)) => chat::when(*last, &glib::DateTime::now_local().expect("the time now")),
            _ => "Not run yet".to_string(),
        };
        text.append(&gtk::Label::builder().label(state).css_classes(["when"]).xalign(0.0).build());
        row.append(&text);
        if last.is_some_and(|last| self.unseen(name, last)) {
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
        row
    }

    /// Whether the task [name] has said something, at [last], since it was last looked at.
    fn unseen(&self, name: &str, last: f64) -> bool {
        self.seen.borrow().get(name).is_none_or(|seen| last > *seen)
    }
}
