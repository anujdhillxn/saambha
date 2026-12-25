//! What the interactive components of a message hold while it's drawn, by their ids, and the text that
//! shows it: $id or ${id}.

use std::cell::RefCell;
use std::collections::BTreeMap;

use gtk::prelude::*;
use serde_json::{Map, Value};

use crate::component::Component;

type Values = BTreeMap<String, Value>;

/// Draws a label again, unless it's gone.
type Redraw = Box<dyn Fn(&State) -> bool>;

pub(crate) struct State {
    values: RefCell<Values>,
    /// The labels whose text may refer to a value.
    labels: RefCell<Vec<Redraw>>,
}

impl State {
    pub fn new(message: &Component) -> State {
        State { values: RefCell::new(declared(message)), labels: RefCell::default() }
    }

    /// The text the input [id] holds.
    pub fn text(&self, id: &str) -> Option<String> {
        self.values.borrow().get(id)?.as_str().map(String::from)
    }

    pub fn set(&self, id: &str, value: Value) {
        self.values.borrow_mut().insert(id.to_string(), value);
        self.changed();
    }

    /// Holds what [new] does in place of [old], components it's drawn instead of. What was typed in an
    /// input stays, unless it starts with something else.
    pub fn replace(&self, old: &Component, new: &Component) {
        let (before, mut after) = (declared(old), declared(new));
        let mut typed = Vec::new();
        new.each(&mut |c| if let Component::Input { id: Some(id), .. } = c { typed.push(id) });
        let mut values = self.values.borrow_mut();
        for (id, value) in before {
            let held = values.remove(&id);
            if typed.contains(&&id) && after[&id] == value && let Some(held) = held {
                after.insert(id, held);
            }
        }
        values.append(&mut after);
        drop(values);
        self.changed();
    }

    /// The values of [ids] (all of them if None) as an action is given them.
    pub fn inputs(&self, ids: Option<&[String]>) -> Value {
        let values = self.values.borrow();
        values.iter().filter(|(id, _)| ids.is_none_or(|ids| ids.contains(id))).map(|(id, value)| (id.clone(), value.clone()))
            .collect::<Map<_, _>>().into()
    }

    /// [text] with each $id and ${id} what that component holds; others stay as they are.
    pub fn fill(&self, text: &str) -> String {
        fill(text, &self.values.borrow())
    }

    /// Shows [text] in [label] as [markup] makes it, again each time what it refers to changes.
    pub fn bind(&self, label: &gtk::Label, text: &str, markup: impl Fn(&str, &State) -> String + 'static) {
        label.set_label(&markup(text, self));
        if !text.contains('$') {
            return;
        }
        let (label, text) = (label.downgrade(), text.to_string());
        self.labels.borrow_mut().push(Box::new(move |state| {
            let Some(label) = label.upgrade() else { return false };
            label.set_label(&markup(&text, state));
            true
        }));
    }

    fn changed(&self) {
        self.labels.borrow_mut().retain(|show| show(self));
    }
}

/// What the components in [component] with an id start with.
fn declared(component: &Component) -> Values {
    let mut values = Values::new();
    component.each(&mut |c| values.extend(c.state().map(|(id, value)| (id.to_string(), value))));
    values
}

fn fill(text: &str, values: &Values) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let braced = rest.strip_prefix('{').and_then(|inner| inner.split_once('}'))
            .and_then(|(id, after)| Some((values.get(id)?, after)));
        // The longest id there that isn't only the start of another word.
        let bare = || values.iter().filter(|(id, _)| !id.is_empty()).filter_map(|(id, value)| Some((id.len(), value, rest.strip_prefix(id.as_str())?)))
            .filter(|(_, _, after)| !after.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
            .max_by_key(|(length, _, _)| *length).map(|(_, value, after)| (value, after));
        match braced.or_else(bare) {
            Some((value, after)) => {
                out.push_str(&shown(value));
                rest = after;
            }
            None => out.push('$'),
        }
    }
    out.push_str(rest);
    out
}

fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(several) => several.iter().map(shown).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::saved::from_json;

    fn component(json: Value) -> Component {
        from_json(&json.to_string()).unwrap()
    }

    #[test]
    fn it_starts_with_what_the_components_with_ids_do() {
        let state = State::new(&component(json!({"type": "stack", "children": [
            {"type": "input", "id": "name", "value": "Ada"}, {"type": "input", "id": "empty"}, {"type": "input", "value": "no id"},
            {"type": "grid", "children": [{"type": "check", "id": "ok", "done": true}, {"type": "card", "id": "card", "title": "A", "check": {"done": false}}]},
            {"type": "list", "items": ["x", {"type": "choices", "id": "one", "options": ["A", "B"]},
                {"type": "choices", "id": "any", "multiple": true, "options": ["A", "B"], "chosen": ["A", "B"]}]}]})));

        assert_eq!(state.inputs(None), json!({"name": "Ada", "empty": "", "ok": true, "card": false, "one": "", "any": ["A", "B"]}));
        assert_eq!(state.inputs(Some(&["ok".into(), "nobody".into()])), json!({"ok": true}));
        assert_eq!(state.inputs(Some(&[])), json!({}));
        assert_eq!(state.fill("$name: $any ${ok}, $one"), "Ada: A, B true, ");
        state.set("name", "Grace".into());
        assert_eq!(state.fill("$name"), "Grace");
    }

    #[test]
    fn only_whole_ids_are_filled_in() {
        let values = [("a", "1"), ("a-b", "2"), ("a_c", "3"), ("$", "4")].map(|(id, value)| (id.to_string(), value.into())).into();
        for (text, filled) in [("$a $a. ($a)", "1 1. (1)"), ("$a-b, $a-c, $a_c", "2, 1-c, 3"), ("${a}b $ab $a_b", "1b $ab $a_b"),
                               ("$5 ${b} ${a $", "$5 ${b} ${a $"), ("${a-b}${a}", "21"), ("", "")] {
            assert_eq!(fill(text, &values), filled, "{text}");
        }
        assert_eq!(fill("$a", &[("a".to_string(), "$a".into())].into()), "$a", "what's filled in isn't filled in again");
    }

    #[test]
    fn a_component_drawn_again_keeps_what_was_typed() {
        let old = json!({"type": "stack", "children": [{"type": "input", "id": "kept"}, {"type": "input", "id": "changed"},
            {"type": "check", "id": "ticked", "done": false}, {"type": "input", "id": "gone"}]});
        let new = json!({"type": "stack", "children": [{"type": "input", "id": "kept"}, {"type": "input", "id": "changed", "value": "new"},
            {"type": "check", "id": "ticked", "done": false}, {"type": "input", "id": "added"}]});
        let (old, new) = (component(old), component(new));
        let state = State::new(&old);
        for id in ["kept", "changed", "gone", "beside"] {
            state.set(id, "typed".into());
        }
        state.set("ticked", true.into());

        state.replace(&old, &new);

        assert_eq!(state.inputs(None), json!({"kept": "typed", "changed": "new", "ticked": false, "added": "", "beside": "typed"}));
    }
}
