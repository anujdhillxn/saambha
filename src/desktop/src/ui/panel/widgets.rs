//! The chat panel's own widgets: its header bars, buttons and menu items, the context bar, and the
//! messages and steps in a conversation.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{glib, pango};
use json_blocks_gtk::{markdown, tooltip};

use crate::agent::Usage;
use crate::ui::chat;
use crate::ui::icon;
use crate::ui::theme;
use crate::ui::working;

/// A bubble's widest, roughly, in characters.
const BUBBLE_CHARS: i32 = 40;

/// A header: the sidebar's and the conversation's are one height, with [parts] on its centre line. They
/// come with their own room around them (theme::ICON_PAD), so none goes between.
pub(super) fn bar(parts: &[gtk::Widget]) -> gtk::Box {
    let bar = gtk::Box::builder().css_classes(["bar"]).build();
    for part in parts {
        part.set_valign(gtk::Align::Center);
        bar.append(part);
    }
    bar
}

/// [label], which shortens or wraps its text, asking only for the width it's given rather than its
/// text's: otherwise a long line would widen the panel past the size its placement assumes.
pub(super) fn fitted(label: gtk::Label) -> gtk::Label {
    label.set_max_width_chars(1);
    label
}

pub(super) fn harness_segments(names: &[String], current: &str, pick: impl Fn(&str) + Clone + 'static) -> gtk::Box {
    let segments = gtk::Box::builder().homogeneous(true).css_classes(["harness-segments"]).build();
    for name in names {
        let button = gtk::ToggleButton::with_label(name);
        add_option(&segments, &button, name, current, names.len(), pick.clone());
    }
    segments
}

pub(super) fn model_list(mut models: Vec<String>, current: &str, pick: impl Fn(&str) + Clone + 'static) -> gtk::Box {
    if !models.iter().any(|m| m == current) {
        models.insert(0, current.to_string());
    }
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["model-list"]).build();
    for name in &models {
        let label = gtk::Label::builder().label(name).xalign(0.).ellipsize(pango::EllipsizeMode::End).build();
        label.set_hexpand(true);
        let line = gtk::Box::builder().spacing(theme::SPACE_S).build();
        line.append(&label);
        let row = gtk::ToggleButton::builder().child(&line).css_classes(["choice"]).build();
        row.update_property(&[gtk::accessible::Property::Label(name)]);
        tooltip::set(&row, name);
        add_option(&list, &row, name, current, models.len(), pick.clone());
    }
    list
}

fn add_option(group: &gtk::Box, button: &gtk::ToggleButton, name: &str, current: &str, count: usize, pick: impl Fn(&str) + 'static) {
    button.set_group(group.first_child().and_downcast::<gtk::ToggleButton>().as_ref());
    button.set_active(name == current);
    button.set_sensitive(count > 1);
    let name = name.to_string();
    button.connect_toggled(move |button| {
        if button.is_active() {
            pick(&name);
        }
    });
    group.append(button);
}

pub(super) fn effort_slider(efforts: Vec<String>, current: &str, pick: impl Fn(&str) + 'static) -> gtk::Scale {
    let last = (efforts.len() - 1) as f64;
    let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, last, 1.0);
    slider.set_draw_value(false);
    slider.set_round_digits(0);
    slider.add_css_class("effort");
    for (at, name) in efforts.iter().enumerate() {
        slider.add_mark(at as f64, gtk::PositionType::Bottom, Some(name));
    }
    let selected = efforts.iter().position(|e| e == current).unwrap_or(0);
    slider.set_value(selected as f64);
    slider.update_property(&[gtk::accessible::Property::ValueText(&efforts[selected])]);
    slider.connect_value_changed(move |slider| {
        let value = &efforts[slider.value().round() as usize];
        slider.update_property(&[gtk::accessible::Property::ValueText(value)]);
        pick(value);
    });
    slider
}

/// The bar of how full the context is ([fill]: the share used and its colour), with a mark where it's
/// compacted ([mark], a share of the bar).
pub(super) fn context_bar(fill: Rc<Cell<(f64, theme::Rgba)>>, mark: Rc<Cell<f64>>) -> gtk::DrawingArea {
    let bar = gtk::DrawingArea::builder().content_width(theme::CONTEXT_BAR_WIDTH).content_height(theme::CONTEXT_MARK_HEIGHT).build();
    bar.set_draw_func(move |_, cr, width, height| {
        let (width, height) = (f64::from(width), f64::from(height));
        let (bar_height, mark_width) = (f64::from(theme::CONTEXT_BAR_HEIGHT), f64::from(theme::CONTEXT_MARK_WIDTH));
        let top = (height - bar_height) / 2.0;
        let paint = |color: theme::Rgba| cr.set_source_rgba(color.red, color.green, color.blue, color.alpha);
        let (share, color) = fill.get();
        paint(theme::CONTROL_HOVER);
        cr.rectangle(0.0, top, width, bar_height);
        let _ = cr.fill();
        paint(color);
        cr.rectangle(0.0, top, width * share, bar_height);
        let _ = cr.fill();
        paint(theme::TEXT_MUTED);
        cr.rectangle(width * mark.get() - mark_width / 2.0, 0.0, mark_width, height);
        let _ = cr.fill();
    });
    bar
}

