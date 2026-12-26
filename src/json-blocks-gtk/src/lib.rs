//! Draws json-blocks' components with GTK 4.
//!
//! [draw] makes a component's widget for a [Host], which gives its theme and is told of checks ticked,
//! choices submitted, actions triggered and slots drawn, each with the [SlotHandle] to put another
//! component there by, in place, on GTK's thread. The host adds [css] to its display's styles, and styles
//! GTK's own controls itself: entries, buttons (and `button.primary`), check buttons and links.

mod draw;
pub mod markdown;
mod node;
mod reuse;
mod style;
pub mod tooltip;
mod whole;

pub use draw::{Host, OnAct, OnChoose, OnDone, OnSlot, SlotHandle, draw};
pub use style::{css, fill};
