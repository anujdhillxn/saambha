//! The buttons on a message of the chat: one bar, below the message under the pointer, or else the one with the
//! keyboard's focus, so none is kept for the others.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::ui::icon;
use super::widgets::{clear, icon_button};

/// How long *Copy* shows it copied.
const COPIED: Duration = Duration::from_millis(1200);

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    Said,
    /// Said, and waiting to run: its id, and why it can't be given to the run going on, if it can't.
    Waiting(u64, Option<String>),
    Reply,
}

#[derive(Clone, PartialEq)]
pub(super) struct Message {
    pub kind: Kind,
    /// Its widgets, down the chat.
    pub widgets: Vec<gtk::Widget>,
    /// The exchange a branch from it ends before, if it can be branched from.
    pub branch: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Act {
    Steer,
    Edit,
    Remove,
    UseAgain,
    Branch,
}

type MessageAt = Box<dyn Fn(&gtk::Widget) -> Option<Message>>;
type DoAct = Box<dyn Fn(Act, &Message)>;

pub(super) struct MessageBar {
    /// Holds the conversation, the part of it in view, and the bar over it.
    pane: gtk::Overlay,
    bar: gtk::Box,
    /// The message the bar is on.
    on: RefCell<Option<Message>>,
    pointer: Cell<Option<(f64, f64)>>,
    /// Whether the focus came by a click, which leaves it behind as the pointer goes: it's not the keyboard's.
    clicked: Cell<bool>,
    /// Whether a press is being handled, so focus moving now moves by it.
    pressing: Cell<bool>,
    /// Whether it's about to look again what it goes on.
    settling: Cell<bool>,
    message_at: MessageAt,
    /// A message as *Copy* takes it.
    text: Box<dyn Fn(&Message) -> String>,
    act: DoAct,
}

impl MessageBar {
    /// Over [pane], whose messages [message_at] tells: *Copy* copies their [text], and the other buttons do [act].
    pub(super) fn new(pane: &gtk::Overlay, message_at: impl Fn(&gtk::Widget) -> Option<Message> + 'static,
                      text: impl Fn(&Message) -> String + 'static, act: impl Fn(Act, &Message) + 'static) -> Rc<MessageBar> {
        let bar = gtk::Box::builder().css_classes(["message-bar"]).visible(false).build();
        pane.add_overlay(&bar);
        let buttons = Rc::new(MessageBar {
            pane: pane.clone(), bar, on: RefCell::default(), pointer: Cell::default(), clicked: Cell::default(), pressing: Cell::default(), settling: Cell::default(),
            message_at: Box::new(message_at), text: Box::new(text), act: Box::new(act),
        });
        buttons.follow_pointer();
        buttons.follow_focus();
        pane.connect_get_child_position(glib::clone!(#[weak] buttons, #[upgrade_or] None, move |_, child| {
            let at = (child == buttons.bar.upcast_ref::<gtk::Widget>()).then(|| buttons.place()).flatten()?;
            Some(gdk::Rectangle::new(at.x().round() as i32, at.y().round() as i32, at.width() as i32, at.height() as i32))
        }));
        buttons
    }

