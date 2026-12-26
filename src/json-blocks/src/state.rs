//! A message while it's drawn: its components as they're used, what the interactive ones hold, by their
//! ids, and the text that shows it: $id or ${id}.

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::component::{Component, Slot};

type Values = BTreeMap<String, Value>;

/// Shows again what refers to a value, unless it's gone.
type Redraw = Box<dyn Fn(&State) -> bool>;

pub struct State {
    /// The message as it is now, its checks ticked, its choices answered and its slots refilled.
    root: RefCell<Component>,
    values: RefCell<Values>,
    redraws: RefCell<Vec<Redraw>>,
}

impl State {
    pub fn new(message: &Component) -> State {
        State { root: RefCell::new(message.clone()), values: RefCell::new(declared(message)), redraws: RefCell::default() }
    }

    /// The text the input [id] holds.
    pub fn text(&self, id: &str) -> Option<String> {
        self.values.borrow().get(id)?.as_str().map(String::from)
    }

    /// The component that goes by [id], if it has one, holds [value].
    pub fn set(&self, id: Option<&str>, value: Value) {
        if let Some(id) = id {
            self.values.borrow_mut().insert(id.to_string(), value);
            self.changed();
        }
    }

    /// The check, or card with one, at [path], which goes by [id], is ticked, or not, as [done] says.
    pub fn tick(&self, path: &[usize], id: Option<&str>, done: bool) {
        if let Some(check) = self.root.borrow_mut().at(path).and_then(|at| at.shown().checkbox_mut()) {
            check.done = done;
        }
        self.set(id, done.into());
    }

    /// The choices at [path] are answered [picked].
    pub fn choose(&self, path: &[usize], picked: &[String]) {
        if let Some(Component::Choices { chosen, .. }) = self.root.borrow_mut().at(path).map(Component::shown) {
            *chosen = picked.to_vec();
        }
    }

    /// The slot at [path] holds [slot]. Whether what's there is to be drawn again.
    pub fn refill(&self, path: &[usize], slot: Slot) -> bool {
        let (old, new) = {
            let mut root = self.root.borrow_mut();
            let Some(Component::Slot(at)) = root.at(path) else { return false };
            let new = slot.snapshot.clone();
            (std::mem::replace(at, slot).snapshot, new)
        };
        if old == new {
            return false;
        }
        self.replace(&old, &new);
        true
    }

    /// The action the component at [path] triggers, if it has one, and what it's given (see Handler).
    pub fn triggered(&self, path: &[usize]) -> Option<(String, Value)> {
        let mut root = self.root.borrow_mut();
        let source = root.at(path)?.shown();
        let action = source.action()?;
        Some((action.to_string(), json!({"action": action, "inputs": self.inputs(source.inputs()), "source": source})))
    }

    /// Holds what [new] does in place of [old], components it's drawn instead of. What was typed in an
    /// input stays, unless it starts with something else.
    fn replace(&self, old: &Component, new: &Component) {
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
    fn inputs(&self, ids: Option<&[String]>) -> Value {
        let values = self.values.borrow();
        values.iter().filter(|(id, _)| ids.is_none_or(|ids| ids.contains(id))).map(|(id, value)| (id.clone(), value.clone()))
            .collect::<Map<_, _>>().into()
    }

    /// [text] with each $id and ${id} what that component holds; others stay as they are.
    pub fn fill(&self, text: &str) -> String {
        fill(text, &self.values.borrow())
    }

    /// Has [redraw] show again what refers to a value each time one changes, till it says it's gone.
    pub fn on_change(&self, redraw: impl Fn(&State) -> bool + 'static) {
        self.redraws.borrow_mut().push(Box::new(redraw));
    }

    fn changed(&self) {
        self.redraws.borrow_mut().retain(|redraw| redraw(self));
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
    use std::rc::Rc;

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
        state.set(Some("name"), "Grace".into());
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
            state.set(Some(id), "typed".into());
        }
        state.set(Some("ticked"), true.into());

        state.replace(&old, &new);

        assert_eq!(state.inputs(None), json!({"kept": "typed", "changed": "new", "ticked": false, "added": "", "beside": "typed"}));
    }

    #[test]
    fn what_refers_to_a_value_is_told_of_changes_till_its_gone() {
        let state = State::new(&component(json!({"type": "input", "id": "name"})));
        let seen = Rc::new(RefCell::new(Vec::new()));
        state.on_change({ let seen = seen.clone(); move |state| { seen.borrow_mut().push(state.fill("$name")); seen.borrow().len() < 2 } });

        for name in ["A", "B", "C"] {
            state.set(Some("name"), name.into());
        }
        state.set(None, "nobody".into());

        assert_eq!(*seen.borrow(), ["A", "B"]);
    }

    #[test]
    fn a_slot_is_drawn_again_only_for_another_component_than_it_shows() {
        let holding = |done: bool, version: u32| Slot { source: [("version".to_string(), version.into())].into_iter().collect(),
            snapshot: Box::new(component(json!({"type": "check", "id": "ok", "done": done}))) };
        let state = State::new(&Component::Stack { direction: Default::default(), children: vec![Component::Slot(holding(false, 1))] });

        assert!(!state.refill(&[0], holding(false, 2)));
        assert!(state.refill(&[0], holding(true, 3)));
        assert_eq!(state.fill("$ok"), "true");
        state.tick(&[0], Some("ok"), false);
        assert!(state.refill(&[0], holding(true, 4)), "it was unticked since");
        assert!(!state.refill(&[1], holding(true, 5)), "not a slot");
    }

    // COMP-9
    #[test]
    fn an_action_is_given_the_component_as_it_is_and_its_inputs() {
        let state = State::new(&component(json!({"type": "stack", "children": [{"type": "check", "id": "ok", "done": false, "action": "jobs.mark", "inputs": ["ok"]},
            {"type": "input", "id": "name"}]})));
        state.tick(&[0], Some("ok"), true);

        let (action, given) = state.triggered(&[0]).unwrap();

        assert_eq!(action, "jobs.mark");
        assert_eq!(given, json!({"action": "jobs.mark", "inputs": {"ok": true},
            "source": {"type": "check", "id": "ok", "done": true, "action": "jobs.mark", "inputs": ["ok"]}}));
        assert_eq!(state.triggered(&[1]), None);
    }
}
