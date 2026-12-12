//! The standard components of a reply (see agent::reply) as widgets in the chat. Text in them is
//! markdown, drawn as the chat draws replies. Labels wrap to the width they're given rather than ask for
//! their text's, so a reply never widens the panel.

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::*;

use crate::agent::reply::{Check, Component, Direction, Item, Tone};
use crate::ui::{markdown, theme, tooltip};

/// Rows of a table or items of a list attached per frame, so a big component never stalls layout.
const CHUNK: usize = 4;

type Deferred = Box<dyn FnOnce(&mut VecDeque<Step>)>;

/// A small piece of a component left to attach, run one per frame so GTK keeps drawing in between.
pub struct Step(Deferred);

impl Step {
    pub fn run(self, pending: &mut VecDeque<Step>) {
        (self.0)(pending);
    }
}

/// A check was ticked: its path in the reply (see reply::set_done) and whether it's done now.
pub type OnDone = Box<dyn Fn(&[usize], bool)>;
/// Choices were submitted: their path in the reply and the options chosen.
pub type OnChoose = Box<dyn Fn(&[usize], &[String])>;

/// What a reply's components do when they're used.
pub struct Actions {
    pub done: OnDone,
    pub choose: OnChoose,
}

/// [component] as a widget, as wide as the chat, built whole.
pub fn widget(component: &Component, actions: &Rc<Actions>) -> gtk::Widget {
    let (root, mut pending) = start(component, actions);
    while let Some(step) = pending.pop_front() {
        step.run(&mut pending);
    }
    root
}

/// [component] as a widget, as wide as the chat, with any large parts deferred into [Step]s to attach
/// a piece at a time across frames.
pub fn start(component: &Component, actions: &Rc<Actions>) -> (gtk::Widget, VecDeque<Step>) {
    let mut pending = VecDeque::new();
    let root = build(component, &[], actions, &mut pending);
    root.add_css_class("ui");
    root.set_halign(gtk::Align::Fill);
    root.set_hexpand(true);
    (root, pending)
}

