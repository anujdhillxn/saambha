//! A task's view in the chat pane: its details card and its runs, each with the subtasks it started.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{glib, pango};

use crate::agents::team::Worker;
use crate::ui::chat;
use crate::listings::{SubtaskRun, TaskRun};
use crate::ui::theme;

use super::show_more::{Growing, on_resize, show_more, subtasks_shown};
use super::sidebar::{accordion_toggle, set_expanded};
use super::widgets::fitted;
use super::{Panel, Shown, window};

/// A task's runs, the newest first.
struct Runs {
    list: gtk::Box,
    growing: Growing,
    runs: Vec<TaskRun>,
    /// Those of them and their subtasks running now.
    running: Vec<String>,
    /// How tall a run is once measured, by whether it's without a preview and without subtasks.
    heights: RefCell<HashMap<(bool, bool), i32>>,
    /// How many of [Self::runs] are listed.
    drawn: Cell<usize>,
}

/// The subtasks [run] started, listed under it.
struct Nested {
    root: gtk::Box,
    list: gtk::Box,
    more: gtk::Button,
    run: TaskRun,
    /// How many of its subtasks are listed.
    drawn: Cell<usize>,
    /// The conversations running now.
    running: Vec<String>,
}

impl Panel {
    pub(super) fn open_task(self: &Rc<Self>, name: &str) {
        self.tasks.mark_seen(name);
        self.state.viewing.replace(Some(name.to_string()));
        self.runs_loaded.set(0);
        self.close_artifact();
        self.server.new_conversation();
        self.show(None);
    }

    /// Opens a task run's full conversation so the user can read it and send follow-up messages.
    fn open_run(self: &Rc<Self>, session: &str) {
        self.state.viewing.replace(None);
        self.server.resume(session);
        self.show(None);
        self.focus();
    }

    /// Shows [task]'s details card and its [runs], the newest first.
    pub(super) fn show_task_view(self: &Rc<Self>, task: crate::tasks::Task, runs: Vec<TaskRun>) {
        let running_now: Vec<String> = {
            let activity = self.activity.borrow();
            runs.iter().flat_map(|run| std::iter::once(&run.session).chain(run.subtasks.iter().map(|a| &a.session)))
                .filter(|session| activity.running.contains(*session)).cloned().collect()
        };
        let shown = Shown::Task { name: task.name.clone(), about: task.about.clone(), runs: runs.clone(), running: running_now.clone() };
        let scrolled = match &*self.shown.borrow() {
            Some(before) if *before == shown => return,
            Some(Shown::Task { name, .. }) if *name == task.name => self.scroller.vadjustment().value(),
            _ => 0.0,
        };
        *self.shown.borrow_mut() = Some(shown);
        let view = self.mount(window::Window::default());
        view.fix();
        self.fold(&task.name);

        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).css_classes(["task-about"]).build();
        let run_button = gtk::Button::builder().label("Run now").halign(gtk::Align::Start).margin_top(theme::SPACE_XXS).build();
        let (server, name) = (self.server.clone(), task.name.clone());
        run_button.connect_clicked(move |button| {
            server.run_task_now(&name);
            button.set_label("Started: its run shows below");
            button.set_sensitive(false);
        });
        for (text, class) in [(task.about.description, "title"), (task.about.schedule, "when"), (task.about.command, "details")] {
            if !text.is_empty() {
                card.append(&gtk::Label::builder().label(text).css_classes([class]).xalign(0.0).wrap(true)
                    .wrap_mode(pango::WrapMode::WordChar).selectable(true).build());
            }
        }
        card.append(&run_button);
        self.pinned.append(&card);

