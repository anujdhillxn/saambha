//! Standard UI components (text, cards, grids, tables, checks, inputs, buttons, choices, images...) written as JSON by an
//! agent or a script: read, checked, kept and drawn with GTK 4.
//!
//! - Reading: [assemble] puts what was written, nested or as a flat list, together as one [Component]'s
//!   JSON, by the host's [Rules]; [partial] shows what it can of components still being written.
//! - Keeping: [saved] changes a component's JSON as it's used.
//! - Drawing: [draw] makes a component's widget for a [Host], which gives its [Theme] and is told of
//!   checks ticked, choices submitted, actions triggered and live refs whose files changed. What its
//!   interactive components hold shows where its text refers to them. The host adds [Theme::css] to its
//!   display's styles, and styles GTK's own controls itself: entries, buttons (and `button.primary`), check
//!   buttons and links.
//! - Acting: components trigger actions by name, out of the host's [ActionRegistry].

mod actions;
mod component;
mod draw;
mod live;
pub mod markdown;
pub mod partial;
mod refs;
pub mod saved;
mod state;
pub mod theme;
pub mod tooltip;
mod tree;

pub use actions::{ActionRegistry, Handler, Registered, Run};
pub use component::{Check, Component, Direction, Item, Tone};
pub use draw::{Host, OnAct, OnChoose, OnDone, draw};
pub use live::{LiveRefs, OnRefreshed};
pub use refs::{Held, OnDoneRule, Rules, assemble};
pub use theme::Theme;

#[cfg(test)]
mod testing {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::*;

    /// Refs from [dirs], any on_done but "rm", and the action "jobs.mark".
    pub fn rules(dirs: &[&std::path::Path]) -> Rules {
        let on_done = |command: &[String]| if command[0] == "rm" { Err("not rm".into()) } else { Ok(()) };
        let actions = || {
            let mut registry = ActionRegistry::default();
            registry.register("jobs.mark".into(), Box::new(|_| Box::pin(async {})));
            registry
        };
        Rules { ref_dirs: dirs.iter().map(PathBuf::from).collect(), on_done: Arc::new(on_done), actions: Arc::new(actions) }
    }

    /// The JSON kept of [written], one component or a flat list, by [rules].
    pub fn kept(written: &str, rules: &Rules) -> Result<String, String> {
        let written = serde_json::from_str(written).map_err(|e| e.to_string())?;
        let component: Component = serde_json::from_value(assemble(written, "reply", rules)?).map_err(|e| e.to_string())?;
        component.validate(rules)?;
        saved::to_json(&component)
    }
}
