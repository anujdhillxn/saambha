//! The dot: a disc with the mascot posed as what Saambha is doing, drawn with Cairo, in its own small
//! window and, while it's dragged, on the stage. It draws frames only while something about it moves
//! (a ring, a transition), so a dot left alone costs nothing.

use std::cell::RefCell;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{cairo, glib};

use crate::status::State;
use crate::ui::motion::{Ease, Tween};
use crate::ui::pose;
use crate::ui::theme::{self, Rgba};
use crate::ui::working;

/// The dot's box: the disc in its middle, the rest for its glow and rings.
pub const BOX: i32 = 72;
const RADIUS: f64 = 20.0;
const POSE: f64 = 32.0; // the mascot's square, inside the disc
const BADGE: f64 = 7.5; // the badge's radius, centred on the disc's rim at its top right
const BADGE_TYPE: f64 = 10.0;

const FAST: Duration = Duration::from_millis(150);
const MEDIUM: Duration = Duration::from_millis(250);
const SLOW: Duration = Duration::from_millis(500);

const HOVERED: f64 = 1.14; // its size, hovered
const PRESSED: f64 = 0.92;

/// What the dot shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub state: State,
    pub speaking: bool,
    /// How many conversations have a run going on (commands' and tasks'), shown on a badge.
    pub running: usize,
}

#[derive(Clone)]
pub struct DotView {
    area: gtk::DrawingArea,
    dot: Rc<RefCell<Dot>>,
}

impl DotView {
    /// A dot showing [look]; [away] if it starts faded away. It draws a frame every [frame] while it moves.
    pub fn new(look: Look, away: bool, frame: Duration) -> Self {
        // A plain DrawingArea is a generic widget, which AT-SPI leaves out: as an image it's exposed, with its status line.
        let area = gtk::DrawingArea::builder().content_width(BOX).content_height(BOX).accessible_role(gtk::AccessibleRole::Img).build();
        area.update_property(&[gtk::accessible::Property::Label("Saambha")]);
        let dot = Rc::new(RefCell::new(Dot::new(look, away, frame)));
        area.set_draw_func({
            let dot = dot.clone();
            move |_, cr, width, height| dot.borrow().draw(cr, f64::from(width) / 2.0, f64::from(height) / 2.0, clock())
        });
        Self { area, dot }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    /// Shows [line] as the dot's tooltip and accessible description.
    pub fn set_status_line(&self, line: &str) {
        self.area.set_tooltip_text(Some(line));
        self.area.update_property(&[gtk::accessible::Property::Description(line)]);
    }

    pub fn look(&self) -> Look {
        self.dot.borrow().look
    }

    pub fn set_look(&self, look: Look) {
        self.change(|dot, now| {
            if look.state != dot.look.state {
                dot.since = now;
            }
            dot.look = look;
        });
    }

    pub fn hovered(&self) -> bool {
        self.dot.borrow().hovered
    }

    /// Whether the pointer is over the disc.
    pub fn set_hovered(&self, hovered: bool) {
        self.change(|dot, _| dot.hovered = hovered);
    }

    /// Whether the disc is pressed.
    pub fn set_pressed(&self, pressed: bool) {
        self.change(|dot, _| dot.pressed = pressed);
    }

    /// Whether the dot fades away (while it's shown elsewhere).
    pub fn set_away(&self, away: bool) {
        self.change(|dot, now| dot.opacity.head(if away { 0.0 } else { 1.0 }, now, FAST, Ease::EASE));
    }

    /// Whether ([x], [y]) is on the disc.
    pub fn on_disc(&self, x: f64, y: f64) -> bool {
        let (cx, cy) = (f64::from(self.area.width()) / 2.0, f64::from(self.area.height()) / 2.0);
        (x - cx).hypot(y - cy) <= RADIUS * self.dot.borrow().scale()
    }

    fn change(&self, change: impl FnOnce(&mut Dot, i64)) {
        let now = clock();
        {
            let mut dot = self.dot.borrow_mut();
            change(&mut dot, now);
            dot.retarget(now);
        }
        self.area.queue_draw();
        self.animate(now);
    }

    /// Draws frames while something moves.
    fn animate(&self, now: i64) {
        let mut dot = self.dot.borrow_mut();
        if dot.ticking.is_some() {
            return;
        }
        if let Some(delay) = dot.next_frame(now) {
            dot.ticking = Some(self.schedule(delay));
        }
    }

    fn schedule(&self, delay: Duration) -> glib::SourceId {
        let (dot, area) = (Rc::downgrade(&self.dot), self.area.downgrade());
        glib::timeout_add_local_once(delay, move || {
            let (Some(dot), Some(area)) = (dot.upgrade(), area.upgrade()) else { return };
            area.queue_draw();
            let view = DotView { area, dot };
            let next = view.dot.borrow().next_frame(clock());
            view.dot.borrow_mut().ticking = next.map(|delay| view.schedule(delay));
        })
    }
}

fn clock() -> i64 {
    glib::monotonic_time()
}

fn elapsed(since: i64, now: i64) -> Duration {
    Duration::from_micros((now - since).max(0) as u64)
}

struct Dot {
    look: Look,
    since: i64, // when the state began, for its looping animation
    hovered: bool,
    pressed: bool,
    color_from: Rgba,
    color_to: Rgba,
    color: Tween, // from color_from (0) to color_to (1)
    hover: Tween, // 1 hovered, for the glow and the ring
    opacity: Tween,
    frame: Duration,
    ticking: Option<glib::SourceId>, // the next frame's timer
}

impl Dot {
    fn new(look: Look, away: bool, frame: Duration) -> Self {
        let color = theme::state(look.state);
        Dot {
            look,
            since: clock(),
            hovered: false,
            pressed: false,
            color_from: color,
            color_to: color,
            color: Tween::still(1.0),
            hover: Tween::still(0.0),
            opacity: Tween::still(if away { 0.0 } else { 1.0 }),
            frame,
            ticking: None,
        }
    }

