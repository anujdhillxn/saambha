//! The header's button naming the host shown, and what it opens: the hosts to show, and a form to save another.

use gtk::pango;

use crate::ui::hosts::{Choice, Form, Host, Hosts};

use super::*;
use super::widgets::{clear, fitted, icon_button};

pub(super) struct HostSwitcher {
    pub hosts: Rc<Hosts>,
    /// Given the host to show.
    pub switch: Box<dyn Fn(Host)>,
}

struct Switcher {
    ui: HostSwitcher,
    /// It holds this.
    button: glib::WeakRef<gtk::Button>,
    name: gtk::Label,
    popup: gtk::Popover,
    choices: gtk::Box,
    form: gtk::Box,
    reveal: gtk::Button,
    destination: gtk::Entry,
    host_name: gtk::Entry,
    remote_port: gtk::Entry,
    remote_binary: gtk::Entry,
    wrong: gtk::Label,
}

impl Component for HostSwitcher {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, ()) {
        let name = gtk::Label::builder().ellipsize(pango::EllipsizeMode::End).max_width_chars(theme::MODEL_NAME_CHARS).build();
        let parts = gtk::Box::builder().spacing(theme::SPACE_XS).build();
        parts.append(&name);
        parts.append(&gtk::Label::new(Some("▾")));
        let button = gtk::Button::builder().child(&parts).css_classes(["host"]).build();
        button.update_property(&[gtk::accessible::Property::Label("Host")]);

        let choices = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let listed = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true)
            .max_content_height(theme::MODEL_LIST_HEIGHT).child(&choices).build();
        let entry = |label: &str, hint: &str| {
            let entry = gtk::Entry::builder().placeholder_text(hint).tooltip_text(label).build();
            entry.update_property(&[gtk::accessible::Property::Label(label)]);
            entry
        };
        let (destination, host_name) = (entry("Destination", "[user@]host"), entry("Name", "Name (optional)"));
        let (remote_port, remote_binary) = (entry("Remote port", "Remote port (optional)"), entry("Remote binary", "Remote binary (optional)"));
        let wrong = fitted(gtk::Label::builder().css_classes(["wrong"]).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar)
            .accessible_role(gtk::AccessibleRole::Alert).visible(false).build());
        let add = gtk::Button::builder().label("Add host").css_classes(["primary"]).build();
        let form = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["add-host"]).spacing(theme::SPACE_S).build();
        form.append(&gtk::Label::builder().label("Add a host over SSH").css_classes(["setting-note"]).xalign(0.0).build());
        for part in [&destination, &host_name, &remote_port, &remote_binary] {
            form.append(part);
        }
        form.append(&wrong);
        form.append(&add);
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).width_request(theme::SIDEBAR_WIDTH).build();
        content.append(&listed);
        let reveal = gtk::Button::builder().label("+ Add host").css_classes(["item"]).build();
        content.append(&reveal);
        content.append(&form);
        let popup = gtk::Popover::builder().child(&content).css_classes(["menu"]).position(gtk::PositionType::Bottom)
            .halign(gtk::Align::End).has_arrow(false).build();
        popup.set_parent(&button);
        scope.defer(glib::clone!(#[strong] popup, move || popup.unparent()));

        let switcher = Rc::new(Switcher { ui: self, button: button.downgrade(), name, popup, choices, form, reveal, destination, host_name, remote_port, remote_binary, wrong });
        switcher.show_name();
        for entry in switcher.entries() {
            entry.connect_activate(glib::clone!(#[weak] switcher, move |_| switcher.add()));
        }
        add.connect_clicked(glib::clone!(#[weak] switcher, move |_| switcher.add()));
        switcher.reveal.connect_clicked(glib::clone!(#[weak] switcher, move |_| {
            switcher.editing(true);
            switcher.destination.grab_focus();
        }));
        button.connect_clicked(move |_| {
            switcher.list();
            switcher.editing(false);
            switcher.popup.popup();
        });
        (button.upcast(), ())
    }
}

impl Switcher {
    fn editing(&self, editing: bool) {
        self.wrong.set_visible(false);
        self.form.set_visible(editing);
        self.reveal.set_visible(!editing);
    }

    fn entries(&self) -> [&gtk::Entry; 4] {
        [&self.destination, &self.host_name, &self.remote_port, &self.remote_binary]
    }

    fn show_name(&self) {
        let name = self.ui.hosts.label(&self.ui.hosts.shown());
        self.name.set_label(&name);
        let button = self.button.upgrade().expect("it holds this");
        button.set_tooltip_text(Some(&format!("Host: {name}")));
        button.update_property(&[gtk::accessible::Property::Description(&name)]);
    }

    fn list(self: &Rc<Self>) {
        clear(&self.choices);
        let shown = self.ui.hosts.shown();
        for Choice { host, label, saved } in self.ui.hosts.choices() {
            let row = gtk::Box::builder().build();
            let words = gtk::Box::builder().spacing(theme::GAP).build();
            words.append(&fitted(gtk::Label::builder().label(&label).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build()));
            let pick = gtk::Button::builder().child(&words).css_classes(["item"]).hexpand(true).tooltip_text(saved.as_ref().unwrap_or(&label)).build();
            pick.update_property(&[gtk::accessible::Property::Label(&label)]);
            if host == shown {
                words.append(&icon::new(icon::DONE));
                pick.update_property(&[gtk::accessible::Property::Description("Shown")]);
            }
            pick.connect_clicked(glib::clone!(#[weak(rename_to = switcher)] self, move |_| {
                switcher.popup.popdown();
                (switcher.ui.switch)(host.clone());
            }));
            row.append(&pick);
            if let Some(destination) = saved {
                let remove = icon_button(icon::DELETE, "Remove");
                remove.set_valign(gtk::Align::Center);
                remove.update_property(&[gtk::accessible::Property::Label(&format!("Remove {label}"))]);
                remove.connect_clicked(glib::clone!(#[weak(rename_to = switcher)] self, move |_| {
                    switcher.ui.hosts.remove(&destination);
                    switcher.changed();
                }));
                row.append(&remove);
            }
            self.choices.append(&row);
        }
    }

    fn changed(self: &Rc<Self>) {
        self.show_name();
        self.list();
    }

    fn add(self: &Rc<Self>) {
        let [destination, name, remote_port, remote_binary] = self.entries().map(|entry| entry.text().to_string());
        let added = self.ui.hosts.add(Form { destination, name, remote_port, remote_binary });
        self.wrong.set_visible(added.is_err());
        match added {
            Ok(()) => {
                for entry in self.entries() {
                    entry.set_text("");
                }
                self.editing(false);
                self.changed();
            }
            Err(why) => self.wrong.set_label(&why),
        }
    }
}
