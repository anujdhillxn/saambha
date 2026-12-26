//! Draws a message's components for a host. Text in them is markdown.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use json_blocks::{Component, Slot, State, Theme};

use crate::node::{Node, Place};
use crate::reuse::Child;

/// A check was ticked: its path among the components drawn (see saved::set_done) and whether it's done now.
pub type OnDone = Box<dyn Fn(&[usize], bool)>;
/// Choices were submitted: their path among the components drawn (see saved::choose) and the options chosen.
pub type OnChoose = Box<dyn Fn(&[usize], &[String])>;
/// An action was triggered: its name and what it's given (see Handler).
pub type OnAct = Box<dyn Fn(&str, serde_json::Value)>;
/// A slot was drawn: it, and the handle to refill it by.
pub type OnSlot = Box<dyn Fn(&Slot, SlotHandle)>;

/// What components are drawn for: how they look, and what they do when they're used.
pub struct Host {
    pub theme: Theme,
    pub done: OnDone,
    pub choose: OnChoose,
    pub act: OnAct,
    pub slot: OnSlot,
}

/// A message while it's drawn.
pub(crate) struct Message {
    pub host: Rc<Host>,
    pub state: State,
}

/// A slot while it's drawn.
pub struct SlotHandle {
    within: glib::WeakRef<gtk::Box>,
    path: Vec<usize>,
    message: Rc<Message>,
    shown: RefCell<Node>,
}

impl SlotHandle {
    /// The handle of the slot at [place], drawn as [shown] in [within].
    pub(crate) fn new(within: &gtk::Box, place: &Place, shown: Node) -> SlotHandle {
        SlotHandle { within: within.downgrade(), path: place.path(), message: place.message().clone(), shown: RefCell::new(shown) }
    }

    /// Its path among the components drawn (see saved::refill).
    pub fn path(&self) -> &[usize] {
        &self.path
    }

    /// Shows what [slot] holds in its place, changing only the widgets of what differs from what it shows.
    pub fn refill(&self, slot: &Slot) {
        let Some(within) = self.within.upgrade() else { return };
        let Some(was) = self.message.state.refill(&self.path, slot.clone()) else { return };
        self.shown.borrow_mut().replace(Child::Component(&was), Child::Component(&slot.snapshot), &within);
    }

    /// Calls [gone] once it's no longer drawn.
    pub fn connect_gone(&self, gone: impl Fn() + 'static) {
        if let Some(within) = self.within.upgrade() {
            within.connect_destroy(move |_| gone());
        }
    }
}

/// [component] as a widget, as wide as it's given.
pub fn draw(component: &Component, host: &Rc<Host>) -> gtk::Widget {
    let message = Message { host: host.clone(), state: State::new(component) };
    let root = Node::new(Child::Component(component), Place::root(Rc::new(message))).widget;
    root.add_css_class("ui");
    root.set_halign(gtk::Align::Fill);
    root.set_hexpand(true);
    root
}
