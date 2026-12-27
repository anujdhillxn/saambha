//! Each artifact's conversations (specs/artifacts.md, ART-14, ART-17), by its slug: its own, and those linked to it
//! from the others. Kept in a file, so they're carried on after a restart.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::kept_map::KeptMap;

/// An artifact's conversations, the first of each kind first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chats {
    /// There's always one.
    pub owned: Vec<String>,
    pub linked: Vec<String>,
    /// The one the chat beside the artifact shows, or last did.
    pub selected: String,
}

impl Chats {
    fn new(conversation: String) -> Chats {
        Chats { owned: vec![conversation.clone()], linked: Vec::new(), selected: conversation }
    }

    pub fn owns(&self, conversation: &str) -> bool {
        self.owned.iter().any(|owned| owned == conversation)
    }

    pub fn links(&self, conversation: &str) -> bool {
        self.linked.iter().any(|linked| linked == conversation)
    }

    pub fn latest_owned(&self) -> &str {
        self.owned.last().expect("an artifact has a conversation of its own")
    }

    fn unlink(&mut self, conversation: &str) {
        self.linked.retain(|linked| linked != conversation);
        if self.selected == conversation {
            self.selected = self.latest_owned().into();
        }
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
        self.0.get(slug).is_some_and(|chats| chats.owns(conversation) || chats.links(conversation))
    }

    pub fn owner(&self, conversation: &str) -> Option<String> {
        self.0.all().into_iter().find(|(_, chats)| chats.owns(conversation)).map(|(slug, _)| slug)
    }

    /// Every artifact's conversations, by its slug.
    pub fn all(&self) -> HashMap<String, Chats> {
        self.0.all()
    }

    /// Every artifact's own conversations.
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

    pub fn link(&self, slug: &str, conversation: &str) {
        self.0.change(slug, |chats| {
            if !chats.links(conversation) {
                chats.linked.push(conversation.into());
            }
            chats.selected = conversation.into();
        });
    }

    /// Unlinks [conversation] from the artifact [slug], which then has its latest own selected if it was.
    pub fn unlink(&self, slug: &str, conversation: &str) {
        self.0.change(slug, |chats| chats.unlink(conversation));
    }

    pub fn unlink_all(&self, conversation: &str) {
        for slug in self.0.all().into_iter().filter(|(_, chats)| chats.links(conversation)).map(|(slug, _)| slug) {
            self.unlink(&slug, conversation);
        }
    }

    pub fn remove(&self, slug: &str) -> Option<Chats> {
        self.0.remove(slug)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ART-14, ART-17
    #[test]
    fn its_conversations_and_the_one_selected_are_kept_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.json");
        let chats = ArtifactChats::new(path.clone());
        assert_eq!(chats.of("a", || "a1".into()).selected, "a1");
        chats.add("a", "a2");
        chats.link("a", "mine");
        chats.link("a", "mine");
        chats.select("a", "a1");

        let chats = ArtifactChats::new(path);

        assert_eq!(chats.of("a", || unreachable!()), Chats { owned: vec!["a1".into(), "a2".into()], linked: vec!["mine".into()], selected: "a1".into() });
        assert_eq!((chats.owner("a2").as_deref(), chats.owner("mine")), (Some("a"), None));
        assert_eq!(chats.owned(), HashSet::from(["a1".to_string(), "a2".into()]));
        assert!(chats.has("a", "a2") && chats.has("a", "mine") && !chats.has("a", "other") && !chats.has("b", "a1"));
    }

    // ART-17
    #[test]
    fn unlinking_selects_another_only_if_it_was_selected() {
        let dir = tempfile::tempdir().unwrap();
        let chats = ArtifactChats::new(dir.path().join("chats.json"));
        for slug in ["a", "b"] {
            chats.of(slug, || format!("{slug}1"));
            chats.link(slug, "mine");
        }
        chats.link("a", "other");

        chats.unlink("a", "mine");
        assert_eq!(chats.of("a", || unreachable!()), Chats { owned: vec!["a1".into()], linked: vec!["other".into()], selected: "other".into() });
        assert!(chats.has("b", "mine"));

        chats.unlink_all("mine");
        assert_eq!(chats.of("b", || unreachable!()), Chats::new("b1".into()));
    }
}
