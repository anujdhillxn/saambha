//! Saambha's server, in this process: what the dot and its panel show of it and ask of it. Commands
//! run on the server's runtime; the UI's main loop awaits them.

use std::sync::Arc;

use tokio::runtime::Handle;
use tokio::sync::watch;

use crate::agent::Context;
use crate::history::Conversation;
use crate::services::Services;
use crate::status::Activity;
use crate::tasks::Task;

#[derive(Clone)]
pub struct Server {
    services: Arc<Services>,
    runtime: Handle,
}

/// A conversation as the sidebar lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub session: String,
    pub title: String,
    /// When it last said something.
    pub time: f64,
    /// The agent whose task it is, if it's one.
    pub agent: Option<String>,
    /// Whether it's listed under the conversation that started it.
    pub nested: bool,
}

/// [conversations] (the latest first), each agent's task (in [agents]: by conversation, the agent and
/// its parent) right under its parent, the latest first; one whose parent isn't listed stands on its own.
fn nest(conversations: Vec<Conversation>, agents: &std::collections::HashMap<String, (String, String)>) -> Vec<Listing> {
    let listed = |session: &str| conversations.iter().any(|c| c.session == session);
    let under = |c: &Conversation| agents.get(&c.session).filter(|(_, parent)| listed(parent)).map(|(_, parent)| parent.clone());
    let listing = |c: &Conversation, nested: bool| Listing {
        session: c.session.clone(),
        title: crate::ui::chat::title(c),
        time: c.entries.last().map_or(0.0, |e| e.time),
        agent: agents.get(&c.session).map(|(agent, _)| agent.clone()),
        nested,
    };
    let mut nested = Vec::new();
    for top in conversations.iter().filter(|c| under(c).is_none()) {
        nested.push(listing(top, false));
        for child in conversations.iter().filter(|c| under(c).as_deref() == Some(top.session.as_str())) {
            nested.push(listing(child, true));
        }
    }
    nested
}

/// What the panel shows, at one moment.
pub struct View {
    /// The conversation open.
    pub current: Option<String>,
    pub listings: Vec<Listing>,
    /// The tasks, by name, each with when it last said something, if it has.
    pub tasks: Vec<(Task, Option<f64>)>,
    /// The open conversation's exchanges, and its rows ready to build (formatted off the main loop).
    pub conversation: Option<Conversation>,
    pub rows: Vec<crate::ui::chat::Row>,
    /// The task whose conversation is open, or the one viewed while none is.
    pub task: Option<Task>,
    /// How much of the model's context the open conversation fills, where the harness knows.
    pub context: Option<Context>,
}

/// The [View] of [conversations] and [tasks], [current] open, [viewing] the task opened without one.
fn gather(conversations: Vec<Conversation>, tasks: Vec<Task>, agents: &std::collections::HashMap<String, (String, String)>,
          current: Option<String>, viewing: Option<&str>, context: Option<Context>) -> View {
    let conversation = current.as_deref().and_then(|current| conversations.iter().find(|c| c.session == current)).cloned();
    let task = match current.as_deref() {
        Some(current) => tasks.iter().find(|task| task.conversation.as_deref() == Some(current)),
        None => viewing.and_then(|viewing| tasks.iter().find(|task| task.name == viewing)),
    }.cloned();
    let tasks: Vec<(Task, Option<f64>)> = tasks.into_iter().map(|task| {
        let last = conversations.iter().find(|c| Some(&c.session) == task.conversation.as_ref())
            .and_then(|c| c.entries.last()).map(|e| e.time);
        (task, last)
    }).collect();
    let own = conversations.into_iter()
        .filter(|c| !tasks.iter().any(|(task, _)| task.conversation.as_ref() == Some(&c.session))).collect();
    let rows = conversation.as_ref().map(|c| {
        let now = gtk::glib::DateTime::now_local().expect("the time now");
        crate::ui::chat::rows(&c.entries, &now)
    }).unwrap_or_default();
    View { current, listings: nest(own, agents), tasks, conversation, rows, task, context }
}

impl Server {
    pub fn new(services: Arc<Services>, runtime: Handle) -> Server {
        Server { services, runtime }
    }

    /// What Saambha is doing, told of each change.
    pub fn status(&self) -> watch::Receiver<Activity> {
        self.services.status.subscribe()
    }

