//! A layout as it's used: with its data, what's typed, picked and ticked in it, and how those ticks' actions
//! went, made into the component they come to.

use std::cell::RefCell;
use std::collections::hash_map::{DefaultHasher, HashMap};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::component::{Component, Framed, Item, choice};
use crate::layout::{ITEM, ITS_OWN, Known, Layout, Names, Piece, Reference, children_of, each_path, pieces, whole};
use crate::state::{Values, shown};

/// What a layout refers to by name.
pub type Data = BTreeMap<String, Datum>;

#[derive(Clone, Debug, PartialEq)]
pub enum Datum {
    Value(Arc<Value>),
    /// What a data provider gives, once or again and again.
    Source(Fed),
}

/// How getting data from a source is going.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fed {
    /// What it last gave, if it has.
    pub gave: Option<Arc<Value>>,
    pub running: bool,
    /// Why it failed, if it has since.
    pub failed: Option<String>,
}

pub(crate) struct Board {
    layout: Layout,
    data: Data,
    known: Known,
    /// As [known], in a template.
    known_to_entries: Known,
    /// What's typed and picked, by the components' ids.
    held: Values,
    ticks: BTreeMap<Key, Tick>,
    /// What choices were answered.
    answers: BTreeMap<Key, Vec<String>>,
    /// What can be ticked or answered, by its path in what was last made.
    made: BTreeMap<Vec<usize>, Made>,
    /// How many ticks have triggered an action.
    runs: u64,
}

/// Which component it is, however those around it come and go.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    /// Its JSON pointer in the layout.
    at: String,
    /// The entries it's drawn for, outermost first: a hash of each, and how many the same came before.
    entries: Vec<(u64, usize)>,
}

/// A check that's been ticked or unticked.
struct Tick {
    /// What it shows in place of what the layout and its data say, if anything.
    done: Option<bool>,
    /// What it goes back to if its action fails.
    before: bool,
    /// The run of its action that's awaited, if one is.
    run: Option<u64>,
    /// The sources whose data it comes from.
    from: Sources,
    /// Those of them still to reload before it shows what they say, once its action is done.
    awaits: Sources,
    error: Option<String>,
}

struct Made {
    key: Key,
    from: Sources,
    done: bool,
}

/// A tick whose action is triggered, to tell the state how that went (see State::acted).
#[derive(Debug, PartialEq)]
pub struct Ticked {
    key: Key,
    run: u64,
    done: bool,
}

/// The names of data that comes from sources.
type Sources = BTreeSet<String>;

impl Board {
    pub fn new(layout: Layout, data: Data) -> Board {
        let mut board = Board {
            layout, data, known: Known::new(), known_to_entries: Known::new(), held: Values::new(), ticks: BTreeMap::new(), answers: BTreeMap::new(),
            made: BTreeMap::new(), runs: 0,
        };
        board.name();
        board.pick();
        board
    }

    fn name(&mut self) {
        self.known = self.layout.known(self.data.keys().map(String::as_str));
        self.known_to_entries = self.known.clone();
        self.known_to_entries.insert(ITEM.into(), Names::Data);
    }

    /// Shows [layout] with [data] instead. What was typed or picked stays, unless its component starts with something else.
    pub fn put(&mut self, layout: Layout, data: Data) {
        let was = std::mem::replace(&mut self.layout, layout);
        self.held.retain(|id, _| {
            let (Some((was, _)), Some((now, _))) = (was.at(id), self.layout.at(id)) else { return false };
            was["type"] == now["type"] && if now["type"] == "choices" { was == now } else { was.get("value") == now.get("value") }
        });
        self.ticks.clear();
        self.answers.clear();
        self.data = data;
        self.name();
        self.pick();
    }

    /// Shows [data], the source [reloaded] having given its again, if one has.
    pub fn feed(&mut self, data: Data, reloaded: Option<&str>) {
        self.data = data;
        if let Some(reloaded) = reloaded {
            self.ticks.retain(|_, tick| {
                if tick.awaits.remove(reloaded) && tick.awaits.is_empty() {
                    tick.done = None;
                }
                tick.done.is_some() || tick.error.is_some()
            });
        }
        self.pick();
    }

    /// Keeps what each select has picked, so it stays as its options change.
    fn pick(&mut self) {
        let picked: Values = {
            let maker = Maker::new(self, true);
            let selects = self.layout.interactive().filter(|(_, node)| node["type"] == "select");
            selects.filter_map(|(id, _)| Some((id.to_string(), maker.held(id)?))).filter(|(_, picked)| picked != "").collect()
        };
        self.held.extend(picked);
    }

    pub fn hold(&mut self, id: &str, value: Value) {
        self.held.insert(id.into(), value);
    }

    /// What the interactive components hold, by their ids: those that wait for their data aside.
    pub fn values(&self) -> Values {
        let maker = Maker::new(self, true);
        self.layout.interactive().filter_map(|(id, _)| Some((id.to_string(), maker.held(id)?))).collect()
    }

    /// The component it comes to.
    pub fn make(&mut self) -> Component {
        let (component, made) = {
            let maker = Maker::new(self, false);
            (maker.root(), maker.made.take())
        };
        self.made = made;
        component
    }

    /// The component at [path] in what was last made, as an action is given it: its data's text as it is.
    pub fn source(&self, path: &[usize]) -> Option<Component> {
        let mut root = Maker::new(self, true).root();
        root.at(path).cloned()
    }