    fn follow_pointer(self: &Rc<Self>) {
        let motion = gtk::EventControllerMotion::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        motion.connect_enter(glib::clone!(#[weak(rename_to = buttons)] self, move |_, x, y| buttons.crossed(Some((x, y)))));
        motion.connect_motion(glib::clone!(#[weak(rename_to = buttons)] self, move |_, x, y| {
            buttons.pointer.set(Some((x, y)));
            buttons.update();
        }));
        motion.connect_leave(glib::clone!(#[weak(rename_to = buttons)] self, move |_| buttons.crossed(None)));
        self.pane.add_controller(motion);
        let press = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        press.connect_pressed(glib::clone!(#[weak(rename_to = buttons)] self, move |_, _, _, _| {
            buttons.clicked.set(true);
            buttons.pressing.set(true);
            // The press moves focus as it's handled, before any idle callback.
            glib::idle_add_local_once(glib::clone!(#[weak] buttons, move || buttons.pressing.set(false)));
        }));
        self.pane.add_controller(press);
    }

    /// The pointer came in at [pointer], or left. GTK goes on up from the widget it left once this is handled, and
    /// crashes if that's a button taken out of the bar meanwhile, so the bar follows after.
    fn crossed(self: &Rc<Self>, pointer: Option<(f64, f64)>) {
        self.pointer.set(pointer);
        glib::idle_add_local_once(glib::clone!(#[weak(rename_to = buttons)] self, move || buttons.update()));
    }

    fn follow_focus(self: &Rc<Self>) {
        // The pane's window changes as the panel is popped out, and back.
        let following: RefCell<Option<(gtk::Root, glib::SignalHandlerId)>> = RefCell::default();
        self.pane.connect_root_notify(glib::clone!(#[weak(rename_to = buttons)] self, move |pane| {
            if let Some((root, handler)) = following.take() {
                root.disconnect(handler);
            }
            *following.borrow_mut() = pane.root().map(|root| {
                let handler = root.connect_notify_local(Some("focus-widget"), glib::clone!(#[weak] buttons, move |_, _| {
                    buttons.clicked.set(buttons.pressing.get());
                    buttons.update();
                }));
                (root, handler)
            });
        }));
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        keys.connect_key_pressed(glib::clone!(#[weak(rename_to = buttons)] self, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
            let moved = match key {
                gdk::Key::Tab => buttons.tab(true),
                gdk::Key::ISO_Left_Tab => buttons.tab(false),
                _ => false,
            };
            if moved { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        }));
        self.pane.add_controller(keys);
    }

    /// Moves the keyboard's focus on ([forward], or back) between a message and its buttons, which come after it,
    /// before the message below: whether it did.
    fn tab(self: &Rc<Self>, forward: bool) -> bool {
        self.clicked.set(false);
        self.update();
        let Some(message) = self.on.borrow().clone() else { return false };
        let Some(focus) = self.focus() else { return false };
        let direction = if forward { gtk::DirectionType::TabForward } else { gtk::DirectionType::TabBackward };
        if focus.is_ancestor(&self.bar) {
            if self.bar.child_focus(direction) {
                return true;
            }
            let last = message.widgets.last().expect("a message has widgets");
            if !forward {
                return last.child_focus(direction);
            }
            return std::iter::successors(last.next_sibling(), |widget| widget.next_sibling()).any(|widget| widget.child_focus(direction));
        }
        let Some(at) = message.widgets.iter().position(|widget| holds(widget, &focus)).filter(|_| forward) else { return false };
        message.widgets[at..].iter().any(|widget| widget.child_focus(direction)) || self.bar.child_focus(direction)
    }

    fn focus(&self) -> Option<gtk::Widget> {
        self.pane.root().and_then(|root| root.focus())
    }

    /// The chat was built anew or moved: once it's laid out, the bar is on what's now under the pointer or focused.
    pub(super) fn settle(self: &Rc<Self>) {
        self.pane.queue_allocate(); // the bar scrolls with its message, in the same frame
        if self.pointer.get().is_none() && self.on.borrow().is_none() || self.settling.replace(true) {
            return;
        }
        let laid_out = Cell::new(false);
        self.pane.add_tick_callback(glib::clone!(#[weak(rename_to = buttons)] self, #[upgrade_or] glib::ControlFlow::Break, move |_, _| {
            if !laid_out.replace(true) {
                return glib::ControlFlow::Continue;
            }
            buttons.settling.set(false);
            buttons.update();
            glib::ControlFlow::Break
        }));
    }

    /// Puts the bar on the message it goes on now, or away.
    fn update(self: &Rc<Self>) {
        let now = self.pointed().or_else(|| self.focused());
        if *self.on.borrow() != now {
            clear(&self.bar);
            if let Some(message) = &now {
                self.fill(message);
            }
            self.bar.set_visible(now.is_some());
            self.on.replace(now);
        }
        self.pane.queue_allocate();
    }

    /// The message under the pointer, or whose buttons are.
    fn pointed(&self) -> Option<Message> {
        let (x, y) = self.pointer.get()?;
        let picked = self.pane.pick(x, y, gtk::PickFlags::INSENSITIVE)?;
        if holds(self.bar.upcast_ref(), &picked) {
            return self.shown();
        }
        (self.message_at)(&picked).or_else(|| {
            // Between the parts of a reply, or on the way from the message to its buttons.
            let point = gtk::graphene::Point::new(x as f32, y as f32);
            self.shown().filter(|on| self.bounds(on).zip(self.place()).is_some_and(|(at, bar)| at.union(&bar).contains_point(&point)))
        })
    }

    /// The message the keyboard's focus is in, or in whose buttons it is.
    fn focused(&self) -> Option<Message> {
        let focus = self.focus().filter(|focus| !self.clicked.get() && focus.is_ancestor(&self.pane))?;
        if holds(self.bar.upcast_ref(), &focus) { self.shown() } else { (self.message_at)(&focus) }
    }

    /// The message the bar is on, if the chat still has it, as it is now.
    fn shown(&self) -> Option<Message> {
        let first = self.on.borrow().as_ref()?.widgets.first()?.clone();
        (self.message_at)(&first)
    }

    /// Where [message] is in the pane, in view or not.
    fn bounds(&self, message: &Message) -> Option<gtk::graphene::Rect> {
        message.widgets.iter().filter_map(|widget| widget.compute_bounds(&self.pane)).reduce(|a, b| a.union(&b))
    }

    /// Where the bar goes: right below the message, at the user's right end and a reply's left.
    fn place(&self) -> Option<gtk::graphene::Rect> {
        let on = self.on.borrow();
        let on = on.as_ref()?;
        let message = self.bounds(on)?;
        let (_, size) = self.bar.preferred_size();
        let (width, height) = (size.width() as f32, size.height() as f32);
        let x = if on.kind == Kind::Reply { message.x() } else { message.x() + message.width() - width };
        Some(gtk::graphene::Rect::new(x, message.y() + message.height(), width, height))
    }

    fn fill(self: &Rc<Self>, message: &Message) {
        match &message.kind {
            Kind::Waiting(_, unsteerable) => {
                let steer = self.add(icon::STEER, "Steer", |buttons, message, _| (buttons.act)(Act::Steer, message));
                steer.set_sensitive(unsteerable.is_none());
                steer.set_tooltip_text(Some(unsteerable.as_deref().unwrap_or("Steer: give it to the run going on")));
                self.add(icon::EDIT, "Edit", |buttons, message, _| (buttons.act)(Act::Edit, message));
                self.add(icon::COPY, "Copy", MessageBar::copy);
                self.add(icon::DELETE, "Remove", |buttons, message, _| (buttons.act)(Act::Remove, message));
            }
            Kind::Said => {
                self.add(icon::COPY, "Copy", MessageBar::copy);
                self.add(icon::USE_AGAIN, "Use again", |buttons, message, _| (buttons.act)(Act::UseAgain, message));
                self.add_branch(message);
            }
            Kind::Reply => {
                self.add(icon::COPY, "Copy", MessageBar::copy);
                self.add_branch(message);
            }
        }
    }

    fn add_branch(self: &Rc<Self>, message: &Message) {
        if message.branch.is_some() {
            self.add(icon::BRANCH, "Branch from here", |buttons, message, _| (buttons.act)(Act::Branch, message));
        }
    }

    /// Adds a button that has [pressed] done to the message the bar is on.
    fn add(self: &Rc<Self>, strokes: icon::Strokes, name: &str, pressed: impl Fn(&MessageBar, &Message, &gtk::Button) + 'static) -> gtk::Button {
        let button = icon_button(strokes, name);
        button.set_focus_on_click(false); // what's typed next goes on to the input
        button.update_property(&[gtk::accessible::Property::Label(name)]);
        button.connect_clicked(glib::clone!(#[weak(rename_to = buttons)] self, move |button| {
            if let Some(message) = buttons.shown() { pressed(&buttons, &message, button) }
        }));
        self.bar.append(&button);
        button
    }

    fn copy(&self, message: &Message, button: &gtk::Button) {
        self.pane.clipboard().set_text(&(self.text)(message));
        button.set_child(Some(&icon::new(icon::DONE)));
        glib::timeout_add_local_once(COPIED, glib::clone!(#[weak] button, move || button.set_child(Some(&icon::new(icon::COPY)))));
    }
}

fn holds(within: &gtk::Widget, widget: &gtk::Widget) -> bool {
    widget == within || widget.is_ancestor(within)
}
