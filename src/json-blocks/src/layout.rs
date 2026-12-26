//! A component whose JSON refers to data beside it, and to what its interactive components hold: any value can
//! be, or have in it, $<name> or ${<name>}, with a dotted path into it; "each", "template", "search" and
//! "empty" show a list in the data; "when" shows a component only while something holds. This is the
//! writing, and what's wrong with it; board.rs shows it with its data.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::component::Component;
use crate::rules::{Rules, assembled};
use crate::tree::{MAX_LEVELS, TOO_DEEP, stateful};

/// What only a layout's components have.
pub(crate) const ITS_OWN: [&str; 5] = ["each", "template", "search", "empty", "when"];
/// A template's entry.
pub(crate) const ITEM: &str = "item";

/// A layout, as it's kept: one nested component's JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    body: Value,
    /// Its components with an id, by it.
    ids: BTreeMap<String, Declared>,
}

#[derive(Clone, Debug, PartialEq)]
struct Declared {
    /// Its JSON pointer in the body.
    at: String,
    names: Names,
}

/// What a name refers to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Names {
    /// Data, or an entry of it, which a path leads into.
    Data,
    /// What an interactive component holds: a list, if [several].
    Held { several: bool },
    /// A container that shows entries, whose "count" it has.
    Entries,
}

/// The names a layout's values can refer to.
pub(crate) type Known = BTreeMap<String, Names>;

#[derive(Debug, PartialEq)]
pub(crate) struct Reference<'t> {
    pub name: &'t str,
    pub path: Vec<&'t str>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Piece<'t> {
    Text(&'t str),
    Reference(Reference<'t>),
    /// What reads as a reference, "$" and all, but to nothing known.
    Unknown(&'t str),
}

/// [text] taken apart at its references to what's [known].
pub(crate) fn pieces<'t>(text: &'t str, known: &Known) -> Vec<Piece<'t>> {
    let mut pieces = Vec::new();
    let (mut from, mut look) = (0, 0);
    while let Some(at) = text[look..].find('$').map(|at| look + at) {
        let after = &text[at + 1..];
        let (piece, length) = match (refers(after, known), unknown(after)) {
            (Some((reference, length)), _) => (Piece::Reference(reference), length),
            (None, Some(length)) => (Piece::Unknown(&text[at..at + 1 + length]), length),
            (None, None) => {
                look = at + 1;
                continue;
            }
        };
        if from < at {
            pieces.push(Piece::Text(&text[from..at]));
        }
        pieces.push(piece);
        from = at + 1 + length;
        look = from;
    }
    if from < text.len() {
        pieces.push(Piece::Text(&text[from..]));
    }
    pieces
}

/// The reference [text] is, if that's all it is.
pub(crate) fn whole<'t>(text: &'t str, known: &Known) -> Option<Reference<'t>> {
    match <[Piece; 1]>::try_from(pieces(text, known)) {
        Ok([Piece::Reference(reference)]) => Some(reference),
        _ => None,
    }
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The reference that follows a "$" at the start of [after], and its length: to the longest name there.
fn refers<'t>(after: &'t str, known: &Known) -> Option<(Reference<'t>, usize)> {
    let braced = after.strip_prefix('{').and_then(|inner| inner.split_once('}')).map(|(inner, _)| inner);
    let found = known.iter().filter(|(name, _)| !name.is_empty()).filter_map(|(name, names)| {
        if let Some(inner) = braced {
            let rest = inner.strip_prefix(name.as_str())?;
            let path = if rest.is_empty() { Vec::new() } else { rest.strip_prefix('.')?.split('.').collect() };
            return leads(*names, &path).then_some((Reference { name: &inner[..name.len()], path }, inner.len() + 2));
        }
        let rest = after.strip_prefix(name.as_str())?;
        if rest.starts_with(in_word) {
            return None;
        }
        let mut path = Vec::new();
        let mut left = rest;
        while let Some(next) = left.strip_prefix('.') {
            let field = &next[..next.find(|c| !in_word(c)).unwrap_or(next.len())];
            path.push(field);
            if field.is_empty() || !leads(*names, &path) {
                path.pop();
                break;
            }
            left = &next[field.len()..];
        }
        leads(*names, &path).then(|| (Reference { name: &after[..name.len()], path }, after.len() - left.len()))
    });
    found.max_by_key(|(reference, _)| reference.name.len())
}

