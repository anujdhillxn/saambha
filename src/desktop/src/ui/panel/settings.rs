//! In-place preferences. Each field changes its own setting without replacing the open chat.

mod advanced;
mod agents;
mod voice;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::agent::harnesses::Role;
use crate::agent::preferences::{AutoCompact, Pair};
use crate::agent::readiness;
use crate::ui::component::{Component, Place, Scope, while_mapped};
use crate::ui::column::Column;
use crate::ui::panel::widgets::{clear, effort_slider, fitted, harness_segments, model_list};
use crate::ui::server::Server;
use crate::ui::{setup, theme};

#[derive(Clone, Copy, PartialEq)]
enum Page { Harnesses, Agents, Voice, Desktop, Advanced, About }

/// *Harnesses & models*'s place in the list of pages.
pub(super) const HARNESSES: i32 = 0;

impl Page {
    const ALL: [Self; 6] = [Self::Harnesses, Self::Agents, Self::Voice, Self::Desktop, Self::Advanced, Self::About];

    fn name(self) -> &'static str {
        match self {
            Self::Harnesses => "Harnesses & models",
            Self::Agents => "Agents",
            Self::Voice => "Voice",
            Self::Desktop => "Desktop",
            Self::Advanced => "Advanced",
            Self::About => "About",
        }
    }

    fn build(self, fill: impl FnOnce(&gtk::Box)) -> (gtk::Widget, ()) {
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XL)
            .css_classes(["settings-page"]).build();
        group(&body).append(&label(self.name(), "settings-title"));
        fill(&body);
        (Column::scrolled(&body).upcast(), ())
    }
}

pub(super) struct SettingsSection {
    server: Server,
    state: Rc<super::PanelState>,
    place: Place,
    view: gtk::ScrolledWindow,
}

impl SettingsSection {
    pub(super) fn widgets(server: Server, state: Rc<super::PanelState>) -> (gtk::ScrolledWindow, gtk::ScrolledWindow) {
        let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Browse).css_classes(["conversations", "settings-list"]).build();
        for page in Page::ALL {
            let title = gtk::Label::builder().label(page.name()).xalign(0.).build();
            rows.append(&gtk::ListBoxRow::builder().child(&title).build());
        }
        let list = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&rows).build();
        let view = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).hexpand(true).vexpand(true)
            .css_classes(["settings-view"]).build();
        let current = while_mapped(&view, glib::clone!(#[strong] state, #[weak] rows, #[upgrade_or_panic] move |view| {
            rows.select_row(rows.row_at_index(state.settings_page.get()).as_ref());
            let section = Rc::new(Self { server: server.clone(), state: state.clone(), place: Place::new(view), view: view.clone() });
            section.show();
            section
        }));
        rows.connect_row_selected(move |_, row| {
            if let Some(row) = row {
                state.settings_page.set(row.index());
                if let Some(section) = current.borrow().as_ref() { section.show(); }
            }
        });
        (list, view)
    }

    fn show(self: &Rc<Self>) {
        match Page::ALL[self.state.settings_page.get() as usize] {
            Page::Harnesses => self.place.show(Harnesses {
                server: self.server.clone(),
                window: self.view.root().and_downcast::<gtk::Window>().unwrap(),
            }),
            Page::Agents => self.place.show(agents::Agents { server: self.server.clone() }),
            Page::Voice => self.place.show(voice::Voice { server: self.server.clone(), section: Rc::downgrade(self) }),
            Page::Desktop => self.place.show(Desktop),
            Page::Advanced => self.place.show(advanced::Advanced { server: self.server.clone() }),
            Page::About => self.place.show(About),
        }
    }
}

struct About;

impl Component for About {
    fn build(self, _: Rc<Scope>) -> (gtk::Widget, ()) {
        Page::About.build(|body| {
            let about = group(body);
            about.append(&label(concat!("Saambha ", env!("CARGO_PKG_VERSION")), "setting-name"));
            let copy = button("Copy version");
            copy.connect_clicked(|button| button.clipboard().set_text(env!("CARGO_PKG_VERSION")));
            about.append(&copy);
        })
    }
}

struct Harnesses {
    server: Server,
    window: gtk::Window,
}

