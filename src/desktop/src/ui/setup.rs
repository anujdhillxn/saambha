//! First launch runs before the HTTPS listener.

mod ai;
pub(super) mod install;
pub(super) mod probe;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::glib;
use serde::{Deserialize, Serialize};

use crate::agent::preferences::Picks;
use crate::agent::readiness;
use crate::services::Services;
use crate::shortcut::{self, Desktop};
use crate::ui::{component::{Component, Place, Scope}, saved::Saved, server::Server, theme};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Page { Welcome, Ai, Voice, Desktop, Skills, Review }

impl Page {
    fn heading(self) -> (&'static str, &'static str) {
        match self {
            Self::Welcome => ("Welcome to Saambha", "Set up Saambha"),
            Self::Ai => ("Connect your AI", "Continue"),
            Self::Voice => ("Try voice chat", "Skip voice"),
            Self::Desktop => ("Desktop preferences", "Continue"),
            Self::Skills => ("Your skills", "Continue"),
            Self::Review => ("Review your setup", "Finish"),
        }
    }

    fn step(self, by: isize) -> Page {
        let mut pages = std::iter::once(Self::Welcome)
            .chain(TABS.map(|(page, _)| page))
            .chain([Self::Review]);
        let at = pages.clone().position(|page| page == self).unwrap();
        pages.nth(at.saturating_add_signed(by)).unwrap_or(Self::Review)
    }
}

const TABS: [(Page, &str); 4] = [(Page::Ai, "Choose AI"), (Page::Voice, "Voice"), (Page::Desktop, "Desktop"), (Page::Skills, "Skills")];

#[derive(Serialize, Deserialize)]
struct Draft {
    page: Page,
    /// The model and effort set for each installed harness.
    picks: Vec<Picks>,
    default: String,
    ready: Vec<Picks>,
    login: Option<bool>,
    /// The voice shortcut to bind, as a GTK accelerator.
    #[serde(default)]
    shortcut: Option<String>,
    skills: PathBuf,
}

impl Draft {
    fn ready(&self, name: &str) -> Option<&Picks> {
        self.ready.iter().find(|p| p.harness == name && self.picks.contains(p))
    }

    fn validated(&self) -> Option<&Picks> {
        self.ready(&self.default)
    }

    /// Drops tests of settings changed since, and makes a ready harness the default if the default isn't.
    fn update(&mut self) {
        self.ready.retain(|p| self.picks.contains(p));
        if self.ready(&self.default).is_none() {
            self.default = self.ready.first().map(|p| p.harness.clone()).unwrap_or_default();
        }
    }
}