/// Whether [path] can lead into what [names].
fn leads(names: Names, path: &[&str]) -> bool {
    match names {
        Names::Data => true,
        Names::Held { several } => path.is_empty() || several && path == ["length"],
        Names::Entries => path == ["count"],
    }
}

/// The length of what follows a "$" at the start of [after], if it's written as data's name is.
fn unknown(after: &str) -> Option<usize> {
    let (text, braces) = match after.strip_prefix('{') {
        Some(inner) => (inner.split_once('}')?.0, 2),
        None => (&after[..after.find(|c| !in_word(c)).unwrap_or(after.len())], 0),
    };
    let name = if braces > 0 { text.split('.').next()? } else { text };
    is_name(name).then_some(text.len() + braces)
}

/// Whether data can have the [name], as it's written.
pub(crate) fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase()) && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The reference "each" makes, whether it's a path, as it should be, or a reference already.
pub(crate) fn each_path(each: &str) -> String {
    if each.starts_with('$') { each.into() } else { format!("${{{each}}}") }
}

/// The field [kind]'s children are in, if it has any.
pub(crate) fn children_of(kind: &str) -> Option<&'static str> {
    match kind {
        "stack" | "grid" | "card" => Some("children"),
        "list" => Some("items"),
        _ => None,
    }
}

impl Layout {
    /// The layout kept as [body].
    pub fn new(body: Value) -> Layout {
        let mut ids = BTreeMap::new();
        let mut pending = vec![(String::new(), &body)];
        while let Some((at, node)) = pending.pop() {
            for field in ["children", "items"] {
                pending.extend(node[field].as_array().into_iter().flatten().enumerate().map(|(i, child)| (format!("{at}/{field}/{i}"), child)));
            }
            pending.extend(node.get("empty").map(|empty| (format!("{at}/empty"), empty)));
            if let Some(id) = node["id"].as_str().filter(|_| stateful(node)) {
                let names = if node.get("each").is_some() { Names::Entries } else { Names::Held { several: node["multiple"] == true } };
                ids.insert(id.to_string(), Declared { at, names });
            }
        }
        Layout { body, ids }
    }

    /// The layout [written], the "[field]" of something, one component or a flat list (see assemble), by
    /// [rules], beside data of these [names]: else what's wrong with it.
    pub(crate) fn read(written: Value, field: &str, names: &BTreeSet<&str>, rules: &Rules) -> Result<Layout, String> {
        // Only a stub's shape: what it refers to may be anywhere.
        let body = assembled(written, field, rules, |stub| Checker { known: None, rules }.component(&stub, false, 1))?;
        let layout = Layout::new(body);
        let known = layout.known(names.iter().copied());
        Checker { known: Some(&known), rules }.component(&layout.body, false, 1)?;
        // It can be read back.
        serde_json::from_str::<Value>(&layout.body.to_string()).map_err(|_| TOO_DEEP)?;
        Ok(layout)
    }

    pub fn body(&self) -> &Value {
        &self.body
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = &str> {
        self.ids.keys().map(String::as_str)
    }

    /// Whether the component [id] holds a value.
    pub(crate) fn is_interactive(&self, id: &str) -> bool {
        self.ids.get(id).is_some_and(|declared| declared.names != Names::Entries)
    }

    pub(crate) fn interactive(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.ids.iter().filter(|(_, declared)| declared.names != Names::Entries).map(|(id, declared)| (id.as_str(), self.body.pointer(&declared.at).expect("a component's place")))
    }

    /// The component [id], and where it is.
    pub(crate) fn at(&self, id: &str) -> Option<(&Value, &str)> {
        let at = &self.ids.get(id)?.at;
        Some((self.body.pointer(at)?, at))
    }

    /// What can be referred to outside a template, with data of these [names].
    pub(crate) fn known<'n>(&self, names: impl Iterator<Item = &'n str>) -> Known {
        let data = names.map(|name| (name.to_string(), Names::Data));
        data.chain(self.ids.iter().map(|(id, declared)| (id.clone(), declared.names))).collect()
    }

