//! The harness, model and effort kept across restarts: the default picks for new conversations, and
//! what each conversation runs with (which it goes back to when opened). Kept in a file of Saambha's
//! own, so the settings in .env are only the defaults when unset there.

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
    /// By conversation.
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

    /// What [conversation] runs with.
    pub fn conversation(&self, conversation: &str) -> Option<Picks> {
        self.kept.lock().unwrap().conversations.get(conversation).cloned()
    }

    /// New conversations start in [harness], with [model] (kept as its model).
    pub fn set_harness(&self, harness: &str, model: &str) {
        self.change(|kept| {
            kept.harness = Some(harness.into());
            kept.models.insert(harness.into(), model.into());
        });
    }

    /// New conversations in [harness] start with [model].
    pub fn set_model(&self, harness: &str, model: &str) {
        self.change(|kept| {
            kept.models.insert(harness.into(), model.into());
        });
    }

    /// New conversations start at [effort].
    pub fn set_effort(&self, effort: &str) {
        self.change(|kept| kept.effort = Some(effort.into()));
    }

    /// [conversation] ran with [picks].
    pub fn ran(&self, conversation: &str, picks: &Picks) {
        self.change(|kept| {
            kept.conversations.insert(conversation.into(), picks.clone());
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
    fn defaults_and_conversation_picks_are_read_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saambha/preferences.json");
        let preferences = Preferences::new(path.clone());
        assert_eq!((preferences.harness(), preferences.effort(), preferences.model("agy")), (None, None, None));

        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"harness":"claude","effort":"low","models":{"agy":"gemini","claude":"opus"}}"#).unwrap();
        let preferences = Preferences::new(path.clone());
        preferences.ran("s1", &picks("agy", "gemini", "high"));

        let again = Preferences::new(path);
        assert_eq!((again.harness(), again.effort()), (Some("claude".into()), Some("low".into())));
        assert_eq!((again.model("agy"), again.model("claude")), (Some("gemini".into()), Some("opus".into())));
        assert_eq!(again.conversation("s1"), Some(picks("agy", "gemini", "high")));
    }

    #[test]
    fn a_conversation_keeps_its_latest_picks_and_a_branch_takes_them() {
        let dir = tempfile::tempdir().unwrap();
        let preferences = Preferences::new(dir.path().join("preferences.json"));
        preferences.ran("s1", &picks("claude", "opus", "low"));

        preferences.ran("s1", &picks("agy", "gemini", "low"));
        preferences.branch("s1", "s2");

        assert_eq!(preferences.conversation("s2"), Some(picks("agy", "gemini", "low")));
        assert_eq!(preferences.conversation("s3"), None);
    }

    #[test]
    fn default_picks_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let preferences = Preferences::new(path.clone());

        preferences.set_harness("agy", "gemini");
        preferences.set_model("claude", "opus");
        preferences.set_effort("high");

        let again = Preferences::new(path);
        assert_eq!((again.harness(), again.effort()), (Some("agy".into()), Some("high".into())));
        assert_eq!((again.model("agy"), again.model("claude")), (Some("gemini".into()), Some("opus".into())));
    }

    #[test]
    fn a_broken_file_starts_afresh() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        std::fs::write(&path, "{nope").unwrap();

        assert_eq!(Preferences::new(path).harness(), None);
    }
}
