//! Components as they were written, nested or as a flat list (see Tree::new), taken
//! apart into nodes that point to their children. A node always comes before its children, so the nodes
//! are walked, and put back together from the last to the first, without recursion: a flat list can nest
//! deeper than the stack would take.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::partial::atomic;

/// The most levels of components: past what their JSON can nest to be read back.
pub(crate) const MAX_LEVELS: usize = 64;
/// Where a component's children are.
const CHILDREN: [&str; 2] = ["children", "items"];

pub(crate) struct Tree {
    pub nodes: Vec<Node>,
    /// The nodes declared by id, and the root if it has one. None: one nested component, which has no ids.
    ids: Option<HashMap<String, usize>>,
}

pub(crate) struct Node {
    /// The component without its children.
    pub value: Value,
    /// The nodes of its children, by the field they're in.
    pub children: Vec<(&'static str, Vec<usize>)>,
    /// What a later entry fills it by, and what its value goes by if it's interactive (see stateful).
    pub id: Option<String>,
    pub filled: bool,
    level: usize,
}

impl Tree {
    /// [components], one, or a list of them: the first is the root (a stack unless it says), whose
    /// children, and theirs, can be stubs with an id that the later entries fill. [field] is where they
    /// were written, to say what's wrong with it; [unfinished] is whether the last entry is still being
    /// written.
    pub fn new(components: Value, field: &str, unfinished: bool) -> Result<Tree, String> {
        let Value::Array(entries) = components else {
            let mut tree = Tree { nodes: vec![Node::new(without_nulls(components), None, 1)], ids: None };
            tree.expand(0, unfinished)?;
            return Ok(tree);
        };
        let last = entries.len().checked_sub(1).ok_or_else(|| format!("{field:?} is an empty list"))?;
        let mut entries = entries.into_iter().enumerate();
        let mut root = object(entries.next().expect("not empty").1, 0, field)?;
        root.entry("type").or_insert("stack".into());
        let id = root.remove("id").map(|id| text(&id).ok_or_else(|| format!("the \"id\" of entry 0 of {field:?} isn't text"))).transpose()?;
        let ids = id.iter().map(|id| (id.clone(), 0)).collect();
        let mut tree = Tree { nodes: vec![Node::new(root.into(), id, 1)], ids: Some(ids) };
        tree.expand(0, unfinished && last == 0)?;
        for (i, entry) in entries {
            tree.fill(object(entry, i, field)?, i, field, unfinished && last == i)?;
        }
        Ok(tree)
    }

    /// Merges [fill], entry [i] of [field], into the stub it's for.
    fn fill(&mut self, mut fill: Map<String, Value>, i: usize, field: &str, unfinished: bool) -> Result<(), String> {
        let id = match fill.remove("id") {
            None if unfinished => return Ok(()),
            id => id.as_ref().and_then(text).ok_or_else(|| format!("entry {i} of {field:?} has no \"id\" of the stub it fills"))?,
        };
        let at = self.ids.as_ref().and_then(|ids| ids.get(&id)).copied().filter(|&at| at != 0)
            .ok_or_else(|| format!("entry {i} of {field:?} fills {id:?}, which no earlier entry's \"children\" declares"))?;
        let node = &mut self.nodes[at];
        let kind = &node.value["type"];
        if let Some(changed) = fill.get("type").filter(|given| *given != kind) {
            return Err(format!("entry {i} of {field:?} changes the type of {id:?} from {kind} to {changed}"));
        }
        if unfinished && kind.as_str().is_some_and(atomic) {
            return Ok(());
        }
        node.children.retain(|(held_in, _)| !fill.contains_key(*held_in));
        node.value.as_object_mut().expect("a stub is an object").extend(fill);
        node.filled = true;
        self.expand(at, unfinished)
    }

    /// Takes the children of the node [first], and all under them, out into nodes of their own.
    fn expand(&mut self, first: usize, unfinished: bool) -> Result<(), String> {
        let mut pending = vec![first];
        while let Some(at) = pending.pop() {
            // Only a draft's.
            if self.nodes[at].value["type"] == "skeleton" {
                return Err("unknown variant `skeleton`".into());
            }
            for field in CHILDREN {
                let Some(Value::Array(children)) = self.nodes[at].value.as_object_mut().and_then(|node| {
                    node.get(field)?.is_array().then(|| node.remove(field))?
                }) else { continue };
                let level = self.nodes[at].level + 1;
                if level > MAX_LEVELS && !children.is_empty() {
                    return Err(TOO_DEEP.into());
                }
                let from = self.nodes.len();
                for child in children {
                    let mut child = without_nulls(child);
                    let id = if field == "children" { self.declare(&mut child, unfinished)? } else { None };
                    self.nodes.push(Node::new(child, id, level));
                }
                let children = from..self.nodes.len();
                pending.extend(children.clone());
                self.nodes[at].children.push((field, children.collect()));
            }
        }
        Ok(())
    }