    /// The data of these [names] that what the component [id] offers or starts with comes from.
    pub(crate) fn comes_from<'n>(&self, id: &str, names: &BTreeSet<&'n str>) -> BTreeSet<&'n str> {
        let known = self.known(names.iter().copied());
        let (mut from, mut seen, mut pending) = (BTreeSet::new(), BTreeSet::new(), vec![id.to_string()]);
        while let Some(id) = pending.pop() {
            let Some((node, _)) = self.at(&id).filter(|_| seen.insert(id)) else { continue };
            let each = node["each"].as_str().map(|each| each_path(each).into());
            let values = ["options", "value", "done"].into_iter().filter_map(|field| node.get(field)).chain(node["check"].get("done")).chain(&each);
            for text in values.flat_map(|value| value.as_array().map_or(std::slice::from_ref(value), Vec::as_slice)).filter_map(Value::as_str) {
                for piece in pieces(text, &known) {
                    let Piece::Reference(Reference { name, .. }) = piece else { continue };
                    match names.get(name) {
                        Some(name) => { from.insert(*name); }
                        None => pending.push(name.to_string()),
                    }
                }
            }
        }
        from
    }
}

struct Checker<'a> {
    /// None: anything may be.
    known: Option<&'a Known>,
    rules: &'a Rules,
}