    /// The check at [path] is ticked, or not, as [done] says: what to tell acted of, if it [acts].
    pub fn tick(&mut self, path: &[usize], done: bool, acts: bool) -> Option<Ticked> {
        let Made { key, from, done: was } = self.made.get(path)?;
        let tick = self.ticks.entry(key.clone())
            .or_insert_with(|| Tick { done: None, before: *was, run: None, from: Sources::new(), awaits: Sources::new(), error: None });
        if tick.run.is_none() {
            tick.before = *was;
        }
        *tick = Tick { done: Some(done), before: tick.before, run: None, from: from.clone(), awaits: Sources::new(), error: None };
        if !acts {
            return None;
        }
        self.runs += 1;
        tick.run = Some(self.runs);
        Some(Ticked { key: key.clone(), run: self.runs, done })
    }

    pub fn acted(&mut self, ticked: Ticked, how: Result<(), String>) {
        let Some(tick) = self.ticks.get_mut(&ticked.key) else { return };
        if how.is_ok() {
            tick.before = ticked.done;
        }
        if tick.run != Some(ticked.run) {
            return; // it's been ticked again since
        }
        tick.run = None;
        tick.awaits = tick.from.clone();
        if let Err(why) = how {
            tick.done = Some(tick.before);
            tick.error = Some(format!("That didn't work: {why}"));
        }
    }

    pub fn answer(&mut self, path: &[usize], picked: &[String]) {
        if let Some(made) = self.made.get(path) {
            self.answers.insert(made.key.clone(), picked.to_vec());
        }
    }
}

/// Makes a board's component.
struct Maker<'a> {
    board: &'a Board,
    /// Whether it's made for an action to read, not to draw: text as it is, and nothing framed.
    plain: bool,
    /// The ids whose values are being worked out, which don't refer to themselves.
    busy: RefCell<BTreeSet<String>>,
    made: RefCell<BTreeMap<Vec<usize>, Made>>,
}

/// What a component is made in.
#[derive(Clone, Default)]
struct Scope<'a> {
    item: Option<&'a Value>,
    entries: Vec<(u64, usize)>,
    /// The sources that what it's in shows already.
    from: Sources,
    /// Whether it's data itself, whose text refers to nothing.
    data: bool,
}

/// What a reference comes to.
enum Found<'a> {
    Data(&'a Value),
    /// What an interactive component holds, or a count: plain text, never markdown.
    Plain(Value),
}

impl Found<'_> {
    fn value(&self) -> &Value {
        match self {
            Found::Data(value) => value,
            Found::Plain(value) => value,
        }
    }
}

/// What's written, or in the data, for a child.
enum Child<'a, T = String> {
    /// A list's item that's only text.
    Text(T),
    Component { node: &'a Value, data: bool },
}

struct Entry<'a> {
    item: &'a Value,
    /// Its part of a Key.
    key: (u64, usize),
}

