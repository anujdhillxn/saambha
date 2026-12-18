//! The harness, model and effort kept across restarts: the default picks for new conversations, and
//! what each conversation runs with (which it goes back to when opened); and the share of the context
//! past which conversations are compacted. Advanced overrides share the same file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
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
    #[serde(default)]
    advanced: serde_json::Map<String, serde_json::Value>,
}

pub struct Preferences {
    path: PathBuf,
    kept: Mutex<Kept>,
}

fn read(path: &Path) -> std::io::Result<Kept> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Kept::default()),
        Err(e) => Err(e),
    }
}

pub(crate) fn advanced(path: &Path) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let values = read(path).map_err(|e| format!("{}: {e}", path.display()))?.advanced;
    for (key, value) in &values {
        if !value.is_string() && !value.is_number() {
            return Err(format!("{}: advanced.{key} must be a string or number", path.display()));
        }
    }
    Ok(values)
}

impl Preferences {
    /// Those kept at [path]: none if there's no file there yet.
    pub fn new(path: PathBuf) -> Preferences {
        let kept = read(&path).unwrap_or_else(|e| {
            log::warn!("Can't read the preferences in {}: {e}", path.display());
            Kept::default()
        });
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

    pub(super) fn setup(&self) -> Vec<Picks> {
        self.kept.lock().unwrap().setup.clone()
    }

    pub(super) fn finish_setup(&self, picks: &Picks, selected: &[Picks], ready: &[Picks], hidden: BTreeSet<String>, skills_dir: &Path)
        -> std::io::Result<()> {
        let mut kept = self.kept.lock().unwrap();
        let mut next = kept.clone();
        next.harness = Some(picks.harness.clone());
        next.effort = Some(picks.effort.clone());
        next.setup = selected.to_vec();
        next.hidden = hidden;
        for pick in ready {
            next.models.insert(pick.harness.clone(), pick.model.clone());
        }
        self.save_with(&mut next, |advanced| {
            advanced.insert("skills_dir".into(), skills_dir.display().to_string().into());
        })?;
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

    pub(crate) fn set_advanced(&self, key: &str, value: serde_json::Value) -> std::io::Result<()> {
        let mut kept = self.kept.lock().unwrap();
        let mut next = read(&self.path)?;
        next.advanced.insert(key.into(), value);
        self.write(&next)?;
        kept.advanced = next.advanced;
        Ok(())
    }

    fn save(&self, next: &mut Kept) -> std::io::Result<()> {
        self.save_with(next, |_| {})
    }

    /// Saves [next], its advanced settings as saved, with [change] made to them.
    fn save_with(&self, next: &mut Kept, change: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>)) -> std::io::Result<()> {
        // An edit made while the app runs must survive until the next startup.
        next.advanced = read(&self.path)?.advanced;
        change(&mut next.advanced);
        self.write(next)
    }

    fn write(&self, next: &Kept) -> std::io::Result<()> {
        let dir = self.path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(dir)?;
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&file, next)?;
        file.persist(&self.path)?;
        Ok(())
    }

    fn change(&self, change: impl FnOnce(&mut Kept)) {
        let mut kept = self.kept.lock().unwrap();
        change(&mut kept);
        if let Err(e) = self.save(&mut kept) {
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