impl Checker<'_> {
    /// Whether [node], at this [level], makes a component, whatever its data comes to be; [in_template]: of an entry.
    fn component(&self, node: &Value, in_template: bool, level: usize) -> Result<(), String> {
        if level > MAX_LEVELS {
            return Err(TOO_DEEP.into());
        }
        let object = node.as_object().ok_or_else(|| format!("{node} isn't a component"))?;
        let kind = object.get("type").and_then(Value::as_str).ok_or("a component has no \"type\"")?;
        if ["ref", "skeleton"].contains(&kind) {
            return Err(format!("a {kind} can't be here: write the component itself"));
        }
        if in_template && object.contains_key("id") {
            return Err(format!("a {kind} in a template has an \"id\", but it's drawn for each entry"));
        }
        self.own(object, kind, in_template)?;
        let mut own = object.clone();
        for field in ITS_OWN {
            own.remove(field);
        }
        let holds = children_of(kind);
        if let Some(each) = object.get("each") {
            let holds = holds.filter(|_| kind != "card").ok_or_else(|| format!("a {kind} can't have \"each\": only a stack, a grid or a list"))?;
            let template = object.get("template").ok_or_else(|| format!("a {kind} with \"each\" needs a \"template\""))?;
            if own.insert(holds.into(), json!([])).is_some() {
                return Err(format!("a {kind} has either \"each\" or {holds:?}"));
            }
            own.remove("id");
            self.list(each, in_template)?;
            self.component(template, true, level + 1)?;
            if let Some(empty) = object.get("empty") {
                self.component(empty, in_template, level + 1)?;
            }
        } else if let Some(field) = ["template", "search", "empty"].into_iter().find(|field| object.contains_key(*field)) {
            return Err(format!("a {kind} has {field:?} without \"each\""));
        }
        if let Some(children) = holds.and_then(|holds| own.get_mut(holds)).and_then(Value::as_array_mut) {
            for child in children.drain(..) {
                if !child.is_string() {
                    self.component(&child, in_template, level + 1)?;
                } else if kind != "list" && self.reference(&child, in_template).is_none() {
                    return Err(format!("{child} isn't a component"));
                }
            }
        }
        let component: Component = serde_json::from_value(self.stand_in(&own, in_template).into()).map_err(|e| format!("a {kind} isn't valid: {e}"))?;
        component.validate_but_actions()?;
        component.validate_ids()?;
        let action = own.get("action").or_else(|| own.get("check")?.get("action"));
        match action.filter(|action| self.reference(action, in_template).is_none()).and_then(Value::as_str) {
            Some(action) => (self.rules.actions)().check(action),
            None => Ok(()),
        }
    }

    /// Whether what [object], a [kind], refers to is known, its children and template aside.
    fn own(&self, object: &Map<String, Value>, kind: &str, in_template: bool) -> Result<(), String> {
        for (key, value) in object {
            if ["each", "template", "empty"].contains(&key.as_str()) {
                continue;
            }
            let mut pending = vec![value];
            while let Some(value) = pending.pop() {
                match value {
                    Value::String(text) => self.refers(text, in_template)?,
                    Value::Array(values) => pending.extend(values.iter().filter(|value| children_of(kind) != Some(key) || value.is_string())),
                    Value::Object(values) => pending.extend(values.values()),
                    _ => {}
                }
            }
        }
        if let Some(id) = object.get("id") && id.as_str().is_none_or(|id| id.is_empty() || id.contains('$')) {
            return Err(format!("{id} isn't an \"id\""));
        }
        if let Some(search) = object.get("search") && self.reference(search, in_template).is_none() {
            return Err(format!("\"search\" is {search}, not a reference: \"$<id>\""));
        }
        let holds = |when: &Value| when.as_str().is_some_and(|when| self.reference(&when.strip_prefix('!').unwrap_or(when).into(), in_template).is_some());
        match object.get("when") {
            None => Ok(()),
            Some(Value::Array(any)) if !any.is_empty() && any.iter().all(holds) => Ok(()),
            Some(when) if holds(when) => Ok(()),
            Some(when) => Err(format!("\"when\" is {when}, not \"$<reference>\", \"!$<reference>\" or a list of them")),
        }
    }

    fn list(&self, each: &Value, in_template: bool) -> Result<(), String> {
        let path = each.as_str().ok_or_else(|| format!("\"each\" is {each}, not the path to a list in the data"))?;
        let Some(known) = self.known(in_template) else { return Ok(()) };
        match whole(&each_path(path), &known) {
            Some(Reference { name, .. }) if known[name] == Names::Data => Ok(()),
            _ => Err(format!("\"each\" is {path:?}, which there's no data for")),
        }
    }

    fn known(&self, in_template: bool) -> Option<Known> {
        let mut known = self.known?.clone();
        if in_template {
            known.insert(ITEM.into(), Names::Data);
        }
        Some(known)
    }

    fn refers(&self, text: &str, in_template: bool) -> Result<(), String> {
        if !text.contains('$') {
            return Ok(());
        }
        let Some(known) = self.known(in_template) else { return Ok(()) };
        match pieces(text, &known).into_iter().find_map(|piece| if let Piece::Unknown(what) = piece { Some(what) } else { None }) {
            Some(what) => Err(format!("{what} refers to nothing: there's no data and no \"id\" of that name")),
            None => Ok(()),
        }
    }

    /// The reference [value] is, if it's exactly one, as it's written.
    fn reference<'t>(&self, value: &'t Value, in_template: bool) -> Option<&'t str> {
        let text = value.as_str()?;
        match self.known(in_template) {
            Some(known) => whole(text, &known).map(|_| text),
            None => text.starts_with('$').then_some(text),
        }
    }

    /// [own], a component's fields, with something that fits in place of each reference, so the rest can be checked.
    fn stand_in(&self, own: &Map<String, Value>, in_template: bool) -> Map<String, Value> {
        let refers = |value: &Value| self.reference(value, in_template).is_some();
        if own.get("type").is_some_and(|kind| kind == "chart") {
            return self.chart_stand_in(own, in_template);
        }
        let stand_in_format = |object: &mut Value| {
            if let Some(format) = object.get_mut("format") {
                if refers(format) { *format = json!({}); }
                if let Some(options) = format.as_object_mut() {
                    options.retain(|key, value| !matches!(key.as_str(), "decimals" | "signed" | "compact") || !refers(value));
                }
            }
        };
        let has_reference = |field: &str| own.get(field).is_some_and(|value| refers(value) || value.as_array().is_some_and(|values| values.iter().any(refers)));
        own.iter().filter_map(|(key, value)| {
            let is_table = own.get("type").is_some_and(|kind| kind == "table");
            let fits = match (key.as_str(), value) {
                ("check", Value::Object(check)) => self.stand_in(check, in_template).into(),
                ("value", _) if refers(value) || has_reference("options") => return None,
                ("rows", _) if has_reference("columns") => json!([]),
                ("columns", Value::Array(columns)) if is_table => columns.iter().cloned().map(|mut column| {
                    stand_in_format(&mut column);
                    if column.get("flash").is_some_and(refers) { column["flash"] = false.into(); }
                    column
                }).collect(),
                ("rows", Value::Array(rows)) if is_table => rows.iter().filter(|row| !refers(row)).cloned().map(|mut row| {
                    for (i, cell) in row.as_array_mut().into_iter().flatten().enumerate() {
                        if own.get("columns").and_then(|cols| cols.get(i)).and_then(|col| col.get("format")).is_some() {
                            if refers(cell) { *cell = Value::Null; }
                            if cell.get("value").is_some_and(refers) { cell["value"] = Value::Null; }
                            stand_in_format(cell);
                        }
                    }
                    row
                }).collect(),
                _ if !refers(value) => value.clone(),
                ("done", _) => false.into(),
                ("check", _) => json!({"done": false}),
                ("text" | "title" | "label" | "src" | "action", _) => "x".into(),
                ("options", _) => json!(["x"]),
                ("columns", _) if is_table => json!([]),
                ("rows" | "children" | "items", _) => json!([]),
                ("fields", _) => json!({}),
                _ => return None,
            };
            Some((key.clone(), fits))
        }).collect()
    }

    /// As stand_in, of a chart: as many labels and values as those written out, if any are.
    fn chart_stand_in(&self, own: &Map<String, Value>, in_template: bool) -> Map<String, Value> {
        let refers = |value: &Value| self.reference(value, in_template).is_some();
        let written = |field: Option<&Value>| field.and_then(Value::as_array).map(Vec::len);
        let several = own.get("series").and_then(Value::as_array);
        let count = written(own.get("labels")).or_else(|| several?.iter().find_map(|one| written(one.get("values")))).unwrap_or_default();
        let fits_any = || json!({"name": "x", "values": vec![Value::Null; count]});
        own.iter().filter_map(|(key, value)| Some((key.clone(), match (key.as_str(), value) {
            ("kind", value) if refers(value) => return None,
            ("labels", value) if refers(value) => vec!["x"; count].into(),
            ("series", value) if refers(value) => json!([fits_any()]),
            ("series", Value::Array(series)) => series.iter().map(|one| {
                let mut one = if refers(one) { fits_any() } else { one.clone() };
                match one.get_mut("values") {
                    Some(values) if refers(values) => *values = vec![Value::Null; count].into(),
                    Some(Value::Array(values)) => values.iter_mut().filter(|value| refers(value)).for_each(|value| *value = Value::Null),
                    _ => {}
                }
                one
            }).collect(),
            _ => value.clone(),
        }))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::rules;

    fn read(body: Value) -> Result<Layout, String> {
        Layout::read(body, "body", &["jobs", "board"].into(), &rules())
    }

    // COMP-10
    #[test]
    fn references_are_told_from_other_text() {
        let known: Known = [("a", Names::Data), ("a_b", Names::Data), ("q", Names::Held { several: false }), ("my-id", Names::Held { several: true }), ("list", Names::Entries)]
            .into_iter().map(|(name, names)| (name.to_string(), names)).collect();
        for (text, expected) in [
            ("$a", "<a>"), ("${a}b", "<a>b"), ("$a.b.c.", "<a.b.c>."), ("${a.b c.d}!", "<a.b c.d>!"), ("$a_b", "<a_b>"), ("$a-b", "<a>-b"), ("$a.0.x", "<a.0.x>"),
            ("$q.length", "<q>.length"), ("$my-id.length", "<my-id.length>"), ("$my-id", "<my-id>"), ("$list.count of", "<list.count> of"),
            ("$5 $ $$a $HOME ${A} $Ab", "$5 $ $<a> $HOME ${A} $Ab"), ("$x ${y.z} $list", "?$x? ?${y.z}? ?$list?"), ("$ab", "?$ab?"), ("${a", "${a"), ("é$a", "é<a>"),
        ] {
            let read = pieces(text, &known).into_iter().map(|piece| match piece {
                Piece::Text(text) => text.to_string(),
                Piece::Reference(Reference { name, path }) => format!("<{}>", std::iter::once(name).chain(path).collect::<Vec<_>>().join(".")),
                Piece::Unknown(what) => format!("?{what}?"),
            }).collect::<String>();
            assert_eq!(read, expected, "{text}");
        }
    }

    // ART-7, COMP-10, COMP-11, COMP-12, COMP-13
    #[test]
    fn a_layout_is_checked_whatever_its_data_comes_to_be() {
        let card = json!({"type": "card", "title": "$item.title", "tags": "$item.tags", "check": {"done": "$item.done", "action": "jobs.mark"}});
        for body in [
            json!({"type": "stack", "children": [{"type": "input", "id": "q"}, {"type": "grid", "columns": "$board.columns", "id": "l", "each": "jobs", "template": card,
                "search": "$q", "empty": {"type": "text", "text": "None of $jobs.length"}}, {"type": "badge", "text": "$l.count", "tone": "$board.tone", "when": "!$l.count"}]}),
            json!({"type": "list", "each": "board.names", "template": {"type": "stack", "each": "item.tags", "template": {"type": "text", "text": "$item"}}}),
            json!({"type": "list", "items": ["$board.a", "x $board.b", {"type": "text", "text": "x", "when": ["$jobs", "!$board.a"]}]}),
            json!({"type": "select", "options": "$board.options", "value": "A"}), json!({"type": "select", "options": ["A", "B"], "value": "$board.option"}),
            json!({"type":"table","columns":[{"name":"Price","format":{"decimals":"$board.d"},"flash":"$board.live"}],
                "rows":[["$board.price"], [{"value":"$board.n","format":"$board.format"}]]}),
            json!({"type": "table", "columns": "$board.columns", "rows": [["1"]]}), json!({"type": "table", "columns": ["A", "B"], "rows": ["$board.row", ["$board.a", "2"]]}),
            json!({"type": "chart", "kind": "$board.kind", "title": "$board.a", "labels": "$board.labels", "series": [{"name": "$board.a", "values": [1, 2]}, {"name": "B", "values": "$board.b"}]}),
            json!({"type": "chart", "labels": ["$board.a", "b"], "series": ["$board.one", {"name": "B", "values": ["$board.b", null]}]}), json!({"type": "chart", "labels": ["a"], "series": "$board.all"}),
            json!({"type": "fields", "fields": "$board"}), json!({"type": "stack", "children": "$board.parts"}), json!({"type": "text", "text": "It's $5, in $HOME"}),
            json!([{"children": [{"id": "l", "type": "list", "each": "jobs", "template": {"type": "text", "text": "$item"}}, {"id": "c", "type": "check"}, {"id": "t", "type": "text", "text": "$l.count"}]},
                {"id": "c", "done": "$board.done"}]),
        ] {
            assert_eq!(read(body.clone()).map(|_| ()), Ok(()), "{body}");
        }
        let list = |rest: Value| {
            let mut list = json!({"type": "list", "each": "jobs", "template": {"type": "text", "text": "$item"}});
            list.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            list
        };
        for (body, why) in [
            (json!({"type": "text", "text": "$nobody"}), "$nobody refers to nothing"), (json!({"type": "text", "text": "In ${nobody.name}"}), "refers to nothing"),
            (json!({"type": "text", "text": "$item"}), "$item refers to nothing"), (list(json!({"each": "nobody"})), "no data for"), (list(json!({"each": "item"})), "no data for"),
            (list(json!({"template": {"type": "text", "text": "$nobody"}})), "refers to nothing"), (list(json!({"empty": {"type": "text", "text": "$item"}})), "refers to nothing"),
            (list(json!({"template": {"type": "input", "id": "q"}})), "in a template has an \"id\""), (list(json!({"items": ["a"]})), "either \"each\" or"),
            (list(json!({"template": {"type": "ref", "path": "/a.json"}})), "a ref can't be here"), (list(json!({"template": "x"})), "isn't a component"),
            (list(json!({"template": {"type": "text"}})), "missing field `text`"), (list(json!({"template": {"type": "button", "label": "$item", "action": "jobs.sweep"}})), "isn't registered"),
            (list(json!({"search": "word"})), "\"search\" is"), (list(json!({"when": "jobs"})), "\"when\" is"), (list(json!({"when": []})), "\"when\" is"), (list(json!({"when": "$nobody"})), "refers to nothing"),
            (json!({"type": "list", "each": "jobs"}), "needs a \"template\""), (json!({"type": "list", "items": [], "search": "$jobs"}), "without \"each\""),
            (json!({"type": "card", "title": "A", "each": "jobs", "template": {"type": "text", "text": "x"}}), "a card can't have \"each\""),
            (json!({"type": "stack", "children": ["text"]}), "isn't a component"), (json!({"type": "stack", "id": "s", "children": []}), "unknown field `id`"),
            (json!({"type": "select", "options": []}), "no options"), (json!({"type": "select", "options": ["A"], "value": "B"}), "isn't one of its options"),
            (json!({"type": "chart", "labels": "$board.labels", "series": []}), "no series"), (json!({"type": "chart", "kind": "pie", "labels": "$board.labels", "series": "$board.all"}), "unknown variant `pie`"),
            (json!({"type": "chart", "labels": ["a"], "series": [{"name": "A", "values": [1, "$board.a"]}]}), "2 values, but there are 1"),
            (json!({"type": "chart", "labels": "$board.labels", "series": [{"name": "A", "values": [1]}, {"name": "B", "values": [1, 2]}]}), "2 values"), (json!({"type": "chart", "labels": [], "series": "$nobody"}), "refers to nothing"),
            (json!({"type": "check", "done": "yes $board.a"}), "expected a boolean"), (json!({"type": "badge", "text": "x", "tone": "loud"}), "unknown variant `loud`"),
        ] {
            let refused = read(body.clone()).expect_err(&body.to_string());
            assert!(refused.contains(why), "{body}: {refused}");
        }
    }

    #[test]
    fn a_template_cant_nest_too_deep() {
        let nested = (0..MAX_LEVELS).fold(json!({"type": "text", "text": "x"}), |inner, _| json!({"type": "list", "each": "jobs", "template": inner}));
        assert_eq!(read(nested).unwrap_err(), TOO_DEEP);
    }

    // ART-7
    #[test]
    fn what_a_select_offers_is_traced_to_its_data() {
        let layout = read(json!({"type": "stack", "children": [{"type": "select", "id": "a", "options": "$board.a"}, {"type": "select", "id": "b", "options": ["$a", "B"]},
            {"type": "input", "id": "c", "placeholder": "$jobs.length"}]})).unwrap();
        let from = |id: &str| layout.comes_from(id, &["jobs", "board"].into()).into_iter().collect::<Vec<_>>();
        assert_eq!((from("a"), from("b"), from("c")), (vec!["board"], vec!["board"], vec![]));
    }
}
