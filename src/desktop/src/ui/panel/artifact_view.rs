//! An artifact in the main pane, in place of the conversation: its title, subtitle and versions over its
//! body, which is changed in place as the artifact is saved again.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use json_blocks::{Component as Block, Slot};
use json_blocks_gtk::{Host, SlotHandle};

use crate::ui::column::Column;
use crate::ui::component::{Component, Scope};
use crate::ui::server::Server;
use crate::ui::theme;
use crate::ui::view::ArtifactPage;

use super::widgets::fitted;

/// Inputs and panel callbacks for mounting the artifact view.
pub(super) struct ArtifactPane {
    pub server: Server,
    /// Shows this version of it (None: the latest).
    pub pick: Box<dyn Fn(Option<i64>)>,
    /// Told once it's been used, which changes its body as kept.
    pub used: Rc<dyn Fn()>,
}

/// The panel's handle for showing an artifact.
pub(super) struct ArtifactView {
    ui: ArtifactPane,
    title: gtk::Label,
    subtitle: gtk::Label,
    versions: gtk::DropDown,
    restore: gtk::Button,
    scroller: gtk::ScrolledWindow,
    shown: RefCell<Option<ArtifactPage>>,
    /// The version drawn as the latest, whose body is changed as it's used.
    version: Rc<Cell<i64>>,
    /// What the latest version's body is drawn again by.
    body: Rc<RefCell<Option<SlotHandle>>>,
    /// Whether the versions are being listed, which picks none.
    listing: Cell<bool>,
}

impl Component<Rc<ArtifactView>> for ArtifactPane {
    fn build(self, _: Rc<Scope>) -> (gtk::Widget, Rc<ArtifactView>) {
        let wrapped = |class: &str| fitted(gtk::Label::builder().css_classes([class]).xalign(0.0).wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar).hexpand(true).build());
        let (title, subtitle) = (wrapped("artifact-title"), wrapped("artifact-subtitle"));
        let versions = gtk::DropDown::builder().valign(gtk::Align::Start).tooltip_text("Version").build();
        versions.update_property(&[gtk::accessible::Property::Label("Version")]);
        let restore = gtk::Button::builder().label("Restore").css_classes(["primary"]).valign(gtk::Align::Start)
            .tooltip_text("Save this version as the latest").build();
        let named = gtk::Box::builder().spacing(theme::GAP).build();
        named.append(&title);
        named.append(&restore);
        named.append(&versions);
        let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["artifact-head"]).spacing(theme::SPACE_XS).build();
        head.append(&named);
        head.append(&subtitle);
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["artifact-view"]).build();
        root.append(&Column::new(&head));
        root.append(&scroller);

        let view = Rc::new(ArtifactView {
            ui: self, title, subtitle, versions, restore, scroller, shown: RefCell::default(), version: Rc::default(), body: Rc::default(), listing: Cell::default(),
        });
        view.versions.connect_selected_notify(glib::clone!(#[weak] view, move |versions| {
            if view.listing.get() { return; }
            let at = versions.selected() as usize;
            let picked = view.shown.borrow().as_ref().and_then(|page| page.versions.get(at).copied());
            if let Some(picked) = picked { (view.ui.pick)((at > 0).then_some(picked)); }
        }));
        view.restore.connect_clicked(glib::clone!(#[weak] view, move |_| {
            let older = view.shown.borrow().as_ref().map(|page| (page.slug.clone(), page.version));
            let Some((slug, version)) = older else { return };
            view.ui.server.services.restore_artifact(&slug, version);
            (view.ui.pick)(None);
        }));
        (root.upcast(), view)
    }
}

impl ArtifactView {
    /// Shows [page]. If it's the latest version of the artifact whose latest is shown, only what differs is
    /// drawn again.
    pub(super) fn show(&self, page: ArtifactPage) {
        let before = self.shown.replace(Some(page.clone()));
        if before.as_ref() == Some(&page) && !page.latest() {
            return;
        }
        self.title.set_label(&page.title);
        self.subtitle.set_label(&page.subtitle);
        self.subtitle.set_visible(!page.subtitle.is_empty());
        self.list_versions(&page);
        self.restore.set_visible(!page.latest());

        let (body, latest) = (slot(&page.body), page.latest());
        if latest {
            self.version.set(page.version);
        }
        let same = before.is_some_and(|before| before.slug == page.slug && if latest { before.latest() } else { before.version == page.version });
        if !same {
            self.draw(&page.slug, body, latest);
        } else if latest && let Some(drawn) = &*self.body.borrow() {
            drawn.refill(&body);
        }
    }

    fn list_versions(&self, page: &ArtifactPage) {
        let names: Vec<String> = page.versions.iter().map(|version| format!("v{version}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.listing.set(true);
        let listed = self.versions.model().and_downcast::<gtk::StringList>()
            .is_some_and(|model| (0..).map_while(|at| model.string(at)).eq(names.iter().copied()));
        if !listed {
            self.versions.set_model(Some(&gtk::StringList::new(&names)));
        }
        self.versions.set_selected(page.versions.iter().position(|version| *version == page.version).map_or(gtk::INVALID_LIST_POSITION, |at| at as u32));
        self.listing.set(false);
        self.versions.set_visible(names.len() > 1);
    }

    /// Draws [body] afresh, from its top: to use if it's the [latest], else only to read.
    fn draw(&self, slug: &str, body: Slot, latest: bool) {
        self.body.take();
        let drawn = json_blocks_gtk::draw(&Block::Slot(body), &if latest { self.host(slug) } else { inert() });
        drawn.set_sensitive(latest);
        drawn.set_valign(gtk::Align::Start);
        let content = gtk::Box::builder().css_classes(["artifact-body"]).build();
        content.append(&drawn);
        self.scroller.set_child(Some(&Column::new(&content)));
        self.scroller.vadjustment().set_value(0.0);
    }

    /// What using the latest version of the artifact [slug] does: ticking a check changes it as it's kept, and
    /// submitting choices does too, then sends the answer as the user's command; an action runs.
    fn host(&self, slug: &str) -> Rc<Host> {
        let (server, version, used, slug) = (self.ui.server.clone(), self.version.clone(), self.ui.used.clone(), slug.to_string());
        Rc::new(Host {
            theme: theme::blocks(),
            done: Box::new(glib::clone!(#[strong] server, #[strong] version, #[strong] used, #[strong] slug, move |path, done| {
                server.set_artifact_done(&slug, version.get(), path, done);
                used();
            })),
            choose: Box::new(glib::clone!(#[strong] server, move |path, chosen| {
                let answer = server.choose_in_artifact(&slug, version.get(), path, chosen);
                used();
                let Some(answer) = answer else { return };
                let server = server.clone();
                glib::spawn_future_local(async move {
                    let conversation = server.services.open.shown();
                    server.send_command(conversation.as_deref(), &answer, crate::services::Source::Typed).await;
                });
            })),
            act: Box::new(move |action, given| server.act(action, given)),
            slot: Box::new(glib::clone!(#[weak(rename_to = body)] self.body, move |_, handle| { body.replace(Some(handle)); })),
        })
    }
}

/// [body] as the one slot of what's drawn, so it can be drawn again in place.
fn slot(body: &Block) -> Slot {
    Slot { source: Default::default(), snapshot: Box::new(body.clone()) }
}

fn inert() -> Rc<Host> {
    Rc::new(Host { theme: theme::blocks(), done: Box::new(|_, _| {}), choose: Box::new(|_, _| {}), act: Box::new(|_, _| {}), slot: Box::new(|_, _| {}) })
}