    /// Takes the id of [child], the next node, if it declares one.
    fn declare(&mut self, child: &mut Value, unfinished: bool) -> Result<Option<String>, String> {
        let next = self.nodes.len();
        let Some(ids) = &mut self.ids else { return Ok(None) };
        let Some(id) = child.as_object_mut().and_then(|child| child.remove("id")) else { return Ok(None) };
        let id = text(&id).filter(|id| !id.is_empty()).ok_or_else(|| format!("{id} isn't an \"id\": give it some text"))?;
        if !unfinished && !child["type"].is_string() {
            return Err(format!("the stub {id:?} has no \"type\""));
        }
        if ids.insert(id.clone(), next).is_some() {
            return Err(format!("the \"id\" {id:?} is declared twice"));
        }
        Ok(Some(id))
    }

    /// Refuses a stub that no entry filled, unless it's whole as it is: a [valid] component.
    pub fn check_filled(&self, valid: impl Fn(Value) -> Result<(), String>) -> Result<(), String> {
        for node in self.nodes.iter().filter(|node| !node.filled) {
            let Some(id) = &node.id else { continue };
            let mut value = node.value.clone();
            for (field, _) in &node.children {
                value[*field] = Value::Array(Vec::new());
            }
            valid(value).map_err(|e| format!("the stub {id:?} is never filled: {e}"))?;
        }
        Ok(())
    }

    /// The nodes as one component's JSON, each as [finish] makes it once it has its children (None: left out).
    pub fn build(mut self, finish: impl Fn(&Node, Value) -> Option<Value>) -> Option<Value> {
        let mut built: Vec<Option<Value>> = self.nodes.iter().map(|_| None).collect();
        for at in (0..self.nodes.len()).rev() {
            let node = &mut self.nodes[at];
            let mut value = node.value.take();
            for (field, children) in &node.children {
                value[*field] = children.iter().filter_map(|&child| built[child].take()).collect();
            }
            // One it has already is its file's, if it was a ref.
            if let Some(id) = &node.id && stateful(&value) && value.get("id").is_none() {
                value["id"] = id.as_str().into();
            }
            built[at] = finish(node, value);
        }
        built.swap_remove(0)
    }
}

pub(crate) const TOO_DEEP: &str = "its components are nested too deeply";

impl Node {
    fn new(value: Value, id: Option<String>, level: usize) -> Node {
        Node { value, children: Vec::new(), id, filled: level == 1, level }
    }

