//! The harnesses the chat can switch between, each with the model it runs, and the effort they all run
//! at. A switch takes effect at the next command, and is kept (see preferences.rs): for new conversations,
//! and for the one it's made in, which goes back to it when opened.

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

pub struct Harnesses {
    agents: Vec<Agent>,
    current: Choice,
    effort: Arc<Choice>,
    preferences: Preferences,
    /// Local models switched from by opening a conversation, to unload before the next command.
    stale: Mutex<Vec<String>>,
    /// What the CLIs listed, as listing takes them seconds.
    listed: Mutex<HashMap<&'static str, Vec<String>>>,
}

impl Harnesses {
    /// [agents], running [current] (one of them) at [effort], unless [preferences] pick others.
    pub fn new(agents: Vec<Agent>, current: &str, effort: Arc<Choice>, preferences: Preferences) -> Result<Harnesses, String> {
        let names: Vec<&str> = agents.iter().map(|agent| agent.name).collect();
        if !names.contains(&current) {
            return Err(format!("The {current:?} harness isn't there: use {}", names.join(", ")));
        }
        for agent in &agents {
            if let Some(model) = preferences.model(agent.name) {
                agent.model.set(&model);
            }
        }
        let current = preferences.harness().filter(|picked| names.contains(&picked.as_str())).unwrap_or(current.into());
        if let Some(picked) = preferences.effort() {
            effort.set(&picked);
        }
        Ok(Harnesses { agents, current: Choice::new(&current), effort, preferences, stale: Mutex::default(), listed: Mutex::default() })
    }

    /// What the next command runs with.
    pub fn picks(&self) -> Picks {
        let agent = self.current();
        Picks { harness: agent.name.into(), model: agent.model.get(), effort: self.effort() }
    }

    /// Goes back to what [conversation] last ran with, or for a new one ([None]), to what was last picked.
    pub fn open(&self, conversation: Option<&str>) {
        let picks = conversation.and_then(|conversation| self.preferences.conversation(conversation)).unwrap_or_else(|| Picks {
            harness: self.preferences.harness().unwrap_or(self.current.get()),
            model: String::new(),
            effort: self.preferences.effort().unwrap_or(self.effort.get()),
        });
        let Some(agent) = self.get(&picks.harness) else { return };
        self.current.set(agent.name);
        self.effort.set(&picks.effort);
        let model = self.preferences.model(agent.name).filter(|_| picks.model.is_empty()).unwrap_or(picks.model);
        let old = agent.model.get();
        if !model.is_empty() && model != old {
            agent.model.set(&model);
            if matches!(agent.models, Models::Local(_)) {
                self.stale.lock().unwrap().push(old);
            }
        }
    }

