use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::ui::icon;

use super::widgets::clear;

/// What's going on with a conversation's row, which decides which of its controls show.
#[derive(Clone, Copy, Default)]
pub(super) struct RowState {
    hovered: bool,
    /// Whether focus is on the row or one of its controls, moved there by the keyboard: focus a click
    /// leaves behind doesn't keep the controls shown once the pointer goes.
    focused: bool,
    /// Whether the row's popover (its menu, or its command shown whole) is open.
    pub(super) open: bool,
    /// Whether the focus in the row came by a click, so focus coming back to it (as its menu closes,
    /// by a key or not) isn't the keyboard's either; it ends as focus leaves the row or a key moves it.
    clicked: bool,
    /// Whether a press on the row is being handled, so focus coming in now comes by the click.
    pressing: bool,
}

impl RowState {
    /// A press on the row, before it moves focus.
    fn press(&mut self) {
        self.pressing = true;
        if self.focused {
            self.clicked = true;
            self.focused = false;
        }
    }

    /// The press is handled: a click that never brought focus in leaves no mark.
    fn pressed(&mut self) {
        self.pressing = false;
    }

    fn focus_in(&mut self) {
        self.clicked |= self.pressing;
        self.focused = !self.clicked;
    }

    /// Focus leaves the row; while its menu is open it has only gone to the menu.
    fn focus_out(&mut self) {
        self.focused = false;
        self.clicked &= self.open;
    }

    /// A key that moves focus, pressed while focus is in the row: it's the keyboard's from here.
    fn focus_key(&mut self) {
        if !self.open {
            self.clicked = false;
            self.focused = true;
        }
    }
}

/// Whether a row's menu or *Copy* button shows: while the row is pointed at or its popover open, and while the
/// keyboard is on it, so it can be reached without a pointer.
pub(super) fn controls_shown(row: RowState) -> bool {
    row.hovered || row.focused || row.open
}

/// Whether a parent row's subtask toggle shows: while the row is pointed at, its subtasks are listed
/// or one of them runs.
pub(super) fn toggle_shown(row: RowState, expanded: bool, running: bool) -> bool {
    row.hovered || expanded || running
}

type Show = Box<dyn Fn(RowState)>;

/// Follows a row's [RowState], telling its controls whenever it changes.
#[derive(Default)]
pub(super) struct Reveal {
    state: Cell<RowState>,
    shows: RefCell<Vec<Show>>,
}

impl Reveal {
    /// Follows [row], as the pointer and keyboard come and go; the row's controllers keep it.
    pub(super) fn on(row: &impl IsA<gtk::Widget>) -> Rc<Reveal> {
        let reveal = Rc::new(Reveal::default());
        let motion = gtk::EventControllerMotion::new();
        motion.connect_contains_pointer_notify(glib::clone!(#[strong] reveal, move |motion| {
            let hovered = motion.contains_pointer();
            reveal.set(|row| row.hovered = hovered);
        }));
        row.add_controller(motion);
        let click = gtk::GestureClick::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        click.connect_pressed(glib::clone!(#[strong] reveal, move |_, _, _, _| {
            reveal.set(RowState::press);
            // The press moves focus as it's handled, before any idle callback.
            glib::idle_add_local_once(glib::clone!(#[weak] reveal, move || reveal.set(RowState::pressed)));
        }));
        row.add_controller(click);
        // Seen before the key moves focus; a move out of the row then ends it through focus_out.
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        keys.connect_key_pressed(glib::clone!(#[strong] reveal, move |_, key, _, _| {
            use gtk::gdk::Key;
            if [Key::Tab, Key::ISO_Left_Tab, Key::Up, Key::Down, Key::Left, Key::Right].contains(&key) {
                reveal.set(RowState::focus_key);
            }
            glib::Propagation::Proceed
        }));
        row.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        focus.connect_contains_focus_notify(glib::clone!(#[strong] reveal, move |focus| {
            if focus.contains_focus() {
                reveal.set(RowState::focus_in);
            } else {
                reveal.set(RowState::focus_out);
            }
        }));
        row.add_controller(focus);
        reveal
    }

    /// Calls [show] with the row's state, now and whenever it changes.
    pub(super) fn then(&self, show: impl Fn(RowState) + 'static) {
        show(self.state.get());
        self.shows.borrow_mut().push(Box::new(show));
    }

    pub(super) fn set(&self, change: impl FnOnce(&mut RowState)) {
        let mut state = self.state.get();
        change(&mut state);
        self.state.set(state);
        self.changed();
    }

    /// Calls what follows the row again, as something else it goes by changed.
    pub(super) fn changed(&self) {
        for show in self.shows.borrow().iter() {
            show(self.state.get());
        }
    }
}

