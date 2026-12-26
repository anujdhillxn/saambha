//! A component as it's drawn, whose widgets can come to show another: only those of what differs change, so
//! the rest keep the focus, what's selected and where they're scrolled to. Components nest 64 levels at
//! most (see saved::to_json), so nodes are walked by recursion.

use std::cell::Cell;
use std::rc::Rc;

use gtk::{glib, pango};
use gtk::prelude::*;
use json_blocks::{Column, TableCell, Component, Direction, State, Tone, Triggered};

use crate::draw::{Message, SlotHandle};
use crate::chart::{self, Drawing};
use crate::reuse::{Child, children, reuse, reuse_rows};
use crate::whole::{self, WRAPS, column, glib_escape, plain, rich};
use crate::{markdown, tooltip};

/// Where a component is among those drawn, as its siblings come and go.
pub struct Place {
    message: Rc<Message>,
    above: Option<Rc<Place>>,
    index: Cell<usize>,
}

impl Place {
    pub fn root(message: Rc<Message>) -> Rc<Place> {
        Rc::new(Place { message, above: None, index: Cell::default() })
    }

    fn under(self: &Rc<Self>, index: usize) -> Rc<Place> {
        Rc::new(Place { message: self.message.clone(), above: Some(self.clone()), index: index.into() })
    }

    pub fn message(&self) -> &Rc<Message> {
        &self.message
    }

    pub fn path(&self) -> Vec<usize> {
        let mut path: Vec<_> = std::iter::successors(Some(self), |place| place.above.as_deref())
            .filter(|place| place.above.is_some()).map(|place| place.index.get()).collect();
        path.reverse();
        path
    }

    /// Triggers the action of the component here, if it has one.
    fn act(&self) {
        self.trigger(self.message.state.triggered(&self.path()));
    }

    fn trigger(&self, triggered: Option<Triggered>) {
        let Some(Triggered { action, given, ticked }) = triggered else { return };
        let message = Rc::downgrade(&self.message);
        (self.message.host.act)(&action, given, Box::new(move |how| if let Some((message, ticked)) = message.upgrade().zip(ticked) {
            message.state.acted(ticked, how);
            message.changed(false);
        }));
    }

    /// What the component here holds changes to [value], by [typing] or not.
    pub fn hold(&self, value: serde_json::Value, typing: bool) {
        self.message.state.set(&self.path(), value);
        self.message.changed(typing);
    }
}

pub struct Node {
    pub widget: gtk::Widget,
    /// What's among its siblings' widgets for it: in a list, the row it has its bullet in.
    outer: gtk::Widget,
    place: Rc<Place>,
    parts: Parts,
}

/// The widgets in a node's that change.
enum Parts {
    Words(Words),
    Check { row: gtk::Box, done: Done, text: Option<Words> },
    Card(Box<Card>),
    Children(Vec<Node>),
    /// The cells of a table's headings, and of its rows.
    Table { headings: Vec<Words>, rows: Vec<Vec<Words>> },
    Chart(Drawing),
    Input { entry: gtk::Entry, changed: glib::SignalHandlerId },
    Button(gtk::Button),
    Select { options: gtk::DropDown, picked: glib::SignalHandlerId },
    /// What's framed, and what's wrong with it.
    Framed { shown: Box<Node>, errors: gtk::Label },
    /// None: it's drawn again whole.
    Whole,
}

struct Card {
    card: gtk::Box,
    /// Holds the heading and the box to tick.
    top: gtk::Box,
    heading: Words,
    done: Option<Done>,
    subtitle: Option<Words>,
    tags: Option<gtk::Widget>,
    fields: Option<gtk::Widget>,
    body: Option<Words>,
    children: Vec<Node>,
}

impl Node {
    /// [child], drawn at [place].
    pub fn new(child: Child, place: Rc<Place>) -> Node {
        let (widget, parts) = match child {
            Child::Text(_) => words("ui-text"),
            Child::Component(component) => widgets(component, &place),
        };
        let mut node = Node { outer: widget.clone(), widget, place, parts };
        node.show(None, child);
        node
    }

