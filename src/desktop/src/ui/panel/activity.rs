//! The live activity below a conversation's messages: the steps the agent takes, its notes between them and
//! what it's doing. What stays from one update to the next keeps its widgets, and so what's selected in them.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib, graphene, pango};

use crate::status::{Step, Work};
use crate::ui::theme;

use super::listing::working_rows;
use super::widgets::{fitted, refill, step_mark};

/// How long the pointer rests on a description before its command shows, and is away before it goes: enough
/// to cross from one to the other.
const HOVER: Duration = Duration::from_millis(300);

pub(super) struct LiveActivity {
    pub root: gtk::Box,
    rows: RefCell<Vec<Row>>,
    /// The command last shown, as only one shows at a time.
    command: Rc<glib::WeakRef<gtk::Popover>>,
}

struct Row {
    step: Step,
    root: gtk::Widget,
    text: gtk::Label,
}

impl Default for LiveActivity {
    fn default() -> LiveActivity {
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        LiveActivity { root, rows: RefCell::default(), command: Rc::default() }
    }
}

impl LiveActivity {
    /// Lists the steps of [work] as the agent takes them, plus a row for the current task (e.g. "Thinking" or
    /// "Compacting") while neither a tool nor a draft ([drafting]) is active.
    pub fn show(&self, work: Option<&Work>, drafting: bool) {
        let steps = working_rows(work, drafting);
        let mut rows = self.rows.borrow_mut();
        if rows.iter().map(|row| &row.step).eq(&steps) {
            return;
        }
        if rows.is_empty() {
            refill(&self.root);
        }
        let mut before = std::mem::take(&mut *rows);
        let mut above: Option<gtk::Widget> = None;
        for step in steps {
            let row = match before.iter().position(|row| continues(&row.step, &step)) {
                Some(at) => {
                    before.drain(..at).for_each(|gone| self.root.remove(&gone.root));
                    let mut row = before.remove(0);
                    row.update(step);
                    row
                }
                None => {
                    let row = Row::new(step, &self.command);
                    self.root.insert_child_after(&row.root, above.as_ref());
                    row
                }
            };
            above = Some(row.root.clone());
            rows.push(row);
        }
        before.iter().for_each(|gone| self.root.remove(&gone.root));
        self.root.set_visible(!rows.is_empty());
    }
}

/// Whether [now] is the row [before] was, later on: a step may be done since, and a note longer.
fn continues(before: &Step, now: &Step) -> bool {
    before.note == now.note && before.command == now.command
        && if now.note { now.what.starts_with(&before.what) } else { now.what == before.what }
}

fn text(what: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(what).xalign(0.0).selectable(true).wrap(true).wrap_mode(pango::WrapMode::WordChar).build();
    // One removed with some of it selected while its window is hidden stays the display's selection, and the
    // next selection made then crashes GTK 4.14.
    label.connect_destroy(|label| label.select_region(0, 0));
    label
}

impl Row {
    fn new(step: Step, shown: &Rc<glib::WeakRef<gtk::Popover>>) -> Row {
        let text = fitted(text(&step.what));
        text.set_hexpand(true);
        if step.note {
            return Row { step, root: text.clone().upcast(), text };
        }
        let row = gtk::Box::builder().spacing(theme::GAP).build();
        row.append(&step_mark(step.done));
        row.append(&text);
        if let Some(command) = &step.command {
            reveal_on_hover(&row, command, shown);
        }
        Row { step, root: row.upcast(), text }
    }

    fn update(&mut self, step: Step) {
        if step.what != self.step.what {
            set_keeping_selection(&self.text, &step.what);
        }
        if step.done != self.step.done && let Some(row) = self.root.downcast_ref::<gtk::Box>() {
            row.remove(&row.first_child().expect("its mark"));
            row.prepend(&step_mark(step.done));
        }
        self.step = step;
    }
}

/// Shows [what], which starts with what [label] shows, with the same part of it selected.
fn set_keeping_selection(label: &gtk::Label, what: &str) {
    let selected = label.selection_bounds().map(|(start, end)| {
        // GTK doesn't tell which end a drag holds still: the one away from the pointer.
        match pointer_in(label) {
            Some(at) if (at - start).abs() < (at - end).abs() => (end, start),
            _ => (start, end),
        }
    });
    label.set_label(what);
    if let Some((anchor, moving)) = selected {
        label.select_region(anchor, moving);
    }
}

/// The character of [label] nearest the pointer.
fn pointer_in(label: &gtk::Label) -> Option<i32> {
    let native = label.native()?;
    let (x, y, _) = native.surface()?.device_position(&pointer(label)?)?;
    let (left, top) = native.surface_transform();
    let at = native.compute_point(label, &graphene::Point::new((x - left) as f32, (y - top) as f32))?;
    let (left, top) = label.layout_offsets();
    let units = |length: f32, offset: i32| (length as i32 - offset) * pango::SCALE;
    let (_, byte, _) = label.layout().xy_to_index(units(at.x(), left), units(at.y(), top));
    Some(label.text()[..byte as usize].chars().count() as i32)
}

