//! Lists shown a page at a time: how their rows split into pages, and the paginator that steps through them.

use std::cell::{Cell, OnceCell};
use std::ops::Range;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::ui::{icon, theme};

use super::Scope;
use super::widgets::icon_button;

/// The most subtasks shown at a time under what started them.
const SUBTASKS: usize = 10;

/// Which of [count] subtasks show on [page], that page (clamped into range), and how many pages there are.
pub(super) fn subtask_page(count: usize, page: usize) -> (Range<usize>, usize, usize) {
    let pages = count.div_ceil(SUBTASKS).max(1);
    let page = page.min(pages - 1);
    (page * SUBTASKS..count.min((page + 1) * SUBTASKS), page, pages)
}

/// The pages of [count] rows in [whole] pixels, [pager] of which a paginator takes if there's more than one.
/// Each holds as many as fit, at least one; [height] is a row's, given whether it's the first on its page.
fn split(count: usize, whole: i32, pager: i32, height: impl Fn(usize, bool) -> i32) -> Vec<Range<usize>> {
    let fill = |room: i32| {
        let (mut pages, mut start, mut taken) = (Vec::new(), 0, 0);
        for at in 0..count {
            taken += height(at, at == start);
            if at > start && taken > room {
                pages.push(start..at);
                (start, taken) = (at, height(at, true));
            }
        }
        pages.push(start..count);
        pages
    };
    let pages = fill(whole);
    if pages.len() == 1 { pages } else { fill(whole - pager) }
}

/// Previous and Next around which page is shown, hidden while there's only one.
pub(super) struct Paginator {
    pub root: gtk::Box,
    previous: gtk::Button,
    next: gtk::Button,
    place: gtk::Label,
    page: Rc<Cell<usize>>,
    height: OnceCell<i32>,
}

impl Paginator {
    /// Has [turn] show the page picked, counted from 0; [of] is what it pages through.
    pub fn new(of: &str, turn: impl Fn(usize) + 'static) -> Paginator {
        let (turn, page) = (Rc::new(turn), Rc::new(Cell::new(0)));
        let step = |strokes, name: &str, to: fn(usize) -> usize| {
            let button = icon_button(strokes, name);
            button.update_property(&[gtk::accessible::Property::Label(name), gtk::accessible::Property::Description(of)]);
            button.connect_clicked(glib::clone!(#[strong] turn, #[strong] page, move |_| turn(to(page.get()))));
            button
        };
        let previous = step(icon::PREVIOUS, "Previous", |page| page.saturating_sub(1));
        let next = step(icon::NEXT, "Next", |page| page + 1);
        let place = gtk::Label::default();
        let root = gtk::Box::builder().css_classes(["pager"]).spacing(theme::SPACE_XS).halign(gtk::Align::Center).visible(false).build();
        root.append(&previous);
        root.append(&place);
        root.append(&next);
        Paginator { root, previous, next, place, page, height: OnceCell::new() }
    }

    /// Says [page] of [pages] is shown.
    pub fn show(&self, page: usize, pages: usize) {
        self.page.set(page);
        self.place.set_label(&format!("{} / {pages}", page + 1));
        let (first, last) = (page == 0, page + 1 == pages);
        // The keyboard stays here as the button it's on goes insensitive.
        let (on_previous, on_next) = (self.previous.has_focus(), self.next.has_focus());
        self.previous.set_sensitive(!first);
        self.next.set_sensitive(!last);
        if first && on_previous { self.next.grab_focus(); }
        if last && on_next { self.previous.grab_focus(); }
        self.root.set_visible(pages > 1);
    }

    /// The rows to show of [count] on [page], clamped into range, as many as [split] fits in [whole] pixels.
    pub fn fit(&self, page: &Cell<usize>, count: usize, whole: i32, height: impl Fn(usize, bool) -> i32) -> Range<usize> {
        let own = *self.height.get_or_init(|| {
            self.root.set_visible(true); // hidden, it measures nothing
            self.root.measure(gtk::Orientation::Vertical, -1).1
        });
        let mut pages = split(count, whole, own, height);
        page.set(page.get().min(pages.len() - 1));
        self.show(page.get(), pages.len());
        pages.swap_remove(page.get())
    }
}

/// Calls [draw] once laid out whenever [scroller]'s height changes: what it shows can't change while it is.
pub(super) fn on_resize(scope: &Scope, scroller: &gtk::ScrolledWindow, draw: impl Fn() + 'static) {
    let (adjustment, draw) = (scroller.vadjustment(), Rc::new(draw));
    scope.listen(&adjustment, adjustment.connect_page_size_notify(move |_| {
        glib::idle_add_local_once(glib::clone!(#[weak] draw, move || draw()));
    }));
}

/// A sidebar list, scrolled, with its paginator at the bottom.
pub(super) struct Paged {
    pub root: gtk::Box,
    pager: Paginator,
    page: Rc<Cell<usize>>,
    /// The list's height with its paginator's, as last laid out; till then, no less than it will be.
    whole: Cell<i32>,
}

impl Paged {
    /// Holds [list], of [name], and has [draw] draw it again on another page or at another height.
    pub fn new(scope: &Scope, name: &str, list: &gtk::ListBox, draw: impl Fn() + 'static) -> Paged {
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(list).build();
        let (draw, page) = (Rc::new(draw), Rc::new(Cell::new(0)));
        let pager = Paginator::new(name, glib::clone!(#[weak] scroller, #[strong] draw, #[strong] page, move |to| {
            page.set(to);
            scroller.vadjustment().set_value(0.0);
            draw();
        }));
        on_resize(scope, &scroller, move || draw());
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        root.append(&scroller);
        root.append(&pager.root);
        Paged { root, pager, page, whole: Cell::new(theme::PANEL_TALLEST) }
    }

    /// The rows to show of [count], each as tall as [height] says, given whether it's the first on its page.
    pub fn fit(&self, count: usize, height: impl Fn(usize, bool) -> i32) -> Range<usize> {
        if self.root.height() > 0 { self.whole.set(self.root.height()); }
        self.pager.fit(&self.page, count, self.whole.get() - theme::LIST_INSET, height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // CHAT-36, TASK-3, TASK-4
    #[test]
    fn a_page_holds_as_many_rows_as_fit_beside_the_paginator() {
        assert_eq!(split(5, 50, 10, |_, _| 10), vec![0..5; 1], "all fit, so no paginator takes room");
        assert_eq!(split(6, 50, 10, |_, _| 10), [0..4, 4..6]);
        assert_eq!(split(3, 5, 10, |_, _| 10), [0..1, 1..2, 2..3], "at least one, however little fits");
        assert_eq!(split(0, 50, 10, |_, _| 10), vec![0..0; 1]);
    }

    // CHAT-36
    #[test]
    fn a_heading_takes_room_on_its_page() {
        // One pinned, the rest recent, each page starting with its section's heading.
        let height = |at: usize, first: bool| if first || at == 1 { 15 } else { 10 };
        assert_eq!(split(8, 50, 5, height), [0..3, 3..7, 7..8]);
    }

    // CHAT-19, TASK-5
    #[test]
    fn subtasks_come_ten_at_a_time() {
        assert_eq!(subtask_page(10, 0), (0..10, 0, 1));
        assert_eq!(subtask_page(11, 0), (0..10, 0, 2));
        assert_eq!(subtask_page(11, 1), (10..11, 1, 2));
        assert_eq!(subtask_page(10, 1), (0..10, 0, 1), "clamped once one is gone");
    }
}