/// [component], at [path] in its reply; large containers queue their children onto [pending].
fn build(component: &Component, path: &[usize], actions: &Rc<Actions>, pending: &mut VecDeque<Step>) -> gtk::Widget {
    let child = |i: usize, c: &Component, pending: &mut VecDeque<Step>| build(c, &[path, &[i]].concat(), actions, pending);
    match component {
        Component::Text { text } => text_label(text, "ui-text").upcast(),
        Component::Check(check) => {
            let row = gtk::Box::builder().spacing(theme::SPACE_S).css_classes(["ui-check"]).build();
            row.append(&done_box(check, &row, path, actions));
            if !check.text.is_empty() {
                let text = text_label(&check.text, "ui-text");
                text.set_hexpand(true);
                row.append(&text);
            }
            row.upcast()
        }
        Component::Card { title, check, subtitle, link, fields: f, tags, body, children, .. } => {
            let card = column(theme::SPACE_XS);
            card.add_css_class("ui-card");
            let heading = if link.is_empty() {
                glib_escape(title)
            } else {
                format!("<a href=\"{}\">{}</a>", glib_escape(link), glib_escape(title))
            };
            let top = gtk::Box::builder().spacing(theme::SPACE_S).build();
            top.append(&label(&heading, "ui-title"));
            if let Some(check) = check {
                top.append(&done_box(check, &card, path, actions));
            }
            card.append(&top);
            if !subtitle.is_empty() {
                card.append(&label(&glib_escape(subtitle), "ui-subtitle"));
            }
            if !tags.is_empty() {
                let row = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(theme::SPACE_XS as u32)
                    .row_spacing(theme::SPACE_XS as u32).max_children_per_line(8).build();
                for tag in tags {
                    row.append(&badge(tag, &Tone::Neutral));
                }
                card.append(&row);
            }
            if !f.is_empty() {
                card.append(&fields(f));
            }
            if !body.is_empty() {
                card.append(&text_label(body, "ui-text"));
            }
            for (i, c) in children.iter().enumerate() {
                card.append(&child(i, c, pending));
            }
            card.upcast()
        }
        Component::Grid { columns, children } => {
            let grid = gtk::Grid::builder().column_homogeneous(true).column_spacing(theme::SPACE_S).row_spacing(theme::SPACE_S).hexpand(true).build();
            let columns = (*columns).max(1) as i32;
            let mut steps = Vec::with_capacity(children.len());
            for (i, c) in children.iter().enumerate() {
                let (grid, c, path, actions) = (grid.clone(), c.clone(), [path, &[i]].concat(), actions.clone());
                steps.push(Step(Box::new(move |pending| {
                    let mut sub = VecDeque::new();
                    let widget = build(&c, &path, &actions, &mut sub);
                    widget.set_hexpand(true);
                    grid.attach(&widget, i as i32 % columns, i as i32 / columns, 1, 1);
                    prepend_steps(pending, sub);
                })));
            }
            prepend_steps(pending, steps);
            grid.upcast()
        }
        Component::Stack { direction, children } => {
            let horizontal = *direction == Direction::Horizontal;
            let stack = gtk::Box::builder()
                .orientation(if horizontal { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical })
                .spacing(theme::SPACE_S).homogeneous(horizontal).build();
            if horizontal {
                for (i, c) in children.iter().enumerate() {
                    stack.append(&child(i, c, pending));
                }
            } else {
                let mut steps = Vec::with_capacity(children.len());
                for (i, c) in children.iter().enumerate() {
                    let (stack, c, path, actions) = (stack.clone(), c.clone(), [path, &[i]].concat(), actions.clone());
                    steps.push(Step(Box::new(move |pending| {
                        let mut sub = VecDeque::new();
                        let widget = build(&c, &path, &actions, &mut sub);
                        stack.append(&widget);
                        prepend_steps(pending, sub);
                    })));
                }
                prepend_steps(pending, steps);
            }
            stack.upcast()
        }
        Component::Table { columns, rows } => {
            let table = gtk::Grid::builder().overflow(gtk::Overflow::Hidden).css_classes(["ui-table"]).build();
            let last_y = rows.len();
            let attach_row = |table: &gtk::Grid, y: usize, cells: Vec<gtk::Label>| {
                let width = cells.len();
                for (x, cell) in cells.into_iter().enumerate() {
                    // Each cell draws the lines on its right and below; the outline closes the last ones.
                    if x + 1 == width {
                        cell.add_css_class("last-column");
                    }
                    if y == last_y {
                        cell.add_css_class("last-row");
                    }
                    cell.set_yalign(0.0);
                    table.attach(&cell, x as i32, y as i32, 1, 1);
                }
            };
            let headings = columns.iter().map(|heading| label(&glib_escape(heading), "ui-heading")).collect();
            attach_row(&table, 0, headings);
            let mut steps = Vec::new();
            for (chunk_index, chunk) in rows.chunks(CHUNK).enumerate() {
                let (table, chunk, start_y) = (table.clone(), chunk.to_vec(), chunk_index * CHUNK + 1);
                steps.push(Step(Box::new(move |_| {
                    for (offset, row) in chunk.iter().enumerate() {
                        let y = start_y + offset;
                        let width = row.len();
                        for (x, cell) in row.iter().enumerate() {
                            let cell = text_label(cell, "ui-cell");
                            if x + 1 == width {
                                cell.add_css_class("last-column");
                            }
                            if y == last_y {
                                cell.add_css_class("last-row");
                            }
                            cell.set_yalign(0.0);
                            table.attach(&cell, x as i32, y as i32, 1, 1);
                        }
                    }
                })));
            }
            prepend_steps(pending, steps);
            table.upcast()
        }
        Component::List { items } => {
            let list = column(theme::SPACE_XS);
            let mut steps = Vec::new();
            for (chunk_index, chunk) in items.chunks(CHUNK).enumerate() {
                let (list, chunk, base, path, actions) = (list.clone(), chunk.to_vec(), chunk_index * CHUNK, path.to_vec(), actions.clone());
                steps.push(Step(Box::new(move |pending| {
                    let mut sub = VecDeque::new();
                    for (offset, item) in chunk.iter().enumerate() {
                        let row = gtk::Box::builder().spacing(theme::SPACE_S).build();
                        row.append(&gtk::Label::builder().label("•").valign(gtk::Align::Start).css_classes(["ui-bullet"]).build());
                        let content = match item {
                            Item::Text(text) => text_label(text, "ui-text").upcast(),
                            Item::Component(component) => build(component, &[path.as_slice(), &[base + offset]].concat(), &actions, &mut sub),
                        };
                        content.set_hexpand(true);
                        row.append(&content);
                        list.append(&row);
                    }
                    prepend_steps(pending, sub);
                })));
            }
            prepend_steps(pending, steps);
            list.upcast()
        }
        Component::Fields { fields: f } => fields(f).upcast(),
        Component::Choices { text, multiple, options, chosen } => choices(text, *multiple, options, chosen, path, actions).upcast(),
        Component::Badge { text, tone } => {
            let badge = badge(text, tone);
            badge.set_halign(gtk::Align::Start);
            badge.upcast()
        }
    }
}

/// Puts [steps] ahead of what's already queued in [pending], keeping their own order.
fn prepend_steps(pending: &mut VecDeque<Step>, steps: impl IntoIterator<Item = Step, IntoIter: DoubleEndedIterator>) {
    for step in steps.into_iter().rev() {
        pending.push_front(step);
    }
}

