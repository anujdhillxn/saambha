use gtk::pango;

use crate::artifacts::Listed;

use super::*;
use super::faded::Faded;
use super::reveal::{Reveal, row_menu};
use super::sidebar::{list, on_activate, remove_rows, select};
use super::widgets::{fitted, menu_item};

/// Inputs and panel callbacks for mounting the Artifacts list.
pub(super) struct ArtifactList {
    pub server: Server,
    pub open: Box<dyn Fn(&str)>,
    pub delete: Box<dyn Fn(Listed)>,
}

/// The panel's handle for updating Artifacts and resolving pending deletions.
pub(super) struct Artifacts {
    ui: ArtifactList,
    list: gtk::ListBox,
    /// The artifacts in display order.
    listed: RefCell<Vec<Listed>>,
    /// Those hidden until Undo or permanent deletion on toast dismissal, by slug, each at the version
    /// deleted: saved again since, it's another.
    pending: RefCell<HashSet<(String, i64)>>,
}

impl Component<Rc<Artifacts>> for ArtifactList {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Rc<Artifacts>) {
        let list = list("No artifacts");
        let artifacts = Rc::new(Artifacts { ui: self, list: list.clone(), listed: RefCell::default(), pending: RefCell::default() });
        on_activate(&scope, &list, &artifacts, |artifacts, index| {
            let slug = artifacts.listed.borrow().get(index).map(|a| a.slug.clone());
            if let Some(slug) = slug { (artifacts.ui.open)(&slug); }
        });
        (list.upcast(), artifacts)
    }
}

impl Artifacts {
    pub(super) fn hide(&self, artifact: &Listed) { self.pending.borrow_mut().insert(key(artifact)); }
    pub(super) fn restore(&self, artifact: &Listed) { self.pending.borrow_mut().remove(&key(artifact)); }

    pub(super) fn hidden<'a>(&self, artifacts: &'a [Listed]) -> Vec<&'a str> {
        artifacts.iter().filter(|artifact| self.pending.borrow().contains(&key(artifact))).map(|artifact| artifact.slug.as_str()).collect()
    }

    pub(super) fn commit(&self, artifact: &Listed) {
        self.restore(artifact);
        if let Err(why) = self.ui.server.services.delete_artifact(&artifact.slug, Some(artifact.version)) {
            log::error!("{why}");
        }
    }

    /// Lists [artifacts], the one [open] selected.
    pub(super) fn update(self: &Rc<Self>, mut artifacts: Vec<Listed>, open: Option<&str>) {
        artifacts.retain(|artifact| !self.pending.borrow().contains(&key(artifact)));
        let before = self.listed.replace(artifacts);
        let artifacts = self.listed.borrow();
        // Another version alone draws the same rows, which then keep the focus and an open menu.
        if !before.iter().map(drawn).eq(artifacts.iter().map(drawn)) {
            remove_rows(&self.list);
            for artifact in artifacts.iter() {
                self.list.append(&self.row(artifact));
            }
        }
        select(&self.list, open.and_then(|open| artifacts.iter().position(|a| a.slug == open)));
    }

    fn row(self: &Rc<Self>, artifact: &Listed) -> gtk::ListBoxRow {
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).build();
        let row = gtk::ListBoxRow::builder().child(&text).build();
        row.update_property(&[gtk::accessible::Property::Label(&artifact.title)]);
        let (artifacts, slug) = (Rc::downgrade(self), artifact.slug.clone());
        let button = row_menu(&Reveal::on(&row), "Artifact menu", move |menu| {
            let delete = menu_item(icon::DELETE, "Delete", "Delete this artifact");
            delete.add_css_class("danger");
            delete.connect_clicked(glib::clone!(#[strong] artifacts, #[strong] slug, #[weak] menu, move |_| {
                menu.popdown();
                let Some(artifacts) = artifacts.upgrade() else { return };
                let artifact = artifacts.listed.borrow().iter().find(|a| a.slug == slug).cloned();
                if let Some(artifact) = artifact { (artifacts.ui.delete)(artifact); }
            }));
            vec![delete]
        });
        let named = gtk::Box::builder().spacing(theme::SPACE_XS).height_request(theme::ROW_CONTROL).build();
        named.append(&Faded::new(&artifact.title));
        button.set_valign(gtk::Align::Center);
        named.append(&button);
        text.append(&named);
        if !artifact.subtitle.is_empty() {
            text.append(&fitted(gtk::Label::builder().label(&artifact.subtitle).css_classes(["when"]).xalign(0.0)
                .ellipsize(pango::EllipsizeMode::End).single_line_mode(true).build()));
        }
        row
    }
}

fn key(artifact: &Listed) -> (String, i64) {
    (artifact.slug.clone(), artifact.version)
}

/// What the row of [artifact] is drawn from.
fn drawn(artifact: &Listed) -> (&str, &str, &str) {
    (&artifact.slug, &artifact.title, &artifact.subtitle)
}
