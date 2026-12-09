//! The harness, model and effort picked in the chat: the last picked, which new conversations start
//! with, and what each conversation last ran with, which it goes back to when opened. Kept in a file of
//! Saambha's own, so the settings in .env are only the defaults before anything is picked.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// What a command runs with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Picks {
    pub harness: String,
    pub model: String,
    pub effort: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    harness: Option<String>,
    effort: Option<String>,
    /// Each harness's model.
    #[serde(default)]
    models: BTreeMap<String, String>,
    /// By session (see history::Conversation).
    #[serde(default)]
    conversations: BTreeMap<String, Picks>,
}

pub struct Preferences {
    path: PathBuf,
    kept: Mutex<Kept>,
}

impl Preferences {
    /// Those kept at [path]: none if there's no file there yet.
    pub fn new(path: PathBuf) -> Preferences {
        let kept = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("Can't read the preferences in {}, starting afresh: {e}", path.display());
                Kept::default()
            }),
            Err(_) => Kept::default(),
        };
        Preferences { path, kept: Mutex::new(kept) }
    }

    pub fn harness(&self) -> Option<String> {
        self.kept.lock().unwrap().harness.clone()
    }

    pub fn effort(&self) -> Option<String> {
        self.kept.lock().unwrap().effort.clone()
    }

    /// The model last picked for [harness].
    pub fn model(&self, harness: &str) -> Option<String> {
        self.kept.lock().unwrap().models.get(harness).cloned()
    }

    /// Picked in the chat: what new conversations start with.
    pub fn pick(&self, picks: &Picks) {
        self.change(|kept| {
            kept.harness = Some(picks.harness.clone());
            kept.effort = Some(picks.effort.clone());
            kept.models.insert(picks.harness.clone(), picks.model.clone());
        });
    }

    /// What the conversation of [session] last ran with.
    pub fn conversation(&self, session: &str) -> Option<Picks> {
        self.kept.lock().unwrap().conversations.get(session).cloned()
    }

    /// The conversation of [session] ran with [picks], in place of [was] (the session it had before a
    /// handoff), if any.
    pub fn ran(&self, session: &str, picks: &Picks, was: Option<&str>) {
        self.change(|kept| {
            if let Some(was) = was {
                kept.conversations.remove(was);
            }
            kept.conversations.insert(session.into(), picks.clone());
        });
    }

    /// The conversation [to], branched from [from], runs with what that does.
    pub fn branch(&self, from: &str, to: &str) {
        self.change(|kept| {
            if let Some(picks) = kept.conversations.get(from).cloned() {
                kept.conversations.insert(to.into(), picks);
            }
        });
    }

    fn change(&self, change: impl FnOnce(&mut Kept)) {
        let mut kept = self.kept.lock().unwrap();
        change(&mut kept);
        let written = self.path.parent().map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&self.path, serde_json::to_string_pretty(&*kept).expect("plain data")));
        if let Err(e) = written {
            log::error!("Can't keep the preferences in {}: {e}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picks(harness: &str, model: &str, effort: &str) -> Picks {
        Picks { harness: harness.into(), model: model.into(), effort: effort.into() }
    }

    #[test]
    fn picks_are_kept_for_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saambha/preferences.json");
        let preferences = Preferences::new(path.clone());
        assert_eq!((preferences.harness(), preferences.effort(), preferences.model("agy")), (None, None, None));

        preferences.pick(&picks("agy", "gemini", "high"));
        preferences.pick(&picks("claude", "opus", "low"));
        preferences.ran("s1", &picks("agy", "gemini", "high"), None);

        let again = Preferences::new(path);
        assert_eq!((again.harness(), again.effort()), (Some("claude".into()), Some("low".into())));
        assert_eq!((again.model("agy"), again.model("claude")), (Some("gemini".into()), Some("opus".into())));
        assert_eq!(again.conversation("s1"), Some(picks("agy", "gemini", "high")));
    }

    #[test]
    fn a_conversation_keeps_its_picks_through_a_handoff_and_a_branch() {
        let dir = tempfile::tempdir().unwrap();
        let preferences = Preferences::new(dir.path().join("preferences.json"));
        preferences.ran("s1", &picks("claude", "opus", "low"), None);

        preferences.ran("s2", &picks("agy", "gemini", "low"), Some("s1"));
        preferences.branch("s2", "s3");

        assert_eq!(preferences.conversation("s1"), None);
        assert_eq!(preferences.conversation("s3"), Some(picks("agy", "gemini", "low")));
    }

    #[test]
    fn a_broken_file_starts_afresh() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        std::fs::write(&path, "{nope").unwrap();

        assert_eq!(Preferences::new(path).harness(), None);
    }
}
