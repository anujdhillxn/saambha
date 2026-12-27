//! Each artifact's own conversation (specs/artifacts.md, ART-14), by its slug, kept in a file so it's carried on
//! after a restart; and the artifact the chat has open, which what's said there is about.

use std::path::PathBuf;
use std::sync::Mutex;

use crate::kept_map::KeptMap;

pub struct ArtifactChats {
    conversations: KeptMap,
    /// The slug of the artifact open and the version viewed, if it's an older one.
    viewed: Mutex<Option<(String, i64)>>,
}

impl ArtifactChats {
    pub fn new(path: PathBuf) -> ArtifactChats {
        ArtifactChats { conversations: KeptMap::new(path), viewed: Mutex::default() }
    }

    /// The conversation of the artifact [slug], whose id is what [make] makes if it has none yet.
    pub fn conversation(&self, slug: &str, make: impl FnOnce() -> String) -> String {
        self.conversations.get_or_insert(slug, make)
    }

    pub fn is_of(&self, conversation: &str, slug: &str) -> bool {
        self.conversations.get(slug).as_deref() == Some(conversation)
    }

    pub fn slug(&self, conversation: &str) -> Option<String> {
        self.conversations.all().into_iter().find(|(_, of)| of == conversation).map(|(slug, _)| slug)
    }

    pub fn remove(&self, slug: &str) -> Option<String> {
        self.conversations.remove(slug)
    }

    /// The chat shows [older], an artifact at an older version than its latest, or none that is.
    pub fn view(&self, older: Option<(String, i64)>) {
        *self.viewed.lock().unwrap() = older;
    }

    /// The version of the artifact [slug] the chat shows, if it's an older one.
    pub fn viewed(&self, slug: &str) -> Option<i64> {
        self.viewed.lock().unwrap().as_ref().filter(|(viewed, _)| viewed == slug).map(|(_, version)| *version)
    }
}