        if runs.is_empty() {
            let empty = gtk::Label::builder()
                .label("No runs yet")
                .css_classes(["empty"])
                .wrap(true)
                .justify(gtk::Justification::Center)
                .vexpand(true)
                .build();
            view.chat.append(&empty);
            return;
        }
        let runs = Rc::new_cyclic(|this: &Weak<Runs>| Runs {
            list: gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_S).build(),
            growing: Growing::new("Runs", self.runs_loaded.clone(), glib::clone!(#[weak(rename_to = panel)] self, #[strong] this, move || {
                if let Some(runs) = this.upgrade() { panel.draw_runs(&runs); }
            })),
            runs, running: running_now, heights: RefCell::default(), drawn: Cell::default(),
        });
        let listed = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_S).build();
        listed.append(&runs.list);
        listed.append(&runs.growing.button);
        view.chat.append(&listed);
        self.draw_runs(&runs);
        self.scroller.vadjustment().set_value(scrolled);
        on_resize(&view.scope, &self.scroller, glib::clone!(#[weak(rename_to = panel)] self, move || panel.draw_runs(&runs)));
    }

    /// Lists those of [runs] asked for, and no fewer than fit in the view with their subtasks folded away.
    fn draw_runs(self: &Rc<Self>, runs: &Runs) {
        let height = |at: usize| {
            let run = &runs.runs[at];
            let kind = (run.preview.is_empty(), run.subtasks.is_empty());
            let height = *runs.heights.borrow_mut().entry(kind).or_insert_with(|| {
                let row = self.run(run, &runs.running, false);
                runs.list.append(&row); // styled only in it
                let height = row.measure(gtk::Orientation::Vertical, -1).1;
                runs.list.remove(&row);
                height
            });
            height + if at == 0 { 0 } else { theme::SPACE_S }
        };
        let view = match self.scroller.height() {
            0 => theme::PANEL_TALLEST, // not laid out yet
            height => height,
        };
        let shown = runs.growing.fit(runs.runs.len(), view - theme::SPACE_XS - theme::SPACE_M, height);
        let drawn = runs.drawn.replace(shown);
        for _ in shown..drawn {
            runs.list.remove(&runs.list.last_child().expect("a run listed"));
        }
        for run in runs.runs.iter().take(shown).skip(drawn) {
            runs.list.append(&self.run(run, &runs.running, self.expanded_task_runs.borrow().contains(&run.session)));
        }
    }

    /// The link to [run], and under it the toggle of the subtasks it started, shown if it's [expanded].
    fn run(self: &Rc<Self>, run: &TaskRun, running_now: &[String], expanded: bool) -> gtk::Box {
        let row = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_S).build();
        let when = if run.time > 0.0 { chat::when(run.time, &glib::DateTime::now_local().expect("the time now")) } else { String::new() };
        let running = running_now.contains(&run.session);
        let state = if running { "Running" } else { "Finished" };
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XS).hexpand(true).build();
        let header = gtk::Box::builder().spacing(theme::GAP).hexpand(true).build();
        if !when.is_empty() {
            header.append(&gtk::Label::builder().label(&when).css_classes(["when"]).xalign(0.0).build());
        }
        header.append(&gtk::Label::builder()
            .label(state)
            .css_classes(["task-run-state", if running { "running" } else { "finished" }])
            .hexpand(true)
            .xalign(1.0)
            .build());
        content.append(&header);
        if !run.preview.is_empty() {
            content.append(&fitted(gtk::Label::builder()
                .label(&run.preview)
                .css_classes(["task-run-preview"])
                .xalign(0.0)
                .ellipsize(pango::EllipsizeMode::End)
                .build()));
        }
        let button = gtk::Button::builder().child(&content).css_classes(["task-run"]).hexpand(true).build();
        let accessible = match (when.is_empty(), run.preview.is_empty()) {
            (false, false) => format!("{when} · {state} · {}", run.preview),
            (false, true) => format!("{when} · {state}"),
            (true, false) => format!("{state} · {}", run.preview),
            (true, true) => state.to_string(),
        };
        button.update_property(&[gtk::accessible::Property::Label(&accessible)]);
        let session = run.session.clone();
        button.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| panel.open_run(&session)));
        row.append(&button);
        if run.subtasks.is_empty() {
            return row;
        }
        let any_running = run.subtasks.iter().any(|a| running_now.contains(&a.session));
        let (toggle, chevron) = accordion_toggle(run.subtasks.len(), any_running, expanded, false, &accessible);
        toggle.set_margin_start(theme::NEST);
        toggle.set_halign(gtk::Align::Start);
        row.append(&toggle);
        let nested = Rc::new_cyclic(|this: &Weak<Nested>| {
            let (session, count) = (run.session.clone(), run.subtasks.len());
            Nested {
                root: gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XS).visible(expanded).build(),
                list: gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XS).build(),
                more: show_more("Subtasks", glib::clone!(#[strong(rename_to = panel)] Rc::downgrade(self), #[strong] session, move || {
                    (panel.upgrade().map_or(0, |panel| panel.run_subtasks_shown(&session, count)), count)
                }), glib::clone!(#[weak(rename_to = panel)] self, #[strong] this, move |more| {
                    let Some(nested) = this.upgrade() else { return };
                    panel.run_subtasks_loaded.borrow_mut().insert(session.clone(), more);
                    panel.draw_subtasks(&nested);
                })),
                run: run.clone(),
                drawn: Cell::default(),
                running: running_now.to_vec(),
            }
        });
        nested.root.append(&nested.list);
        nested.root.append(&nested.more);
        row.append(&nested.root);
        if expanded { self.draw_subtasks(&nested); }
        toggle.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |toggle| {
            let session = &nested.run.session;
            let expanded = !panel.expanded_task_runs.borrow_mut().remove(session);
            if expanded {
                panel.expanded_task_runs.borrow_mut().insert(session.clone());
                panel.draw_subtasks(&nested);
            }
            nested.root.set_visible(expanded);
            set_expanded(toggle, &chevron, expanded);
        }));
        row
    }

    fn run_subtasks_shown(&self, session: &str, count: usize) -> usize {
        subtasks_shown(count, self.run_subtasks_loaded.borrow().get(session).copied())
    }

    /// Lists those that show of the subtasks a run started, below any listed already.
    fn draw_subtasks(self: &Rc<Self>, nested: &Nested) {
        let count = nested.run.subtasks.len();
        let shown = self.run_subtasks_shown(&nested.run.session, count);
        for started in &nested.run.subtasks[nested.drawn.replace(shown)..shown] {
            nested.list.append(&self.subtask_run(started, nested.running.contains(&started.session)));
        }
        nested.more.set_visible(shown < count);
    }

    /// The link, nested under its run, to the subtask [started], [running] or finished.
    fn subtask_run(self: &Rc<Self>, started: &SubtaskRun, running: bool) -> gtk::Button {
        let state = if running { "Running" } else { "Finished" };
        let content = gtk::Box::builder().spacing(theme::SPACE_XS).hexpand(true).build();
        if let Some(agent) = &started.agent {
            content.append(&gtk::Label::builder().label(agent).css_classes(["agent"]).build());
        }
        content.append(&fitted(gtk::Label::builder().label(&started.title).xalign(0.0).ellipsize(pango::EllipsizeMode::End).hexpand(true).build()));
        content.append(&gtk::Label::builder().label(state).css_classes(["task-run-state", if running { "running" } else { "finished" }]).build());
        let button = gtk::Button::builder().child(&content).css_classes(["task-run", "task-subtask"]).margin_start(theme::NEST).hexpand(true).build();
        button.update_property(&[gtk::accessible::Property::Label(&subtask_run_label(started, state))]);
        let session = started.session.clone();
        button.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| panel.open_run(&session)));
        button
    }
}

