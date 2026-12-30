//! The app: the dot, floating above the other windows and showing what Saambha is doing, and the
//! stage below it, see-through over the whole screen. A click on the dot opens the chat panel (or,
//! while Saambha speaks, stops it) and a drag moves it: while dragged, the dot's window stays where
//! the drag started, so the pointer's positions there stay steady, and the stage draws the dot under
//! the pointer instead; once dropped, the dot's window goes there. The stage shows the chat panel,
//! and takes clicks only on the open card: clicks elsewhere go to the windows
//! below, and the panel stays open until its close button (or Escape, or the dot). The chat can leave
//! the card for a window of its own, and come back: while it's there, the dot is put away.

mod stage;

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};
use tokio::task::JoinSet;

use crate::ui::chat_window::{ChatWindow, Placement};
use crate::ui::dot::{self, DotView, Look};
use crate::ui::hosts::{Host, Hosts};
use crate::ui::layout::{self, Point, Size};
use crate::ui::logs;
use crate::ui::{layer_shell, overlay, x11};
use crate::ui::panel::{Asks, Panel};
use crate::ui::saved::Saved;
use crate::ui::server::{Connection, Server};
use crate::ui::theme;
use crate::status::Activity;
use stage::{Chat, Release, Stage};

const MARGIN: i32 = theme::SPACE_M; // the panel's least distance from the screen's edges
const GAP: i32 = theme::SPACE_XS; // between the dot and the panel
const SETTLE: Duration = Duration::from_millis(200); // after a drop, while the dot fades back in where dropped
const RELEASE_AFTER: Duration = Duration::from_secs(1);

pub struct Desktop {
    app: gtk::Application,
    /// To the host shown, till the app has quit.
    connection: RefCell<Option<Connection>>,
    /// The server in this process, if there's one: it's there whichever is shown.
    here: Option<Server>,
    hosts: Rc<Hosts>,
    /// Connecting to another host, till it's shown or that fails.
    switching: RefCell<Option<glib::JoinHandle<()>>>,
    /// Following what goes on at the host shown.
    watching: RefCell<Option<glib::JoinHandle<()>>>,
    saved: Saved<Point>,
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
    settling: RefCell<Option<glib::SourceId>>,
    output: RefCell<overlay::Output>,
}

