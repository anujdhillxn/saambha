//! First launch runs before the HTTPS listener. Settings opens the same pages over a running chat.

mod ai;
mod probe;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::glib;
use serde::{Deserialize, Serialize};

use crate::agent::preferences::Picks;
use crate::ui::{saved::Saved, server::Server, theme};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(super) enum Page { Welcome, Ai, Voice, Desktop, Review }

#[derive(Serialize, Deserialize)]
struct Draft {
    page: Page,
    selected: Vec<Picks>,
    default: String,
    ready: Vec<Picks>,
    deferred: Vec<String>,
    login: Option<bool>,
}

impl Draft {
    fn ready(&self, name: &str) -> Option<&Picks> {
        self.ready.iter().find(|p| p.harness == name && self.selected.contains(p))
    }

    fn validated(&self) -> Option<&Picks> {
        self.selected.iter().all(|p| self.ready.contains(p) || self.deferred.contains(&p.harness))
            .then(|| self.ready(&self.default)).flatten()
    }

    fn update(&mut self, name: &str) {
        self.ready.retain(|p| self.selected.contains(p));
        self.deferred.retain(|n| n != name);
        if self.ready(&self.default).is_none() {
            self.default = self.ready.first().map(|p| p.harness.clone()).unwrap_or_default();
        }
    }
}

struct Wizard {
    window: gtk::Window,
    server: Server,
    draft: RefCell<Draft>,
    file: Option<Saved<Draft>>,
    start: Page,
    title: gtk::Label,
    body: gtk::Box,
    error: gtk::Label,
    back: gtk::Button,
    next: gtk::Button,
    defaults: RefCell<std::collections::HashMap<&'static str, glib::WeakRef<gtk::Button>>>,
    running: RefCell<Vec<tokio::task::AbortHandle>>,
    finished: Cell<bool>,
    login: Cell<Option<bool>>,
}

fn label(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).wrap(true).xalign(0.).build()
}

fn column() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, theme::SPACE_L)
}

fn row() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, theme::SPACE_M)
}

