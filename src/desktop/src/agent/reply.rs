//! The agent's reply: one JSON document, {"say": "...", "reply": <component>, "next": "..."}. "say" is spoken
//! aloud (spoken requests only); "reply" is drawn in the chat from the standard components below, nested or
//! as a flat list (see tree); "next" is what the user would likely send next, offered in the empty command
//! field; "branch", a message to carry on with in a copy of the conversation, which then opens (see
//! Services::branch). Markdown is only ever the text of a component, never the reply itself. Any component
//! can be a ref to a JSON file a script wrote (see resolve), followed as it changes if it's live. A reply
//! that isn't valid is sent back to the agent with what's wrong (see check).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use tree::Tree;

mod tree;

#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    /// Spoken aloud, and the reply's line in the chat.
    pub summary: String,
    /// Only shown in the chat: the "reply" component as JSON, if it has one.
    pub details: String,
    /// The command offered next, that Tab fills in.
    pub next: String,
    /// What to carry on with in a branch of the conversation, if anything.
    pub branch: String,
    /// Harness failure reason when the command failed, so the API can return 500 / Run::Failed.
    pub error: Option<String>,
}

/// The reply as the agent writes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Document {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub say: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Component>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
}

/// A standard UI component. Those with children nest any others.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Component {
    /// Markdown: bold, italics, `code`, links, headings, lists, quotes.
    Text { text: String },
    /// A box to tick done, by its [text] (markdown), if any.
    Check(Check),
    /// A tile: a title (a link if [link]), what it is, its fields, tags, some markdown and more inside.
    /// With a [check], it has its box by the title, and dims while ticked.
    Card {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<Check>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        subtitle: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        link: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        fields: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        body: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        children: Vec<Component>,
    },
    /// [children] in rows of [columns].
    Grid {
        #[serde(default = "two")]
        columns: u32,
        children: Vec<Component>,
    },
    /// [children] one under the other, or side by side if [direction] is "horizontal".
    Stack {
        #[serde(default)]
        direction: Direction,
        children: Vec<Component>,
    },
    /// Rows of cells (markdown) under the [columns]' headings.
    Table { columns: Vec<String>, rows: Vec<Vec<String>> },
    /// A bulleted list: each item text (markdown) or a component.
    List { items: Vec<Item> },
    /// Names and their values, side by side.
    Fields { fields: BTreeMap<String, String> },
    /// [options] to pick one of, or any of if [multiple], under a question ([text], markdown), sent once
    /// submitted as the user's answer (see answer); [chosen] is what was, kept with the reply (see choose).
    Choices {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        multiple: bool,
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        chosen: Vec<String>,
    },
    /// A small coloured label.
    Badge {
        text: String,
        #[serde(default)]
        tone: Tone,
    },
    /// A picture from a file ([src], `~` for home) or an http(s) URL, with [alt] for who can't see it and
    /// a [caption] under it.
    Image {
        src: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        alt: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        caption: String,
    },
    /// What the file at [path] holds, followed while it's shown (see refresh): [snapshot] is what it last
    /// validly held, when it was last [modified] (see modified). The agent writes only the path and "live".
    #[schemars(skip)]
    Ref { path: String, live: bool, modified: u64, snapshot: Box<Component> },
    /// In a draft, the place of a component still to come.
    #[schemars(skip)]
    Skeleton,
}

/// Something to tick done: ticking it changes [done] in the reply itself, as the history keeps it (see
/// set_done). [on_done] is run, if given, each time it's ticked or unticked (see hook).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub done: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_done: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Neutral,
    Good,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Item {
    Text(String),
    Component(Component),
}

/// The most columns a grid has: more won't fit the panel.
const MAX_COLUMNS: u32 = 4;
/// The longest "next": it's one line in the command field.
const MAX_NEXT_CHARS: usize = 200;

/// Close a JSON prefix at its last usable value, leaving depth checks to the
/// same deserializer that reads the final reply. With it, whether the last entry of a flat reply is cut short.
fn prefix(text: &str) -> Option<(Value, bool)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Position { Document, Component, Children, Data }

    struct Frame {
        position: Position,
        close: char,
        before: usize,
        atomic: bool,
    }

    let mut stack = Vec::new();
    let mut input = text.strip_prefix('{')?;
    stack.push(Frame { position: Position::Document, close: '}', before: 0, atomic: false });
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
                    (Position::Document, Some("reply"), b'{') | (Position::Children, _, b'{') => Position::Component,
                    (Position::Document, Some("reply"), b'[') | (Position::Component, Some("children" | "items"), b'[') => Position::Children,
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
    Some((serde_json::from_str(&json).ok()?, unfinished))
}

/// Whether a component of type [kind] shows only once it's whole.
fn atomic(kind: &str) -> bool {
    matches!(kind, "image" | "choices" | "ref")
}

