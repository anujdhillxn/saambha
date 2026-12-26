//! The agent's reply: one JSON document, {"say": "...", "reply": <component>, "next": "..."}. "say" is spoken
//! aloud (spoken requests only); "reply" is drawn in the chat from json_blocks's standard components, nested
//! or as a flat list; "next" is what the user would likely send next, offered in the empty command
//! field; "branch", a message to carry on with in a copy of the conversation, which then opens (see
//! Services::branch). Markdown is only ever the text of a component, never the reply itself. Any component
//! can be a ref to a JSON file a script wrote, followed as it changes if it's live. A reply that isn't valid
//! is sent back to the agent with what's wrong (see check).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use json_blocks::{Component, Registered, Rules, partial, saved};
use serde::{Deserialize, Serialize};

use crate::refs;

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

/// The longest "next": it's one line in the command field.
const MAX_NEXT_CHARS: usize = 200;

/// What a reply's components can point to: refs' files in one of [skills] (the skills folders) or [refs_dir], and
/// scripts in one of [skills] as an on_done; and the [actions] they can trigger.
pub fn rules(skills: &[PathBuf], refs_dir: &Path, actions: Registered) -> Rules {
    let resolve = refs::resolver(refs::folders(skills, refs_dir));
    let skills = skills.to_vec();
    Rules { resolve, on_done: Arc::new(move |command| hook(command, &skills).map(|_| ())), actions }
}

/// What the chat can show of the reply so far.
pub(crate) fn draft(text: &str, rules: &Rules) -> Option<Component> {
    let mut written = partial::close(unfenced(text.trim()), "reply")?;
    if let Some(reply) = written.object.get_mut("reply").filter(|r| !r.is_null()) {
        return partial::draft(reply.take(), written.unfinished, rules);
    }
    let say = written.object["say"].as_str()?;
    (!say.trim().is_empty()).then(|| Component::Text { text: say.into() })
}

/// [text] as the agent wrote it, if it's a valid reply, else what's wrong with it, to tell the agent. A
/// ```json fence around it is let through.
pub fn check(text: &str, rules: &Rules) -> Result<Reply, String> {
    let json = unfenced(text.trim());
    let mut document: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("it isn't a valid reply: {e}"))?;
    if let Some(reply) = document.get_mut("reply").filter(|reply| !reply.is_null()) {
        *reply = json_blocks::assemble(reply.take(), "reply", rules)?;
    }
    let document: Document = serde_json::from_value(document).map_err(|e| format!("it isn't a valid reply: {e}"))?;
    if document.say.is_empty() && document.reply.is_none() {
        return Err("it has neither \"say\" nor \"reply\"".into());
    }
    if document.next.contains('\n') || document.next.chars().count() > MAX_NEXT_CHARS {
        return Err("\"next\" is one short line: the command the user would likely send next".into());
    }
    let details = document.reply.as_ref().map(|reply| {
        reply.validate(rules)?;
        saved::to_json(reply)
    }).transpose()?.unwrap_or_default();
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

fn unfenced(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("```") else { return text };
    let rest = rest.strip_prefix("json").unwrap_or(rest);
    rest.trim().strip_suffix("```").unwrap_or(rest).trim()
}

#[cfg(test)]
mod tests {
    use json_blocks::ActionRegistry;

    use super::*;

    fn preview(text: &str) -> Option<Component> {
        draft(text, &rules(&[], Path::new("/nonexistent"), Arc::new(ActionRegistry::default)))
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

    fn check_(text: &str) -> Result<Reply, String> {
        check(text, &rules(&["/nonexistent".into()], Path::new("/nonexistent"), Arc::new(ActionRegistry::default)))
    }

    #[test]
    fn on_done_runs_only_a_script_in_a_skills_folder() {
        let builtin = tempfile::tempdir().unwrap();
        let skills = tempfile::tempdir().unwrap();
        std::fs::write(skills.path().join("mark.py"), "").unwrap();
        let script = skills.path().join("mark.py").display().to_string();
        let dirs = [builtin.path().to_path_buf(), skills.path().to_path_buf()];
        assert_eq!(hook(&["sh".into(), script.clone()], &dirs).unwrap().1, skills.path());
        let rules = rules(&dirs, skills.path(), Arc::new(ActionRegistry::default));
        let card = |on_done: serde_json::Value| format!(r#"{{"reply": {{"type": "card", "title": "A", "check": {{"done": false, "on_done": {on_done}}}}}}}"#);

        assert!(check(&card(serde_json::json!(["python3", script])), &rules).is_ok());
        assert!(check(&card(serde_json::json!([script, "--flag"])), &rules).is_ok());
        assert!(check(&card(serde_json::json!(["rm", "-rf", "/"])), &rules).unwrap_err().contains("doesn't run a script in the skills folder"));
        assert!(check(&card(serde_json::json!(["python3", "/etc/passwd"])), &rules).is_err());
        let undone = format!(r#"{{"reply": {{"type": "check", "on_done": ["python3", "{script}"]}}}}"#);
        assert!(check(&undone, &rules).unwrap_err().contains("missing field `done`"));
    }

    #[test]
    fn a_ref_is_to_a_file_in_a_skills_folder_or_the_refs_folder() {
        let folders = [(); 3].map(|()| tempfile::tempdir().unwrap());
        let [refs, skills, outside] = &folders;
        let rules = rules(&[skills.path().into()], refs.path(), Arc::new(ActionRegistry::default));
        for (folder, allowed) in [(refs, true), (skills, true), (outside, false)] {
            let file = folder.path().join("note.json");
            std::fs::write(&file, r#"{"type": "text", "text": "Hi"}"#).unwrap();
            let reply = check(&serde_json::json!({"reply": {"type": "ref", "path": file}}).to_string(), &rules);
            assert_eq!(reply.is_ok(), allowed, "{reply:?}");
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
    fn say_alone() {
        assert_eq!(check_(r#"{"say": "Done, Starboy's playing."}"#), Ok(Reply { summary: "Done, Starboy's playing.".into(), details: String::new(), next: String::new(), branch: String::new(), error: None }));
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
        assert_eq!(reply.details, r#"{"type":"grid","columns":2,"children":[{"type":"card","title":"DRW","tags":["quant"]}]}"#);
    }

    #[test]
    fn what_is_wrong_is_said() {
        assert!(check_("Done, it's playing.").unwrap_err().contains("isn't a valid reply"));
        assert!(check_(r#"{"reply": {"type": "carousel"}}"#).unwrap_err().contains("unknown variant `carousel`"));
        assert!(check_(r#"{"reply": {"type": "card"}}"#).unwrap_err().contains("missing field `title`"));
        assert!(check_(r#"{"say": "Hi", "mood": "happy"}"#).unwrap_err().contains("unknown field `mood`"));
        assert_eq!(check_("{}").unwrap_err(), "it has neither \"say\" nor \"reply\"");
        assert_eq!(check_(r#"{"reply": {"type": "stack", "children": [{"type": "grid", "columns": 9, "children": []}]}}"#).unwrap_err(),
                   "a grid has 9 columns: give it 1 to 4");
    }

    #[test]
    fn next_is_offered_as_one_line() {
        assert_eq!(check_(r#"{"reply": {"type": "text", "text": "Option A or B."}, "next": "Go with A"}"#).unwrap().next, "Go with A");
        assert!(check_(r#"{"say": "Hi", "next": "one\ntwo"}"#).unwrap_err().contains("one short line"));
    }
}
