//! Components as they're written, nested or as a flat list, put together: any can be a ref to a JSON file
//! holding it, in one of the folders the host allows.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

use crate::actions::Registered;
use crate::component::Component;
use crate::tree::Tree;

/// Whether a command is one the host runs, else what's wrong with it.
pub type OnDoneRule = Arc<dyn Fn(&[String]) -> Result<(), String> + Send + Sync>;

/// What the host lets components point to.
#[derive(Clone)]
pub struct Rules {
    /// The folders a ref's file can be in.
    pub ref_dirs: Vec<PathBuf>,
    /// For a check's "on_done".
    pub on_done: OnDoneRule,
    /// The only ones a component's "action" can name.
    pub actions: Registered,
}

/// [components], the "[field]" of what was written, as one nested component's JSON with its refs resolved:
/// one component, or a flat list of them (see Tree::new).
pub fn assemble(components: Value, field: &str, rules: &Rules) -> Result<Value, String> {
    let mut tree = Tree::new(components, field, false)?;
    tree.nodes.iter_mut().try_for_each(|node| resolve(&mut node.value, rules))?;
    tree.check_filled()?;
    Ok(tree.build(|_, value| Some(value)).expect("nothing is left out"))
}

/// Replaces [value], if it's a {"type": "ref", "path": "<file>"}, with the component in that file, so a
/// script can write a long one and an agent only point to it: what's kept is what it held. With
/// "live": true, it's a Component::Ref of it.
pub(crate) fn resolve(value: &mut Value, rules: &Rules) -> Result<(), String> {
    let Some(object) = value.as_object().filter(|object| object.get("type").is_some_and(|kind| kind == "ref")) else { return Ok(()) };
    let path = object.get("path").and_then(Value::as_str).ok_or("a ref has no \"path\"")?;
    if object.keys().any(|key| !["type", "path", "live"].contains(&key.as_str())) {
        return Err(format!("a ref (to {path}) has only \"type\", \"path\" and \"live\""));
    }
    let live = object.get("live").map_or(Some(false), Value::as_bool).ok_or_else(|| format!("\"live\" of a ref (to {path}) is true or false"))?;
    let held = read(path, rules)?;
    let component = match live {
        true => Component::Ref { path: path.into(), live, modified: held.modified, snapshot: Box::new(held.component) },
        false => held.component,
    };
    *value = serde_json::to_value(component).expect("a component as JSON");
    Ok(())
}

/// What a ref's file holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub(crate) component: Component,
    pub(crate) modified: u64,
}

/// What the file at [path], a ref's, holds now: one component, with no refs itself.
pub(crate) fn read(path: &str, rules: &Rules) -> Result<Held, String> {
    let file = std::fs::canonicalize(path).ok().filter(|file| file.is_file()
        && rules.ref_dirs.iter().filter_map(|place| std::fs::canonicalize(place).ok()).any(|place| file.starts_with(place)));
    let Some(file) = file else {
        let places = rules.ref_dirs.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(" or ");
        return Err(format!("a ref's path {path} isn't a file in {places}"));
    };
    let wrong = |e: &dyn std::fmt::Display| format!("a ref's file {path} isn't a valid component: {e}");
    // Before it's read, so a change meanwhile shows as one.
    let modified = modified(path).unwrap_or_default();
    let text = std::fs::read_to_string(&file).map_err(|e| format!("a ref's file {path} can't be read: {e}"))?;
    let value: Value = serde_json::from_str(&text).map_err(|e| format!("a ref's file {path} isn't JSON: {e}"))?;
    if !value.is_object() {
        return Err(wrong(&"it holds one component, an object"));
    }
    let tree = Tree::new(value, "", false).map_err(|e| wrong(&e))?;
    if tree.nodes.iter().any(|node| node.value["type"] == "ref") {
        return Err(format!("{path} has a ref inside a ref's file: write the component itself there"));
    }
    let value = tree.build(|_, value| Some(value)).expect("nothing is left out");
    let component: Component = serde_json::from_value(value).map_err(|e| wrong(&e))?;
    component.validate(rules).map_err(|e| wrong(&e))?;
    Ok(Held { component, modified })
}

