//! First launch runs before the HTTPS listener. Settings opens the same pages over a running chat.

mod ai;
mod probe;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::glib;
use serde::{Deserialize, Serialize};

use crate::agent::preferences::Picks;
use crate::shortcut::{self, Desktop};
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
    /// The voice shortcut to bind, as a GTK accelerator.
    #[serde(default)]
    shortcut: Option<String>,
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
    /// Its own window, or none when it's a page of the Settings view.
    window: Option<gtk::Window>,
    content: gtk::Box,
    server: Server,
    draft: RefCell<Draft>,
    file: Option<Saved<Draft>>,
    start: Page,
    steps: gtk::Box,
    title: gtk::Label,
    body: gtk::Box,
    error: gtk::Label,
    back: gtk::Button,
    next: gtk::Button,
    defaults: RefCell<std::collections::HashMap<&'static str, glib::WeakRef<gtk::Button>>>,
    running: RefCell<Vec<tokio::task::AbortHandle>>,
    finished: Cell<bool>,
    login: Cell<Option<bool>>,
    /// This desktop, if Saambha can bind its shortcuts, and the voice shortcut bound there now.
    desktop: Option<Desktop>,
    bound: RefCell<Option<String>>,
}

fn label(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).wrap(true).xalign(0.).build()
}

fn note(text: &str) -> gtk::Label {
    let note = label(text);
    note.add_css_class("setup-note");
    note
}

