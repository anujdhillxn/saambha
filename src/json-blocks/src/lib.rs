//! Standard UI components (text, cards, grids, tables, checks, choices, images...) written as JSON by an
//! agent or a script: read, checked, kept and drawn with GTK 4.
//!
//! - Reading: [assemble] puts what was written, nested or as a flat list, together as one [Component]'s
//!   JSON, by the host's [Rules]; [partial] shows what it can of components still being written.
//! - Keeping: [saved] changes a component's JSON as it's used.
//! - Drawing: [draw] makes a component's widget for a [Host], which gives its [Theme] and is told of
//!   checks ticked, choices submitted and live refs whose files changed. The host adds [Theme::css] to its
//!   display's styles, and styles GTK's own controls itself: check buttons, links and `button.primary`.

mod component;
mod draw;
mod live;
pub mod markdown;
pub mod partial;
mod refs;
pub mod saved;
pub mod theme;
pub mod tooltip;
mod tree;

pub use component::{Check, Component, Direction, Item, Tone};
pub use draw::{Host, OnChoose, OnDone, draw};
pub use live::{LiveRefs, OnRefreshed};
pub use refs::{Held, OnDoneRule, Rules, assemble};
pub use theme::Theme;

#[cfg(test)]
mod testing {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::*;

    /// Refs from [dirs], and any on_done but "rm".
    pub fn rules(dirs: &[&std::path::Path]) -> Rules {
        let on_done = |command: &[String]| if command[0] == "rm" { Err("not rm".into()) } else { Ok(()) };
        Rules { ref_dirs: dirs.iter().map(PathBuf::from).collect(), on_done: Arc::new(on_done) }
    }

    /// The JSON kept of [written], one component or a flat list, by [rules].
    pub fn kept(written: &str, rules: &Rules) -> Result<String, String> {
        let written = serde_json::from_str(written).map_err(|e| e.to_string())?;
        let component: Component = serde_json::from_value(assemble(written, "reply", rules)?).map_err(|e| e.to_string())?;
        component.validate(rules)?;
        saved::to_json(&component)
    }
}
