//! The working indicator, the dot's and the chat's: three dots appearing one after another (•, • •,
//! • • •), a step at a time. It wakes once a step, and only while it's shown.

use std::cell::RefCell;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{cairo, glib};

use crate::ui::theme;

pub const STEP: Duration = Duration::from_millis(350);
const DOTS: usize = 3;

/// How many dots show [elapsed] after the indicator began: one, two, three, then one again.
pub fn shown(elapsed: Duration) -> usize {
    (elapsed.as_micros() / STEP.as_micros()) as usize % DOTS + 1
}

/// How long after [elapsed] the next step comes.
pub fn until_next(elapsed: Duration) -> Duration {
    let into = elapsed.as_micros() % STEP.as_micros();
    Duration::from_micros((STEP.as_micros() - into) as u64)
}

/// The chat's working indicator, an icon-sized mark in the text's colour, told to a screen reader as "Working".
/// Every one shown steps together, on one shared timer.
pub fn indicator() -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder().content_width(theme::ICON).content_height(theme::ICON).halign(gtk::Align::Center)
        .can_target(false).css_classes(["working"]).accessible_role(gtk::AccessibleRole::Img).build();
    area.update_property(&[gtk::accessible::Property::Label("Working")]);
    area.set_draw_func(|area, cr, width, height| {
        let began = TICKER.with_borrow(|ticker| ticker.shown.began);
        let elapsed = Duration::from_micros((glib::monotonic_time() - began).max(0) as u64);
        draw(area, cr, f64::from(width), f64::from(height), shown(elapsed));
    });
    area.connect_map(|area| show(area.downgrade()));
    // A hidden or destroyed indicator stops the shared timer once none are left.
    area.connect_unmap(hide);
    area
}

thread_local! {
    static TICKER: RefCell<Ticker> = RefCell::new(Ticker { shown: Shown::default(), source: None });
}

/// The indicators shown, and the timer that steps them while there are any.
struct Ticker {
    shown: Shown<glib::WeakRef<gtk::DrawingArea>>,
    source: Option<glib::SourceId>,
}

fn show(area: glib::WeakRef<gtk::DrawingArea>) {
    TICKER.with_borrow_mut(|ticker| {
        if ticker.shown.add(area, glib::monotonic_time()) {
            ticker.source = Some(glib::timeout_add_local(STEP, tick));
        }
    });
}

fn hide(area: &gtk::DrawingArea) {
    TICKER.with_borrow_mut(|ticker| {
        if ticker.shown.keep(|shown| shown.upgrade().is_some_and(|shown| &shown != area))
            && let Some(source) = ticker.source.take()
        {
            source.remove();
        }
    });
}

fn tick() -> glib::ControlFlow {
    TICKER.with_borrow_mut(|ticker| {
        if ticker.shown.keep(|shown| shown.upgrade().is_some()) {
            ticker.source = None;
            return glib::ControlFlow::Break;
        }
        for area in ticker.shown.all.iter().filter_map(|area| area.upgrade()) {
            area.queue_draw();
        }
        glib::ControlFlow::Continue
    })
}

/// What's shown, and when the first of them was, so all step together from then.
struct Shown<T> {
    all: Vec<T>,
    began: i64,
}

impl<T> Default for Shown<T> {
    fn default() -> Self {
        Shown { all: Vec::new(), began: 0 }
    }
}

impl<T> Shown<T> {
    /// Adds [one], shown at [now]; whether it's the first, so the timer is to start.
    fn add(&mut self, one: T, now: i64) -> bool {
        let first = self.all.is_empty();
        if first {
            self.began = now;
        }
        self.all.push(one);
        first
    }

    /// Keeps those [still] shown; whether that leaves none, so the timer is to stop.
    fn keep(&mut self, still: impl FnMut(&T) -> bool) -> bool {
        let had = !self.all.is_empty();
        self.all.retain(still);
        had && self.all.is_empty()
    }
}

fn draw(area: &gtk::DrawingArea, cr: &cairo::Context, width: f64, height: f64, shown: usize) {
    let color = area.color();
    cr.set_source_rgba(color.red().into(), color.green().into(), color.blue().into(), color.alpha().into());
    let r = f64::from(theme::WORKING_DOT) / 2.0;
    let apart = (width - 2.0 * r) / (DOTS - 1) as f64;
    for i in 0..shown {
        cr.arc(r + apart * i as f64, height / 2.0, r, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn the_dots_appear_one_after_another_a_step_apart_then_start_over() {
        let counts: Vec<usize> = [0, 349, 350, 699, 700, 1049, 1050].map(ms).into_iter().map(shown).collect();
        assert_eq!(counts, [1, 1, 2, 2, 3, 3, 1]);
    }

    #[test]
    fn the_next_step_comes_on_the_steps_boundary() {
        assert_eq!(until_next(ms(0)), STEP);
        assert_eq!(until_next(ms(100)), ms(250));
        assert_eq!(until_next(ms(700)), STEP);
        assert_eq!(shown(ms(100) + until_next(ms(100))), 2);
    }

    #[test]
    fn the_timer_starts_with_the_first_shown_and_stops_with_the_last_hidden() {
        let mut shown = Shown::default();
        assert!(shown.add(1, 10));
        assert!(!shown.add(2, 20));
        assert_eq!(shown.began, 10, "the later one steps in time with the first");
        assert!(!shown.keep(|&one| one != 1));
        assert!(shown.keep(|&one| one != 2));
        assert!(!shown.keep(|_| false), "nothing left to stop twice");
        assert!(shown.add(3, 30));
        assert_eq!(shown.began, 30);
    }
}
