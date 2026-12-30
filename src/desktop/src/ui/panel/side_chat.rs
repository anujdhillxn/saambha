//! The bar above the chat beside an artifact: which of the artifact's conversations it shows, and a new one.

use gtk::pango;

use crate::listings::SideChat;

use super::*;
use super::widgets::{bar, fitted, icon_button};

/// Panel callbacks for mounting the bar.
pub(super) struct SideChatBar {
    /// Given the conversation to show.
    pub pick: Box<dyn Fn(&str)>,
    pub new: Box<dyn Fn()>,
}

/// The panel's handle for listing the open artifact's conversations.
pub(super) struct Switcher {
    ui: SideChatBar,
    bar: gtk::Box,
    chats: gtk::DropDown,
    /// Blocked while the conversations are listed, as GTK's selection changes then too.
    picked: glib::SignalHandlerId,
    listed: RefCell<Vec<SideChat>>,
}

impl Component<Rc<Switcher>> for SideChatBar {
    fn build(self, _: Rc<Scope>) -> (gtk::Widget, Rc<Switcher>) {
        let chats = gtk::DropDown::builder().factory(&titles()).tooltip_text("Switch chat").hexpand(true).build();
        chats.update_property(&[gtk::accessible::Property::Label("Chat switcher")]);
        let new = icon_button(icon::NEW, "New chat");
        new.update_property(&[gtk::accessible::Property::Label("New chat")]);
        let bar = bar(&[chats.clone().upcast(), new.clone().upcast()]);
        bar.set_visible(false);

        let switcher = Rc::new_cyclic(|switcher: &std::rc::Weak<Switcher>| Switcher {
            picked: chats.connect_selected_notify(glib::clone!(#[strong] switcher, move |chats| {
                let Some(switcher) = switcher.upgrade() else { return };
                let session = switcher.listed.borrow().get(chats.selected() as usize).map(|chat| chat.session.clone());
                if let Some(session) = session { (switcher.ui.pick)(&session); }
            })),
            ui: self, bar: bar.clone(), chats, listed: RefCell::default(),
        });
        new.connect_clicked(glib::clone!(#[weak] switcher, move |_| (switcher.ui.new)()));
        (bar.upcast(), switcher)
    }
}

impl Switcher {
    /// Lists [chats], the open artifact's conversations (none if none is open, when the bar goes), [shown] picked.
    pub(super) fn update(&self, shown: Option<&str>, chats: Vec<SideChat>) {
        self.bar.set_visible(!chats.is_empty());
        if chats.is_empty() {
            return;
        }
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