/// [options] to pick one of (or any of, if [multiple]) under the question [text], and a button that
/// submits them; once [chosen], they show what was, the rest dimmed, and can't be picked again.
fn choices(text: &str, multiple: bool, options: &[String], chosen: &[String], path: &[usize], actions: &Rc<Actions>) -> gtk::Box {
    let column = column(theme::SPACE_XS);
    column.add_css_class("ui-choices");
    if !text.is_empty() {
        column.append(&text_label(text, "ui-text"));
    }
    let answered = !chosen.is_empty();
    let buttons: Vec<gtk::CheckButton> = options.iter().map(|option| {
        // Its label wraps to the width it's given, as the chat's text does.
        let label = gtk::Label::builder().label(option).xalign(0.0).hexpand(true).wrap(true)
            .wrap_mode(pango::WrapMode::WordChar).max_width_chars(1).build();
        let button = gtk::CheckButton::builder().child(&label).active(chosen.contains(option)).sensitive(!answered).build();
        if answered && !chosen.contains(option) {
            button.add_css_class("dimmed");
        }
        button
    }).collect();
    if !multiple {
        for button in &buttons[1..] {
            button.set_group(Some(&buttons[0]));
        }
    }
    for button in &buttons {
        column.append(button);
    }
    let submit = gtk::Button::builder().label("Submit").css_classes(["primary"]).halign(gtk::Align::Start).sensitive(false).visible(!answered).build();
    for button in &buttons {
        let (buttons, submit) = (buttons.clone(), submit.clone());
        button.connect_toggled(move |_| submit.set_sensitive(buttons.iter().any(|b| b.is_active())));
    }
    let (options, path, actions) = (options.to_vec(), path.to_vec(), actions.clone());
    submit.connect_clicked(move |submit| {
        let picked: Vec<String> = buttons.iter().zip(&options).filter(|(b, _)| b.is_active()).map(|(_, o)| o.clone()).collect();
        for button in &buttons {
            button.set_sensitive(false);
            if !button.is_active() {
                button.add_css_class("dimmed");
            }
        }
        submit.set_visible(false);
        (actions.choose)(&path, &picked);
    });
    column.append(&submit);
    column
}

/// The box that ticks [check], at [path], done, and dims [what] (the check, or its card) while it is.
fn done_box(check: &Check, what: &gtk::Box, path: &[usize], actions: &Rc<Actions>) -> gtk::CheckButton {
    let button = gtk::CheckButton::builder().active(check.done).valign(gtk::Align::Start).css_classes(["ui-done"]).build();
    tooltip::set(&button, "Done");
    if check.done {
        what.add_css_class("done");
    }
    let (what, path, actions) = (what.clone(), path.to_vec(), actions.clone());
    button.connect_toggled(move |button| {
        if button.is_active() { what.add_css_class("done") } else { what.remove_css_class("done") }
        (actions.done)(&path, button.is_active());
    });
    button
}

fn column(spacing: i32) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(spacing).build()
}

/// Names on the left, their values (markdown) on the right.
fn fields(fields: &BTreeMap<String, String>) -> gtk::Grid {
    let grid = gtk::Grid::builder().column_spacing(theme::SPACE_M).row_spacing(theme::SPACE_XXS).css_classes(["ui-fields"]).build();
    for (y, (name, value)) in fields.iter().enumerate() {
        let name = gtk::Label::builder().label(name).css_classes(["ui-name"]).xalign(0.0).valign(gtk::Align::Start).build();
        grid.attach(&name, 0, y as i32, 1, 1);
        grid.attach(&text_label(value, "ui-value"), 1, y as i32, 1, 1);
    }
    grid
}

fn badge(text: &str, tone: &Tone) -> gtk::Label {
    let tone = match tone {
        Tone::Neutral => "neutral",
        Tone::Good => "good",
        Tone::Warn => "warn",
        Tone::Bad => "bad",
    };
    gtk::Label::builder().label(text).css_classes(["ui-badge", tone]).build()
}

/// [markdown] in a label.
fn text_label(markdown: &str, class: &str) -> gtk::Label {
    label(&markdown::to_pango(markdown), class)
}

/// A label of Pango [markup] that wraps to its width.
fn label(markup: &str, class: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(markup)
        .use_markup(true)
        .css_classes([class])
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .max_width_chars(1) // as wide as it's given, not as its text
        .selectable(true)
        .build()
}

fn glib_escape(text: &str) -> String {
    gtk::glib::markup_escape_text(text).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_escaped() {
        assert_eq!(glib_escape("A & B <c>"), "A &amp; B &lt;c&gt;");
    }
}
