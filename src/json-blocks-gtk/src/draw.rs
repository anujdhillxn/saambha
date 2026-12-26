//! Draws a message's components for a host. Text in them is markdown.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gtk::glib;
use gtk::prelude::*;
use json_blocks::{Component, Data, Layout, Slot, State, Theme, Values};

use crate::node::{Node, Place};
use crate::reuse::Child;
use crate::whole::column;

/// A check was ticked: its path among the components drawn (see saved::set_done) and whether it's done now.
pub type OnDone = Box<dyn Fn(&[usize], bool)>;
/// Choices were submitted: their path among the components drawn (see saved::choose) the options chosen,
/// and what that says, as the user's words.
pub type OnChoose = Box<dyn Fn(&[usize], &[String], &str)>;
/// An action was triggered: its name, what it's given (see Handler), and what to call once it's done, which a
/// layout's ticks go by.
pub type OnAct = Box<dyn Fn(&str, serde_json::Value, Outcome)>;
/// Told that an action is done, or why it failed.
pub type Outcome = Box<dyn FnOnce(Result<(), String>)>;
/// Values in a layout changed: their ids, and whether it's by typing, which may go on.
pub type OnChange = Box<dyn Fn(&[String], bool)>;
/// A slot was drawn: it, and the handle to refill it by.
pub type OnSlot = Box<dyn Fn(&Slot, SlotHandle)>;

/// What components are drawn for: how they look, and what they do when they're used.
pub struct Host {
    pub theme: Theme,
    pub done: OnDone,
    pub choose: OnChoose,
    pub act: OnAct,
    pub slot: OnSlot,
    pub changed: OnChange,
}

/// A message while it's drawn.
pub(crate) struct Message {
    pub host: Rc<Host>,
    pub state: State,
    /// Where it's drawn, if it's of a layout.
    drawn: RefCell<Weak<Drawn>>,
}

impl Message {
    fn new(host: &Rc<Host>, state: State) -> Rc<Message> {
        Rc::new(Message { host: host.clone(), state, drawn: RefCell::default() })
    }

    /// Something in it has been used: by [typing], or not. If it's of a layout, it's drawn as that has it now.
    pub fn changed(&self, typing: bool) {
        let drawn = self.drawn.borrow().upgrade();
        if let Some(drawn) = drawn {
            drawn.redraw(typing);
        }
    }
}

/// A layout while it's drawn.
pub struct Drawn {
    message: Rc<Message>,
    within: gtk::Box,
    top: RefCell<Node>,
}

impl Drawn {
    /// What its interactive components hold, by their ids: those that wait for their data aside.
    pub fn values(&self) -> Values {
        self.message.state.values()
    }

    /// Shows [data], the source [reloaded] having given its again, if one has.
    pub fn feed(&self, data: Data, reloaded: Option<&str>) {
        self.message.state.feed(data, reloaded);
        self.redraw(false);
    }

    /// Shows [layout] with [data] in place of the one there.
    pub fn put(&self, layout: Layout, data: Data) {
        self.message.state.put(layout, data);
        self.redraw(false);
    }

    /// Changes only the widgets of what differs, then tells the host of the values that do.
    fn redraw(&self, typing: bool) {
        let Some(redraw) = self.message.state.redraw() else { return };
        if redraw.was != redraw.now {
            self.top.borrow_mut().replace(Child::Component(&redraw.was), Child::Component(&redraw.now), &self.within);
        }
        if !redraw.changed.is_empty() {
            (self.message.host.changed)(&redraw.changed, typing);
        }
    }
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
    let root = Node::new(Child::Component(component), Place::root(Message::new(host, State::new(component)))).widget;
    fill_width(&root);
    root
}

/// [layout] with [data] as a widget, as wide as it's given, and what changes it.
pub fn draw_layout(layout: Layout, data: Data, host: &Rc<Host>) -> (gtk::Widget, Rc<Drawn>) {
    let message = Message::new(host, State::of(layout, data));
    let top = Node::new(Child::Component(&message.state.shown()), Place::root(message.clone()));
    let within = column(0);
    within.append(&top.widget);
    fill_width(within.upcast_ref());
    let drawn = Rc::new(Drawn { message, within: within.clone(), top: RefCell::new(top) });
    drawn.message.drawn.replace(Rc::downgrade(&drawn));
    (within.upcast(), drawn)
}

fn fill_width(root: &gtk::Widget) {
    root.add_css_class("ui");
    root.set_halign(gtk::Align::Fill);
    root.set_hexpand(true);
}
