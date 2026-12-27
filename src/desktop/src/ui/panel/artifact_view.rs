//! An artifact in the main pane, in place of the conversation: its title, subtitle and versions over its
//! body, which is changed in place as the artifact is saved again and its data comes (see json_blocks::Sources).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;
use json_blocks::{Data, DataHost, Layout, Local, ProviderRegistry, Providing, Sources, Values};
use json_blocks_gtk::{Drawn, Host};

use crate::ui::column::Column;
use crate::ui::component::{Component, Scope};
use crate::ui::icon;
use crate::ui::server::Server;
use crate::ui::theme;
use crate::ui::view::ArtifactPage;

use super::widgets::fitted;

/// Inputs and panel callbacks for mounting the artifact view.
pub(super) struct ArtifactPane {
    pub server: Server,
    /// Whether the chat is open.
    pub open: Rc<Cell<bool>>,
    /// Shows this version of it (None: the latest).
    pub pick: Box<dyn Fn(Option<i64>)>,
    /// Whether the chat beside it is open at first, and what opens it, or puts it away.
    pub chatting: bool,
    pub chat: Box<dyn Fn(bool)>,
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
    sources: Rc<Sources>,
    /// Whether the versions are being listed, which picks none.
    listing: Cell<bool>,
}

impl Component<Rc<ArtifactView>> for ArtifactPane {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Rc<ArtifactView>) {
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
        let chat = gtk::ToggleButton::builder().child(&icon::new(icon::CHATS)).css_classes(["icon"]).valign(gtk::Align::Start)
            .tooltip_text("Chat").active(self.chatting).build();
        chat.update_property(&[gtk::accessible::Property::Label("Chat")]);
        named.append(&chat);
        let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["artifact-head"]).spacing(theme::SPACE_XS).build();
        head.append(&named);
        head.append(&subtitle);
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["artifact-view"]).build();
        root.append(&Column::new(&head));
        root.append(&scroller);

        let view = Rc::new_cyclic(|view| ArtifactView {
            sources: Sources::new(Providers { view: view.clone(), server: self.server.clone() }),
            ui: self, title, subtitle, versions, restore, scroller, shown: RefCell::default(), body: RefCell::default(),
            listing: Cell::default(),
        });
        scope.defer(glib::clone!(#[weak] view, move || view.closed()));
        view.versions.connect_selected_notify(glib::clone!(#[weak] view, move |versions| {
            if view.listing.get() { return; }
            let at = versions.selected() as usize;
            let picked = view.shown.borrow().as_ref().and_then(|page| page.versions.get(at).copied());
            if let Some(picked) = picked { (view.ui.pick)((at > 0).then_some(picked)); }
        }));
        chat.connect_toggled(glib::clone!(#[weak] view, move |chat| (view.ui.chat)(chat.is_active())));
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
            self.sources.open(page.data);
            self.draw(page.body, latest);
            if self.ui.open.get() { self.sources.shown(); }
        } else if latest && let Some(drawn) = self.drawn() {
            self.sources.define(page.data);
            drawn.put(page.body, self.sources.data());
            self.sources.start_new();
        }
    }

    /// Runs the sources again of the artifact shown, and its streams that have finished, if that's [slug].
    pub(super) fn refresh(self: &Rc<Self>, slug: Option<&str>) {
        if self.shown.borrow().as_ref().map(|page| page.slug.as_str()) == slug {
            self.sources.refresh();
        }
    }

    /// Runs its sources and streams again, as the chat opens with it showing.
    pub(super) fn reopened(self: &Rc<Self>) {
        self.sources.shown();
    }

    /// Stops its streams, as the chat closes: nothing runs till it opens again.
    pub(super) fn closed(&self) {
        self.sources.gone();
    }

    fn drawn(&self) -> Option<Rc<Drawn>> {
        self.body.borrow().clone()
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
        let (widget, drawn) = json_blocks_gtk::draw_layout(body, self.sources.data(), &self.host());
        self.body.replace(Some(drawn));
        widget.set_sensitive(latest);
        widget.set_valign(gtk::Align::Start);
        let content = gtk::Box::builder().css_classes(["artifact-body"]).build();
        content.append(&widget);
        self.scroller.set_child(Some(&Column::new(&content)));
        self.scroller.vadjustment().set_value(0.0);
    }

    /// What using the artifact does, which leaves it as it's kept: submitting choices sends the answer as the
    /// user's command in its conversation, and an action runs, then the sources again if it succeeds.
    fn host(self: &Rc<Self>) -> Rc<Host> {
        let server = self.ui.server.clone();
        Rc::new(Host {
            theme: theme::blocks(),
            done: Box::new(|_, _| {}),
            choose: Box::new(glib::clone!(#[strong] server, #[weak(rename_to = view)] self, move |_, _, answer| {
                let conversation = view.shown.borrow().as_ref().map(|page| page.conversation.clone());
                let (server, answer) = (server.clone(), answer.to_string());
                glib::spawn_future_local(async move { server.send_command(conversation.as_deref(), &answer, crate::services::Source::Typed).await });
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
                    if succeeded && still { view.sources.acted(); }
                }));
            })),
            slot: Box::new(|_, _| {}),
            changed: Box::new(glib::clone!(#[weak(rename_to = view)] self, move |ids, typing| view.sources.changed(ids, typing))),
        })
    }
}

/// What [view]'s sources run and show with: the skills' data providers, on the server's runtime.
struct Providers {
    view: Weak<ArtifactView>,
    server: Server,
}

impl Providers {
    fn drawn(&self) -> Option<Rc<Drawn>> {
        self.view.upgrade()?.drawn()
    }
}

impl DataHost for Providers {
    fn providers(&self) -> ProviderRegistry {
        self.server.services.providers()
    }

    fn run(&self, providing: Providing) -> Local<Result<(), String>> {
        self.server.provide(providing)
    }

    fn spawn(&self, task: Local<()>) {
        glib::spawn_future_local(task);
    }

    fn sleep(&self, time: Duration) -> Local<()> {
        Box::pin(glib::timeout_future(time))
    }

    fn values(&self) -> Values {
        self.drawn().map(|drawn| drawn.values()).unwrap_or_default()
    }

    fn show(&self, data: Data, reloaded: Option<&str>) {
        if let Some(drawn) = self.drawn() {
            drawn.feed(data, reloaded);
        }
    }
}