    /// Shows [new] in place of [was], in [within], which holds only it.
    pub fn replace(&mut self, was: Child, new: Child, within: &gtk::Box) {
        if was.becomes(new) {
            self.show(Some(was), new);
        } else {
            detach(&self.outer);
            *self = Node::new(new, self.place.clone());
            within.append(&self.outer);
        }
    }

    /// Changes what differs in [new], which [was] becomes (see Child::becomes), from [was], if it shows one.
    fn show(&mut self, was: Option<Child>, new: Child) {
        let (place, state) = (&self.place, &self.place.message.state);
        let new = match new {
            Child::Component(new) => new,
            Child::Text(text) => {
                if let Parts::Words(words) = &self.parts {
                    words.set(&markdown::to_pango(text));
                }
                return;
            }
        };
        let was = was.and_then(|was| match was {
            Child::Component(was) => Some(was),
            Child::Text(_) => None,
        });
        match (&mut self.parts, new) {
            (Parts::Words(words), Component::Text { text }) => words.show(text, rich, state),
            (Parts::Words(words), Component::Badge { text, tone }) => {
                words.show(text, plain, state);
                set_tone(&words.label, tone);
            }
            (Parts::Check { row, done, text }, Component::Check(check)) => {
                done.show(check.done, row);
                let mut at = Cursor { within: row.upcast_ref(), last: Some(done.button.clone().upcast()) };
                at.words(text, &check.text, "ui-text", rich, state);
            }
            (Parts::Card(card), Component::Card { .. }) => card.show(was, new, place),
            (Parts::Children(nodes), _) => arrange(nodes, was, new, place, Cursor { within: &self.widget, last: None }),
            (Parts::Table { headings, rows: cells }, Component::Table { rows, columns }) => {
                let was = if let Some(Component::Table { rows, .. }) = was { rows.as_slice() } else { &[] };
                arrange_rows(&self.widget, headings, cells, was, rows, columns, place.message.host.theme.flash_ms);
            }
            (Parts::Chart(drawing), Component::Chart(chart)) => drawing.show(chart),
            (Parts::Input { entry, changed }, Component::Input { id, value, placeholder, .. }) => {
                let starts = |value: &Option<String>| value.clone().unwrap_or_default();
                if !matches!(was, Some(Component::Input { value: was, .. }) if starts(was) == starts(value)) {
                    let text = id.as_deref().and_then(|id| state.text(id)).unwrap_or_else(|| starts(value));
                    if entry.text() != text {
                        quietly(entry, changed, || entry.set_text(&text));
                    }
                }
                entry.set_placeholder_text(placeholder.as_deref());
                match placeholder.as_deref() {
                    None | Some("") => entry.reset_property(gtk::AccessibleProperty::Label),
                    Some(placeholder) => entry.update_property(&[gtk::accessible::Property::Label(placeholder)]),
                }
            }
            (Parts::Select { options: shown, picked }, Component::Select { id, options, value }) => {
                let start = value.as_ref().or(options.first()).cloned().unwrap_or_default();
                let now = match (id.as_deref().and_then(|id| state.text(id)), was) {
                    (Some(held), _) => held,
                    // Without an id, only the widget knows what's picked.
                    (None, Some(Component::Select { value: was, .. })) if was == value => whole::option(shown),
                    _ => start,
                };
                let same = matches!(was, Some(Component::Select { options: was, .. }) if was == options);
                quietly(shown, picked, || {
                    if !same {
                        shown.set_model(Some(&gtk::StringList::new(&options.iter().map(String::as_str).collect::<Vec<_>>())));
                    }
                    shown.set_selected(options.iter().position(|option| *option == now).unwrap_or_default() as u32);
                });
                shown.set_sensitive(!options.is_empty());
            }
            (Parts::Framed { shown, errors }, Component::Framed(framed)) => {
                let within = self.widget.downcast_ref::<gtk::Box>().expect("a frame");
                if let Some(Component::Framed(was)) = was {
                    if was.component != framed.component {
                        shown.replace(Child::Component(&was.component), Child::Component(&framed.component), within);
                    }
                    within.reorder_child_after(errors, Some(&shown.outer));
                }
                // As tall as its place is, like the others beside it, but no reason for that to grow.
                shown.outer.set_vexpand(true);
                if framed.reloading { within.add_css_class("ui-reloading") } else { within.remove_css_class("ui-reloading") }
                errors.set_label(&glib_escape(&framed.errors.join("\n")));
                errors.set_visible(!framed.errors.is_empty());
            }
            (Parts::Button(button), Component::Button { label, tone, .. }) => {
                button.set_label(label);
                set_tone(button, tone.as_ref().unwrap_or(&Tone::Neutral));
            }
            _ => {}
        }
    }
}

