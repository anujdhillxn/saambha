//! Each artifact's conversations (specs/artifacts.md, ART-14, ART-17), by its slug. Kept in a file, so they're
//! carried on after a restart.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::kept_map::KeptMap;

/// An artifact's conversations.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chats {
    /// The latest last. There's always one.
    pub owned: Vec<String>,
    /// The one the chat beside the artifact shows, or last did.
    pub selected: String,
}

impl Chats {
    fn new(conversation: String) -> Chats {
        Chats { owned: vec![conversation.clone()], selected: conversation }
    }

    pub fn owns(&self, conversation: &str) -> bool {
        self.owned.iter().any(|owned| owned == conversation)
    }
}

/// An artifact as the chat shows it, which what's sent beside it is about.
#[derive(Clone, Debug, PartialEq)]
pub struct Viewed {
    pub slug: String,
    /// None: its latest.
    pub version: Option<i64>,
}

pub struct ArtifactChats(KeptMap<Chats>);

impl ArtifactChats {
    pub fn new(path: PathBuf) -> ArtifactChats {
        ArtifactChats(KeptMap::new(path))
    }

    /// The conversations of the artifact [slug]: if it has none yet, one whose id is what [make] makes.
    pub fn of(&self, slug: &str, make: impl FnOnce() -> String) -> Chats {
        self.0.get_or_insert(slug, || Chats::new(make()))
    }

    pub fn has(&self, slug: &str, conversation: &str) -> bool {
        self.0.get(slug).is_some_and(|chats| chats.owns(conversation))
    }

    pub fn owner(&self, conversation: &str) -> Option<String> {
        self.0.all().into_iter().find(|(_, chats)| chats.owns(conversation)).map(|(slug, _)| slug)
    }

    /// Every artifact's conversations, by its slug.
    pub fn all(&self) -> HashMap<String, Chats> {
        self.0.all()
    }

    /// All the artifacts' conversations.
    pub fn owned(&self) -> HashSet<String> {
        self.0.all().into_values().flat_map(|chats| chats.owned).collect()
    }

    pub fn select(&self, slug: &str, conversation: &str) {
        self.0.change(slug, |chats| chats.selected = conversation.into());
    }

    pub fn add(&self, slug: &str, conversation: &str) {
        self.0.change(slug, |chats| {
            chats.owned.push(conversation.into());
            chats.selected = conversation.into();
        });
    }

    pub fn remove(&self, slug: &str) -> Option<Chats> {
        self.0.remove(slug)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ART-14
    #[test]
    fn its_conversations_and_the_one_selected_are_kept_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.json");
        let chats = ArtifactChats::new(path.clone());
        assert_eq!(chats.of("a", || "a1".into()).selected, "a1");
        chats.add("a", "a2");
        chats.select("a", "a1");

        let chats = ArtifactChats::new(path);

        assert_eq!(chats.of("a", || unreachable!()), Chats { owned: vec!["a1".into(), "a2".into()], selected: "a1".into() });
        assert_eq!((chats.owner("a2").as_deref(), chats.owner("mine")), (Some("a"), None));
        assert_eq!(chats.owned(), HashSet::from(["a1".to_string(), "a2".into()]));
        assert!(chats.has("a", "a2") && !chats.has("a", "mine") && !chats.has("b", "a1"));
    }
}