impl Component for Harnesses {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, ()) {
        Page::Harnesses.build(|body| {
            let Self { server, window } = self;
            let harness = group(body);
            let segments = gtk::Box::new(gtk::Orientation::Vertical, 0);
            harness.append(&segments);
            let why = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_M).build();
            harness.append(&why);
            let models = group(body);
            let properties = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XL).build();
            body.append(&properties);
            let inspector = Rc::new(Inspector {
                inspected: RefCell::new(server.services.harnesses.defaults().pair()),
                server: server.clone(), scope: scope.clone(), segments, why, models, properties,
                rows: RefCell::default(), threshold: RefCell::default(), readiness: RefCell::default(), installers: RefCell::default(), loading: RefCell::default(),
            });
            inspector.show_models();
            inspector.show_properties();
            scope.defer(glib::clone!(#[strong] inspector, move || inspector.save_threshold()));
            for name in server.services.harnesses.all() { inspector.find_out(name); }
            // Installing or signing in happens in other windows: coming back finds out again.
            scope.listen(&window, window.connect_is_active_notify(glib::clone!(#[strong] inspector, move |window| {
                if window.is_active() { inspector.find_out_again(); }
            })));
            inspector.show_segments();
        })
    }
}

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

/// A model being looked at, with what's set for it; and each harness's readiness on its segment and, for
/// the selected one, why it isn't ready. The window subscription owns this; buttons inside it borrow it weakly.
struct Inspector {
    inspected: RefCell<Pair>,
    server: Server,
    scope: Rc<Scope>,
    segments: gtk::Box,
    why: gtk::Box,
    models: gtk::Box,
    properties: gtk::Box,
    /// The models listed, each with its row and the badges of its roles in it.
    rows: RefCell<Vec<(String, gtk::ToggleButton, gtk::Box)>>,
    /// The threshold's field, whose text is saved before it goes.
    threshold: RefCell<Option<gtk::Entry>>,
    loading: RefCell<Option<glib::Source>>,
    readiness: RefCell<HashMap<&'static str, Readiness>>,
    /// Each missing harness's *Install*, kept across redraws so a running or failed install stays shown.
    installers: RefCell<HashMap<&'static str, gtk::Box>>,
}

impl Inspector {
    /// Finds out whether [name] is installed and signed in.
    fn find_out(self: &Rc<Self>, name: &'static str) {
        let readiness = if !readiness::installed(&self.server.settings, name) { Readiness::Missing }
            else if name == "builtin" { Readiness::Ready }
            else { Readiness::Checking };
        self.readiness.borrow_mut().insert(name, readiness);
        if readiness == Readiness::Checking { self.check(name, false); }
    }

    /// Finds out again for the harnesses that weren't ready, nor being checked.
    fn find_out_again(self: &Rc<Self>) {
        let stale = stale(&self.readiness.borrow());
        for name in stale { self.find_out(name); }
        self.show_readiness();
    }