    /// What the panel shows, gathered on the server's runtime so the main loop goes on drawing: the
    /// history is read once. [viewing] is a task opened before it has a conversation.
    pub async fn view(&self, viewing: Option<String>) -> View {
        let services = self.services.clone();
        self.runtime.spawn_blocking(move || {
            let current = services.open.shown();
            let context = current.as_deref().and_then(|current| services.harnesses.assistant().context(current));
            let agents = services.team.tasks().into_iter().map(|(conversation, task)| (conversation, (task.agent, task.parent))).collect();
            gather(services.history.conversations(), services.tasks.list(), &agents, current, viewing.as_deref(), context)
        }).await.expect("gathering what the panel shows")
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

    /// Ticks the check (or card with one) at [path] in the reply at [time] in [session] [done], in the history: the
    /// reply's details now. Then runs its on_done, if it has one, in the background.
    pub fn set_done(&self, session: &str, time: f64, path: &[usize], done: bool) -> Option<String> {
        let mut now = None;
        self.services.history.change_details(session, time, |details| {
            now = crate::agent::reply::set_done(details, path, done);
            now.clone()
        });
        if let Some(ticked) = now.as_deref().and_then(|details| crate::agent::reply::tickable_at(details, path)) {
            let services = self.services.clone();
            self.runtime.spawn(async move { services.ticked(ticked).await });
        }
        now
    }

    /// Answers the choices at [path] in the reply at [time] in [session] with [chosen], in the history:
    /// the reply's details now, and the answer to send as the user's command.
    pub fn choose(&self, session: &str, time: f64, path: &[usize], chosen: &[String]) -> Option<(String, String)> {
        let mut answered = None;
        self.services.history.change_details(session, time, |details| {
            answered = crate::agent::reply::choose(details, path, chosen);
            answered.as_ref().map(|(details, _)| details.clone())
        });
        answered
    }

    /// Compacts the conversation the chat shows, in the background.
    pub fn compact(&self) {
        let services = self.services.clone();
        self.runtime.spawn(async move { services.compact().await });
    }

    /// The share of the model's context past which a conversation is compacted.
    pub fn auto_compact(&self) -> f64 {
        self.services.auto_compact
    }

    /// The conversation the chat shows (None: New conversation), however long it has gone unused.
    pub fn open_conversation(&self) -> Option<String> {
        self.services.open.shown()
    }

    /// The harness the next command runs in, and those it can be switched to.
    pub fn harness(&self) -> (&'static str, Vec<&'static str>) {
        (self.services.harnesses.current().name, self.services.harnesses.names())
    }

    pub fn switch_harness(&self, name: &str) {
        self.services.harnesses.switch_harness(name);
    }

    pub fn model(&self) -> String {
        self.services.harnesses.current().model.get()
    }

    /// The models the harness can be switched to: none if it can't.
    pub async fn models(&self) -> Vec<String> {
        let services = self.services.clone();
        self.runtime.spawn(async move { services.harnesses.models().await }).await.unwrap_or_default()
    }

    pub async fn switch_model(&self, model: &str) {
        let (services, model) = (self.services.clone(), model.to_string());
        let _ = self.runtime.spawn(async move { services.harnesses.switch_model(&model).await }).await;
    }

    /// The effort the harness runs at, and those it can run at.
    pub fn effort(&self) -> (String, &'static [&'static str]) {
        (self.services.harnesses.effort(), self.services.harnesses.efforts())
    }

    pub fn switch_effort(&self, effort: &str) {
        self.services.harnesses.switch_effort(effort);
    }

    /// The log from [offset] on (without one, its end), and the offset to carry on from.
    pub fn log(&self, offset: Option<u64>) -> (String, u64) {
        self.services.log.read(offset)
    }

    pub fn answer_pairing(&self, allow: bool) {
        self.services.status.answer(allow);
    }

    /// Pauses the reply being spoken, if [paused], else carries it on.
    pub fn pause_speaking(&self, paused: bool) {
        self.services.speaker.pause(paused);
    }

    pub fn stop_speaking(&self) {
        self.services.speaker.stop();
    }

    /// Stops what runs in [conversation] (None: none is open, so the user's commands), and any speech.
    pub fn stop(&self, conversation: Option<&str>) {
        match conversation {
            Some(conversation) => self.services.stop_in(conversation),
            None => self.services.stop_commands(),
        }
    }