pub(crate) fn draft(text: &str, skills: &[PathBuf], refs: &Path) -> Option<Component> {
    let (mut document, unfinished) = prefix(unfenced(text.trim()))?;
    if let Some(reply) = document.get_mut("reply").filter(|r| !r.is_null()) {
        let mut tree = Tree::new(reply.take(), unfinished).ok()?;
        for node in &mut tree.nodes {
            if resolve(&mut node.value, skills, refs).is_err() { node.value = Value::Null; }
        }
        let component: Component = serde_json::from_value(tree.build(readable)?).ok()?;
        component.check(skills).ok()?;
        return Some(component);
    }
    let say = document["say"].as_str()?;
    (!say.trim().is_empty()).then(|| Component::Text { text: say.into() })
}

/// [value], the component of [node] with its children, as a draft shows it: if there's enough of it to
/// show, or as a skeleton if it's a stub waiting for its fill.
fn readable(node: &tree::Node, mut value: Value) -> Option<Value> {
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
    let waiting = node.id.is_some() && !node.filled && empty("children");
    if !waiting && !bare && (value.is_string() || prepare_component(&mut value)) {
        return Some(value);
    }
    node.id.is_some().then(|| serde_json::json!({"type": "skeleton"}))
}

fn prepare_component(value: &mut Value) -> bool {
    let Some(object) = value.as_object_mut() else { return false };
    let labelled = |key: &str| object.get(key).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    match object.get("type").and_then(Value::as_str) {
        Some("text" | "badge" | "check") if !labelled("text") => return false,
        Some("check") => {
            object.entry("done").or_insert(false.into());
            object.remove("on_done");
        }
        Some("card") if !labelled("title") => return false,
        Some("stack" | "grid" | "card") => {
            if let Some(check) = object.get_mut("check").and_then(Value::as_object_mut) {
                check.remove("on_done");
            }
            if object.get("check").is_some_and(|c| !c["done"].is_boolean()) { object.remove("check"); }
            if !matches!(object.get("direction").and_then(Value::as_str), Some("horizontal" | "vertical")) {
                object.remove("direction");
            }
        }
        Some("table") => {
            let Some(columns) = object.get("columns").and_then(Value::as_array) else { return false };
            let width = columns.len();
            if width == 0 { return false; }
            let rows = object.entry("rows").or_insert(Value::Array(Vec::new()));
            if let Some(last) = rows.as_array_mut().and_then(|r| r.last_mut()).and_then(Value::as_array_mut) {
                last.resize(width, Value::String(String::new()));
            }
        }
        Some("badge") => {
            if !matches!(object.get("tone").and_then(Value::as_str), Some("neutral" | "good" | "warn" | "bad")) {
                object.remove("tone");
            }
        }
        Some("fields") => return object.get("fields").and_then(Value::as_object).is_some_and(|f| !f.is_empty()),
        Some("text" | "image" | "choices" | "list" | "ref") => {}
        _ => return false,
    }
    true
}

fn two() -> u32 {
    2
}

/// [text] as the agent wrote it, if it's a valid reply, else what's wrong with it, to tell the agent. A
/// ```json fence around it is let through.
pub fn check(text: &str, skills: &[PathBuf], refs: &Path) -> Result<Reply, String> {
    let json = unfenced(text.trim());
    let mut document: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("it isn't a valid reply: {e}"))?;
    if let Some(reply) = document.get_mut("reply").filter(|reply| !reply.is_null()) {
        let mut tree = Tree::new(reply.take(), false)?;
        tree.nodes.iter_mut().try_for_each(|node| resolve(&mut node.value, skills, refs))?;
        tree.check_filled()?;
        *reply = tree.build(|_, value| Some(value)).expect("nothing is left out");
    }
    let document: Document = serde_json::from_value(document).map_err(|e| format!("it isn't a valid reply: {e}"))?;
    if document.say.is_empty() && document.reply.is_none() {
        return Err("it has neither \"say\" nor \"reply\"".into());
    }
    if document.next.contains('\n') || document.next.chars().count() > MAX_NEXT_CHARS {
        return Err("\"next\" is one short line: the command the user would likely send next".into());
    }
    if let Some(reply) = &document.reply {
        reply.check(skills)?;
    }
    let details = document.reply.as_ref().map(|reply| serde_json::to_string(reply).expect("a component as JSON")).unwrap_or_default();
    if document.reply.is_some() && component(&details).is_none() {
        return Err(tree::TOO_DEEP.into()); // for the history to read back
    }
    Ok(Reply { summary: document.say, details, next: document.next.trim().to_string(), branch: document.branch.trim().to_string(), error: None })
}

/// Saambha's own messages, shown and spoken as text.
pub fn plain(text: &str) -> Reply {
    Reply { summary: text.trim().to_string(), details: String::new(), next: String::new(), branch: String::new(), error: None }
}

/// A harness failure: formatted for the desktop chat/voice UI, with [why] preserved for the API.
pub fn error(why: &str) -> Reply {
    let why = why.trim();
    let summary = if why == crate::agent::TIMEOUT_REPLY {
        why.to_string()
    } else {
        format!("Sorry, something went wrong: {why}")
    };
    Reply { summary, details: String::new(), next: String::new(), branch: String::new(), error: Some(why.to_string()) }
}