    fn show_segments(self: &Rc<Self>) {
        let current = self.inspected.borrow().harness.clone();
        let picker = harness_segments(&self.server.services.harnesses.all(), &current, glib::clone!(#[weak(rename_to = this)] self, move |name| {
            this.inspected.replace(Pair { harness: name.into(), model: this.server.services.harnesses.default_model(name) });
            this.show_models();
            this.show_properties();
            this.show_why();
        }));
        picker.add_css_class("readiness");
        self.segments.append(&picker);
        self.show_readiness();
    }

    /// Dims the segments of harnesses that aren't ready and says why the selected one isn't.
    fn show_readiness(self: &Rc<Self>) {
        let Some(picker) = self.segments.first_child() else { return };
        let mut next = picker.first_child();
        while let Some(segment) = next {
            let name = segment.downcast_ref::<gtk::Button>().and_then(|b| b.label()).unwrap_or_default();
            let ready = self.readiness.borrow().get(name.as_str()) == Some(&Readiness::Ready);
            if ready { segment.remove_css_class("unready") } else { segment.add_css_class("unready") }
            next = segment.next_sibling();
        }
        self.show_why();
    }

    fn show_why(self: &Rc<Self>) {
        let why = &self.why;
        clear(why);
        why.set_visible(false);
        let name = self.inspected.borrow().harness.clone();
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
                let Some(install) = self.installer(name) else { return };
                if let Some(old) = install.parent().and_downcast::<gtk::Box>() { old.remove(&install); }
                why.append(&install);
            }
            Readiness::SignedOut | Readiness::Unknown => {
                let sign_in = button("Sign in");
                sign_in.connect_clicked(glib::clone!(#[weak(rename_to = this)] self, move |_| this.check(name, true)));
                why.append(&sign_in);
            }
            _ => {}
        }
    }

    /// [name]'s *Install*, made the first time it's needed: once it succeeds, it finds out about [name] again.
    fn installer(self: &Rc<Self>, name: &'static str) -> Option<gtk::Box> {
        if let Some(install) = self.installers.borrow().get(name) { return Some(install.clone()); }
        let command = setup::install::command(&self.server.settings, name)?;
        let installed = glib::clone!(#[weak(rename_to = this)] self, move || {
            this.find_out(name);
            this.show_readiness();
        });
        let install = setup::install::installer(self.scope.clone(), false, self.server.runtime.clone(), command, |text| label(text, "setting-note"), installed);
        self.installers.borrow_mut().insert(name, install.clone());
        Some(install)
    }

    /// Finds out whether [name] is signed in, signing in first if [sign_in], and shows what it finds.
    fn check(self: &Rc<Self>, name: &'static str, sign_in: bool) {
        if sign_in {
            self.readiness.borrow_mut().insert(name, Readiness::SigningIn);
            self.show_why();
        }
        let settings = self.server.settings.clone();
        let job = self.server.runtime.spawn(async move {
            if sign_in && readiness::sign_in(&settings, name).await.is_err() { return Some(false) }
            readiness::signed_in(&settings, name).await
        });
        let this = self.clone();
        self.scope.spawn(async move {
            let readiness = match job.await.unwrap_or(None) {
                Some(true) => Readiness::Ready,
                Some(false) => Readiness::SignedOut,
                None => Readiness::Unknown,
            };
            this.readiness.borrow_mut().insert(name, readiness);
            this.show_readiness();
        });
    }

    fn show_models(self: &Rc<Self>) {
        if let Some(task) = self.loading.take() { task.destroy(); }
        clear(&self.models);
        self.rows.take();
        self.models.append(&label("Loading models…", "setting-note"));
        let harness = self.inspected.borrow().harness.clone();
        let Some(name) = self.server.services.harnesses.all().into_iter().find(|name| *name == harness) else { return };
        let this = Rc::downgrade(self);
        let server = self.server.clone();
        self.loading.replace(Some(self.scope.spawn(async move {
            let models = server.all_models(name).await;
            let Some(this) = this.upgrade() else { return };
            clear(&this.models);
            this.models.append(&label("Model", "setting-name"));
            let current = this.inspected.borrow().model.clone();
            let list = model_list(models, &current, glib::clone!(#[weak] this, move |model| {
                this.inspected.borrow_mut().model = model.into();
                this.show_properties();
            }));
            let mut next = list.first_child();
            while let Some(row) = next.and_downcast::<gtk::ToggleButton>() {
                let line = row.child().and_downcast::<gtk::Box>().expect("the row's line");
                let name = line.first_child().and_downcast::<gtk::Label>().expect("the model's name").label().into();
                let badges = gtk::Box::builder().spacing(theme::SPACE_XS).valign(gtk::Align::Center).build();
                line.append(&badges);
                next = row.next_sibling();
                this.rows.borrow_mut().push((name, row, badges));
            }
            this.models.append(&list);
            this.show_roles();
        })));
    }

    /// Badges each model listed with the roles it has.
    fn show_roles(&self) {
        let harnesses = &self.server.services.harnesses;
        let holders = Role::ALL.map(|role| (role, harnesses.holder(role)));
        let harness = self.inspected.borrow().harness.clone();
        for (model, row, badges) in self.rows.borrow().iter() {
            clear(badges);
            let pair = Pair { harness: harness.clone(), model: model.clone() };
            let held: Vec<&str> = holders.iter().filter(|(_, holder)| holder.as_ref() == Some(&pair)).map(|(role, _)| badge(*role)).collect();
            for role in &held {
                badges.append(&gtk::Label::builder().label(*role).css_classes(["role"]).build());
            }
            row.update_property(&[gtk::accessible::Property::Description(&held.join(", "))]);
        }
    }

    /// Shows what's set for the model inspected, each change saved as it's made.
    fn show_properties(self: &Rc<Self>) {
        self.save_threshold();
        clear(&self.properties);
        let pair = self.inspected.borrow().clone();
        let services = &self.server.services;
        let harnesses = &services.harnesses;
        let set = harnesses.properties(&pair);
        for role in Role::ALL {
            let held = harnesses.holder(role).as_ref() == Some(&pair);
            let toggle = self.toggle(title(role), held);
            // One is always the default: turning another on moves it.
            toggle.set_sensitive(role != Role::NewChats || !held);
            toggle.connect_active_notify(glib::clone!(#[weak(rename_to = this)] self, #[strong] pair, move |toggle| {
                let harnesses = &this.server.services.harnesses;
                if toggle.is_active() { harnesses.assign(role, &pair) } else { harnesses.unassign(role) }
                toggle.set_sensitive(role != Role::NewChats || !toggle.is_active());
                this.show_roles();
            }));
        }
        let effort = group(&self.properties);
        effort.append(&label("Default effort", "setting-name"));
        let efforts = harnesses.get(&pair.harness).expect("one of the harnesses").efforts;
        let slider = effort_slider(efforts, &harnesses.starting(pair.clone()).effort, glib::clone!(#[strong] services, #[strong] pair, move |effort| {
            services.harnesses.update_properties(&pair, |properties| properties.effort = Some(effort.into()));
        }));
        slider.update_property(&[gtk::accessible::Property::Label("Default effort")]);
        effort.append(&slider);
        let row = group(&self.properties);
        let share = set.auto_compact.map(|share| format!("{:.0}", share * 100.)).unwrap_or_default();
        let threshold = entry(&row, "Auto-compact threshold", &share, glib::clone!(#[strong] services, #[strong] pair, move |text| {
            let share = threshold(text)?;
            services.harnesses.update_properties(&pair, |properties| properties.auto_compact = share);
            Ok("")
        }));
        threshold.set_placeholder_text(Some("Global default"));
        row.insert_child_after(&label("In percent of the context, from 10 to 95.", "setting-note"), Some(&threshold));
        self.threshold.replace(Some(threshold));
        self.toggle("Show in chat picker", !set.hidden).connect_active_notify(glib::clone!(#[strong] services, move |toggle| {
            services.harnesses.update_properties(&pair, |properties| properties.hidden = !toggle.is_active());
        }));
    }

    fn toggle(&self, name: &str, active: bool) -> gtk::Switch {
        let row = group(&self.properties);
        row.append(&label(name, "setting-name"));
        let toggle = switch(name, active);
        row.append(&toggle);
        toggle
    }

    fn save_threshold(&self) {
        if let Some(entry) = self.threshold.take() { entry.emit_activate(); }
    }
}

