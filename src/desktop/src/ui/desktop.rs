//! The app: the dot, floating above the other windows and showing what Saambha is doing, and the
//! stage below it, see-through over the whole screen. A click on the dot opens the chat panel (or,
//! while Saambha speaks, stops it) and a drag moves it: while dragged, the dot's window stays where
//! the drag started, so the pointer's positions there stay steady, and the stage draws the dot under
//! the pointer instead; once dropped, the dot's window goes there. The stage shows the chat panel,
//! and takes clicks only on the open card: clicks elsewhere go to the windows
//! below, and the panel stays open until its close button (or Escape, or the dot). The chat can leave
//! the card for a window of its own, and come back: while it's there, the dot is put away.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::ui::chat_window::{ChatWindow, Placement};
use crate::ui::dot::{self, DotView, Look};
use crate::ui::layout::{self, Point, Rect, Size};
use crate::ui::logs;
use crate::ui::{layer_shell, overlay, x11};
use crate::ui::panel::Panel;
use crate::ui::saved::Saved;
use crate::ui::server::Server;
use crate::ui::theme;
use crate::status::Activity;

const EDGE: i32 = theme::SPACE_M; // the dot's first distance from the screen's corner
const MARGIN: i32 = theme::SPACE_M; // the panel's least distance from the screen's edges
const GAP: i32 = theme::SPACE_XS; // between the dot and the panel
const DRAG_FROM: f64 = 4.0; // pixels the pointer moves with the button down before it's a drag, not a click
const SETTLE: Duration = Duration::from_millis(200); // after a drop, while the dot fades back in where dropped
const RELEASE_AFTER: Duration = Duration::from_secs(1);

pub struct Desktop {
    app: gtk::Application,
    server: Server,
    saved: Saved<Point>,
    /// Whether to open the panel once the stage knows its screen and the dot is placed: it was asked
    /// for before then (Saambha was started on a conversation).
    open_once_placed: std::cell::Cell<bool>,
    dot_window: gtk::Window,
    dot: DotView,
    stage: gtk::Window,
    fixed: gtk::Fixed,
    dragged: DotView,
    panel: RefCell<Option<Rc<Panel>>>,
    conversations: Saved<bool>,
    panel_state: Rc<super::panel::PanelState>,
    release: RefCell<Option<glib::SourceId>>,
    window: Rc<ChatWindow>,
    state: RefCell<Stage>,
}

struct Stage {
    screen: Size,
    at: Rect, // the dot's box
    press: Option<Press>,
    drag_from: Option<Rect>, // where the dot was when the drag started
    settling: Option<glib::SourceId>,
    open: bool,
    /// Whether the chat is in its window, not the card.
    windowed: bool,
    status: Activity,
    card: Rect,
}

/// The pointer's button, down on the dot, and how far it's been dragged.
struct Press {
    moved: Option<(f64, f64)>,
}

