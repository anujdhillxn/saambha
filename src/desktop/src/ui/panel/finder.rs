use super::*;
use super::listing::Category;
use super::widgets::icon_button;

pub(super) struct Finder {
    pub search: gtk::Button,
    pub show: gtk::Button,
    /// Empty while it's hidden.
    pub entry: gtk::SearchEntry,
    /// The menu's, in [Category::ALL]'s order.
    checks: [gtk::CheckButton; 4],
}

impl Finder {
    pub(super) fn new() -> Finder {
        let search = icon_button(icon::SEARCH, "Search");
        let show = icon_button(icon::FILTER, "Show");
        for (button, name) in [(&search, "Search"), (&show, "Show")] {
            button.update_property(&[gtk::accessible::Property::Label(name)]);
        }
        let entry = gtk::SearchEntry::builder().placeholder_text("Search conversations").max_width_chars(theme::SEARCH_CHARS).visible(false).build();
        entry.update_property(&[gtk::accessible::Property::Label("Search conversations")]);
        search.connect_clicked(glib::clone!(#[weak] entry, move |_| {
            if entry.get_visible() {
                put_away(&entry);
            } else {
                entry.set_visible(true);
                entry.grab_focus();
            }
        }));
        entry.connect_stop_search(glib::clone!(#[weak] search, move |entry| {
            search.grab_focus();
            put_away(entry);
        }));

        let checks = Category::ALL.map(|category| {
            let (name, tooltip) = match category {
                Category::Conversations => ("Conversations", "Your own conversations"),
                Category::Tasks => ("Tasks", "Scheduled tasks' runs"),
                Category::Artifacts => ("Artifacts", "Artifacts' own conversations"),
                Category::Linked => ("Linked", "Conversations linked to an artifact"),
            };
            gtk::CheckButton::builder().label(name).active(Category::DEFAULT.contains(&category)).css_classes(["item"]).tooltip_text(tooltip).build()
        });
        let listed = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).build();
        for check in &checks {
            listed.append(check);
        }
        let menu = gtk::Popover::builder().child(&listed).css_classes(["menu"]).position(gtk::PositionType::Bottom)
            .halign(gtk::Align::End).has_arrow(false).build();
        menu.set_parent(&show);
        show.connect_destroy(glib::clone!(#[weak] menu, move |_| menu.unparent()));
        show.connect_clicked(glib::clone!(#[weak] menu, move |_| menu.popup()));
        Finder { search, show, entry, checks }
    }

    pub(super) fn query(&self) -> String {
        self.entry.text().into()
    }

    /// The checked ones, in [Category::ALL]'s order.
    pub(super) fn categories(&self) -> Vec<Category> {
        checked(self.checks.iter().map(|check| check.is_active()))
    }

    pub(super) fn on_change(&self, changed: impl Fn() + Clone + 'static) {
        self.entry.connect_changed(glib::clone!(#[strong] changed, move |_| changed()));
        for check in &self.checks {
            let checks = self.checks.each_ref().map(|check| check.downgrade());
            check.connect_toggled(glib::clone!(#[weak(rename_to = show)] self.show, #[strong] changed, move |_| {
                let categories = checked(checks.iter().map(|check| check.upgrade().is_some_and(|check| check.is_active())));
                mark_pressed(&show, categories != Category::DEFAULT);
                changed();
            }));
        }
    }
}

/// The categories whose checks, in [Category::ALL]'s order, are [active].
fn checked(active: impl Iterator<Item = bool>) -> Vec<Category> {
    Category::ALL.into_iter().zip(active).filter(|(_, active)| *active).map(|(category, _)| category).collect()
}

fn put_away(entry: &gtk::SearchEntry) {
    entry.set_text("");
    entry.set_visible(false);
}