fn card_row(icon: &str, title: &str, detail: &str) -> gtk::Box {
    let line = row();
    line.add_css_class("setup-card");
    line.set_spacing(theme::SPACE_XL);
    let image = gtk::Image::from_icon_name(icon);
    image.add_css_class("setup-icon");
    line.append(&image);
    let text = column();
    text.set_hexpand(true);
    text.set_spacing(theme::SPACE_XS);
    let heading = label(title);
    heading.add_css_class("heading");
    text.append(&heading);
    text.append(&note(detail));
    line.append(&text);
    line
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
    let window = wizard.window.clone().expect("its window");
    window.connect_close_request(glib::clone!(#[strong] main, move |_| { main.quit(); glib::Propagation::Proceed }));
    window.present();
    main.run();
    wizard.finished.get()
}

/// A page of the wizard shown in the Settings view, saving in place; its jobs stop when it's dropped.
pub(super) struct Embedded(Rc<Wizard>);

impl Embedded {
    pub(super) fn new(server: &Server, page: Page) -> Embedded {
        Embedded(Wizard::new(server, None, page, false))
    }

    pub(super) fn widget(&self) -> &gtk::Box {
        &self.0.content
    }
}

impl Drop for Embedded {
    fn drop(&mut self) {
        self.0.cancel_jobs();
    }
}

impl Wizard {
    /// The wizard on [start]: in a window of its own on the first run, else embedded in Settings.
    fn new(server: &Server, parent: Option<&gtk::Window>, start: Page, first: bool) -> Rc<Self> {
        let content = column();
        content.add_css_class("setup");
        content.set_vexpand(true);
        let window = first.then(|| {
            let window = gtk::Window::builder().title("Set up Saambha").default_width(theme::SETUP_WIDTH)
                .default_height(theme::SETUP_HEIGHT).modal(true).build();
            window.set_transient_for(parent);
            window.add_css_class("setup");
            window.set_child(Some(&content));
            window
        });
        let header = column();
        header.add_css_class("setup-header");
        let steps = row();
        steps.set_homogeneous(true);
        header.append(&steps);
        let title = label("");
        title.add_css_class("setup-title");
        header.append(&title);
        content.append(&header);
        let body = column();
        body.add_css_class("setup-body");
        content.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&body).build());
        let error = label("");
        error.add_css_class("setup-note");
        error.set_hexpand(true);
        let buttons = row();
        let back = gtk::Button::with_label("Back");
        let next = gtk::Button::builder().css_classes(["suggested-action"]).build();
        buttons.add_css_class("setup-footer");
        buttons.append(&back);
        buttons.append(&error);
        buttons.append(&next);
        content.append(&buttons);
        let file = first.then(|| Saved::<Draft>::new(server.settings.preferences_file.with_file_name("setup-draft.json")));
        let mut draft = file.as_ref().and_then(Saved::load).unwrap_or_else(|| {
            let selected = if first { Vec::new() } else { server.services.harnesses.setup() };
            Draft { page: start, selected, default: server.services.harnesses.defaults().harness,
                    ready: Vec::new(), deferred: Vec::new(), login: None, shortcut: None }
        });
        draft.ready.retain(|p| draft.selected.contains(p) && probe::installed(&server.settings, &p.harness)
            && server.services.harnesses.get(&p.harness).is_some());
        if first && !matches!(draft.page, Page::Welcome | Page::Ai) && draft.validated().is_none() {
            draft.page = Page::Ai;
        }
        let desktop = Desktop::here();
        let bound = desktop.as_ref().and_then(Desktop::current);
        if draft.shortcut.is_none() {
            draft.shortcut = Some(bound.clone().unwrap_or_else(|| shortcut::DEFAULT.into()));
        }
        let wizard = Rc::new(Self { window, content, server: server.clone(), draft: RefCell::new(draft), file, start,
            steps, title, body, error, back, next, defaults: RefCell::default(), running: RefCell::default(), finished: Cell::default(), login: Cell::default(),
            desktop, bound: RefCell::new(bound) });
        wizard.next.connect_clicked(glib::clone!(#[weak] wizard, move |_| wizard.advance()));
        wizard.back.connect_clicked(glib::clone!(#[weak] wizard, move |_| {
            let page = wizard.draft.borrow().page;
            if page == wizard.start {
                if let Some(window) = &wizard.window { window.close(); }
                return;
            }
            wizard.show(match page {
                Page::Review => Page::Desktop, Page::Desktop => Page::Voice, Page::Voice => Page::Ai, _ => Page::Welcome
            });
        }));
        // Its window owns the controller until closed; embedded, its Embedded does.
        let owner = RefCell::new(Some(wizard.clone()));
        if let Some(window) = &wizard.window { window.connect_close_request(move |window| {
            let Some(wizard) = owner.take() else { return glib::Propagation::Proceed };
            wizard.cancel_jobs();
            if let Some(file) = &wizard.file {
                if wizard.finished.get() { file.remove(); } else { file.save(&wizard.draft.borrow()); }
            }
            window.set_child(gtk::Widget::NONE);
            glib::Propagation::Proceed
        }); }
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
        self.back.set_label(if page == self.start { "Quit" } else { "Back" });
        self.back.set_visible(page != self.start || self.window.is_some());
        self.next.set_sensitive(true);
        self.next.set_label(if self.start != Page::Welcome { "Save" } else { match page {
            Page::Welcome => "Set up Saambha", Page::Voice => "Skip voice", Page::Review => "Finish", _ => "Continue"
        }});
        let guided = self.start == Page::Welcome;
        self.steps.set_visible(guided && page != Page::Welcome);
        if let Some(view) = self.body.parent().and_downcast::<gtk::Viewport>() {
            view.vadjustment().unwrap().set_value(0.);
        }
        while let Some(child) = self.steps.first_child() { self.steps.remove(&child); }
        if self.steps.get_visible() {
            for (index, (step, name)) in [(Page::Ai, "Choose AI"), (Page::Voice, "Voice"),
                (Page::Desktop, "Desktop"), (Page::Review, "Review")].into_iter().enumerate() {
                let tab = label(&format!("{}   {name}", index + 1));
                tab.add_css_class("setup-step");
                if step == page { tab.add_css_class("current"); }
                self.steps.append(&tab);
            }
        }
        self.title.set_text(match page {
            Page::Welcome => "Welcome to Saambha", Page::Ai => "Connect your AI",
            Page::Voice => "Try voice chat", Page::Desktop => "Desktop preferences",
            Page::Review => "Review your setup",
        });
        match page {
            Page::Welcome => {
                self.body.append(&label("Connect an AI to start chatting. You can change these choices in Settings."));
                for (icon, title, detail) in [
                    ("network-server-symbolic", "Choose AI", "Use one or more accounts, a local model, or both."),
                    ("audio-input-microphone-symbolic", "Voice", "Try the microphone and speaker, or stick with typing."),
                    ("computer-symbolic", "Desktop", "Choose whether Saambha starts when you log in."),
                    ("object-select-symbolic", "Review", "Check your default model and save your choices."),
                ] {
                    let line = card_row(icon, title, detail);
                    self.body.append(&line);
                }
                self.body.append(&note("Saambha can run commands, open apps and change files with your account’s permissions."));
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
        match &self.window {
            Some(window) => window.close(),
            None => {
                self.show(self.start);
                self.error.set_text("Saved.");
            }
        }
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
        if let (Some(desktop), Some(accel)) = (&self.desktop, &d.shortcut) && self.bound.borrow().as_ref() != Some(accel) {
            desktop.bind(accel, &listen_command())?;
            self.bound.replace(Some(accel.clone()));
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
        self.body.append(&label("Voice is optional. You can always type your messages."));
        let s = &self.server.settings;
        let mic = gtk::Button::with_label("Test microphone");
        let speaker = gtk::Button::with_label("Test speaker");
        let status = label("");
        let input = card_row("audio-input-microphone-symbolic", "Microphone", "Record three seconds and preview the transcript. No command will run.");
        let output = card_row("audio-volume-high-symbolic", "Speaker", "Listen to a sample reply.");
        for (line, button) in [(input, &mic), (output, &speaker)] {
            button.set_valign(gtk::Align::Center);
            line.append(button);
            self.body.append(&line);
        }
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
            for button in [mic, speaker] {
                button.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| wizard.next.set_label("Continue")));
            }
        }
    }

    fn desktop(self: &Rc<Self>) {
        let login = gtk::CheckButton::with_label("Start on login");
        login.add_css_class("setup-card");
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
        let line = card_row("input-keyboard-symbolic", "Voice shortcut", "Press it once to talk to Saambha, and again to send.");
        self.body.append(&line);
        if self.desktop.is_none() {
            self.body.append(&label("Saambha can't set shortcuts on this desktop. In its keyboard settings, add a shortcut that runs:"));
            let command = label(&listen_command());
            command.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            command.add_css_class("monospace");
            command.set_selectable(true);
            self.body.append(&command);
            return;
        }
        let accel = self.draft.borrow().shortcut.clone().unwrap_or_else(|| shortcut::DEFAULT.into());
        let pick = gtk::Button::with_label(&shortcut::label(&accel));
        pick.set_valign(gtk::Align::Center);
        pick.set_tooltip_text(Some("Change the shortcut"));
        line.append(&pick);
        pick.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |pick| wizard.record_shortcut(pick)));
    }

    /// Takes the next key combination pressed as the voice shortcut, shown on [pick]; Escape keeps the old one.
    fn record_shortcut(self: &Rc<Self>, pick: &gtk::Button) {
        pick.set_label("Press a shortcut…");
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        keys.connect_key_pressed(glib::clone!(#[weak(rename_to = wizard)] self, #[weak] pick, #[upgrade_or] glib::Propagation::Proceed,
            move |keys, key, _, state| {
                let mods = state & gtk::accelerator_get_default_mod_mask();
                use gtk::gdk::Key;
                if matches!(key, Key::Super_L | Key::Super_R | Key::Control_L | Key::Control_R | Key::Alt_L | Key::Alt_R
                    | Key::Shift_L | Key::Shift_R | Key::Meta_L | Key::Meta_R | Key::ISO_Level3_Shift) {
                    return glib::Propagation::Stop;
                }
                if key != Key::Escape && !mods.is_empty() {
                    wizard.draft.borrow_mut().shortcut = Some(gtk::accelerator_name(key, mods).to_string());
                }
                let accel = wizard.draft.borrow().shortcut.clone().unwrap_or_else(|| shortcut::DEFAULT.into());
                pick.set_label(&shortcut::label(&accel));
                if let Some(window) = keys.widget() { window.remove_controller(keys); }
                glib::Propagation::Stop
            }));
        if let Some(window) = self.content.root() { window.add_controller(keys); }
    }

    fn review(self: &Rc<Self>) {
        let d = self.draft.borrow();
        for p in &d.selected {
            let state = if d.default == p.harness { "Default" } else if d.ready.contains(p) { "Ready" } else { "Deferred" };
            let line = card_row("network-server-symbolic", ai::title(&p.harness), &format!("{}  ·  {}", p.model, p.effort));
            line.append(&note(state));
            self.body.append(&line);
        }
        self.body.append(&label(if d.login.unwrap_or(false) { "Start on login" } else { "Launch manually" }));
        if let (Some(_), Some(accel)) = (&self.desktop, &d.shortcut) {
            self.body.append(&label(&format!("Voice shortcut {}", shortcut::label(accel))));
        }
        let edits = row();
        self.body.append(&edits);
        for (name, page) in [("Edit AI", Page::Ai), ("Edit voice", Page::Voice), ("Edit desktop", Page::Desktop)] {
            let button = gtk::Button::with_label(name);
            button.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| wizard.show(page)));
            edits.append(&button);
        }
    }
}

/// What the voice shortcut runs: this app (its AppImage, when it's one) with `listen`.
fn listen_command() -> String {
    let app = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok()).unwrap_or_else(|| "saambha".into());
    format!("{} listen", app.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_selection_needs_a_test_or_deferral_and_an_edit_invalidates_only_that_test() {
        let local = Picks { harness: "builtin".into(), model: "local".into(), effort: "off".into() };
        let hosted = Picks { harness: "codex".into(), model: "cloud".into(), effort: "high".into() };
        let mut d = Draft { page: Page::Ai, selected: vec![local.clone(), hosted.clone()], default: String::new(),
            ready: vec![local.clone()], deferred: vec![], login: None, shortcut: None };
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