impl Desktop {
    /// Puts the dot and its stage on the screen.
    /// Where the dot was left is kept in [saved]; whether the panel lists the conversations, in
    /// [conversations]; the chat's window, and whether the chat is in it, in [window]. With [open], the
    /// panel opens once the dot is placed. The dot draws a frame every [dot_frame] while it moves.
    pub fn start(app: &gtk::Application, server: Server, saved: Saved<Point>, conversations: Saved<bool>,
                 window: Saved<Placement>, open: bool, dot_frame: Duration) -> Rc<Self> {
        let look = Look { state: Activity::default().look().0, speaking: false, running: 0 };
        let dot = DotView::new(look, false, dot_frame);
        let dot_window = overlay_window(app, dot.widget(), Some((dot::BOX, dot::BOX)));
        let dragged = DotView::new(look, true, dot_frame);
        dragged.widget().set_can_target(false);
        let fixed = gtk::Fixed::new();
        fixed.put(dragged.widget(), 0.0, 0.0);
        let stage = overlay_window(app, &fixed, None);

        let desktop = Rc::new_cyclic(|me: &Weak<Desktop>| {
            let window = ChatWindow::new(
                app,
                window,
                glib::clone!(#[strong] me, move || me.upgrade().iter().for_each(|d| d.back_to_card(false))),
            );
            Desktop {
                app: app.clone(),
                server,
                saved,
                open_once_placed: std::cell::Cell::new(open),
                dot_window,
                dot,
                stage,
                fixed,
                dragged,
                panel: RefCell::default(),
                conversations,
                panel_state: Rc::default(),
                release: RefCell::default(),
                window,
                state: RefCell::new(Stage {
                    screen: Size { width: 0, height: 0 },
                    at: Rect { x: 0, y: 0, width: dot::BOX, height: dot::BOX },
                    press: None,
                    drag_from: None,
                    settling: None,
                    open: false,
                    windowed: false,
                    status: Activity::default(),
                    card: Rect { x: 0, y: 0, width: 0, height: 0 },
                }),
            }
        });
        overlay::make_dot(&desktop.dot_window);
        overlay::make_stage(&desktop.stage, &desktop.dot_window);
        desktop.wire_dot();
        desktop.wire_stage();
        desktop.watch_status();
        if desktop.window.windowed() {
            desktop.pop_out();
        }
        desktop.watch_screen();
        desktop
    }

    fn wire_dot(self: &Rc<Self>) {
        let area = self.dot.widget();
        let hover = gtk::EventControllerMotion::new();
        hover.connect_motion(glib::clone!(#[weak(rename_to = d)] self, move |_, x, y| d.hover(d.dot.on_disc(x, y))));
        hover.connect_leave(glib::clone!(#[weak(rename_to = d)] self, move |_| d.hover(false)));
        area.add_controller(hover);

        let drag = gtk::GestureDrag::builder().button(gdk::BUTTON_PRIMARY).build();
        drag.connect_drag_begin(glib::clone!(#[weak(rename_to = d)] self, move |gesture, x, y| {
            if !d.dot.on_disc(x, y) {
                gesture.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            d.state.borrow_mut().press = Some(Press { moved: None });
            d.dot.set_pressed(true);
            d.dot.widget().set_cursor_from_name(Some("grabbing"));
        }));
        drag.connect_drag_update(glib::clone!(#[weak(rename_to = d)] self, move |_, dx, dy| {
            let first = {
                let mut state = d.state.borrow_mut();
                let Some(press) = state.press.as_mut() else { return };
                if press.moved.is_none() && dx.hypot(dy) < DRAG_FROM {
                    return;
                }
                press.moved.replace((dx, dy)).is_none()
            };
            d.dragged_by(dx, dy, first);
        }));
        drag.connect_drag_end(glib::clone!(#[weak(rename_to = d)] self, move |_, dx, dy| {
            let Some(press) = d.state.borrow_mut().press.take() else { return };
            d.dot.set_pressed(false);
            d.hover(d.dot.hovered());
            // Where it's let go, which can be further than the last move GTK passed on.
            if press.moved.is_some() || dx.hypot(dy) >= DRAG_FROM {
                d.dropped(dx, dy);
            } else if d.dot.look().speaking {
                d.server.stop_speaking();
            } else {
                d.toggle_panel();
            }
        }));
        drag.connect_cancel(glib::clone!(#[weak(rename_to = d)] self, move |_, _| {
            let Some(press) = d.state.borrow_mut().press.take() else { return };
            d.dot.set_pressed(false);
            d.hover(d.dot.hovered());
            if let Some((dx, dy)) = press.moved {
                d.dropped(dx, dy);
            }
        }));
        area.add_controller(drag);
    }

    fn hover(&self, hovered: bool) {
        self.dot.set_hovered(hovered);
        let pressed = self.state.borrow().press.is_some();
        let cursor = if pressed { Some("grabbing") } else if hovered { Some("grab") } else { None };
        self.dot.widget().set_cursor_from_name(cursor);
    }

    fn watch_screen(self: &Rc<Self>) {
        let monitors = WidgetExt::display(&self.stage).monitors();
        overlay::watch_monitors(&monitors, glib::clone!(#[weak(rename_to = d)] self, move || d.screen_changed()));
        if x11::is_x11(&self.stage) {
            WidgetExt::realize(&self.stage);
            x11::watch_work_area(&self.stage, glib::clone!(#[weak(rename_to = d)] self, move || d.screen_changed()));
        }
        self.screen_changed();
    }

    fn screen_changed(self: &Rc<Self>) {
        let monitors = WidgetExt::display(&self.stage).monitors();
        let Some(monitor) = monitors.item(0).and_downcast::<gdk::Monitor>() else { return };
        if layer_shell::is_supported() {
            layer_shell::set_monitor(&self.stage, &monitor);
            layer_shell::set_monitor(&self.dot_window, &monitor);
            // Only a configured layer knows the space left by panels.
            self.stage.set_visible(true);
        } else {
            let area = x11::free_area(&self.stage);
            self.stage.set_default_size(area.width(), area.height());
            x11::move_to(&self.stage, area.x(), area.y());
            self.resized(Size { width: area.width(), height: area.height() });
        }
    }

    fn wire_stage(self: &Rc<Self>) {
        self.stage.connect_realize(glib::clone!(#[weak(rename_to = d)] self, move |_| {
            if !layer_shell::is_supported() { return; }
            let surface = d.stage.surface().expect("a realized window");
            let me = Rc::downgrade(&d);
            surface.connect_layout(move |_, width, height| {
                if let Some(d) = me.upgrade() {
                    let size = Size { width, height };
                    if d.state.borrow().screen != size {
                        d.resized(size);
                    }
                    // Never tear down the surface inside its layout signal.
                    glib::idle_add_local_once(glib::clone!(#[weak] d, move || d.put_away_stage()));
                }
            });
        }));

        let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        click.connect_pressed(glib::clone!(#[weak(rename_to = d)] self, move |gesture, _, x, y| {
            if !d.state.borrow().open {
                return;
            }
            let panel = d.panel();
            let card = panel.widget();
            // A click in one of the panel's popups (the model list) comes from the popup's own surface.
            let in_popup = gesture.current_event().is_some_and(|event| event.surface() != d.stage.surface());
            let on_card = in_popup || d.stage.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|w| &w == card || w.is_ancestor(card));
            if on_card {
                // A window a command brought up can take the keyboard, and clicking a dock window
                // doesn't take it back (X11): the panel asks for it again.
                d.take_input();
            }
        }));
        self.stage.add_controller(click);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(#[weak(rename_to = d)] self, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            d.close_panel();
            glib::Propagation::Stop
        }));
        self.stage.add_controller(keys);
    }

    fn watch_status(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        let mut changes = self.server.status();
        glib::spawn_future_local(async move {
            loop {
                let activity = changes.borrow_and_update().clone();
                let Some(d) = me.upgrade() else { break };
                d.show_status(activity);
                drop(d);
                if changes.changed().await.is_err() {
                    break;
                }
            }
        });
    }

    fn show_status(self: &Rc<Self>, status: Activity) {
        let (state, line) = status.look();
        let running = status.running_count();
        self.dot.set_look(Look { state, speaking: status.just_speaking(), running });
        let line = dot::status_line(&line, running);
        self.dot.set_status_line(&line);
        let shown = {
            let mut state = self.state.borrow_mut();
            state.status = status.clone();
            state.open || state.windowed
        };
        if shown {
            self.panel().update_status(&status);
        }
    }

    fn resized(self: &Rc<Self>, screen: Size) {
        let movement = {
            let mut state = self.state.borrow_mut();
            state.screen = screen;
            state.press.as_ref().and_then(|press| press.moved)
        };
        if let Some((dx, dy)) = movement {
            self.dragged_by(dx, dy, false);
        } else {
            self.place_dot_window(layout::place_dot(screen, self.saved.load(), dot::BOX, EDGE, 0));
            self.panel_resized();
        }
        if self.open_once_placed.take() {
            self.open_panel();
        }
    }

    fn put_away_stage(&self) {
        let state = self.state.borrow();
        if state.open || state.drag_from.is_some() || state.settling.is_some() || !self.stage.is_visible() {
            return;
        }
        drop(state);
        overlay::put_away(&self.stage, self.dot.widget());
    }

    fn place_dot_window(&self, rect: Rect) {
        let screen = {
            let mut state = self.state.borrow_mut();
            state.at = rect;
            state.screen
        };
        if !self.dot_window.is_realized() {
            WidgetExt::realize(&self.dot_window);
        }
        let margins = [rect.x, rect.y, screen.width - rect.x - rect.width, screen.height - rect.y - rect.height];
        overlay::place_dot(&self.dot_window, &self.stage, margins);
        self.dot_window.set_visible(!self.state.borrow().windowed);
    }

    fn take_input(&self) {
        let (open, card) = {
            let state = self.state.borrow();
            (state.open, state.card)
        };
        let parts: &[Rect] = if open { &[card] } else { &[] };
        overlay::set_input(&self.stage, parts, open);
    }

    /// Puts the card beside the dot at the panel's size: as it opens, and when its size changes.
    fn place_card(&self) {
        let mut state = self.state.borrow_mut();
        let (width, height) = self.panel().fit(state.screen.height);
        state.card = layout::place_panel(state.screen, state.at, Size { width, height }, GAP, MARGIN);
        let card = state.card;
        drop(state);
        self.fixed.move_(self.panel().widget(), card.x.into(), card.y.into());
    }

    fn panel_resized(&self) {
        if self.state.borrow().open {
            self.place_card();
            self.take_input();
        }
    }

    fn panel(&self) -> Rc<Panel> {
        self.panel.borrow().as_ref().expect("chat open").clone()
    }

    fn prepare(self: &Rc<Self>) {
        if let Some(timer) = self.release.take() {
            timer.remove();
            self.panel().latest();
        }
        if self.panel.borrow().is_none() {
            let panel = Panel::new(
                self.server.clone(), self.panel_state.clone(),
                self.conversations.clone(),
                glib::clone!(#[weak(rename_to = d)] self, move || d.close_panel()),
                glib::clone!(#[weak(rename_to = d)] self, move || d.pop()),
                glib::clone!(#[weak(rename_to = d)] self, move || logs::open(&d.app, &d.server)),
                glib::clone!(#[weak(rename_to = d)] self, move || d.panel_resized()),
            );
            panel.widget().set_visible(false);
            self.fixed.put(panel.widget(), 0.0, 0.0);
            self.panel.replace(Some(panel));
        }
    }

    fn release_soon(self: &Rc<Self>) {
        let timer = glib::timeout_add_local_once(RELEASE_AFTER, glib::clone!(#[weak(rename_to = d)] self, move || {
            d.release.take();
            // Closing the card mustn't shorten the time to undo a deletion.
            if d.panel().toast_visible() {
                d.release_soon();
                return;
            }
            let panel = d.panel.take().expect("closed chat");
            d.fixed.remove(panel.widget());
            // Let GTK finish disposing the tree before returning free pages to the OS.
            #[cfg(target_env = "gnu")]
            panel.widget().add_weak_ref_notify_local(|| {
                glib::idle_add_local_once(|| unsafe { libc::malloc_trim(0); });
            });
        }));
        self.release.replace(Some(timer));
    }

    fn toggle_panel(self: &Rc<Self>) {
        if self.state.borrow().open { self.close_panel() } else { self.open_panel() }
    }

    /// Opens the card, or, while the chat is in its window, brings that forward.
    fn open_panel(self: &Rc<Self>) {
        if self.state.borrow().windowed {
            self.window.raise();
            let status = self.state.borrow().status.clone();
            self.panel().show(Some(&status));
            self.panel().take_keyboard();
            return;
        }
        if self.state.borrow().screen.width == 0 {
            self.open_once_placed.set(true);
            return;
        }
        self.stage.set_visible(true);
        // Again, in case the window manager has moved the stage since the dot was placed.
        let at = self.state.borrow().at;
        self.place_dot_window(at);
        self.prepare();
        self.place_card();
        let status = {
            let mut state = self.state.borrow_mut();
            state.open = true;
            state.status.clone()
        };
        self.panel().widget().set_visible(true);
        self.take_input();
        self.panel().show(Some(&status));
        self.panel().take_keyboard();
    }

    fn close_panel(self: &Rc<Self>) {
        {
            let mut state = self.state.borrow_mut();
            if !state.open {
                return;
            }
            state.open = false;
        }
        // Otherwise the unmapped stage can retain the focused editor and its panel.
        GtkWindowExt::set_focus(&self.stage, None::<&gtk::Widget>);
        self.panel().widget().set_visible(false);
        self.take_input();
        self.put_away_stage();
        self.release_soon();
    }

    /// Keeps what's to be kept of the chat's window and finishes any pending toast action, as Saambha quits.
    pub fn quitting(&self) {
        if let Some(panel) = self.panel.borrow().as_ref() { panel.quitting(); }
        self.window.keep_now();
    }

    /// The chat's Pop out button, which reads Back to the card in the window.
    fn pop(self: &Rc<Self>) {
        if self.state.borrow().windowed { self.back_to_card(true) } else { self.pop_out() }
    }

    /// Moves the chat from the card, open or not, into its window, and puts the dot away.
    fn pop_out(self: &Rc<Self>) {
        self.prepare();
        let status = {
            let mut state = self.state.borrow_mut();
            state.windowed = true;
            state.open = false;
            state.status.clone()
        };
        if self.stage.is_realized() {
            GtkWindowExt::set_focus(&self.stage, None::<&gtk::Widget>);
            self.take_input();
        }
        self.put_away_stage();
        self.dot_window.set_visible(false);
        let panel = self.panel();
        let card = panel.widget();
        self.panel().keep_scroll(|| {
            self.fixed.remove(card);
            card.set_visible(true);
            self.panel().set_windowed(true);
            self.window.show(card);
        });
        self.panel().show(Some(&status));
        self.panel().take_keyboard();
    }

    /// Moves the chat from its window back into the card, [open] or hidden, and the dot back where it was.
    fn back_to_card(self: &Rc<Self>, open: bool) {
        if !std::mem::replace(&mut self.state.borrow_mut().windowed, false) {
            return;
        }
        let panel = self.panel();
        let card = panel.widget();
        let move_back = || {
            self.window.hide();
            self.panel().set_windowed(false);
            card.set_visible(false);
            self.fixed.put(card, 0.0, 0.0);
        };
        if open { panel.keep_scroll(move_back); } else { move_back(); }
        if self.state.borrow().screen.width > 0 {
            let at = self.state.borrow().at;
            self.place_dot_window(at);
        }
        if open {
            self.open_panel();
        } else {
            self.release_soon();
        }
    }

    fn dragged_to(&self, dx: f64, dy: f64) -> Rect {
        let state = self.state.borrow();
        let from = state.drag_from.unwrap_or(state.at);
        let moved = Rect { x: from.x + dx.round() as i32, y: from.y + dy.round() as i32, ..from };
        layout::keep_on(state.screen, moved, 0)
    }

    fn dragged_by(self: &Rc<Self>, dx: f64, dy: f64, first: bool) {
        if first {
            {
                let mut state = self.state.borrow_mut();
                state.drag_from = Some(state.at);
                if let Some(settling) = state.settling.take() {
                    settling.remove();
                }
            }
            self.close_panel();
            self.dragged.widget().set_visible(true);
            self.stage.set_visible(true);
            // Leave the original dot up until the stage starts drawing the drag.
            self.dragged.widget().add_tick_callback(glib::clone!(#[weak(rename_to = d)] self,
                #[upgrade_or] glib::ControlFlow::Break, move |_, _| {
                    if d.state.borrow().drag_from.is_some() {
                        d.dot.set_away(true);
                    }
                    glib::ControlFlow::Break
                }
            ));
        }
        let rect = self.dragged_to(dx, dy);
        self.dragged.set_look(self.dot.look());
        self.fixed.move_(self.dragged.widget(), f64::from(rect.x), f64::from(rect.y));
        self.dragged.set_away(false);
    }

    fn dropped(self: &Rc<Self>, dx: f64, dy: f64) {
        let rect = self.dragged_to(dx, dy);
        self.place_dot_window(rect);
        self.saved.save(&Point { x: rect.x, y: rect.y });
        self.dot.set_away(false);
        let settling = glib::timeout_add_local_once(SETTLE, glib::clone!(#[weak(rename_to = d)] self, move || {
            d.state.borrow_mut().settling = None;
            d.dragged.set_away(true);
            // Its old position must not set a minimum size for the next mapping.
            d.dragged.widget().set_visible(false);
            d.put_away_stage();
        }));
        let mut state = self.state.borrow_mut();
        state.drag_from = None;
        state.settling = Some(settling);
    }
}

/// A see-through window without decorations, showing [child]; [size] if it's fixed.
fn overlay_window(app: &gtk::Application, child: &impl IsA<gtk::Widget>, size: Option<(i32, i32)>) -> gtk::Window {
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Saambha")
        .decorated(false)
        .css_classes(["overlay"])
        .child(child)
        .build();
    if let Some((width, height)) = size {
        window.set_default_size(width, height);
        window.set_resizable(false);
    }
    window.upcast()
}