struct Wizard {
    window: gtk::Window,
    server: Server,
    services: Arc<Services>,
    draft: RefCell<Draft>,
    file: Saved<Draft>,
    steps: gtk::Box,
    title: gtk::Label,
    body: Place,
    error: gtk::Label,
    back: gtk::Button,
    next: gtk::Button,
    defaults: RefCell<std::collections::HashMap<&'static str, glib::WeakRef<gtk::Button>>>,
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
    let wizard = Wizard::new(server);
    wizard.window.connect_close_request(glib::clone!(#[strong] main, move |_| { main.quit(); glib::Propagation::Proceed }));
    wizard.window.present();
    main.run();
    wizard.body.empty();
    if wizard.finished.get() { wizard.file.remove(); } else { wizard.file.save(&wizard.draft.borrow()); }
    wizard.finished.get()
}

impl Wizard {
    fn new(server: &Server) -> Rc<Self> {
        let services = server.here().expect("it sets up the Saambha in this process").clone();
        let content = column();
        let window = gtk::Window::builder().title("Set up Saambha").default_width(theme::SETUP_WIDTH)
            .default_height(theme::SETUP_HEIGHT).modal(true).build();
        window.add_css_class("setup");
        window.set_child(Some(&content));
        let header = column();
        header.add_css_class("setup-header");
        let steps = row();
        steps.set_homogeneous(true);
        header.append(&steps);
        let title = label("");
        title.add_css_class("setup-title");
        header.append(&title);
        content.append(&header);
        let view = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
        content.append(&view);
        let body = Place::new(&view);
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
        let file = Saved::<Draft>::new(server.settings.preferences_file.with_file_name("setup-draft.json"));
        let mut draft = file.load().unwrap_or_else(|| Draft {
            page: Page::Welcome, picks: Vec::new(), default: services.harnesses.defaults().harness,
            ready: Vec::new(), login: None, shortcut: None, skills: server.settings.skills_dir.last().cloned().unwrap_or_default(),
        });
        draft.ready.retain(|p| draft.picks.contains(p) && readiness::installed(&server.settings, &p.harness)
            && services.harnesses.get(&p.harness).is_some());
        if !matches!(draft.page, Page::Welcome | Page::Ai) && draft.validated().is_none() {
            draft.page = Page::Ai;
        }
        let desktop = Desktop::here();
        let bound = desktop.as_ref().and_then(Desktop::current);
        if draft.shortcut.is_none() {
            draft.shortcut = Some(bound.clone().unwrap_or_else(|| shortcut::DEFAULT.into()));
        }
        let wizard = Rc::new(Self { window, server: server.clone(), services, draft: RefCell::new(draft), file,
            steps, title, body, error, back, next, defaults: RefCell::default(), finished: Cell::default(), login: Cell::default(),
            desktop, bound: RefCell::new(bound) });
        wizard.next.connect_clicked(glib::clone!(#[weak] wizard, move |_| wizard.advance()));
        wizard.back.connect_clicked(glib::clone!(#[weak] wizard, move |_| {
            let page = wizard.draft.borrow().page;
            if page == Page::Welcome {
                wizard.window.close();
                return;
            }
            wizard.show(page.step(-1));
        }));
        let page = wizard.draft.borrow().page;
        wizard.show(page);
        wizard
    }

    fn show(self: &Rc<Self>, page: Page) {
        self.draft.borrow_mut().page = page;
        self.error.remove_css_class("error");
        self.error.set_text("");
        self.back.set_label(if page == Page::Welcome { "Quit" } else { "Back" });
        self.next.set_sensitive(true);
        let (title, next) = page.heading();
        self.next.set_label(next);
        self.steps.set_visible(page != Page::Welcome);
        while let Some(child) = self.steps.first_child() { self.steps.remove(&child); }
        if self.steps.get_visible() {
            for (index, (step, name)) in TABS.into_iter().enumerate() {
                // A toggle, so screen readers hear which step is current.
                let tab = gtk::ToggleButton::builder().label(format!("{}   {name}", index + 1)).active(step == page).build();
                tab.add_css_class("setup-step");
                if step == page { tab.add_css_class("current"); }
                tab.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| wizard.show(step)));
                self.steps.append(&tab);
            }
        }
        self.title.set_text(title);
        self.body.show(self);
    }
}

impl Component for &Rc<Wizard> {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, ()) {
        let body = column();
        body.add_css_class("setup-body");
        let page = self.draft.borrow().page;
        match page {
            Page::Welcome => {
                body.append(&label("Connect an AI to start chatting. You can change these choices in Settings."));
                for (icon, title, detail) in [
                    ("network-server-symbolic", "Choose AI", "Use one or more accounts, a local model, or both."),
                    ("audio-input-microphone-symbolic", "Voice", "Try the microphone and speaker, or stick with typing."),
                    ("computer-symbolic", "Desktop", "Choose whether Saambha starts when you log in."),
                    ("folder-symbolic", "Skills", "Choose the folder Saambha keeps its skills in."),
                    ("object-select-symbolic", "Review", "Check your default model and save your choices."),
                ] {
                    let line = card_row(icon, title, detail);
                    body.append(&line);
                }
                body.append(&note("Saambha can run commands, open apps and change files with your account’s permissions."));
            }
            Page::Ai => self.ai(&body, scope),
            Page::Voice => self.voice(&body, scope),
            Page::Desktop => self.desktop(&body),
            Page::Skills => self.skills(&body),
            Page::Review => self.review(&body),
        }
        (body.upcast(), ())
    }
}

impl Wizard {
    fn advance(self: &Rc<Self>) {
        let page = self.draft.borrow().page;
        if page != Page::Review {
            self.show(page.step(1));
            return;
        }
        if let Err(why) = self.save() { self.error.add_css_class("error"); self.error.set_text(&why); return; }
        self.finished.set(true);
        self.window.close();
    }

