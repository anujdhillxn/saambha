//! The harnesses the chat can switch between, each with the models it runs and the efforts it runs at.
//! Each conversation runs with its own picks, whichever the chat shows: a switch applies only to the
//! shown conversation (saved immediately when one is open; kept for the one the next message starts
//! when *New conversation* is shown), leaving the default picks for new conversations untouched.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use crate::agent::Assistant;
use crate::agent::model::Choice;
use crate::agent::preferences::{Pair, Picks, Preferences, Properties};

mod discovery;
pub use discovery::Models;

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

/// What a harness's model can be picked for, each held by one model at most.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role { NewChats, Titles, Tasks }

impl Role {
    pub const ALL: [Role; 3] = [Role::NewChats, Role::Titles, Role::Tasks];
}

pub struct Harnesses {
    agents: Vec<Agent>,
    /// The harness settings name: new conversations' unless preferences pick another, and offered in the
    /// chat even while it isn't installed.
    configured: String,
    /// The effort settings name, for a model that has none of its own.
    effort: String,
    preferences: Arc<Preferences>,
    /// What the conversation the next message starts runs with, while *New conversation* is shown.
    new: watch::Sender<Picks>,
    /// The builtin harness's model the shown conversation runs (its default, for one in another harness).
    local: Arc<Choice>,
    /// Local models the shown conversation switched from, to unload before the next command.
    stale: Mutex<Vec<String>>,
    discovery: discovery::Discovery,
}

impl Harnesses {
    /// [agents], new conversations running in [harness] (one of them) at [effort], unless [preferences]
    /// pick others.
    pub fn new(agents: Vec<Agent>, harness: &str, effort: &str, preferences: Arc<Preferences>) -> Result<Harnesses, String> {
        let names: Vec<&str> = agents.iter().map(|agent| agent.name).collect();
        if !names.contains(&harness) {
            return Err(format!("The {harness:?} harness isn't there: use {}", names.join(", ")));
        }
        let mut harnesses = Harnesses {
            agents, configured: harness.into(), effort: effort.into(), preferences, new: watch::Sender::default(), local: Arc::new(Choice::new("")), stale: Mutex::default(), discovery: discovery::Discovery::default(),
        };
        harnesses.local = Arc::new(Choice::new(&harnesses.default_model("builtin")));
        harnesses.new.send_replace(harnesses.defaults());
        Ok(harnesses)
    }

    /// The model [harness] runs unless told another.
    pub fn default_model(&self, harness: &str) -> String {
        self.preferences.model(harness).or_else(|| self.get(harness).map(|agent| agent.model.clone())).unwrap_or_default()
    }

    /// The effort set for [pair], if its harness can run at it.
    fn own_effort(&self, pair: &Pair) -> Option<String> {
        self.preferences.properties(pair).effort.filter(|effort| self.agent(&pair.harness).efforts.contains(&effort.as_str()))
    }

    /// [pair] at the effort it starts at: its own, else its harness's default.
    pub fn starting(&self, pair: Pair) -> Picks {
        let effort = self.own_effort(&pair).or_else(|| self.preferences.effort()).unwrap_or_else(|| self.effort.clone());
        self.fit(Picks { harness: pair.harness, model: pair.model, effort })
    }

    fn default_harness(&self) -> String {
        self.preferences.harness().filter(|picked| self.get(picked).is_some()).unwrap_or_else(|| self.configured.clone())
    }

    /// What new conversations start with.
    pub fn defaults(&self) -> Picks {
        let harness = self.default_harness();
        self.starting(Pair { model: self.default_model(&harness), harness })
    }

    /// [pair] at the effort settings name, as an agent runs.
    pub fn configured(&self, pair: Pair) -> Picks {
        self.fit(Picks { harness: pair.harness, model: pair.model, effort: self.effort.clone() })
    }

    /// What scheduled tasks run with: the model picked for them, else what new conversations do.
    pub fn task_picks(&self) -> Picks {
        self.holder(Role::Tasks).map_or_else(|| self.defaults(), |pair| self.starting(pair))
    }

    /// What writes titles: the model picked for them, else the builtin harness's default.
    pub fn title_writer(&self) -> Pair {
        self.holder(Role::Titles).unwrap_or_else(|| Pair { harness: "builtin".into(), model: self.default_model("builtin") })
    }

