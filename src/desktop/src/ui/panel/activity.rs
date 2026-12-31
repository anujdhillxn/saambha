//! A conversation's activity. Live, below its messages: the steps the agent takes, its notes between them and
//! what it's doing; what stays from one update to the next keeps its widgets, and so what's selected in them.
//! Then the steps each reply took, folded away with it.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib, graphene, pango};

use crate::agent::{ToolUse, Usage};
use crate::status::{Step, Work};
use crate::ui::{chat, icon, theme, working};

use super::faded_label::FadedLabel;
use super::listing::working_rows;
use super::reveal::{Reveal, controls_shown};
use super::widgets::{copy, icon_button};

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
    root: gtk::Box,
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
            above = Some(row.root.clone().upcast());
            rows.push(row);
        }
        before.iter().for_each(|gone| self.root.remove(&gone.root));
        self.root.set_visible(!rows.is_empty());
    }

    /// A reply's [steps], folded into one line that opens to list them.
    pub fn taken(&self, steps: Vec<ToolUse>, usage: Option<&Usage>) -> gtk::Expander {
        let count = match steps.len() {
            1 => "1 step".to_string(),
            n => format!("{n} steps"),
        };
        let label = gtk::Box::builder().hexpand(true).build();
        label.append(&gtk::Label::builder().label(count).hexpand(true).xalign(0.0).build());
        if let Some(usage) = usage {
            label.append(&gtk::Label::builder().label(chat::duration(usage)).tooltip_text(chat::took(usage)).build());
        }
        let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XS).margin_top(theme::SPACE_S).build();
        let folded = gtk::Expander::builder().label_widget(&label).child(&list).css_classes(["steps"]).build();
        // Listed once it's opened, as a long chat has many.
        let (steps, command) = (RefCell::new(steps), self.command.clone());
        folded.connect_expanded_notify(move |_| for ToolUse { what, command: whole } in steps.take() {
            list.append(&Row::new(Step { note: false, what, command: whole, done: true }, &command).root);
        });
        folded
    }
}

/// Whether [now] is the row [before] was, later on: a step may be done since, and a note longer.
fn continues(before: &Step, now: &Step) -> bool {
    before.note == now.note && before.command == now.command
        && if now.note { now.what.starts_with(&before.what) } else { now.what == before.what }
}

fn text(what: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(what).xalign(0.0).selectable(true).build();
    // One removed with some of it selected while its window is hidden stays the display's selection, and the
    // next selection made then crashes GTK 4.14.
    label.connect_destroy(|label| label.select_region(0, 0));
    label
}

impl Row {
    fn new(step: Step, shown: &Rc<glib::WeakRef<gtk::Popover>>) -> Row {
        let text = text(&step.what);
        let root = gtk::Box::builder().spacing(theme::GAP).build();
        if !step.note {
            root.append(&step_mark(step.done));
        }
        let shown_text = FadedLabel::new(&text);
        shown_text.set_hexpand(true);
        root.append(&shown_text);
        let reveal = Reveal::on(&root);
        root.append(&copy_button(&reveal, &text, step.command.clone()));
        if let Some(command) = &step.command {
            reveal_on_hover(&root, &reveal, command, shown);
        }
        Row { step, root, text }
    }

    fn update(&mut self, step: Step) {
        if step.what != self.step.what {
            set_keeping_selection(&self.text, &step.what);
        }
        if step.done != self.step.done {
            self.root.remove(&self.root.first_child().expect("its mark"));
            self.root.prepend(&step_mark(step.done));
        }
        self.step = step;
    }
}

/// A step's mark: a check once it's done, the working indicator while it runs. All share one width, so the
/// steps' text lines up.
fn step_mark(done: bool) -> gtk::CenterBox {
    let mark: gtk::Widget = match done {
        true => icon::new(icon::DONE).upcast(),
        false => working::indicator().upcast(),
    };
    if done {
        mark.add_css_class("done");
    }
    gtk::CenterBox::builder().center_widget(&mark).width_request(theme::ICON).valign(gtk::Align::Start).build()
}

/// The *Copy* button of a row, of its whole [command] or else its [text], shown by [reveal] in room that's
/// always kept for it.
fn copy_button(reveal: &Rc<Reveal>, text: &gtk::Label, command: Option<String>) -> gtk::Box {
    let button = icon_button(icon::COPY, "Copy");
    button.add_css_class("copy");
    button.set_focus_on_click(false); // what's typed next goes on to the input
    button.update_property(&[gtk::accessible::Property::Label("Copy")]);
    button.connect_clicked(glib::clone!(#[weak] text, move |button| copy(button, command.as_deref().unwrap_or(&text.text()))));
    reveal.then(glib::clone!(#[weak] button, move |row| button.set_visible(controls_shown(row))));
    let room = gtk::Box::builder().width_request(theme::ICON).valign(gtk::Align::Start).build();
    room.append(&button);
    room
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
/// the one [shown] before, and tells [reveal] of it.
fn reveal_on_hover(row: &gtk::Box, reveal: &Rc<Reveal>, command: &str, shown: &Rc<glib::WeakRef<gtk::Popover>>) {
    let (command, shown) = (command.to_string(), shown.clone());
    let built = Rc::new(OnceCell::<(gtk::Popover, gtk::Label)>::new());
    let following = Rc::new(Cell::new(false));
    let hover = gtk::EventControllerMotion::new();
    hover.connect_enter(glib::clone!(#[weak] row, #[weak] reveal, move |_, _, _| {
        if following.replace(true) { return }
        glib::timeout_add_local_once(HOVER, glib::clone!(#[weak] row, #[weak] reveal, #[strong] built, #[strong] following, #[strong] shown, #[strong] command, move || {
            if !pointed_at(&row) {
                following.set(false);
                return;
            }
            let (popover, text) = built.get_or_init(|| command_popover(&row, &reveal, &command));
            if let Some(other) = shown.upgrade().filter(|other| other != popover) {
                other.popdown();
            }
            shown.set(Some(popover));
            reveal.set(|row| row.open = true);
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

fn command_popover(row: &gtk::Box, reveal: &Rc<Reveal>, command: &str) -> (gtk::Popover, gtk::Label) {
    let text = text(command);
    let (_, whole, _, _) = text.measure(gtk::Orientation::Horizontal, -1);
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).width_request(whole.min(row.width()))
        .propagate_natural_height(true).max_content_height(theme::MODEL_LIST_HEIGHT).child(&FadedLabel::new(&text)).build();
    // autohide=false leaves the pointer to the rows, and the keyboard where it is till the command's clicked.
    let popover = gtk::Popover::builder().child(&scroll).css_classes(["command"]).position(gtk::PositionType::Bottom)
        .halign(gtk::Align::Start).autohide(false).has_arrow(false).build();
    popover.set_parent(row);
    row.connect_destroy(glib::clone!(#[weak] popover, move |_| popover.unparent()));
    row.connect_unmap(glib::clone!(#[weak] popover, move |_| popover.popdown()));
    popover.connect_closed(glib::clone!(#[weak] text, #[weak] reveal, move |_| {
        text.select_region(0, 0);
        reveal.set(|row| row.open = false);
    }));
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
