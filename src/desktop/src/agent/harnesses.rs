//! The harnesses the chat can switch between, each with the model it runs, and the effort they all run
//! at. A switch applies only to the shown conversation (saved immediately when one is open; kept once the
//! first message runs for a new one), leaving the default picks for new conversations untouched.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::agent::Assistant;
use crate::agent::model::Choice;
use crate::agent::model::ollama::Ollama;
use crate::agent::preferences::{Picks, Preferences};

/// The models a harness can be switched to.
pub enum Models {
    Listed(Vec<String>),
    /// The local ones made for Saambha ("saambha-<model>", with the context window compaction counts
    /// on); the one switched from is unloaded.
    Local(Arc<dyn Ollama>),
    /// What `agy models` (this command) lists, without the effort each name ends in, as agy takes that
    /// apart.
    Agy(Vec<String>),
}

/// A harness the chat can switch to.
pub struct Agent {
    /// As settings.harness names it.
    pub name: &'static str,
    pub assistant: Arc<dyn Assistant>,
    pub model: Arc<Choice>,
    pub models: Models,
    /// The efforts it can run at, least first.
    pub efforts: &'static [&'static str],
}

/// The default picks for new conversations: from preferences.json when set, else from settings.
struct Defaults {
    harness: String,
    effort: String,
    models: HashMap<&'static str, String>,
}

pub struct Harnesses {
    agents: Vec<Agent>,
    current: Choice,
    effort: Arc<Choice>,
    defaults: Mutex<Defaults>,
    preferences: Arc<Preferences>,
    /// Local models switched from by opening a conversation or switching harness, to unload before the next command.
    stale: Mutex<Vec<String>>,
    /// What the CLIs listed, as listing takes them seconds.
    listed: Mutex<HashMap<&'static str, Vec<String>>>,
}

impl Harnesses {
    /// [agents], running [current] (one of them) at [effort], unless [preferences] pick others.
    pub fn new(agents: Vec<Agent>, current: &str, effort: Arc<Choice>, preferences: Arc<Preferences>) -> Result<Harnesses, String> {
        let names: Vec<&str> = agents.iter().map(|agent| agent.name).collect();
        if !names.contains(&current) {
            return Err(format!("The {current:?} harness isn't there: use {}", names.join(", ")));
        }
        let mut default_models = HashMap::new();
        for agent in &agents {
            let model = preferences.model(agent.name).unwrap_or_else(|| agent.model.get());
            agent.model.set(&model);
            default_models.insert(agent.name, model);
        }
        let default_harness = preferences.harness().filter(|picked| names.contains(&picked.as_str())).unwrap_or(current.into());
        let default_effort = preferences.effort().unwrap_or_else(|| effort.get());
        effort.set(&default_effort);
        let defaults = Defaults { harness: default_harness.clone(), effort: default_effort, models: default_models };
        Ok(Harnesses { agents, current: Choice::new(&default_harness), effort, defaults: Mutex::new(defaults), preferences, stale: Mutex::default(), listed: Mutex::default() })
    }

    fn default_model(&self, harness: &str) -> String {
        self.defaults.lock().unwrap().models.get(harness).cloned().unwrap_or_default()
    }

    fn default_picks(&self) -> Picks {
        let defaults = self.defaults.lock().unwrap();
        Picks {
            harness: defaults.harness.clone(),
            model: defaults.models.get(defaults.harness.as_str()).cloned().unwrap_or_default(),
            effort: defaults.effort.clone(),
        }
    }

    /// What new conversations start with, the effort one the harness can run at.
    pub fn defaults(&self) -> Picks {
        let picks = self.default_picks();
        let agent = self.get(&picks.harness).unwrap_or(self.current());
        let effort = if agent.efforts.contains(&picks.effort.as_str()) { picks.effort } else { agent.efforts[0].to_string() };
        Picks { harness: agent.name.into(), model: self.default_model(agent.name), effort }
    }

    /// New conversations start in [name], with the model kept for it; kept across restarts.
    pub fn set_default_harness(&self, name: &str) {
        let Some(agent) = self.get(name) else { return };
        let model = self.default_model(agent.name);
        self.defaults.lock().unwrap().harness = agent.name.into();
        self.preferences.set_harness(agent.name, &model);
    }

    /// New conversations in the default harness start with [model], one of its models; kept across restarts.
    pub async fn set_default_model(&self, model: &str) {
        let harness = self.defaults.lock().unwrap().harness.clone();
        let Some(agent) = self.get(&harness) else { return };
        if !self.models_of(agent).await.iter().any(|m| m == model) {
            return;
        }
        self.defaults.lock().unwrap().models.insert(agent.name, model.into());
        self.preferences.set_model(agent.name, model);
    }