/// [role]'s switch.
fn title(role: Role) -> &'static str {
    match role {
        Role::NewChats => "Default for new chats",
        Role::Titles => "Writes chat titles",
        Role::Tasks => "Default for scheduled tasks",
    }
}

fn badge(role: Role) -> &'static str {
    match role {
        Role::NewChats => "Default",
        Role::Titles => "Titles",
        Role::Tasks => "Tasks",
    }
}

/// The share typed, as a percentage: none for none.
fn threshold(text: &str) -> Result<Option<f64>, String> {
    if text.is_empty() { return Ok(None); }
    text.parse::<u8>().ok().map(|percent| f64::from(percent) / 100.).filter(|share| AutoCompact::RANGE.contains(share)).map(Some)
        .ok_or_else(|| "Enter a whole number from 10 to 95, or nothing for the global default.".into())
}

struct Desktop;

impl Component for Desktop {
    fn build(self, _: Rc<Scope>) -> (gtk::Widget, ()) {
        Page::Desktop.build(|body| {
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
            if let Some(desktop) = crate::shortcut::Desktop::here() {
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
        })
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

/// A field in [row] that has its text [save]d on Enter or as it's left, showing under it what [save] says of it,
/// if anything.
fn entry(row: &gtk::Box, title: &str, text: &str, save: impl Fn(&str) -> Result<&'static str, String> + 'static) -> gtk::Entry {
    row.append(&label(title, "setting-name"));
    let entry = gtk::Entry::builder().text(text).hexpand(true).build();
    entry.update_property(&[gtk::accessible::Property::Label(title)]);
    row.append(&entry);
    let status = label("", "setting-note");
    status.set_visible(false);
    row.append(&status);
    let last = RefCell::new(text.to_string());
    entry.connect_activate(move |entry| {
        let text = entry.text();
        let text = text.trim();
        let said = if text == *last.borrow() { String::new() } else {
            match save(text) {
                Ok(said) => {
                    last.replace(text.into());
                    said.into()
                }
                Err(why) => why,
            }
        };
        status.set_text(&said);
        status.set_visible(!said.is_empty());
    });
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(|focus| focus.widget().and_downcast::<gtk::Entry>().unwrap().emit_activate());
    entry.add_controller(focus);
    entry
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

    // CHAT-22, HARN-1
    #[test]
    fn coming_back_finds_out_again_about_harnesses_not_ready_nor_being_checked() {
        let readiness = HashMap::from([
            ("builtin", Readiness::Ready), ("agy", Readiness::Missing), ("claude", Readiness::SignedOut),
            ("codex", Readiness::Unknown), ("other", Readiness::Checking), ("more", Readiness::SigningIn),
        ]);
        assert_eq!(stale(&readiness), ["agy", "claude", "codex"]);
    }

    // MODEL-3
    #[test]
    fn a_threshold_is_a_whole_number_in_range_or_unset() {
        assert_eq!((threshold(""), threshold("10"), threshold("95")), (Ok(None), Ok(Some(0.10)), Ok(Some(0.95))));
        for wrong in ["9", "96", "50%", "0.5", "300"] { assert!(threshold(wrong).is_err(), "{wrong}"); }
    }
}
