//! Components still being written: a JSON prefix closed at its last usable value, and what can be shown of
//! the components in it.

use serde_json::{Map, Value};

use crate::component::Component;
use crate::rules::Rules;
use crate::tree::{Node, Tree};

/// A JSON object cut short (see close).
pub struct Closed {
    pub object: Value,
    /// Whether the last entry of a flat list of components is cut short.
    pub unfinished: bool,
}

/// Closes [text], the start of a JSON object with components in its [holder], at its last usable value,
/// leaving depth checks to the same deserializer that reads the whole object.
pub fn close(text: &str, holder: &str) -> Option<Closed> {
    #[derive(Clone, Copy, PartialEq)]
    enum Position { Object, Component, Children, Data }

    struct Frame {
        position: Position,
        close: char,
        before: usize,
        atomic: bool,
    }

    let mut stack = Vec::new();
    let mut input = text.strip_prefix('{')?;
    stack.push(Frame { position: Position::Object, close: '}', before: 0, atomic: false });
    let mut end = 1;
    let mut quote = false;
    let mut key = true;
    let mut field: Option<String> = None;
    while let Some(parent) = stack.last_mut() {
        input = input.trim_start();
        let Some(&token) = input.as_bytes().first() else { break };
        // Cut short, these would name something else.
        let whole = parent.position == Position::Component && matches!(field.as_deref(), Some("type" | "id"));
        match token {
            b'{' | b'[' => {
                key = token == b'{';
                let position = match (parent.position, field.as_deref(), token) {
                    (Position::Object, Some(name), b'{') if name == holder => Position::Component,
                    (Position::Object, Some(name), b'[') if name == holder => Position::Children,
                    (Position::Children, _, b'{') => Position::Component,
                    (Position::Component, Some("children" | "items"), b'[') => Position::Children,
                    _ => Position::Data,
                };
                stack.push(Frame { position, close: if key { '}' } else { ']' }, before: end, atomic: false });
            }
            b'}' | b']' => {
                if parent.close != char::from(token) { return None; }
                stack.pop();
                key = false;
            }
            b',' => {
                key = parent.close == '}';
                input = &input[1..];
                continue;
            }
            b':' => {
                key = false;
                input = &input[1..];
                continue;
            }
            _ => {
                let mut stream = serde_json::Deserializer::from_str(input).into_iter::<Value>();
                match stream.next()? {
                    Ok(value) => {
                        input = &input[stream.byte_offset()..];
                        if key {
                            let Value::String(name) = value else { return None };
                            field = Some(name);
                            continue;
                        }
                        if whole && field.as_deref() == Some("type") {
                            parent.atomic = value.as_str().is_some_and(atomic);
                        }
                        end = text.len() - input.len();
                        field = None;
                        continue;
                    }
                    Err(error) if !key && !whole && token == b'"' && error.is_eof() => {
                        // At most a surrogate pair (two unicode escapes) can be pending.
                        let start = text.len() - input.len();
                        for _ in 0..3 {
                            if serde_json::from_str::<String>(&format!("{input}\"")).is_ok() {
                                end = start + input.len();
                                quote = true;
                                break;
                            }
                            input = input.rsplit_once('\\')?.0;
                        }
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
        field = None;
        input = &input[1..];
        end = text.len() - input.len();
    }
    if let Some(index) = stack.iter().position(|frame| frame.atomic) {
        end = stack[index].before;
        stack.truncate(index);
        quote = false;
    }
    let mut json = text[..end].to_owned();
    if quote { json.push('"'); }
    json.extend(stack.iter().rev().map(|frame| frame.close));
    let unfinished = stack.len() > 2 && stack[1].close == ']';
    Some(Closed { object: serde_json::from_str(&json).ok()?, unfinished })
}

/// Whether a component of type [kind] shows only once it's whole.
pub(crate) fn atomic(kind: &str) -> bool {
    matches!(kind, "image" | "choices" | "select" | "chart" | "ref")
}

/// What can be shown so far of [components], one or a flat list of them (see assemble), from an
/// object closed with [unfinished].
pub fn draft(components: Value, unfinished: bool, rules: &Rules) -> Option<Component> {
    let mut tree = Tree::new(components, "", unfinished).ok()?;
    for node in &mut tree.nodes {
        if (rules.resolve)(&mut node.value, rules).is_err() { node.value = Value::Null; }
    }
    let component: Component = serde_json::from_value(tree.build(readable)?).ok()?;
    component.validate_but_actions().ok()?;
    Some(component)
}

/// [value], the component of [node] with its children, as a draft shows it: if there's enough of it to
/// show, or as a skeleton if it's a stub waiting for its fill.
fn readable(node: &Node, mut value: Value) -> Option<Value> {
    // Written as pairs where a strict output schema has no maps.
    if let Some(Value::Array(fields)) = value.get("fields") {
        value["fields"] = Value::Object(fields.iter().filter_map(|pair| {
            Some((pair["name"].as_str()?.to_owned(), pair.get("value")?.clone()))
        }).collect());
    }
    if let Some(children) = value.get_mut("children").and_then(Value::as_array_mut) {
        children.retain(|child| !child.is_string());
    }
    let empty = |field: &str| value.get(field).and_then(Value::as_array).is_none_or(Vec::is_empty);
    let bare = match value["type"].as_str() {
        Some("list") => empty("items"),
        Some("grid" | "stack") => empty("children"),
        _ => false,
    };
    // An input or a labelled button is whole enough to show as it's declared.
    let whole = matches!(value["type"].as_str(), Some("input" | "button"));
    let waiting = node.is_stub() && !node.filled && !whole && empty("children");
    if !waiting && !bare && (value.is_string() || prepare_component(&mut value)) {
        return Some(value);
    }
    node.is_stub().then(|| serde_json::json!({"type": "skeleton"}))
}

fn prepare_component(value: &mut Value) -> bool {
    let Some(object) = value.as_object_mut() else { return false };
    let labelled = |key: &str| object.get(key).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    match object.get("type").and_then(Value::as_str) {
        Some("text" | "badge" | "check") if !labelled("text") => return false,
        Some("button") if !labelled("label") => return false,
        Some("check") => {
            object.entry("done").or_insert(false.into());
            without_action(object);
        }
        Some("card") if !labelled("title") => return false,
        Some("input") => without_action(object),
        Some("button") => {
            without_action(object);
            object.insert("action".into(), "".into());
        }
        Some("stack" | "grid" | "card") => {
            if let Some(check) = object.get_mut("check").and_then(Value::as_object_mut) {
                without_action(check);
            }
            if object.get("check").is_some_and(|c| !c["done"].is_boolean()) { object.remove("check"); }
            if !matches!(object.get("direction").and_then(Value::as_str), Some("horizontal" | "vertical")) {
                object.remove("direction");
            }
        }
        Some("table") => {
            let Some(columns) = object.get("columns").and_then(Value::as_array) else { return false };
            let padding: Vec<_> = columns.iter().map(|col| if col.get("format").is_some() { Value::Null } else { Value::from("") }).collect();
            let width = padding.len();
            if width == 0 { return false; }
            let rows = object.entry("rows").or_insert(Value::Array(Vec::new()));
            if let Some(last) = rows.as_array_mut().and_then(|r| r.last_mut()).and_then(Value::as_array_mut) {
                last.truncate(width);
                last.extend(padding.into_iter().skip(last.len()));
            }
        }
        Some("fields") => return object.get("fields").and_then(Value::as_object).is_some_and(|f| !f.is_empty()),
        Some("text" | "badge" | "image" | "choices" | "select" | "chart" | "list" | "ref") => {}
        _ => return false,
    }
    if object.get("tone").is_some_and(|tone| !matches!(tone.as_str(), Some("neutral" | "good" | "warn" | "bad"))) {
        object.remove("tone");
    }
    true
}

/// Takes out what [component], still being written, would trigger.
fn without_action(component: &mut Map<String, Value>) {
    component.remove("action");
    component.remove("inputs");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    fn preview(text: &str) -> Option<Component> {
        let mut closed = close(text, "reply")?;
        draft(closed.object["reply"].take(), closed.unfinished, &testing::rules())
    }

    #[test]
    fn draft_keeps_fields_written_as_pairs_before_an_incomplete_pair() {
        let Some(Component::Fields { fields }) = preview(r#"{"reply":{"type":"fields","fields":[{"name":"A","value":"B"},{"name":"C"#) else { panic!() };
        assert_eq!(fields["A"], "B");
    }


    #[test]
    fn a_type_field_is_data_even_when_it_names_an_atomic_component() {
        for kind in ["image", "choices", "select", "chart", "ref"] {
            let start = r#"{"reply":{"type":"fields","fields":{"name":"photo","type":""#;
            for suffix in ["", "\",\"note\":\"growing"] {
                let Some(Component::Fields { fields }) = preview(&format!("{start}{kind}{suffix}")) else { panic!("{kind}") };
                assert_eq!(fields["name"], "photo");
                assert_eq!(fields["type"], kind);
            }
        }
    }

    #[test]
    fn partial_children_preserve_readable_siblings() {
        let start = r#"{"reply":{"type":"stack","children":[{"type":"check","text":"one"},"#;
        for tail in [r#"{"type":"grid""#, r#"{"type":"stack","children":["#, r#"{"type":"image","src":"photo""#, r#"{"type":"choices","options":["Yes"]"#, r#"{"type":"select","options":["Yes"]"#, r#"{"type":"chart","labels":["a"],"series":[{"name":"x","values":[1]}]"#, r#"{"type":"card""#, r#"{"type":"badge""#] {
            let Some(Component::Stack { children, .. }) = preview(&format!("{start}{tail}")) else { panic!("{tail}") };
            assert_eq!(children.len(), 1);
            assert!(matches!(children[0], Component::Check(_)));
        }
        let Some(Component::Stack { children, .. }) = preview(&format!("{start}{{\"type\":\"image\",\"src\":\"photo\"}}")) else { panic!() };
        assert_eq!(children.len(), 2);
    }

    // COMP-7
    #[test]
    fn inputs_and_labelled_buttons_show_as_theyre_written() {
        let input = |id: Option<&str>, value: Option<&str>, placeholder: Option<&str>| Component::Input {
            id: id.map(String::from), value: value.map(String::from), placeholder: placeholder.map(String::from), action: None, inputs: None };
        assert_eq!(preview(r#"{"reply":{"type":"input"#), None);
        assert_eq!(preview(r#"{"reply":{"type":"input","#), Some(input(None, None, None)));
        assert_eq!(preview(r#"{"reply":{"type":"input","value":"A","placeholder":"Na"#), Some(input(None, Some("A"), Some("Na"))));
        assert_eq!(preview(r#"{"reply":{"type":"input","id":"n","action":"jobs.ma"#), Some(input(Some("n"), None, None)));
        assert_eq!(preview(r#"{"reply":{"type":"button","action":"jobs.mark","#), None);
        for rest in ["", r#"o","tone":"go"#, r#"o","action":"jobs.ma"#, r#"o","action":"jobs.mark","inputs":["n"#] {
            let Some(Component::Button { label, action, tone, .. }) = preview(&format!(r#"{{"reply":{{"type":"button","label":"G{rest}"#)) else { panic!("{rest}") };
            assert_eq!((label.trim_end_matches('o'), action.as_str(), tone), ("G", "", None));
        }
        for checked in [r#"{"type":"check","text":"x","#, r#"{"type":"card","title":"x","id":"c","check":{"done":false,"#, r#"{"type":"card","title":"x","check":{"#] {
            assert!(preview(&format!(r#"{{"reply":{checked}"action":"jobs.ma"#)).is_some(), "{checked}");
        }
        let flat = preview(r#"{"reply": [{"children": [{"id": "n", "type": "input"}, {"id": "b", "type": "button"}, {"id": "g", "type": "button", "label": "Go"}"#).unwrap();
        assert_eq!(kinds(&flat), ["input", "skeleton", "button"]);
    }

    #[test]
    fn nested_groups_keep_their_own_readable_children() {
        let text = r#"{"reply":{"type":"stack","children":[{"type":"text","text":"first"},{"type":"grid","children":[{"type":"list","items":["second",{"type":"badge","text":"third"#;
        assert_eq!(preview(text).unwrap().text(), "first\n- second\n- third");
        assert!(preview(&format!("{{\"reply\":{}", "[".repeat(10_000))).is_none());
    }

    #[test]
    fn tables_grow_from_headers_to_padded_rows() {
        let start = r#"{"reply":{"type":"table","columns":["A","B"]"#;
        assert!(matches!(preview(start), Some(Component::Table { rows, .. }) if rows.is_empty()));
        let text = format!(r#"{start},"rows":[["a","b"],["c"#);
        let Some(Component::Table { rows, .. }) = preview(&text) else { panic!() };
        assert_eq!(serde_json::to_value(rows).unwrap(), serde_json::json!([["a", "b"], ["c", ""]]));
    }

    fn kinds(component: &Component) -> Vec<String> {
        let value = serde_json::to_value(component).unwrap();
        value["children"].as_array().unwrap().iter().map(|child| child["type"].as_str().unwrap().into()).collect()
    }

    #[test]
    fn a_draft_shows_skeletons_till_their_fills_come() {
        let start = r#"{"reply": [{"type": "grid", "children": [{"id": "a1", "type": "card", "title": "One"}, {"id": "a10", "type": "text"}, {"id": "i", "type": "image"}"#;
        for (rest, expected) in [
            ("", ["skeleton", "skeleton", "skeleton"]),
            ("]}, ", ["skeleton", "skeleton", "skeleton"]),
            (r#"]}, {"id": "a1"#, ["skeleton", "skeleton", "skeleton"]), // maybe a10
            (r#"]}, {"text": "whose", "#, ["skeleton", "skeleton", "skeleton"]),
            (r#"]}, {"id": "a10", "text": "Hel"#, ["skeleton", "text", "skeleton"]),
            (r#"]}, {"id": "a1", "body": "He"#, ["card", "skeleton", "skeleton"]),
            (r#"]}, {"id": "i", "src": "/pho"#, ["skeleton", "skeleton", "skeleton"]),
            (r#"]}, {"id": "i", "src": "/photo.png"}"#, ["skeleton", "skeleton", "image"]),
        ] {
            assert_eq!(kinds(&preview(&format!("{start}{rest}")).unwrap()), expected, "{rest}");
        }
        let nested = preview(r#"{"reply": [{"children": [{"id": "g", "type": "grid"}, {"type": "text", "text": "in"}]}, {"id": "g", "children": [{"id": "x", "type": "table"}"#).unwrap();
        assert_eq!(kinds(&nested), ["grid", "text"]);
        assert_eq!(preview(r#"{"reply": [{"id": "", "type": "text", "text": "Hel"#), Some(Component::Text { text: "Hel".into() }));
        assert_eq!(preview(r#"{"reply": ["#), None);
    }
}
