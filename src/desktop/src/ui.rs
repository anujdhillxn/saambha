//! The dot and the chat panel: GTK, on the main thread.

/// Cairo draws the small updates cheaply. Disable GL too, or GDK still loads the drivers
/// (GDK_DEBUG before GTK 4.16, GDK_DISABLE after).
pub const RENDERER_ENV: [(&str, &str); 3] = [
    ("GSK_RENDERER", "cairo"),
    ("GDK_DEBUG", "gl-disable"),
    ("GDK_DISABLE", "gl"),
];

pub mod blocks;
pub mod chat;
pub mod chat_window;
pub mod column;
mod component;
pub mod markdown;
pub mod desktop;
pub mod dot;
pub mod icon;
pub mod layer_shell;
pub mod layout;
pub mod logs;
pub mod motion;
pub mod overlay;
pub mod panel;
pub mod pose;
pub mod saved;
pub mod server;
pub mod setup;

pub mod theme;
pub mod tooltip;
pub mod view;
pub mod working;
pub mod x11;