/// When the file at [path] was last changed, in milliseconds, if it's there.
pub(crate) fn modified(path: &str) -> Option<u64> {
    let since = std::fs::metadata(path).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(since.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved::{as_text, from_json, refresh, set_done, tickable_at};
    use crate::testing::{self, rules};

    #[test]
    fn a_ref_is_replaced_by_its_file() {
        let (one, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let rules = rules(&[one.path(), other.path()]);
        let file = |dir: &tempfile::TempDir, name: &str, json: &str| {
            std::fs::write(dir.path().join(name), json).unwrap();
            dir.path().join(name).display().to_string()
        };
        let cards = file(&one, "cards.json", r#"{"type": "grid", "children": [{"type": "card", "title": "DRW"}]}"#);
        let note = file(&other, "note.json", r#"{"type": "text", "text": "Hi"}"#);
        let kept = |written: String| testing::kept(&written, &rules);

        let json = kept(format!(r#"{{"type": "stack", "children": [{{"type": "ref", "path": "{note}"}}, {{"type": "ref", "path": "{cards}"}}]}}"#)).unwrap();
        assert_eq!(as_text(&json), "Hi\nDRW");
        std::fs::write(&cards, "{}").unwrap();
        assert!(from_json(&json).is_some(), "it keeps what the file held");

        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(outside.path(), r#"{"type": "text", "text": "x"}"#).unwrap();
        assert!(kept(format!(r#"{{"type": "ref", "path": "{}"}}"#, outside.path().display())).unwrap_err().contains("isn't a file in"));
        let nested = file(&one, "nested.json", &format!(r#"{{"type": "ref", "path": "{note}"}}"#));
        assert!(kept(format!(r#"{{"type": "ref", "path": "{nested}"}}"#)).unwrap_err().contains("ref inside a ref's file"));
        let broken = file(&one, "broken.json", "{");
        assert!(kept(format!(r#"{{"type": "ref", "path": "{broken}"}}"#)).unwrap_err().contains("isn't JSON"));
        let bad = file(&one, "bad.json", r#"{"type": "carousel"}"#);
        assert!(kept(format!(r#"{{"type": "ref", "path": "{bad}"}}"#)).unwrap_err().contains("unknown variant `carousel`"));
    }

    #[test]
    fn a_refs_file_must_be_allowed() {
        let (refs, path) = live(r#"{"type": "text", "text": "x"}"#);
        assert!(read(&path, &rules(&[refs.path()])).is_ok());
        assert_eq!(read(&path, &rules(&["/nonexistent".as_ref(), "/other".as_ref()])).unwrap_err(),
                   format!("a ref's path {path} isn't a file in /nonexistent or /other"));
        std::fs::write(&path, r#"{"type": "check", "done": false, "on_done": ["rm"]}"#).unwrap();
        assert!(read(&path, &rules(&[refs.path()])).unwrap_err().contains("not rm"));
    }

    /// A folder for refs, with [json] in its live.json, whose path is the second.
    fn live(json: &str) -> (tempfile::TempDir, String) {
        let refs = tempfile::tempdir().unwrap();
        let path = refs.path().join("live.json");
        std::fs::write(&path, json).unwrap();
        (refs, path.display().to_string())
    }

    #[test]
    fn a_live_ref_keeps_its_path_and_follows_its_file() {
        let (refs, path) = live(r#"{"type": "stack", "children": [{"type": "check", "done": false, "text": "one"}]}"#);
        let rules = rules(&[refs.path()]);
        for written in [format!(r#"{{"type": "stack", "children": [{{"type": "ref", "path": "{path}", "live": true}}]}}"#),
                      format!(r#"[{{"children": [{{"id": "r", "type": "ref"}}]}}, {{"id": "r", "path": "{path}", "live": true}}]"#)] {
            std::fs::write(&path, r#"{"type": "stack", "children": [{"type": "check", "done": false, "text": "one"}]}"#).unwrap();
            let details = testing::kept(&written, &rules).unwrap();
            let written: Value = serde_json::from_str(&details).unwrap();
            assert_eq!((&written["children"][0]["path"], &written["children"][0]["live"]), (&Value::from(path.as_str()), &Value::from(true)));
            assert_eq!(as_text(&details), "[ ] one");

            let ticked = set_done(&details, &[0, 0], true).unwrap();
            assert_eq!(as_text(&ticked), "[x] one");
            assert!(matches!(tickable_at(&ticked, &[0, 0]), Some(Component::Check(_))));

            std::fs::write(&path, r#"{"type": "text", "text": "two"}"#).unwrap();
            let held = read(&path, &rules).unwrap();
            assert_eq!(refresh(&details, &[], held.clone()), None, "not a live ref");
            let (now, shown) = refresh(&details, &[0], held.clone()).unwrap();
            assert_eq!((as_text(&now).as_str(), shown), ("two", Some(Component::Text { text: "two".into() })));
            assert_eq!(refresh(&now, &[0], held.clone()), None);
            let touched = Held { modified: held.modified + 1, ..held };
            assert_eq!(refresh(&now, &[0], touched).unwrap().1, None, "nothing new to draw");
        }
    }

    #[test]
    fn a_refs_file_holds_one_valid_component() {
        let (refs, path) = live("");
        let rules = rules(&[refs.path()]);
        for json in ["{", r#"{"type": "text"}"#, r#"[{"type": "text", "text": "x"}]"#, r#"{"type": "grid", "columns": 9, "children": []}"#,
                     r#"{"type": "skeleton"}"#, &format!(r#"{{"type": "list", "items": [{{"type": "ref", "path": "{path}"}}]}}"#)] {
            std::fs::write(&path, json).unwrap();
            assert!(read(&path, &rules).is_err(), "{json}");
        }
        std::fs::write(&path, r#"{"type": "fields", "fields": {"type": "ref"}}"#).unwrap();
        assert!(read(&path, &rules).is_ok(), "a field's name is only data");
        for extra in [r#""live": "yes""#, r#""snapshot": {"type": "text", "text": "x"}"#] {
            assert!(testing::kept(&format!(r#"{{"type": "ref", "path": "{path}", {extra}}}"#), &rules).is_err(), "{extra}");
        }
    }

    #[test]
    fn a_flat_list_is_kept_as_the_nested_component() {
        let kept = |written: &str| testing::kept(written, &rules(&[]));
        let nested = kept(r#"{"type": "stack", "children": [{"type": "grid", "columns": 2, "children": [{"type": "card", "title": "A", "body": "one"}]}]}"#);
        let flat = kept(r#"[{"children": [{"id": "g", "type": "grid", "columns": 2}]}, {"id": "g", "children": [{"id": "a", "type": "card", "title": "A"}]}, {"id": "a", "body": "one"}]"#);
        assert!(nested.is_ok());
        assert_eq!(flat, nested);
        assert_eq!(kept("[]").unwrap_err(), "\"reply\" is an empty list");
        assert!(kept(r#"{"type": "stack", "children": [{"id": "a", "type": "text", "text": "x"}]}"#).is_err(), "ids are a flat list's");
    }
}
