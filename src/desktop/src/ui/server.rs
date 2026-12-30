//! Saambha's server, in this process: what the dot and its panel show of it and ask of it. Commands
//! run on the server's runtime; the UI's main loop awaits them.

use std::sync::Arc;

use json_blocks::{Local, Providing, Slot};
use tokio::runtime::Handle;
use tokio::task::JoinSet;

use crate::agent::readiness;
use crate::agents::Agent;
use crate::artifact_chats::Viewed;
use crate::settings::{HISTORY_KEPT_PAGES, HISTORY_PAGE};
use crate::history::Page;
use crate::services::Services;
use crate::ui::view::{ArtifactPage, Opening, Span, View, gather};

#[derive(Clone)]
pub struct Server {
    pub(super) services: Arc<Services>,
    pub(super) runtime: Handle,
    pub(super) settings: Arc<crate::settings::Settings>,
}

impl Server {
    pub fn new(services: Arc<Services>, runtime: Handle, settings: &crate::settings::Settings) -> Server {
        Server { services, runtime, settings: Arc::new(settings.clone()) }
    }

    /// What the panel shows, gathered on the server's runtime so the main loop goes on drawing: the
    /// conversations' summaries, and only the open one's [read] span, if it's the one read, else its
    /// latest page. [viewing] is a task opened before it has a conversation, and
    /// [artifact] the artifact open, the conversation beside which is then the open one.
    pub async fn view(&self, viewing: Option<String>, read: Option<Span>, artifact: Option<Opening>) -> View {
        let (services, size, kept) = (self.services.clone(), HISTORY_PAGE, HISTORY_KEPT_PAGES);
        self.runtime.spawn_blocking(move || {
            let chats = &services.artifact_chats;
            // Deleted and saved again since, it's another.
            let artifact = artifact.filter(|artifact| chats.has(&artifact.slug, &artifact.conversation))
                .and_then(|artifact| Some((ArtifactPage::of(&services.artifacts, &artifact)?, artifact.conversation)));
            let (artifact, beside) = artifact.unzip();
            let current = beside.or_else(|| services.open.shown());
            let context = current.as_deref().and_then(|current| services.context(current));
            let worker = current.as_deref().and_then(|current| services.team.worker(current));
            let history = &services.history;
            let page = current.as_deref().map(|current| match read.filter(|read| read.session == current) {
                // what was read, and any exchanges since if it reached the latest
                Some(read) => history.forwards(current, read.from, read.to, (kept + 1) * size),
                None => history.page(current, None, size),
            }).filter(|page| !page.entries.is_empty());
            let overview = services.overview();
            let view = gather(&overview, page, current, viewing.as_deref(), context, worker);
            let beside = artifact.as_ref().map(|page| overview.side_chats(&services.chats_of_artifact(&page.slug))).unwrap_or_default();
            View { artifacts: services.artifacts.list(), artifact, chats: beside, ..view }
        }).await.expect("gathering what the panel shows")
    }

    /// The exchanges of [session] before the exchange [before], a page of them, read on the server's runtime.
    pub fn older(&self, session: &str, before: i64) -> tokio::task::JoinHandle<Page> {
        let (services, session, size) = (self.services.clone(), session.to_string(), HISTORY_PAGE);
        self.runtime.spawn_blocking(move || services.history.page(&session, Some(before), size))
    }

    /// The exchanges of [session] after the exchange [after], a page of them, read on the server's runtime.
    pub fn newer(&self, session: &str, after: i64) -> tokio::task::JoinHandle<Page> {
        let (services, session, size) = (self.services.clone(), session.to_string(), HISTORY_PAGE);
        self.runtime.spawn_blocking(move || services.history.forwards(&session, after + 1, None, size))
    }

    /// Runs the task [name] now, off its schedule.
    pub fn run_task_now(&self, name: &str) {
        if let Err(e) = self.services.tasks.run_now(name) {
            log::error!("Can't run the task {name}: {e}");
        }
    }

    /// Turns the task [name]'s timer on or off.
    pub fn set_task_on(&self, name: &str, on: bool) {
        if let Err(e) = self.services.tasks.set_on(name, on) {
            log::error!("Can't turn the task {name} {}: {e}", if on { "on" } else { "off" });
        }
    }

