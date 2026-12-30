//! A reply's refs: a component can be a {"type": "ref", "path": "<file>"} to a JSON file holding it, in one of
//! the folders for them, so a script can write a long one and an agent only point to it. What's kept is
//! what it held; with "live": true, in a slot that's refilled as the file changes while it's shown (see
//! ui::panel::live).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use json_blocks::{Component, Resolve, Rules, Slot, saved};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::file_watch::target;

const NESTED: &str = "a ref inside a ref's file: write the component itself there";

/// Where a live ref's slot is filled from, as it's kept with it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub path: String,
    live: bool,
    /// When the file was last changed, as its slot was filled (see modified).
    pub modified: u64,
}

impl Source {
    pub fn of(slot: &Slot) -> Option<Source> {
        serde_json::from_value(slot.source.clone().into()).ok()
    }

    /// A slot holding [snapshot], from here.
    fn slot(&self, snapshot: Component) -> Slot {
        let Value::Object(source) = serde_json::to_value(self).expect("a source as JSON") else { unreachable!("a struct is an object") };
        Slot { source, snapshot: Box::new(snapshot) }
    }
}

/// The folders a ref's file can be in: [skills] (the skills folders) and [refs].
pub fn folders(skills: &[PathBuf], refs: &Path) -> Vec<PathBuf> {
    skills.iter().cloned().chain([refs.to_path_buf()]).collect()
}

/// Resolves refs to files in [folders].
pub fn resolver(folders: Vec<PathBuf>) -> Resolve {
    Arc::new(move |value, rules| resolve(value, &folders, rules))
}

fn resolve(value: &mut Value, folders: &[PathBuf], rules: &Rules) -> Result<(), String> {
    let Some(object) = value.as_object().filter(|object| object.get("type").is_some_and(|kind| kind == "ref")) else { return Ok(()) };
    let path = object.get("path").and_then(Value::as_str).ok_or("a ref has no \"path\"")?;
    if object.keys().any(|key| !["type", "path", "live"].contains(&key.as_str())) {
        return Err(format!("a ref (to {path}) has only \"type\", \"path\" and \"live\""));
    }
    let live = object.get("live").map_or(Some(false), Value::as_bool).ok_or_else(|| format!("\"live\" of a ref (to {path}) is true or false"))?;
    let slot = read(path, folders, rules)?;
    let component = if live { Component::Slot(slot) } else { *slot.snapshot };
    *value = serde_json::to_value(component).expect("a component as JSON");
    Ok(())
}

/// The file at [path], if it's one in [folders].
pub fn find(path: &str, folders: &[PathBuf]) -> Result<PathBuf, String> {
    std::fs::canonicalize(path).ok().filter(|file| file.is_file() && within(file, folders)).ok_or_else(|| outside(path, folders))
}

/// Whether [path], where there may be no file yet, leads into [folders].
pub fn check(path: &str, folders: &[PathBuf]) -> Result<(), String> {
    target(Path::new(path)).ok().filter(|file| within(file, folders)).map(|_| ()).ok_or_else(|| outside(path, folders))
}

fn within(file: &Path, folders: &[PathBuf]) -> bool {
    folders.iter().filter_map(|place| std::fs::canonicalize(place).ok()).any(|place| file.starts_with(place))
}

fn outside(path: &str, folders: &[PathBuf]) -> String {
    let places = folders.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(" or ");
    format!("a ref's path {path} isn't a file in {places}")
}

/// The slot of a live ref to the file at [path], as it is now: it holds one component, with no refs itself.
pub fn read(path: &str, folders: &[PathBuf], rules: &Rules) -> Result<Slot, String> {
    let file = find(path, folders)?;
    let wrong = |e: &dyn std::fmt::Display| format!("a ref's file {path} isn't a valid component: {e}");
    // Before it's read, so a change meanwhile shows as one.
    let modified = modified(path).unwrap_or_default();
    let text = std::fs::read_to_string(&file).map_err(|e| format!("a ref's file {path} can't be read: {e}"))?;
    let value: Value = serde_json::from_str(&text).map_err(|e| format!("a ref's file {path} isn't JSON: {e}"))?;
    if !value.is_object() {
        return Err(wrong(&"it holds one component, an object"));
    }
    let component = held(value, rules).map_err(|e| if e == NESTED { format!("{path} has {NESTED}") } else { wrong(&e) })?;
    Ok(Source { path: path.into(), live: true, modified }.slot(component))
}

