//! The app's two windows float above the others. The dot is small, so its animations stay cheap,
//! and goes where it's put. The stage is see-through and covers the screen, below the dot: it shows
//! the chat panel, and the dot while it's dragged, and takes clicks only while the panel is open.
//! On Wayland desktops with a layer shell they're layers; elsewhere X11 windows (through XWayland
//! on GNOME), which X11 window managers keep on top when asked.

use gtk::cairo::{RectangleInt, Region};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::ui::layer_shell::{self, Edge, Keyboard};
use crate::ui::layout::Rect;
use crate::ui::x11;

/// Whether to run as an X11 app instead: GTK chose Wayland, but this desktop has no layer shell.
/// Asked before the app starts, so it can start over under X11.
pub fn needs_x11() -> bool {
    gtk::init().is_ok() && layer_shell::is_wayland() && !layer_shell::is_supported()
}

const EDGES: [Edge; 4] = [Edge::Left, Edge::Top, Edge::Right, Edge::Bottom];

/// The dot's distances from the stage's edges, in the order of [EDGES].
pub type Margins = [i32; 4];

/// Workspace changes can announce the same work area again.
#[derive(Default)]
pub struct Output(Option<(gdk::Monitor, gdk::Rectangle)>);

impl Output {
    pub fn changed(&mut self, stage: &gtk::Window) -> Option<(gdk::Monitor, gdk::Rectangle)> {
        let monitors = WidgetExt::display(stage).monitors();
        let first = monitors.item(0).and_downcast::<gdk::Monitor>()?;
        let current = if layer_shell::is_supported() {
            let geometry = first.geometry();
            (first, geometry)
        } else {
            let primary = x11::primary(stage);
            let area = primary.workarea();
            (primary.upcast(), area)
        };
        if self.0.as_ref() == Some(&current) {
            return None;
        }
        self.0 = Some(current.clone());
        Some(current)
    }
}

/// The stage can be unmapped for hours. Follow the outputs themselves, including
/// replacements when a monitor is disconnected.
pub fn watch_monitors(monitors: &gio::ListModel, changed: impl Fn() + Clone + 'static) {
    let connections = std::cell::RefCell::new(Vec::new());
    let listen = {
        let changed = changed.clone();
        move |outputs: &gio::ListModel| {
            let mut connections = connections.borrow_mut();
            for (monitor, id) in connections.drain(..) {
                gdk::Monitor::disconnect(&monitor, id);
            }
            for monitor in outputs.iter::<gdk::Monitor>().flatten() {
                let changed = changed.clone();
                let id = monitor.connect_geometry_notify(move |_| changed());
                connections.push((monitor, id));
            }
        }
    };
    listen(monitors);
    monitors.connect_items_changed(move |outputs, _, _, _| {
        listen(outputs);
        changed();
    });
}

/// GTK 4.14's AT-SPI GetChildAtIndex falls through to the last toplevel
/// for a stale index. A hidden stage there has no object path and crashes
/// GLib. Create the dot last; when it hides, the chat window takes its place.
pub fn windows(app: &gtk::Application, fixed: &gtk::Fixed, disc: &gtk::DrawingArea) -> (gtk::Window, gtk::Window) {
    let stage = overlay_window(app, fixed, None);
    let size = crate::ui::dot::BOX;
    let dot = overlay_window(app, disc, Some((size, size)));
    make_dot(&dot);
    make_stage(&stage, &dot);
    (stage, dot)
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

/// Makes [window] the stage, taking no clicks yet. Before it's shown.
fn make_stage(window: &gtk::Window, dot: &gtk::Window) {
    if layer_shell::is_supported() {
        layer_shell::init(window, "saambha", &EDGES);
    } else {
        let area = x11::primary(window).workarea();
        window.set_default_size(area.width(), area.height());
        window.connect_realize(move |window| {
            x11::make_dock(window);
            let area = x11::primary(window).workarea();
            x11::move_to(window, area.x(), area.y());
        });
        let dot = dot.clone();
        window.connect_map(move |stage| {
            x11::keep_above(stage);
            if dot.is_mapped() {
                x11::raise(&dot);
            }
        });
    }
    window.connect_realize(release_input);
}

/// Releases the stage's drawing buffer without losing its positioning surface.
pub fn put_away(stage: &gtk::Window, dot: &gtk::DrawingArea) {
    stage.set_visible(false);
    // Drop the renderer and its last frame. Keep a fresh surface for positioning the dot.
    WidgetExt::unrealize(stage);
    WidgetExt::realize(stage);
    // Cairo Xlib reclaims the display's pending shared memory on the next paint.
    // The dot may otherwise sit still indefinitely after the last card frame.
    if x11::is_x11(stage) {
        dot.queue_draw();
    }
}

/// Makes [window] the dot. Before it's shown.
fn make_dot(window: &gtk::Window) {
    if layer_shell::is_supported() {
        // Held to every edge, so the margins place and size it.
        layer_shell::init(window, "saambha-dot", &EDGES);
    } else {
        window.connect_realize(x11::make_dock);
        window.connect_map(x11::keep_above);
    }
}

/// Puts the dot [margins] from the [stage]'s edges. Once both are realized.
pub fn place_dot(window: &gtk::Window, stage: &gtk::Window, margins: Margins) {
    if layer_shell::is_supported() {
        for (edge, margin) in EDGES.into_iter().zip(margins) {
            layer_shell::set_margin(window, edge, margin);
        }
    } else {
        // From where the stage is, not where it was asked to be, so the panel lines up with the dot.
        let (left, top) = x11::origin(stage);
        x11::move_to(window, left + margins[0], top + margins[1]);
    }
}

/// Move the click target without requesting focus from the window in use.
pub fn set_card(window: &gtk::Window, card: Option<Rect>) {
    let region = match card {
        Some(r) => Region::create_rectangle(&RectangleInt::new(r.x, r.y, r.width, r.height)),
        None => Region::create(),
    };
    window.surface().expect("a realized window").set_input_region(Some(&region));
}

pub fn release_input(window: &gtk::Window) {
    set_card(window, None);
    set_keyboard(window, false);
}

/// Clicking an X11 dock does not automatically reclaim focus from another window.
pub fn keyboard_on_click(stage: &gtk::Window, open_card: impl Fn() -> Option<gtk::Box> + 'static) {
    let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
    click.connect_pressed(glib::clone!(#[weak] stage, move |gesture, _, x, y| {
        let Some(card) = open_card() else { return };
        // Popups have their own surface, so their coordinates aren't stage coordinates.
        let popup = gesture.current_event().is_some_and(|event| event.surface() != stage.surface());
        if popup || stage.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|w| w == card || w.is_ancestor(&card)) {
            set_keyboard(&stage, true);
        }
    }));
    stage.add_controller(click);
}


pub fn set_keyboard(window: &gtk::Window, keyboard: bool) {
    if layer_shell::is_supported() {
        layer_shell::set_keyboard(window, if keyboard { Keyboard::OnDemand } else { Keyboard::None });
    } else {
        x11::set_accept_focus(window, keyboard);
        if keyboard {
            x11::activate(window);
        } else {
            x11::give_back(window);
        }
    }
}
