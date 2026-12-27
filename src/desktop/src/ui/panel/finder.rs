use super::*;
use super::listing::Filter;
use super::widgets::{icon_button, menu_label};

pub(super) struct Finder {
    pub search: gtk::Button,
    pub filter: gtk::Button,
    /// Empty while it's hidden.
    pub entry: gtk::SearchEntry,
    /// The menu's, in [Filter::ALL]'s order.
    toggles: [gtk::ToggleButton; 3],
}

impl Finder {
    pub(super) fn new() -> Finder {
        let search = icon_button(icon::SEARCH, "Search");
        let filter = icon_button(icon::FILTER, "Filter");
        for (button, name) in [(&search, "Search"), (&filter, "Filter")] {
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

        let toggles = Filter::ALL.map(|filter| {
            let (strokes, name, tooltip) = match filter {
                Filter::Tasks => (icon::TASKS, "Tasks", "Scheduled tasks' runs"),
                Filter::Artifacts => (icon::ARTIFACTS, "Artifacts", "Artifacts' own conversations"),
                Filter::Linked => (icon::LINK, "Linked", "Conversations linked to an artifact"),
            };
            let toggle = gtk::ToggleButton::builder().child(&menu_label(strokes, name)).css_classes(["item"]).tooltip_text(tooltip).build();
            toggle.update_property(&[gtk::accessible::Property::Label(name)]);
            toggle
        });
        let listed = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).build();
        for toggle in &toggles {
            listed.append(toggle);
        }
        let menu = gtk::Popover::builder().child(&listed).css_classes(["menu"]).position(gtk::PositionType::Bottom)
            .halign(gtk::Align::End).has_arrow(false).build();
        menu.set_parent(&filter);
        filter.connect_destroy(glib::clone!(#[weak] menu, move |_| menu.unparent()));
        filter.connect_clicked(glib::clone!(#[weak] menu, move |_| menu.popup()));
        Finder { search, filter, entry, toggles }
    }

    pub(super) fn query(&self) -> String {
        self.entry.text().into()
    }

    pub(super) fn filters(&self) -> Vec<Filter> {
        Filter::ALL.into_iter().zip(&self.toggles).filter(|(_, toggle)| toggle.is_active()).map(|(filter, _)| filter).collect()
    }

    pub(super) fn on_change(&self, changed: impl Fn() + Clone + 'static) {
        self.entry.connect_changed(glib::clone!(#[strong] changed, move |_| changed()));
        for toggle in &self.toggles {
            let toggles = self.toggles.each_ref().map(|toggle| toggle.downgrade());
            toggle.connect_toggled(glib::clone!(#[weak(rename_to = filter)] self.filter, #[strong] changed, move |_| {
                mark_pressed(&filter, toggles.iter().filter_map(|toggle| toggle.upgrade()).any(|toggle| toggle.is_active()));
                changed();
            }));
        }
    }
}

fn put_away(entry: &gtk::SearchEntry) {
    entry.set_text("");
    entry.set_visible(false);
}
