//! In-place preferences. Each field changes its own setting without replacing the open chat.

mod advanced;
mod voice;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::shortcut::Desktop;
use crate::ui::column::Column;
use crate::ui::panel::widgets::{clear, effort_slider, fitted, harness_segments, model_list};
use crate::ui::server::Server;
use crate::ui::{setup, theme};

#[derive(Clone, Copy, PartialEq)]
enum Page { Harnesses, Voice, Desktop, Advanced, About }

impl Page {
    const ALL: [Self; 5] = [Self::Harnesses, Self::Voice, Self::Desktop, Self::Advanced, Self::About];

    fn name(self) -> &'static str {
        match self {
            Self::Harnesses => "Harnesses",
            Self::Voice => "Voice",
            Self::Desktop => "Desktop",
            Self::Advanced => "Advanced",
            Self::About => "About",
        }
    }
}

pub(super) struct SettingsSection {
    server: Server,
    pub(super) list: gtk::ScrolledWindow,
    rows: gtk::ListBox,
    pub(super) view: gtk::ScrolledWindow,
}

impl SettingsSection {
    pub(super) fn new(server: Server) -> Rc<Self> {
        let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Browse).css_classes(["conversations", "settings-list"]).build();
        for page in Page::ALL {
            let title = gtk::Label::builder().label(page.name()).xalign(0.).build();
            rows.append(&gtk::ListBoxRow::builder().child(&title).build());
        }
        let list = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&rows).build();
        let view = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).hexpand(true).vexpand(true)
            .css_classes(["settings-view"]).build();
        rows.select_row(rows.row_at_index(0).as_ref());
        let section = Rc::new(Self { server, list, rows, view });
        section.rows.connect_row_selected(glib::clone!(#[weak] section, move |_, _| section.reopen()));
        section
    }

    pub(super) fn reopen(&self) {
        let Some(row) = self.rows.selected_row() else { return };
        let page = Page::ALL[row.index() as usize];
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XL)
            .css_classes(["settings-page"]).build();
        self.view.set_child(Some(&Column::new(&body)));
        self.view.vadjustment().set_value(0.);
        group(&body).append(&label(page.name(), "settings-title"));
        match page {
            Page::Harnesses => self.harnesses(&body),
            Page::Voice => voice::show(&self.server, &body),
            Page::Desktop => desktop(&body),
            Page::Advanced => advanced::show(&self.server, &body),
            Page::About => {
                let about = group(&body);
                about.append(&label(concat!("Saambha ", env!("CARGO_PKG_VERSION")), "setting-name"));
                let copy = button("Copy version");
                copy.connect_clicked(|button| button.clipboard().set_text(env!("CARGO_PKG_VERSION")));
                about.append(&copy);
            }
        }
    }

    fn harnesses(&self, body: &gtk::Box) {
        let harness = group(body);
        harness.append(&label("Harness", "setting-name"));
        let segments = gtk::Box::new(gtk::Orientation::Vertical, 0);
        harness.append(&segments);
        let why = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_M).build();
        harness.append(&why);
        let fields = group(body);
        model_and_effort(&self.server, &fields);
        let defaults = Defaults {
            server: self.server.clone(),
            segments: segments.downgrade(),
            why: why.downgrade(),
            fields: fields.downgrade(),
            readiness: Rc::default(),
        };
        for name in self.server.services.harnesses.all() { defaults.find_out(name); }
        // Installing or signing in happens in other windows: coming back finds out again.
        body.connect_map(glib::clone!(#[strong] defaults, move |body| {
            let Some(window) = body.root().and_downcast::<gtk::Window>() else { return };
            let defaults = defaults.clone();
            let focus = window.connect_is_active_notify(move |window| {
                if window.is_active() { defaults.find_out_again(); }
            });
            let focus = RefCell::new(Some(focus));
            body.connect_unmap(move |_| {
                if let Some(focus) = focus.take() { window.disconnect(focus); }
            });
        }));
        defaults.show_segments();
    }
}

