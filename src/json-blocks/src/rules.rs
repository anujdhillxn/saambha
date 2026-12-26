//! What the host allows in components, and components as they're written, nested or as a flat list, put
//! together by it.

use std::sync::Arc;

use serde_json::Value;

use crate::actions::Registered;
use crate::component::Component;
use crate::tree::Tree;

/// Replaces a component's JSON, given without its children, if it's a {"type": "ref"}, with that of what
/// it refers to, which only the host knows: a component, or a [Slot](crate::Slot) of one if the host may
/// put another there later. Else what's wrong with it.
pub type Resolve = Arc<dyn Fn(&mut Value, &Rules) -> Result<(), String> + Send + Sync>;

/// What the host lets components point to.
#[derive(Clone)]
pub struct Rules {
    /// Given each component as it's put together.
    pub resolve: Resolve,
    /// The only ones a component's "action" can name.
    pub actions: Registered,
}

/// [components], the "[field]" of what was written, as one nested component's JSON with its refs resolved:
/// one component, or a flat list of them (see Tree::new).
pub fn assemble(components: Value, field: &str, rules: &Rules) -> Result<Value, String> {
    assembled(components, field, rules, |stub| serde_json::from_value::<Component>(stub).map(|_| ()).map_err(|e| e.to_string()))
}

/// As assemble, of components that are [valid] on their own.
pub(crate) fn assembled(components: Value, field: &str, rules: &Rules, valid: impl Fn(Value) -> Result<(), String>) -> Result<Value, String> {
    let mut tree = Tree::new(components, field, false)?;
    tree.nodes.iter_mut().try_for_each(|node| (rules.resolve)(&mut node.value, rules))?;
    tree.check_filled(valid)?;
    Ok(tree.build(|_, value| Some(value)).expect("nothing is left out"))
}

#[cfg(test)]
mod tests {
    use crate::saved::{as_text, from_json};
    use crate::testing::{kept, slot};
    use crate::Component;

    #[test]
    fn a_flat_list_is_kept_as_the_nested_component() {
        let nested = kept(r#"{"type": "stack", "children": [{"type": "grid", "columns": 2, "children": [{"type": "card", "title": "A", "body": "one"}]}]}"#);
        let flat = kept(r#"[{"children": [{"id": "g", "type": "grid", "columns": 2}]}, {"id": "g", "children": [{"id": "a", "type": "card", "title": "A"}]}, {"id": "a", "body": "one"}]"#);
        assert!(nested.is_ok());
        assert_eq!(flat, nested);
        assert_eq!(kept("[]").unwrap_err(), "\"reply\" is an empty list");
        assert!(kept(r#"{"type": "stack", "children": [{"id": "a", "type": "text", "text": "x"}]}"#).is_err(), "ids are a flat list's");
    }

    #[test]
    fn the_host_resolves_refs_wherever_they_are() {
        for written in [r#"{"type": "stack", "children": [{"type": "ref", "to": "Hi"}]}"#,
                        r#"[{"children": [{"id": "r", "type": "ref"}]}, {"id": "r", "to": "Hi"}]"#] {
            let json = kept(written).unwrap();
            assert_eq!(from_json(&json), Some(Component::Stack { direction: Default::default(), children: vec![Component::Slot(slot("Hi"))] }));
            assert_eq!(as_text(&json), "Hi");
        }
        assert_eq!(kept(r#"{"type": "list", "items": [{"type": "ref"}]}"#).unwrap_err(), "a ref to nothing");
        assert!(kept(r#"{"type": "fields", "fields": {"type": "ref"}}"#).is_ok(), "a field's name is only data");
    }
}