    /// Speaking, it's a stop button while hovered.
    fn stopping(&self) -> bool {
        self.look.speaking && self.hovered
    }

    /// Its size, against its size at rest.
    fn scale(&self) -> f64 {
        if self.pressed { PRESSED } else if self.hovered { HOVERED } else { 1.0 }
    }

    /// Heads to what the look, the pointer and the button call for.
    fn retarget(&mut self, now: i64) {
        let color = if self.stopping() { theme::STOP } else { theme::state(self.look.state) };
        if color != self.color_to {
            self.color_from = self.current_color(now);
            self.color_to = color;
            self.color = Tween::still(0.0);
            self.color.head(1.0, now, SLOW, Ease::EASE);
        }
        self.hover.head(if self.hovered { 1.0 } else { 0.0 }, now, MEDIUM, Ease::EASE);
    }

    fn current_color(&self, now: i64) -> Rgba {
        self.color_from.mix(self.color_to, self.color.value(now))
    }

    fn looping(&self) -> bool {
        match self.look.state {
            State::Listening | State::Asking => true,
            State::Working => !self.stopping(),
            State::Ready | State::Cold => false,
        }
    }

    fn tweening(&self, now: i64) -> bool {
        [self.color, self.hover, self.opacity].iter().any(|t| !t.done(now))
    }

    fn moving(&self, now: i64) -> bool {
        (self.looping() && self.opacity.target() > 0.0) || self.tweening(now)
    }

    /// How long until the next frame, if there's one to draw: working alone, only its next step.
    fn next_frame(&self, now: i64) -> Option<Duration> {
        if !self.moving(now) {
            return None;
        }
        Some(match self.look.state {
            State::Working if !self.tweening(now) => working::until_next(elapsed(self.since, now)),
            _ => self.frame,
        })
    }