/// How often, and how many times, Settings looks for a harness being installed: ten minutes in all.
const INSTALL_LOOK_SECONDS: u32 = 2;
const INSTALL_LOOKS: u32 = 300;

/// Whether a harness can run a command now, as far as Settings has found out.
#[derive(Clone, Copy, PartialEq)]
enum Readiness { Missing, Checking, SigningIn, SignedOut, Unknown, Ready }

/// The harnesses to find out about again: those not ready, unless already being found out about.
fn stale(readiness: &HashMap<&'static str, Readiness>) -> Vec<&'static str> {
    let mut stale: Vec<_> = readiness.iter()
        .filter(|(_, r)| matches!(r, Readiness::Missing | Readiness::SignedOut | Readiness::Unknown))
        .map(|(name, _)| *name).collect();
    stale.sort_unstable();
    stale
}

/// The default picks, with each harness's readiness on its segment and, for the selected one, why it
/// isn't ready. It holds the widgets weakly, as their own handlers hold it.
#[derive(Clone)]
struct Defaults {
    server: Server,
    segments: glib::WeakRef<gtk::Box>,
    why: glib::WeakRef<gtk::Box>,
    fields: glib::WeakRef<gtk::Box>,
    readiness: Rc<RefCell<HashMap<&'static str, Readiness>>>,
}

impl Defaults {
    /// Finds out whether [name] is installed and signed in.
    fn find_out(&self, name: &'static str) {
        let readiness = if !setup::probe::installed(&self.server.settings, name) { Readiness::Missing }
            else if name == "builtin" { Readiness::Ready }
            else { Readiness::Checking };
        self.readiness.borrow_mut().insert(name, readiness);
        if readiness == Readiness::Checking { self.check(name, false); }
    }

    /// Finds out again for the harnesses that weren't ready, nor being checked.
    fn find_out_again(&self) {
        let stale = stale(&self.readiness.borrow());
        for name in stale { self.find_out(name); }
        self.show_readiness();
    }

    fn show_segments(&self) {
        let Some(segments) = self.segments.upgrade() else { return };
        let current = self.server.services.harnesses.defaults().harness;
        let this = self.clone();
        let picker = harness_segments(&self.server.services.harnesses.all(), &current, move |name| {
            this.server.set_default_harness(name);
            if let Some(fields) = this.fields.upgrade() { model_and_effort(&this.server, &fields); }
            this.show_why();
        });
        picker.add_css_class("readiness");
        segments.append(&picker);
        self.show_readiness();
    }

    /// Dims the segments of harnesses that aren't ready and says why the selected one isn't.
    fn show_readiness(&self) {
        let Some(picker) = self.segments.upgrade().and_then(|s| s.first_child()) else { return };
        let mut next = picker.first_child();
        while let Some(segment) = next {
            let name = segment.downcast_ref::<gtk::Button>().and_then(|b| b.label()).unwrap_or_default();
            let ready = self.readiness.borrow().get(name.as_str()) == Some(&Readiness::Ready);
            if ready { segment.remove_css_class("unready") } else { segment.add_css_class("unready") }
            next = segment.next_sibling();
        }
        self.show_why();
    }

    fn show_why(&self) {
        let Some(why) = self.why.upgrade() else { return };
        clear(&why);
        why.set_visible(false);
        let name = self.server.services.harnesses.defaults().harness;
        let Some(&readiness) = self.readiness.borrow().get(name.as_str()) else { return };
        let Some(name) = self.server.services.harnesses.all().into_iter().find(|n| *n == name) else { return };
        let note = match readiness {
            Readiness::Ready => return,
            Readiness::Missing => "Not installed.",
            Readiness::Checking => "Checking sign-in…",
            Readiness::SigningIn => "Complete sign-in in your browser…",
            Readiness::SignedOut => "Not signed in.",
            Readiness::Unknown => "Couldn’t check sign-in.",
        };
        let note = label(note, "setting-note");
        why.append(&note);
        why.set_visible(true);
        match readiness {
            Readiness::Missing => {
                let url = match name {
                    "codex" => "https://developers.openai.com/codex/cli",
                    "claude" => "https://claude.com/claude-code",
                    _ => "https://antigravity.google/docs/cli",
                };
                let install = button("Install");
                install.set_tooltip_text(Some("Open installation instructions in Chrome"));
                let this = self.clone();
                install.connect_clicked(glib::clone!(#[weak] note, move |_| {
                    if std::process::Command::new("google-chrome").arg(url).spawn().is_err() {
                        note.set_text(&format!("Open {url} to install."));
                    }
                    this.watch_install(name);
                }));
                why.append(&install);
            }
            Readiness::SignedOut | Readiness::Unknown => {
                let sign_in = button("Sign in");
                let this = self.clone();
                sign_in.connect_clicked(move |_| this.check(name, true));
                why.append(&sign_in);
            }
            _ => {}
        }
    }

    /// Looks for [name]'s program every few seconds for a while after *Install*, while the page is
    /// open, finding out about it once it's there.
    fn watch_install(&self, name: &'static str) {
        let this = self.clone();
        let mut looks = INSTALL_LOOKS;
        glib::timeout_add_seconds_local(INSTALL_LOOK_SECONDS, move || {
            looks -= 1;
            if this.why.upgrade().is_none() { return glib::ControlFlow::Break; }
            if setup::probe::installed(&this.server.settings, name) {
                this.find_out(name);
                this.show_readiness();
                return glib::ControlFlow::Break;
            }
            if looks == 0 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }

    /// Finds out whether [name] is signed in, signing in first if [sign_in], and shows what it finds.
    fn check(&self, name: &'static str, sign_in: bool) {
        if sign_in {
            self.readiness.borrow_mut().insert(name, Readiness::SigningIn);
            self.show_why();
        }
        let settings = self.server.settings.clone();
        let job = self.server.runtime.spawn(async move {
            if sign_in && setup::probe::sign_in(&settings, name).await.is_err() { return Some(false) }
            setup::probe::signed_in(&settings, name).await
        });
        let this = self.clone();
        glib::spawn_future_local(async move {
            let readiness = match job.await.unwrap_or(None) {
                Some(true) => Readiness::Ready,
                Some(false) => Readiness::SignedOut,
                None => Readiness::Unknown,
            };
            this.readiness.borrow_mut().insert(name, readiness);
            this.show_readiness();
        });
    }
}

fn model_and_effort(server: &Server, fields: &gtk::Box) {
    clear(fields);
    let loading = label("Loading models…", "setting-note");
    fields.append(&loading);
    let loading = loading.downgrade();
    let server = server.clone();
    glib::spawn_future_local(async move {
        let (current, models, efforts) = server.defaults().await;
        // The user may have selected a different harness while its models were loading.
        let Some(fields) = loading.upgrade().and_then(|w| w.parent()).and_downcast::<gtk::Box>() else { return };
        clear(&fields);
        fields.append(&label("Model", "setting-name"));
        let list = model_list(models, &current.model, glib::clone!(#[strong] server, move |model| {
            let (server, model) = (server.clone(), model.to_string());
            glib::spawn_future_local(async move { server.set_default_model(&model).await });
        }));
        fields.append(&list);
        fields.append(&label("Effort", "setting-name"));
        let effort = effort_slider(efforts, &current.effort, move |value| server.set_default_effort(value));
        effort.update_property(&[gtk::accessible::Property::Label("Effort")]);
        fields.append(&effort);
    });
}

fn desktop(body: &gtk::Box) {
    let startup = group(body);
    startup.append(&label("Start on login", "setting-name"));
    let enabled = setup::login_enabled();
    let toggle = switch("Start on login", enabled.unwrap_or(false));
    toggle.set_sensitive(enabled.is_some());
    startup.append(&toggle);
    let error = label("", "setting-note");
    startup.append(&error);
    error.set_visible(enabled.is_none());
    if enabled.is_none() { error.set_text("The Saambha user service is unavailable."); }
    toggle.connect_state_set(move |toggle, enabled| {
        if toggle.state() == enabled { return glib::Propagation::Proceed; }
        if setup::set_login(enabled) {
            error.set_visible(false);
            glib::Propagation::Proceed
        } else {
            toggle.set_active(toggle.state());
            error.set_text("Couldn’t change login startup.");
            error.set_visible(true);
            glib::Propagation::Stop
        }
    });
    let shortcut = group(body);
    shortcut.append(&label("Voice shortcut", "setting-name"));
    if let Some(desktop) = Desktop::here() {
        let status = label("Press once to record and again to send.", "setting-note");
        let pick = setup::shortcut_button(desktop.current().as_deref(), glib::clone!(#[strong] status, move |accel| {
            match desktop.bind(accel, &setup::listen_command()) {
                Ok(()) => { status.set_text("Press once to record and again to send."); true }
                Err(why) => { status.set_text(&why); false }
            }
        }));
        pick.set_halign(gtk::Align::Start);
        shortcut.append(&pick);
        shortcut.append(&status);
    } else {
        shortcut.append(&label("Add this command in your desktop’s keyboard settings.", "setting-note"));
        let command = label(&setup::listen_command(), "monospace");
        command.set_selectable(true);
        shortcut.append(&command);
    }
}