    fn save(&self) -> Result<(), String> {
        let d = self.draft.borrow();
        let skills = &d.skills;
        std::fs::create_dir_all(skills).map_err(|e| format!("Could not create {}: {e}", skills.display()))?;
        let login = d.login.zip(self.login.get()).filter(|(new, old)| new != old);
        if login.is_some_and(|(enabled, _)| !set_login(enabled)) {
            return Err("Could not change login startup. Keep the existing setting and retry.".into());
        }
        if let (Some(desktop), Some(accel)) = (&self.desktop, &d.shortcut) && self.bound.borrow().as_ref() != Some(accel) {
            desktop.bind(accel, &listen_command())?;
            self.bound.replace(Some(accel.clone()));
        }
        let default = d.validated().ok_or("Choose a tested default.")?;
        if let Err(why) = self.services.harnesses.finish_setup(default, &d.picks, &d.ready, skills) {
            if login.is_some_and(|(_, old)| !set_login(old)) {
                return Err(format!("{why}. Could not restore login startup."));
            }
            return Err(why);
        }
        self.services.skills_dir.set(vec![skills.clone()]);
        Ok(())
    }

    fn on_page<T: 'static>(scope: &Scope, job: tokio::task::JoinHandle<T>, done: impl FnOnce(T) + 'static) {
        scope.abort_on_end(&job);
        scope.spawn(async move {
            if let Ok(result) = job.await { done(result); }
        });
    }

    fn voice(self: &Rc<Self>, body: &gtk::Box, scope: Rc<Scope>) {
        body.append(&label("Voice is optional. You can always type your messages."));
        let s = &self.server.settings;
        let mic = gtk::Button::with_label("Test microphone");
        let speaker = gtk::Button::with_label("Test speaker");
        let status = label("");
        let input = card_row("audio-input-microphone-symbolic", "Microphone", "Record three seconds and preview the transcript. No command will run.");
        let output = card_row("audio-volume-high-symbolic", "Speaker", "Listen to a sample reply.");
        for (line, button) in [(input, &mic), (output, &speaker)] {
            button.set_valign(gtk::Align::Center);
            line.append(button);
            body.append(&line);
        }
        body.append(&status);
        let (input, output) = install::speech_tools(s);
        mic.set_sensitive(input);
        speaker.set_sensitive(output);
        if !(input && output) {
            body.append(&note("Speech is built from source, so it needs a compiler. Run this in a terminal, then check again:"));
            body.append(&speech_command(s));
            let again = gtk::Button::builder().label("Check again").halign(gtk::Align::Start).build();
            // Showing the page afresh draws it from what's on disk now, as on first showing it.
            again.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| wizard.show(Page::Voice)));
            body.append(&again);
        }
        speaker.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| {
            wizard.services.speaker.speak("This is how Saambha sounds.");
        }));
        mic.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, #[weak] status, move |button| {
            status.set_text("Recording for three seconds…");
            button.set_sensitive(false);
            let services = wizard.services.clone();
            let job = wizard.server.runtime.spawn(async move {
                let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
                let wav = dir.path().join("test.wav");
                let result = tokio::process::Command::new("sox").args(["-d", "-r", "16000", "-c", "1"])
                    .arg(&wav).args(["trim", "0", "3"]).kill_on_drop(true).output().await;
                if !result.is_ok_and(|o| o.status.success()) { return Err("Check microphone access and SoX.".into()); }
                services.transcriber.transcribe(&wav).await
            });
            let button = button.clone();
            Self::on_page(&scope, job, move |result| {
                button.set_sensitive(true);
                status.set_text(&result.unwrap_or_else(|e| e));
            });
        }));
        for button in [mic, speaker] {
            button.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| wizard.next.set_label("Continue")));
        }
    }

    fn desktop(self: &Rc<Self>, body: &gtk::Box) {
        let login = gtk::CheckButton::with_label("Start on login");
        login.add_css_class("setup-card");
        body.append(&login);
        if self.login.get().is_none() && let Some(enabled) = login_enabled() {
            self.login.set(Some(enabled));
            self.draft.borrow_mut().login.get_or_insert(enabled);
        }
        login.set_sensitive(self.login.get().is_some());
        if self.login.get().is_none() {
            body.append(&label("The Saambha user service is unavailable. You can still launch manually."));
        }
        login.set_active(self.draft.borrow().login.unwrap_or(false));
        login.connect_toggled(glib::clone!(#[weak(rename_to = wizard)] self, move |button| {
            wizard.draft.borrow_mut().login = Some(button.is_active());
        }));
        let line = card_row("input-keyboard-symbolic", "Voice shortcut", "Press it once to talk to Saambha, and again to send.");
        body.append(&line);
        if self.desktop.is_none() {
            body.append(&label("Saambha can't set shortcuts on this desktop. In its keyboard settings, add a shortcut that runs:"));
            let command = label(&listen_command());
            command.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            command.add_css_class("monospace");
            command.set_selectable(true);
            body.append(&command);
            return;
        }
        let accel = self.draft.borrow().shortcut.clone().unwrap_or_else(|| shortcut::DEFAULT.into());
        let pick = shortcut_button(Some(&accel), glib::clone!(#[weak(rename_to = wizard)] self, #[upgrade_or] false, move |accel| {
            wizard.draft.borrow_mut().shortcut = Some(accel.into());
            true
        }));
        pick.set_valign(gtk::Align::Center);
        line.append(&pick);
    }

    fn review(self: &Rc<Self>, body: &gtk::Box) {
        let d = self.draft.borrow();
        for p in d.ready.iter().filter(|p| d.picks.contains(p)) {
            let state = if d.default == p.harness { "Default" } else { "Ready" };
            let line = card_row("network-server-symbolic", ai::title(&p.harness), &format!("{}  ·  {}", p.model, p.effort));
            line.append(&note(state));
            body.append(&line);
        }
        body.append(&label(if d.login.unwrap_or(false) { "Start on login" } else { "Launch manually" }));
        if let (Some(_), Some(accel)) = (&self.desktop, &d.shortcut) {
            body.append(&label(&format!("Voice shortcut {}", shortcut::label(accel))));
        }
        body.append(&label(&format!("Skills folder {}", d.skills.display())));
    }

    fn skills(self: &Rc<Self>, body: &gtk::Box) {
        body.append(&label("Skills teach Saambha new jobs. Keep them in a folder of your own; it's created when you finish."));
        let current = self.draft.borrow().skills.display().to_string();
        let line = card_row("folder-symbolic", "Skills folder", &current);
        let path = line.last_child().and_then(|text| text.last_child()).and_downcast::<gtk::Label>().expect("the card's detail");
        path.set_selectable(true);
        let choose = gtk::Button::builder().label("Choose folder").valign(gtk::Align::Center).build();
        choose.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, #[weak] path, move |_| {
            let dialog = gtk::FileDialog::builder().title("Choose the skills folder").modal(true).build();
            if let Some(start) = wizard.draft.borrow().skills.ancestors().find(|a| a.is_dir()) {
                dialog.set_initial_folder(Some(&gtk::gio::File::for_path(start)));
            }
            dialog.select_folder(Some(&wizard.window), gtk::gio::Cancellable::NONE, glib::clone!(#[weak] wizard, #[weak] path, move |chosen| {
                if let Some(folder) = chosen.ok().and_then(|f| f.path()) {
                    path.set_text(&folder.display().to_string());
                    wizard.draft.borrow_mut().skills = folder;
                }
            }));
        }));
        line.append(&choose);
        body.append(&line);
    }
}

