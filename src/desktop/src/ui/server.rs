//! Saambha's server, in this process: what the dot and its panel show of it and ask of it. Commands
//! run on the server's runtime; the UI's main loop awaits them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use json_blocks::{Local, Providing, Slot, saved};
use tokio::runtime::Handle;
use tokio::task::JoinSet;

use crate::agents::Agent;
use crate::artifact_chats::Viewed;
use crate::settings::{HISTORY_KEPT_PAGES, HISTORY_PAGE};
use crate::history::Page;
use crate::refs::Reply;
use crate::services::Services;
use crate::ui::setup::probe;
use crate::ui::view::{ArtifactPage, First, Kind, Opening, SideChat, Span, Subtasks, View, gather};

#[derive(Clone)]
pub struct Server {
    pub(super) services: Arc<Services>,
    pub(super) runtime: Handle,
    pub(super) settings: Arc<crate::settings::Settings>,
    /// Those drawn or being kept, by their exchanges.
    replies: Arc<Mutex<HashMap<i64, Weak<Reply>>>>,
}

impl Server {
    pub fn new(services: Arc<Services>, runtime: Handle, settings: &crate::settings::Settings) -> Server {
        Server { services, runtime, settings: Arc::new(settings.clone()), replies: Arc::default() }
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
            let context = current.as_deref().and_then(|current| services.harnesses.assistant(&services.harnesses.picks_for(current)).context(current));
            let agents = services.team.tasks().into_iter().map(|(conversation, task)| (conversation, task.agent)).collect();
            let subtasks = Subtasks { parents: services.subtask_parents(), agents };
            let worker = current.as_deref().and_then(|current| services.team.worker(current));
            let history = &services.history;
            let page = current.as_deref().map(|current| match read.filter(|read| read.session == current) {
                // what was read, and any exchanges since if it reached the latest
                Some(read) => history.forwards(current, read.from, read.to, (kept + 1) * size),
                None => history.page(current, None, size),
            }).filter(|page| !page.entries.is_empty());
            let first = First { said: &|session| history.first_said(session), reply: &|session| history.first_reply(session) };
            let mut view = gather(&history.summaries(), &first, page, services.tasks.list(), &subtasks, current, viewing.as_deref(), context, worker);
            let beside = artifact.as_ref().map(|page| SideChat::list(&services.chats_of_artifact(&page.slug), &view.listings)).unwrap_or_default();
            let owned = chats.owned();
            for listing in view.listings.iter_mut().filter(|listing| owned.contains(&listing.session)) {
                listing.kind = Kind::Artifact;
            }
            let branchable = view.listings.iter().any(|listing| listing.kind == Kind::Own && Some(&listing.session) == view.current.as_ref());
            View { branchable, artifacts: services.artifacts.list(), artifact, chats: beside, artifact_chats: chats.all(), ..view }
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

    /// The reply [exchange], the same for as long as anything holds it, however often it's drawn.
    pub fn reply(&self, exchange: i64) -> Arc<Reply> {
        let mut replies = self.replies.lock().unwrap();
        if let Some(reply) = replies.get(&exchange).and_then(Weak::upgrade) {
            return reply;
        }
        replies.retain(|_, reply| reply.strong_count() > 0);
        let reply = Arc::default();
        replies.insert(exchange, Arc::downgrade(&reply));
        reply
    }

    /// Ticks the check (or card with one) at [path] in the reply [exchange] in [session] [done], in the history: the
    /// reply's details now.
    pub fn set_done(&self, session: &str, exchange: i64, path: &[usize], done: bool) -> Option<String> {
        change(&self.services, session, exchange, &self.reply(exchange), |details| Some((saved::set_done(details, path, done)?, ()))).map(|(now, ())| now)
    }

    /// Answers the choices at [path] in the reply [exchange] in [session] with [chosen], in the history:
    /// the reply's details now, and the answer to send as the user's command.
    pub fn choose(&self, session: &str, exchange: i64, path: &[usize], chosen: &[String]) -> Option<(String, String)> {
        change(&self.services, session, exchange, &self.reply(exchange), |details| saved::choose(details, path, chosen))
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
        let reply = self.reply(exchange);
        let _one = reply.keeping.lock().await;
        if reply.has_unsaved() {
            let (services, session, reply) = (self.services.clone(), session.to_string(), reply.clone());
            self.runtime.spawn_blocking(move || change(&services, &session, exchange, &reply, |_| None::<(String, ())>)).await.expect("keeping a reply");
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
        if !probe::installed(&self.settings, harness) {
            return Some(format!("{harness} isn’t installed."));
        }
        let (settings, name) = (self.settings.clone(), harness.to_string());
        let signed_in = self.runtime.spawn(async move { probe::signed_in(&settings, &name).await }).await.ok()?;
        (signed_in == Some(false)).then(|| format!("{harness} isn’t signed in."))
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

/// Changes the details of [reply], the exchange [exchange] in [session], in the history, with what's unsaved of
/// it put in first, which is kept even if [change] changes nothing: what [change] gives.
fn change<T>(services: &Services, session: &str, exchange: i64, reply: &Reply, change: impl FnOnce(&str) -> Option<(String, T)>) -> Option<(String, T)> {
    let (mut changed, mut written) = (None, None);
    let kept = services.history.change_details(session, exchange, |details| {
        let (write, refilled) = reply.write(details);
        changed = change(refilled.as_deref().unwrap_or(details));
        let now = changed.as_ref().map(|(details, _)| details.clone()).or(refilled);
        written = now.clone().map(|now| (write, now));
        now
    });
    if kept && let Some((write, details)) = written {
        reply.kept(write, details);
    }
    changed
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::agent::harnesses::Overrides;
    use crate::services::Source;
    use crate::services::fakes::{soon, world};

    // SETUP-9
    #[tokio::test]
    async fn a_harness_missing_or_signed_out_is_told_apart_from_one_ready() {
        let w = world();
        let agy = crate::agent::tests::fake("agy");
        let settings = crate::settings::Settings::new(w.dir.path(), w.dir.path(), |key| match key {
            "SAAMBHA_CLAUDE_BIN" => Some("/no/such/claude".into()),
            "SAAMBHA_CODEX_BIN" => Some(crate::agent::tests::fake("setup-cli")),
            "SAAMBHA_AGY_BIN" => Some(agy.clone()),
            _ => None,
        }).unwrap();
        std::fs::create_dir_all(&settings.agy_workspace).unwrap();
        std::fs::write(settings.agy_workspace.join("agy_mode"), "no-auth").unwrap();
        let server = Server::new(w.services.clone(), Handle::current(), &settings);

        assert_eq!(server.unready("claude").await.as_deref(), Some("claude isn’t installed."));
        assert_eq!(server.unready("agy").await.as_deref(), Some("agy isn’t signed in."));
        assert_eq!(server.unready("codex").await, None);
        assert_eq!(server.unready("builtin").await, None);

        assert!(server.send_command(None, None, "hi", Source::Typed).await);
        *w.assistant.error.lock().unwrap() = Some("Not logged in".into());
        assert!(!server.send_command(None, Some("conv-1"), "hi", Source::Typed).await);
    }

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
        let subtask = services.subtask(&chat, "Look it up", None, &Overrides::default()).await.unwrap();
        soon(|| w.assistant.asked.lock().unwrap().len() == 4).await;
        assert!(services.history.has(&subtask));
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
        services.resume(&subtask);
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