    fn draw(&self, cr: &cairo::Context, cx: f64, cy: f64, now: i64) {
        let opacity = self.opacity.value(now);
        if opacity <= 0.0 {
            return;
        }
        let color = self.current_color(now);
        let hover = self.hover.value(now);
        let scale = self.scale();
        let r = RADIUS * scale;
        let seconds = (now - self.since) as f64 / 1e6;

        cr.push_group();
        soft_disc(cr, cx, cy + 3.0 + hover, r, 10.0 + 4.0 * hover, theme::SHADOW);
        if hover > 0.0 {
            soft_disc(cr, cx, cy, r, 16.0, color.fade(0.45 * hover));
        }

        // The disc, lit from its top left, with a thin rim in the state's colour.
        let light = cairo::RadialGradient::new(cx - 0.3 * r, cy - 0.4 * r, 0.0, cx - 0.3 * r, cy - 0.4 * r, 1.91 * r);
        add_stop(&light, 0.0, theme::DISC_LIGHT);
        add_stop(&light, 0.7, theme::DISC);
        cr.arc(cx, cy, r, 0.0, TAU);
        let _ = cr.set_source(&light);
        let _ = cr.fill();
        set_color(cr, color.fade(0.35 + 0.35 * hover));
        cr.set_line_width(1.0);
        cr.arc(cx, cy, r - 0.5, 0.0, TAU);
        let _ = cr.stroke();

        set_color(cr, color);
        if self.stopping() {
            let side = 14.0 * scale;
            rounded_rect(cr, cx - side / 2.0, cy - side / 2.0, side, side, 3.0 * scale);
            let _ = cr.fill();
        } else {
            pose::of(self.look.state, self.look.speaking).draw(cr, cx, cy, POSE * scale);
        }

        match self.look.state {
            State::Listening => ripples(cr, cx, cy, scale, color, seconds),
            State::Working if !self.stopping() => working_dots(cr, cx, cy, scale, color, elapsed(self.since, now)),
            State::Asking => pulse(cr, cx, cy, scale, color, seconds),
            _ => {}
        }
        if let Some(count) = badge_text(self.look.running) {
            badge(cr, cx + r * FRAC_PI_4.cos(), cy - r * FRAC_PI_4.sin(), scale, &count);
        }
        let _ = cr.pop_group_to_source();
        let _ = cr.paint_with_alpha(opacity);
    }
}

fn set_color(cr: &cairo::Context, color: Rgba) {
    cr.set_source_rgba(color.red, color.green, color.blue, color.alpha);
}

fn add_stop(gradient: &cairo::Gradient, offset: f64, color: Rgba) {
    gradient.add_color_stop_rgba(offset, color.red, color.green, color.blue, color.alpha);
}

/// A disc of radius [r] blurred over [blur] pixels, like a CSS box-shadow.
fn soft_disc(cr: &cairo::Context, cx: f64, cy: f64, r: f64, blur: f64, color: Rgba) {
    let outer = r + blur / 2.0;
    let gradient = cairo::RadialGradient::new(cx, cy, 0.0, cx, cy, outer);
    add_stop(&gradient, (r - blur / 2.0).max(0.0) / outer, color);
    add_stop(&gradient, r / outer, color.fade(0.5));
    add_stop(&gradient, 1.0, color.fade(0.0));
    cr.arc(cx, cy, outer, 0.0, TAU);
    let _ = cr.set_source(&gradient);
    let _ = cr.fill();
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    let r = radius.min(width / 2.0).min(height / 2.0);
    cr.new_sub_path();
    cr.arc(x + width - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + width - r, y + height - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + height - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

/// What the badge says of [running] runs, if there are any.
pub fn badge_text(running: usize) -> Option<String> {
    match running {
        0 => None,
        1..=9 => Some(running.to_string()),
        _ => Some("9+".into()),
    }
}

/// The dot's status line, its tooltip and accessible description: [line], and the badge's number while it shows.
pub fn status_line(line: &str, running: usize) -> String {
    match badge_text(running) {
        Some(count) => format!("{line} · {count} running"),
        None => line.to_owned(),
    }
}

/// An amber disc of radius [r] at ([x], [y]) with [text] centred on it.
pub fn draw_badge(cr: &cairo::Context, x: f64, y: f64, r: f64, text: &str) {
    set_color(cr, theme::WORKING);
    cr.arc(x, y, r, 0.0, TAU);
    let _ = cr.fill();
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(r * (BADGE_TYPE / BADGE) * if text.len() > 1 { 0.8 } else { 1.0 });
    let Ok(extents) = cr.text_extents(text) else { return };
    set_color(cr, theme::DISC);
    cr.move_to(x - extents.x_bearing() - extents.width() / 2.0, y - extents.y_bearing() - extents.height() / 2.0);
    let _ = cr.show_text(text);
}

/// A small disc at ([x], [y]) with [text] on it, ringed in the disc's colour to stand off its rim.
fn badge(cr: &cairo::Context, x: f64, y: f64, scale: f64, text: &str) {
    let r = BADGE * scale;
    set_color(cr, theme::DISC);
    cr.arc(x, y, r + 1.5 * scale, 0.0, TAU);
    let _ = cr.fill();
    draw_badge(cr, x, y, r, text);
}

/// Listening: rings rippling out of the disc, one after the other.
fn ripples(cr: &cairo::Context, cx: f64, cy: f64, scale: f64, color: Rgba, elapsed: f64) {
    const PERIOD: f64 = 1.4;
    for delay in [0.0, PERIOD / 2.0] {
        if elapsed < delay {
            continue;
        }
        let out = Ease::OUT.at(((elapsed - delay) / PERIOD).fract());
        let grown = scale * (1.0 + 0.75 * out);
        set_color(cr, color.fade(0.7 * (1.0 - out)));
        cr.set_line_width(2.0 * grown);
        cr.arc(cx, cy, (RADIUS - 1.0) * grown, 0.0, TAU);
        let _ = cr.stroke();
    }
}

/// Working: dots along the bottom rim, below the mascot, appearing one after another from the left.
fn working_dots(cr: &cairo::Context, cx: f64, cy: f64, scale: f64, color: Rgba, elapsed: Duration) {
    let r = theme::DOT_WORKING_REACH * scale;
    set_color(cr, color);
    for i in 0..working::shown(elapsed) {
        let angle = FRAC_PI_2 + theme::DOT_WORKING_APART * (1.0 - i as f64);
        cr.arc(cx + r * angle.cos(), cy + r * angle.sin(), theme::DOT_WORKING_RADIUS * scale, 0.0, TAU);
        let _ = cr.fill();
    }
}

/// Asking: a ring pulsing around the disc.
fn pulse(cr: &cairo::Context, cx: f64, cy: f64, scale: f64, color: Rgba, elapsed: f64) {
    const PERIOD: f64 = 0.9; // each way
    let half = elapsed / PERIOD;
    let way = if (half as u64).is_multiple_of(2) { half.fract() } else { 1.0 - half.fract() };
    let swell = Ease::IN_OUT.at(way);
    set_color(cr, color.fade(0.4 + 0.5 * swell));
    cr.set_line_width(2.0 * scale);
    cr.arc(cx, cy, 23.0 * scale * (1.0 + 0.12 * swell), 0.0, TAU);
    let _ = cr.stroke();
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(100);

    fn look(state: State) -> Look {
        Look { state, speaking: false, running: 0 }
    }

    /// When a dot draws its frames from [now], each when the one before asks, until it's still or [limit] are drawn.
    fn frames(dot: &Dot, mut now: i64, limit: usize) -> Vec<i64> {
        let mut drawn = Vec::new();
        while let Some(delay) = dot.next_frame(now).filter(|_| drawn.len() < limit) {
            now += delay.as_micros() as i64;
            drawn.push(now);
        }
        drawn
    }

    #[test]
    fn a_transition_draws_a_frame_each_interval_until_it_ends() {
        let mut dot = Dot::new(look(State::Ready), false, FRAME);
        let now = clock();
        dot.hovered = true;
        dot.retarget(now);
        let step = FRAME.as_micros() as i64;
        // the hover takes MEDIUM (250 ms): frames at 100, 200 and 300 ms, when it's still
        assert_eq!(frames(&dot, now, 100), [1, 2, 3].map(|n| now + n * step));
    }

    #[test]
    fn its_drawn_at_its_full_size_at_once_when_hovered_and_pressed() {
        const ZOOM: f64 = 4.0;
        let side = BOX * ZOOM as i32;
        // the disc's radius in the first frame, along its middle row: only the disc is opaque
        let drawn = |dot: &Dot, now: i64| {
            let mut surface = cairo::ImageSurface::create(cairo::Format::A8, side, side).unwrap();
            {
                let cr = cairo::Context::new(&surface).unwrap();
                cr.scale(ZOOM, ZOOM);
                dot.draw(&cr, f64::from(BOX) / 2.0, f64::from(BOX) / 2.0, now);
            }
            let stride = surface.stride() as usize;
            let row = side as usize / 2 * stride;
            let opaque = surface.data().unwrap()[row..row + side as usize].iter().filter(|&&alpha| alpha >= 250).count();
            opaque as f64 / 2.0 / ZOOM
        };
        let mut dot = Dot::new(look(State::Ready), false, FRAME);
        let now = clock();
        for (hovered, pressed, scale) in [(false, false, 1.0), (true, false, 1.14), (true, true, 0.92), (true, false, 1.14), (false, false, 1.0)] {
            (dot.hovered, dot.pressed) = (hovered, pressed);
            dot.retarget(now);
            let radius = drawn(&dot, now);
            assert!((radius - RADIUS * scale).abs() < 0.5, "hovered: {hovered}, pressed: {pressed}: {radius}");
        }
    }

    #[test]
    fn a_working_dot_draws_only_its_steps_and_a_still_one_draws_nothing() {
        let now = clock();
        let mut dot = Dot::new(look(State::Working), false, FRAME);
        dot.since = now;
        let step = working::STEP.as_micros() as i64;
        let working = frames(&dot, now, 50);
        assert_eq!(working.len(), 50);
        assert!(working.iter().enumerate().all(|(i, &at)| at == now + (i as i64 + 1) * step));
        assert!(frames(&Dot::new(look(State::Ready), false, FRAME), now, 50).is_empty());
        assert!(frames(&Dot::new(look(State::Working), true, FRAME), now, 50).is_empty());
    }

    #[test]
    fn a_working_dot_draws_every_frame_while_a_transition_runs() {
        let now = clock();
        let mut dot = Dot::new(look(State::Working), false, FRAME);
        dot.hovered = true;
        dot.retarget(now);
        assert_eq!(dot.next_frame(now), Some(FRAME));
    }

    #[test]
    fn the_working_dots_stay_below_the_mascot_off_the_badge_and_in_the_box() {
        let mut surface = cairo::ImageSurface::create(cairo::Format::A8, BOX, BOX).unwrap();
        let centre = f64::from(BOX) / 2.0;
        {
            let cr = cairo::Context::new(&surface).unwrap();
            working_dots(&cr, centre, centre, HOVERED, theme::WORKING, 2 * working::STEP);
        }
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let covered: Vec<(f64, f64)> = data.iter().enumerate().filter(|&(_, &alpha)| alpha > 0)
            .map(|(i, _)| ((i % stride) as f64 + 0.5 - centre, (i / stride) as f64 + 0.5 - centre)).collect();
        assert!(!covered.is_empty());
        for (x, y) in covered {
            assert!(y > 0.0 && x.hypot(y) > RADIUS - 1.0, "a dot at {x}, {y}");
        }
    }

    #[test]
    fn the_badge_counts_the_runs_and_is_gone_without_any() {
        assert_eq!([0, 1, 9, 12].map(badge_text), [None, Some("1".into()), Some("9".into()), Some("9+".into())]);
    }

    #[test]
    fn the_status_line_ends_with_the_badges_number_while_it_shows() {
        assert_eq!(status_line("Ready", 0), "Ready");
        assert_eq!(status_line("Thinking", 2), "Thinking · 2 running");
        assert_eq!(status_line("Thinking", 12), "Thinking · 9+ running");
    }

    #[test]
    fn the_badge_fits_in_the_dots_box_however_its_scaled() {
        // how far from the centre it reaches, across and up alike
        let reach = (RADIUS * FRAC_PI_4.cos() + BADGE + 1.5) * HOVERED;
        assert!(reach < f64::from(BOX) / 2.0);
    }

    #[test]
    fn every_pose_fits_on_the_disc_within_its_rim() {
        const ZOOM: f64 = 4.0;
        let side = BOX * ZOOM as i32;
        let centre = f64::from(side) / 2.0;
        let looks = [State::Ready, State::Cold, State::Listening, State::Working, State::Asking].map(|state| (state, false));
        for (state, speaking) in looks.into_iter().chain([(State::Working, true)]) {
            let mut surface = cairo::ImageSurface::create(cairo::Format::A8, side, side).unwrap();
            let stride = surface.stride() as usize;
            {
                let cr = cairo::Context::new(&surface).unwrap();
                pose::of(state, speaking).draw(&cr, centre, centre, POSE * ZOOM);
            }

            for (i, &covered) in surface.data().unwrap().iter().enumerate() {
                let (x, y) = ((i % stride) as f64 + 0.5 - centre, (i / stride) as f64 + 0.5 - centre);
                assert!(covered == 0 || x.hypot(y) < (RADIUS - 1.0) * ZOOM, "{state:?} (speaking: {speaking}) at {x}, {y}");
            }
        }
    }
}