impl Card {
    fn show(&mut self, was: Option<&Component>, new: &Component, place: &Rc<Place>) {
        let Component::Card { title, check, subtitle, link, fields, tags, body, .. } = new else { return };
        let (host, state) = (&place.message.host, &place.message.state);
        let space = &host.theme.spacing;
        let link = glib_escape(link);
        self.heading.show(title, move |title, state| {
            let title = plain(title, state);
            if link.is_empty() { title } else { format!("<a href=\"{link}\">{title}</a>") }
        }, state);
        match check {
            Some(check) => self.done.get_or_insert_with(|| {
                let done = Done::new(&self.card, place);
                self.top.append(&done.button);
                done
            }).show(check.done, &self.card),
            None => if let Some(done) = self.done.take() {
                done.show(false, &self.card);
                detach(done.button.upcast_ref());
            },
        }
        let (was_tags, was_fields) = match was {
            Some(Component::Card { tags, fields, .. }) => (Some(tags), Some(fields)),
            _ => (None, None),
        };
        let mut at = Cursor { within: self.card.upcast_ref(), last: Some(self.top.clone().upcast()) };
        at.words(&mut self.subtitle, subtitle, "ui-subtitle", plain, state);
        at.whole(&mut self.tags, was_tags == Some(tags), || (!tags.is_empty()).then(|| whole::tags(tags, space).upcast()));
        at.whole(&mut self.fields, was_fields == Some(fields), || (!fields.is_empty()).then(|| whole::fields(fields, space).upcast()));
        at.words(&mut self.body, body, "ui-text", rich, state);
        arrange(&mut self.children, was, new, place, at);
    }
}

