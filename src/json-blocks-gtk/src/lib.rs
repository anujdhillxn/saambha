//! Draws json-blocks' components with GTK 4.
//!
//! [draw] makes a component's widget for a [Host], which gives its theme and is told of checks ticked,
//! choices submitted, actions triggered and slots drawn, each with the [SlotHandle] to put another
//! component there by, in place, on GTK's thread. [draw_layout] does the same for a layout, whose [Drawn]
//! takes its data as it comes; the host is told of the values that change in it. The host adds [css] to its display's styles, and styles
//! GTK's own controls itself: entries, buttons (and `button.primary`), check buttons and links.

mod chart;
mod draw;
pub mod markdown;
mod node;
mod reuse;
mod style;
mod table;
mod text;
pub mod tooltip;
mod whole;

pub use draw::{Drawn, Host, OnAct, OnChange, OnChoose, OnDone, OnSlot, Outcome, SlotHandle, draw, draw_layout};
pub use style::{css, fill};
