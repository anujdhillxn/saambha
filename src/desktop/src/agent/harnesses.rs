//! The harnesses the chat can switch between, each with the models it runs and the efforts it runs at.
//! Each conversation runs with its own picks, whichever the chat shows: a switch applies only to the
//! shown conversation (saved immediately when one is open; kept for the one the next message starts
//! when *New conversation* is shown), leaving the default picks for new conversations untouched.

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
    /// Runs each conversation with the model and effort it picked.
    pub assistant: Arc<dyn Assistant>,
    /// The model it runs unless preferences.json picks another.
    pub model: String,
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
    defaults: Defaults,
    preferences: Arc<Preferences>,
    /// What the conversation the next message starts runs with, while *New conversation* is shown.
    new: Mutex<Picks>,
    /// The builtin harness's model the shown conversation runs (its default, for one in another harness).
    local: Arc<Choice>,
    /// Local models the shown conversation switched from, to unload before the next command.
    stale: Mutex<Vec<String>>,
    /// What the CLIs listed, as listing takes them seconds.
    listed: Mutex<HashMap<&'static str, Vec<String>>>,
}

impl Harnesses {
    /// [agents], new conversations running in [harness] (one of them) at [effort], unless [preferences]
    /// pick others.
    pub fn new(agents: Vec<Agent>, harness: &str, effort: &str, preferences: Arc<Preferences>) -> Result<Harnesses, String> {
        let names: Vec<&str> = agents.iter().map(|agent| agent.name).collect();
        if !names.contains(&harness) {
            return Err(format!("The {harness:?} harness isn't there: use {}", names.join(", ")));
        }
        let models = agents.iter().map(|agent| (agent.name, preferences.model(agent.name).unwrap_or_else(|| agent.model.clone()))).collect();
        let defaults = Defaults {
            harness: preferences.harness().filter(|picked| names.contains(&picked.as_str())).unwrap_or(harness.into()),
            effort: preferences.effort().unwrap_or(effort.into()),
            models,
        };
        let mut harnesses = Harnesses {
            agents, defaults, preferences, new: Mutex::default(), local: Arc::new(Choice::new("")), stale: Mutex::default(), listed: Mutex::default(),
        };
        harnesses.local = Arc::new(Choice::new(&harnesses.default_model("builtin")));
        harnesses.new = Mutex::new(harnesses.default_picks());
        Ok(harnesses)
    }

    fn default_model(&self, harness: &str) -> String {
        self.defaults.models.get(harness).cloned().unwrap_or_default()
    }

    fn default_picks(&self) -> Picks {
        self.fit(Picks { harness: self.defaults.harness.clone(), model: String::new(), effort: self.defaults.effort.clone() })
    }

    /// [picks], with the harness's default model for none, and its least effort for one it can't run at.
    fn fit(&self, mut picks: Picks) -> Picks {
        let efforts = self.agent(&picks.harness).efforts;
        if picks.model.is_empty() {
            picks.model = self.default_model(&picks.harness);
        }
        if !efforts.contains(&picks.effort.as_str()) {
            picks.effort = efforts[0].into();
        }
        picks
    }

    /// What [conversation] runs with: what it saved in preferences, or the default picks.
    pub fn picks_for(&self, conversation: &str) -> Picks {
        self.preferences.conversation(conversation).filter(|picks| self.get(&picks.harness).is_some())
            .map_or_else(|| self.default_picks(), |picks| self.fit(picks))
    }

    /// What the [shown] conversation runs with, or for *New conversation* ([None]), what the next
    /// message's does.
    pub fn picks(&self, shown: Option<&str>) -> Picks {
        match shown {
            Some(conversation) => self.picks_for(conversation),
            None => self.new.lock().unwrap().clone(),
        }
    }

    /// [conversation] starts from *New conversation*: it runs with what was picked there.
    pub fn start(&self, conversation: &str) {
        let picks = self.new.lock().unwrap().clone();
        self.preferences.ran(conversation, &picks);
    }

    /// The chat shows [conversation], or *New conversation* ([None]), which starts from the default picks.
    pub fn open(&self, conversation: Option<&str>) {
        if conversation.is_none() {
            *self.new.lock().unwrap() = self.default_picks();
        }
        self.shows(&self.picks(conversation));
    }

    /// [conversation] runs with [picks].
    pub fn ran_with(&self, conversation: &str, picks: &Picks) {
        self.preferences.ran(conversation, picks);
    }

