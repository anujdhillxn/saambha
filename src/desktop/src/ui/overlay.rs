//! The app's two windows float above the others. The dot is small, so its animations stay cheap,
//! and goes where it's put. The stage is see-through and covers the screen, below the dot: it shows
//! the chat panel, and the dot while it's dragged, and takes clicks only while the panel is open.
//! On Wayland desktops with a layer shell they're layers; elsewhere X11 windows (through XWayland
//! on GNOME), which X11 window managers keep on top when asked.

use gtk::cairo::{RectangleInt, Region};
use gtk::prelude::*;
use gtk::{gdk, gio};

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

/// Makes [window] the stage, taking no clicks yet. Before it's shown.
pub fn make_stage(window: &gtk::Window, dot: &gtk::Window) {
    if layer_shell::is_supported() {
        layer_shell::init(window, "saambha", &EDGES);
    } else {
        let area = x11::free_area(window);
        window.set_default_size(area.width(), area.height());
        window.connect_realize(move |window| {
            x11::make_dock(window);
            let area = x11::free_area(window);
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
    window.connect_realize(|window| set_input(window, &[], false));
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
pub fn make_dot(window: &gtk::Window) {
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

/// Where the stage takes clicks (elsewhere they go to the windows below), and whether it takes
/// the keyboard too, from the window in use. Once it's realized.
pub fn set_input(window: &gtk::Window, parts: &[Rect], keyboard: bool) {
    let rects: Vec<RectangleInt> = parts.iter().map(|r| RectangleInt::new(r.x, r.y, r.width, r.height)).collect();
    window.surface().expect("a realized window").set_input_region(Some(&Region::create_rectangles(&rects)));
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
