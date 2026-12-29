//! Subtasks: conversations started from another (its parent) to run in the background, by Saambha or a named
//! agent, whose replies go back to that parent. Kept in a file, so a subtask can be carried on after a restart.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::kept_map::KeptMap;

pub struct Subtasks {
    /// Each subtask's conversation's parent.
    parents: KeptMap,
}

impl Subtasks {
    pub fn new(path: PathBuf) -> Subtasks {
        Subtasks { parents: KeptMap::new(path) }
    }

    /// Takes in the parents of the subtasks in [tasks], the agents' tasks file, which kept its own until
    /// they were all kept here: without them those subtasks couldn't be told from standalone conversations.
    pub fn adopt(&self, tasks: &Path) {
        let kept: HashMap<String, serde_json::Value> = std::fs::read_to_string(tasks).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        for (conversation, task) in kept {
            if let Some(parent) = task["parent"].as_str().filter(|_| self.parent(&conversation).is_none()) {
                self.start(&conversation, parent);
            }
        }
    }

    /// [conversation] is a subtask of [parent].
    pub fn start(&self, conversation: &str, parent: &str) {
        self.parents.insert(conversation, parent.into());
    }

    /// The parent of [conversation], if it's a subtask.
    pub fn parent(&self, conversation: &str) -> Option<String> {
        self.parents.get(conversation)
    }

    /// Every subtask's parent, by its conversation.
    pub fn parents(&self) -> HashMap<String, String> {
        self.parents.all()
    }
}

/// The conversations of the subtasks started from [roots], however deep (one started by another counts
/// too), by [parents]: each subtask's conversation and the one that started it.
pub fn started_from(roots: &[String], parents: &HashMap<String, String>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut from: Vec<&str> = roots.iter().map(String::as_str).collect();
    while let Some(parent) = from.pop() {
        for (conversation, _) in parents.iter().filter(|(_, p)| p.as_str() == parent) {
            if !found.contains(conversation) {
                found.push(conversation.clone());
                from.push(conversation);
            }
        }
    }
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_subtasks_started_from_conversations_include_those_they_started() {
        let parents = [("a", "run"), ("b", "a"), ("c", "chat"), ("d", "c")]
            .map(|(task, parent)| (task.to_string(), parent.to_string())).into();

        assert_eq!(started_from(&["run".into()], &parents), ["a", "b"]);
        assert!(started_from(&["other".into()], &parents).is_empty());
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

    // SUBTASK-4, CHAT-19
    #[test]
    fn the_parents_an_agents_tasks_file_kept_are_taken_in() {
        let dir = tempfile::tempdir().unwrap();
        let tasks = dir.path().join("tasks.json");
        std::fs::write(&tasks, r#"{"a": {"agent": "coder", "parent": "chat"}, "b": {"agent": "coder", "parent": "old"}, "c": {"agent": "coder"}}"#).unwrap();
        let subtasks = Subtasks::new(dir.path().join("subtasks.json"));
        subtasks.start("b", "kept");

        subtasks.adopt(&tasks);

        assert_eq!(subtasks.parents(), HashMap::from([("a".to_string(), "chat".to_string()), ("b".to_string(), "kept".to_string())]));
    }
}