    /// New conversations start at [effort], one the default harness runs at; kept across restarts.
    pub fn set_default_effort(&self, effort: &str) {
        let harness = self.defaults.lock().unwrap().harness.clone();
        if !self.get(&harness).is_some_and(|agent| agent.efforts.contains(&effort)) {
            return;
        }
        self.defaults.lock().unwrap().effort = effort.into();
        self.preferences.set_effort(effort);
    }

    /// What the next command runs with.
    pub fn picks(&self) -> Picks {
        let agent = self.current();
        Picks { harness: agent.name.into(), model: agent.model.get(), effort: self.effort() }
    }

    /// Goes back to what [conversation] runs with, or for a new one ([None]), to the default picks.
    pub fn open(&self, conversation: Option<&str>) {
        let picks = conversation.and_then(|conversation| self.preferences.conversation(conversation)).unwrap_or_else(|| self.default_picks());
        let Some(agent) = self.get(&picks.harness) else { return };
        self.current.set(agent.name);
        self.effort.set(&picks.effort);
        let model = if picks.model.is_empty() { self.default_model(agent.name) } else { picks.model };
        let old = agent.model.get();
        if !model.is_empty() && model != old {
            agent.model.set(&model);
            if matches!(agent.models, Models::Local(_)) {
                self.stale.lock().unwrap().push(old);
            }
        }
    }

    /// What [conversation] runs with, as opening it would pick, without opening it: what it saved in
    /// preferences, or the default picks, each harness with its own model.
    pub fn picks_for(&self, conversation: &str) -> Picks {
        if let Some(picks) = self.preferences.conversation(conversation).filter(|picks| self.get(&picks.harness).is_some()) {
            return picks;
        }
        self.defaults()
    }

    /// [conversation] ran with [picks].
    pub fn ran_with(&self, conversation: &str, picks: &Picks) {
        self.preferences.ran(conversation, picks);
    }

    /// [conversation] ran with what's picked now.
    pub fn ran(&self, conversation: &str) {
        self.preferences.ran(conversation, &self.picks());
    }

    /// The conversation [to], branched from [from], runs with what that does.
    pub fn branched(&self, from: &str, to: &str) {
        self.preferences.branch(from, to);
    }

    /// Unloads the local models opening conversations switched from.
    pub async fn unload_stale(&self) {
        let stale = std::mem::take(&mut *self.stale.lock().unwrap());
        let Some(Models::Local(ollama)) = self.get("builtin").map(|agent| &agent.models) else { return };
        for model in stale {
            if let Err(e) = ollama.unload(&model).await {
                log::warn!("Can't unload {model}: {e}");
            }
        }
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.agents.iter().map(|agent| agent.name).collect()
    }

    pub fn get(&self, name: &str) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.name == name)
    }

    /// The harness the next command runs in.
    pub fn current(&self) -> &Agent {
        self.get(&self.current.get()).expect("the current harness is one of them")
    }

    pub fn assistant(&self) -> Arc<dyn Assistant> {
        self.current().assistant.clone()
    }

    pub fn switch_harness(&self, name: &str, conversation: Option<&str>) {
        let Some(agent) = self.get(name) else { return };
        if name == self.current.get() {
            return;
        }
        log::info!("Switched the harness from {} to {name}", self.current.get());
        self.current.set(name);
        let default_model = self.default_model(name);
        let old_model = agent.model.get();
        if !default_model.is_empty() && default_model != old_model {
            agent.model.set(&default_model);
            if matches!(agent.models, Models::Local(_)) {
                self.stale.lock().unwrap().push(old_model);
            }
        }
        // as it runs it, so a switch back runs it there too
        self.effort.set(&self.effort());
        if let Some(conversation) = conversation {
            self.preferences.ran(conversation, &self.picks());
        }
    }

    /// The models the current harness can be switched to.
    pub async fn models(&self) -> Vec<String> {
        self.models_of(self.current()).await
    }

    /// The models [agent] can be switched to.
    pub async fn models_of(&self, agent: &Agent) -> Vec<String> {
        match &agent.models {
            Models::Listed(models) => models.clone(),
            Models::Local(ollama) => match ollama.installed_models().await {
                Ok(models) => models.into_iter().filter(|model| model.starts_with("saambha-")).collect(),
                Err(e) => {
                    log::warn!("Can't list Ollama's models: {e}");
                    Vec::new()
                }
            },
            Models::Agy(command) => {
                if let Some(models) = self.listed.lock().unwrap().get(agent.name) {
                    return models.clone();
                }
                let models = agy_models(command).await;
                if !models.is_empty() {
                    self.listed.lock().unwrap().insert(agent.name, models.clone());
                }
                models
            }
        }
    }

    /// Switches the current harness to [model], one of its models.
    pub async fn switch_model(&self, model: &str, conversation: Option<&str>) {
        let agent = self.current();
        let old = agent.model.get();
        if old == model || !self.models().await.iter().any(|m| m == model) {
            return;
        }
        agent.model.set(model);
        log::info!("Switched {}'s model from {old} to {model}", agent.name);
        if let Some(conversation) = conversation {
            self.preferences.ran(conversation, &self.picks());
        }
        if let Models::Local(ollama) = &agent.models
            && let Err(e) = ollama.unload(&old).await {
            log::warn!("Can't unload {old}: {e}");
        }
    }

    pub fn efforts(&self) -> &'static [&'static str] {
        self.current().efforts
    }

    /// The effort the current harness runs at: its least, for one it can't run at.
    pub fn effort(&self) -> String {
        let (effort, efforts) = (self.effort.get(), self.efforts());
        if efforts.contains(&effort.as_str()) { effort } else { efforts[0].to_string() }
    }

    pub fn switch_effort(&self, effort: &str, conversation: Option<&str>) {
        if !self.efforts().contains(&effort) {
            return;
        }
        self.effort.set(effort);
        if let Some(conversation) = conversation {
            self.preferences.ran(conversation, &self.picks());
        }
    }
}