pub(super) fn login_enabled() -> Option<bool> {
    let out = std::process::Command::new("systemctl").args(["--user", "is-enabled", "saambha.service"]).output().ok()?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "enabled" => Some(true), "disabled" => Some(false), _ => None,
    }
}

pub(super) fn set_login(enabled: bool) -> bool {
    let action = if enabled { "enable" } else { "disable" };
    std::process::Command::new("systemctl").args(["--user", action, "saambha.service"])
        .status().is_ok_and(|s| s.success())
}

/// Capture only while this button has focus, so leaving the page cancels recording.
pub(super) fn shortcut_button(current: Option<&str>, accept: impl Fn(&str) -> bool + 'static) -> gtk::Button {
    let pick = gtk::Button::with_label(&current.map(shortcut::label).unwrap_or_else(|| "Set shortcut".into()));
    pick.set_tooltip_text(Some("Change the shortcut"));
    let previous = Rc::new(RefCell::new(None));
    pick.connect_clicked(glib::clone!(#[strong] previous, move |pick| {
        pick.grab_focus();
        if previous.borrow().is_none() {
            previous.replace(pick.label());
            pick.set_label("Press a shortcut…");
        }
    }));
    pick.connect_has_focus_notify(glib::clone!(#[strong] previous, move |pick| {
        if !pick.has_focus() && let Some(old) = previous.take() { pick.set_label(&old); }
    }));
    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    keys.connect_key_pressed(glib::clone!(#[weak] pick, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, state| {
        use gtk::gdk::Key;
        if previous.borrow().is_none() { return glib::Propagation::Proceed; }
        if matches!(key, Key::Super_L | Key::Super_R | Key::Control_L | Key::Control_R | Key::Alt_L | Key::Alt_R
            | Key::Shift_L | Key::Shift_R | Key::Meta_L | Key::Meta_R | Key::ISO_Level3_Shift) {
            return glib::Propagation::Stop;
        }
        let mods = state & gtk::accelerator_get_default_mod_mask();
        let old = previous.take().unwrap();
        let accel = gtk::accelerator_name(key, mods);
        if key != Key::Escape && !mods.is_empty() && accept(&accel) {
            pick.set_label(&shortcut::label(&accel));
        } else {
            pick.set_label(&old);
        }
        glib::Propagation::Stop
    }));
    pick.add_controller(keys);
    pick
}