    /// The model that has [role], if one does.
    pub fn holder(&self, role: Role) -> Option<Pair> {
        match role {
            Role::NewChats => Some(self.defaults().pair()),
            Role::Titles => self.preferences.titles(),
            Role::Tasks => self.preferences.tasks(),
        }.filter(|pair| self.get(&pair.harness).is_some())
    }

    /// Gives [pair] the role [role], taking it from the one that has it; kept across restarts.
    pub fn assign(&self, role: Role, pair: &Pair) {
        match role {
            Role::NewChats => self.preferences.set_default(pair),
            Role::Titles => self.preferences.set_titles(Some(pair.clone())),
            Role::Tasks => self.preferences.set_tasks(Some(pair.clone())),
        }
    }

    /// Leaves [role] to its fallback. New conversations always have a default, till another is assigned.
    pub fn unassign(&self, role: Role) {
        match role {
            Role::NewChats => {}
            Role::Titles => self.preferences.set_titles(None),
            Role::Tasks => self.preferences.set_tasks(None),
        }
    }

    pub fn properties(&self, pair: &Pair) -> Properties {
        self.preferences.properties(pair)
    }

    /// Changes what's set for [pair]; kept across restarts.
    pub fn update_properties(&self, pair: &Pair, update: impl FnOnce(&mut Properties)) {
        self.preferences.update_properties(pair, update);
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
        self.preferences.finish_setup(picks, selected, ready, skills_dir).map_err(|e| format!("Could not save preferences: {e}"))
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
            .map_or_else(|| self.defaults(), |picks| self.fit(picks))
    }

    /// What a run in [conversation] (or, for none, one with the default picks) runs with: its picks as
    /// [overrides] changes them, a harness given without a model running its default model. An error
    /// names an override it can't run.
    pub async fn overridden(&self, conversation: Option<&str>, overrides: &Overrides) -> Result<Picks, String> {
        self.change(conversation.map_or_else(|| self.defaults(), |conversation| self.picks_for(conversation)), overrides).await
    }

    /// Has [conversation], the one the chat shows if [shown], or the one the next message starts (None) run with its
    /// picks as [overrides] changes them, as overridden says, at the effort set for a model it's switched to
    /// unless one is given: what it runs with then.
    pub async fn repick(&self, conversation: Option<&str>, shown: bool, overrides: &Overrides) -> Result<Picks, String> {
        let before = self.picks(conversation);
        let mut picks = self.change(before.clone(), overrides).await?;
        if overrides.effort.is_none() && picks.pair() != before.pair() && let Some(effort) = self.own_effort(&picks.pair()) {
            picks.effort = effort;
        }
        self.keep(conversation, &picks);
        if shown {
            self.shows(&picks);
        }
        Ok(picks)
    }

    /// Whether [pair] is a harness and one of its models: why not, if it isn't.
    pub async fn check(&self, pair: &Pair) -> Result<(), String> {
        let agent = self.get(&pair.harness).ok_or_else(|| self.no_harness(&pair.harness))?;
        if pair.model != self.default_model(agent.name) && !self.models_of(agent).await.contains(&pair.model) {
            return Err(format!("{} has no model {:?}", agent.name, pair.model));
        }
        Ok(())
    }

    fn no_harness(&self, name: &str) -> String {
        format!("there's no harness {name:?}: there are {}", self.names().join(", "))
    }

    async fn change(&self, mut picks: Picks, overrides: &Overrides) -> Result<Picks, String> {
        if let Some(harness) = &overrides.harness {
            let agent = self.get(harness).ok_or_else(|| self.no_harness(harness))?;
            picks.harness = agent.name.into();
            picks.model = String::new();
        }
        let agent = self.agent(&picks.harness);
        if let Some(model) = &overrides.model {
            self.check(&Pair { harness: agent.name.into(), model: model.clone() }).await?;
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
            None => self.new.borrow().clone(),
        }
    }

    /// Told of what *New conversation* is to run with, as it changes.
    pub fn new_picks(&self) -> watch::Receiver<Picks> {
        self.new.subscribe()
    }

    /// [conversation] starts from *New conversation*: it runs with what was picked there.
    pub fn start(&self, conversation: &str) {
        let picks = self.new.borrow().clone();
        self.preferences.ran(conversation, &picks);
    }

