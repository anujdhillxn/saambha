//! The *Install* flow the wizard and Settings share: the command it will run, with *Run* and *Cancel*,
//! then its latest output line while it runs, and on failure its last error with *Install* again.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use tokio::runtime::Handle;

use crate::ui::theme;

#[derive(Clone, PartialEq, Debug)]
enum State { Offered, Confirming, Running(String), Failed(String) }

impl State {
    fn note(&self) -> Option<String> {
        match self {
            Self::Offered | Self::Confirming => None,
            Self::Running(said) if said.is_empty() => Some("Installing…".into()),
            Self::Running(said) => Some(said.clone()),
            Self::Failed(why) => Some(format!("Install failed: {why}")),
        }
    }
}

/// An *Install* button that runs [command] once confirmed, writing its notes with [note], and calls
/// [done] when it succeeds. The widget keeps its state, so its holder may move it between parents.
pub(in crate::ui) fn installer(runtime: Handle, command: String, note: fn(&str) -> gtk::Label, done: impl Fn() + 'static) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, theme::SPACE_M);
    let flow = Rc::new(Flow { root: root.downgrade(), runtime, command, note, done: Box::new(done), state: RefCell::new(State::Offered) });
    flow.show();
    root
}

struct Flow {
    root: glib::WeakRef<gtk::Box>,
    runtime: Handle,
    command: String,
    note: fn(&str) -> gtk::Label,
    done: Box<dyn Fn()>,
    state: RefCell<State>,
}

impl Flow {
    fn set(self: &Rc<Self>, state: State) {
        self.state.replace(state);
        self.show();
    }

    fn show(self: &Rc<Self>) {
        let Some(root) = self.root.upgrade() else { return };
        while let Some(child) = root.first_child() { root.remove(&child); }
        let state = self.state.borrow().clone();
        if let Some(note) = state.note() { root.append(&(self.note)(&note)); }
        let button = |text: &str, next: Box<dyn Fn(&Rc<Self>)>| {
            let button = gtk::Button::builder().label(text).halign(gtk::Align::Start).build();
            // The buttons own the flow, and its running install while it runs: it holds its widget weakly.
            let flow = self.clone();
            button.connect_clicked(move |_| next(&flow));
            button
        };
        match state {
            State::Offered | State::Failed(_) => root.append(&button("Install", Box::new(|f: &Rc<Self>| f.set(State::Confirming)))),
            State::Confirming => {
                let shown = (self.note)(&self.command);
                shown.add_css_class("monospace");
                shown.set_selectable(true);
                root.append(&shown);
                let choices = gtk::Box::new(gtk::Orientation::Horizontal, theme::SPACE_M);
                choices.append(&button("Run", Box::new(|f: &Rc<Self>| f.run())));
                choices.append(&button("Cancel", Box::new(|f: &Rc<Self>| f.set(State::Offered))));
                root.append(&choices);
            }
            State::Running(_) => {}
        }
    }

    fn run(self: &Rc<Self>) {
        self.set(State::Running(String::new()));
        let (lines, mut said) = tokio::sync::mpsc::unbounded_channel();
        let command = self.command.clone();
        let job = self.runtime.spawn(async move { super::install::run(&command, lines).await });
        // Leaving the wizard's page, or closing it, stops the install with its widget.
        if let Some(root) = self.root.upgrade() {
            let job = job.abort_handle();
            root.connect_destroy(move |_| job.abort());
        }
        let flow = self.clone();
        glib::spawn_future_local(async move {
            while let Some(line) = said.recv().await { flow.set(State::Running(line)); }
            match job.await.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(()) => { flow.set(State::Offered); (flow.done)(); }
                Err(why) => flow.set(State::Failed(why)),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // SETUP-4, HARN-1
    #[test]
    fn an_install_says_its_latest_line_while_it_runs_and_its_last_error_when_it_fails() {
        assert_eq!(State::Offered.note(), None);
        assert_eq!(State::Confirming.note(), None);
        assert_eq!(State::Running(String::new()).note().as_deref(), Some("Installing…"));
        assert_eq!(State::Running("50%".into()).note().as_deref(), Some("50%"));
        assert_eq!(State::Failed("no network".into()).note().as_deref(), Some("Install failed: no network"));
    }
}
