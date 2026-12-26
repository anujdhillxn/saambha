//! Standard UI components (text, cards, grids, tables, checks, inputs, buttons, choices, images...) written as JSON by an
//! agent or a script: read, checked and kept, for a host to draw with the toolkit it has.
//!
//! - Reading: [assemble] puts what was written, nested or as a flat list, together as one [Component]'s
//!   JSON, by the host's [Rules]; [partial] shows what it can of components still being written.
//! - Keeping: [saved] changes a component's JSON as it's used.
//! - Drawing: a [State] is a message while it's drawn: what its interactive components hold, which shows
//!   where its text refers to them. [Theme] is the look a renderer gives them.
//! - Slots: the host can put a component of its own making in a [Slot] (see [Resolve]), and another in its
//!   place later, both as it's kept (see [saved::refill]) and as it's drawn (see [State::refill]).
//! - Acting: components trigger actions by name, out of the host's [ActionRegistry].

mod actions;
mod component;
pub mod partial;
mod rules;
pub mod saved;
mod state;
pub mod theme;
mod tree;

pub use actions::{ActionRegistry, Handler, Registered, Run};
pub use component::{Check, Component, Direction, Item, Slot, Tone, choice};
pub use rules::{OnDoneRule, Resolve, Rules, assemble};
pub use state::State;
pub use theme::Theme;

#[cfg(test)]
mod testing {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::*;

    /// A ref "to" some text is a slot of it, any on_done goes but "rm", and there's the action "jobs.mark".
    pub fn rules() -> Rules {
        let resolve = |value: &mut Value, _: &Rules| {
            if value["type"] == "ref" {
                let to = value["to"].as_str().ok_or("a ref to nothing")?;
                *value = json!(Component::Slot(slot(to)));
            }
            Ok(())
        };
        let on_done = |command: &[String]| if command[0] == "rm" { Err("not rm".into()) } else { Ok(()) };
        let actions = || {
            let mut registry = ActionRegistry::default();
            registry.register("jobs.mark".into(), Box::new(|_| Box::pin(async {})));
            registry
        };
        Rules { resolve: Arc::new(resolve), on_done: Arc::new(on_done), actions: Arc::new(actions) }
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
