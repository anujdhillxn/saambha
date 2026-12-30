//! Where the dot is, how it's being pressed or dragged, and where the chat shows: the state behind the
//! desktop's windows and its transitions, without the windows themselves.

use crate::status::Activity;
use crate::ui::dot;
use crate::ui::layout::{self, Point, Rect, Size};
use crate::ui::theme;

const EDGE: i32 = theme::SPACE_M; // the dot's first distance from the screen's corner
const DRAG_FROM: f64 = 4.0; // pixels the pointer moves with the button down before it's a drag, not a click

pub(super) struct Stage {
    screen: Size,
    at: Rect, // the dot's box
    press: Option<Press>,
    drag_from: Option<Rect>, // where the dot was when the drag started
    chat: Chat,
    open_once_placed: bool,
    status: Activity,
}

/// The pointer's button, down on the dot, and how far it's been dragged.
struct Press {
    moved: Option<(f64, f64)>,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Chat { Hidden, Card, Window }

pub(super) enum Release { Click, Cancel, Drop(Point) }

impl Stage {
    pub(super) fn new(open_once_placed: bool) -> Self {
        Self {
            screen: Size { width: 0, height: 0 },
            at: Rect { x: 0, y: 0, width: dot::BOX, height: dot::BOX },
            press: None, drag_from: None, chat: Chat::Hidden, open_once_placed,
            status: Activity::default(),
        }
    }

    pub(super) fn screen(&self) -> Size { self.screen }

    pub(super) fn at(&self) -> Rect { self.at }

    pub(super) fn chat(&self) -> Chat { self.chat }

    pub(super) fn status(&self) -> &Activity { &self.status }

    pub(super) fn set_status(&mut self, status: Activity) { self.status = status; }

    pub(super) fn pressed(&self) -> bool { self.press.is_some() }

    pub(super) fn dragging(&self) -> bool { self.drag_from.is_some() }

    pub(super) fn take_open_once_placed(&mut self) -> bool { std::mem::take(&mut self.open_once_placed) }

    pub(super) fn request_open(&mut self) -> Chat {
        if self.chat == Chat::Window { return Chat::Window; }
        if self.screen.width == 0 {
            self.open_once_placed = true;
            return Chat::Hidden;
        }
        Chat::Card
    }

    // Layout callbacks must not see an open card until the panel is attached and placed.
    pub(super) fn card_placed(&mut self) {
        self.chat = Chat::Card;
    }

    pub(super) fn close(&mut self) -> bool {
        if self.chat != Chat::Card { return false; }
        self.chat = Chat::Hidden;
        true
    }

    pub(super) fn pop_out(&mut self) -> Activity {
        self.chat = Chat::Window;
        self.status.clone()
    }

    pub(super) fn back_to_card(&mut self) -> bool {
        if self.chat != Chat::Window { return false; }
        self.chat = Chat::Hidden;
        true
    }

    pub(super) fn resize(&mut self, screen: Size, saved: impl FnOnce() -> Option<Point>) -> Option<(f64, f64)> {
        self.screen = screen;
        let movement = self.press.as_ref().and_then(|press| press.moved);
        if movement.is_none() {
            self.at = layout::place_dot(screen, saved(), dot::BOX, EDGE, 0);
        }
        movement
    }

    pub(super) fn press(&mut self) { self.press = Some(Press { moved: None }); }

    pub(super) fn drag(&mut self, dx: f64, dy: f64) -> Option<bool> {
        let press = self.press.as_mut()?;
        let first = press.moved.is_none();
        if first {
            if dx.hypot(dy) < DRAG_FROM { return None; }
            self.drag_from = Some(self.at);
        }
        press.moved = Some((dx, dy));
        Some(first)
    }

    pub(super) fn dragged_to(&self, dx: f64, dy: f64) -> Rect {
        let from = self.drag_from.unwrap_or(self.at);
        let moved = Rect { x: from.x + dx.round() as i32, y: from.y + dy.round() as i32, ..from };
        layout::keep_on(self.screen, moved, 0)
    }

    pub(super) fn release(&mut self, end: Option<(f64, f64)>) -> Option<Release> {
        let press = self.press.take()?;
        // GTK may report a final offset beyond the last update, or cancel without one.
        let Some((dx, dy)) = end.or(press.moved) else { return Some(Release::Cancel); };
        if press.moved.is_none() && dx.hypot(dy) < DRAG_FROM {
            return Some(Release::Click);
        }
        self.at = self.dragged_to(dx, dy);
        self.drag_from = None;
        Some(Release::Drop(Point { x: self.at.x, y: self.at.y }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_waits_for_placement_and_respects_the_window() {
        let mut stage = Stage::new(false);
        assert_eq!(stage.request_open(), Chat::Hidden);
        assert!(stage.open_once_placed);
        stage.resize(Size { width: 800, height: 600 }, || None);
        assert_eq!(stage.request_open(), Chat::Card);
        stage.card_placed();
        assert!(stage.close());
        assert!(!stage.close());
        stage.pop_out();
        assert_eq!(stage.request_open(), Chat::Window);
        assert!(!stage.close());
        assert!(stage.back_to_card());
        assert_eq!(stage.chat, Chat::Hidden);
        assert!(!stage.back_to_card());
        assert_eq!(stage.request_open(), Chat::Card);
    }

    #[test]
    fn drag_keeps_its_origin_across_resize_and_clamps_the_final_offset() {
        let mut stage = Stage::new(false);
        stage.resize(Size { width: 800, height: 600 }, || Some(Point { x: 100, y: 100 }));
        stage.press();
        assert_eq!(stage.drag(1., 1.), None);
        assert_eq!(stage.drag(DRAG_FROM, 0.), Some(true));
        assert_eq!(stage.drag(1., 0.), Some(false));
        assert_eq!(stage.resize(Size { width: 400, height: 300 }, || unreachable!()), Some((1., 0.)));
        assert!(matches!(stage.release(Some((900., -10.))), Some(Release::Drop(Point { x, y: 90 })) if x == 400 - dot::BOX));
        assert!(stage.drag_from.is_none());
        assert!(stage.release(None).is_none());
    }

    #[test]
    fn cancel_only_drops_an_existing_drag() {
        let mut stage = Stage::new(false);
        stage.resize(Size { width: 800, height: 600 }, || Some(Point { x: 100, y: 200 }));
        stage.press();
        assert!(matches!(stage.release(None), Some(Release::Cancel)));
        stage.press();
        assert!(matches!(stage.release(Some((1., 1.))), Some(Release::Click)));
        stage.press();
        stage.drag(-10., 10.);
        assert!(matches!(stage.release(None), Some(Release::Drop(Point { x: 90, y: 210 }))));
    }
}