impl Desktop {
    /// Puts the dot and its stage on the screen, for the one of [hosts] shown, which [connection] is to.
    /// Where the dot was left is kept in [saved]; whether the panel lists the conversations, in
    /// [conversations]; the chat's window, and whether the chat is in it, in [window]. With [open], the
    /// panel opens once the dot is placed.
    pub fn start(app: &gtk::Application, connection: Connection, hosts: Rc<Hosts>, saved: Saved<Point>, conversations: Saved<bool>,
                 window: Saved<Placement>, open: bool) -> Rc<Self> {
        let look = Look { state: Activity::default().look().0, speaking: false, running: 0 };
        let dot_frame = Duration::from_millis(connection.server.settings.dot_frame_ms);
        let dot = DotView::new(look, false, dot_frame);
        let dragged = DotView::new(look, true, dot_frame);
        dragged.widget().set_can_target(false);
        let fixed = gtk::Fixed::new();
        fixed.put(dragged.widget(), 0.0, 0.0);
        let (stage, dot_window) = overlay::windows(app, &fixed, dot.widget());

        let desktop = Rc::new_cyclic(|me: &Weak<Desktop>| {
            let window = ChatWindow::new(
                app,
                window,
                glib::clone!(#[strong] me, move || me.upgrade().iter().for_each(|d| d.back_to_card(false))),
            );
            Desktop {
                app: app.clone(),
                here: connection.server.here().map(|_| connection.server.clone()),
                connection: RefCell::new(Some(connection)),
                hosts,
                switching: RefCell::default(),
                watching: RefCell::default(),
                saved,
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
                settling: RefCell::default(),
                output: RefCell::default(),
                state: RefCell::new(Stage::new(open)),
            }
        });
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
            d.state.borrow_mut().press();
            d.dot.set_pressed(true);
            d.dot.widget().set_cursor_from_name(Some("grabbing"));
        }));
        drag.connect_drag_update(glib::clone!(#[weak(rename_to = d)] self, move |_, dx, dy| {
            let Some(first) = d.state.borrow_mut().drag(dx, dy) else { return };
            d.dragged_by(dx, dy, first);
        }));
        drag.connect_drag_end(glib::clone!(#[weak(rename_to = d)] self, move |_, dx, dy| {
            d.release_dot(Some((dx, dy)));
        }));
        drag.connect_cancel(glib::clone!(#[weak(rename_to = d)] self, move |_, _| d.release_dot(None)));
        area.add_controller(drag);
    }

    fn hover(&self, hovered: bool) {
        self.dot.set_hovered(hovered);
        let pressed = self.state.borrow().pressed();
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
        let Some((monitor, area)) = self.output.borrow_mut().changed(&self.stage) else { return };
        if layer_shell::is_supported() {
            layer_shell::set_monitor(&self.stage, &monitor);
            layer_shell::set_monitor(&self.dot_window, &monitor);
            // Only a configured layer knows the space left by panels.
            self.stage.set_visible(true);
        } else {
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
                    if d.state.borrow().screen() != size {
                        d.resized(size);
                    }
                    // Never tear down the surface inside its layout signal.
                    glib::idle_add_local_once(glib::clone!(#[weak] d, move || d.put_away_stage()));
                }
            });
        }));

        overlay::keyboard_on_click(&self.stage, glib::clone!(#[weak(rename_to = d)] self, #[upgrade_or] None, move || {
            (d.state.borrow().chat() == Chat::Card).then(|| d.panel().widget().clone())
        }));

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
        let mut changes = self.server().subscribe();
        let watching = glib::spawn_future_local(async move {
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
        if let Some(before) = self.watching.replace(Some(watching)) { before.abort(); }
    }

    fn server(&self) -> Server {
        self.connection.borrow().as_ref().expect("a host shown").server.clone()
    }

    /// Shows [host] once it's connected to, till when the one shown stays. If it can't be, a toast says why.
    fn switch(self: &Rc<Self>, host: Host) {
        if let Some(before) = self.switching.take() { before.abort(); }
        let shown = host == self.hosts.shown();
        self.hosts.connect((!shown).then(|| host.clone()));
        self.show_status(self.server().activity());
        if shown { return; }
        let (me, here, server) = (Rc::downgrade(self), self.here.clone(), self.server());
        let switching = glib::spawn_future_local(async move {
            let connected = match host.clone() {
                Host::Here => Ok(here.expect("offered only if it's there").into()),
                Host::There(address) => {
                    let mut reaching = JoinSet::new(); // which it ends with
                    reaching.spawn_on(Server::reach(address, server.runtime.clone(), server.settings.clone()), &server.runtime);
                    reaching.join_next().await.expect("the one spawned").unwrap_or_else(|e| Err(e.to_string()))
                }
            };
            let Some(d) = me.upgrade() else { return };
            d.switching.take();
            match connected {
                Ok(connection) => d.show_host(host, connection),
                Err(why) => d.stay(&why),
            }
        });
        self.switching.replace(Some(switching));
    }

    fn show_host(self: &Rc<Self>, host: Host, connection: Connection) {
        // What it's still to do, it does where it was asked to.
        if let Some(panel) = self.panel.borrow().clone() { panel.quitting(); }
        self.hosts.show(host);
        let server = connection.server.clone();
        let left = self.connection.replace(Some(connection)).expect("a host shown");
        self.panel_state.leave_host();
        self.state.borrow_mut().set_status(server.activity());
        self.replace_panel();
        self.watch_status();
        logs::show(&self.app, &server);
        server.runtime.spawn(left.close());
    }

    /// Puts one for the host shown now in the panel's place.
    fn replace_panel(self: &Rc<Self>) {
        let Some(panel) = self.panel.take() else { return };
        if let Some(timer) = self.release.take() { timer.remove(); }
        let chat = self.state.borrow().chat();
        if chat == Chat::Window {
            self.prepare();
            let (panel, status) = (self.panel(), self.state.borrow().status().clone());
            self.fixed.remove(panel.widget());
            panel.widget().set_visible(true);
            panel.set_windowed(true);
            self.window.replace(panel.widget());
            panel.show(Some(&status));
            panel.take_keyboard();
            return;
        }
        GtkWindowExt::set_focus(&self.stage, None::<&gtk::Widget>);
        self.fixed.remove(panel.widget());
        if chat == Chat::Card { self.open_panel(); }
    }

    /// Goes on with the host shown, as another can't be: the chat says [why].
    fn stay(self: &Rc<Self>, why: &str) {
        log::warn!("Can't show another host: {why}");
        self.hosts.connect(None);
        self.show_status(self.server().activity());
        if self.state.borrow().chat() == Chat::Hidden { self.open_panel(); }
        if let Some(panel) = self.panel.borrow().clone() { panel.show_toast(why, None, None); }
    }

    /// The connection to the host shown, to end once the app has quit.
    pub fn disconnect(&self) -> Option<Connection> {
        if let Some(switching) = self.switching.take() { switching.abort(); }
        self.connection.take()
    }

    fn show_status(self: &Rc<Self>, status: Activity) {
        let seen = self.hosts.seen(&status);
        let (state, line) = seen.look();
        let running = seen.running_count();
        self.dot.set_look(Look { state, speaking: seen.just_speaking(), running });
        let line = dot::status_line(&line, running);
        self.dot.set_status_line(&line);
        let shown = {
            let mut state = self.state.borrow_mut();
            state.set_status(status.clone());
            state.chat() != Chat::Hidden
        };
        if shown {
            self.panel().update_status(&status);
        }
    }

    fn resized(self: &Rc<Self>, screen: Size) {
        let movement = self.state.borrow_mut().resize(screen, || self.saved.load());
        if let Some((dx, dy)) = movement {
            self.dragged_by(dx, dy, false);
        } else {
            self.place_dot_window();
            self.panel_resized();
        }
        if self.state.borrow_mut().take_open_once_placed() {
            self.open_panel();
        }
    }

    fn put_away_stage(&self) {
        let state = self.state.borrow();
        if state.chat() == Chat::Card || state.dragging() || self.settling.borrow().is_some() || !self.stage.is_visible() {
            return;
        }
        drop(state);
        overlay::put_away(&self.stage, self.dot.widget());
    }

    fn place_dot_window(&self) {
        let (screen, rect) = {
            let state = self.state.borrow();
            (state.screen(), state.at())
        };
        if !self.dot_window.is_realized() {
            WidgetExt::realize(&self.dot_window);
        }
        let margins = [rect.x, rect.y, screen.width - rect.x - rect.width, screen.height - rect.y - rect.height];
        overlay::place_dot(&self.dot_window, &self.stage, margins);
        self.dot_window.set_visible(self.state.borrow().chat() != Chat::Window);
    }

    /// Puts the card beside the dot at the panel's size: as it opens, and when its size changes.
    fn place_card(&self) {
        let state = self.state.borrow();
        let (width, height) = self.panel().fit(state.screen().height);
        let card = layout::place_panel(state.screen(), state.at(), Size { width, height }, GAP, MARGIN);
        drop(state);
        self.fixed.move_(self.panel().widget(), card.x.into(), card.y.into());
        overlay::set_card(&self.stage, Some(card));
    }

    fn panel_resized(&self) {
        if self.state.borrow().chat() == Chat::Card {
            self.place_card();
        }
    }

    fn panel(&self) -> Rc<Panel> {
        self.panel.borrow().as_ref().expect("chat open").clone()
    }

    fn prepare(self: &Rc<Self>) {
        if let Some(timer) = self.release.take() {
            timer.remove();
            self.panel().reopened();
        }
        if self.panel.borrow().is_none() {
            let panel = Panel::new(
                self.server(), self.panel_state.clone(), self.conversations.clone(), self.hosts.clone(),
                Asks {
                    close: Box::new(glib::clone!(#[weak(rename_to = d)] self, move || d.close_panel())),
                    pop: Box::new(glib::clone!(#[weak(rename_to = d)] self, move || d.pop())),
                    logs: Box::new(glib::clone!(#[weak(rename_to = d)] self, move || logs::open(&d.app, &d.server()))),
                    resized: Box::new(glib::clone!(#[weak(rename_to = d)] self, move || d.panel_resized())),
                    switch: Box::new(glib::clone!(#[weak(rename_to = d)] self, move |host| d.switch(host))),
                },
            );
            panel.widget().set_visible(false);
            self.fixed.put(panel.widget(), 0.0, 0.0);
            self.panel.replace(Some(panel));
        }
    }

    fn release_soon(self: &Rc<Self>) {
        self.panel().closed();
        let timer = glib::timeout_add_local_once(RELEASE_AFTER, glib::clone!(#[weak(rename_to = d)] self, move || {
            d.release.take();
            // Closing the card mustn't shorten the time to undo a deletion.
            if d.panel().toast_visible() {
                d.release_soon();
                return;
            }
            let panel = d.panel.take().expect("closed chat");
            d.fixed.remove(panel.widget());
        }));
        self.release.replace(Some(timer));
    }

    fn toggle_panel(self: &Rc<Self>) {
        if self.state.borrow().chat() == Chat::Card { self.close_panel() } else { self.open_panel() }
    }

    /// Opens the card, or, while the chat is in its window, brings that forward.
    fn open_panel(self: &Rc<Self>) {
        let target = self.state.borrow_mut().request_open();
        match target {
            Chat::Hidden => return,
            Chat::Window => self.window.raise(),
            Chat::Card => {
                self.stage.set_visible(true);
                self.place_dot_window();
                self.prepare();
                self.place_card();
                self.state.borrow_mut().card_placed();
                self.panel().widget().set_visible(true);
                overlay::set_keyboard(&self.stage, true);
            }
        }
        let status = self.state.borrow().status().clone();
        self.panel().show(Some(&status));
        self.panel().take_keyboard();
    }

    fn close_panel(self: &Rc<Self>) {
        if !self.state.borrow_mut().close() { return; }
        // Otherwise the unmapped stage can retain the focused editor and its panel.
        GtkWindowExt::set_focus(&self.stage, None::<&gtk::Widget>);
        self.panel().widget().set_visible(false);
        overlay::release_input(&self.stage);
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
        if self.state.borrow().chat() == Chat::Window { self.back_to_card(true) } else { self.pop_out() }
    }

    /// Moves the chat from the card, open or not, into its window, and puts the dot away.
    fn pop_out(self: &Rc<Self>) {
        self.prepare();
        let status = self.state.borrow_mut().pop_out();
        if self.stage.is_realized() {
            GtkWindowExt::set_focus(&self.stage, None::<&gtk::Widget>);
            overlay::release_input(&self.stage);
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
        if !self.state.borrow_mut().back_to_card() {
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
        if self.state.borrow().screen().width > 0 {
            self.place_dot_window();
        }
        if open {
            self.open_panel();
        } else {
            self.release_soon();
        }
    }

    fn release_dot(self: &Rc<Self>, end: Option<(f64, f64)>) {
        let Some(action) = self.state.borrow_mut().release(end) else { return };
        self.dot.set_pressed(false);
        self.hover(self.dot.hovered());
        match action {
            Release::Drop(point) => self.dropped(point),
            Release::Click if self.dot.look().speaking => self.server().stop_speech(),
            Release::Click => self.toggle_panel(),
            Release::Cancel => {}
        }
    }

    fn dragged_by(self: &Rc<Self>, dx: f64, dy: f64, first: bool) {
        if first {
            if let Some(settling) = self.settling.take() {
                settling.remove();
            }
            self.close_panel();
            self.dragged.widget().set_visible(true);
            self.stage.set_visible(true);
            // Leave the original dot up until the stage starts drawing the drag.
            self.dragged.widget().add_tick_callback(glib::clone!(#[weak(rename_to = d)] self,
                #[upgrade_or] glib::ControlFlow::Break, move |_, _| {
                    if d.state.borrow().dragging() {
                        d.dot.set_away(true);
                    }
                    glib::ControlFlow::Break
                }
            ));
        }
        let rect = self.state.borrow().dragged_to(dx, dy);
        self.dragged.set_look(self.dot.look());
        self.fixed.move_(self.dragged.widget(), f64::from(rect.x), f64::from(rect.y));
        self.dragged.set_away(false);
    }

    fn dropped(self: &Rc<Self>, point: Point) {
        self.place_dot_window();
        self.saved.save(&point);
        self.dot.set_away(false);
        let settling = glib::timeout_add_local_once(SETTLE, glib::clone!(#[weak(rename_to = d)] self, move || {
            d.settling.take();
            d.dragged.set_away(true);
            // Its old position must not set a minimum size for the next mapping.
            d.dragged.widget().set_visible(false);
            d.put_away_stage();
        }));
        self.settling.replace(Some(settling));
    }
}
