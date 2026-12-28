//! The panel's icons: a few strokes on a 24-unit grid, drawn 16 pixels tall in the text's colour. Each is
//! as wide as what it draws, so icons spaced evenly look evenly spaced, whatever their shapes.

use gtk::cairo;
use gtk::prelude::*;

use crate::ui::theme;

/// Polylines, each a list of points.
pub type Strokes = &'static [&'static [(f64, f64)]];

// Each spans a width that comes to whole pixels (see whole_pixels_wide), so its ink fills its box exactly.
// Three dots, one above the other: each a ring a line's width across, so its ink is a round dot.
pub const MENU: Strokes = &[
    &[(11.5, 5.5), (12.5, 5.5), (12.5, 6.5), (11.5, 6.5), (11.5, 5.5)],
    &[(11.5, 11.5), (12.5, 11.5), (12.5, 12.5), (11.5, 12.5), (11.5, 11.5)],
    &[(11.5, 17.5), (12.5, 17.5), (12.5, 18.5), (11.5, 18.5), (11.5, 17.5)],
];
pub const LOGS: Strokes = &[&[(4.0, 6.0), (20.0, 6.0)], &[(4.0, 12.0), (20.0, 12.0)], &[(4.0, 18.0), (14.0, 18.0)]];
pub const BRANCH: Strokes = &[&[(7.0, 4.0), (7.0, 20.0)], &[(7.0, 15.0), (17.0, 10.0), (17.0, 4.0)]];
pub const NEW: Strokes = &[&[(12.0, 4.0), (12.0, 20.0)], &[(4.0, 12.0), (20.0, 12.0)]];
pub const SEARCH: Strokes = &[&[(17.0, 10.5), (15.1, 15.1), (10.5, 17.0), (5.9, 15.1), (4.0, 10.5), (5.9, 5.9), (10.5, 4.0), (15.1, 5.9), (17.0, 10.5)],
    &[(15.1, 15.1), (20.0, 20.0)]];
pub const FILTER: Strokes = &[&[(4.0, 5.0), (20.0, 5.0), (14.0, 12.5), (14.0, 19.5), (10.0, 17.0), (10.0, 12.5), (4.0, 5.0)]];
pub const CLOSE: Strokes = &[&[(5.5, 12.0), (18.5, 12.0)]];
pub const CONVERSATIONS: Strokes = &[&[(4.0, 5.0), (20.0, 5.0), (20.0, 19.0), (4.0, 19.0), (4.0, 5.0)], &[(9.0, 5.0), (9.0, 19.0)]];
pub const SETTINGS: Strokes = &[
    &[(10., 2.), (14., 2.), (15., 5.), (18., 6.), (18., 5.), (20., 9.), (19., 11.), (19., 13.), (20., 15.), (18., 19.),
      (18., 18.), (15., 19.), (14., 22.), (10., 22.), (9., 19.), (6., 18.), (6., 19.), (4., 15.), (5., 13.), (5., 11.),
      (4., 9.), (6., 5.), (6., 6.), (9., 5.), (10., 2.)],
    &[(9., 11.), (11., 9.), (13., 9.), (15., 11.), (15., 13.), (13., 15.), (11., 15.), (9., 13.), (9., 11.)],
];
pub const CHATS: Strokes = &[&[(4.0, 5.0), (20.0, 5.0), (20.0, 16.0), (10.0, 16.0), (6.0, 20.0), (6.0, 16.0), (4.0, 16.0), (4.0, 5.0)]];
pub const TASKS: Strokes = &[&[(4.0, 7.0), (6.0, 9.0), (9.5, 5.5)], &[(13.0, 7.0), (20.0, 7.0)], &[(4.0, 16.0), (6.0, 18.0), (9.5, 14.5)], &[(13.0, 16.0), (20.0, 16.0)]];
pub const ARTIFACTS: Strokes = &[&[(4.0, 4.0), (20.0, 4.0), (20.0, 20.0), (4.0, 20.0), (4.0, 4.0)], &[(4.0, 9.5), (20.0, 9.5)], &[(11.0, 9.5), (11.0, 20.0)]];
pub const DONE: Strokes = &[&[(4.0, 12.0), (9.5, 17.5), (20.0, 7.0)]];
pub const EXPAND: Strokes = &[&[(5.5, 9.0), (12.0, 15.5), (18.5, 9.0)]];
pub const COLLAPSE: Strokes = &[&[(5.5, 15.0), (12.0, 8.5), (18.5, 15.0)]];
pub const PREVIOUS: Strokes = &[&[(15.5, 5.5), (8.5, 12.0), (15.5, 18.5)]];
pub const NEXT: Strokes = &[&[(8.5, 5.5), (15.5, 12.0), (8.5, 18.5)]];
pub const SEND: Strokes = &[&[(12.0, 19.0), (12.0, 5.0)], &[(5.5, 11.5), (12.0, 5.0), (18.5, 11.5)]];
pub const STOP: Strokes = &[&[(7.0, 7.0), (17.0, 7.0), (17.0, 17.0), (7.0, 17.0), (7.0, 7.0)]];
pub const PAUSE: Strokes = &[&[(8.5, 6.0), (8.5, 18.0)], &[(15.5, 6.0), (15.5, 18.0)]];
// Out of a box, to a window of its own; and back into it.
pub const POP_OUT: Strokes = &[&[(11.0, 4.0), (4.0, 4.0), (4.0, 20.0), (20.0, 20.0), (20.0, 13.0)], &[(14.0, 4.0), (20.0, 4.0), (20.0, 10.0)], &[(20.0, 4.0), (11.0, 13.0)]];
pub const POP_IN: Strokes = &[&[(11.0, 4.0), (4.0, 4.0), (4.0, 20.0), (20.0, 20.0), (20.0, 13.0)], &[(20.0, 4.0), (12.0, 12.0)], &[(12.0, 6.0), (12.0, 12.0), (18.0, 12.0)]];
// The window's own: minimize, maximize and close.
pub const MINIMIZE: Strokes = &[&[(5.5, 18.5), (18.5, 18.5)]];
pub const MAXIMIZE: Strokes = &[&[(5.5, 5.5), (18.5, 5.5), (18.5, 18.5), (5.5, 18.5), (5.5, 5.5)]];
pub const QUIT: Strokes = &[&[(5.5, 5.5), (18.5, 18.5)], &[(18.5, 5.5), (5.5, 18.5)]];
pub const PLAY: Strokes = &[&[(8.0, 6.0), (18.0, 12.0), (8.0, 18.0), (8.0, 6.0)]];
pub const PIN: Strokes = &[&[(8.5, 4.0), (15.5, 4.0)], &[(9.5, 4.0), (9.5, 10.0), (7.0, 14.0), (17.0, 14.0), (14.5, 10.0), (14.5, 4.0)], &[(12.0, 14.0), (12.0, 20.0)]];
pub const DELETE: Strokes = &[&[(5.5, 7.0), (18.5, 7.0)], &[(9.5, 7.0), (9.5, 4.5), (14.5, 4.5), (14.5, 7.0)], &[(7.5, 7.0), (8.5, 19.5), (15.5, 19.5), (16.5, 7.0)]];
// A message's: a sheet over another; an arrow turning into the run; a pencil; and back round to the input.
pub const COPY: Strokes = &[&[(9.5, 9.0), (18.5, 9.0), (18.5, 20.0), (9.5, 20.0), (9.5, 9.0)], &[(6.5, 15.0), (5.5, 15.0), (5.5, 4.0), (14.5, 4.0), (14.5, 5.0)]];
pub const STEER: Strokes = &[&[(5.5, 5.0), (5.5, 14.0), (18.5, 14.0)], &[(13.5, 9.0), (18.5, 14.0), (13.5, 19.0)]];
pub const EDIT: Strokes = &[&[(5.5, 18.5), (6.5, 14.0), (15.0, 5.5), (18.5, 9.0), (10.0, 17.5), (5.5, 18.5)], &[(12.5, 8.0), (16.0, 11.5)]];
pub const USE_AGAIN: Strokes = &[&[(10.0, 5.0), (5.5, 9.5), (10.0, 14.0)], &[(5.5, 9.5), (15.0, 9.5), (18.5, 12.0), (18.5, 16.5), (15.0, 19.0), (11.0, 19.0)]];