    /// Stops only the watched command [id].
    pub fn stop_watch(&self, id: u64) {
        self.services.stop_watch(id);
    }

    /// Runs [text], from [source] (typed or Saambha's own), as a command in [conversation], the one the
    /// chat shows (None: a new one); the reply shows in the history (it isn't spoken).
    pub async fn send_command(&self, conversation: Option<&str>, text: &str, source: crate::services::Source) {
        let (services, conversation, text) = (self.services.clone(), conversation.map(str::to_string), text.to_string());
        let _ = self.runtime.spawn(async move { services.run_in_shown(conversation.as_deref(), &text, source).await }).await;
    }

    pub fn new_conversation(&self) {
        self.services.new_conversation();
    }

    pub fn resume(&self, conversation: &str) {
        self.services.resume(conversation);
    }

    /// Opens a copy of the conversation the chat shows, to carry on in apart from it.
    pub fn branch(&self) {
        self.services.branch();
    }

    /// Permanently erases [conversation] from Saambha's history without touching the harness session.
    pub fn delete_conversation(&self, conversation: &str) -> bool {
        self.services.delete_conversation(conversation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(session: &str) -> Conversation {
        Conversation { session: session.into(), entries: Vec::new() }
    }

    #[test]
    fn agents_tasks_are_listed_under_the_conversations_that_started_them() {
        let conversations = ["task-b", "chat-2", "task-a", "chat-1", "orphan"].map(conversation).to_vec();
        let agents = [("task-a", "saambha-code", "chat-1"), ("task-b", "saambha-test", "chat-1"), ("orphan", "saambha-audit", "gone")]
            .map(|(task, agent, parent)| (task.to_string(), (agent.to_string(), parent.to_string()))).into();

        let listed = nest(conversations, &agents);

        let shown: Vec<(&str, Option<&str>, bool)> = listed.iter().map(|l| (l.session.as_str(), l.agent.as_deref(), l.nested)).collect();
        assert_eq!(shown, [
            ("chat-2", None, false),
            ("chat-1", None, false),
            ("task-b", Some("saambha-test"), true),
            ("task-a", Some("saambha-code"), true),
            ("orphan", Some("saambha-audit"), false), // its parent isn't listed (a scheduled task's, say)
        ]);
    }

    fn task(name: &str, conversation: Option<&str>) -> Task {
        Task { name: name.into(), on: Some(true), conversation: conversation.map(Into::into), running: false, about: Default::default() }
    }

    fn said_at(session: &str, time: f64) -> Conversation {
        let entry = serde_json::from_value(serde_json::json!({"session": session, "time": time})).expect("an entry");
        Conversation { session: session.into(), entries: vec![entry] }
    }

    #[test]
    fn a_view_lists_the_conversations_but_the_tasks_and_shows_the_open_one() {
        let conversations = vec![said_at("chat", 2.0), said_at("news-run", 1.0)];
        let tasks = vec![task("news", Some("news-run")), task("idle", None)];

        let view = gather(conversations, tasks, &Default::default(), Some("news-run".into()), None, None);

        let listed: Vec<&str> = view.listings.iter().map(|l| l.session.as_str()).collect();
        assert_eq!(listed, ["chat"]);
        let lasts: Vec<(&str, Option<f64>)> = view.tasks.iter().map(|(task, last)| (task.name.as_str(), *last)).collect();
        assert_eq!(lasts, [("news", Some(1.0)), ("idle", None)]);
        assert_eq!(view.conversation.map(|c| c.session).as_deref(), Some("news-run"));
        assert_eq!(view.task.map(|t| t.name).as_deref(), Some("news"));
    }

    #[test]
    fn a_task_viewed_shows_only_while_no_conversation_is_open() {
        let tasks = || vec![task("idle", None)];

        let viewed = gather(Vec::new(), tasks(), &Default::default(), None, Some("idle"), None);
        let sent = gather(vec![said_at("chat", 1.0)], tasks(), &Default::default(), Some("chat".into()), Some("idle"), None);

        assert_eq!(viewed.task.map(|t| t.name).as_deref(), Some("idle"));
        assert!(sent.task.is_none());
    }
}