    /// What [conversation] runs with, kept as its own so its harness runs it with them, and that harness.
    pub fn running(&self, conversation: &str) -> (Picks, Arc<dyn Assistant>) {
        let picks = self.picks_for(conversation);
        self.preferences.ran(conversation, &picks);
        let assistant = self.assistant(&picks);
        (picks, assistant)
    }

    /// Unloads the local models the shown conversation switched from, but [running], about to run.
    pub async fn unload_stale(&self, running: &str) {
        let stale = std::mem::take(&mut *self.stale.lock().unwrap());
        let Some(Models::Local(ollama)) = self.get("builtin").map(|agent| &agent.models) else { return };
        for model in stale.into_iter().filter(|model| model != running) {
            if let Err(e) = ollama.unload(&model).await {
                log::warn!("Can't unload {model}: {e}");
            }
        }
    }

    /// The builtin harness's model the shown conversation runs, as it's switched.
    pub fn local_model(&self) -> Arc<Choice> {
        self.local.clone()
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.agents.iter().map(|agent| agent.name).collect()
    }

    pub fn get(&self, name: &str) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.name == name)
    }

    /// One of them, by the [name] picks were fitted with.
    fn agent(&self, name: &str) -> &Agent {
        self.get(name).or_else(|| self.get(&self.defaults.harness)).expect("the default harness is one of them")
    }

    /// The harness that runs with [picks].
    pub fn assistant(&self, picks: &Picks) -> Arc<dyn Assistant> {
        self.agent(&picks.harness).assistant.clone()
    }

    /// The [shown] conversation (or *New conversation*, [None]) runs with [picks] from now on.
    fn pick(&self, shown: Option<&str>, picks: Picks) {
        match shown {
            Some(conversation) => self.preferences.ran(conversation, &picks),
            None => *self.new.lock().unwrap() = picks.clone(),
        }
        self.shows(&picks);
    }

    /// The chat shows a conversation that runs with [picks]: a local model switched from is stale.
    fn shows(&self, picks: &Picks) {
        let model = if picks.harness == "builtin" { picks.model.clone() } else { self.default_model("builtin") };
        let old = self.local.get();
        if model != old {
            self.local.set(&model);
            self.stale.lock().unwrap().push(old);
        }
    }

    pub fn switch_harness(&self, name: &str, shown: Option<&str>) {
        let picks = self.picks(shown);
        if self.get(name).is_none() || name == picks.harness {
            return;
        }
        log::info!("Switched the harness from {} to {name}", picks.harness);
        // keeping the effort where it can, at the new harness's default model
        self.pick(shown, self.fit(Picks { harness: name.into(), model: String::new(), effort: picks.effort }));
    }

    /// The models the [shown] conversation's harness can be switched to.
    pub async fn models(&self, shown: Option<&str>) -> Vec<String> {
        let agent = self.agent(&self.picks(shown).harness);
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

    /// Switches the [shown] conversation's harness to [model], one of its models.
    pub async fn switch_model(&self, model: &str, shown: Option<&str>) {
        let picks = self.picks(shown);
        if picks.model == model || !self.models(shown).await.iter().any(|m| m == model) {
            return;
        }
        log::info!("Switched {}'s model from {} to {model}", picks.harness, picks.model);
        self.pick(shown, Picks { model: model.into(), ..picks });
        self.unload_stale(model).await;
    }

    /// The efforts the [shown] conversation's harness can run at.
    pub fn efforts(&self, shown: Option<&str>) -> &'static [&'static str] {
        self.agent(&self.picks(shown).harness).efforts
    }

    pub fn switch_effort(&self, effort: &str, shown: Option<&str>) {
        if !self.efforts(shown).contains(&effort) {
            return;
        }
        self.pick(shown, Picks { effort: effort.into(), ..self.picks(shown) });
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
            model: model.into(),
            models,
            efforts,
        };
        let models = |list: &[&str]| Models::Listed(list.iter().map(|m| m.to_string()).collect());
        Harnesses::new(vec![
            agent("claude", "haiku", models(&["haiku", "opus"]), &["low", "medium", "high"]),
            agent("builtin", "saambha-gemma", models(&["saambha-gemma", "saambha-big"]), &["off", "low", "medium", "high"]),
            agent("agy", "gemini", Models::Agy(vec![crate::agent::tests::fake("agy"), "models".into()]), &["low", "medium", "high"]),
        ], "builtin", "off", Arc::new(Preferences::new(preferences.join("preferences.json")))).unwrap()
    }

    fn picks(harness: &str, model: &str, effort: &str) -> Picks {
        Picks { harness: harness.into(), model: model.into(), effort: effort.into() }
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_the_harness_offers_its_models_and_efforts_and_leaves_defaults_untouched() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        assert_eq!(h.picks(Some("s1")), picks("builtin", "saambha-gemma", "off"));

        h.switch_harness("claude", Some("s1"));
        h.switch_harness("codex", Some("s1")); // not one of them

        assert_eq!(h.models(Some("s1")).await, ["haiku", "opus"]);
        assert_eq!(h.efforts(Some("s1")), &["low", "medium", "high"][..]);
        assert_eq!(h.picks(Some("s1")), picks("claude", "haiku", "low")); // it can't run "off"
        // Saved for s1 immediately, defaults unchanged
        let restarted = harnesses(&fakes, dir.path());
        assert_eq!(restarted.picks(None), picks("builtin", "saambha-gemma", "off"));
        assert_eq!(restarted.picks(Some("s1")), picks("claude", "haiku", "low"));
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

        assert_eq!(h.picks(Some("s1")), picks("claude", "opus", "high"));
        assert_eq!(h.picks(Some("s2")), picks("builtin", "saambha-gemma", "off"));
        let restarted = harnesses(&fakes, dir.path());
        assert_eq!(restarted.picks(None), picks("builtin", "saambha-gemma", "off"));
        assert_eq!(restarted.picks(Some("s1")), picks("claude", "opus", "high"));
    }

    // CHAT-11
    #[tokio::test]
    async fn new_conversations_picks_go_to_the_one_it_starts_and_opening_it_again_goes_back_to_defaults() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude", None);
        h.switch_model("opus", None).await;
        assert_eq!(h.picks_for("s1"), picks("builtin", "saambha-gemma", "off"));

        h.start("s1");
        assert_eq!(h.picks(Some("s1")), picks("claude", "opus", "low"));
        h.open(None);
        assert_eq!(h.picks(None), picks("builtin", "saambha-gemma", "off"));
        assert_eq!(h.picks(Some("s1")), picks("claude", "opus", "low"));
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_harness_starts_at_that_harness_default_model() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude", Some("s1"));
        h.switch_model("opus", Some("s1")).await;

        h.switch_harness("claude", Some("s2"));
        assert_eq!(h.picks(Some("s2")), picks("claude", "haiku", "low"));
    }

    // CHAT-16
    #[test]
    fn a_conversation_runs_with_its_own_picks_or_the_defaults() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        std::fs::write(dir.path().join("preferences.json"), r#"{"harness":"claude","effort":"low","models":{"claude":"opus"}}"#).unwrap();
        let h = harnesses(&fakes, dir.path());
        h.ran_with("s1", &picks("builtin", "saambha-gemma", "off"));
        h.ran_with("s2", &picks("agy", "gemini", "high"));
        h.ran_with("s3", &picks("codex", "gpt", "high")); // not one of them

        assert_eq!(h.picks_for("s1"), picks("builtin", "saambha-gemma", "off"));
        assert_eq!(h.picks_for("s2"), picks("agy", "gemini", "high"));
        // the defaults from preferences.json
        assert_eq!(h.picks_for("new"), picks("claude", "opus", "low"));
        assert_eq!(h.picks_for("s3"), picks("claude", "opus", "low"));
    }

    #[tokio::test]
    async fn the_local_model_follows_what_the_shown_conversation_runs_and_the_one_switched_from_is_stale() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.ran_with("s1", &picks("builtin", "saambha-big", "off"));
        h.ran_with("s2", &picks("claude", "haiku", "low"));

        h.open(Some("s1"));
        assert_eq!(h.local_model().get(), "saambha-big");
        h.open(Some("s2"));
        assert_eq!(h.local_model().get(), "saambha-gemma");
        assert_eq!(*h.stale.lock().unwrap(), ["saambha-gemma", "saambha-big"]);
    }

    #[tokio::test]
    async fn agys_models_are_named_without_their_effort() {
        let fakes = Fakes::default();
        let dir = tempfile::tempdir().unwrap();
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("agy", None);

        assert_eq!(h.models(None).await, ["gemini-4-hydrogen", "gemini-4-neon"]);
    }

    #[test]
    fn new_conversations_harness_must_be_there() {
        let err = Harnesses::new(Vec::new(), "pi", "off", Arc::new(Preferences::new("/nowhere/preferences.json".into()))).err();
        assert_eq!(err, Some("The \"pi\" harness isn't there: use ".into()));
    }
}
