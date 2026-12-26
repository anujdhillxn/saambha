//! An artifact in the main pane, in place of the conversation: its title, subtitle and versions over its
//! body, which is changed in place as the artifact is saved again and its data comes (see sources).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;
use json_blocks::Layout;
use json_blocks_gtk::{Drawn, Host};

use crate::sources::{Due, Run, Sources};
use crate::ui::column::Column;
use crate::ui::component::{Component, Scope};
use crate::ui::server::Server;
use crate::ui::theme;
use crate::ui::view::ArtifactPage;

use super::widgets::fitted;

/// How long an input goes without a change before what's run with it is (ART-8).
const TYPED: Duration = Duration::from_millis(300);

/// Inputs and panel callbacks for mounting the artifact view.
pub(super) struct ArtifactPane {
    pub server: Server,
    /// Shows this version of it (None: the latest).
    pub pick: Box<dyn Fn(Option<i64>)>,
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
    body: RefCell<Option<Rc<Drawn>>>,
    sources: RefCell<Sources>,
    /// How many times each input has been typed in, by its id.
    typed: RefCell<HashMap<String, u64>>,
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
            ui: self, title, subtitle, versions, restore, scroller, shown: RefCell::default(), body: RefCell::default(),
            sources: RefCell::default(), typed: RefCell::default(), listing: Cell::default(),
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
    /// drawn again, and only new sources run; shown again as it was, it stays as it's been used.
    pub(super) fn show(self: &Rc<Self>, page: ArtifactPage) {
        let before = self.shown.replace(Some(page.clone()));
        if before.as_ref() == Some(&page) {
            return;
        }
        self.title.set_label(&page.title);
        self.subtitle.set_label(&page.subtitle);
        self.subtitle.set_visible(!page.subtitle.is_empty());
        self.list_versions(&page);
        self.restore.set_visible(!page.latest());

        let latest = page.latest();
        let same = before.is_some_and(|before| before.slug == page.slug && if latest { before.latest() } else { before.version == page.version });
        if !same {
            self.sources.borrow_mut().open(page.data.clone());
            self.draw(page.body, latest);
            self.run(Due::All);
        } else if latest && let Some(drawn) = self.drawn() {
            let data = {
                let mut sources = self.sources.borrow_mut();
                sources.define(page.data);
                sources.data()
            };
            drawn.put(page.body, data);
            self.run(Due::New);
        }
    }

    /// Runs the sources again of the artifact shown, if that's [slug].
    pub(super) fn refresh(self: &Rc<Self>, slug: Option<&str>) {
        if self.shown.borrow().as_ref().map(|page| page.slug.as_str()) == slug {
            self.run(Due::All);
        }
    }

    fn drawn(&self) -> Option<Rc<Drawn>> {
        self.body.borrow().clone()
    }

    /// Runs the sources [due], and shows what each gives, if it's still its latest run then.
    fn run(self: &Rc<Self>, due: Due) {
        let Some(drawn) = self.drawn() else { return };
        let started = self.sources.borrow_mut().start(due, &drawn.values());
        if started.is_empty() {
            return;
        }
        let data = self.sources.borrow().data();
        drawn.feed(data, None);
        for Run { name, number, action, given } in started {
            let ran = self.ui.server.act(&action, given);
            glib::spawn_future_local(glib::clone!(#[weak(rename_to = view)] self, async move {
                let gave = ran.await.and_then(|printed| serde_json::from_str(&printed).map_err(|e| format!("what it printed isn't JSON: {e}")));
                let reloaded = gave.is_ok();
                let data = {
                    let mut sources = view.sources.borrow_mut();
                    if !sources.ran(&name, number, gave) { return; }
                    sources.data()
                };
                if let Some(drawn) = view.drawn() {
                    drawn.feed(data, reloaded.then_some(&name));
                }
            }));
        }
    }

    /// The values of the components [ids] have changed: what's run with them is again, once any [typing] rests.
    fn changed(self: &Rc<Self>, ids: &[String], typing: bool) {
        for id in ids {
            let times = {
                let mut typed = self.typed.borrow_mut();
                let times = typed.entry(id.clone()).or_default();
                *times += 1;
                *times
            };
            if !typing {
                self.run(Due::With(id));
                continue;
            }
            let id = id.clone();
            glib::timeout_add_local_once(TYPED, glib::clone!(#[weak(rename_to = view)] self, move || {
                let rests = view.typed.borrow().get(&id) == Some(&times);
                if rests { view.run(Due::With(&id)); }
            }));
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
    fn draw(self: &Rc<Self>, body: Layout, latest: bool) {
        let data = self.sources.borrow().data();
        let (widget, drawn) = json_blocks_gtk::draw_layout(body, data, &self.host());
        self.body.replace(Some(drawn));
        widget.set_sensitive(latest);
        widget.set_valign(gtk::Align::Start);
        let content = gtk::Box::builder().css_classes(["artifact-body"]).build();
        content.append(&widget);
        self.scroller.set_child(Some(&Column::new(&content)));
        self.scroller.vadjustment().set_value(0.0);
    }

    /// What using the artifact does, which leaves it as it's kept: submitting choices sends the answer as the
    /// user's command, and an action runs, then the sources again if it succeeds.
    fn host(self: &Rc<Self>) -> Rc<Host> {
        let server = self.ui.server.clone();
        Rc::new(Host {
            theme: theme::blocks(),
            done: Box::new(|_, _| {}),
            choose: Box::new(glib::clone!(#[strong] server, move |_, _, answer| {
                let (server, answer) = (server.clone(), answer.to_string());
                glib::spawn_future_local(async move {
                    let conversation = server.services.open.shown();
                    server.send_command(conversation.as_deref(), &answer, crate::services::Source::Typed).await;
                });
            })),
            act: Box::new(glib::clone!(#[weak(rename_to = view)] self, move |action, given, outcome| {
                let ran = server.act(action, given);
                let drawn = view.drawn().as_ref().map(Rc::downgrade);
                glib::spawn_future_local(glib::clone!(#[weak] view, async move {
                    let how = ran.await.map(|_| ());
                    let succeeded = how.is_ok();
                    outcome(how);
                    // Another may be open by then.
                    let still = drawn.and_then(|drawn| drawn.upgrade()).zip(view.drawn()).is_some_and(|(was, now)| Rc::ptr_eq(&was, &now));
                    if succeeded && still { view.run(Due::All); }
                }));
            })),
            slot: Box::new(|_, _| {}),
            changed: Box::new(glib::clone!(#[weak(rename_to = view)] self, move |ids, typing| view.changed(ids, typing))),
        })
    }
}
