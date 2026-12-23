//! A task's view in the chat pane: its details card and its runs, each with the subtasks it started.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{glib, pango};

use crate::agents::team::Worker;
use crate::ui::chat;
use crate::ui::server::{SubtaskRun, TaskRun};
use crate::ui::theme;

use super::sidebar::accordion_toggle;
use super::widgets::{clear, fitted};
use super::{Panel, Shown, window};

impl Panel {
    /// Opens [name]'s task view (details card and chronological run list), marking runs up to [last] seen.
    pub(super) fn open_task(self: &Rc<Self>, name: &str, last: Option<f64>) {
        if let Some(last) = last {
            self.seen.borrow_mut().insert(name.to_string(), last);
            self.seen_file.save(&self.seen.borrow());
            self.tasks_listed.borrow_mut().clear(); // to draw it again, without its dot
        }
        self.state.viewing.replace(Some(name.to_string()));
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

    /// Shows [task]'s details card and its [runs] in chronological order as clickable links, each with
    /// the agents' tasks it started nested under it.
    pub(super) fn show_task_view(self: &Rc<Self>, task: crate::tasks::Task, runs: Vec<TaskRun>) {
        let running_now: Vec<String> = {
            let activity = self.activity.borrow();
            runs.iter().flat_map(|run| std::iter::once(&run.session).chain(run.subtasks.iter().map(|a| &a.session)))
                .filter(|session| activity.running.contains(*session)).cloned().collect()
        };
        let shown = Shown::Task { name: task.name.clone(), about: task.about.clone(), runs: runs.clone(), running: running_now.clone() };
        if self.shown.borrow().as_ref() == Some(&shown) {
            return;
        }
        *self.shown.borrow_mut() = Some(shown);
        *self.window.borrow_mut() = window::Window::default();
        clear(&self.chat);
        clear(&self.pinned);
        self.toggle.set_visible(true);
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
            self.chat.append(&empty);
        } else {
            let now = glib::DateTime::now_local().expect("the time now");
            for run in runs {
                let running = running_now.contains(&run.session);
                let when = if run.time > 0.0 { chat::when(run.time, &now) } else { String::new() };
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
                self.chat.append(&button);
                if !run.subtasks.is_empty() {
                    let expanded = self.expanded_task_runs.borrow().contains(&run.session);
                    let any_running = run.subtasks.iter().any(|a| running_now.contains(&a.session));
                    let (toggle, chevron) = accordion_toggle(run.subtasks.len(), any_running, expanded, false, &accessible);
                    toggle.set_margin_start(theme::NEST);
                    toggle.set_halign(gtk::Align::Start);
                    let subtasks_box = gtk::Box::builder()
                        .orientation(gtk::Orientation::Vertical)
                        .spacing(theme::SPACE_XS)
                        .visible(expanded)
                        .build();
                    for started in &run.subtasks {
                        subtasks_box.append(&self.subtask_run(started, running_now.contains(&started.session)));
                    }
                    let run_session = run.session.clone();
                    toggle.connect_clicked(glib::clone!(
                        #[weak(rename_to = panel)] self,
                        #[weak] subtasks_box,
                        #[weak] chevron,
                        move |button| {
                            let now_expanded = {
                                let mut expanded = panel.expanded_task_runs.borrow_mut();
                                if expanded.remove(&run_session) { false } else { expanded.insert(run_session.clone()); true }
                            };
                            subtasks_box.set_visible(now_expanded);
                            chevron.set_label(if now_expanded { "▾" } else { "▸" });
                            button.update_state(&[gtk::accessible::State::Expanded(Some(now_expanded))]);
                        }
                    ));
                    self.chat.append(&toggle);
                    self.chat.append(&subtasks_box);
                }
            }
        }
        self.scroll_to_end();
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
