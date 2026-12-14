//! The harness, model and effort kept across restarts: the default picks for new conversations, and
//! what each conversation runs with (which it goes back to when opened); and the share of the context
//! past which conversations are compacted. Kept in a file of Saambha's
//! own, so the settings in .env are only the defaults when unset there.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

/// What a command runs with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Picks {
    pub harness: String,
    pub model: String,
    pub effort: String,
}

/// Desktop audio overrides. Empty names follow the system devices and the configured Piper voice.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
pub struct Voice {
    pub disabled: bool,
    pub microphone: String,
    pub speaker: String,
    pub model: Option<PathBuf>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Kept {
    harness: Option<String>,
    effort: Option<String>,
    auto_compact: Option<f64>,
    /// Each harness's model.
    #[serde(default)]
    models: BTreeMap<String, String>,
    #[serde(default)]
    setup: Vec<Picks>,
    #[serde(default)]
    hidden: BTreeSet<String>,
    #[serde(default)]
    voice: Voice,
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

    pub fn voice(&self) -> Voice {
        self.kept.lock().unwrap().voice.clone()
    }

    pub fn update_voice(&self, update: impl FnOnce(&mut Voice)) {
        self.change(|kept| update(&mut kept.voice));
    }

    pub(super) fn offered(&self, name: &str) -> bool {
        !self.kept.lock().unwrap().hidden.contains(name)
    }

    pub(super) fn offer(&self, name: &str, enabled: bool) {
        self.change(|kept| {
            if enabled { kept.hidden.remove(name); } else { kept.hidden.insert(name.into()); }
        });
    }

    pub(super) fn setup(&self) -> Vec<Picks> {
        self.kept.lock().unwrap().setup.clone()
    }

    pub(super) fn finish_setup(&self, picks: &Picks, selected: &[Picks], ready: &[Picks], hidden: BTreeSet<String>) -> std::io::Result<()> {
        let mut kept = self.kept.lock().unwrap();
        let mut next = kept.clone();
        next.harness = Some(picks.harness.clone());
        next.effort = Some(picks.effort.clone());
        next.setup = selected.to_vec();
        next.hidden = hidden;
        for pick in ready {
            next.models.insert(pick.harness.clone(), pick.model.clone());
        }
        let dir = self.path.parent().unwrap_or_else(|| std::path::Path::new("."));
        std::fs::create_dir_all(dir)?;
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&file, &next)?;
        file.persist(&self.path)?;
        *kept = next;
        Ok(())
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

    /// What each conversation runs with in the harness [fallback] names: what it's kept, or [fallback]
    /// for one kept for another harness or not at all.
    pub fn picked(self: &Arc<Self>, fallback: Picks) -> crate::agent::Picked {
        let preferences = self.clone();
        Arc::new(move |conversation| preferences.conversation(conversation).filter(|picks| picks.harness == fallback.harness)
            .unwrap_or_else(|| fallback.clone()))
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

    fn auto_compact(&self) -> Option<f64> {
        self.kept.lock().unwrap().auto_compact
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

/// The share of the model's context a conversation may fill before it's compacted, the same for every
/// conversation and harness: the one picked last, else the default.
pub struct AutoCompact {
    preferences: Arc<Preferences>,
    default: f64,
}

impl AutoCompact {
    /// The shares that can be picked.
    pub const RANGE: std::ops::RangeInclusive<f64> = 0.10..=0.95;

    pub fn new(preferences: Arc<Preferences>, default: f64) -> AutoCompact {
        AutoCompact { preferences, default }
    }

    pub fn get(&self) -> f64 {
        Self::clamp(self.preferences.auto_compact().unwrap_or(self.default))
    }

    /// Picks [share], brought into [RANGE], and keeps it.
    pub fn set(&self, share: f64) {
        self.preferences.change(|kept| kept.auto_compact = Some(Self::clamp(share)));
    }

    pub fn clamp(share: f64) -> f64 {
        share.clamp(*Self::RANGE.start(), *Self::RANGE.end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picks(harness: &str, model: &str, effort: &str) -> Picks {
        Picks { harness: harness.into(), model: model.into(), effort: effort.into() }
    }

    #[test]
    fn each_conversation_runs_with_what_it_kept_for_the_harness() {
        let dir = tempfile::tempdir().unwrap();
        let preferences = Arc::new(Preferences::new(dir.path().join("preferences.json")));
        let picked = preferences.picked(picks("claude", "haiku", "low"));
        preferences.ran("s1", &picks("claude", "opus", "high"));
        preferences.ran("s2", &picks("agy", "gemini", "high"));

        assert_eq!(picked("s1"), picks("claude", "opus", "high"));
        assert_eq!(picked("s2"), picks("claude", "haiku", "low"));
        assert_eq!(picked("s3"), picks("claude", "haiku", "low"));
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
    fn a_conversation_keeps_its_latest_picks() {
        let dir = tempfile::tempdir().unwrap();
        let preferences = Preferences::new(dir.path().join("preferences.json"));
        preferences.ran("s1", &picks("claude", "opus", "low"));

        preferences.ran("s1", &picks("agy", "gemini", "low"));

        assert_eq!(preferences.conversation("s1"), Some(picks("agy", "gemini", "low")));
        assert_eq!(preferences.conversation("s2"), None);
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

    #[test]
    fn auto_compact_is_the_default_until_picked_then_kept_within_its_range() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let auto_compact = AutoCompact::new(Arc::new(Preferences::new(path.clone())), 0.75);
        assert_eq!(auto_compact.get(), 0.75);

        auto_compact.set(0.4);
        assert_eq!(auto_compact.get(), 0.4);
        let again = AutoCompact::new(Arc::new(Preferences::new(path.clone())), 0.75);
        assert_eq!(again.get(), 0.4);
        let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(file["auto_compact"], 0.4);

        again.set(0.01);
        assert_eq!(again.get(), 0.10);
        again.set(2.0);
        assert_eq!(again.get(), 0.95);
    }

    #[test]
    fn an_auto_compact_out_of_range_in_the_file_is_brought_into_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        std::fs::write(&path, r#"{"auto_compact":0.02}"#).unwrap();

        assert_eq!(AutoCompact::new(Arc::new(Preferences::new(path)), 0.75).get(), 0.10);
    }
}