/// The widget [component] is drawn as at [place], and its parts, which don't show it yet.
fn widgets(component: &Component, place: &Rc<Place>) -> (gtk::Widget, Parts) {
    let (host, state) = (&place.message.host, &place.message.state);
    let space = &host.theme.spacing;
    let whole = |widget: gtk::Widget| (widget, Parts::Whole);
    match component {
        Component::Text { .. } => words("ui-text"),
        Component::Check(_) => {
            let row = gtk::Box::builder().spacing(space.s).css_classes(["ui-check"]).build();
            let done = Done::new(&row, place);
            row.append(&done.button);
            (row.clone().upcast(), Parts::Check { row, done, text: None })
        }
        Component::Card { .. } => {
            let card = column(space.xs);
            card.add_css_class("ui-card");
            let heading = Words::new("ui-title");
            let top = gtk::Box::builder().spacing(space.s).build();
            top.append(&heading.label);
            card.append(&top);
            (card.clone().upcast(), Parts::Card(Box::new(Card { card, top, heading, done: None, subtitle: None, tags: None, fields: None, body: None, children: Vec::new() })))
        }
        Component::Grid { .. } | Component::Stack { .. } => {
            let grid = gtk::Grid::builder().column_homogeneous(true).column_spacing(space.s).row_spacing(space.s).hexpand(true).build();
            (grid.upcast(), Parts::Children(Vec::new()))
        }
        Component::List { .. } => (column(space.xs).upcast(), Parts::Children(Vec::new())),
        Component::Table { columns, .. } => {
            let table = gtk::Grid::builder().overflow(gtk::Overflow::Hidden).css_classes(["ui-table"]).build();
            let headings = columns.iter().map(|heading| {
                let words = Words::new("ui-heading");
                words.set(&glib_escape(heading.name()));
                words
            }).collect();
            (table.upcast(), Parts::Table { headings, rows: Vec::new() })
        }
        Component::Chart(_) => {
            let (widget, drawing) = chart::chart(&host.theme);
            (widget.upcast(), Parts::Chart(drawing))
        }
        Component::Fields { fields } => whole(whole::fields(fields, space).upcast()),
        Component::Choices { id, text, multiple, options, chosen } => whole(whole::choices(id.as_deref(), text, *multiple, options, chosen, place).upcast()),
        Component::Input { .. } => {
            let entry = gtk::Entry::builder().width_chars(WRAPS).hexpand(true).valign(gtk::Align::Center).css_classes(["ui-input"]).build();
            let changed = entry.connect_changed(glib::clone!(#[strong] place, move |entry| place.hold(entry.text().as_str().into(), true)));
            entry.connect_activate(glib::clone!(#[strong] place, move |_| place.act()));
            (entry.clone().upcast(), Parts::Input { entry, changed })
        }
        Component::Select { .. } => {
            let options = whole::select();
            let picked = options.connect_selected_notify(glib::clone!(#[strong] place, move |options| place.hold(whole::option(options).into(), false)));
            (options.clone().upcast(), Parts::Select { options, picked })
        }
        Component::Button { label, .. } => {
            let button = gtk::Button::builder().label(label).halign(gtk::Align::Start).valign(gtk::Align::Center).css_classes(["ui-button"]).build();
            // As wide as its label, which wraps if there's less room.
            let label = button.child().and_downcast::<gtk::Label>().expect("a button's label");
            label.set_wrap(true);
            label.set_wrap_mode(pango::WrapMode::WordChar);
            label.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
            button.connect_clicked(glib::clone!(#[strong] place, move |_| place.act()));
            (button.clone().upcast(), Parts::Button(button))
        }
        Component::Badge { .. } => {
            let label = gtk::Label::builder().use_markup(true).halign(gtk::Align::Start).css_classes(["ui-badge"]).build();
            (label.clone().upcast(), Parts::Words(Words { label, version: Rc::default() }))
        }
        Component::Image { src, alt, caption } => whole(whole::image(src, alt, caption, &host.theme, state).upcast()),
        Component::Slot(slot) => {
            let within = column(0);
            let shown = Node::new(Child::Component(&slot.snapshot), place.clone());
            within.append(&shown.outer);
            (host.slot)(slot, SlotHandle::new(&within, place, shown));
            whole(within.upcast())
        }
        Component::Skeleton => whole(whole::skeleton(host.theme.skeleton_height).upcast()),
        Component::Framed(framed) => {
            let within = column(space.xs);
            within.set_vexpand(false);
            let shown = Node::new(Child::Component(&framed.component), place.clone());
            let errors = whole::label("", "ui-error");
            within.append(&shown.outer);
            within.append(&errors);
            (within.upcast(), Parts::Framed { shown: Box::new(shown), errors })
        }
        Component::Failed { why } => whole(whole::label(&glib_escape(why), "ui-error").upcast()),
    }
}

/// Has [nodes], which show what [was], if any, holds, show what [new], the container at [place], does: those
/// that stay keep their widgets, and the others' go. They're put where [at] is.
fn arrange(nodes: &mut Vec<Node>, was: Option<&Component>, new: &Component, place: &Rc<Place>, mut at: Cursor) {
    let (was, now) = (was.map(children).unwrap_or_default(), children(new));
    let from = reuse(&was, &now);
    let mut held: Vec<_> = nodes.drain(..).map(Some).collect();
    let kept: Vec<_> = from.iter().map(|from| from.and_then(|from| Some((was[from], held[from].take()?)))).collect();
    for node in held.into_iter().flatten() {
        detach(&node.outer);
    }
    let columns = match new {
        Component::Grid { columns, .. } => Some((*columns).max(1) as i32),
        Component::Stack { direction: Direction::Vertical, .. } => Some(1),
        Component::Stack { direction: Direction::Horizontal, .. } => Some(now.len() as i32),
        _ => None,
    };
    for (i, (child, kept)) in now.into_iter().zip(kept).enumerate() {
        let node = match kept {
            Some((was, mut node)) => {
                node.place.index.set(i);
                if was != child {
                    node.show(Some(was), child);
                }
                node
            }
            None => {
                let mut node = Node::new(child, place.under(i));
                if let Component::List { .. } = new {
                    node.widget.set_hexpand(true);
                    let row = gtk::Box::builder().spacing(place.message.host.theme.spacing.s).build();
                    row.append(&gtk::Label::builder().label("•").valign(gtk::Align::Start).css_classes(["ui-bullet"]).build());
                    row.append(&node.widget);
                    node.outer = row.upcast();
                }
                node
            }
        };
        at.put(&node.outer);
        if let Some(columns) = columns {
            place_in(at.within, &node.outer, i as i32 % columns, i as i32 / columns);
        }
        nodes.push(node);
    }
}

fn flash(cell: &Words, change: Option<std::cmp::Ordering>, ms: u64) {
    use std::cmp::Ordering;
    let label = &cell.label;
    let current = cell.version.clone();
    let version = current.get() + 1;
    current.set(version);
    let fade = if label.has_css_class("fade-a") { "fade-b" } else { "fade-a" };
    for class in ["rise", "fall", "fade-a", "fade-b"] {
        label.remove_css_class(class);
    }
    let colour = match change {
        Some(Ordering::Greater) => "rise",
        Some(Ordering::Less) => "fall",
        _ => return,
    };
    label.add_css_class(colour);
    if label.settings().is_gtk_enable_animations() {
        label.add_css_class(fade);
    }
    let weak = label.downgrade();
    glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || {
        if let Some(label) = weak.upgrade().filter(|_| current.get() == version) {
            label.remove_css_class(colour);
            label.remove_css_class(fade);
        }
    });
}

/// Has [cells], the rows of [table] that show what [was], under its [headings], show [new] instead: a row that stands
/// for an earlier one keeps its cells, of which only those that differ change.
fn arrange_rows(table: &gtk::Widget, headings: &[Words], cells: &mut Vec<Vec<Words>>, was: &[Vec<TableCell>], new: &[Vec<TableCell>], columns: &[Column], flash_ms: u64) {
    let mut held: Vec<_> = cells.drain(..).map(Some).collect();
    let kept: Vec<_> = reuse_rows(was, new).into_iter().map(|from| from.map(|from| (held[from].take().unwrap(), &was[from]))).collect();
    for cell in held.into_iter().flatten().flatten() {
        detach(cell.label.upcast_ref());
    }
    cells.extend(kept.into_iter().zip(new).map(|(kept, row)| {
        let (its, old) = kept.map_or_else(
            || (row.iter().map(|_| Words::new("ui-cell")).collect(), None),
            |(cells, old)| (cells, Some(old)),
        );
        for (i, ((cell, value), column)) in its.iter().zip(row).zip(columns).enumerate() {
            match value {
                TableCell::Text(text) => cell.set(&markdown::to_pango(text)),
                _ => cell.set(&glib_escape(&column.write(value))),
            }
            if let Some(old) = old && old[i] != *value {
                flash(cell, column.change(&old[i], value), flash_ms);
            }
        }
        its
    }));
    let mut at = Cursor { within: table, last: None };
    for (y, row) in std::iter::once(headings).chain(cells.iter().map(Vec::as_slice)).enumerate() {
        for (x, Words { label, .. }) in row.iter().enumerate() {
            if columns[x].format().is_some() { label.set_xalign(1.0); }
            label.set_yalign(0.0);
            at.put(label.upcast_ref());
            place_in(table, label.upcast_ref(), x as i32, y as i32);
            // Each cell draws the lines on its right and below; the outline closes the last ones.
            for (class, last) in [("last-column", x + 1 == row.len()), ("last-row", y == new.len())] {
                if last { label.add_css_class(class) } else { label.remove_css_class(class) }
            }
        }
    }
}

/// Puts [widget], in the grid [within], in its cell.
fn place_in(within: &gtk::Widget, widget: &gtk::Widget, column: i32, row: i32) {
    let cell = within.layout_manager().map(|layout| layout.layout_child(widget)).and_downcast::<gtk::GridLayoutChild>().expect("a grid's cell");
    cell.set_column(column);
    cell.set_row(row);
}

struct Cursor<'a> {
    within: &'a gtk::Widget,
    last: Option<gtk::Widget>,
}

impl Cursor<'_> {
    fn put(&mut self, widget: &gtk::Widget) {
        if widget.parent().as_ref() != Some(self.within) || widget.prev_sibling() != self.last {
            widget.insert_after(self.within, self.last.as_ref());
        }
        self.last = Some(widget.clone());
    }

    fn words(&mut self, held: &mut Option<Words>, text: &str, class: &str, markup: impl Fn(&str, &State) -> String + 'static, state: &State) {
        if text.is_empty() {
            if let Some(words) = held.take() {
                detach(words.label.upcast_ref());
            }
            return;
        }
        let words = held.get_or_insert_with(|| Words::new(class));
        words.show(text, markup, state);
        self.put(words.label.upcast_ref());
    }

    fn whole(&mut self, held: &mut Option<gtk::Widget>, same: bool, draw: impl FnOnce() -> Option<gtk::Widget>) {
        if !same {
            if let Some(old) = held.take() {
                detach(&old);
            }
            *held = draw();
        }
        if let Some(widget) = held {
            self.put(widget);
        }
    }
}

/// Takes [widget] out of what holds it, and the focus out of it first: GTK would give it to the next widget
/// that takes it, and scroll there.
fn detach(widget: &gtk::Widget) {
    if let Some(root) = widget.root() && root.focus().is_some_and(|focus| focus == *widget || focus.is_ancestor(widget)) {
        root.set_focus(None::<&gtk::Widget>);
    }
    widget.unparent();
}

/// Makes [change] to [widget] without its handler [of] being told.
fn quietly(widget: &impl IsA<glib::Object>, of: &glib::SignalHandlerId, change: impl FnOnce()) {
    widget.block_signal(of);
    change();
    widget.unblock_signal(of);
}

/// The box that ticks a check, or a card with one.
struct Done {
    button: gtk::CheckButton,
    toggled: glib::SignalHandlerId,
}

impl Done {
    /// The box of the component at [place], which dims [what] (the check, or its card) while it's ticked.
    fn new(what: &gtk::Box, place: &Rc<Place>) -> Done {
        let button = gtk::CheckButton::builder().valign(gtk::Align::Start).css_classes(["ui-done"]).build();
        tooltip::set(&button, "Done");
        let toggled = button.connect_toggled(glib::clone!(#[weak] what, #[strong] place, move |button| {
            let done = button.is_active();
            dim(&what, done);
            let (message, path) = (&place.message, place.path());
            let triggered = message.state.tick(&path, done);
            (message.host.done)(&path, done);
            place.trigger(triggered);
            message.changed(false);
        }));
        Done { button, toggled }
    }

    fn show(&self, done: bool, what: &gtk::Box) {
        quietly(&self.button, &self.toggled, || self.button.set_active(done));
        dim(what, done);
    }
}

fn dim(what: &gtk::Box, done: bool) {
    if done { what.add_css_class("done") } else { what.remove_css_class("done") }
}

fn set_tone(widget: &impl IsA<gtk::Widget>, tone: &Tone) {
    for (class, its) in [("neutral", Tone::Neutral), ("good", Tone::Good), ("warn", Tone::Warn), ("bad", Tone::Bad)] {
        if its == *tone { widget.add_css_class(class) } else { widget.remove_css_class(class) }
    }
}

/// A label whose text can refer to what the message's components hold.
pub struct Words {
    pub label: gtk::Label,
    /// Goes up as it's given another text, so what follows the last one's references stops.
    version: Rc<Cell<u32>>,
}

fn words(class: &str) -> (gtk::Widget, Parts) {
    let words = Words::new(class);
    (words.label.clone().upcast(), Parts::Words(words))
}

impl Words {
    pub fn new(class: &str) -> Words {
        Words { label: whole::label("", class), version: Rc::default() }
    }

    /// Shows [text] as [markup] makes it, again each time what it refers to in [state] changes.
    pub fn show(&self, text: &str, markup: impl Fn(&str, &State) -> String + 'static, state: &State) {
        self.set(&markup(text, state));
        let version = self.version.get() + 1;
        self.version.set(version);
        if !text.contains('$') {
            return;
        }
        let (label, current, text) = (self.label.downgrade(), self.version.clone(), text.to_string());
        state.on_change(move |state| {
            let Some(label) = label.upgrade().filter(|_| current.get() == version) else { return false };
            label.set_label(&markup(&text, state));
            true
        });
    }

    /// Shows [markup], leaving what's selected if it does already.
    fn set(&self, markup: &str) {
        if self.label.label() != markup {
            self.label.set_label(markup);
        }
    }
}
