//! The harnesses the chat can switch between, each with the models it runs and the efforts it runs at.
//! Each conversation runs with its own picks, whichever the chat shows: a switch applies only to the
//! shown conversation (saved immediately when one is open; kept for the one the next message starts
//! when *New conversation* is shown), leaving the default picks for new conversations untouched.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::agent::Assistant;
use crate::agent::model::Choice;
use crate::agent::model::ollama::Ollama;
use crate::agent::preferences::{Picks, Preferences};

/// The models a harness can be switched to.
pub enum Models {
    Listed(Vec<String>),
    /// Every model Ollama has installed; the one switched from is unloaded.
    Local(Arc<dyn Ollama>),
    /// What `agy models` (this command) lists, without the effort each name ends in, as agy takes that
    /// apart.
    Agy(Vec<String>),
    /// What `codex app-server` returns from `model/list`.
    Codex(String),
    /// What `claude -p --input-format stream-json --output-format stream-json --verbose` returns from `initialize`.
    Claude(String),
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
    /// The program it runs, if it runs one: offered in the chat only while that's installed.
    pub binary: Option<PathBuf>,
}

impl Agent {
    pub fn installed(&self) -> bool {
        self.binary.as_deref().is_none_or(Path::is_file)
    }
}

/// What a subtask, or a command, is asked to run with instead of its conversation's picks.
#[derive(Debug, Default)]
pub struct Overrides {
    pub harness: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Overrides {
    pub fn any(&self) -> bool {
        self.harness.is_some() || self.model.is_some() || self.effort.is_some()
    }
}

/// The default picks for new conversations: from preferences.json when set, else from settings.
struct Defaults {
    harness: String,
    effort: String,
    models: HashMap<&'static str, String>,
}

pub struct Harnesses {
    agents: Vec<Agent>,
    /// The harness settings name, offered in the chat even while it isn't installed.
    configured: String,
    defaults: Mutex<Defaults>,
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
            agents, configured: harness.into(), defaults: Mutex::new(defaults), preferences, new: Mutex::default(), local: Arc::new(Choice::new("")), stale: Mutex::default(), listed: Mutex::default(),
        };
        harnesses.local = Arc::new(Choice::new(&harnesses.default_model("builtin")));
        harnesses.new = Mutex::new(harnesses.default_picks());
        Ok(harnesses)
    }

    fn default_model(&self, harness: &str) -> String {
        self.defaults.lock().unwrap().models.get(harness).cloned().unwrap_or_default()
    }

    fn default_picks(&self) -> Picks {
        let (harness, effort) = {
            let defaults = self.defaults.lock().unwrap();
            (defaults.harness.clone(), defaults.effort.clone())
        };
        self.fit(Picks { harness, model: String::new(), effort })
    }

    /// What new conversations start with, the effort one the harness can run at.
    pub fn defaults(&self) -> Picks {
        self.default_picks()
    }

    pub fn setup(&self) -> Vec<Picks> {
        let mut selected = self.preferences.setup();
        let defaults = self.defaults();
        selected.retain(|p| p.harness != defaults.harness);
        selected.insert(0, defaults);
        selected
    }

    /// Keeps setup's choices, with [skills_dir] as the skills folder, in one write.
    pub fn finish_setup(&self, picks: &Picks, selected: &[Picks], ready: &[Picks], skills_dir: &Path) -> Result<(), String> {
        if !ready.contains(picks) || ready.iter().any(|p| !selected.contains(p) || self.get(&p.harness).is_none()) {
            return Err("Choose a tested default first.".into());
        }
        let mut defaults = self.defaults.lock().unwrap();
        self.preferences.finish_setup(picks, selected, ready, skills_dir).map_err(|e| format!("Could not save preferences: {e}"))?;
        defaults.harness.clone_from(&picks.harness);
        defaults.effort.clone_from(&picks.effort);
        for p in ready {
            defaults.models.insert(self.agent(&p.harness).name, p.model.clone());
        }
        Ok(())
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

    /// What a run in [conversation] (or, for none, one with the default picks) runs with: its picks as
    /// [overrides] changes them, a harness given without a model running its default model. An error
    /// names an override it can't run.
    pub async fn overridden(&self, conversation: Option<&str>, overrides: &Overrides) -> Result<Picks, String> {
        let mut picks = conversation.map_or_else(|| self.default_picks(), |conversation| self.picks_for(conversation));
        if let Some(harness) = &overrides.harness {
            let agent = self.get(harness).ok_or_else(|| format!("there's no harness {harness:?}: there are {}", self.names().join(", ")))?;
            picks.harness = agent.name.into();
            picks.model = String::new();
        }
        let agent = self.agent(&picks.harness);
        if let Some(model) = &overrides.model {
            if !self.models_of(agent).await.contains(model) {
                return Err(format!("{} has no model {model:?}", agent.name));
            }
            picks.model = model.clone();
        }
        if let Some(effort) = &overrides.effort {
            if !agent.efforts.contains(&effort.as_str()) {
                return Err(format!("{} can't run at the effort {effort:?}: it runs at {}", agent.name, agent.efforts.join(", ")));
            }
            picks.effort = effort.clone();
        }
        Ok(self.fit(picks))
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

    /// The harnesses the chat offers: those installed or configured, whichever setup picked.
    pub fn names(&self) -> Vec<&'static str> {
        self.agents.iter()
            .filter(|agent| agent.installed() || agent.name == self.configured)
            .map(|agent| agent.name).collect()
    }

    /// Every harness, as *Defaults for new conversations* offers them, ready or not.
    pub fn all(&self) -> Vec<&'static str> {
        self.agents.iter().map(|agent| agent.name).collect()
    }

    pub fn get(&self, name: &str) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.name == name)
    }

    /// One of them, by the [name] picks were fitted with.
    fn agent(&self, name: &str) -> &Agent {
        self.get(name).or_else(|| {
            let default = self.defaults.lock().unwrap().harness.clone();
            self.get(&default)
        }).expect("the default harness is one of them")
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
        self.models_of(self.agent(&self.picks(shown).harness)).await
    }

    /// The models [agent] can be switched to.
    pub async fn models_of(&self, agent: &Agent) -> Vec<String> {
        match &agent.models {
            Models::Listed(models) => models.clone(),
            Models::Local(ollama) => match ollama.installed_models().await {
                Ok(models) => models,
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
            Models::Codex(binary) => {
                if let Some(models) = self.listed.lock().unwrap().get(agent.name) {
                    return models.clone();
                }
                let models = codex_models(binary).await;
                if !models.is_empty() {
                    self.listed.lock().unwrap().insert(agent.name, models.clone());
                }
                models
            }
            Models::Claude(binary) => {
                if let Some(models) = self.listed.lock().unwrap().get(agent.name) {
                    return models.clone();
                }
                let models = claude_models(binary).await;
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

/// The models `codex app-server` reports from `model/list`.
async fn codex_models(binary: &str) -> Vec<String> {
    let run = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let child = tokio::process::Command::new(binary)
            .arg("app-server")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("can't run {binary} app-server: {e}"))?;
        let mut server = crate::agent::codex::app_server::AppServer::start(child).await?;
        let result = server.request("model/list", serde_json::json!({})).await?;
        Ok::<Vec<String>, String>(result["data"].as_array().into_iter().flatten()
            .filter_map(|m| m["id"].as_str().map(String::from))
            .collect())
    }).await;
    match run {
        Ok(Ok(models)) => models,
        Ok(Err(e)) => {
            log::warn!("Can't list Codex's models: {e}");
            Vec::new()
        }
        Err(_) => {
            log::warn!("Can't list Codex's models: timed out");
            Vec::new()
        }
    }
}

/// The models `claude` reports from its stream-json `initialize` control request.
async fn claude_models(binary: &str) -> Vec<String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let run = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let mut child = tokio::process::Command::new(binary)
            .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("can't run {binary}: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        let mut stdout = BufReader::new(child.stdout.take().ok_or("no stdout")?).lines();
        let req = "{\"type\":\"control_request\",\"request_id\":\"1\",\"request\":{\"subtype\":\"initialize\"}}\n";
        stdin.write_all(req.as_bytes()).await.map_err(|e| format!("can't write to {binary}: {e}"))?;
        stdin.flush().await.map_err(|e| format!("can't flush {binary}: {e}"))?;
        while let Some(line) = stdout.next_line().await.map_err(|e| format!("can't read {binary}: {e}"))? {
            let Ok(msg) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            if msg["type"] != "control_response" || msg["response"]["request_id"] != "1" {
                continue;
            }
            if msg["response"]["subtype"] == "error" {
                return Err(msg["response"]["error"].as_str().unwrap_or("initialize failed").to_string());
            }
            return Ok(msg["response"]["response"]["models"].as_array().into_iter().flatten()
                .filter_map(|m| m["value"].as_str().map(String::from))
                .collect());
        }
        Err(format!("{binary} exited before answering initialize"))
    }).await;
    match run {
        Ok(Ok(models)) => models,
        Ok(Err(e)) => {
            log::warn!("Can't list Claude's models: {e}");
            Vec::new()
        }
        Err(_) => {
            log::warn!("Can't list Claude's models: timed out");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::Fakes;

    fn harnesses(fakes: &Fakes, preferences: &std::path::Path) -> Harnesses {
        let agent = |name: &'static str, model: &str, models: Models, efforts: &'static [&'static str]| Agent {
            name,
            assistant: Arc::new(crate::agent::claude_code::ClaudeCode::new(crate::agent::tests::harness(fakes, name, model, "off"),
                crate::agent::tests::fake("claude"), Box::new(crate::agent::sessions::uuid))),
            model: model.into(),
            models,
            efforts,
            binary: None,
        };
        let models = |list: &[&str]| Models::Listed(list.iter().map(|m| m.to_string()).collect());
        Harnesses::new(vec![
            agent("claude", "haiku", models(&["haiku", "opus"]), &["low", "medium", "high"]),
            agent("builtin", "gemma4:e4b", models(&["gemma4:e4b", "gemma4:12b"]), &["off", "low", "medium", "high"]),
            agent("agy", "gemini", Models::Agy(vec![crate::agent::tests::fake("agy"), "models".into()]), &["low", "medium", "high"]),
        ], "builtin", "off", Arc::new(Preferences::new(preferences.join("preferences.json")))).unwrap()
    }

    fn picks(harness: &str, model: &str, effort: &str) -> Picks {
        Picks { harness: harness.into(), model: model.into(), effort: effort.into() }
    }

    #[test]
    fn setup_requires_a_ready_default_and_keeps_existing_conversations() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        let old = h.defaults();
        h.ran_with("old", &old);
        let local = picks("builtin", "gemma4:12b", "medium");
        let hosted = picks("claude", "opus", "high");
        let both = [hosted.clone(), local.clone()];
        let skills = dir.path().join("skills");
        assert!(h.finish_setup(&hosted, &both, std::slice::from_ref(&local), &skills).is_err());
        assert_eq!(h.defaults(), old);
        h.finish_setup(&hosted, &both, &both, &skills).unwrap();
        assert_eq!(h.defaults(), hosted);
        assert_eq!(h.picks(None), old);
        let restarted = harnesses(&fakes, dir.path());
        assert_eq!(restarted.setup(), both);
        assert_eq!(restarted.picks_for("old"), old);
        assert_eq!(restarted.default_model("builtin"), local.model);
        let saved = crate::agent::preferences::advanced(&dir.path().join("preferences.json")).unwrap();
        assert_eq!(saved["skills_dir"], skills.display().to_string());
    }

    // CHAT-11
    #[test]
    fn the_chat_offers_every_installed_harness_whichever_setup_picked() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.ran_with("old", &picks("builtin", "gemma4:12b", "medium"));
        let hosted = picks("claude", "opus", "high");
        h.finish_setup(&hosted, std::slice::from_ref(&hosted), std::slice::from_ref(&hosted), dir.path()).unwrap();
        let h = harnesses(&fakes, dir.path());
        assert_eq!(h.names(), ["claude", "builtin", "agy"]);
        assert_eq!(h.picks_for("old"), picks("builtin", "gemma4:12b", "medium"));
    }

    #[test]
    fn failed_setup_save_keeps_the_previous_defaults() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        let old = h.defaults();
        let p = picks("claude", "opus", "high");
        let ready = std::slice::from_ref(&p);
        std::fs::create_dir(dir.path().join("preferences.json")).unwrap();
        assert!(h.finish_setup(&p, ready, ready, dir.path()).is_err());
        assert_eq!(h.defaults(), old);
    }

    // SUBTASK-2
    #[tokio::test]
    async fn a_subtask_runs_with_its_parents_picks_as_overridden() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.ran_with("parent", &picks("claude", "opus", "high"));
        let overrides = |harness: Option<&str>, model: Option<&str>, effort: Option<&str>| Overrides {
            harness: harness.map(Into::into), model: model.map(Into::into), effort: effort.map(Into::into),
        };
        assert_eq!(h.overridden(Some("parent"), &Overrides::default()).await.unwrap(), picks("claude", "opus", "high"));
        assert_eq!(h.overridden(Some("parent"), &overrides(None, Some("haiku"), Some("low"))).await.unwrap(), picks("claude", "haiku", "low"));
        assert_eq!(h.overridden(Some("parent"), &overrides(Some("builtin"), None, None)).await.unwrap(), picks("builtin", "gemma4:e4b", "high"));
        assert_eq!(h.overridden(Some("parent"), &overrides(Some("builtin"), Some("gemma4:12b"), Some("off"))).await.unwrap(),
                   picks("builtin", "gemma4:12b", "off"));
        assert_eq!(h.overridden(Some("unknown"), &Overrides::default()).await.unwrap(), picks("builtin", "gemma4:e4b", "off"));
        for wrong in [overrides(Some("nope"), None, None), overrides(None, Some("gemma4:12b"), None), overrides(None, None, Some("off"))] {
            assert!(h.overridden(Some("parent"), &wrong).await.is_err(), "{wrong:?}");
        }
        assert_eq!(h.picks_for("parent"), picks("claude", "opus", "high"));
        assert_eq!(h.defaults(), picks("builtin", "gemma4:e4b", "off"));
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_the_harness_offers_its_models_and_efforts_and_leaves_defaults_untouched() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        assert_eq!(h.picks(Some("s1")), picks("builtin", "gemma4:e4b", "off"));

        h.switch_harness("claude", Some("s1"));
        h.switch_harness("codex", Some("s1")); // not one of them

        assert_eq!(h.models(Some("s1")).await, ["haiku", "opus"]);
        assert_eq!(h.efforts(Some("s1")), &["low", "medium", "high"][..]);
        assert_eq!(h.picks(Some("s1")), picks("claude", "haiku", "low")); // it can't run "off"
        // Saved for s1 immediately, defaults unchanged
        let restarted = harnesses(&fakes, dir.path());
        assert_eq!(restarted.picks(None), picks("builtin", "gemma4:e4b", "off"));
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
        assert_eq!(h.picks(Some("s2")), picks("builtin", "gemma4:e4b", "off"));
        let restarted = harnesses(&fakes, dir.path());
        assert_eq!(restarted.picks(None), picks("builtin", "gemma4:e4b", "off"));
        assert_eq!(restarted.picks(Some("s1")), picks("claude", "opus", "high"));
    }

    // CHAT-11
    #[tokio::test]
    async fn new_conversations_picks_go_to_the_one_it_starts_and_opening_it_again_goes_back_to_defaults() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude", None);
        h.switch_model("opus", None).await;
        assert_eq!(h.picks_for("s1"), picks("builtin", "gemma4:e4b", "off"));

        h.start("s1");
        assert_eq!(h.picks(Some("s1")), picks("claude", "opus", "low"));
        h.open(None);
        assert_eq!(h.picks(None), picks("builtin", "gemma4:e4b", "off"));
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
        h.ran_with("s1", &picks("builtin", "gemma4:e4b", "off"));
        h.ran_with("s2", &picks("agy", "gemini", "high"));
        h.ran_with("s3", &picks("codex", "gpt", "high")); // not one of them

        assert_eq!(h.picks_for("s1"), picks("builtin", "gemma4:e4b", "off"));
        assert_eq!(h.picks_for("s2"), picks("agy", "gemini", "high"));
        // the defaults from preferences.json
        assert_eq!(h.picks_for("new"), picks("claude", "opus", "low"));
        assert_eq!(h.picks_for("s3"), picks("claude", "opus", "low"));
    }

    #[tokio::test]
    async fn the_local_model_follows_what_the_shown_conversation_runs_and_the_one_switched_from_is_stale() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.ran_with("s1", &picks("builtin", "gemma4:12b", "off"));
        h.ran_with("s2", &picks("claude", "haiku", "low"));

        h.open(Some("s1"));
        assert_eq!(h.local_model().get(), "gemma4:12b");
        h.open(Some("s2"));
        assert_eq!(h.local_model().get(), "gemma4:e4b");
        assert_eq!(*h.stale.lock().unwrap(), ["gemma4:e4b", "gemma4:12b"]);
    }

    // AGENT-4, AGENT-5
    #[tokio::test]
    async fn default_picks_are_saved_at_once_and_only_new_conversations_take_them() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude", Some("s1"));
        h.switch_model("opus", None).await;
        h.open(None);
        assert_eq!(h.defaults(), picks("builtin", "gemma4:e4b", "off"));

        h.set_default_harness("claude");
        assert_eq!(h.defaults(), picks("claude", "haiku", "low")); // its kept model; it can't run "off"
        assert_eq!(h.models_of(h.get("claude").unwrap()).await, ["haiku", "opus"]);
        h.set_default_model("opus").await;
        h.set_default_model("gpt").await; // not one of claude's
        h.set_default_effort("high");
        h.set_default_effort("off"); // not one of claude's
        h.set_default_harness("codex"); // not one of them

        assert_eq!(h.defaults(), picks("claude", "opus", "high"));
        assert_eq!(h.picks(None), picks("builtin", "gemma4:e4b", "off")); // the conversation shown keeps its own
        assert_eq!(h.picks_for("s1"), picks("claude", "haiku", "low"));
        let restarted = harnesses(&fakes, dir.path());
        assert_eq!(restarted.defaults(), picks("claude", "opus", "high"));
        restarted.open(None);
        assert_eq!(restarted.picks(None), picks("claude", "opus", "high"));
        h.set_default_harness("builtin");
        assert_eq!(harnesses(&fakes, dir.path()).defaults(), picks("builtin", "gemma4:e4b", "high"));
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

    // CHAT-28
    #[tokio::test]
    async fn the_local_harness_offers_every_model_ollama_has_installed() {
        struct Installed;
        impl Ollama for Installed {
            fn installed_models(&self) -> crate::BoxFuture<'_, Result<Vec<String>, String>> {
                Box::pin(async {
                    Ok(["gemma4:e4b", "gpt-oss:120b-cloud", "qwen3:8b"]
                        .map(String::from).to_vec())
                })
            }
            fn loaded_models(&self) -> crate::BoxFuture<'_, Result<Vec<String>, String>> { unreachable!() }
            fn load<'a>(&'a self, _: &'a str) -> crate::BoxFuture<'a, Result<(), String>> { unreachable!() }
            fn unload<'a>(&'a self, _: &'a str) -> crate::BoxFuture<'a, Result<(), String>> { unreachable!() }
            fn context_length<'a>(&'a self, _: &'a str) -> crate::BoxFuture<'a, Option<usize>> { unreachable!() }
        }
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let mut agent = harnesses(&fakes, dir.path()).agents.remove(1);
        agent.models = Models::Local(Arc::new(Installed));
        let h = Harnesses::new(vec![agent], "builtin", "off", Arc::new(Preferences::new(dir.path().join("preferences.json")))).unwrap();

        assert_eq!(h.models_of(h.get("builtin").unwrap()).await, ["gemma4:e4b", "gpt-oss:120b-cloud", "qwen3:8b"]);
    }

    // CHAT-29
    #[tokio::test]
    async fn codex_and_claude_list_models_from_their_binaries_with_no_fallback() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let mut codex = harnesses(&fakes, dir.path()).agents.remove(0);
        codex.name = "codex";
        codex.models = Models::Codex(crate::agent::tests::fake("codex"));
        let mut claude = harnesses(&fakes, dir.path()).agents.remove(0);
        claude.name = "claude";
        claude.models = Models::Claude(crate::agent::tests::fake("claude"));
        let h = Harnesses::new(vec![codex, claude], "codex", "low", Arc::new(Preferences::new(dir.path().join("preferences.json")))).unwrap();

        assert_eq!(h.models_of(h.get("codex").unwrap()).await, ["gpt-6.3-astra", "gpt-6-luna", "gpt-5.6-luna"]);
        assert_eq!(h.models_of(h.get("claude").unwrap()).await, ["default", "opus", "sonnet", "claude-haiku-5-5"]);

        let missing = Harnesses::new(vec![
            Agent { name: "codex", models: Models::Codex("/no/such/codex".into()), ..harnesses(&fakes, dir.path()).agents.remove(0) },
            Agent { name: "claude", models: Models::Claude("/no/such/claude".into()), ..harnesses(&fakes, dir.path()).agents.remove(0) },
        ], "codex", "low", Arc::new(Preferences::new(dir.path().join("p2.json")))).unwrap();
        assert!(missing.models_of(missing.get("codex").unwrap()).await.is_empty());
        assert!(missing.models_of(missing.get("claude").unwrap()).await.is_empty());
    }
}
