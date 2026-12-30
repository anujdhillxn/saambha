//! The harness, model and effort kept across restarts: the default picks for new conversations, what
//! each conversation runs with (which it goes back to when opened), and what's set for each harness's
//! models; and the share of the context past which conversations are compacted. Advanced overrides
//! share the same file.

use std::collections::BTreeMap;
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

/// A harness and one of its models.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pair {
    pub harness: String,
    pub model: String,
}

impl Picks {
    pub fn pair(&self) -> Pair {
        Pair { harness: self.harness.clone(), model: self.model.clone() }
    }
}

/// What's set for a harness's model on *Harnesses & models*.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Properties {
    /// The effort it starts at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The share of its context past which its conversations are compacted, in place of the global one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_compact: Option<f64>,
    /// Whether the chat leaves it out of the models to pick.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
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
    /// The effort of any model without one of its own.
    effort: Option<String>,
    auto_compact: Option<f64>,
    /// Each harness's model.
    #[serde(default)]
    models: BTreeMap<String, String>,
    /// By harness, then model.
    #[serde(default)]
    properties: BTreeMap<String, BTreeMap<String, Properties>>,
    /// What writes the conversations' titles.
    titles: Option<Pair>,
    /// What scheduled tasks run with.
    tasks: Option<Pair>,
    #[serde(default)]
    setup: Vec<Picks>,
    #[serde(default)]
    voice: Voice,
    /// By conversation.
    #[serde(default)]
    conversations: BTreeMap<String, Picks>,
    #[serde(default)]
    advanced: serde_json::Map<String, serde_json::Value>,
}

impl Kept {
    fn properties_mut(&mut self, pair: &Pair) -> &mut Properties {
        self.properties.entry(pair.harness.clone()).or_default().entry(pair.model.clone()).or_default()
    }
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
        let paths = key == "skills_dir" && value.as_array().is_some_and(|items| items.iter().all(serde_json::Value::is_string));
        if !value.is_string() && !value.is_number() && !paths {
            return Err(format!("{}: advanced.{key} must be a string or number", path.display()));
        }
    }
    Ok(values)
}