/// Lets [bar]'s mark be dragged along it: [moved] with each place it's dragged to, [dropped] where it's
/// let go. A press on the mark that doesn't move past the drag threshold stays a click of the bar; one
/// that does is a drag, which the button the bar is in learns from [dragged], true from the drag
/// till it's let go: its own click gesture sees the release before the bar does, so it clicks anyway.
pub(super) fn drag_mark(bar: &gtk::DrawingArea, mark: Rc<Cell<f64>>, dragged: Rc<Cell<bool>>, moved: impl Fn(f64) + 'static, dropped: impl Fn(f64) + 'static) {
    const CURSOR: &str = "ew-resize";
    let press: Rc<RefCell<Option<chat::MarkPress>>> = Rc::default();
    let hover = gtk::EventControllerMotion::new();
    hover.connect_motion(glib::clone!(#[strong] mark, #[strong] press, move |hover, x, _| {
        let bar = hover.widget().expect("the bar");
        let on = press.borrow().is_some() || chat::MarkPress::on(x, f64::from(bar.width()), mark.get()).is_some();
        bar.set_cursor_from_name(on.then_some(CURSOR));
    }));
    hover.connect_leave(glib::clone!(#[strong] press, move |hover| {
        if press.borrow().is_none() {
            hover.widget().expect("the bar").set_cursor_from_name(None);
        }
    }));
    bar.add_controller(hover);

    let drag = gtk::GestureDrag::builder().button(gtk::gdk::BUTTON_PRIMARY).build();
    drag.connect_drag_begin(glib::clone!(#[strong] mark, #[strong] press, move |drag, x, _| {
        let bar = drag.widget().expect("the bar");
        match chat::MarkPress::on(x, f64::from(bar.width()), mark.get()) {
            Some(on) => {
                press.replace(Some(on));
                bar.set_cursor_from_name(Some(CURSOR));
            }
            None => {
                drag.set_state(gtk::EventSequenceState::Denied);
            }
        }
    }));
    drag.connect_drag_update(glib::clone!(#[strong] press, #[strong] dragged, move |drag, dx, dy| {
        let bar = drag.widget().expect("the bar");
        let past = bar.drag_check_threshold(0, 0, dx as i32, dy as i32);
        let Some(to) = press.borrow_mut().as_mut().and_then(|press| press.moved(dx, f64::from(bar.width()), past)) else { return };
        drag.set_state(gtk::EventSequenceState::Claimed);
        dragged.set(true);
        moved(to);
    }));
    drag.connect_drag_end(glib::clone!(#[strong] dragged, move |drag, _, _| {
        // After the button's click, which comes on the same release.
        glib::idle_add_local_once(glib::clone!(#[strong] dragged, move || dragged.set(false)));
        let Some(done) = press.take() else { return };
        if done.dragging {
            dropped(mark.get());
        }
        drag.widget().expect("the bar").set_cursor_from_name(None);
    }));
    bar.add_controller(drag);
}

pub(super) fn menu_item(strokes: icon::Strokes, label: &str, tooltip: &str) -> gtk::Button {
    let parts = gtk::Box::builder().spacing(theme::SPACE_S).build();
    let mark = icon::new(strokes);
    mark.set_width_request(theme::ICON); // icons of any width, names lined up
    parts.append(&mark);
    parts.append(&gtk::Label::builder().label(label).xalign(0.0).build());
    let button = gtk::Button::builder().child(&parts).css_classes(["item"]).build();
    if !tooltip.is_empty() {
        button.set_tooltip_text(Some(tooltip));
    }
    button
}

pub(super) fn icon_button(strokes: icon::Strokes, tooltip: &str) -> gtk::Button {
    gtk::Button::builder().child(&icon::new(strokes)).css_classes(["icon"]).tooltip_text(tooltip).build()
}