/// The menu button of a row, called [name], shown by [reveal]. It opens a menu of what [items] then are,
/// without opening the row; a menu is slow to build, so each row's is only once it's first opened.
pub(super) fn row_menu(reveal: &Rc<Reveal>, name: &str, items: impl Fn(&gtk::Popover) -> Vec<gtk::Widget> + 'static) -> gtk::Button {
    let button = gtk::Button::builder().child(&icon::new(icon::MENU)).css_classes(["row-menu"]).tooltip_text(name).build();
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    let built = OnceCell::new();
    button.connect_clicked(glib::clone!(#[weak] reveal, move |button| {
        let (menu, listed) = built.get_or_init(|| menu(button, &reveal));
        clear(listed);
        for item in items(menu) {
            listed.append(&item);
        }
        reveal.set(|row| row.open = true);
        menu.popup();
    }));
    reveal.then(glib::clone!(#[weak] button, move |row| button.set_visible(controls_shown(row))));
    button
}

/// The menu that [button] opens, telling [reveal] when it closes, and what holds its items.
fn menu(button: &gtk::Button, reveal: &Rc<Reveal>) -> (gtk::Popover, gtk::Box) {
    let listed = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    // Below the button and lined up with its right edge, like the models' popup above the model.
    let menu = gtk::Popover::builder().child(&listed).css_classes(["menu"]).position(gtk::PositionType::Bottom)
        .halign(gtk::Align::End).has_arrow(false).build();
    menu.set_parent(button);
    button.connect_destroy(glib::clone!(#[weak] menu, move |_| menu.unparent()));
    menu.connect_closed(glib::clone!(#[weak] reveal, move |_| reveal.set(|row| row.open = false)));
    (menu, listed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rows_menu_shows_while_pointed_at_focused_or_open() {
        let row = |hovered, focused, open| RowState { hovered, focused, open, ..RowState::default() };
        assert!(!controls_shown(row(false, false, false)));
        assert!(controls_shown(row(true, false, false)));
        assert!(controls_shown(row(false, true, false)));
        assert!(controls_shown(row(false, false, true)), "kept while its menu is open, the pointer gone to it");
    }

    #[test]
    fn only_keyboard_focus_keeps_a_rows_controls_shown() {
        let mut row = RowState::default();
        let click = |row: &mut RowState, takes_focus: bool| {
            row.press();
            if takes_focus {
                row.focus_in();
            }
            row.pressed();
        };
        row.focus_in();
        assert!(controls_shown(row), "tabbed into");
        click(&mut row, false);
        row.open = true;
        row.focus_out();
        row.open = false;
        row.focus_in();
        assert!(!controls_shown(row), "focus back from a menu clicked open while tabbed into, closed by a key");
        row.focus_key();
        assert!(controls_shown(row), "tabbed within the clicked row");
        row.focus_out();
        click(&mut row, true);
        assert!(!controls_shown(row), "clicked into");
        row.focus_key();
        assert!(controls_shown(row), "tabbed within the row clicked into");
        click(&mut row, false);
        assert!(!controls_shown(row), "clicked while tabbed into, so off the row it hides");
        row.focus_out();
        let mut row = RowState::default();
        click(&mut row, false);
        row.focus_in();
        assert!(controls_shown(row), "tabbed into after a click there that never took focus");
        let mut row = RowState { open: true, ..RowState::default() };
        click(&mut row, true);
        row.focus_key();
        assert!(!row.focused, "a key in its open menu isn't the row's");
    }

    #[test]
    fn a_parents_subtask_toggle_shows_while_pointed_at_expanded_or_running() {
        let hovered = RowState { hovered: true, ..RowState::default() };
        let focused = RowState { focused: true, open: true, ..RowState::default() };
        assert!(!toggle_shown(RowState::default(), false, false));
        assert!(!toggle_shown(focused, false, false));
        assert!(toggle_shown(hovered, false, false));
        assert!(toggle_shown(RowState::default(), true, false));
        assert!(toggle_shown(RowState::default(), false, true));
    }
}
