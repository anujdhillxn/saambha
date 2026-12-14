//! Plain subtasks: conversations main Saambha starts from another (its parent) to run in the background,
//! whose replies go back to that parent. Kept in a file, so a subtask can be continued after a restart.
//! The agents' tasks are subtasks too, kept with their workspaces by agents::team. And the request
//! `saambha subtask` makes to start either.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub struct Subtasks {
    path: PathBuf,
    /// Each subtask's conversation's parent.
    parents: Mutex<HashMap<String, String>>,
}

impl Subtasks {
    /// Those kept at [path]: none if there's no file there yet.
    pub fn new(path: PathBuf) -> Subtasks {
        let parents = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        Subtasks { path, parents: Mutex::new(parents) }
    }

    /// [conversation] is a subtask of [parent].
    pub fn start(&self, conversation: &str, parent: &str) {
        let mut parents = self.parents.lock().unwrap();
        parents.insert(conversation.into(), parent.into());
        let written = self.path.parent().map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&self.path, serde_json::to_string_pretty(&*parents).expect("plain data")));
        if let Err(e) = written {
            log::error!("Can't keep the subtasks in {}: {e}", self.path.display());
        }
    }

    /// The parent of [conversation], if it's a plain subtask.
    pub fn parent(&self, conversation: &str) -> Option<String> {
        self.parents.lock().unwrap().get(conversation).cloned()
    }

    /// Every plain subtask's parent, by its conversation.
    pub fn parents(&self) -> HashMap<String, String> {
        self.parents.lock().unwrap().clone()
    }
}

/// The flags `saambha subtask` takes before its task, each the field of the request it sets.
const FLAGS: [&str; 4] = ["agent", "harness", "model", "effort"];

/// The request `saambha subtask [--agent <name>] [--harness <h>] [--model <m>] [--effort <e>] <task>`
/// ([args], after "subtask") makes for [parent].
pub fn request(args: &[String], parent: &str) -> Result<serde_json::Value, String> {
    let mut request = serde_json::json!({ "parent": parent });
    let mut rest = args;
    while let Some(flag) = rest.first().and_then(|arg| arg.strip_prefix("--")) {
        let field = FLAGS.iter().find(|f| **f == flag).ok_or_else(|| format!("there's no flag --{flag}: there are --{}", FLAGS.join(", --")))?;
        let value = rest.get(1).ok_or_else(|| format!("--{flag} needs a value"))?;
        request[*field] = value.as_str().into();
        rest = &rest[2..];
    }
    if rest.is_empty() {
        return Err("say what the subtask is".into());
    }
    request["text"] = rest.join(" ").into();
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split(' ').map(String::from).collect()
    }

    // SUBTASK-1
    #[test]
    fn the_flags_before_the_task_set_its_request() {
        assert_eq!(request(&args("--harness claude --effort low Look it up"), "p").unwrap(),
                   serde_json::json!({"parent": "p", "harness": "claude", "effort": "low", "text": "Look it up"}));
        assert_eq!(request(&args("--agent saambha-code Fix --model x"), "p").unwrap(),
                   serde_json::json!({"parent": "p", "agent": "saambha-code", "text": "Fix --model x"}));
        assert!(request(&args("--colour red Paint"), "p").is_err());
        assert!(request(&args("--agent"), "p").is_err());
        assert!(request(&args("--agent saambha-code"), "p").is_err());
    }

    #[test]
    fn subtasks_are_kept_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep/subtasks.json");
        Subtasks::new(path.clone()).start("child", "parent");
        let kept = Subtasks::new(path);
        assert_eq!(kept.parent("child").as_deref(), Some("parent"));
        assert_eq!(kept.parent("parent"), None);
        assert_eq!(kept.parents(), HashMap::from([("child".to_string(), "parent".to_string())]));
    }
}