/// A working indicator that, if [stoppable], fades into a stop button under the pointer, and stays one once it's
/// clicked; otherwise the pointer passes through it.
pub(super) fn working_or_stop(stoppable: bool) -> gtk::Button {
    let marks = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(theme::FADE_MS).build();
    marks.add_named(&working::indicator(), Some("running"));
    marks.add_named(&icon::new(icon::STOP), Some("stop"));
    let button = gtk::Button::builder().child(&marks).css_classes(["icon", "running"]).valign(gtk::Align::Center).build();
    if !stoppable {
        button.set_can_target(false);
        return button;
    }
    button.set_tooltip_text(Some("Stop"));
    let hover = gtk::EventControllerMotion::new();
    hover.connect_enter(glib::clone!(#[weak] marks, move |_, _, _| marks.set_visible_child_name("stop")));
    hover.connect_leave(glib::clone!(#[weak] marks, #[weak] button, move |_| if !button.has_css_class("stopping") {
        marks.set_visible_child_name("running");
    }));
    button.add_controller(hover);
    button
}

/// A reply's [steps], folded into one line that opens to list them.
pub(super) fn taken(steps: &[String], usage: Option<&Usage>) -> gtk::Expander {
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XS).margin_top(theme::SPACE_S).build();
    for what in steps {
        list.append(&step(what));
    }
    let count = match steps.len() {
        1 => "1 step".to_string(),
        n => format!("{n} steps"),
    };
    // the count on the left, how long the run took on the right, with the rest of what it took on hover
    let label = gtk::Box::builder().hexpand(true).build();
    label.append(&gtk::Label::builder().label(count).hexpand(true).xalign(0.0).build());
    if let Some(usage) = usage {
        label.append(&gtk::Label::builder().label(chat::duration(usage)).tooltip_text(chat::took(usage)).build());
    }
    gtk::Expander::builder().label_widget(&label).child(&list).css_classes(["steps"]).build()
}

/// A step taken, folded away with the others of its reply.
fn step(what: &str) -> gtk::Box {
    let row = gtk::Box::builder().spacing(theme::GAP).build();
    row.append(&step_mark(true));
    let text = fitted(gtk::Label::builder().label(what).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
    tooltip::set(&text, what);
    row.append(&text);
    row
}

/// A step's mark: a check once it's done, the working indicator while it runs. All share one width, so the
/// steps' text lines up.
pub(super) fn step_mark(done: bool) -> gtk::CenterBox {
    let mark: gtk::Widget = match done {
        true => icon::new(icon::DONE).upcast(),
        false => working::indicator().upcast(),
    };
    if done {
        mark.add_css_class("done");
    }
    gtk::CenterBox::builder().center_widget(&mark).width_request(theme::ICON).valign(gtk::Align::Start).build()
}

/// A background command being watched: a working indicator that turns into a stop button on hover, beside the
/// command text.
pub(super) fn watch_row(command: &str, stop: impl Fn() + 'static) -> gtk::Box {
    let button = working_or_stop(true);
    button.set_tooltip_text(Some("Stop watching"));
    button.update_property(&[gtk::accessible::Property::Label(&format!("Stop watching {command}"))]);
    button.connect_clicked(move |button| {
        stop();
        button.add_css_class("stopping");
        button.set_sensitive(false);
    });
    let row = gtk::Box::builder().spacing(theme::GAP).valign(gtk::Align::Center).build();
    row.append(&button);
    let text = fitted(gtk::Label::builder().label(command).xalign(0.0).hexpand(true).valign(gtk::Align::Center)
        .ellipsize(pango::EllipsizeMode::End).build());
    tooltip::set(&text, command);
    row.append(&text);
    row
}

/// A message: the agent's reply in markdown, what was said as written.
pub(super) fn bubble(kind: &str, text: &str) -> gtk::Label {
    let (label, markup) = if kind == "said" { (text.to_string(), false) } else { (markdown::to_pango(text), true) };
    gtk::Label::builder()
        .label(label)
        .use_markup(markup)
        .selectable(true)
        .css_classes([kind])
        .halign(if kind == "said" { gtk::Align::End } else { gtk::Align::Start })
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .max_width_chars(BUBBLE_CHARS)
        .build()
}

/// Takes everything out of [container].
pub(super) fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

/// Takes everything out of [section], a part of the chat hidden while it's empty, and shows it, to be filled.
/// GTK asks hidden widgets too whether their height depends on their width, and keeps an empty one's no when
/// it's filled, unless it was measured since: its text would then get the height it has unwrapped.
pub(super) fn refill(section: &gtk::Box) {
    clear(section);
    section.set_visible(true);
    section.measure(gtk::Orientation::Horizontal, -1);
}