    /// Runs the action [name] with what it's [given], in the background, whether or not what it prints, or why it
    /// failed, is awaited.
    pub fn act(&self, name: &str, given: serde_json::Value) -> impl Future<Output = Result<String, String>> + use<> {
        let run = self.services.actions().dispatch(name, given).map(|run| self.runtime.spawn(run)).ok_or_else(|| {
            log::warn!("No skill has the action {name:?} any more");
            format!("no skill has the action {name}")
        });
        async move { run?.await.map_err(|e| e.to_string())? }
    }

    /// Runs [providing] on the server's runtime, till it ends or what's returned is dropped.
    pub fn provide(&self, providing: Providing) -> Local<Result<(), String>> {
        let mut run = JoinSet::new();
        run.spawn_on(providing, &self.runtime);
        Box::pin(async move { run.join_next().await.expect("the one spawned").map_err(|e| e.to_string())? })
    }

    /// What the file at [path], a live ref's, holds now, read on the server's runtime.
    pub async fn read_ref(&self, path: &str) -> Result<Slot, String> {
        let (services, path) = (self.services.clone(), path.to_string());
        self.runtime.spawn_blocking(move || services.read_ref(&path)).await.expect("reading a ref's file")
    }

    /// Keeps what's unsaved of the reply [exchange] in [session] in the history, once any such write under way
    /// is done: the reply's details as last kept, by this or any later write.
    pub async fn keep(&self, session: &str, exchange: i64) -> Option<String> {
        let reply = self.services.replies.get(exchange);
        let _one = reply.keeping.lock().await;
        if reply.has_unsaved() {
            let (services, session) = (self.services.clone(), session.to_string());
            self.runtime.spawn_blocking(move || services.keep_unsaved(&session, exchange)).await.expect("keeping a reply");
        }
        reply.details()
    }

    /// Compacts [conversation], in the background.
    pub fn compact(&self, conversation: String) {
        let services = self.services.clone();
        self.runtime.spawn(async move { services.compact(&conversation).await });
    }

    /// The models the harness of [conversation] (None: the new one about to start) can be switched to: none if
    /// it can't.
    pub async fn models(&self, conversation: Option<String>) -> Vec<String> {
        let services = self.services.clone();
        self.runtime.spawn(async move { services.harnesses.models(conversation.as_deref()).await }).await.unwrap_or_default()
    }

    /// Switches [conversation]'s (None: the new one's) harness to [model].
    pub async fn switch_model(&self, model: &str, conversation: Option<String>) {
        let (services, model) = (self.services.clone(), model.to_string());
        let _ = self.runtime.spawn(async move { services.harnesses.switch_model(&model, conversation.as_deref()).await }).await;
    }

    /// Every model the harness [name] reports (none if it can't list them).
    pub async fn all_models(&self, name: &'static str) -> Vec<String> {
        let services = self.services.clone();
        self.runtime.spawn(async move {
            let harnesses = &services.harnesses;
            harnesses.models_of(harnesses.get(name).expect("one of the harnesses")).await
        }).await.unwrap_or_default()
    }

    /// The agents tasks can be handed to, each with the model it runs, as their AGENT.md files say now.
    pub async fn agents(&self) -> Result<Vec<(Agent, String)>, String> {
        let services = self.services.clone();
        self.runtime.spawn_blocking(move || {
            let team = &services.team;
            team.agents().map(|agents| agents.into_iter().map(|agent| {
                let model = team.model(&agent);
                (agent, model)
            }).collect())
        }).await.map_err(|e| e.to_string())?
    }

    /// Stops what runs in [conversation] (None: none is open, so the user's commands), and any speech.
    pub fn stop(&self, conversation: Option<&str>) {
        match conversation {
            Some(conversation) => self.services.stop_in(conversation),
            None => self.services.stop_commands(),
        }
    }

    /// Runs [text], from [source] (typed or Saambha's own), as a command in [conversation], the one the
    /// chat shows (None: a new one), [beside] the artifact open, if one is; the reply shows in the history (it
    /// isn't spoken). Whether its harness ran it.
    pub async fn send_command(&self, beside: Option<Viewed>, conversation: Option<&str>, text: &str, source: crate::services::Source) -> bool {
        let (services, conversation, text) = (self.services.clone(), conversation.map(str::to_string), text.to_string());
        self.runtime.spawn(async move { services.run_beside(beside, conversation.as_deref(), &text, source).await.error.is_none() }).await.unwrap_or(false)
    }