    /// What [conversation] runs with, as opening it would pick, without opening it: what it last ran
    /// with, or what was last picked, each harness with its own model.
    pub fn picks_for(&self, conversation: &str) -> Picks {
        if let Some(picks) = self.preferences.conversation(conversation).filter(|picks| self.get(&picks.harness).is_some()) {
            return picks;
        }
        let agent = self.preferences.harness().and_then(|name| self.get(&name)).unwrap_or(self.current());
        let effort = self.preferences.effort().unwrap_or(self.effort.get());
        Picks {
            harness: agent.name.into(),
            model: self.preferences.model(agent.name).unwrap_or(agent.model.get()),
            effort: if agent.efforts.contains(&effort.as_str()) { effort } else { agent.efforts[0].to_string() },
        }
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

    pub fn switch_harness(&self, name: &str) {
        if name == self.current.get() || self.get(name).is_none() {
            return;
        }
        log::info!("Switched the harness from {} to {name}", self.current.get());
        self.current.set(name);
        // as it runs it, so a switch back runs it there too
        self.effort.set(&self.effort());
        self.keep();
    }

    /// The models the current harness can be switched to.
    pub async fn models(&self) -> Vec<String> {
        let agent = self.current();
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
    pub async fn switch_model(&self, model: &str) {
        let agent = self.current();
        let old = agent.model.get();
        if old == model || !self.models().await.iter().any(|m| m == model) {
            return;
        }
        agent.model.set(model);
        log::info!("Switched {}'s model from {old} to {model}", agent.name);
        self.keep();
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

    pub fn switch_effort(&self, effort: &str) {
        if !self.efforts().contains(&effort) {
            return;
        }
        self.effort.set(effort);
        self.keep();
    }

    fn keep(&self) {
        self.preferences.pick(&self.picks());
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
        ], "builtin", Arc::new(Choice::new("off")), Preferences::new(preferences.join("preferences.json"))).unwrap()
    }

    fn picks(harness: &str, model: &str, effort: &str) -> Picks {
        Picks { harness: harness.into(), model: model.into(), effort: effort.into() }
    }

    #[tokio::test]
    async fn switching_the_harness_offers_its_models_and_efforts_and_keeps_the_choice() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        assert_eq!((h.current().name, h.effort()), ("builtin", "off".to_string()));

        h.switch_harness("claude");
        h.switch_harness("codex"); // not one of them

        assert_eq!(h.current().name, "claude");
        assert_eq!(h.models().await, ["haiku", "opus"]);
        assert_eq!((h.efforts(), h.effort()), (&["low", "medium", "high"][..], "low".to_string())); // it can't run "off"
        assert_eq!(harnesses(&fakes, dir.path()).picks(), picks("claude", "haiku", "low"));
    }

    #[tokio::test]
    async fn switching_the_model_or_effort_takes_only_what_the_harness_has() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude");

        h.switch_model("opus").await;
        h.switch_model("gpt").await;
        h.switch_effort("high");
        h.switch_effort("off");

        assert_eq!(h.picks(), picks("claude", "opus", "high"));
        assert_eq!(harnesses(&fakes, dir.path()).picks(), picks("claude", "opus", "high"));
    }

    #[tokio::test]
    async fn a_conversation_goes_back_to_what_it_ran_with_and_a_new_one_to_what_was_picked() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude");
        h.switch_model("opus").await;
        h.ran("s1");
        h.switch_harness("agy");
        h.switch_effort("high");
        h.ran("s2");

        h.open(Some("s1"));
        assert_eq!(h.picks(), picks("claude", "opus", "low"));
        h.open(None);
        assert_eq!(h.picks(), picks("agy", "gemini", "high"));
        h.open(Some("unknown"));
        assert_eq!(h.picks(), picks("agy", "gemini", "high"));
    }

    #[tokio::test]
    async fn a_conversation_runs_with_what_opening_it_would_pick_without_opening_it() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.ran("s1");
        h.switch_harness("claude");
        h.switch_model("opus").await;
        h.open(Some("s1"));

        assert_eq!(h.picks_for("s1"), picks("builtin", "saambha-gemma", "off"));
        // what was last picked, its effort one the harness has
        assert_eq!(h.picks_for("new"), picks("claude", "opus", "low"));
        assert_eq!(h.picks(), picks("builtin", "saambha-gemma", "off"));
        h.ran_with("s2", &picks("agy", "gemini", "high"));
        assert_eq!(h.picks_for("s2"), picks("agy", "gemini", "high"));
    }

    #[tokio::test]
    async fn agys_models_are_named_without_their_effort() {
        let fakes = Fakes::default();
        let dir = tempfile::tempdir().unwrap();
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("agy");

        assert_eq!(h.models().await, ["gemini-4-hydrogen", "gemini-4-neon"]);
    }

    #[test]
    fn a_harness_that_isnt_there_cant_be_the_current_one() {
        let err = Harnesses::new(Vec::new(), "pi", Arc::new(Choice::new("off")), Preferences::new("/nowhere/preferences.json".into())).err();
        assert_eq!(err, Some("The \"pi\" harness isn't there: use ".into()));
    }
}
