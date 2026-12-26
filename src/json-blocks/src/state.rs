//! A message while it's drawn: its components as they're used, what the interactive ones hold, by their
//! ids, and the text that shows it: $id or ${id}.

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::board::{Board, Data, Ticked};
use crate::component::{Component, Slot};
use crate::layout::Layout;
use crate::saved::answer;

/// What the interactive components hold, by their ids.
pub type Values = BTreeMap<String, Value>;

/// Shows again what refers to a value, unless it's gone.
type Refresh = Box<dyn Fn(&State) -> bool>;

pub struct State {
    /// The message as it is now, its checks ticked, its choices answered and its slots refilled.
    root: RefCell<Component>,
    values: RefCell<Values>,
    refreshes: RefCell<Vec<Refresh>>,
    /// The layout the message is made of, if it's of one: it's made again as what it refers to changes.
    board: Option<RefCell<Board>>,
    /// What a layout's components held when that was last told of.
    told: RefCell<Values>,
}

/// What using a component triggers.
#[derive(Debug, PartialEq)]
pub struct Triggered {
    pub action: String,
    /// What it's given (see Handler).
    pub given: Value,
    /// The tick it's for, in a layout, which goes by how the action does (see State::acted).
    pub ticked: Option<Ticked>,
}

/// How a layout's components differ from those last drawn.
pub struct Redraw {
    pub was: Component,
    pub now: Component,
    /// The ids whose values have changed.
    pub changed: Vec<String>,
}

impl State {
    pub fn new(message: &Component) -> State {
        State { root: RefCell::new(message.clone()), values: RefCell::new(declared(message)), refreshes: RefCell::default(), board: None, told: RefCell::default() }
    }

    /// The state of [layout] with [data].
    pub fn of(layout: Layout, data: Data) -> State {
        let mut board = Board::new(layout, data);
        let values = board.values();
        State { root: RefCell::new(board.make()), values: RefCell::new(values.clone()), refreshes: RefCell::default(), board: Some(RefCell::new(board)), told: RefCell::new(values) }
    }

    /// The component as it is now.
    pub fn shown(&self) -> Component {
        self.root.borrow().clone()
    }

    pub fn values(&self) -> Values {
        self.values.borrow().clone()
    }

    /// Makes [change] to the layout, if it's of one.
    fn on_board<T>(&self, change: impl FnOnce(&mut Board) -> T) -> Option<T> {
        let mut board = self.board.as_ref()?.borrow_mut();
        let changed = change(&mut board);
        *self.values.borrow_mut() = board.values();
        Some(changed)
    }

    /// Has another [layout], with [data], in place of the one there.
    pub fn put(&self, layout: Layout, data: Data) {
        self.on_board(|board| board.put(layout, data));
    }

    /// Has [data] for its layout, the source [reloaded] having given its again, if one has.
    pub fn feed(&self, data: Data, reloaded: Option<&str>) {
        self.on_board(|board| board.feed(data, reloaded));
    }

    /// The action triggered by [ticked] is done, or why it failed: then the tick is undone.
    pub fn acted(&self, ticked: Ticked, how: Result<(), String>) {
        self.on_board(|board| board.acted(ticked, how));
    }

    /// Makes its layout, if it's of one, again as things are now, to be drawn in place of what was.
    pub fn redraw(&self) -> Option<Redraw> {
        let now = self.on_board(Board::make)?;
        let values = self.values();
        let told = self.told.replace(values.clone());
        let changed = values.iter().filter(|(id, value)| told.get(*id) != Some(value)).map(|(id, _)| id.clone()).collect();
        Some(Redraw { was: self.root.replace(now.clone()), now, changed })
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
        let Some(id) = id else { return };
        if self.on_board(|board| board.hold(&id, value.clone())).is_none() {
            self.values.borrow_mut().insert(id, value);
            self.changed();
        }
    }

    /// The check, or card with one, at [path] is ticked, or not, as [done] says: what that triggers, if anything.
    pub fn tick(&self, path: &[usize], done: bool) -> Option<Triggered> {
        // As it's drawn: ticking it can change what's shown where.
        let mut source = self.source(path)?;
        let ticks = |component: &mut Component| component.shown().checkbox_mut().map(|check| check.done = done);
        ticks(&mut source)?;
        self.root.borrow_mut().at(path).and_then(ticks);
        if self.board.is_none() {
            self.set(path, done.into());
        }
        let ticked = self.on_board(|board| board.tick(path, done, source.action().is_some())).flatten();
        self.triggers(&source, ticked)
    }

    /// The choices at [path] are answered [picked]: what that says, as the user's words.
    pub fn choose(&self, path: &[usize], picked: &[String]) -> Option<String> {
        let Component::Choices { text, .. } = self.source(path)? else { return None };
        if let Some(Component::Choices { chosen, .. }) = self.root.borrow_mut().at(path).map(Component::shown) {
            *chosen = picked.to_vec();
        }
        self.on_board(|board| board.answer(path, picked));
        Some(answer(&text, picked))
    }

    /// The component drawn at [path], as an action is given it.
    fn source(&self, path: &[usize]) -> Option<Component> {
        match &self.board {
            Some(board) => board.borrow().source(path),
            None => self.root.borrow_mut().at(path).map(|at| at.shown().clone()),
        }
    }

    fn triggers(&self, source: &Component, ticked: Option<Ticked>) -> Option<Triggered> {
        let action = source.action()?.to_string();
        let given = json!({"action": action, "inputs": self.inputs(source.inputs()), "source": source});
        Some(Triggered { action, given, ticked })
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

    /// What the component at [path] triggers, if it has an action.
    pub fn triggered(&self, path: &[usize]) -> Option<Triggered> {
        self.triggers(&self.source(path)?, None)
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
                (Component::Select { value: was, .. }, Component::Select { value: now, options, .. }) => {
                    was == now && options.iter().any(|option| held.get(id).is_some_and(|picked| picked == option))
                }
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

    /// [text] with each $id and ${id} what that component holds; others stay as they are, as does a
    /// layout's text, which it's made with already.
    pub fn fill(&self, text: &str) -> String {
        if self.board.is_some() { text.into() } else { fill(text, &self.values.borrow()) }
    }

    /// Has [refresh] show again what refers to a value each time one changes, till it says it's gone.
    pub fn on_change(&self, refresh: impl Fn(&State) -> bool + 'static) {
        if self.board.is_none() {
            self.refreshes.borrow_mut().push(Box::new(refresh));
        }
    }

    fn changed(&self) {
        self.refreshes.borrow_mut().retain(|refresh| refresh(self));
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

pub(crate) fn shown(value: &Value) -> String {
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

        let Triggered { action, given, .. } = state.triggered(&[0]).unwrap();

        assert_eq!(action, "jobs.mark");
        assert_eq!(given, json!({"action": "jobs.mark", "inputs": {"ok": true},
            "source": {"type": "check", "id": "ok", "done": true, "action": "jobs.mark", "inputs": ["ok"]}}));
        assert_eq!(state.triggered(&[1]), None);
    }

    // COMP-9
    #[test]
    fn a_cards_checks_action_is_given_the_whole_card() {
        let state = State::new(&component(json!({"type": "card", "title": "A", "id": "a", "check": {"done": true, "action": "jobs.mark", "inputs": []}})));

        let given = json!({"action": "jobs.mark", "inputs": {}, "source": {"type": "card", "title": "A", "id": "a", "check": {"done": false, "action": "jobs.mark", "inputs": []}}});
        assert_eq!(state.tick(&[], false), Some(Triggered { action: "jobs.mark".into(), given, ticked: None }));
    }
}