    /// Whether it's one that later entries can fill, not the root.
    pub fn is_stub(&self) -> bool {
        self.id.is_some() && self.level > 1
    }
}

/// [component] without its null fields: how an agent whose output schema makes it write every field leaves one out.
fn without_nulls(mut component: Value) -> Value {
    if let Some(fields) = component.as_object_mut() {
        fields.retain(|_, field| !field.is_null());
    }
    component
}

/// Whether [component] has an id of its own: it holds a value (see Component::state), or, in a layout, shows
/// entries that are counted.
pub(crate) fn stateful(component: &Value) -> bool {
    match component["type"].as_str() {
        Some("input" | "check" | "choices" | "select") => true,
        Some("grid" | "stack" | "list") => component.get("each").is_some(),
        Some("card") => component["check"].is_object(),
        _ => false,
    }
}

fn object(entry: Value, i: usize, field: &str) -> Result<Map<String, Value>, String> {
    match without_nulls(entry) {
        Value::Object(object) => Ok(object),
        _ => Err(format!("entry {i} of {field:?} isn't an object")),
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(String::from)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn built(components: Value) -> Result<Value, String> {
        let tree = Tree::new(components, "reply", false)?;
        tree.check_filled(|stub| serde_json::from_value::<crate::Component>(stub).map(|_| ()).map_err(|e| e.to_string()))?;
        Ok(tree.build(|_, value| Some(value)).unwrap())
    }

    #[test]
    fn a_flat_list_builds_the_tree_it_describes() {
        let flat = json!([
            {"children": [{"type": "text", "text": "Hi"}, {"id": "g", "type": "grid", "columns": 3}, {"id": "b", "type": "badge", "text": "whole"}]},
            {"id": "g", "children": [{"id": "x", "type": "card", "title": "X"}, {"type": "card", "title": "Y", "children": [{"id": "z", "type": "text"}]}]},
            {"id": "z", "type": "text", "text": "deep"},
            {"id": "x", "body": "filled"},
        ]);
        assert_eq!(built(flat).unwrap(), json!({"type": "stack", "children": [
            {"type": "text", "text": "Hi"},
            {"type": "grid", "columns": 3, "children": [
                {"type": "card", "title": "X", "body": "filled"},
                {"type": "card", "title": "Y", "children": [{"type": "text", "text": "deep"}]}]},
            {"type": "badge", "text": "whole"}]}));
        assert_eq!(built(json!([{"type": "text", "text": "Hi"}])).unwrap(), json!({"type": "text", "text": "Hi"}));
    }

    // COMP-8
    #[test]
    fn interactive_components_keep_their_ids() {
        let flat = json!([{"id": "root", "type": "card", "title": "T", "check": {"done": false}, "children": [
                {"id": "a", "type": "input"}, {"id": "b", "type": "check"}, {"id": "c", "type": "card", "title": "C"}, {"id": "t", "type": "text", "text": "x"},
                {"id": "d", "type": "choices", "options": ["A"]}]},
            {"id": "b", "done": true}]);
        assert_eq!(built(flat).unwrap(), json!({"id": "root", "type": "card", "title": "T", "check": {"done": false}, "children": [
            {"id": "a", "type": "input"}, {"id": "b", "type": "check", "done": true}, {"type": "card", "title": "C"}, {"type": "text", "text": "x"},
            {"id": "d", "type": "choices", "options": ["A"]}]}));
        assert_eq!(built(json!([{"id": "a", "type": "input"}])).unwrap(), json!({"id": "a", "type": "input"}));
        assert_eq!(built(json!({"type": "input", "id": "a"})).unwrap(), json!({"type": "input", "id": "a"}));
    }

    #[test]
    fn a_flat_list_that_doesnt_add_up_is_refused() {
        let root = json!({"id": "root", "children": [{"id": "a", "type": "stack"}]});
        for (components, why) in [
            (json!([]), "empty list"),
            (json!(["a"]), "entry 0 of \"reply\" isn't an object"),
            (json!([root, {"type": "text", "text": "x"}]), "no \"id\""),
            (json!([root, {"id": "b", "text": "x"}]), "no earlier entry's \"children\" declares"),
            (json!([root, {"id": "root", "children": []}]), "no earlier entry's \"children\" declares"),
            (json!([root, {"id": "a", "type": "grid", "children": []}]), "changes the type of \"a\" from \"stack\" to \"grid\""),
            (json!([root, {"id": "a", "children": [{"id": "a", "type": "stack"}]}]), "declared twice"),
            (json!([root, {"id": "a", "children": [{"id": "root", "type": "stack"}]}]), "declared twice"),
            (json!([{"children": [{"id": "a", "type": "text"}, {"id": "a", "type": "text"}]}]), "declared twice"),
            (json!([{"children": [{"id": "a"}]}, {"id": "a", "type": "text", "text": "x"}]), "no \"type\""),
            (json!([{"children": [{"id": "", "type": "text"}]}]), "isn't an \"id\""),
            (json!([root]), "\"a\" is never filled: missing field `children`"),
            (json!([{"type": "skeleton"}]), "unknown variant `skeleton`"),
        ] {
            let refused = built(components.clone()).expect_err(&components.to_string());
            assert!(refused.contains(why), "{components}: {refused}");
        }
    }

    #[test]
    fn a_long_chain_of_stubs_is_refused_without_running_out_of_stack() {
        let mut entries = vec![json!({"children": [{"id": "0", "type": "stack"}]})];
        entries.extend((0..100_000).map(|i| json!({"id": i.to_string(), "children": [{"id": (i + 1).to_string(), "type": "stack"}]})));
        assert_eq!(built(entries.into()).unwrap_err(), TOO_DEEP);
    }
}