impl<'a> Maker<'a> {
    fn new(board: &'a Board, plain: bool) -> Maker<'a> {
        Maker { board, plain, busy: RefCell::default(), made: RefCell::default() }
    }

    fn root(&self) -> Component {
        let made = self.component(self.board.layout.body(), String::new(), &mut Vec::new(), &Scope::default());
        made.unwrap_or_else(|why| Some(self.failed(why))).unwrap_or(Component::Stack { direction: Default::default(), children: Vec::new() })
    }

    /// The component [node], [at] this place in the layout, at [path] in what's made: None if it doesn't show.
    fn component(&self, node: &'a Value, at: String, path: &mut Vec<usize>, scope: &Scope<'a>) -> Result<Option<Component>, String> {
        let object = node.as_object().ok_or_else(|| format!("{node} isn't a component"))?;
        let kind = object.get("type").and_then(Value::as_str).ok_or("it has no \"type\"")?;
        let its_own = |field: &str| if scope.data { None } else { object.get(field) };
        let mut used = Sources::new();
        if let Some(when) = its_own("when") {
            let shows = self.shows(when, scope, &mut used);
            if self.waits(&used) {
                return Ok(Some(self.framed(Component::Skeleton, &used, scope, None)));
            }
            if !shows {
                return Ok(None);
            }
        }
        let each = its_own("each");
        let holds = children_of(kind).filter(|holds| each.is_some() || object.contains_key(*holds));
        let mut fields = Map::new();
        for (key, value) in object {
            if holds == Some(key) || key == "id" && each.is_some() || !scope.data && ITS_OWN.contains(&key.as_str()) {
                continue;
            }
            if let Some(value) = self.field(kind, key, value, scope, &mut used) {
                fields.insert(key.clone(), value);
            }
        }
        if kind == "table" && let Some(Value::Array(columns)) = fields.get("columns").cloned() {
            for row in fields.get_mut("rows").and_then(Value::as_array_mut).into_iter().flatten() {
                for (cell, column) in row.as_array_mut().into_iter().flatten().zip(&columns) {
                    if column.get("format").is_none() { texts(cell, 0); }
                }
            }
        }
        let entries = each.map(|_| self.entries(node, scope, &mut used)).transpose()?;
        let children = match holds.filter(|_| each.is_none()) {
            Some(holds) => self.children(kind, holds, &object[holds], scope, &mut used)?,
            None => Vec::new(),
        };
        if self.waits(&used) {
            return Ok(Some(self.framed(Component::Skeleton, &used, scope, None)));
        }
        if let Some(holds) = holds {
            fields.insert(holds.into(), Value::Array(Vec::new()));
        }
        let mut component = self.checked(kind, fields, scope)?;
        let error = self.used(&mut component, Key { at: at.clone(), entries: scope.entries.clone() }, path, &(&scope.from | &used));

        let within = Scope { from: &scope.from | &used, ..scope.clone() };
        let mut made = Vec::new();
        if let Some(entries) = entries {
            for Entry { item, key } in entries {
                let mut entry = Scope { item: Some(item), ..within.clone() };
                entry.entries.push(key);
                path.push(made.len());
                let shown = self.component(&node["template"], format!("{at}/template"), path, &entry).unwrap_or_else(|why| Some(self.failed(why)));
                path.pop();
                made.extend(shown.map(|shown| Item::Component(Box::new(shown))));
            }
            if made.is_empty() && let Some(empty) = object.get("empty") {
                made.extend(self.child(empty, format!("{at}/empty"), 0, path, &within)?);
            }
        }
        for (i, child) in children {
            made.extend(match child {
                Child::Text(text) => Some(Item::Text(text)),
                Child::Component { node, data } => {
                    let at = format!("{at}/{}/{i}", holds.unwrap_or_default());
                    self.child(node, at, made.len(), path, &Scope { data, ..within.clone() })?
                }
            });
        }
        match &mut component {
            Component::Grid { children, .. } | Component::Stack { children, .. } | Component::Card { children, .. } => {
                children.extend(made.into_iter().filter_map(|item| if let Item::Component(child) = item { Some(*child) } else { None }));
            }
            Component::List { items } => *items = made,
            _ => {}
        }
        Ok(Some(self.framed(component, &used, scope, error)))
    }

    /// The component [node], the child [index] of what's at [path]. One that isn't valid fails in its place,
    /// but in an entry it's the entry that does.
    fn child(&self, node: &'a Value, at: String, index: usize, path: &mut Vec<usize>, scope: &Scope<'a>) -> Result<Option<Item>, String> {
        path.push(index);
        let made = self.component(node, at, path, scope);
        path.pop();
        let made = if scope.item.is_none() { made.unwrap_or_else(|why| Some(self.failed(why))) } else { made? };
        Ok(made.map(|made| Item::Component(Box::new(made))))
    }

    /// The children [written] in the field [holds] of a [kind], each by its place there. Those that data has are data.
    fn children(&self, kind: &str, holds: &str, written: &'a Value, scope: &Scope<'a>, used: &mut Sources) -> Result<Vec<(usize, Child<'a>)>, String> {
        let known = self.known(scope);
        // What [value] refers to in the data, if that's all it is.
        let refers = |value: &'a Value| whole(value.as_str().filter(|_| !scope.data)?, known).filter(|to| known[to.name] == Names::Data);
        let mut find = |reference: &Reference| match self.find(reference, scope, used) {
            Some(Found::Data(value)) => Some(value),
            _ => None,
        };
        let (written, data) = match refers(written) {
            Some(reference) => match find(&reference) {
                Some(value) => (value, true),
                None => return Ok(Vec::new()),
            },
            None => (written, scope.data),
        };
        let list = written.as_array().ok_or_else(|| format!("the {holds:?} of a {kind} isn't a list"))?;
        let mut children = Vec::new();
        for (i, child) in list.iter().enumerate() {
            let (node, data) = match refers(child).filter(|_| !data) {
                Some(reference) => match find(&reference) {
                    Some(value) => (value, true),
                    None => continue,
                },
                None => (child, data),
            };
            children.push((i, if kind == "list" && !node.is_object() { Child::Text((node, data)) } else { Child::Component { node, data } }));
        }
        children.into_iter().filter_map(|(i, child)| {
            Some(Ok((i, match child {
                Child::Text((text, data)) => match self.field("text", "text", text, &Scope { data, ..scope.clone() }, used)? {
                    Value::String(text) => Child::Text(text),
                    other => return Some(Err(format!("{other} can't be in a list"))),
                },
                Child::Component { node, data } => Child::Component { node, data },
            })))
        }).collect()
    }

    /// The [kind] of component that [fields] make, its children aside.
    fn checked(&self, kind: &str, mut fields: Map<String, Value>, scope: &Scope) -> Result<Component, String> {
        if scope.data && fields.contains_key("id") {
            return Err(format!("a {kind} in data has an \"id\""));
        }
        // Its data's options can change without it: then the first is picked.
        if kind == "select" && fields.get("options").and_then(Value::as_array).zip(fields.get("value")).is_some_and(|(options, value)| !options.contains(value)) {
            fields.remove("value");
        }
        let component = Component::deserialize(Value::Object(fields)).map_err(|e| format!("a {kind} isn't valid: {e}"))?;
        match &component {
            Component::Slot(_) | Component::Skeleton => Err(format!("a {kind} can't be in data")),
            Component::Select { options, .. } if options.is_empty() => Ok(component),
            _ => component.validate_but_actions().map(|()| component),
        }
    }

    /// Has [component], which is [key], at [path] and made [from] these sources, as it's been used: what went
    /// wrong with that, if anything.
    fn used(&self, component: &mut Component, key: Key, path: &[usize], from: &Sources) -> Option<String> {
        if let Component::Choices { chosen, .. } = component {
            *chosen = self.board.answers.get(&key).cloned().unwrap_or_default();
            self.made.borrow_mut().insert(path.to_vec(), Made { key, from: from.clone(), done: false });
            return None;
        }
        let check = component.checkbox_mut()?;
        let tick = self.board.ticks.get(&key);
        check.done = tick.and_then(|tick| tick.done).unwrap_or(check.done);
        let made = Made { key, from: from.clone(), done: check.done };
        self.made.borrow_mut().insert(path.to_vec(), made);
        tick?.error.clone()
    }

    /// [component], framed if it can come to be reloading or have an error: it shows what the sources [used] give, or it's
    /// a check with an action, whose [error] it is. What it's in shows how its own sources are.
    fn framed(&self, component: Component, used: &Sources, scope: &Scope, error: Option<String>) -> Component {
        let its = used - &scope.from;
        let acts = matches!(component, Component::Check(_) | Component::Card { .. }) && component.action().is_some();
        if self.plain || its.is_empty() && !acts {
            return component;
        }
        let fed: Vec<_> = its.iter().filter_map(|name| match &self.board.data[name] {
            Datum::Source(fed) => Some((name, fed)),
            Datum::Value(_) => None,
        }).collect();
        let errors = fed.iter().filter_map(|(name, fed)| Some(format!("Couldn't load {name}: {}", fed.failed.as_ref()?))).chain(error).collect();
        let reloading = component != Component::Skeleton && fed.iter().any(|(_, fed)| fed.running);
        Component::Framed(Framed { component: Box::new(component), reloading, errors })
    }

    fn failed(&self, why: String) -> Component {
        let why = format!("This can't be shown: {why}");
        if self.plain { Component::Text { text: why } } else { Component::Failed { why } }
    }

    /// Whether one of the sources [used] hasn't given anything yet.
    fn waits(&self, used: &Sources) -> bool {
        used.iter().any(|name| matches!(&self.board.data[name], Datum::Source(Fed { gave: None, .. })))
    }

    fn known(&self, scope: &Scope) -> &'a Known {
        if scope.item.is_some() { &self.board.known_to_entries } else { &self.board.known }
    }