fn pointer(widget: &impl IsA<gtk::Widget>) -> Option<gdk::Device> {
    widget.display().default_seat()?.pointer()
}

/// Whether the pointer is on [widget]. Asked rather than followed, as GTK may tell of it leaving a popover it's
/// on when that opens beneath it.
fn pointed_at(widget: &impl IsA<gtk::Widget>) -> bool {
    let Some(((Some(surface), x, y), native)) = pointer(widget).map(|pointer| pointer.surface_at_position()).zip(widget.native()) else { return false };
    let (left, top) = native.surface_transform();
    native.surface() == Some(surface) && native.pick(x - left, y - top, gtk::PickFlags::DEFAULT)
        .is_some_and(|at| at == *widget.upcast_ref() || at.is_ancestor(widget))
}

/// Shows [command] whole by [row] while the pointer is on either, or some of it is selected, in place of
/// the one [shown] before.
fn reveal_on_hover(row: &gtk::Box, command: &str, shown: &Rc<glib::WeakRef<gtk::Popover>>) {
    let (command, shown) = (command.to_string(), shown.clone());
    let built = Rc::new(OnceCell::<(gtk::Popover, gtk::Label)>::new());
    let following = Rc::new(Cell::new(false));
    let hover = gtk::EventControllerMotion::new();
    hover.connect_enter(glib::clone!(#[weak] row, move |_, _, _| {
        if following.replace(true) { return }
        glib::timeout_add_local_once(HOVER, glib::clone!(#[weak] row, #[strong] built, #[strong] following, #[strong] shown, #[strong] command, move || {
            if !pointed_at(&row) {
                following.set(false);
                return;
            }
            let (popover, text) = built.get_or_init(|| command_popover(&row, &command));
            if let Some(other) = shown.upgrade().filter(|other| other != popover) {
                other.popdown();
            }
            shown.set(Some(popover));
            popover.popup();
            glib::timeout_add_local(HOVER, glib::clone!(#[weak] row, #[weak] popover, #[weak] text, #[strong] following,
                #[upgrade_or] glib::ControlFlow::Break, move || {
                if popover.is_visible() && text.selection_bounds().is_none() && !pointed_at(&row) && !pointed_at(&popover) {
                    popover.popdown();
                }
                following.set(popover.is_visible());
                if popover.is_visible() { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
            }));
        }));
    }));
    row.add_controller(hover);
}

fn command_popover(row: &gtk::Box, command: &str) -> (gtk::Popover, gtk::Label) {
    let text = text(command);
    let (_, unwrapped, _, _) = text.measure(gtk::Orientation::Horizontal, -1);
    let text = fitted(text);
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).width_request(unwrapped.min(row.width()))
        .propagate_natural_height(true).max_content_height(theme::MODEL_LIST_HEIGHT).child(&text).build();
    // autohide=false leaves the pointer to the rows, and the keyboard where it is till the command's clicked.
    let popover = gtk::Popover::builder().child(&scroll).css_classes(["command"]).position(gtk::PositionType::Bottom)
        .halign(gtk::Align::Start).autohide(false).has_arrow(false).build();
    popover.set_parent(row);
    row.connect_destroy(glib::clone!(#[weak] popover, move |_| popover.unparent()));
    row.connect_unmap(glib::clone!(#[weak] popover, move |_| popover.popdown()));
    popover.connect_closed(glib::clone!(#[weak] text, move |_| text.select_region(0, 0)));
    close_on_click_elsewhere(&popover);
    (popover, text)
}

/// A selection keeps [popover] open once the pointer has gone, till a click elsewhere.
fn close_on_click_elsewhere(popover: &gtk::Popover) {
    let listening = Rc::new(RefCell::new(None::<(gtk::Root, gtk::GestureClick)>));
    popover.connect_map(glib::clone!(#[strong] listening, move |popover| {
        let root = popover.root().expect("a shown popover's window");
        let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        click.connect_pressed(glib::clone!(#[weak] popover, move |click, _, _, _| {
            if click.current_event().is_some_and(|event| event.surface() != popover.surface()) {
                popover.popdown();
            }
        }));
        root.add_controller(click.clone());
        listening.replace(Some((root, click)));
    }));
    popover.connect_unmap(move |_| if let Some((root, click)) = listening.take() {
        root.remove_controller(&click);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // CHAT-5
    #[test]
    fn a_row_goes_on_as_its_step_ends_or_its_note_grows() {
        let step = |note, what: &str, command: Option<&str>, done| Step { note, what: what.into(), command: command.map(Into::into), done };
        assert!(continues(&step(false, "bash: ls", Some("ls"), false), &step(false, "bash: ls", Some("ls"), true)));
        assert!(continues(&step(true, "Check", None, true), &step(true, "Checking files", None, true)));
        assert!(!continues(&step(false, "bash: ls", None, true), &step(false, "bash: ls -a", None, false)));
        assert!(!continues(&step(false, "Bash: Build", Some("make"), true), &step(false, "Bash: Build", Some("make all"), false)));
        assert!(!continues(&step(false, "Thinking", None, false), &step(true, "Thinking of it", None, true)));
    }
}
