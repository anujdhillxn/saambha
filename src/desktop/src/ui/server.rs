//! Saambha's server, in this process: what the dot and its panel show of it and ask of it. Commands
//! run on the server's runtime; the UI's main loop awaits them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use json_blocks::{Slot, saved};
use tokio::runtime::Handle;

use crate::agent::preferences::Picks;
use crate::agents::Agent;
use crate::settings::{HISTORY_KEPT_PAGES, HISTORY_PAGE};
use crate::history::Page;
use crate::refs::Reply;
use crate::services::Services;
use crate::ui::view::{ArtifactPage, First, Opening, Span, Subtasks, View, gather};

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
    /// [artifact] the artifact open.
    pub async fn view(&self, viewing: Option<String>, read: Option<Span>, artifact: Option<Opening>) -> View {
        let (services, size, kept) = (self.services.clone(), HISTORY_PAGE, HISTORY_KEPT_PAGES);
        self.runtime.spawn_blocking(move || {
            let current = services.open.shown();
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
            View {
                artifacts: services.artifacts.list(),
                artifact: artifact.and_then(|artifact| ArtifactPage::of(&services.artifacts, &artifact)),
                ..gather(&history.summaries(), &first, page, services.tasks.list(), &subtasks, current, viewing.as_deref(), context, worker)
            }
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
    /// reply's details now. Then runs its on_done, if it has one, in the background.
    pub fn set_done(&self, session: &str, exchange: i64, path: &[usize], done: bool) -> Option<String> {
        let (now, ()) = change(&self.services, session, exchange, &self.reply(exchange), |details| Some((saved::set_done(details, path, done)?, ())))?;
        if let Some(ticked) = saved::tickable_at(&now, path) { self.ticked(ticked); }
        Some(now)
    }

    /// Runs the on_done of [ticked], if it has one, in the background.
    fn ticked(&self, ticked: json_blocks::Component) {
        let services = self.services.clone();
        self.runtime.spawn(async move { services.ticked(ticked).await });
    }

    /// Ticks the check (or card with one) at [path] in the artifact [slug] [done], if [version] is its latest,
    /// which stays the latest. Then runs its on_done, if it has one, in the background.
    pub fn set_artifact_done(&self, slug: &str, version: i64, path: &[usize], done: bool) {
        let ticked = self.services.artifacts.change(slug, version, |body| {
            let now = saved::set_done(body, path, done)?;
            let ticked = saved::tickable_at(&now, path)?;
            Some((now, ticked))
        });
        if let Some(ticked) = ticked { self.ticked(ticked); }
    }

    /// Answers the choices at [path] in the artifact [slug] with [chosen], if [version] is its latest, which
    /// stays the latest: the answer to send as the user's command.
    pub fn choose_in_artifact(&self, slug: &str, version: i64, path: &[usize], chosen: &[String]) -> Option<String> {
        self.services.artifacts.change(slug, version, |body| saved::choose(body, path, chosen))
    }

    /// Answers the choices at [path] in the reply [exchange] in [session] with [chosen], in the history:
    /// the reply's details now, and the answer to send as the user's command.
    pub fn choose(&self, session: &str, exchange: i64, path: &[usize], chosen: &[String]) -> Option<(String, String)> {
        change(&self.services, session, exchange, &self.reply(exchange), |details| saved::choose(details, path, chosen))
    }

    /// Runs the action [name], which a reply triggered, with what it's [given], in the background.
    pub fn act(&self, name: &str, given: serde_json::Value) {
        match self.services.actions().dispatch(name, given) {
            Some(run) => { self.runtime.spawn(run); }
            None => log::warn!("No skill has the action {name:?} any more"),
        }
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

    /// Compacts the conversation the chat shows, in the background.
    pub fn compact(&self) {
        let services = self.services.clone();
        self.runtime.spawn(async move { services.compact().await });
    }

    /// The harness the shown conversation runs in, and those it can be switched to.
    pub fn harness(&self) -> (String, Vec<&'static str>) {
        (self.services.shown_picks().harness, self.services.harnesses.names())
    }

    /// The models the shown conversation's harness can be switched to: none if it can't.
    pub async fn models(&self) -> Vec<String> {
        let services = self.services.clone();
        self.runtime.spawn(async move { services.harnesses.models(services.open.shown().as_deref()).await }).await.unwrap_or_default()
    }

    pub async fn switch_model(&self, model: &str) {
        let (services, model) = (self.services.clone(), model.to_string());
        let _ = self.runtime.spawn(async move { services.switch_model(&model).await }).await;
    }

    /// The effort the shown conversation runs at, and those its harness can run at.
    pub fn effort(&self) -> (String, &'static [&'static str]) {
        let shown = self.services.open.shown();
        (self.services.shown_picks().effort, self.services.harnesses.efforts(shown.as_deref()))
    }

    /// What new conversations start with, the models of its harness (none if it has no list) and its efforts.
    pub async fn defaults(&self) -> (Picks, Vec<String>, &'static [&'static str]) {
        let services = self.services.clone();
        self.runtime.spawn(async move {
            let harnesses = &services.harnesses;
            let defaults = harnesses.defaults();
            let agent = harnesses.get(&defaults.harness).expect("the default harness is one of them");
            (defaults, harnesses.models_of(agent).await, agent.efforts)
        }).await.expect("listing the defaults doesn't panic")
    }

    pub fn set_default_model(&self, model: &str) {
        let (services, model) = (self.services.clone(), model.to_string());
        self.runtime.spawn(async move { services.harnesses.set_default_model(&model).await });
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
    /// chat shows (None: a new one); the reply shows in the history (it isn't spoken).
    pub async fn send_command(&self, conversation: Option<&str>, text: &str, source: crate::services::Source) {
        let (services, conversation, text) = (self.services.clone(), conversation.map(str::to_string), text.to_string());
        let _ = self.runtime.spawn(async move { services.run_in_shown(conversation.as_deref(), &text, source).await }).await;
    }

    pub fn resume(&self, conversation: &str) {
        self.services.resume(conversation);
    }

    /// Opens a copy of [conversation], to carry on in apart from it.
    pub async fn branch(&self, conversation: &str) -> bool {
        let (services, conversation) = (self.services.clone(), conversation.to_string());
        self.runtime.spawn(async move { services.branch_off(&conversation).await.is_some() }).await.unwrap_or(false)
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
    use crate::services::fakes::{soon, world};

    // ART-4
    #[tokio::test]
    async fn using_an_artifact_is_kept_in_its_latest_version_and_runs_its_on_done() {
        let w = world();
        let skills = w.services.skills_dir.own();
        std::fs::create_dir_all(&skills).unwrap();
        let (script, out) = (skills.join("mark.sh"), skills.join("ticked.json"));
        std::fs::write(&script, format!("cat > {0}.part && mv {0}.part {0}\n", out.display())).unwrap();
        let body = json!({"type": "stack", "children": [
            {"type": "check", "text": "One", "done": false, "on_done": ["sh", script]}, {"type": "choices", "options": ["A", "B"]}]});
        let draft = w.services.draft_artifact("a", "A", "", body).unwrap();
        w.services.save_artifact(&draft).unwrap();
        let settings = crate::settings::Settings::new(w.dir.path(), w.dir.path(), |_| None).unwrap();
        let server = Server::new(w.services.clone(), Handle::current(), &settings);

        server.set_artifact_done("a", 1, &[0], true);
        assert_eq!(server.choose_in_artifact("a", 1, &[1], &["B".into()]).as_deref(), Some("B"));

        let kept = w.services.artifacts.get("a").unwrap();
        assert_eq!((kept.version, &kept.body["children"][0]["done"], &kept.body["children"][1]["chosen"]), (1, &json!(true), &json!(["B"])));
        soon(|| out.exists()).await;
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&std::fs::read(&out).unwrap()).unwrap()["done"], json!(true));

        w.services.save_artifact(&draft).unwrap();
        server.set_artifact_done("a", 1, &[0], true);
        assert_eq!(w.services.artifacts.get("a").unwrap().body["children"][0]["done"], json!(false), "it's been saved since");
    }
}