    /// What [harness] lacks to run a command, if it isn't installed or signed in.
    pub async fn unready(&self, harness: &str) -> Option<String> {
        let (settings, name) = (self.settings.clone(), harness.to_string());
        self.runtime.spawn(async move { readiness::unready(&settings, &name).await }).await.ok()?
    }

    pub fn resume(&self, conversation: &str) {
        self.services.resume(conversation);
    }

    /// Opens a copy of [conversation], to carry on in apart from it.
    pub async fn branch(&self, conversation: &str) -> bool {
        let (services, conversation) = (self.services.clone(), conversation.to_string());
        self.runtime.spawn(async move { services.branch_off(&conversation).await.is_some() }).await.unwrap_or(false)
    }

    /// Opens a new conversation with what [conversation] holds before the exchange [before].
    pub async fn branch_before(&self, conversation: &str, before: i64) {
        let (services, conversation) = (self.services.clone(), conversation.to_string());
        let _ = self.runtime.spawn(async move { services.branch_before(&conversation, before).await }).await;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::listings::Kind;
    use crate::services::Source;
    use crate::services::fakes::{soon, subtask, world};

    // ART-14, ART-15
    #[tokio::test]
    async fn an_artifacts_conversation_shows_with_it_and_is_told_from_the_users_own() {
        let w = world();
        let services = &w.services;
        let save = || services.save_artifact(&services.draft_artifact("a", "A", "", json!({"type": "text", "text": "x"}), json!({})).unwrap()).unwrap();
        save();
        let chat = services.chats_of_artifact("a").selected;
        services.run_in_shown(None, "mine", Source::Typed).await;
        services.run_in_shown(Some(&chat), "about it", Source::Typed).await;
        let nested = subtask(&w, &chat, "Look it up", None).await;
        soon(|| w.assistant.asked.lock().unwrap().len() == 4).await;
        assert!(services.history.has(&nested));
        let settings = crate::settings::Settings::new(w.dir.path(), w.dir.path(), |_| None).unwrap();
        let server = Server::new(services.clone(), Handle::current(), &settings);
        let opening = Opening { slug: "a".into(), version: None, conversation: chat.clone() };
        let mine = services.open.shown();

        let beside = server.view(None, None, Some(opening.clone())).await;
        assert_eq!((beside.current.as_ref(), beside.conversation.as_ref().map(|c| &c.session)), (Some(&chat), Some(&chat)));
        assert!(!beside.branchable, "an artifact's");
        let listed = |view: &View| {
            let mut listed: Vec<_> = view.listings.iter().map(|l| (l.session.clone(), l.kind, l.subtasks.len())).collect();
            listed.sort_by_key(|(_, kind, _)| *kind != Kind::Own);
            listed
        };
        let expected = [(mine.clone().unwrap(), Kind::Own, 0), (chat.clone(), Kind::Artifact, 1)];
        assert_eq!(listed(&beside), expected);
        let own = server.view(None, None, None).await;
        assert_eq!((own.current, own.branchable), (mine.clone(), true));
        services.resume(&nested);
        assert!(!server.view(None, None, None).await.branchable, "a nested subtask's");
        services.resume(mine.as_deref().unwrap());

        // ART-17
        let mine = mine.unwrap();
        assert!(services.move_to_artifact(&mine, "a"));
        let empty = services.new_artifact_conversation("a", &chat);
        let moved = server.view(None, None, Some(Opening { conversation: mine.clone(), ..opening.clone() })).await;
        assert_eq!(moved.current.as_ref(), Some(&mine));
        assert!(moved.listings.iter().all(|l| l.kind == Kind::Artifact));
        assert_eq!(moved.chats.iter().map(|c| (c.session.as_str(), c.title.as_str())).collect::<Vec<_>>(),
                   [(empty.as_str(), "New conversation"), (mine.as_str(), "mine"), (chat.as_str(), "about it")]);

        services.delete_artifact("a", None).unwrap();
        save();
        services.chats_of_artifact("a");
        let gone = server.view(None, None, Some(opening)).await;
        assert!(gone.artifact.is_none() && gone.current.is_none(), "another by its slug took its place");
    }
}