    /// The chat shows [conversation], or *New conversation* ([None]), which starts from the default picks.
    pub fn open(&self, conversation: Option<&str>) {
        if conversation.is_none() {
            self.new.send_replace(self.defaults());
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

    /// Every harness, as *Harnesses & models* offers them, ready or not.
    pub fn all(&self) -> Vec<&'static str> {
        self.agents.iter().map(|agent| agent.name).collect()
    }

    pub fn get(&self, name: &str) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.name == name)
    }

    /// One of them, by the [name] picks were fitted with.
    fn agent(&self, name: &str) -> &Agent {
        self.get(name).or_else(|| self.get(&self.default_harness())).expect("the default harness is one of them")
    }

    /// The harness that runs with [picks].
    pub fn assistant(&self, picks: &Picks) -> Arc<dyn Assistant> {
        self.agent(&picks.harness).assistant.clone()
    }

    /// The [shown] conversation (or *New conversation*, [None]) runs with [picks] from now on.
    pub fn pick(&self, shown: Option<&str>, picks: Picks) {
        self.keep(shown, &picks);
        self.shows(&picks);
    }

    fn keep(&self, conversation: Option<&str>, picks: &Picks) {
        match conversation {
            Some(conversation) => self.preferences.ran(conversation, picks),
            None => {
                self.new.send_replace(picks.clone());
            }
        }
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

    /// Switches the [shown] conversation to [pair], at the effort set for it, else the one it runs at where
    /// it can.
    fn switch(&self, shown: Option<&str>, pair: Pair) {
        let effort = self.own_effort(&pair).unwrap_or_else(|| self.picks(shown).effort);
        self.pick(shown, self.fit(Picks { harness: pair.harness, model: pair.model, effort }));
    }

    pub fn switch_harness(&self, name: &str, shown: Option<&str>) {
        let picks = self.picks(shown);
        if self.get(name).is_none() || name == picks.harness {
            return;
        }
        log::info!("Switched the harness from {} to {name}", picks.harness);
        self.switch(shown, Pair { harness: name.into(), model: self.default_model(name) });
    }

    /// The models the chat offers for the [shown] conversation's harness: all but those hidden from it, the
    /// one it runs aside.
    pub async fn models(&self, shown: Option<&str>) -> Vec<String> {
        let picks = self.picks(shown);
        let mut models = self.models_of(self.agent(&picks.harness)).await;
        models.retain(|model| *model == picks.model || !self.properties(&Pair { harness: picks.harness.clone(), model: model.clone() }).hidden);
        models
    }

    /// The models [agent] can be switched to.
    pub async fn models_of(&self, agent: &Agent) -> Vec<String> {
        self.discovery.models_of(agent).await
    }

    /// Switches the [shown] conversation's harness to [model], one of its models.
    pub async fn switch_model(&self, model: &str, shown: Option<&str>) {
        let picks = self.picks(shown);
        if picks.model == model || !self.models(shown).await.iter().any(|m| m == model) {
            return;
        }
        log::info!("Switched {}'s model from {} to {model}", picks.harness, picks.model);
        self.switch(shown, Pair { harness: picks.harness, model: model.into() });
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

    fn pair(harness: &str, model: &str) -> Pair {
        Pair { harness: harness.into(), model: model.into() }
    }

    // AGENT-5, MODEL-1, MODEL-2
    #[tokio::test]
    async fn the_default_and_its_effort_are_saved_at_once_and_only_new_conversations_take_them() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.switch_harness("claude", Some("s1"));

        h.assign(Role::NewChats, &pair("claude", "opus"));
        assert_eq!(h.defaults(), picks("claude", "opus", "low")); // it can't run "off"
        h.update_properties(&pair("claude", "opus"), |properties| properties.effort = Some("high".into()));
        h.unassign(Role::NewChats); // one always is

        assert_eq!(h.defaults(), picks("claude", "opus", "high"));
        assert_eq!(h.picks(None), picks("builtin", "gemma4:e4b", "off")); // the conversation shown keeps its own
        assert_eq!(h.picks_for("s1"), picks("claude", "haiku", "low"));
        let restarted = harnesses(&fakes, dir.path());
        restarted.open(None);
        assert_eq!(restarted.picks(None), picks("claude", "opus", "high"));
        assert_eq!(restarted.title_writer(), pair("builtin", "gemma4:e4b")); // each harness keeps its own model
    }

    // MODEL-1, TASK-2
    #[test]
    fn titles_and_tasks_fall_back_until_a_model_is_picked_for_them() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.assign(Role::NewChats, &pair("claude", "opus"));
        assert_eq!((h.title_writer(), h.task_picks()), (pair("builtin", "gemma4:e4b"), h.defaults()));

        h.update_properties(&pair("agy", "gemini"), |properties| properties.effort = Some("medium".into()));
        for role in [Role::Titles, Role::Tasks] {
            h.assign(role, &pair("claude", "haiku"));
            h.assign(role, &pair("agy", "gemini"));
        }
        let restarted = harnesses(&fakes, dir.path());
        assert_eq!((restarted.title_writer(), restarted.task_picks()), (pair("agy", "gemini"), picks("agy", "gemini", "medium")));

        h.unassign(Role::Titles);
        h.unassign(Role::Tasks);
        assert_eq!((h.title_writer(), h.task_picks()), (pair("builtin", "gemma4:e4b"), h.defaults()));
    }

    // CHAT-11, MODEL-2
    #[tokio::test]
    async fn switching_to_a_model_in_the_chat_takes_its_own_effort_if_it_has_one() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.update_properties(&pair("claude", "haiku"), |properties| properties.effort = Some("medium".into()));
        h.switch_harness("claude", Some("s1"));
        assert_eq!(h.picks_for("s1"), picks("claude", "haiku", "medium"));

        h.switch_effort("high", Some("s1"));
        h.switch_model("opus", Some("s1")).await;
        assert_eq!(h.picks_for("s1"), picks("claude", "opus", "high"));
        h.switch_model("haiku", Some("s1")).await;
        assert_eq!(h.picks_for("s1"), picks("claude", "haiku", "medium"));
    }

    // CHAT-11, MODEL-4
    #[tokio::test]
    async fn a_hidden_model_is_offered_only_to_the_conversation_running_it() {
        let (fakes, dir) = (Fakes::default(), tempfile::tempdir().unwrap());
        let h = harnesses(&fakes, dir.path());
        h.ran_with("s1", &picks("claude", "opus", "low"));
        h.ran_with("s2", &picks("claude", "haiku", "low"));

        h.update_properties(&pair("claude", "opus"), |properties| properties.hidden = true);

        assert_eq!(h.models(Some("s1")).await, ["haiku", "opus"]);
        assert_eq!(h.models(Some("s2")).await, ["haiku"]);
        assert_eq!(h.models_of(h.get("claude").unwrap()).await, ["haiku", "opus"]);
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
        impl crate::agent::model::ollama::Ollama for Installed {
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
        let wrapper = dir.path().join("list");
        std::os::unix::fs::symlink(crate::agent::tests::fake("codex"), dir.path().join("codex")).unwrap();
        std::os::unix::fs::symlink(crate::agent::tests::fake("list-models"), &wrapper).unwrap();
        codex.models = Models::Codex(wrapper.to_string_lossy().into_owned());
        let mut claude = harnesses(&fakes, dir.path()).agents.remove(0);
        claude.name = "claude";
        claude.models = Models::Claude(crate::agent::tests::fake("claude"));
        let h = Harnesses::new(vec![codex, claude], "codex", "low", Arc::new(Preferences::new(dir.path().join("preferences.json")))).unwrap();

        let codex = h.get("codex").unwrap();
        let listed = h.models_of(codex).await;
        assert_eq!(listed, ["gpt-6.3-astra", "gpt-6-luna", "gpt-5.6-luna"]);
        std::fs::remove_file(wrapper).unwrap();
        assert_eq!(h.models_of(codex).await, listed);
        assert_eq!(h.models_of(h.get("claude").unwrap()).await, ["default", "opus", "sonnet", "claude-haiku-5-5"]);

        let missing = Harnesses::new(vec![
            Agent { name: "codex", models: Models::Codex("/no/such/codex".into()), ..harnesses(&fakes, dir.path()).agents.remove(0) },
            Agent { name: "claude", models: Models::Claude("/no/such/claude".into()), ..harnesses(&fakes, dir.path()).agents.remove(0) },
        ], "codex", "low", Arc::new(Preferences::new(dir.path().join("p2.json")))).unwrap();
        assert!(missing.models_of(missing.get("codex").unwrap()).await.is_empty());
        assert!(missing.models_of(missing.get("claude").unwrap()).await.is_empty());
    }
}