fn group(body: &gtk::Box) -> gtk::Box {
    let group = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_M).build();
    body.append(&group);
    group
}

fn label(text: &str, class: &str) -> gtk::Label {
    fitted(gtk::Label::builder().label(text).css_classes([class]).xalign(0.).wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar).build())
}

fn button(text: &str) -> gtk::Button {
    gtk::Button::builder().label(text).halign(gtk::Align::Start).build()
}

fn switch(name: &str, active: bool) -> gtk::Switch {
    let switch = gtk::Switch::builder().active(active).halign(gtk::Align::Start).build();
    switch.update_property(&[gtk::accessible::Property::Label(name)]);
    switch
}

fn picker(row: &gtk::Box, name: &str, mut options: Vec<String>, current: &str) -> gtk::DropDown {
    if !options.iter().any(|o| o == current) { options.insert(0, current.to_string()); }
    let picker = gtk::DropDown::from_strings(&options.iter().map(String::as_str).collect::<Vec<_>>());
    picker.set_factory(Some(&shortened()));
    picker.set_selected(options.iter().position(|o| *o == current).unwrap() as u32);
    picker.set_sensitive(options.len() > 1);
    picker.update_property(&[gtk::accessible::Property::Label(name)]);
    row.append(&label(name, "setting-name"));
    row.append(&picker);
    picker
}

fn value(picker: &gtk::DropDown) -> String {
    picker.selected_item().and_downcast::<gtk::StringObject>().expect("selected option").string().into()
}

/// Shows a picker's choices cut short to its width, so a long device or voice name doesn't widen it.
fn shortened() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let label = fitted(gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
        item.downcast_ref::<gtk::ListItem>().expect("a list item").set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
        let text = item.item().and_downcast::<gtk::StringObject>().map(|s| s.string()).unwrap_or_default();
        item.child().and_downcast::<gtk::Label>().expect("its label").set_label(&text);
    });
    factory
}


#[cfg(test)]
mod tests {
    use super::*;

    // CHAT-22
    #[test]
    fn coming_back_finds_out_again_about_harnesses_not_ready() {
        let readiness = HashMap::from([
            ("builtin", Readiness::Ready), ("agy", Readiness::Missing), ("claude", Readiness::SignedOut),
            ("codex", Readiness::Unknown), ("other", Readiness::Checking), ("more", Readiness::SigningIn),
        ]);
        assert_eq!(stale(&readiness), ["agy", "claude", "codex"]);
    }
}