    /// The field [key] of a [kind] of component, [written] so: None if it's all a reference to nothing.
    fn field(&self, kind: &str, key: &str, written: &Value, scope: &Scope<'a>, used: &mut Sources) -> Option<Value> {
        if let ("check", Value::Object(check)) = (key, written) {
            return Some(check.iter().filter_map(|(key, value)| Some((key.clone(), self.field(key, key, value, scope, used)?))).collect::<Map<_, _>>().into());
        }
        let (text, markdown) = match (kind, key) {
            ("text" | "check" | "choices", "text") | ("card", "body") => (Some(0), true),
            ("fields" | "card", "fields") => (Some(1), true),
            ("table", "rows") => (None, true),
            ("table", "columns") | (_, "tags" | "options" | "inputs" | "labels") => (Some(1), false),
            (_, "series" | "columns" | "done" | "multiple" | "check") => (None, false),
            _ => (Some(0), false),
        };
        let mut value = match written {
            _ if scope.data => written.clone(),
            Value::Array(several) if (kind, key) == ("chart", "labels") => self.each_kept(several, scope, used),
            Value::Array(series) if (kind, key) == ("chart", "series") => self.series(series, scope, used),
            _ => self.value(written, markdown, text == Some(0), self.known(scope), scope, used)?,
        };
        if (kind, key) == ("chart", "series") {
            value.as_array_mut().into_iter().flatten().filter_map(|one| one.get_mut("name")).for_each(|name| texts(name, 0));
        }
        if let Some(depth) = text {
            texts(&mut value, depth);
        }
        Some(value)
    }

    /// Each of [several], null in the place of one that refers to nothing, so the others keep theirs.
    fn each_kept(&self, several: &[Value], scope: &Scope<'a>, used: &mut Sources) -> Value {
        several.iter().map(|one| self.value(one, false, false, self.known(scope), scope, used).unwrap_or_default()).collect()
    }

    /// A chart's [series], as written.
    fn series(&self, series: &[Value], scope: &Scope<'a>, used: &mut Sources) -> Value {
        series.iter().filter_map(|one| {
            let values = one.get("values").and_then(Value::as_array).map(|values| self.each_kept(values, scope, used));
            let mut one = self.value(one, false, false, self.known(scope), scope, used)?;
            if let Some(values) = values {
                one["values"] = values;
            }
            Some(one)
        }).collect()
    }

    /// [written] with what it refers to in place, in [markdown] or not; [text]: where a list held shows as text.
    fn value(&self, written: &Value, markdown: bool, text: bool, known: &Known, scope: &Scope<'a>, used: &mut Sources) -> Option<Value> {
        let mut inner = |value: &Value| self.value(value, markdown, false, known, scope, used);
        match written {
            Value::Array(values) => Some(values.iter().filter_map(inner).collect()),
            Value::Object(values) => Some(values.iter().filter_map(|(key, value)| Some((key.clone(), inner(value)?))).collect::<Map<_, _>>().into()),
            Value::String(written) if written.contains('$') => {
                if let Some(reference) = whole(written, known) {
                    return Some(match self.find(&reference, scope, used)? {
                        Found::Data(value) => value.clone(),
                        Found::Plain(value) if text || value.is_string() => self.words(&value, markdown).into(),
                        Found::Plain(value) => value,
                    });
                }
                Some(self.filled(written, markdown, known, scope, used).into())
            }
            other => Some(other.clone()),
        }
    }

    /// [written] with what it refers to as text.
    fn filled(&self, written: &str, markdown: bool, known: &Known, scope: &Scope<'a>, used: &mut Sources) -> String {
        let (mut out, mut ticks) = (String::with_capacity(written.len()), 0);
        for piece in pieces(written, known) {
            match piece {
                Piece::Text(text) | Piece::Unknown(text) => {
                    ticks += text.matches('`').count();
                    out.push_str(text);
                }
                // In code, everything is plain already.
                Piece::Reference(reference) => if let Some(found) = self.find(&reference, scope, used) {
                    out.push_str(&self.words(found.value(), markdown && ticks % 2 == 0));
                },
            }
        }
        out
    }

    /// [value] as text, which stays as it is even in [markdown].
    fn words(&self, value: &Value, markdown: bool) -> String {
        let text = shown(value);
        if self.plain || !markdown {
            return text;
        }
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            if c.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }

    /// What [reference] comes to, if anything, with the source it's from [used].
    fn find(&self, reference: &Reference, scope: &Scope<'a>, used: &mut Sources) -> Option<Found<'a>> {
        let Reference { name, path } = reference;
        if let Some(item) = scope.item.filter(|_| *name == ITEM) {
            return dig(item, path);
        }
        let found = match self.board.data.get(*name) {
            Some(Datum::Value(value)) => return dig(value, path),
            Some(Datum::Source(fed)) => {
                used.insert(name.to_string());
                return dig(fed.gave.as_deref()?, path);
            }
            None if self.board.known.get(*name) == Some(&Names::Entries) => {
                let (node, _) = self.board.layout.at(name)?;
                let shown = self.once(name, || self.entries(node, &Scope::default(), used).map(|entries| entries.len()))?;
                Value::from(shown.unwrap_or_default())
            }
            // Blank till it holds something.
            None => self.held(name).unwrap_or_else(|| "".into()),
        };
        Some(Found::Plain(match (path.as_slice(), found) {
            (["length"], Value::Array(several)) => several.len().into(),
            (_, found) => found,
        }))
    }

    /// What [work] on [name] comes to, unless it's what's being worked out.
    fn once<T>(&self, name: &str, work: impl FnOnce() -> T) -> Option<T> {
        if !self.busy.borrow_mut().insert(name.into()) {
            return None;
        }
        let done = work();
        self.busy.borrow_mut().remove(name);
        Some(done)
    }

    /// What the interactive component [id] holds, unless that waits for data.
    fn held(&self, id: &str) -> Option<Value> {
        self.once(id, || {
            let (node, at) = self.board.layout.at(id)?;
            let (kind, held, scope) = (node["type"].as_str()?, self.board.held.get(id), Scope::default());
            let start = |field: &str| {
                let mut used = Sources::new();
                let value = node.get(field).and_then(|value| self.field(kind, field, value, &scope, &mut used));
                if self.waits(&used) { None } else { Some(value) }
            };
            let options = || Some(start("options")?.and_then(|options| options.as_array().cloned()).unwrap_or_default());
            Some(match kind {
                "input" => match held {
                    Some(held) => held.clone(),
                    None => start("value")?.unwrap_or_else(|| "".into()),
                },
                "select" => {
                    let options = options()?;
                    let first = || options.first().cloned().unwrap_or_else(|| "".into());
                    match held {
                        Some(held) => if options.contains(held) { held.clone() } else { first() },
                        None => start("value")?.filter(|value| options.contains(value)).unwrap_or_else(first),
                    }
                }
                "choices" => {
                    let (options, multiple) = (options()?, node["multiple"] == true);
                    match held {
                        Some(Value::Array(several)) => several.iter().filter(|one| options.contains(one)).cloned().collect(),
                        Some(one) if options.contains(one) => one.clone(),
                        _ => choice(multiple, &[]),
                    }
                }
                _ => {
                    let key = Key { at: at.into(), entries: Vec::new() };
                    match self.board.ticks.get(&key).and_then(|tick| tick.done) {
                        Some(done) => done.into(),
                        None if kind == "check" => start("done")?.unwrap_or(false.into()),
                        None => start("check")?.and_then(|check| check.get("done").cloned()).unwrap_or(false.into()),
                    }
                }
            })
        })?
    }

    /// The entries the container [node] shows.
    fn entries(&self, node: &'a Value, scope: &Scope<'a>, used: &mut Sources) -> Result<Vec<Entry<'a>>, String> {
        let (known, each) = (self.known(scope), node["each"].as_str().unwrap_or_default());
        let list = match whole(&each_path(each), known).and_then(|reference| self.find(&reference, scope, used)) {
            None => return Ok(Vec::new()),
            Some(Found::Data(Value::Array(list))) => list,
            Some(_) => return Err(format!("{each} isn't a list")),
        };
        let search = node["search"].as_str().and_then(|search| whole(search, known)).and_then(|search| self.find(&search, scope, used));
        let search = search.map(|search| shown(search.value()).to_lowercase()).unwrap_or_default();
        let words: Vec<&str> = search.split_whitespace().collect();
        let mut same: HashMap<&Value, usize> = HashMap::new();
        let mut entries = Vec::new();
        for item in list {
            let before = same.entry(item).and_modify(|before| *before += 1).or_default();
            let mut hasher = DefaultHasher::new();
            item.hash(&mut hasher);
            let entry = Entry { item, key: (hasher.finish(), *before) };
            if !words.is_empty() {
                let text = text_in(item);
                if !words.iter().all(|word| text.contains(word)) {
                    continue;
                }
            }
            let shows = node["template"].get("when").is_none_or(|when| {
                let mut its = Sources::new();
                let shows = self.shows(when, &Scope { item: Some(item), ..Scope::default() }, &mut its);
                shows || self.waits(&its)
            });
            if shows {
                entries.push(entry);
            }
        }
        Ok(entries)
    }

    /// Whether what [when] refers to holds.
    fn shows(&self, when: &Value, scope: &Scope<'a>, used: &mut Sources) -> bool {
        let known = self.known(scope);
        let mut holds = |when: &Value| {
            let when = when.as_str().unwrap_or_default();
            let (reference, wanted) = when.strip_prefix('!').map_or((when, true), |reference| (reference, false));
            let found = whole(reference, known).and_then(|reference| self.find(&reference, scope, used));
            found.is_some_and(|found| holds(found.value())) == wanted
        };
        match when {
            // Each looked at, for the sources they're from.
            Value::Array(any) => any.iter().filter(|when| holds(when)).count() > 0,
            when => holds(when),
        }
    }
}

fn holds(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(yes) => *yes,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(several) => !several.is_empty(),
        Value::Object(_) => true,
    }
}

