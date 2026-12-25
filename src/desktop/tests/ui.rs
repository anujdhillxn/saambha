//! The chat panel as GTK lays it out with the real stylesheet, with something in every part (a
//! conversation with details, the conversations list, a status line, the
//! models to switch to), checked for what a person would notice: things overlapping or poking out of what
//! holds them, text cut off, a header's items off its centre line or unevenly spaced (by what they draw),
//! content off the edge everything else starts on, and a size other than the one its placement assumes.
//!
//! It needs a display (CI runs it under xvfb-run) and GTK's main thread, so it's a program of its own:
//!     cargo test --test ui

#[path = "ui/mod.rs"]
mod ui;

fn main() -> std::process::ExitCode {
    // GTK's GL renderer can retain the last window's surface in its current context.
    for (name, value) in saambha::ui::RENDERER_ENV {
        // SAFETY: before GTK starts or any other threads exist.
        unsafe { std::env::set_var(name, value) };
    }
    ui::run()
}

// A restarted CSS fade still maps the label. Sample its first laid-out frame.
fn painted_alpha(label: &gtk::Label) -> u8 {
    use gtk::prelude::*;

    let snapshot = gtk::Snapshot::new();
    label.parent().unwrap().snapshot_child(label, &snapshot);
    let Some(node) = snapshot.to_node() else { return 0 };
    let bounds = node.bounds();
    let mut pixels = gtk::cairo::ImageSurface::create(gtk::cairo::Format::A8, bounds.width().ceil() as i32, bounds.height().ceil() as i32).unwrap();
    {
        let context = gtk::cairo::Context::new(&pixels).unwrap();
        context.translate(-f64::from(bounds.x()), -f64::from(bounds.y()));
        node.draw(&context);
    }
    pixels.data().unwrap().iter().copied().max().unwrap_or_default()
}
