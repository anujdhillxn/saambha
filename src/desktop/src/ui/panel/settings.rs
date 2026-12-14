//! In-place preferences. Each field changes its own setting without replacing the open chat.

mod voice;

use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::shortcut::Desktop;
use crate::ui::column::Column;
use crate::ui::panel::widgets::{clear, effort_slider, fitted};
use crate::ui::server::Server;
use crate::ui::{setup, theme};

#[derive(Clone, Copy, PartialEq)]
enum Page { Defaults, Harnesses, Voice, Desktop, About }

impl Page {
    const ALL: [Self; 5] = [Self::Defaults, Self::Harnesses, Self::Voice, Self::Desktop, Self::About];

    fn name(self) -> &'static str {
        match self {
            Self::Defaults => "Defaults",
            Self::Harnesses => "Harnesses",
            Self::Voice => "Voice",
            Self::Desktop => "Desktop",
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
        let title = if page == Page::Defaults { "Defaults for new conversations" } else { page.name() };
        group(&body).append(&label(title, "settings-title"));
        match page {
            Page::Defaults => defaults(&self.server, &body),
            Page::Harnesses => self.harnesses(&body),
            Page::Voice => voice::show(&self.server, &body),
            Page::Desktop => desktop(&body),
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
        let harnesses = &self.server.services.harnesses;
        let default = harnesses.defaults().harness;
        let offered = harnesses.names();
        for (name, title, _) in setup::PROVIDERS {
            let row = group(body);
            row.append(&label(title, "setting-name"));
            let installed = setup::probe::installed(&self.server.settings, name);
            let available = installed && harnesses.get(name).is_some();
            let status = label("", "setting-note");
            row.append(&status);
            let toggle = switch(title, available && offered.contains(&name));
            toggle.set_sensitive(available && name != default);
            let services = self.server.services.clone();
            toggle.connect_active_notify(move |toggle| services.harnesses.offer(name, toggle.is_active()));
            row.append(&toggle);
            if !installed {
                status.set_text("Not installed. Restart Saambha after installation.");
                let url = match name {
                    "codex" => "https://developers.openai.com/codex/cli",
                    "claude" => "https://claude.com/claude-code",
                    _ => "https://antigravity.google/docs/cli",
                };
                let install = button("Install");
                install.set_tooltip_text(Some("Open installation instructions in Chrome"));
                install.connect_clicked(glib::clone!(#[weak] status, move |_| {
                    if std::process::Command::new("google-chrome").arg(url).spawn().is_err() {
                        status.set_text(&format!("Open {url} to install."));
                    }
                }));
                row.append(&install);
            } else if !available {
                status.set_text("Installed. Restart Saambha to load it.");
            } else if name == "builtin" {
                status.set_text("Built in · No sign-in required");
            } else {
                let login = button("Sign in");
                row.append(&login);
                let server = self.server.clone();
                login.connect_clicked(glib::clone!(#[weak] status, move |login| account(&server, name, &status, login, true)));
                account(&self.server, name, &status, &login, false);
            }
            if name == default {
                row.append(&label("Choose another default before turning this off.", "setting-note"));
            }
        }
    }
}

fn account(server: &Server, name: &'static str, status: &gtk::Label, login: &gtk::Button, sign_in: bool) {
    login.set_visible(false);
    status.set_text(if sign_in { "Complete sign-in in your browser…" } else { "Installed · Checking sign-in…" });
    let settings = server.settings.clone();
    let job = server.runtime.spawn(async move {
        if sign_in { Some(setup::probe::sign_in(&settings, name).await.is_ok()) }
        else { setup::probe::signed_in(&settings, name).await }
    });
    glib::spawn_future_local(glib::clone!(#[weak] status, #[weak] login, async move {
        let signed_in = job.await.unwrap_or(None);
        status.set_text(match signed_in {
            Some(true) => "Installed · Signed in",
            Some(false) => "Installed · Signed out",
            None => "Installed · Couldn’t check sign-in",
        });
        login.set_visible(signed_in != Some(true));
    }));
}

fn defaults(server: &Server, body: &gtk::Box) {
    let harness = group(body);
    harness.append(&label("Harness", "setting-name"));
    let segments = gtk::Box::builder().homogeneous(true).css_classes(["harness-segments"]).build();
    harness.append(&segments);
    let fields = group(body);
    let current = server.services.harnesses.defaults();
    let names = server.harness().1;
    let mut first = None;
    for name in names.iter().copied() {
        let segment = gtk::ToggleButton::with_label(name);
        segment.set_group(first.as_ref());
        first.get_or_insert_with(|| segment.clone());
        segment.set_active(name == current.harness);
        segment.set_sensitive(names.len() > 1);
        segment.connect_toggled(glib::clone!(#[strong] server, #[weak] fields, move |segment| {
            if segment.is_active() {
                server.set_default_harness(name);
                model_and_effort(&server, &fields);
            }
        }));
        segments.append(&segment);
    }
    model_and_effort(server, &fields);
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
        let model = picker(&fields, "Model", models, &current.model);
        model.connect_selected_notify(glib::clone!(#[strong] server, move |pick| {
            let model = value(pick);
            let server = server.clone();
            glib::spawn_future_local(async move { server.set_default_model(&model).await });
        }));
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

/// Shows a picker's choices cut short to its width, so a long model name doesn't widen it.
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