/// The component [details] holds, if the reply has one.
pub fn component(details: &str) -> Option<Component> {
    serde_json::from_str(details).ok()
}

/// Plain text for clients that cannot draw the components in [details].
pub fn as_text(details: &str) -> String {
    component(details).map(|c| c.text()).unwrap_or_default()
}

/// What a check's [on_done] runs, and the folder to run it in: a script in one of [skills] (the skills
/// folders), or python3, sh or bash running one, with any arguments after; else why it can't, so an old
/// reply can't run just anything.
pub fn hook(on_done: &[String], skills: &[PathBuf]) -> Result<(Vec<String>, PathBuf), String> {
    let script = match on_done.first().map(String::as_str) {
        Some("python3" | "sh" | "bash") => on_done.get(1),
        _ => on_done.first(),
    };
    let script = script.and_then(|script| std::fs::canonicalize(script).ok()).filter(|script| script.is_file());
    let folder = script.and_then(|script| skills.iter().find(|dir| std::fs::canonicalize(dir).is_ok_and(|dir| script.starts_with(dir))));
    let Some(folder) = folder else {
        let skills = skills.iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>().join(" or ");
        return Err(format!("an \"on_done\" {on_done:?} doesn't run a script in the skills folder ({skills})"));
    };
    Ok((on_done.to_vec(), folder.clone()))
}

/// The component at [path] in [details] that can be ticked (a check, or a card with one), if there is one.
pub fn tickable_at(details: &str, path: &[usize]) -> Option<Component> {
    let mut root = component(details)?;
    let at = root.at(path)?.shown();
    at.checkbox().is_some().then(|| at.clone())
}

/// [details] with the check, or card with one, at [path] ticked [done], if there's one there. A path is the
/// index of each child on the way down: of a grid's, stack's or card's children, or a list's items.
pub fn set_done(details: &str, path: &[usize], done: bool) -> Option<String> {
    changed_at(details, path, |at| {
        at.shown().checkbox_mut()?.done = done;
        Some(())
    }).map(|(details, ())| details)
}

/// [details] with the choices at [path] answered [chosen], and the answer to send (see answer), if
/// they're there, not answered yet, and [chosen] is an answer to them.
pub fn choose(details: &str, path: &[usize], chosen: &[String]) -> Option<(String, String)> {
    changed_at(details, path, |at| match at.shown() {
        Component::Choices { text, multiple, options, chosen: was } if was.is_empty() && !chosen.is_empty()
            && (*multiple || chosen.len() == 1) && chosen.iter().all(|c| options.contains(c)) => {
            *was = chosen.to_vec();
            Some(answer(text, chosen))
        }
        _ => None,
    })
}

/// What answering the choices asking [text] with [chosen] says, as the user's command: the option
/// itself, or, for more than one, the question and them.
pub fn answer(text: &str, chosen: &[String]) -> String {
    match chosen {
        [one] => one.clone(),
        _ if text.trim().is_empty() => chosen.join(", "),
        _ => format!("{} {}", text.trim(), chosen.join(", ")),
    }
}

/// [details] with the component at [path] changed by [change], and what [change] said, if it's there
/// and [change] did.
fn changed_at<T>(details: &str, path: &[usize], change: impl FnOnce(&mut Component) -> Option<T>) -> Option<(String, T)> {
    let mut root = component(details)?;
    let said = change(root.at(path)?)?;
    Some((serde_json::to_string(&root).expect("a component as JSON"), said))
}

/// Replaces [value], if it's a {"type": "ref", "path": "<file>"}, with the component in that file, so a
/// script can write a long reply and the agent only point to it: the reply keeps what it held. With
/// "live": true, it's a Component::Ref of it.
fn resolve(value: &mut Value, skills: &[PathBuf], refs: &Path) -> Result<(), String> {
    let Some(object) = value.as_object().filter(|object| object.get("type").is_some_and(|kind| kind == "ref")) else { return Ok(()) };
    let path = object.get("path").and_then(Value::as_str).ok_or("a ref has no \"path\"")?;
    if object.keys().any(|key| !["type", "path", "live"].contains(&key.as_str())) {
        return Err(format!("a ref (to {path}) has only \"type\", \"path\" and \"live\""));
    }
    let live = object.get("live").map_or(Some(false), Value::as_bool).ok_or_else(|| format!("\"live\" of a ref (to {path}) is true or false"))?;
    let held = read(path, skills, refs)?;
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
    component: Component,
    modified: u64,
}