/// The models `agy models` ([command]) lists, as "<model>\t<description>" lines, each name without its
/// effort.
async fn agy_models(command: &[String]) -> Vec<String> {
    let run = tokio::time::timeout(std::time::Duration::from_secs(30), tokio::process::Command::new(&command[0]).args(&command[1..]).output()).await;
    let output = match run {
        Ok(Ok(output)) if output.status.success() => output.stdout,
        failed => {
            log::warn!("Can't list agy's models: {failed:?}");
            return Vec::new();
        }
    };
    let mut models: Vec<String> = Vec::new();
    for line in String::from_utf8_lossy(&output).lines() {
        let Some((id, _)) = line.split_once('\t') else { continue };
        let model = ["-low", "-medium", "-high", "-xhigh", "-max"].iter().find_map(|effort| id.strip_suffix(effort)).unwrap_or(id);
        if !models.iter().any(|m| m == model) {
            models.push(model.to_string());
        }
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::Fakes;

    fn harnesses(fakes: &Fakes, preferences: &std::path::Path) -> Harnesses {
        let agent = |name: &'static str, model: &str, models: Models, efforts: &'static [&'static str]| Agent {
            name,
            assistant: Arc::new(crate::agent::claude_code::ClaudeCode::new(crate::agent::tests::harness(fakes, name, model, "off"),
                crate::agent::tests::fake("claude"), &fakes.workspace.join("skills"), Box::new(crate::agent::sessions::uuid)).unwrap()),
            model: Arc::new(Choice::new(model)),
            models,
            efforts,
        };
        let models = |list: &[&str]| Models::Listed(list.iter().map(|m| m.to_string()).collect());
        Harnesses::new(vec![
            agent("claude", "haiku", models(&["haiku", "opus"]), &["low", "medium", "high"]),
            agent("builtin", "saambha-gemma", models(&["saambha-gemma"]), &["off", "low", "medium", "high"]),
            agent("agy", "gemini", Models::Agy(vec![crate::agent::tests::fake("agy"), "models".into()]), &["low", "medium", "high"]),
        ], "builtin", Arc::new(Choice::new("off")), Arc::new(Preferences::new(preferences.join("preferences.json")))).unwrap()
    }

    fn picks(harness: &str, model: &str, effort: &str) -> Picks {
        Picks { harness: harness.into(), model: model.into(), effort: effort.into() }
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_the_harness_offers_its_models_and_efforts_and_leaves_defaults_untouched() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        assert_eq!((h.current().name, h.effort()), ("builtin", "off".to_string()));

        h.switch_harness("claude", Some("s1"));
        h.switch_harness("codex", Some("s1")); // not one of them

        assert_eq!(h.current().name, "claude");
        assert_eq!(h.models().await, ["haiku", "opus"]);
        assert_eq!((h.efforts(), h.effort()), (&["low", "medium", "high"][..], "low".to_string())); // it can't run "off"
        // Saved for s1 immediately, defaults unchanged
        let restarted = harnesses(&fakes, dir.path());
        assert_eq!(restarted.picks(), picks("builtin", "saambha-gemma", "off"));
        restarted.open(Some("s1"));
        assert_eq!(restarted.picks(), picks("claude", "haiku", "low"));
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_the_model_or_effort_takes_only_what_the_harness_has_and_saves_only_the_conversation() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude", Some("s1"));

        h.switch_model("opus", Some("s1")).await;
        h.switch_model("gpt", Some("s1")).await;
        h.switch_effort("high", Some("s1"));
        h.switch_effort("off", Some("s1"));

        assert_eq!(h.picks(), picks("claude", "opus", "high"));
        let restarted = harnesses(&fakes, dir.path());
        assert_eq!(restarted.picks(), picks("builtin", "saambha-gemma", "off"));
        restarted.open(Some("s1"));
        assert_eq!(restarted.picks(), picks("claude", "opus", "high"));
    }

    // CHAT-11
    #[tokio::test]
    async fn a_conversation_goes_back_to_its_saved_picks_and_a_new_one_to_defaults() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude", Some("s1"));
        h.switch_model("opus", Some("s1")).await;
        h.switch_harness("agy", Some("s2"));
        h.switch_effort("high", Some("s2"));

        h.open(Some("s1"));
        assert_eq!(h.picks(), picks("claude", "opus", "low"));
        h.open(Some("s2"));
        assert_eq!(h.picks(), picks("agy", "gemini", "high"));
        h.open(None);
        assert_eq!(h.picks(), picks("builtin", "saambha-gemma", "off"));
        h.open(Some("unknown"));
        assert_eq!(h.picks(), picks("builtin", "saambha-gemma", "off"));
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_harness_on_a_conversation_starts_at_that_harness_default_model() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude", Some("s1"));
        h.switch_model("opus", Some("s1")).await;

        h.open(None);
        h.switch_harness("claude", Some("s2"));
        assert_eq!(h.picks(), picks("claude", "haiku", "low"));
    }

    #[tokio::test]
    async fn a_conversation_runs_with_what_opening_it_would_pick_without_opening_it() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        std::fs::write(dir.path().join("preferences.json"), r#"{"harness":"claude","effort":"low","models":{"claude":"opus"}}"#).unwrap();
        let h = harnesses(&fakes, dir.path());
        h.ran_with("s1", &picks("builtin", "saambha-gemma", "off"));
        h.open(Some("s1"));

        assert_eq!(h.picks_for("s1"), picks("builtin", "saambha-gemma", "off"));
        // defaults from preferences.json, unaffected by opening s1
        assert_eq!(h.picks_for("new"), picks("claude", "opus", "low"));
        assert_eq!(h.picks(), picks("builtin", "saambha-gemma", "off"));
        h.ran_with("s2", &picks("agy", "gemini", "high"));
        assert_eq!(h.picks_for("s2"), picks("agy", "gemini", "high"));
    }

    // AGENT-4, AGENT-5
    #[tokio::test]
    async fn default_picks_are_saved_at_once_and_only_new_conversations_take_them() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude", Some("s1"));
        h.switch_model("opus", None).await;
        h.open(None);
        assert_eq!(h.defaults(), picks("builtin", "saambha-gemma", "off"));

        h.set_default_harness("claude");
        assert_eq!(h.defaults(), picks("claude", "haiku", "low")); // its kept model; it can't run "off"
        assert_eq!(h.models_of(h.get("claude").unwrap()).await, ["haiku", "opus"]);
        h.set_default_model("opus").await;
        h.set_default_model("gpt").await; // not one of claude's
        h.set_default_effort("high");
        h.set_default_effort("off"); // not one of claude's
        h.set_default_harness("codex"); // not one of them

        assert_eq!(h.defaults(), picks("claude", "opus", "high"));
        assert_eq!(h.picks(), picks("builtin", "saambha-gemma", "off")); // the conversation shown keeps its own
        assert_eq!(h.picks_for("s1"), picks("claude", "haiku", "low"));
        let restarted = harnesses(&fakes, dir.path());
        assert_eq!(restarted.defaults(), picks("claude", "opus", "high"));
        restarted.open(None);
        assert_eq!(restarted.picks(), picks("claude", "opus", "high"));
        h.set_default_harness("builtin");
        assert_eq!(harnesses(&fakes, dir.path()).defaults(), picks("builtin", "saambha-gemma", "high"));
    }

    #[tokio::test]
    async fn agys_models_are_named_without_their_effort() {
        let fakes = Fakes::default();
        let dir = tempfile::tempdir().unwrap();
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("agy", None);

        assert_eq!(h.models().await, ["gemini-4-hydrogen", "gemini-4-neon"]);
    }

    #[test]
    fn a_harness_that_isnt_there_cant_be_the_current_one() {
        let err = Harnesses::new(Vec::new(), "pi", Arc::new(Choice::new("off")), Arc::new(Preferences::new("/nowhere/preferences.json".into()))).err();
        assert_eq!(err, Some("The \"pi\" harness isn't there: use ".into()));
    }
}