/// What's kept of [given] for the advanced setting [key], one of those that can be changed as Saambha runs, or why
/// it can't be.
pub fn advanced_value(key: &str, given: &serde_json::Value) -> Result<serde_json::Value, String> {
    match key {
        "agent_timeout" => given.as_u64().filter(|seconds| *seconds > 0).map(Into::into).ok_or_else(|| "Enter a whole number greater than zero.".into()),
        "skills_dir" => {
            let paths = match given {
                serde_json::Value::Array(paths) => paths.iter().map(serde_json::Value::as_str).collect::<Option<Vec<_>>>().map(|paths| paths.join(":")),
                given => given.as_str().map(String::from),
            };
            let paths = paths.unwrap_or_default();
            let paths: Vec<&str> = paths.split(':').collect();
            if paths.iter().any(|path| !path.starts_with('/') && !path.starts_with("~/")) {
                return Err("Enter absolute paths or paths starting with ~/, separated by colons.".into());
            }
            Ok(match paths[..] {
                [path] => path.into(),
                _ => paths.into(),
            })
        }
        _ => Err(format!("There's no advanced setting {key} to change.")),
    }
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

    pub(super) fn setup(&self) -> Vec<Picks> {
        self.kept.lock().unwrap().setup.clone()
    }

    pub(super) fn finish_setup(&self, picks: &Picks, selected: &[Picks], ready: &[Picks], skills_dir: &Path)
        -> std::io::Result<()> {
        let mut kept = self.kept.lock().unwrap();
        let mut next = kept.clone();
        next.harness = Some(picks.harness.clone());
        next.setup = selected.to_vec();
        for pick in ready {
            next.models.insert(pick.harness.clone(), pick.model.clone());
            next.properties_mut(&pick.pair()).effort = Some(pick.effort.clone());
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

    /// New conversations start with [pair], its model kept as its harness's.
    pub fn set_default(&self, pair: &Pair) {
        self.change(|kept| {
            kept.harness = Some(pair.harness.clone());
            kept.models.insert(pair.harness.clone(), pair.model.clone());
        });
    }

    pub fn properties(&self, pair: &Pair) -> Properties {
        self.kept.lock().unwrap().properties.get(&pair.harness).and_then(|models| models.get(&pair.model)).cloned().unwrap_or_default()
    }

    pub fn update_properties(&self, pair: &Pair, update: impl FnOnce(&mut Properties)) {
        self.change(|kept| update(kept.properties_mut(pair)));
    }

    /// What writes the conversations' titles, if picked.
    pub fn titles(&self) -> Option<Pair> {
        self.kept.lock().unwrap().titles.clone()
    }

    pub fn set_titles(&self, pair: Option<Pair>) {
        self.change(|kept| kept.titles = pair);
    }

    /// What scheduled tasks run with, if picked.
    pub fn tasks(&self) -> Option<Pair> {
        self.kept.lock().unwrap().tasks.clone()
    }

    pub fn set_tasks(&self, pair: Option<Pair>) {
        self.change(|kept| kept.tasks = pair);
    }

    /// [conversation] ran with [picks].
    pub fn ran(&self, conversation: &str, picks: &Picks) {
        self.change(|kept| {
            kept.conversations.insert(conversation.into(), picks.clone());
        });
    }

    pub fn auto_compact(&self) -> Option<f64> {
        self.kept.lock().unwrap().auto_compact
    }

    /// The advanced settings, as they're saved now.
    pub fn advanced(&self) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        advanced(&self.path)
    }

    /// Keeps [value], as [advanced_value] made it, for the advanced setting [key].
    pub fn set_advanced(&self, key: &str, value: serde_json::Value) -> std::io::Result<()> {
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

/// The share of its model's context a conversation may fill before it's compacted: the one set for the model
/// it runs, else the one picked for all.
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

    /// The share for conversations running [pair].
    pub fn get(&self, pair: &Pair) -> f64 {
        Self::clamp(self.preferences.properties(pair).auto_compact.or(self.preferences.auto_compact()).unwrap_or(self.default))
    }

    /// The share for models without one of their own, as it was picked.
    pub fn global(&self) -> f64 {
        self.preferences.auto_compact().unwrap_or(self.default)
    }

    /// Keeps [share] for all models without one of their own.
    pub fn set_global(&self, share: f64) {
        self.preferences.change(|kept| kept.auto_compact = Some(share));
    }

    /// Keeps [share], brought into [RANGE], picked in a conversation running [pair]: for that model if it has a
    /// share of its own, else for all without one.
    pub fn set(&self, pair: &Pair, share: f64) {
        if self.preferences.properties(pair).auto_compact.is_some() {
            self.preferences.update_properties(pair, |properties| properties.auto_compact = Some(Self::clamp(share)));
        } else {
            self.set_global(Self::clamp(share));
        }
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

    fn pair(harness: &str, model: &str) -> Pair {
        picks(harness, model, "").pair()
    }

    #[test]
    fn default_picks_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let preferences = Preferences::new(path.clone());

        preferences.set_default(&pair("claude", "opus"));
        preferences.set_default(&pair("agy", "gemini"));

        let again = Preferences::new(path);
        assert_eq!(again.harness(), Some("agy".into()));
        assert_eq!((again.model("agy"), again.model("claude")), (Some("gemini".into()), Some("opus".into())));
    }

    // MODEL-1 to MODEL-4
    #[test]
    fn each_models_properties_and_the_roles_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let preferences = Preferences::new(path.clone());
        let set = Properties { effort: Some("high".into()), auto_compact: Some(0.5), hidden: true };

        preferences.update_properties(&pair("claude", "opus"), |properties| *properties = set.clone());
        preferences.set_titles(Some(pair("claude", "haiku")));
        preferences.set_tasks(Some(pair("agy", "gemini")));

        let again = Preferences::new(path);
        assert_eq!(again.properties(&pair("claude", "opus")), set);
        assert_eq!(again.properties(&pair("agy", "opus")), Properties::default());
        assert_eq!((again.titles(), again.tasks()), (Some(pair("claude", "haiku")), Some(pair("agy", "gemini"))));
        again.set_titles(None);
        assert_eq!(again.titles(), None);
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
        assert_eq!(auto_compact.get(&pair("agy", "gemini")), 0.75);

        auto_compact.set(&pair("agy", "gemini"), 0.4);
        assert_eq!(auto_compact.get(&pair("agy", "gemini")), 0.4);
        let again = AutoCompact::new(Arc::new(Preferences::new(path.clone())), 0.75);
        assert_eq!(again.get(&pair("agy", "gemini")), 0.4);
        let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(file["auto_compact"], 0.4);

        again.set(&pair("agy", "gemini"), 0.01);
        assert_eq!(again.get(&pair("agy", "gemini")), 0.10);
        again.set(&pair("agy", "gemini"), 2.0);
        assert_eq!(again.get(&pair("agy", "gemini")), 0.95);
    }

    #[test]
    fn an_auto_compact_out_of_range_in_the_file_is_brought_into_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        std::fs::write(&path, r#"{"auto_compact":0.02}"#).unwrap();

        assert_eq!(AutoCompact::new(Arc::new(Preferences::new(path)), 0.75).get(&pair("agy", "gemini")), 0.10);
    }

    // CHAT-15, MODEL-3
    #[test]
    fn a_models_own_auto_compact_governs_it_and_takes_what_is_picked_in_its_conversations() {
        let dir = tempfile::tempdir().unwrap();
        let preferences = Arc::new(Preferences::new(dir.path().join("preferences.json")));
        let auto_compact = AutoCompact::new(preferences.clone(), 0.75);
        let (own, other) = (pair("claude", "opus"), pair("claude", "haiku"));
        preferences.update_properties(&own, |properties| properties.auto_compact = Some(0.5));
        assert_eq!((auto_compact.get(&own), auto_compact.get(&other)), (0.5, 0.75));

        auto_compact.set(&own, 0.6);
        auto_compact.set(&other, 0.3);
        assert_eq!((auto_compact.get(&own), auto_compact.get(&other)), (0.6, 0.3));

        preferences.update_properties(&own, |properties| properties.auto_compact = None);
        assert_eq!(auto_compact.get(&own), 0.3);
    }

    // SKILL-1, API-16
    #[test]
    fn advanced_settings_are_checked_before_theyre_kept() {
        use serde_json::json;
        assert_eq!(advanced_value("skills_dir", &json!("~/skills")), Ok(json!("~/skills")));
        for paths in [json!("~/skills:/opt/shared"), json!(["~/skills", "/opt/shared"])] {
            assert_eq!(advanced_value("skills_dir", &paths), Ok(json!(["~/skills", "/opt/shared"])));
        }
        assert_eq!(advanced_value("agent_timeout", &json!(60)), Ok(json!(60)));
        for (key, wrong) in [("skills_dir", json!("~/skills:relative")), ("skills_dir", json!("~/skills:")), ("skills_dir", json!([])), ("skills_dir", json!([1])),
                             ("skills_dir", json!(null)), ("agent_timeout", json!(0)), ("agent_timeout", json!("60")), ("agent_timeout", json!(1.5)), ("port", json!(1))] {
            assert!(advanced_value(key, &wrong).is_err(), "{key} {wrong}");
        }
    }
}
