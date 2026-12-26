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

    /// The options picked of the choices [id].
    pub fn picked(&self, id: &str) -> Vec<String> {
        match self.values.borrow().get(id) {
            Some(Value::String(one)) if !one.is_empty() => vec![one.clone()],
            Some(Value::Array(several)) => several.iter().filter_map(|option| option.as_str().map(String::from)).collect(),
            _ => Vec::new(),
        }
    }

    /// The component at [path] holds [value], which shows if it has an id.
    pub fn set(&self, path: &[usize], value: Value) {
        let id = self.root.borrow_mut().at(path).and_then(|at| Some(at.shown().state()?.0.to_string()));
        if let Some(id) = id {
            self.values.borrow_mut().insert(id, value);
            self.changed();
        }
    }

    /// The check, or card with one, at [path] is ticked, or not, as [done] says.
    pub fn tick(&self, path: &[usize], done: bool) {
        if let Some(check) = self.root.borrow_mut().at(path).and_then(|at| at.shown().checkbox_mut()) {
            check.done = done;
        }
        self.set(path, done.into());
    }

    /// The choices at [path] are answered [picked].
    pub fn choose(&self, path: &[usize], picked: &[String]) {
        if let Some(Component::Choices { chosen, .. }) = self.root.borrow_mut().at(path).map(Component::shown) {
            *chosen = picked.to_vec();
        }
    }

    /// The slot at [path] holds [slot]. What it held till then, as it was used, if that was another component.
    pub fn refill(&self, path: &[usize], slot: Slot) -> Option<Component> {
        let new = slot.snapshot.clone();
        let old = {
            let mut root = self.root.borrow_mut();
            let Some(Component::Slot(at)) = root.at(path) else { return None };
            std::mem::replace(at, slot).snapshot
        };
        if old == new {
            return None;
        }
        self.replace(&old, &new);
        Some(*old)
    }

    /// The action the component at [path] triggers, if it has one, and what it's given (see Handler).
    pub fn triggered(&self, path: &[usize]) -> Option<(String, Value)> {
        let mut root = self.root.borrow_mut();
        let source = root.at(path)?.shown();
        let action = source.action()?;
        Some((action.to_string(), json!({"action": action, "inputs": self.inputs(source.inputs()), "source": source})))
    }

    /// Holds what [new] does in place of [old], components it's drawn instead of. What was typed in an
    /// input stays, unless it starts with something else, and so does what was picked of the same choices.
    fn replace(&self, old: &Component, new: &Component) {
        let mut before = BTreeMap::new();
        old.each(&mut |c| before.extend(c.state().map(|(id, _)| (id, c))));
        let mut values = self.values.borrow_mut();
        let mut held: Values = before.keys().filter_map(|id| values.remove_entry(*id)).collect();
        new.each(&mut |c| {
            let Some((id, value)) = c.state() else { return };
            let stays = before.get(id).is_some_and(|was| match (was, c) {
                (Component::Input { .. }, Component::Input { .. }) => was.state() == c.state(),
                (Component::Choices { .. }, _) => *was == c,
                _ => false,
            });
            let value = if stays { held.remove(id).unwrap_or(value) } else { value };
            values.insert(id.to_string(), value);
        });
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
        state.set(&[0], "Grace".into());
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
            {"type": "check", "id": "ticked", "done": false}, {"type": "input", "id": "gone"},
            {"type": "choices", "id": "picked", "options": ["A", "B"]}, {"type": "choices", "id": "other", "options": ["A", "B"]}]});
        let new = json!({"type": "stack", "children": [{"type": "input", "id": "kept"}, {"type": "input", "id": "changed", "value": "new"},
            {"type": "check", "id": "ticked", "done": false}, {"type": "input", "id": "added"},
            {"type": "choices", "id": "picked", "options": ["A", "B"]}, {"type": "choices", "id": "other", "options": ["A", "C"]}]});
        let (old, new) = (component(old), component(new));
        let state = State::new(&Component::Stack { direction: Default::default(), children: vec![old.clone(), component(json!({"type": "input", "id": "beside"}))] });
        for typed in [&[0, 0][..], &[0, 1], &[0, 3], &[1]] {
            state.set(typed, "typed".into());
        }
        state.set(&[0, 2], true.into());
        state.set(&[0, 4], "B".into());
        state.set(&[0, 5], "B".into());

        state.replace(&old, &new);

        assert_eq!(state.inputs(None), json!({"kept": "typed", "changed": "new", "ticked": false, "added": "", "beside": "typed", "picked": "B", "other": ""}));
        assert_eq!((state.picked("picked"), state.picked("other")), (vec!["B".to_string()], vec![]));
    }

    #[test]
    fn what_refers_to_a_value_is_told_of_changes_till_its_gone() {
        let state = State::new(&component(json!({"type": "input", "id": "name"})));
        let seen = Rc::new(RefCell::new(Vec::new()));
        state.on_change({ let seen = seen.clone(); move |state| { seen.borrow_mut().push(state.fill("$name")); seen.borrow().len() < 2 } });

        for name in ["A", "B", "C"] {
            state.set(&[], name.into());
        }
        state.set(&[0], "nobody".into());

        assert_eq!(*seen.borrow(), ["A", "B"]);
    }

    #[test]
    fn a_slot_is_drawn_again_only_for_another_component_than_it_shows() {
        let holding = |done: bool, version: u32| Slot { source: [("version".to_string(), version.into())].into_iter().collect(),
            snapshot: Box::new(component(json!({"type": "check", "id": "ok", "done": done}))) };
        let state = State::new(&Component::Stack { direction: Default::default(), children: vec![Component::Slot(holding(false, 1))] });

        let shown = |done| Some(*holding(done, 0).snapshot);
        assert_eq!(state.refill(&[0], holding(false, 2)), None);
        assert_eq!(state.refill(&[0], holding(true, 3)), shown(false));
        assert_eq!(state.fill("$ok"), "true");
        state.tick(&[0], false);
        assert_eq!(state.refill(&[0], holding(true, 4)), shown(false), "it was unticked since");
        assert_eq!(state.refill(&[1], holding(true, 5)), None, "not a slot");
    }

    // COMP-9
    #[test]
    fn an_action_is_given_the_component_as_it_is_and_its_inputs() {
        let state = State::new(&component(json!({"type": "stack", "children": [{"type": "check", "id": "ok", "done": false, "action": "jobs.mark", "inputs": ["ok"]},
            {"type": "input", "id": "name"}]})));
        state.tick(&[0], true);

        let (action, given) = state.triggered(&[0]).unwrap();

        assert_eq!(action, "jobs.mark");
        assert_eq!(given, json!({"action": "jobs.mark", "inputs": {"ok": true},
            "source": {"type": "check", "id": "ok", "done": true, "action": "jobs.mark", "inputs": ["ok"]}}));
        assert_eq!(state.triggered(&[1]), None);
    }

    // COMP-9
    #[test]
    fn a_cards_checks_action_is_given_the_whole_card() {
        let state = State::new(&component(json!({"type": "card", "title": "A", "id": "a", "check": {"done": true, "action": "jobs.mark", "inputs": []}})));
        state.tick(&[], false);

        assert_eq!(state.triggered(&[]), Some(("jobs.mark".into(), json!({"action": "jobs.mark", "inputs": {},
            "source": {"type": "card", "title": "A", "id": "a", "check": {"done": false, "action": "jobs.mark", "inputs": []}}}))));
    }
}
