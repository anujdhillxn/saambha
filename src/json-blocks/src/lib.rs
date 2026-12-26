//! Standard UI components (text, cards, grids, tables, charts, checks, inputs, buttons, choices, images...) written as JSON by an
//! agent or a script: read, checked and kept, for a host to draw with the toolkit it has.
//!
//! - Reading: [assemble] puts what was written, nested or as a flat list, together as one [Component]'s
//!   JSON, by the host's [Rules]; [partial] shows what it can of components still being written.
//! - Keeping: [saved] changes a component's JSON as it's used.
//! - Drawing: a [State] is a message while it's drawn: what its interactive components hold, which shows
//!   where its text refers to them. [Theme] is the look a renderer gives them.
//! - Slots: the host can put a component of its own making in a [Slot] (see [Resolve]), and another in its
//!   place later, both as it's kept (see [saved::refill]) and as it's drawn (see [State::refill]).
//! - Layouts: a [Layout] is a component whose JSON refers to [Data] that changes, and what's typed and picked
//!   in it, which a [State] shows as they are at the time.
//! - Providing: a layout's data is written beside it as [Definitions], values and sources, which name one of the
//!   host's data providers, out of its [ProviderRegistry]. [Sources] has each run when it's to, with the time and
//!   tasks the host gives it (see [DataHost]), and tells the host what to show.
//! - Acting: components trigger actions by name, out of the host's [ActionRegistry].

mod actions;
mod board;
mod chart;
mod component;
mod format;
mod table;
pub use format::Format;
pub use table::{Column, TableCell};
mod definitions;
mod layout;
pub mod partial;
mod providers;
mod rules;
pub mod saved;
mod sources;
mod state;
pub mod theme;
mod tree;

pub use actions::{ActionRegistry, Handler, Registered, Run};
pub use board::{Data, Datum, Fed, Ticked};
pub use chart::{Chart, ChartKind, Scale, Series, labels_shown};
pub use component::{Check, Component, Direction, Framed, Item, Slot, Tone, choice};
pub use definitions::{Definitions, read_with_data};
pub use layout::Layout;
pub use providers::{Give, Mode, Provider, ProviderRegistry, Providing};
pub use rules::{Resolve, Rules, assemble};
pub use sources::{DataHost, Local, Sources};
pub use state::{Redraw, State, Triggered, Values};
pub use theme::Theme;

#[cfg(test)]
mod testing {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::*;

    /// A ref "to" some text is a slot of it, and there's the action "jobs.mark".
    pub fn rules() -> Rules {
        let resolve = |value: &mut Value, _: &Rules| {
            if value["type"] == "ref" {
                let to = value["to"].as_str().ok_or("a ref to nothing")?;
                *value = json!(Component::Slot(slot(to)));
            }
            Ok(())
        };
        let actions = || {
            let mut registry = ActionRegistry::default();
            registry.register("jobs.mark".into(), Box::new(|_| Box::pin(async { Ok(String::new()) })));
            registry
        };
        Rules { resolve: Arc::new(resolve), actions: Arc::new(actions) }
    }

    pub fn slot(to: &str) -> Slot {
        Slot { source: [("to".to_string(), to.into())].into_iter().collect(), snapshot: Box::new(Component::Text { text: to.into() }) }
    }

    /// The JSON kept of [written], one component or a flat list, by [rules].
    pub fn kept(written: &str) -> Result<String, String> {
        let written = serde_json::from_str(written).map_err(|e| e.to_string())?;
        let component: Component = serde_json::from_value(assemble(written, "reply", &rules())?).map_err(|e| e.to_string())?;
        component.validate(&rules())?;
        saved::to_json(&component)
    }
}