/// The component [value] is, if a slot can hold it.
fn held(value: Value, rules: &Rules) -> Result<Component, String> {
    let no_refs = |value: &mut Value, _: &Rules| if value["type"] == "ref" { Err(NESTED.into()) } else { Ok(()) };
    let value = json_blocks::assemble(value, "", &Rules { resolve: Arc::new(no_refs), ..rules.clone() })?;
    let component: Component = serde_json::from_value(value).map_err(|e| e.to_string())?;
    component.validate(rules)?;
    Ok(component)
}

/// Whether [slot] is a live ref's, as read gives it: why not, if it isn't.
pub fn check_slot(slot: &Slot, rules: &Rules) -> Result<(), String> {
    Source::of(slot).filter(|source| source.live).ok_or("the slot isn't a live ref's")?;
    held(serde_json::to_value(&slot.snapshot).map_err(|e| e.to_string())?, rules).map(|_| ())
}

/// When the file at [path] was last changed, in milliseconds, if it's there.
pub fn modified(path: &str) -> Option<u64> {
    let since = std::fs::metadata(path).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(since.as_millis() as u64)
}

/// A reply while it's drawn, and what's kept of it in the history.
#[derive(Default)]
pub struct Reply {
    /// Held while its slots are being kept, so that's one write at a time.
    pub keeping: tokio::sync::Mutex<()>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    /// The slots refilled as they're drawn but not in the history yet, by their paths.
    unsaved: BTreeMap<Vec<usize>, Slot>,
    writes: u64,
    /// The last that was kept: which it was, and the reply's details then.
    kept: Option<(u64, String)>,
}

impl Reply {
    pub fn add(&self, path: &[usize], slot: Slot) {
        self.held.lock().unwrap().unsaved.insert(path.to_vec(), slot);
    }

    pub fn has_unsaved(&self) -> bool {
        !self.held.lock().unwrap().unsaved.is_empty()
    }

    /// For a write of the reply, whose details are [details], while the history is locked for it, so writes are
    /// numbered in the order they're made: its number, and the details with what's unsaved put in, if that
    /// changes them. Every write does, so it changes what's shown.
    pub fn write(&self, details: &str) -> (u64, Option<String>) {
        let mut held = self.held.lock().unwrap();
        held.writes += 1;
        let refilled = std::mem::take(&mut held.unsaved).into_iter()
            .fold(None, |now, (path, slot)| saved::refill(now.as_deref().unwrap_or(details), &path, slot).or(now));
        (held.writes, refilled)
    }

    /// The write numbered [write] is kept, with [details]. One made after it may already be.
    pub fn kept(&self, write: u64, details: String) {
        let mut held = self.held.lock().unwrap();
        if held.kept.as_ref().is_none_or(|(last, _)| *last < write) {
            held.kept = Some((write, details));
        }
    }

    /// The slots still to be kept, for a history kept elsewhere: each is told of once it is (see refilled).
    pub fn unsaved(&self) -> Vec<(Vec<usize>, Slot)> {
        self.held.lock().unwrap().unsaved.iter().map(|(path, slot)| (path.clone(), slot.clone())).collect()
    }

    /// [slot] is kept at [path], unless another has been drawn there since.
    pub fn refilled(&self, path: &[usize], slot: &Slot) {
        let mut held = self.held.lock().unwrap();
        if held.unsaved.get(path) == Some(slot) {
            held.unsaved.remove(path);
        }
    }

    /// It's kept with [details], after every write before.
    pub fn kept_last(&self, details: String) {
        let mut held = self.held.lock().unwrap();
        held.writes += 1;
        held.kept = Some((held.writes, details));
    }

    /// Its details as last kept, if they've been since it was drawn.
    pub fn details(&self) -> Option<String> {
        self.held.lock().unwrap().kept.as_ref().map(|(_, details)| details.clone())
    }
}

#[cfg(test)]
mod tests {
    use json_blocks::ActionRegistry;
    use json_blocks::saved::{as_text, from_json};

    use super::*;

    /// Refs to files in [folders], and no actions.
    fn rules(folders: &[&Path]) -> Rules {
        Rules { resolve: resolver(paths(folders)), actions: Arc::new(ActionRegistry::default) }
    }

    fn paths(folders: &[&Path]) -> Vec<PathBuf> {
        folders.iter().map(PathBuf::from).collect()
    }

    fn read(path: &str, folders: &[&Path]) -> Result<Slot, String> {
        super::read(path, &paths(folders), &rules(folders))
    }