/// What [path] leads to in [value], if there's anything.
fn dig<'a>(value: &'a Value, path: &[&str]) -> Option<Found<'a>> {
    let mut at = value;
    for (i, field) in path.iter().enumerate() {
        at = match at {
            Value::Object(fields) => fields.get(*field)?,
            Value::Array(several) if *field == "length" && i + 1 == path.len() => return Some(Found::Plain(several.len().into())),
            Value::Array(several) => several.get(field.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    (!at.is_null()).then_some(Found::Data(at))
}

/// Has the numbers and the like [depth] levels into [value] as text, as a component has them.
fn texts(value: &mut Value, depth: usize) {
    match value {
        Value::Array(values) if depth > 0 => values.iter_mut().for_each(|value| texts(value, depth - 1)),
        Value::Object(values) if depth > 0 => values.values_mut().for_each(|value| texts(value, depth - 1)),
        Value::Null if depth == 0 => *value = "".into(),
        Value::Number(_) | Value::Bool(_) if depth == 0 => *value = shown(value).into(),
        _ => {}
    }
}

/// All the text in [entry], whatever fields it's in, in lower case.
fn text_in(entry: &Value) -> String {
    let (mut text, mut pending) = (String::new(), vec![entry]);
    while let Some(value) = pending.pop() {
        match value {
            Value::Array(values) => pending.extend(values),
            Value::Object(values) => pending.extend(values.values()),
            Value::String(_) | Value::Number(_) => {
                text.push_str(&shown(value).to_lowercase());
                text.push('\n');
            }
            Value::Null | Value::Bool(_) => {}
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::state::{State, Triggered};

    /// Each a value, or, if null, a source that hasn't given anything.
    fn data(data: Value) -> Data {
        let data = data.as_object().unwrap().clone();
        data.into_iter().map(|(name, value)| (name, if value.is_null() { Datum::Source(Fed::default()) } else { Datum::Value(value.into()) })).collect()
    }

    fn fed(gave: Value, running: bool, failed: Option<&str>) -> Datum {
        Datum::Source(Fed { gave: Some(gave.into()), running, failed: failed.map(String::from) })
    }

    fn state(body: Value, its: Value) -> State {
        State::of(Layout::new(body), data(its))
    }

    fn shows(body: Value, its: Value) -> String {
        state(body, its).shown().text()
    }

    /// What [state] shows as things are now.
    fn now(state: &State) -> String {
        state.redraw().unwrap().now.text()
    }

    fn text(text: &str) -> Value {
        json!({"type": "text", "text": text})
    }

    // COMP-10
    #[test]
    fn a_table_formats_only_its_numeric_columns() {
        let its = json!({"a":{"cols":["Rank", {"name":"Cost", "format":{"prefix":"$"}}], "n":1234}});
        let body = json!({"type":"table","columns":"$a.cols","rows":[["$a.n","$a.n"]]});
        assert!(shows(body, its).contains("1234 | $1,234"));
    }

    #[test]
    fn a_whole_reference_keeps_its_type_and_one_in_text_is_text() {
        let its = json!({"a": {"n": 3, "yes": true, "tags": ["x", 2], "none": null, "text": "$q and **$a**", "names": {"b": 1}}});
        let shown = |body: Value| serde_json::to_value(state(body, its.clone()).shown()).unwrap();
        assert_eq!(shown(json!({"type": "card", "title": "$a.n", "tags": "$a.tags", "body": "$a.nothing", "link": "$a.none", "fields": "$a.names", "check": {"done": "$a.yes"}})),
            json!({"type": "card", "title": "3", "tags": ["x", "2"], "fields": {"b": "1"}, "check": {"done": true}}));
        assert_eq!(shown(json!({"type": "grid", "columns": "$a.n", "children": []}))["columns"], 3);
        assert_eq!(shown(json!({"type": "badge", "text": "$a.n of ${a.tags.length}: $a.tags, $a.yes$a.nothing$a.none."}))["text"], "3 of 2: x, 2, true.");
        assert_eq!(shown(json!({"type": "badge", "text": "$a.text"}))["text"], "$q and **$a**", "data refers to nothing");
        assert_eq!(shown(json!({"type": "badge", "text": "$b $5"}))["text"], "$b $5");
    }

    // COMP-16
    #[test]
    fn a_charts_values_come_from_data_each_in_its_place() {
        let its = json!({"a": {"names": [2025, "x"], "cpu": [1, null], "one": 3, "none": null, "id": 7, "all": [{"name": 8, "values": [1, 2]}]}});
        let chart = |rest: Value| {
            let mut chart = json!({"type": "chart", "labels": ["a", "b"], "title": "$a.one of them"});
            chart.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            shows(json!({"type": "stack", "children": [chart]}), its.clone())
        };
        assert_eq!(chart(json!({"labels": "$a.names", "series": [{"name": "$a.id", "values": "$a.cpu"}]})), "3 of them\n7: latest 1, low 1, high 1");
        assert_eq!(chart(json!({"labels": ["$a.none", "$a.one"], "series": [{"name": "x$a.id", "values": ["$a.one", "$a.none"]}, "$a.none"]})), "3 of them\nx7: latest 3, low 3, high 3");
        assert_eq!(chart(json!({"series": "$a.all", "unit": "$a.id"})), "3 of them\n8: latest 27, low 17, high 27");
        assert!(chart(json!({"labels": [], "series": "$a.all"})).contains("can't be shown: the series \"8\" of a chart has 2 values"));
    }

    // COMP-10
    #[test]
    fn data_within_markdown_is_plain_and_all_of_it_is_markdown() {
        let body = json!({"type": "stack", "children": [{"type": "input", "id": "q", "value": "*q*"}, text("**$a** `$a`"), text("$a"), text("$q")]});
        let Component::Stack { children, .. } = state(body, json!({"a": "_a_"})).shown() else { panic!() };
        assert_eq!(children[1..].iter().map(Component::text).collect::<Vec<_>>(), [r"**\_a\_** `_a_`", "_a_", r"\*q\*"]);
    }

    fn jobs() -> Value {
        json!([{"title": "Engineer", "at": {"name": "Citadel"}, "done": true, "n": 7}, {"title": "Trader", "at": {"name": "DRW"}, "done": false, "n": 0}])
    }

    fn list(rest: Value) -> Value {
        let mut list = json!({"type": "list", "id": "l", "each": "jobs", "template": {"type": "badge", "text": "$item.title"}, "search": "$q", "empty": text("Nothing")});
        list.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
        json!({"type": "stack", "children": [{"type": "input", "id": "q"}, list, {"type": "badge", "text": "$l.count"}]})
    }

    // COMP-11, COMP-12
    #[test]
    fn a_template_is_drawn_for_each_entry_searched_for() {
        let state = state(list(json!({})), json!({"jobs": jobs()}));
        assert_eq!(state.shown().text(), "- Engineer\n- Trader\n2");
        for (search, expected) in [("CITADEL  engin", "- Engineer\n1"), ("7", "- Engineer\n1"), ("drw engineer", "- Nothing\n0"), (" ", "- Engineer\n- Trader\n2"), ("title", "- Nothing\n0")] {
            state.set(&[0], search.into());
            assert_eq!(now(&state), expected, "{search}");
        }
        assert_eq!(shows(list(json!({"template": {"type": "badge", "text": "$item.title", "when": "!$item.done"}})), json!({"jobs": jobs()})), "- Trader\n1");
        assert_eq!(shows(list(json!({"each": "jobs.nothing"})), json!({"jobs": {}})), "- Nothing\n0");
    }

    // COMP-11
    #[test]
    fn an_entry_that_makes_no_component_fails_in_its_place() {
        let its = json!({"jobs": [{"title": "A"}, {}, {"title": {"b": 1}}, 4, {"title": "C"}]});
        let shown = shows(list(json!({"template": {"type": "stack", "children": [{"type": "card", "title": "$item.title"}]}})), its);
        let lines: Vec<_> = shown.lines().collect();
        assert_eq!((lines[0], lines[4], lines[5]), ("- A", "- C", "5"), "{shown}");
        assert!(lines[1..4].iter().all(|line| line.starts_with("- This can't be shown: a card isn't valid")), "{shown}");
        assert!(shows(list(json!({})), json!({"jobs": "text"})).contains("jobs isn't a list"));
        assert!(shows(json!({"type": "stack", "children": [{"type": "card", "title": "$a.b"}, text("beside")]}), json!({"a": {}})).ends_with("missing field `title`\nbeside"));
    }

    // COMP-11
    #[test]
    fn templates_nest_with_the_inner_entry() {
        let body = json!({"type": "stack", "each": "a", "template": {"type": "card", "title": "$item.name", "children": [{"type": "list", "each": "item.of", "template": text("$item")}]}});
        assert_eq!(shows(body, json!({"a": [{"name": "A", "of": ["1", "2"]}, {"name": "B"}]})), "A\n- 1\n- 2\nB");
    }

    // COMP-12
    #[test]
    fn when_shows_what_holds() {
        let its = json!({"a": {"null": null, "no": false, "zero": 0, "blank": "", "empty": [], "yes": true, "one": 1, "text": "0", "list": [0], "object": {}}});
        for (when, expected) in [("nothing", false), ("null", false), ("no", false), ("zero", false), ("blank", false), ("empty", false),
                                 ("yes", true), ("one", true), ("text", true), ("list", true), ("object", true)] {
            let shows = |when: Value| shows(json!({"type": "stack", "children": [{"type": "badge", "text": "x", "when": when}]}), its.clone()) == "x";
            assert_eq!(shows(format!("$a.{when}").into()), expected, "{when}");
            assert_eq!(shows(format!("!$a.{when}").into()), !expected, "!{when}");
            assert!(shows(json!([format!("$a.{when}"), "$a.yes"])) && shows(json!(["$a.no", format!("$a.{when}")])) == expected);
        }
    }

    // COMP-12
    #[test]
    fn what_comes_and_goes_keeps_what_it_holds() {
        let state = state(json!({"type": "stack", "children": [{"type": "check", "id": "more", "done": false}, {"type": "input", "id": "q", "when": "$more"}, {"type": "badge", "text": "${q}!"}]}), json!({}));
        state.tick(&[0], true);
        now(&state);
        state.set(&[1], "typed".into());
        state.tick(&[0], false);
        assert_eq!(now(&state), "[ ] \ntyped!");
        state.tick(&[0], true);
        assert!(matches!(state.redraw().unwrap().now, Component::Stack { children, .. } if children.len() == 3));
        assert_eq!(state.text("q").as_deref(), Some("typed"));
    }

    // COMP-13
    #[test]
    fn a_select_keeps_its_pick_while_its_offered() {
        let body = json!({"type": "stack", "children": [{"type": "select", "id": "s", "options": "$a"}, {"type": "badge", "text": "$s"}]});
        let state = state(body, json!({"a": null}));
        assert_eq!((state.values().get("s"), now(&state)), (None, String::new()));
        for (options, picked, changed) in [(json!(["A", "B"]), "A", true), (json!(["0", "A"]), "A", false), (json!(["C", "D"]), "C", true)] {
            state.feed([("a".to_string(), fed(options, false, None))].into(), Some("a"));
            let redraw = state.redraw().unwrap();
            assert_eq!((state.text("s").as_deref(), redraw.changed), (Some(picked), if changed { vec!["s".to_string()] } else { vec![] }));
        }
        state.set(&[0], "D".into());
        assert!(now(&state).ends_with("\nD"));
    }

    // ART-9
    #[test]
    fn what_uses_a_source_shows_how_its_going() {
        let body = json!({"type": "stack", "children": [text("beside"), {"type": "card", "title": "$a.name", "children": [text("$a.name again")]}, {"type": "badge", "text": "x", "when": "!$a.name"}]});
        let state = state(body, json!({"a": null}));
        let framed = |at: usize| {
            let Component::Stack { children, .. } = state.redraw().unwrap().now else { panic!() };
            let Some(Component::Framed(framed)) = children.get(at) else { panic!("{:?}", children.get(at)) };
            framed.clone()
        };
        assert_eq!((*framed(1).component, *framed(2).component), (Component::Skeleton, Component::Skeleton));
        for (running, failed) in [(true, None), (false, Some("offline")), (false, None)] {
            state.feed([("a".to_string(), fed(json!({"name": "A"}), running, failed))].into(), None);
            let shown = framed(1);
            assert_eq!((shown.reloading, shown.errors.join("").contains("Couldn't load a: offline")), (running, failed.is_some()));
            assert!(matches!(*shown.component, Component::Card { children, .. } if children == [Component::Text { text: "A again".into() }]), "what's in it says it again");
        }
        assert_eq!(state.fill("$a"), "$a");
    }

    fn done(state: &State, title: &str) -> bool {
        now(state).lines().any(|line| line.starts_with("[x]") && line.ends_with(title))
    }

    // ART-10
    #[test]
    fn a_tick_goes_by_how_its_action_does_then_by_its_data() {
        let template = json!({"type": "check", "text": "$item.title", "done": "$item.done", "action": "jobs.mark"});
        let state = state(json!({"type": "stack", "each": "jobs", "template": template}), json!({"jobs": null}));
        let feed = |reloaded: Option<&str>| state.feed([("jobs".to_string(), fed(jobs(), false, None))].into(), reloaded);
        feed(Some("jobs"));
        now(&state);
        let Some(Triggered { given, ticked: Some(ticked), .. }) = state.tick(&[1], true) else { panic!() };
        assert_eq!(given["source"], json!({"type": "check", "done": true, "text": "Trader", "action": "jobs.mark"}));
        feed(Some("jobs"));
        assert!(done(&state, "Trader"), "a reload before it's done undid it");
        state.acted(ticked, Ok(()));
        feed(None);
        assert!(done(&state, "Trader"));
        feed(Some("jobs"));
        assert!(!done(&state, "Trader"), "the data says it isn't");

        let ticked = state.tick(&[1], true).unwrap().ticked.unwrap();
        state.acted(ticked, Err("offline".into()));
        assert!(!done(&state, "Trader") && now(&state).ends_with("[ ] Trader\nThat didn't work: offline"));
        let first = state.tick(&[1], true).unwrap().ticked.unwrap();
        now(&state);
        assert!(!now(&state).contains("offline"));
        let second = state.tick(&[1], false).unwrap().ticked.unwrap();
        state.acted(second, Err("later".into()));
        state.acted(first, Err("sooner".into()));
        assert!(!done(&state, "Trader") && now(&state).ends_with("later"));
    }

    // ART-9
    #[test]
    fn a_tick_without_an_action_stays_with_its_entry() {
        let state = state(json!({"type": "stack", "each": "a", "template": {"type": "check", "text": "$item", "done": false}}), json!({"a": ["A", "B", "B"]}));
        state.tick(&[2], true);
        state.feed(data(json!({"a": ["new", "B", "A", "B"]})), Some("a"));
        assert_eq!(now(&state), "[ ] new\n[ ] B\n[ ] A\n[x] B");
    }

    // ART-5, ART-6
    #[test]
    fn another_layout_keeps_whats_typed_but_not_whats_ticked() {
        let body = |value: &str| json!({"type": "stack", "children": [{"type": "input", "id": "a"}, {"type": "input", "id": "b", "value": value}, {"type": "check", "id": "c", "done": false}]});
        let state = state(body("one"), json!({}));
        for at in 0..2 {
            state.set(&[at], "typed".into());
        }
        state.tick(&[2], true);
        state.put(Layout::new(body("two")), Data::new());
        assert_eq!(state.values(), [("a", json!("typed")), ("b", json!("two")), ("c", json!(false))].map(|(id, value)| (id.to_string(), value)).into());
    }

    // ART-6
    #[test]
    fn answered_choices_stay_answered_with_the_question_as_written() {
        let state = state(json!({"type": "stack", "children": [{"type": "choices", "text": "Which $a?", "multiple": true, "options": ["A", "B"]}, {"type": "input", "id": "q"}]}), json!({"a": "b*"}));
        assert_eq!(state.choose(&[0], &["A".into(), "B".into()]).as_deref(), Some("Which b*? A, B"));
        state.set(&[1], "x".into());
        assert!(now(&state).contains("1. A (chosen)"));
    }

    // COMP-10
    #[test]
    fn data_can_be_components_whose_text_is_as_it_is() {
        let its = json!({"a": {"parts": [{"type": "badge", "text": "$q"}, {"type": "ref", "path": "/a", "snapshot": {"type": "text", "text": "x"}}], "part": {"type": "badge", "text": "one"}}});
        let shown = shows(json!({"type": "stack", "children": [{"type": "stack", "children": "$a.parts"}, "$a.part", "$a.nothing", {"type": "list", "items": ["$a.part.text", "$a.parts.length left"]}]}), its);
        assert_eq!(shown, "$q\nThis can't be shown: a ref can't be in data\none\n- one\n- 2 left");
    }

    // COMP-8
    #[test]
    fn a_value_that_starts_with_itself_is_blank() {
        assert_eq!(shows(json!({"type": "stack", "children": [{"type": "input", "id": "a", "value": "$b"}, {"type": "input", "id": "b", "value": "x$a"}, {"type": "badge", "text": "$b"}]}), json!({})).lines().last(), Some("x"));
    }
}
