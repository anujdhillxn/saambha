//! The bar above the chat beside an artifact: which of the artifact's conversations it shows, a new one, and those
//! linked to it from Conversations.

use gtk::pango;

use crate::ui::view::{Kind, Listing, SideChat};

use super::*;
use super::widgets::{bar, clear, fitted, icon_button, menu_item};

/// Panel callbacks for mounting the bar, each given a conversation if it's about one.
pub(super) struct SideChatBar {
    pub pick: Box<dyn Fn(&str)>,
    pub new: Box<dyn Fn()>,
    pub link: Box<dyn Fn(&str)>,
    pub unlink: Box<dyn Fn(&str)>,
}

/// The panel's handle for listing the open artifact's conversations.
pub(super) struct Switcher {
    ui: SideChatBar,
    bar: gtk::Box,
    chats: gtk::DropDown,
    /// Blocked while the conversations are listed, as GTK's selection changes then too.
    picked: glib::SignalHandlerId,
    listed: RefCell<Vec<SideChat>>,
    shown: RefCell<Option<String>>,
    linkable: RefCell<Vec<(String, String)>>,
    menu: gtk::Popover,
    offered: gtk::Box,
}

impl Component<Rc<Switcher>> for SideChatBar {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Rc<Switcher>) {
        let chats = gtk::DropDown::builder().factory(&titles()).tooltip_text("Switch chat").hexpand(true).build();
        chats.update_property(&[gtk::accessible::Property::Label("Chat switcher")]);
        let new = icon_button(icon::NEW, "New chat");
        let link = icon_button(icon::LINK, "Link");
        for (button, name) in [(&new, "New chat"), (&link, "Link")] {
            button.update_property(&[gtk::accessible::Property::Label(name)]);
        }
        let offered = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true)
            .width_request(theme::SIDEBAR_WIDTH).max_content_height(theme::MODEL_LIST_HEIGHT).child(&offered).build();
        let menu = gtk::Popover::builder().child(&scroll).css_classes(["menu"]).position(gtk::PositionType::Bottom)
            .halign(gtk::Align::End).has_arrow(false).build();
        menu.set_parent(&link);
        scope.defer(glib::clone!(#[strong] menu, move || menu.unparent()));
        let bar = bar(&[chats.clone().upcast(), new.clone().upcast(), link.clone().upcast()]);
        bar.set_visible(false);

        let switcher = Rc::new_cyclic(|switcher: &std::rc::Weak<Switcher>| Switcher {
            picked: chats.connect_selected_notify(glib::clone!(#[strong] switcher, move |chats| {
                let Some(switcher) = switcher.upgrade() else { return };
                let session = switcher.listed.borrow().get(chats.selected() as usize).map(|chat| chat.session.clone());
                if let Some(session) = session { (switcher.ui.pick)(&session); }
            })),
            ui: self, bar: bar.clone(), chats, listed: RefCell::default(), shown: RefCell::default(), linkable: RefCell::default(), menu, offered,
        });
        new.connect_clicked(glib::clone!(#[weak] switcher, move |_| (switcher.ui.new)()));
        link.connect_clicked(glib::clone!(#[weak] switcher, move |_| {
            switcher.offer();
            switcher.menu.popup();
        }));
        (bar.upcast(), switcher)
    }
}

impl Switcher {
    /// Lists [chats], the open artifact's conversations (none if none is open, when the bar goes), [shown] picked,
    /// and offers the others of the user's own [conversations] to link; but none that's [hidden].
    pub(super) fn update(&self, shown: Option<&str>, mut chats: Vec<SideChat>, conversations: &[Listing], hidden: impl Fn(&str) -> bool) {
        self.bar.set_visible(!chats.is_empty());
        if chats.is_empty() {
            self.menu.popdown();
            return;
        }
        chats.retain(|chat| !hidden(&chat.session));
        self.linkable.replace(conversations.iter().filter(|c| c.kind == Kind::Own && !hidden(&c.session) && !chats.iter().any(|chat| chat.session == c.session))
            .map(|c| (c.session.clone(), c.title.clone())).collect());
        self.shown.replace(shown.map(String::from));
        let at = chats.iter().position(|chat| Some(chat.session.as_str()) == shown);
        self.chats.block_signal(&self.picked);
        // Listed again only if they differ, which keeps the list open otherwise.
        if *self.listed.borrow() != chats {
            self.chats.set_model(Some(&gtk::StringList::new(&chats.iter().map(|chat| chat.title.as_str()).collect::<Vec<_>>())));
            self.listed.replace(chats);
        }
        self.chats.set_selected(at.map_or(gtk::INVALID_LIST_POSITION, |at| at as u32));
        self.chats.unblock_signal(&self.picked);
    }

    fn offer(self: &Rc<Self>) {
        clear(&self.offered);
        let shown = self.listed.borrow().iter().find(|chat| Some(&chat.session) == self.shown.borrow().as_ref()).cloned();
        if let Some(chat) = shown.filter(|chat| chat.linked) {
            let unlink = menu_item(icon::CLOSE, "Unlink", "Take this conversation off the artifact, without deleting it");
            self.on_pick(&unlink, move |switcher| (switcher.ui.unlink)(&chat.session));
        }
        let linkable = self.linkable.borrow();
        if linkable.is_empty() {
            self.offered.append(&gtk::Label::builder().label("No conversations to link").css_classes(["empty"]).build());
        }
        for (session, title) in linkable.iter() {
            let label = fitted(gtk::Label::builder().label(title).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
            let item = gtk::Button::builder().child(&label).css_classes(["item"]).tooltip_text(title).build();
            item.update_property(&[gtk::accessible::Property::Label(title)]);
            let session = session.clone();
            self.on_pick(&item, move |switcher| (switcher.ui.link)(&session));
        }
    }

    fn on_pick(self: &Rc<Self>, item: &gtk::Button, act: impl Fn(&Rc<Self>) + 'static) {
        item.connect_clicked(glib::clone!(#[weak(rename_to = switcher)] self, move |_| {
            switcher.menu.popdown();
            act(&switcher);
        }));
        self.offered.append(item);
    }
}

fn titles() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let item = |item: &glib::Object| item.downcast_ref::<gtk::ListItem>().expect("a list item").clone();
    factory.connect_setup(move |_, object| {
        item(object).set_child(Some(&fitted(gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build())));
    });
    factory.connect_bind(move |_, object| {
        let item = item(object);
        let title = item.item().and_downcast::<gtk::StringObject>().expect("a title");
        item.child().and_downcast::<gtk::Label>().expect("its label").set_label(&title.string());
    });
    factory
}