/// The command that installs speech, to select and copy.
pub(super) fn speech_command(s: &crate::settings::Settings) -> gtk::Label {
    let command = gtk::Label::builder().label(install::speech_command(s)).wrap(true).xalign(0.)
        .wrap_mode(gtk::pango::WrapMode::WordChar).selectable(true).css_classes(["monospace"]).build();
    command.update_property(&[gtk::accessible::Property::Label("Command to install speech")]);
    command
}

/// What the voice shortcut runs: this app (its AppImage, when it's one) with `listen`.
pub(super) fn listen_command() -> String {
    let app = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok()).unwrap_or_else(|| "saambha".into());
    format!("{} listen", app.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tabs_are_the_steps_in_order_and_review_comes_last() {
        let mut page = Page::Welcome;
        for tab in [Page::Ai, Page::Voice, Page::Desktop, Page::Skills] {
            assert!(tab.step(-1) == page);
            page = page.step(1);
            assert!(page == tab);
        }
        assert!(page.step(1) == Page::Review);
        assert!(Page::Welcome.step(-1) == Page::Welcome);
        assert!(Page::Review.step(1) == Page::Review);
        assert_eq!(Page::Voice.heading().1, "Skip voice");
        assert!(Page::Review.step(-1) == Page::Skills);
    }

    // SETUP-5, SETUP-11
    #[test]
    fn any_ready_harness_is_enough_and_a_change_invalidates_only_that_test() {
        let local = Picks { harness: "builtin".into(), model: "local".into(), effort: "off".into() };
        let hosted = Picks { harness: "codex".into(), model: "cloud".into(), effort: "high".into() };
        let mut d = Draft { page: Page::Ai, picks: vec![local.clone(), hosted.clone()], default: String::new(),
            ready: vec![], login: None, shortcut: None, skills: PathBuf::new() };
        assert!(d.validated().is_none());
        d.ready.push(local.clone());
        d.update();
        assert_eq!(d.validated(), Some(&local), "the only ready harness is the default, the untested one doesn't block");
        d.ready.push(hosted.clone());
        d.update();
        assert_eq!(d.validated(), Some(&local), "another ready harness leaves the default alone");
        d.default = "codex".into();
        assert_eq!(d.validated(), Some(&hosted));
        d.picks[1].model = "another".into();
        d.update();
        assert_eq!(d.ready, std::slice::from_ref(&local));
        assert_eq!(d.validated(), Some(&local));
    }
}
