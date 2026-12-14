//! The sidebar's Settings section: its pages listed in the sidebar, the one picked shown in place of
//! the conversation. *Defaults* holds the harness, model and effort new conversations start from, saved
//! as they're picked; *AI*, *Voice*, *Desktop* and *Setup* are the setup wizard's pages, saved in place;
//! *About* has the version.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::ui::panel::widgets::{clear, fitted};
use crate::ui::server::Server;
use crate::ui::setup::{Embedded, Page};
use crate::ui::theme;

/// The pages, as listed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum SettingsPage { Defaults, Ai, Voice, Desktop, Setup, About }

impl SettingsPage {
    pub(super) const ALL: [SettingsPage; 6] = [SettingsPage::Defaults, SettingsPage::Ai, SettingsPage::Voice,
                                                 SettingsPage::Desktop, SettingsPage::Setup, SettingsPage::About];

    pub(super) fn name(self) -> &'static str {
        match self {
            SettingsPage::Defaults => "Defaults",
            SettingsPage::Ai => "AI",
            SettingsPage::Voice => "Voice",
            SettingsPage::Desktop => "Desktop",
            SettingsPage::Setup => "Setup",
            SettingsPage::About => "About",
        }
    }

    /// The wizard's page it shows, if it's one.
    fn wizard(self) -> Option<Page> {
        match self {
            SettingsPage::Ai => Some(Page::Ai),
            SettingsPage::Voice => Some(Page::Voice),
            SettingsPage::Desktop => Some(Page::Desktop),
            SettingsPage::Setup => Some(Page::Welcome),
            SettingsPage::Defaults | SettingsPage::About => None,
        }
    }
}

pub(super) struct SettingsSection {
    server: Server,
    /// The pages, in the sidebar.
    pub(super) list: gtk::ScrolledWindow,
    rows: gtk::ListBox,
    /// The page picked, in place of the conversation.
    pub(super) view: gtk::Box,
    page: Cell<SettingsPage>,
    wizard: RefCell<Option<Embedded>>,
    defaults: gtk::Box,
}

impl SettingsSection {
    pub(super) fn new(server: Server) -> Rc<Self> {
        let rows = gtk::ListBox::builder().css_classes(["conversations", "settings-list"]).build();
        for page in SettingsPage::ALL {
            let label = gtk::Label::builder().label(page.name()).xalign(0.0).build();
            rows.append(&gtk::ListBoxRow::builder().child(&label).build());
        }
        let list = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&rows).build();
        let view = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).vexpand(true).css_classes(["settings-view"]).build();
        let defaults = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_S).build();
        let section = Rc::new(SettingsSection { server, list, rows, view, page: Cell::new(SettingsPage::Defaults),
                                                wizard: RefCell::default(), defaults });
        section.rows.connect_row_activated(glib::clone!(#[weak] section, move |_, row| {
            if let Some(page) = SettingsPage::ALL.get(row.index() as usize) { section.open(*page); }
        }));
        section
    }

    /// Shows [page] in the view, marked in the list.
    pub(super) fn open(self: &Rc<Self>, page: SettingsPage) {
        self.page.set(page);
        if let Some(row) = self.rows.row_at_index(SettingsPage::ALL.iter().position(|p| *p == page).unwrap_or(0) as i32) {
            self.rows.select_row(Some(&row));
        }
        self.wizard.take();
        clear(&self.view);
        if let Some(wizard_page) = page.wizard() {
            let wizard = Embedded::new(&self.server, wizard_page);
            self.view.append(wizard.widget());
            self.wizard.replace(Some(wizard));
            return;
        }
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["agents-section", "settings-page"]).spacing(theme::SPACE_M).build();
        match page {
            SettingsPage::Defaults => {
                content.append(&heading("Defaults for new conversations"));
                if let Some(old) = self.defaults.parent().and_downcast::<gtk::Box>() { old.remove(&self.defaults); }
                content.append(&self.defaults);
                self.show_defaults();
            }
            _ => {
                content.append(&heading("About"));
                content.append(&wrapped(concat!("Saambha ", env!("CARGO_PKG_VERSION")), "agent-key"));
                let copy = gtk::Button::builder().label("Copy version").halign(gtk::Align::Start).build();
                copy.connect_clicked(|button| button.clipboard().set_text(env!("CARGO_PKG_VERSION")));
                content.append(&copy);
            }
        }
        self.view.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&content).build());
    }

    /// Shows the page last picked again, afresh.
    pub(super) fn reopen(self: &Rc<Self>) {
        self.open(self.page.get());
    }

    /// A picker each for the default harness, its model and its effort.
    fn show_defaults(self: &Rc<Self>) {
        let section = self.clone();
        glib::spawn_future_local(async move {
            let (defaults, models, efforts) = section.server.defaults().await;
            let harnesses: Vec<String> = section.server.harness().1.into_iter().map(String::from).collect();
            // A harness whose models can't be listed offers only the one it has.
            let models = if models.is_empty() { vec![defaults.model.clone()] } else { models };
            let efforts: Vec<String> = efforts.iter().map(|e| e.to_string()).collect();
            clear(&section.defaults);
            type Pick = fn(&Rc<SettingsSection>, String);
            let pickers: [(&str, Vec<String>, String, Pick); 3] = [
                ("Harness", harnesses, defaults.harness, |section, harness| {
                    section.server.set_default_harness(&harness);
                    section.show_defaults(); // its model and efforts
                }),
                ("Model", models, defaults.model, |section, model| {
                    let section = section.clone();
                    glib::spawn_future_local(async move { section.server.set_default_model(&model).await });
                }),
                ("Effort", efforts, defaults.effort, |section, effort| section.server.set_default_effort(&effort)),
            ];
            for (name, options, current, pick) in pickers {
                let strings: Vec<&str> = options.iter().map(String::as_str).collect();
                let picker = gtk::DropDown::from_strings(&strings);
                picker.set_factory(Some(&shortened()));
                picker.set_selected(options.iter().position(|o| *o == current).unwrap_or(0) as u32);
                picker.set_sensitive(options.len() > 1);
                picker.set_hexpand(true);
                picker.update_property(&[gtk::accessible::Property::Label(name)]);
                picker.connect_selected_notify(glib::clone!(#[weak] section, move |picker| {
                    if let Some(option) = options.get(picker.selected() as usize) {
                        pick(&section, option.clone());
                    }
                }));
                let row = gtk::Box::builder().spacing(theme::GAP).build();
                row.append(&gtk::Label::builder().label(name).css_classes(["agent-key"]).xalign(0.0).build());
                row.append(&picker);
                section.defaults.append(&row);
            }
        });
    }
}

fn heading(text: &str) -> gtk::Label {
    wrapped(text, "agents-heading")
}

fn wrapped(text: &str, class: &str) -> gtk::Label {
    fitted(gtk::Label::builder().label(text).css_classes([class]).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build())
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