pub fn first_run(server: &Server) -> bool {
    let main = glib::MainLoop::new(None, false);
    let wizard = Wizard::new(server, None, Page::Welcome, true);
    wizard.window.connect_close_request(glib::clone!(#[strong] main, move |_| { main.quit(); glib::Propagation::Proceed }));
    wizard.window.present();
    main.run();
    wizard.finished.get()
}

pub(super) fn present(server: &Server, parent: Option<&gtk::Window>, page: Page) -> gtk::Window {
    let wizard = Wizard::new(server, parent, page, false);
    wizard.window.present();
    wizard.window.clone()
}

impl Wizard {
    fn new(server: &Server, parent: Option<&gtk::Window>, start: Page, first: bool) -> Rc<Self> {
        let window = gtk::Window::builder().title("Set up Saambha").default_width(theme::SETUP_WIDTH)
            .default_height(theme::SETUP_HEIGHT).modal(true).build();
        window.set_transient_for(parent);
        let content = column();
        content.set_margin_top(theme::EDGE);
        content.set_margin_bottom(theme::EDGE);
        content.set_margin_start(theme::EDGE);
        content.set_margin_end(theme::EDGE);
        window.set_child(Some(&content));
        let title = label("");
        title.add_css_class("title-1");
        content.append(&title);
        let body = column();
        content.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&body).build());
        let error = label("");
        error.add_css_class("dim-label");
        content.append(&error);
        let buttons = row();
        let back = gtk::Button::with_label("Back");
        let next = gtk::Button::builder().hexpand(true).halign(gtk::Align::End).css_classes(["suggested-action"]).build();
        buttons.append(&back);
        buttons.append(&next);
        content.append(&buttons);
        let file = first.then(|| Saved::<Draft>::new(server.settings.preferences_file.with_file_name("setup-draft.json")));
        let mut draft = file.as_ref().and_then(Saved::load).unwrap_or_else(|| {
            let selected = if first { Vec::new() } else { server.services.harnesses.setup() };
            Draft { page: start, selected, default: server.services.harnesses.defaults().harness,
                    ready: Vec::new(), deferred: Vec::new(), login: None }
        });
        draft.ready.retain(|p| draft.selected.contains(p) && probe::installed(&server.settings, &p.harness)
            && server.services.harnesses.get(&p.harness).is_some());
        if first && !matches!(draft.page, Page::Welcome | Page::Ai) && draft.validated().is_none() {
            draft.page = Page::Ai;
        }
        let wizard = Rc::new(Self { window, server: server.clone(), draft: RefCell::new(draft), file, start,
            title, body, error, back, next, defaults: RefCell::default(), running: RefCell::default(), finished: Cell::default(), login: Cell::default() });
        wizard.next.connect_clicked(glib::clone!(#[weak] wizard, move |_| wizard.advance()));
        wizard.back.connect_clicked(glib::clone!(#[weak] wizard, move |_| {
            let page = wizard.draft.borrow().page;
            if page == wizard.start { wizard.window.close(); return; }
            wizard.show(match page {
                Page::Review => Page::Desktop, Page::Desktop => Page::Voice, Page::Voice => Page::Ai, _ => Page::Welcome
            });
        }));
        // The window owns the controller until closed, including when opened from the sidebar.
        let owner = RefCell::new(Some(wizard.clone()));
        wizard.window.connect_close_request(move |window| {
            let Some(wizard) = owner.take() else { return glib::Propagation::Proceed };
            wizard.cancel_jobs();
            if let Some(file) = &wizard.file {
                if wizard.finished.get() { file.remove(); } else { file.save(&wizard.draft.borrow()); }
            }
            window.set_child(gtk::Widget::NONE);
            glib::Propagation::Proceed
        });
        let page = wizard.draft.borrow().page;
        wizard.show(page);
        wizard
    }

    fn cancel_jobs(&self) {
        for job in self.running.take() { job.abort(); }
    }

    fn show(self: &Rc<Self>, page: Page) {
        self.cancel_jobs();
        self.draft.borrow_mut().page = page;
        self.error.remove_css_class("error");
        self.error.set_text("");
        while let Some(child) = self.body.first_child() { self.body.remove(&child); }
        self.back.set_label(if page == self.start { if self.file.is_some() { "Quit" } else { "Cancel" } } else { "Back" });
        self.next.set_sensitive(true);
        self.next.set_label(if self.start != Page::Welcome { "Save" } else { match page {
            Page::Welcome => "Set up Saambha", Page::Review => "Finish", _ => "Continue"
        }});
        let title = match page {
            Page::Welcome => "Welcome to Saambha", Page::Ai => "Choose AI", Page::Voice => "Voice",
            Page::Desktop => "Desktop", Page::Review => "Review",
        };
        self.title.set_text(title);
        if self.start == Page::Welcome && page != Page::Welcome {
            let steps = label("");
            let names = ["Choose AI", "Voice", "Desktop", "Review"];
            steps.set_markup(&names.map(|name| if name == title { format!("<b>{name}</b>") } else { name.into() }).join("   →   "));
            self.body.append(&steps);
        }
        match page {
            Page::Welcome => {
                self.body.append(&label("Saambha can run commands, open apps and change files with your account’s permissions."));
                self.body.append(&label("Choose AI   →   Voice   →   Desktop   →   Review"));
                self.body.append(&label("You’ll need one working AI connection. Voice and starting at login are optional."));
            }
            Page::Ai => self.ai(),
            Page::Voice => self.voice(),
            Page::Desktop => self.desktop(),
            Page::Review => self.review(),
        }
    }

    fn advance(self: &Rc<Self>) {
        let page = self.draft.borrow().page;
        if self.start == Page::Welcome && page != Page::Review {
            self.show(match page {
                Page::Welcome => Page::Ai, Page::Ai => Page::Voice, Page::Voice => Page::Desktop, _ => Page::Review
            });
            return;
        }
        if let Err(why) = self.save() { self.error.add_css_class("error"); self.error.set_text(&why); return; }
        self.finished.set(true);
        self.window.close();
    }

    fn set_login(&self, enabled: bool) -> bool {
        let action = if enabled { "enable" } else { "disable" };
        let changed = std::process::Command::new("systemctl").args(["--user", action, "saambha.service"])
            .status().is_ok_and(|s| s.success());
        if changed { self.login.set(Some(enabled)); }
        changed
    }

    fn save(&self) -> Result<(), String> {
        let d = self.draft.borrow();
        let login = d.login.zip(self.login.get()).filter(|(new, old)| new != old);
        if login.is_some_and(|(enabled, _)| !self.set_login(enabled)) {
            return Err("Could not change login startup. Keep the existing setting and retry.".into());
        }
        if matches!(self.start, Page::Welcome | Page::Ai) {
            let default = d.validated().ok_or("Choose a tested default.")?;
            if let Err(why) = self.server.services.harnesses.finish_setup(default, &d.selected, &d.ready) {
                if login.is_some_and(|(_, old)| !self.set_login(old)) {
                    return Err(format!("{why}. Could not restore login startup."));
                }
                return Err(why);
            }
        }
        Ok(())
    }

    fn voice(self: &Rc<Self>) {
        self.body.append(&label("Optional · Try local speech recognition and playback, or continue with typed chat. The microphone test never runs the transcript."));
        let s = &self.server.settings;
        let mic = gtk::Button::with_label("Test microphone");
        let speaker = gtk::Button::with_label("Test speaker");
        let status = label("");
        let buttons = row();
        buttons.append(&mic);
        buttons.append(&speaker);
        self.body.append(&buttons);
        self.body.append(&status);
        mic.set_sensitive(s.whisper_bin.is_file() && s.whisper_model.is_file());
        speaker.set_sensitive(s.piper_bin.is_file() && s.piper_voice.is_file());
        if !mic.is_sensitive() || !speaker.is_sensitive() {
            status.set_text("Some speech tools or models are missing. You can skip this step.");
        }
        speaker.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| {
            wizard.server.services.speaker.speak("This is how Saambha sounds.");
        }));
        mic.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, #[weak] status, move |button| {
            status.set_text("Recording for three seconds…");
            button.set_sensitive(false);
            let services = wizard.server.services.clone();
            let job = wizard.server.runtime.spawn(async move {
                let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
                let wav = dir.path().join("test.wav");
                let result = tokio::process::Command::new("sox").args(["-d", "-r", "16000", "-c", "1"])
                    .arg(&wav).args(["trim", "0", "3"]).kill_on_drop(true).output().await;
                if !result.is_ok_and(|o| o.status.success()) { return Err("Check microphone access and SoX.".into()); }
                services.transcriber.transcribe(&wav).await
            });
            wizard.running.borrow_mut().push(job.abort_handle());
            let button = button.clone();
            glib::spawn_future_local(async move {
                if let Ok(result) = job.await {
                    button.set_sensitive(true);
                    status.set_text(&result.unwrap_or_else(|e| e));
                }
            });
        }));
        if self.start == Page::Welcome {
            let skip = gtk::Button::with_label("Skip voice");
            skip.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| wizard.show(Page::Desktop)));
            self.body.append(&skip);
        }
    }

    fn desktop(self: &Rc<Self>) {
        let login = gtk::CheckButton::with_label("Start on login");
        self.body.append(&login);
        if self.login.get().is_none() {
            let result = std::process::Command::new("systemctl").args(["--user", "is-enabled", "saambha.service"]).output();
            if let Ok(out) = result {
                let state = String::from_utf8_lossy(&out.stdout);
                if matches!(state.trim(), "enabled" | "disabled") {
                    let enabled = state.trim() == "enabled";
                    self.login.set(Some(enabled));
                    self.draft.borrow_mut().login.get_or_insert(enabled);
                }
            }
        }
        login.set_sensitive(self.login.get().is_some());
        if self.login.get().is_none() {
            self.body.append(&label("The Saambha user service is unavailable. You can still launch manually."));
        }
        login.set_active(self.draft.borrow().login.unwrap_or(false));
        login.connect_toggled(glib::clone!(#[weak(rename_to = wizard)] self, move |button| {
            wizard.draft.borrow_mut().login = Some(button.is_active());
        }));
        let shortcut = crate::settings::repo(&crate::settings::root()).join("scripts/saambha-trigger.sh");
        if shortcut.is_file() {
            self.body.append(&label("To use voice, add this command as a custom shortcut in your desktop’s keyboard settings. Press once to record and again to send."));
            let command = label(&shortcut.display().to_string());
            command.set_selectable(true);
            self.body.append(&command);
        }
    }

    fn review(self: &Rc<Self>) {
        let d = self.draft.borrow();
        for p in &d.selected {
            let state = if d.default == p.harness { "Default" } else if d.ready.contains(p) { "Ready" } else { "Deferred" };
            self.body.append(&label(&format!("{}  ·  {}  ·  {}  ·  {state}", p.harness, p.model, p.effort)));
        }
        self.body.append(&label(if d.login.unwrap_or(false) { "Start on login" } else { "Launch manually" }));
        for (name, page) in [("Edit AI", Page::Ai), ("Edit voice", Page::Voice), ("Edit desktop", Page::Desktop)] {
            let button = gtk::Button::with_label(name);
            button.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| wizard.show(page)));
            self.body.append(&button);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_selection_needs_a_test_or_deferral_and_an_edit_invalidates_only_that_test() {
        let local = Picks { harness: "builtin".into(), model: "local".into(), effort: "off".into() };
        let hosted = Picks { harness: "codex".into(), model: "cloud".into(), effort: "high".into() };
        let mut d = Draft { page: Page::Ai, selected: vec![local.clone(), hosted.clone()], default: String::new(),
            ready: vec![local.clone()], deferred: vec![], login: None };
        d.update("builtin");
        assert!(d.validated().is_none());
        d.deferred.push("codex".into());
        assert_eq!(d.validated(), Some(&local));
        d.ready.push(hosted.clone());
        d.update("codex");
        assert_eq!(d.validated(), Some(&local));
        d.default = "codex".into();
        assert_eq!(d.validated(), Some(&hosted));
        d.selected[1].model = "another".into();
        d.update("codex");
        assert_eq!(d.ready, std::slice::from_ref(&local));
        assert!(d.validated().is_none());
        d.selected.pop();
        d.update("codex");
        assert_eq!(d.validated(), Some(&local));
    }
}