/// The footer's label and tooltip for what the next command runs with: [worker]'s harness and model on
/// its task (its name, once its AGENT.md is gone), else main Saambha's [harness], [model] and [effort].
pub(super) fn running(worker: Option<&Worker>, harness: &str, model: &str, effort: &str) -> (String, String) {
    match worker {
        Some(Worker { runs: Some((harness, model)), agent }) => (format!("{harness} · {model}"), format!("{agent} runs {harness}, {model}")),
        Some(Worker { agent, runs: None }) => (agent.clone(), format!("{agent}: its AGENT.md is missing")),
        None => (format!("{harness} · {model}"), format!("{harness}, {model}, {effort} effort")),
    }
}

/// What a screen reader says of the link to the subtask [started], in [state].
fn subtask_run_label(started: &SubtaskRun, state: &str) -> String {
    let prefix = match &started.agent {
        Some(agent) => format!("{agent}'s task"),
        None => "Subtask".into(),
    };
    match started.title.as_str() {
        "" => format!("{prefix} · {state}"),
        title => format!("{prefix}: {title} · {state}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_footer_names_an_agents_harness_and_model_on_its_task_and_main_saambhas_elsewhere() {
        let worker = |runs: Option<(&str, &str)>| Worker { agent: "saambha-code".into(), runs: runs.map(|(h, m)| (h.into(), m.into())) };
        assert_eq!(running(None, "claude", "opus", "high"), ("claude · opus".into(), "claude, opus, high effort".into()));
        assert_eq!(running(Some(&worker(Some(("agy", "gemini")))), "claude", "opus", "high"), ("agy · gemini".into(), "saambha-code runs agy, gemini".into()));
        assert_eq!(running(Some(&worker(None)), "claude", "opus", "high").0, "saambha-code");
    }

    #[test]
    fn an_agents_task_under_a_run_is_named_by_agent_title_and_state() {
        let started = SubtaskRun { session: "apply".into(), agent: Some("saambha-code".into()), title: "Apply to Acme".into(), time: 1.0 };
        assert_eq!(subtask_run_label(&started, "Running"), "saambha-code's task: Apply to Acme · Running");
        assert_eq!(subtask_run_label(&SubtaskRun { title: String::new(), ..started.clone() }, "Finished"), "saambha-code's task · Finished");
        assert_eq!(subtask_run_label(&SubtaskRun { agent: None, ..started }, "Finished"), "Subtask: Apply to Acme · Finished");
    }
}