/// What the file at [path], a ref's, holds now: one component, with no refs itself. The file must be in one
/// of [skills] or [refs].
pub fn read(path: &str, skills: &[PathBuf], refs: &Path) -> Result<Held, String> {
    let places = || skills.iter().map(PathBuf::as_path).chain([refs]);
    let file = std::fs::canonicalize(path).ok().filter(|file| file.is_file()
        && places().filter_map(|place| std::fs::canonicalize(place).ok()).any(|place| file.starts_with(place)));
    let Some(file) = file else {
        let places = places().map(|p| p.display().to_string()).collect::<Vec<_>>().join(" or ");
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
    let tree = Tree::new(value, false).map_err(|e| wrong(&e))?;
    if tree.nodes.iter().any(|node| node.value["type"] == "ref") {
        return Err(format!("{path} has a ref inside a ref's file: write the component itself there"));
    }
    let value = tree.build(|_, value| Some(value)).expect("nothing is left out");
    let component: Component = serde_json::from_value(value).map_err(|e| wrong(&e))?;
    component.check(skills).map_err(|e| wrong(&e))?;
    Ok(Held { component, modified })
}

/// When the file at [path] was last changed, in milliseconds, if it's there.
pub fn modified(path: &str) -> Option<u64> {
    let since = std::fs::metadata(path).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(since.as_millis() as u64)
}

/// [details] with the live ref at [path] holding [held], and the component to show for it, if that's
/// another than before. None if there's nothing to keep.
pub fn refresh(details: &str, path: &[usize], held: Held) -> Option<(String, Option<Component>)> {
    let refreshed = changed_at(details, path, |at| {
        let Component::Ref { modified, snapshot, .. } = at else { return None };
        let changed = **snapshot != held.component;
        if !changed && *modified == held.modified { return None; }
        *modified = held.modified;
        **snapshot = held.component;
        Some(changed.then(|| (**snapshot).clone()))
    })?;
    component(&refreshed.0).is_some().then_some(refreshed)
}

fn unfenced(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("```") else { return text };
    let rest = rest.strip_prefix("json").unwrap_or(rest);
    rest.trim().strip_suffix("```").unwrap_or(rest).trim()
}

impl Check {
    fn check(&self, skills: &[PathBuf]) -> Result<(), String> {
        if !self.on_done.is_empty() {
            hook(&self.on_done, skills)?;
        }
        Ok(())
    }
}

impl Component {
    /// Whether it makes sense beyond its shape: what serde can't tell.
    fn check(&self, skills: &[PathBuf]) -> Result<(), String> {
        match self {
            Component::Grid { columns, children } => {
                if *columns == 0 || *columns > MAX_COLUMNS {
                    return Err(format!("a grid has {columns} columns: give it 1 to {MAX_COLUMNS}"));
                }
                children.iter().try_for_each(|c| c.check(skills))
            }
            Component::Table { columns, rows } => {
                match rows.iter().position(|row| row.len() != columns.len()) {
                    Some(i) => Err(format!("row {} of a table has {} cells, but it has {} columns", i + 1, rows[i].len(), columns.len())),
                    None => Ok(()),
                }
            }
            Component::Check(check) => check.check(skills),
            Component::Card { check, children, .. } => {
                check.iter().try_for_each(|c| c.check(skills))?;
                children.iter().try_for_each(|c| c.check(skills))
            }
            Component::Stack { children, .. } => children.iter().try_for_each(|c| c.check(skills)),
            Component::Choices { options, chosen, .. } => {
                if options.is_empty() {
                    return Err("choices have no options".into());
                }
                if let Some(twice) = options.iter().enumerate().find_map(|(i, o)| options[..i].contains(o).then_some(o)) {
                    return Err(format!("choices have the option {twice:?} twice"));
                }
                if !chosen.is_empty() {
                    return Err("choices start with nothing chosen: \"chosen\" is filled in once the user picks".into());
                }
                Ok(())
            }
            Component::List { items } => items.iter().try_for_each(|item| match item {
                Item::Component(c) => c.check(skills),
                Item::Text(_) => Ok(()),
            }),
            Component::Image { src, .. } if src.trim().is_empty() => Err("an image has an empty \"src\": give a file path or an http(s) URL".into()),
            _ => Ok(()),
        }
    }

    /// The component at [path] in it: a live ref's children are its snapshot's.
    fn at(&mut self, path: &[usize]) -> Option<&mut Component> {
        path.iter().try_fold(self, |at, &i| match at.shown() {
            Component::Grid { children, .. } | Component::Stack { children, .. } | Component::Card { children, .. } => children.get_mut(i),
            Component::List { items } => match items.get_mut(i)? {
                Item::Component(c) => Some(c),
                Item::Text(_) => None,
            },
            _ => None,
        })
    }

    /// What's drawn for it: its snapshot, if it's a live ref.
    fn shown(&mut self) -> &mut Component {
        match self {
            Component::Ref { snapshot, .. } => snapshot,
            other => other,
        }
    }

    /// Its check, if it can be ticked.
    pub fn checkbox(&self) -> Option<&Check> {
        match self {
            Component::Check(check) | Component::Card { check: Some(check), .. } => Some(check),
            _ => None,
        }
    }

    fn checkbox_mut(&mut self) -> Option<&mut Check> {
        match self {
            Component::Check(check) | Component::Card { check: Some(check), .. } => Some(check),
            _ => None,
        }
    }

    /// It as plain text.
    pub fn text(&self) -> String {
        let fields = |fields: &BTreeMap<String, String>| fields.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>();
        let parts: Vec<String> = match self {
            Component::Text { text } => vec![text.clone()],
            Component::Check(Check { done, text, .. }) => vec![format!("[{}] {text}", if *done { "x" } else { " " })],
            Component::Card { title, subtitle, link, fields: f, tags, body, children, .. } => {
                let mut parts = vec![[title.as_str(), subtitle].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")];
                parts.extend([link.clone(), tags.join(", "), body.clone()]);
                parts.extend(fields(f));
                parts.extend(children.iter().map(Component::text));
                parts
            }
            Component::Grid { children, .. } | Component::Stack { children, .. } => children.iter().map(Component::text).collect(),
            Component::Table { columns, rows } => std::iter::once(columns.join(" | ")).chain(rows.iter().map(|row| row.join(" | "))).collect(),
            Component::List { items } => items.iter().map(|item| match item {
                Item::Text(text) => format!("- {text}"),
                Item::Component(c) => format!("- {}", c.text()),
            }).collect(),
            Component::Fields { fields: f } => fields(f),
            Component::Badge { text, .. } => vec![text.clone()],
            Component::Image { src, alt, caption } => vec![[caption, alt].into_iter().find(|s| !s.is_empty()).unwrap_or(src).clone()],
            Component::Choices { text, options, chosen, .. } => std::iter::once(text.clone()).filter(|t| !t.is_empty())
                .chain(options.iter().enumerate().map(|(i, o)| format!("{}. {o}{}", i + 1, if chosen.contains(o) { " (chosen)" } else { "" })))
                .collect(),
            Component::Ref { snapshot, .. } => vec![snapshot.text()],
            Component::Skeleton => Vec::new(),
        };
        parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_keeps_codex_fields_before_an_incomplete_pair() {
        let Some(Component::Fields { fields }) = preview(r#"{"reply":{"type":"fields","fields":[{"name":"A","value":"B"},{"name":"C"#) else { panic!() };
        assert_eq!(fields["A"], "B");
    }

    fn preview(text: &str) -> Option<Component> {
        draft(text, &[], Path::new("/nonexistent"))
    }

    #[test]
    fn incomplete_strings_and_fences_never_leak_syntax() {
        assert_eq!(preview("~"), None);
        for tail in ["", "\\", "\\u0", "\\ud83d", "\\ud83d\\ude"] {
            let text = format!("```json\n{{\"say\":\"Hello\\nworld{tail}");
            assert_eq!(preview(&text), Some(Component::Text { text: "Hello\nworld".into() }));
        }
        assert_eq!(preview(r#"{"say":"Hi","reply":{"type":"text","text":"Long"#), Some(Component::Text { text: "Long".into() }));
    }

    #[test]
    fn a_type_field_is_data_even_when_it_names_an_atomic_component() {
        for kind in ["image", "choices", "ref"] {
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
        for tail in [r#"{"type":"grid""#, r#"{"type":"stack","children":["#, r#"{"type":"image","src":"photo""#, r#"{"type":"choices","options":["Yes"]"#, r#"{"type":"card""#, r#"{"type":"badge""#] {
            let Some(Component::Stack { children, .. }) = preview(&format!("{start}{tail}")) else { panic!("{tail}") };
            assert_eq!(children.len(), 1);
            assert!(matches!(children[0], Component::Check(_)));
        }
        let Some(Component::Stack { children, .. }) = preview(&format!("{start}{{\"type\":\"image\",\"src\":\"photo\"}}")) else { panic!() };
        assert_eq!(children.len(), 2);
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
        assert_eq!(rows, [["a", "b"], ["c", ""]]);
    }

    fn check_(text: &str) -> Result<Reply, String> {
        check(text, &["/nonexistent".into()], Path::new("/nonexistent"))
    }

    #[test]
    fn an_image_needs_a_src_wherever_it_is() {
        let image = r#"{"type": "image", "src": "~/a.png", "alt": "A cat", "caption": "Mine"}"#;
        for reply in [image.to_string(), format!(r#"{{"type": "stack", "children": [{image}]}}"#),
            format!(r#"{{"type": "card", "title": "T", "children": [{image}]}}"#),
            format!(r#"{{"type": "grid", "children": [{image}]}}"#), format!(r#"{{"type": "list", "items": [{image}]}}"#)] {
            assert!(check_(&format!(r#"{{"reply": {reply}}}"#)).is_ok(), "{reply}");
        }
        assert!(check_(r#"{"reply": {"type": "image", "src": "https://x.org/a.png"}}"#).is_ok());
        assert!(check_(r#"{"reply": {"type": "list", "items": [{"type": "image", "src": " "}]}}"#).unwrap_err().contains("empty \"src\""));
        assert!(check_(r#"{"reply": {"type": "image", "alt": "A"}}"#).is_err());
        assert!(check_(r#"{"reply": {"type": "image", "src": "a.png", "width": 3}}"#).is_err());
        assert_eq!(as_text(&check_(&format!(r#"{{"reply": {image}}}"#)).unwrap().details), "Mine");
    }

    #[test]
    fn on_done_runs_only_a_script_in_a_skills_folder() {
        let builtin = tempfile::tempdir().unwrap();
        let skills = tempfile::tempdir().unwrap();
        std::fs::write(skills.path().join("mark.py"), "").unwrap();
        let script = skills.path().join("mark.py").display().to_string();
        let dirs = [builtin.path().to_path_buf(), skills.path().to_path_buf()];
        assert_eq!(hook(&["sh".into(), script.clone()], &dirs).unwrap().1, skills.path());
        let card = |on_done: serde_json::Value| format!(r#"{{"reply": {{"type": "card", "title": "A", "check": {{"done": false, "on_done": {on_done}}}}}}}"#);

        assert!(check(&card(serde_json::json!(["python3", script])), &dirs, skills.path()).is_ok());
        assert!(check(&card(serde_json::json!([script, "--flag"])), &dirs, skills.path()).is_ok());
        assert!(check(&card(serde_json::json!(["rm", "-rf", "/"])), &dirs, skills.path()).unwrap_err().contains("doesn't run a script in the skills folder"));
        assert!(check(&card(serde_json::json!(["python3", "/etc/passwd"])), &dirs, skills.path()).is_err());
        let undone = format!(r#"{{"reply": {{"type": "check", "on_done": ["python3", "{script}"]}}}}"#);
        assert!(check(&undone, &dirs, skills.path()).unwrap_err().contains("missing field `done`"));
    }

    #[test]
    fn what_can_be_ticked_at_a_path() {
        let details = r#"{"type":"stack","children":[{"type":"check","done":false,"text":"x"},{"type":"grid","children":[
            {"type":"card","title":"A"},{"type":"card","title":"B","check":{"done":false}}]}]}"#;

        assert!(matches!(tickable_at(details, &[1, 1]), Some(Component::Card { title, .. }) if title == "B"));
        assert!(matches!(tickable_at(details, &[0]), Some(Component::Check(_))));
        assert_eq!(tickable_at(details, &[1, 0]), None);
    }

    #[test]
    fn a_ref_is_replaced_by_its_file() {
        let builtin = tempfile::tempdir().unwrap();
        let skills = tempfile::tempdir().unwrap();
        let dirs = [builtin.path().to_path_buf(), skills.path().to_path_buf()];
        let refs = tempfile::tempdir().unwrap();
        let file = |dir: &tempfile::TempDir, name: &str, json: &str| {
            std::fs::write(dir.path().join(name), json).unwrap();
            dir.path().join(name).display().to_string()
        };
        let cards = file(&refs, "cards.json", r#"{"type": "grid", "children": [{"type": "card", "title": "DRW"}]}"#);
        let note = file(&skills, "note.json", r#"{"type": "text", "text": "Hi"}"#);
        let check = |reply: String| check(&format!(r#"{{"reply": {reply}}}"#), &dirs, refs.path());

        let reply = check(format!(r#"{{"type": "stack", "children": [{{"type": "ref", "path": "{note}"}}, {{"type": "ref", "path": "{cards}"}}]}}"#)).unwrap();
        assert_eq!(as_text(&reply.details), "Hi\nDRW");
        std::fs::write(&cards, "{}").unwrap();
        assert!(component(&reply.details).is_some(), "the reply keeps what the file held");

        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(outside.path(), r#"{"type": "text", "text": "x"}"#).unwrap();
        assert!(check(format!(r#"{{"type": "ref", "path": "{}"}}"#, outside.path().display())).unwrap_err().contains("isn't a file in"));
        let nested = file(&refs, "nested.json", &format!(r#"{{"type": "ref", "path": "{note}"}}"#));
        assert!(check(format!(r#"{{"type": "ref", "path": "{nested}"}}"#)).unwrap_err().contains("ref inside a ref's file"));
        let broken = file(&refs, "broken.json", "{");
        assert!(check(format!(r#"{{"type": "ref", "path": "{broken}"}}"#)).unwrap_err().contains("isn't JSON"));
        let bad = file(&refs, "bad.json", r#"{"type": "carousel"}"#);
        assert!(check(format!(r#"{{"type": "ref", "path": "{bad}"}}"#)).unwrap_err().contains("unknown variant `carousel`"));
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
        for reply in [format!(r#"{{"type": "stack", "children": [{{"type": "ref", "path": "{path}", "live": true}}]}}"#),
                      format!(r#"[{{"children": [{{"id": "r", "type": "ref"}}]}}, {{"id": "r", "path": "{path}", "live": true}}]"#)] {
            std::fs::write(&path, r#"{"type": "stack", "children": [{"type": "check", "done": false, "text": "one"}]}"#).unwrap();
            let details = check(&format!(r#"{{"reply": {reply}}}"#), &[], refs.path()).unwrap().details;
            let kept: Value = serde_json::from_str(&details).unwrap();
            assert_eq!((&kept["children"][0]["path"], &kept["children"][0]["live"]), (&Value::from(path.as_str()), &Value::from(true)));
            assert_eq!(as_text(&details), "[ ] one");

            let ticked = set_done(&details, &[0, 0], true).unwrap();
            assert_eq!(as_text(&ticked), "[x] one");
            assert!(matches!(tickable_at(&ticked, &[0, 0]), Some(Component::Check(_))));

            std::fs::write(&path, r#"{"type": "text", "text": "two"}"#).unwrap();
            let held = read(&path, &[], refs.path()).unwrap();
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
        for json in ["{", r#"{"type": "text"}"#, r#"[{"type": "text", "text": "x"}]"#, r#"{"type": "grid", "columns": 9, "children": []}"#,
                     r#"{"type": "skeleton"}"#, &format!(r#"{{"type": "list", "items": [{{"type": "ref", "path": "{path}"}}]}}"#)] {
            std::fs::write(&path, json).unwrap();
            assert!(read(&path, &[], refs.path()).is_err(), "{json}");
        }
        std::fs::write(&path, r#"{"type": "fields", "fields": {"type": "ref"}}"#).unwrap();
        assert!(read(&path, &[], refs.path()).is_ok(), "a field's name is only data");
        for extra in [r#""live": "yes""#, r#""snapshot": {"type": "text", "text": "x"}"#] {
            assert!(check(&format!(r#"{{"reply": {{"type": "ref", "path": "{path}", {extra}}}}}"#), &[], refs.path()).is_err(), "{extra}");
        }
    }

    #[test]
    fn a_flat_reply_is_kept_as_the_nested_one() {
        let nested = check_(r#"{"reply": {"type": "stack", "children": [{"type": "grid", "columns": 2, "children": [{"type": "card", "title": "A", "body": "one"}]}]}}"#);
        let flat = check_(r#"{"reply": [{"children": [{"id": "g", "type": "grid", "columns": 2}]}, {"id": "g", "children": [{"id": "a", "type": "card", "title": "A"}]}, {"id": "a", "body": "one"}]}"#);
        assert_eq!(flat, nested);
        assert!(check_(r#"{"reply": []}"#).unwrap_err().contains("empty"));
        assert!(check_(r#"{"reply": {"type": "stack", "children": [{"id": "a", "type": "text", "text": "x"}]}}"#).is_err(), "ids are a flat reply's");
        assert!(check_(r#"{"say": "Hi", "reply": null}"#).is_ok());
    }

    #[test]
    fn a_flat_reply_the_history_couldnt_read_back_is_refused() {
        let chain = |n: usize| {
            let entries: String = (1..n).map(|i| format!(r#", {{"id": "{i}", "children": [{{"id": "{}", "type": "stack"}}]}}"#, i + 1)).collect();
            check_(&format!(r#"{{"reply": [{{"children": [{{"id": "1", "type": "stack"}}]}}{entries}, {{"id": "{n}", "children": []}}]}}"#))
        };
        assert!(component(&chain(40).unwrap().details).is_some());
        assert_eq!(chain(63).unwrap_err(), tree::TOO_DEEP);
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
        assert_eq!(preview(r#"{"say": "Hi", "reply": ["#), None);
    }

    #[test]
    fn say_alone() {
        assert_eq!(check_(r#"{"say": "Done, Starboy's playing."}"#), Ok(Reply { summary: "Done, Starboy's playing.".into(), details: String::new(), next: String::new(), branch: String::new(), error: None }));
    }

    #[test]
    fn choices_are_answered_once_with_their_options() {
        let details = r#"{"type": "stack", "children": [{"type": "text", "text": "Hi"}, {"type": "choices", "text": "Which boards?", "multiple": true, "options": ["Google", "Meta", "Citadel"]}]}"#;
        let picks = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        let (answered, said) = choose(details, &[1], &picks(&["Google", "Meta"])).unwrap();

        assert_eq!(said, "Which boards? Google, Meta");
        assert!(matches!(tickable(&answered, 1), Component::Choices { chosen, .. } if chosen == picks(&["Google", "Meta"])));
        assert_eq!(choose(&answered, &[1], &picks(&["Citadel"])), None); // already answered
        assert_eq!(choose(details, &[1], &picks(&["Amazon"])), None);
        assert_eq!(choose(details, &[1], &[]), None);
        assert_eq!(choose(details, &[0], &picks(&["Google"])), None);
        let single = r#"{"type": "choices", "options": ["IMAP", "OAuth"]}"#;
        assert_eq!(choose(single, &[], &picks(&["IMAP", "OAuth"])), None);
        assert!(choose(single, &[], &picks(&["IMAP"])).is_some());
    }

    fn tickable(details: &str, i: usize) -> Component {
        match component(details).unwrap() {
            Component::Stack { mut children, .. } => children.swap_remove(i),
            other => other,
        }
    }

    #[test]
    fn an_answer_is_the_option_or_the_question_and_the_options() {
        assert_eq!(answer("Which way?", &["IMAP with an app password".into()]), "IMAP with an app password");
        assert_eq!(answer("Which boards should I add?", &["Google".into(), "Meta".into()]), "Which boards should I add? Google, Meta");
        assert_eq!(answer("", &["Google".into(), "Meta".into()]), "Google, Meta");
    }

    #[test]
    fn choices_need_options_each_once_and_nothing_chosen() {
        assert!(check_(r#"{"reply": {"type": "choices", "options": []}}"#).unwrap_err().contains("no options"));
        assert!(check_(r#"{"reply": {"type": "choices", "options": ["A", "A"]}}"#).unwrap_err().contains("\"A\" twice"));
        assert!(check_(r#"{"reply": {"type": "choices", "options": ["A"], "chosen": ["A"]}}"#).unwrap_err().contains("start with nothing chosen"));
        assert!(check_(r#"{"reply": {"type": "choices", "text": "Which?", "options": ["A", "B"]}}"#).is_ok());
    }

    #[test]
    fn a_branch_is_what_to_carry_on_with() {
        let reply = check_(r#"{"say": "Over there.", "branch": " Discuss selectable options "}"#).unwrap();

        assert_eq!(reply.branch, "Discuss selectable options");
    }

    #[test]
    fn show_is_kept_as_its_json() {
        let reply = check_(r#"```json
{"say": "Two picks.", "reply": {"type": "grid", "children": [{"type": "card", "title": "DRW", "tags": ["quant"]}]}}
```"#).unwrap();

        assert_eq!(reply.summary, "Two picks.");
        assert_eq!(component(&reply.details), Some(Component::Grid { columns: 2, children: vec![Component::Card {
            title: "DRW".into(), check: None, subtitle: String::new(), link: String::new(), fields: BTreeMap::new(), tags: vec!["quant".into()],
            body: String::new(), children: Vec::new() }] }));
    }

    #[test]
    fn what_is_wrong_is_said() {
        assert!(check_("Done, it's playing.").unwrap_err().contains("isn't a valid reply"));
        assert!(check_(r#"{"reply": {"type": "carousel"}}"#).unwrap_err().contains("unknown variant `carousel`"));
        assert!(check_(r#"{"reply": {"type": "card"}}"#).unwrap_err().contains("missing field `title`"));
        assert!(check_(r#"{"say": "Hi", "mood": "happy"}"#).unwrap_err().contains("unknown field `mood`"));
        assert_eq!(check_("{}").unwrap_err(), "it has neither \"say\" nor \"reply\"");
        assert_eq!(check_(r#"{"reply": {"type": "table", "columns": ["a", "b"], "rows": [["1", "2"], ["3"]]}}"#).unwrap_err(),
                   "row 2 of a table has 1 cells, but it has 2 columns");
        assert_eq!(check_(r#"{"reply": {"type": "stack", "children": [{"type": "grid", "columns": 9, "children": []}]}}"#).unwrap_err(),
                   "a grid has 9 columns: give it 1 to 4");
    }

    #[test]
    fn next_is_offered_as_one_line() {
        assert_eq!(check_(r#"{"reply": {"type": "text", "text": "Option A or B."}, "next": "Go with A"}"#).unwrap().next, "Go with A");
        assert!(check_(r#"{"say": "Hi", "next": "one\ntwo"}"#).unwrap_err().contains("one short line"));
    }

    #[test]
    fn list_items_are_text_or_components() {
        assert!(check_(r#"{"reply": {"type": "list", "items": ["one", {"type": "badge", "text": "two", "tone": "good"}]}}"#).is_ok());
    }

    #[test]
    fn a_check_is_ticked_in_the_reply_itself() {
        let details = r#"{"type":"grid","children":[{"type":"card","title":"A"},{"type":"card","title":"B","check":{"done":false}},{"type":"check","done":false}]}"#;

        assert_eq!(set_done(details, &[1], true).as_deref(), Some(concat!(r#"{"type":"grid","columns":2,"children":[{"type":"card","title":"A"},"#,
                   r#"{"type":"card","title":"B","check":{"done":true}},{"type":"check","done":false}]}"#)));
        assert!(set_done(details, &[2], true).unwrap().ends_with(r#"{"type":"check","done":true}]}"#));
        assert_eq!(set_done(details, &[0], true), None); // not tickable
        assert_eq!(set_done(details, &[5], true), None);
    }

    #[test]
    fn as_text_joins_stacked_text_and_table_rows() {
        let details = r#"{"type": "stack", "children": [{"type": "text", "text": "Picks:"}, {"type": "table", "columns": ["Role", "Where"], "rows": [["SWE", "London"]]}]}"#;

        assert_eq!(as_text(details), "Picks:\nRole | Where\nSWE | London");
    }
}