    /// The JSON kept of [written], one component or a flat list, by [rules].
    fn kept(written: &str, rules: &Rules) -> Result<String, String> {
        let component: Component = serde_json::from_value(json_blocks::assemble(serde_json::from_str(written).unwrap(), "reply", rules)?).map_err(|e| e.to_string())?;
        component.validate(rules)?;
        saved::to_json(&component)
    }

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
        let kept = |written: String| kept(&written, &rules);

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
        assert!(read(&path, &[refs.path()]).is_ok());
        assert_eq!(read(&path, &["/nonexistent".as_ref(), "/other".as_ref()]).unwrap_err(),
                   format!("a ref's path {path} isn't a file in /nonexistent or /other"));
        std::fs::write(&path, r#"{"type": "check", "done": false, "action": "jobs.mark"}"#).unwrap();
        assert!(read(&path, &[refs.path()]).unwrap_err().contains("isn't registered"));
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
            let details = kept(&written, &rules).unwrap();
            let written: Value = serde_json::from_str(&details).unwrap();
            assert_eq!((&written["children"][0]["path"], &written["children"][0]["live"]), (&Value::from(path.as_str()), &Value::from(true)));
            assert_eq!(as_text(&details), "[ ] one");

            std::fs::write(&path, r#"{"type": "text", "text": "two"}"#).unwrap();
            let slot = read(&path, &[refs.path()]).unwrap();
            assert_eq!(Source::of(&slot), Some(Source { path: path.clone(), live: true, modified: modified(&path).unwrap() }));
            assert_eq!(as_text(&saved::refill(&details, &[0], slot).unwrap()), "two");
        }
    }

    #[test]
    fn a_live_ref_is_kept_in_one_form() {
        let json = r#"{"type":"ref","path":"/a.json","live":true,"modified":1700000000000,"snapshot":{"type":"text","text":"x"}}"#;
        let Some(Component::Slot(slot)) = from_json(json) else { panic!("a slot") };
        assert_eq!(Source::of(&slot), Some(Source { path: "/a.json".into(), live: true, modified: 1700000000000 }));
        assert_eq!(serde_json::to_value(Component::Slot(slot)).unwrap(), serde_json::from_str::<Value>(json).unwrap());
    }

    #[test]
    fn unsaved_slots_are_put_in_once() {
        let (refs, path) = live(r#"{"type": "check", "done": false, "text": "one"}"#);
        let details = kept(&format!(r#"{{"type": "ref", "path": "{path}", "live": true}}"#), &rules(&[refs.path()])).unwrap();
        let reply = Reply::default();
        assert_eq!(reply.write(&details), (1, None));
        for text in ["two", "three"] {
            std::fs::write(&path, format!(r#"{{"type": "check", "done": false, "text": "{text}"}}"#)).unwrap();
            reply.add(&[], read(&path, &[refs.path()]).unwrap());
        }

        assert!(reply.has_unsaved());
        assert_eq!(as_text(&reply.write(&details).1.unwrap()), "[ ] three");
        assert!(!reply.has_unsaved());
        assert_eq!(reply.write(&details), (3, None));
    }

    #[test]
    fn a_reply_is_as_its_last_write_left_it_whichever_is_told_of_last() {
        let reply = Reply::default();
        let [first, second] = [(); 2].map(|()| reply.write("{}").0);
        reply.kept(second, "second".into());
        reply.kept(first, "first".into());
        assert_eq!(reply.details().as_deref(), Some("second"));
    }

    #[test]
    fn a_refs_file_holds_one_valid_component() {
        let (refs, path) = live("");
        let rules = rules(&[refs.path()]);
        for json in ["{", r#"{"type": "text"}"#, r#"[{"type": "text", "text": "x"}]"#, r#"{"type": "grid", "columns": 9, "children": []}"#,
                     r#"{"type": "skeleton"}"#, &format!(r#"{{"type": "list", "items": [{{"type": "ref", "path": "{path}"}}]}}"#)] {
            std::fs::write(&path, json).unwrap();
            assert!(read(&path, &[refs.path()]).is_err(), "{json}");
        }
        std::fs::write(&path, r#"{"type": "fields", "fields": {"type": "ref"}}"#).unwrap();
        assert!(read(&path, &[refs.path()]).is_ok(), "a field's name is only data");
        for extra in [r#""live": "yes""#, r#""snapshot": {"type": "text", "text": "x"}"#] {
            assert!(kept(&format!(r#"{{"type": "ref", "path": "{path}", {extra}}}"#), &rules).is_err(), "{extra}");
        }
    }
}
