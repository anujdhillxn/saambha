//! Lists that start short: how many of their rows show at first, and the button that shows more of them.

use std::cell::Cell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::ui::theme;

use super::Scope;

/// The most subtasks shown at first under what started them.
const SUBTASKS: usize = 10;

pub(super) fn subtasks_shown(count: usize, loaded: Option<usize>) -> usize {
    count.min(loaded.unwrap_or(SUBTASKS))
}

/// At least one, or a list with no room for a row would seem empty.
fn fitting(count: usize, room: i32, height: impl Fn(usize) -> i32) -> usize {
    let mut taken = 0;
    (0..count).take_while(|&at| {
        taken += height(at);
        at == 0 || taken <= room
    }).count()
}

fn grown(shown: usize, count: usize) -> usize {
    count.min(2 * shown)
}

/// [now] is how many rows show and how many there are, asked on each click as both change under the button.
pub(super) fn show_more(of: &str, now: impl Fn() -> (usize, usize) + 'static, load: impl Fn(usize) + 'static) -> gtk::Button {
    let button = gtk::Button::builder().label("Show more…").css_classes(["show-more"]).halign(gtk::Align::Center).build();
    button.update_property(&[gtk::accessible::Property::Description(of)]);
    button.connect_clicked(move |button| {
        let (shown, count) = now();
        let more = grown(shown, count);
        // The button goes once all show: the keyboard stays by it, on the row above.
        if more == count && button.is_focus() && let Some(root) = button.root() {
            root.child_focus(gtk::DirectionType::TabBackward);
        }
        load(more);
    });
    button
}

pub(super) struct Growing {
    pub button: gtk::Button,
    /// How many rows were asked for, 0 till the button's clicked.
    loaded: Rc<Cell<usize>>,
    /// How many rows show, and how many there are.
    now: Rc<Cell<(usize, usize)>>,
}

impl Growing {
    /// [loaded] is the caller's to keep, as a task's view is built again on every change to its runs.
    pub fn new(of: &str, loaded: Rc<Cell<usize>>, draw: impl Fn() + 'static) -> Growing {
        let now = Rc::new(Cell::new((0, 0)));
        let button = show_more(of, glib::clone!(#[strong] now, move || now.get()), glib::clone!(#[strong] loaded, move |more| {
            loaded.set(more);
            draw();
        }));
        Growing { button, loaded, now }
    }

    /// Never fewer than fit, however few were asked for, so a list made taller has no gap at its end.
    pub fn fit(&self, count: usize, room: i32, height: impl Fn(usize) -> i32) -> usize {
        let shown = self.loaded.get().max(fitting(count, room, height)).min(count);
        self.now.set((shown, count));
        self.button.set_visible(shown < count);
        shown
    }
}

/// Calls [draw] once laid out whenever [scroller]'s height changes: what it shows can't change while it is.
pub(super) fn on_resize(scope: &Scope, scroller: &gtk::ScrolledWindow, draw: impl Fn() + 'static) {
    let (adjustment, draw) = (scroller.vadjustment(), Rc::new(draw));
    scope.listen(&adjustment, adjustment.connect_page_size_notify(move |_| {
        glib::idle_add_local_once(glib::clone!(#[weak] draw, move || draw()));
    }));
}

pub(super) struct GrowingList {
    pub root: gtk::ScrolledWindow,
    growing: Growing,
    /// The height it's shown in, as last laid out; till then, no less than it will be.
    view: Cell<i32>,
}

impl GrowingList {
    pub fn new(scope: &Scope, name: &str, list: &gtk::ListBox, draw: impl Fn() + 'static) -> GrowingList {
        let draw = Rc::new(draw);
        let growing = Growing::new(name, Rc::default(), glib::clone!(#[strong] draw, move || draw()));
        growing.button.set_margin_bottom(theme::LIST_INSET);
        list.set_vexpand(true);
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        content.append(list);
        content.append(&growing.button);
        let root = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&content).build();
        on_resize(scope, &root, move || draw());
        GrowingList { root, growing, view: Cell::new(theme::PANEL_TALLEST) }
    }

    pub fn fit(&self, count: usize, height: impl Fn(usize) -> i32) -> usize {
        if self.root.height() > 0 { self.view.set(self.root.height()); }
        self.growing.fit(count, self.view.get() - theme::LIST_INSET, height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // CHAT-36, TASK-3, TASK-4
    #[test]
    fn as_many_rows_show_at_first_as_fit() {
        assert_eq!(fitting(5, 50, |_| 10), 5);
        assert_eq!(fitting(6, 50, |_| 10), 5);
        assert_eq!(fitting(3, 5, |_| 10), 1, "at least one, however little fits");
        assert_eq!(fitting(0, 50, |_| 10), 0);
        assert_eq!(fitting(8, 50, |at| if at < 2 { 15 } else { 10 }), 4, "headings take room");
    }

    // CHAT-19, CHAT-36, TASK-3, TASK-4, TASK-5
    #[test]
    fn each_click_doubles_what_shows_up_to_all_of_it() {
        assert_eq!(grown(10, 35), 20);
        assert_eq!(grown(20, 35), 35);
        assert_eq!(grown(1, 2), 2);
    }

    // CHAT-19, TASK-5
    #[test]
    fn ten_subtasks_show_at_first() {
        assert_eq!(subtasks_shown(3, None), 3);
        assert_eq!(subtasks_shown(11, None), 10);
        assert_eq!(subtasks_shown(35, Some(20)), 20);
        assert_eq!(subtasks_shown(19, Some(20)), 19, "clamped once one is gone");
    }
}
