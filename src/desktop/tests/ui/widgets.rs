use super::*;

/// Every problem under [widget]: children overlapping in a row or column, poking out of what holds
/// them (but what scrolls or fades out, which is bigger than its place on purpose), and text cut off.
pub(super) fn walk(widget: &gtk::Widget, card: &gtk::Widget, problems: &mut Vec<String>) {
    if widget.is::<gtk::Scrollbar>() {
        return; // GTK lays out its own parts, the slider a pixel past its trough
    }
    let children = shown_children(widget);
    let outer = bounds(widget, card);
    let exceeds = widget.is::<gtk::ScrolledWindow>() || widget.is::<gtk::Viewport>() || widget.type_().name() == "SaambhaFadedLabel";
    for child in &children {
        let inner = bounds(child, card);
        if !exceeds && !within(&inner, &outer) {
            problems.push(format!("{} ({}) pokes out of {} ({})", name(child), show(&inner), name(widget), show(&outer)));
        }
        if let Some(label) = child.downcast_ref::<gtk::Label>() {
            let natural = label.layout().pixel_size().0;
            let cut = (label.width() as f32) + EPSILON < natural as f32 && label.ellipsize() == gtk::pango::EllipsizeMode::None && !label.wraps();
            if cut {
                problems.push(format!("{} is cut off: {} wide, its text {natural}", name(child), label.width()));
            }
        }
    }
    if widget.is::<gtk::Box>() || widget.is::<gtk::ListBox>() {
        for (i, a) in children.iter().enumerate() {
            for b in &children[i + 1..] {
                if overlap(&bounds(a, card), &bounds(b, card)) {
                    problems.push(format!("{} and {} overlap in {}", name(a), name(b), name(widget)));
                }
            }
        }
    }
    for child in &children {
        walk(child, card, problems);
    }
}

/// [widget]'s children that are shown and take up room.
pub(super) fn shown_children(widget: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut shown = Vec::new();
    let mut child = widget.first_child();
    while let Some(this) = child {
        if this.get_visible() && this.is_child_visible() && this.width() > 0 && this.height() > 0 {
            shown.push(this.clone());
        }
        child = this.next_sibling();
    }
    shown
}

/// Whether [widget] and everything between it and [root] is set to show.
pub(super) fn shown_in(widget: &gtk::Widget, root: &gtk::Widget) -> bool {
    let mut at = Some(widget.clone());
    while let Some(this) = at {
        if !this.get_visible() || !this.is_child_visible() {
            return false;
        }
        if &this == root {
            return true;
        }
        at = this.parent();
    }
    true
}

/// The widgets under [widget] (it too) with the CSS class [class], shown or not, in order.
pub(super) fn all(widget: &gtk::Widget, class: &str) -> Vec<gtk::Widget> {
    let mut found = Vec::new();
    if widget.has_css_class(class) {
        found.push(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(this) = child {
        found.extend(all(&this, class));
        child = this.next_sibling();
    }
    found
}

pub(super) fn find(widget: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    all(widget, class).into_iter().next()
}

/// The button under [widget] with the tooltip [tooltip].
pub(super) fn button(widget: &gtk::Widget, tooltip: &str) -> Option<gtk::Widget> {
    all(widget, "icon").into_iter().find(|b| b.tooltip_text().as_deref() == Some(tooltip))
}

pub(super) fn first_of<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<T> {
    if let Some(found) = widget.downcast_ref::<T>() {
        return Some(found.clone());
    }
    let mut child = widget.first_child();
    while let Some(this) = child {
        if let Some(found) = first_of::<T>(&this) {
            return Some(found);
        }
        child = this.next_sibling();
    }
    None
}

/// The conversation's side of the panel: the card's last part.
pub(super) fn main_widget(world: &World) -> gtk::Widget {
    world.card.last_child().and_then(|body| body.last_child()).unwrap()
}

/// The card within its border: where the header and the row below it are laid out.
pub(super) fn inside_the_border(world: &World) -> graphene::Rect {
    let card = bounds(&world.card, &world.card);
    let h = theme::HAIRLINE as f32;
    graphene::Rect::new(card.x() + h, card.y() + h, card.width() - 2.0 * h, card.height() - 2.0 * h)
}

pub(super) fn main_side(world: &World) -> graphene::Rect {
    bounds(&main_widget(world), &world.card)
}

/// What [widget] shows: an icon button's glyph (as wide as its ink), anything else's own box.
pub(super) fn drawn(widget: &gtk::Widget, card: &gtk::Widget) -> graphene::Rect {
    match widget.first_child().filter(|_| widget.has_css_class("icon")) {
        Some(glyph) => bounds(&glyph, card),
        None => bounds(widget, card),
    }
}

pub(super) fn bounds(widget: &impl IsA<gtk::Widget>, card: &gtk::Widget) -> graphene::Rect {
    widget.compute_bounds(card).unwrap_or_else(|| panic!("{} has no bounds", name(widget.upcast_ref())))
}

pub(super) fn within(inner: &graphene::Rect, outer: &graphene::Rect) -> bool {
    inner.x() + EPSILON >= outer.x() && inner.y() + EPSILON >= outer.y()
        && inner.x() + inner.width() <= outer.x() + outer.width() + EPSILON
        && inner.y() + inner.height() <= outer.y() + outer.height() + EPSILON
}

pub(super) fn overlap(a: &graphene::Rect, b: &graphene::Rect) -> bool {
    a.x() + EPSILON < b.x() + b.width() && b.x() + EPSILON < a.x() + a.width()
        && a.y() + EPSILON < b.y() + b.height() && b.y() + EPSILON < a.y() + a.height()
}

/// A widget, as a person would know it: its kind, its classes, and its words.
pub(super) fn name(widget: &gtk::Widget) -> String {
    let words = widget.downcast_ref::<gtk::Label>().map(|l| format!(" {:?}", l.label().chars().take(30).collect::<String>()))
        .or_else(|| widget.downcast_ref::<gtk::Button>().and_then(|b| b.tooltip_text()).map(|t| format!(" {t:?}")))
        .unwrap_or_default();
    format!("{}{}{words}", widget.type_().name(), widget.css_classes().iter().map(|c| format!(".{c}")).collect::<String>())
}

pub(super) fn show(rect: &graphene::Rect) -> String {
    format!("{},{} {}x{}", rect.x(), rect.y(), rect.width(), rect.height())
}

pub(super) fn report(problems: Vec<String>) -> Result<(), String> {
    if problems.is_empty() { Ok(()) } else { Err(problems.iter().map(|p| format!("  {p}")).collect::<Vec<_>>().join("\n")) }
}

pub(super) fn settle(w: &World) {
    wait_for(|| w.panel.settled(), "the panel to settle");
    while glib::MainContext::default().iteration(false) {}
}