const GRID: f64 = 24.0;
const LINE: f64 = 2.0;

pub fn new(strokes: Strokes) -> gtk::DrawingArea {
    let (left, width) = ink(strokes);
    let area = gtk::DrawingArea::builder().content_width((width * unit()).round() as i32).content_height(theme::ICON)
        .halign(gtk::Align::Center).valign(gtk::Align::Center).can_target(false).build();
    area.set_draw_func(move |area, cr, _, _| {
        cr.scale(unit(), unit());
        cr.translate(-left, 0.0);
        for stroke in strokes {
            for (i, &(x, y)) in stroke.iter().enumerate() {
                if i == 0 { cr.move_to(x, y) } else { cr.line_to(x, y) }
            }
        }
        let color = area.color();
        cr.set_source_rgba(color.red().into(), color.green().into(), color.blue().into(), color.alpha().into());
        cr.set_line_width(LINE);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        let _ = cr.stroke();
    });
    area
}

fn unit() -> f64 {
    f64::from(theme::ICON) / GRID
}

/// Where [strokes]' ink starts across the grid, and how wide it is: the round caps reach half a line
/// past the ends.
fn ink(strokes: Strokes) -> (f64, f64) {
    let xs = strokes.iter().flat_map(|stroke| stroke.iter().map(|&(x, _)| x));
    let (min, max) = xs.fold((f64::MAX, f64::MIN), |(min, max), x| (min.min(x), max.max(x)));
    (min - LINE / 2.0, max - min + LINE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_pixels_wide() {
        for strokes in [MENU, LOGS, BRANCH, NEW, SEARCH, FILTER, CLOSE, CONVERSATIONS, CHATS, TASKS, ARTIFACTS, SETTINGS, DONE, EXPAND, COLLAPSE, PREVIOUS, NEXT, SEND, STOP, PAUSE, PLAY, POP_OUT, POP_IN, MINIMIZE, MAXIMIZE, QUIT, PIN, DELETE, COPY, STEER, EDIT, USE_AGAIN] {
            let pixels = ink(strokes).1 * unit();
            assert!((pixels - pixels.round()).abs() < 1e-9, "{strokes:?} is {pixels} pixels wide");
        }
    }

    #[test]
    fn menu_is_three_dots_one_above_another() {
        assert_eq!(MENU.len(), 3);
        assert_eq!(ink(MENU).1, LINE + 1.0);
        let xs = |dot: &[(f64, f64)]| dot.iter().map(|p| p.0).fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
        assert!(MENU.iter().all(|dot| xs(dot) == xs(MENU[0])), "the dots don't share their x");
        let tops: Vec<f64> = MENU.iter().map(|dot| dot[0].1).collect();
        assert!(tops.windows(2).all(|pair| pair[1] > pair[0] + LINE), "{tops:?}");
    }
}
