//! Saambha's server, in this process: what the dot and its panel show of it and ask of it. Commands
//! run on the server's runtime; the UI's main loop awaits them.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::runtime::Handle;
use tokio::sync::watch;

use crate::agent::Context;
use crate::agent::preferences::Picks;
use crate::agents::Agent;
use crate::agents::team::Worker;
use crate::history::{Page, Summary};
use crate::settings::{HISTORY_KEPT_PAGES, HISTORY_PAGE};
use crate::services::Services;
use crate::status::Activity;
use crate::tasks::Task;

#[derive(Clone)]
pub struct Server {
    pub(super) services: Arc<Services>,
    pub(super) runtime: Handle,
    pub(super) settings: Arc<crate::settings::Settings>,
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
    /// Subtask conversations started from this one (and by those), oldest first.
    pub subtasks: Vec<SubtaskRun>,
}

/// The subtasks, plain or an agent's, by their conversations.
#[derive(Default)]
struct Subtasks {
    /// Each one's parent.
    parents: HashMap<String, String>,
    /// The agent of each that's an agent's.
    agents: HashMap<String, String>,
}

/// [conversations] (the latest first), each of [subtasks] grouped under its ancestor conversation (oldest
/// first); one whose ancestor isn't listed stands on its own. Each is named as [name] says.
fn nest(conversations: &[&Summary], subtasks: &Subtasks, name: &dyn Fn(&Summary) -> String) -> Vec<Listing> {
    let Subtasks { parents, agents } = subtasks;
    let listed = |session: &str| conversations.iter().any(|c| c.session == session);
    let has_listed_ancestor = |session: &str| {
        let mut cur = session;
        let mut seen = std::collections::HashSet::new();
        while let Some(parent) = parents.get(cur) {
            if !seen.insert(parent.as_str()) {
                return false;
            }
            if listed(parent) {
                return true;
            }
            cur = parent;
        }
        false
    };
    let started_at = |session: &str| conversations.iter().find(|c| c.session == session).map_or(0.0, |c| c.first_at);
    conversations.iter().filter(|c| !has_listed_ancestor(&c.session)).map(|top| {
        let mut nested: Vec<SubtaskRun> = crate::agents::team::started_from(std::slice::from_ref(&top.session), parents)
            .into_iter()
            .filter(|s| listed(s))
            .map(|session| SubtaskRun {
                agent: agents.get(&session).cloned(),
                title: conversations.iter().copied().find(|c| c.session == session).map(name).unwrap_or_default(),
                time: started_at(&session),
                session,
            })
            .collect();
        nested.sort_by(|a, b| a.time.total_cmp(&b.time));
        Listing {
            session: top.session.clone(),
            title: name(top),
            time: top.last_at,
            agent: agents.get(&top.session).cloned(),
            subtasks: nested,
        }
    }).collect()
}

/// One run of a scheduled task, for the task's view.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskRun {
    pub session: String,
    /// When the run started.
    pub time: f64,
    /// Whether the run has produced a reply yet.
    pub finished: bool,
    /// Short plain-text preview of the run's reply.
    pub preview: String,
    /// The subtasks it started (and those they started), oldest first.
    pub subtasks: Vec<SubtaskRun>,
}

/// A subtask nested under the conversation or task run that started it.
#[derive(Clone, Debug, PartialEq)]
pub struct SubtaskRun {
    pub session: String,
    /// The agent it's handed to, if it's an agent's.
    pub agent: Option<String>,
    pub title: String,
    /// When it started.
    pub time: f64,
}

/// A scheduled task as the sidebar lists it.
pub struct TaskListing {
    pub task: Task,
    /// When its latest finished run ran, if any.
    pub last: Option<f64>,
    /// The subtasks its runs started.
    pub subtasks: Vec<String>,
}

/// The longest preview shown on a task run link, in characters.
const RUN_PREVIEW_CHARS: usize = 120;

/// Short plain-text preview of a run's reply: its first exchange's [reply] and [details].
pub fn run_preview(reply: &str, details: &str) -> String {
    let raw = if !reply.is_empty() {
        reply.to_string()
    } else if !details.is_empty() {
        let text = crate::agent::reply::as_text(details);
        if text.is_empty() { details.to_string() } else { text }
    } else {
        return String::new();
    };
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= RUN_PREVIEW_CHARS {
        collapsed
    } else {
        let mut s: String = collapsed.chars().take(RUN_PREVIEW_CHARS - 1).collect();
        s.push('…');
        s
    }
}

/// What the panel shows, at one moment.
pub struct View {
    /// The conversation open (None for New conversation or a task's view).
    pub current: Option<String>,
    pub listings: Vec<Listing>,
    pub tasks: Vec<TaskListing>,
    /// The open conversation, and its page's rows ready to build (formatted off the main loop), each
    /// with its exchange.
    pub conversation: Option<Opened>,
    pub rows: Vec<(i64, crate::ui::chat::Row)>,
    /// The task being viewed (details card and run list), when opened from the sidebar.
    pub task: Option<Task>,
    /// The runs of [task], oldest first.
    pub task_runs: Vec<TaskRun>,
    /// The task whose run conversation [current] is, or whose run started the subtask it is, if any.
    pub run_task: Option<String>,
    /// How much of the model's context the open conversation fills, where the harness knows.
    pub context: Option<Context>,
    /// Who works on the open conversation, if it's an agent's task.
    pub worker: Option<Worker>,
}

/// The conversation open in the chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Opened {
    pub session: String,
    pub title: String,
    /// When it started.
    pub first_at: f64,
    /// Its latest exchanges, or those of the span asked for.
    pub page: Page,
}

/// Of a conversation's exchanges, those the chat has read: from the exchange [from], to the exchange
/// [to] or, without one, its latest.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub session: String,
    pub from: i64,
    pub to: Option<i64>,
}

/// How a conversation's first exchange is read, only as much of it as is needed: what the user said,
/// or its reply and details.
pub struct First<'a> {
    pub said: &'a dyn Fn(&str) -> Option<String>,
    pub reply: &'a dyn Fn(&str) -> Option<(String, String)>,
}

/// The [View] of the [conversations] summarized (their first exchanges read with [first], only as
/// needed) and [tasks], [current] open (its [page]), [viewing] the task opened in the sidebar.
#[allow(clippy::too_many_arguments)]
fn gather(conversations: &[Summary], first: &First, page: Option<Page>, tasks: Vec<Task>, subtasks: &Subtasks,
          current: Option<String>, viewing: Option<&str>, context: Option<Context>, worker: Option<Worker>) -> View {
    let name = |summary: &Summary| crate::ui::chat::title(&summary.title, || (first.said)(&summary.session));
    let started = |runs: &[String]| crate::agents::team::started_from(runs, &subtasks.parents);
    let started_at = |session: &str| conversations.iter().find(|c| c.session == session).map_or(0.0, |c| c.first_at);
    let conversation = current.as_deref().and_then(|current| conversations.iter().find(|c| c.session == current)).zip(page)
        .map(|(summary, page)| Opened { session: summary.session.clone(), title: name(summary), first_at: summary.first_at, page });
    let run_task = current.as_deref()
        .and_then(|current| tasks.iter().find(|task| task.runs.iter().chain(&started(&task.runs)).any(|run| run == current)))
        .map(|task| task.name.clone());
    let task = match current.as_deref() {
        Some(_) => None,
        None => viewing.and_then(|viewing| tasks.iter().find(|task| task.name == viewing)).cloned(),
    };
    let task_runs = task.as_ref().map(|task| {
        task.runs.iter().map(|session| {
            let mut subtasks: Vec<SubtaskRun> = started(std::slice::from_ref(session)).into_iter().map(|started| SubtaskRun {
                agent: subtasks.agents.get(&started).cloned(),
                title: conversations.iter().find(|c| c.session == started).map(name).unwrap_or_default(),
                time: started_at(&started),
                session: started,
            }).collect();
            subtasks.sort_by(|a, b| a.time.total_cmp(&b.time));
            match conversations.iter().find(|c| c.session == *session) {
                Some(c) => TaskRun {
                    session: session.clone(),
                    time: c.first_at,
                    finished: c.first_answered,
                    preview: if c.first_answered { (first.reply)(session).map(|(reply, details)| run_preview(&reply, &details)).unwrap_or_default() } else { String::new() },
                    subtasks,
                },
                None => TaskRun { session: session.clone(), time: 0.0, finished: false, preview: String::new(), subtasks },
            }
        }).collect()
    }).unwrap_or_default();
    let tasks: Vec<TaskListing> = tasks.into_iter().map(|task| {
        let last = task.runs.iter()
            .filter_map(|run| conversations.iter().find(|c| c.session == *run))
            .filter(|c| c.first_answered)
            .map(|c| c.first_at)
            .max_by(f64::total_cmp);
        let subtasks = started(&task.runs);
        TaskListing { task, last, subtasks }
    }).collect();
    let own: Vec<&Summary> = conversations.iter()
        .filter(|c| !tasks.iter().any(|listed| listed.task.runs.iter().chain(&listed.subtasks).any(|run| run == &c.session)))
        .collect();
    let rows = conversation.as_ref().map(|c| {
        let now = gtk::glib::DateTime::now_local().expect("the time now");
        crate::ui::chat::tagged(&c.page.entries, c.page.earlier, &now)
    }).unwrap_or_default();
    View { current, listings: nest(&own, subtasks, &name), tasks, conversation, rows, task, task_runs, run_task, context, worker }
}

impl Server {
    pub fn new(services: Arc<Services>, runtime: Handle, settings: &crate::settings::Settings) -> Server {
        Server { services, runtime, settings: Arc::new(settings.clone()) }
    }

    /// What Saambha is doing, told of each change.
    pub fn status(&self) -> watch::Receiver<Activity> {
        self.services.status.subscribe()
    }

    /// What the panel shows, gathered on the server's runtime so the main loop goes on drawing: the
    /// conversations' summaries, and only the open one's [read] span, if it's the one read, else its
    /// latest page. [viewing] is a task opened before it has a conversation.
    pub async fn view(&self, viewing: Option<String>, read: Option<Span>) -> View {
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
            gather(&history.summaries(), &first, page, services.tasks.list(), &subtasks, current, viewing.as_deref(), context, worker)
        }).await.expect("gathering what the panel shows")
    }

    /// The exchanges of [session] before the exchange [before], a page of them, read on the server's runtime.
    pub async fn older(&self, session: &str, before: i64) -> Page {
        let (services, session, size) = (self.services.clone(), session.to_string(), HISTORY_PAGE);
        self.runtime.spawn_blocking(move || services.history.page(&session, Some(before), size)).await.unwrap_or_default()
    }

    /// The exchanges of [session] after the exchange [after], a page of them, read on the server's runtime.
    pub async fn newer(&self, session: &str, after: i64) -> Page {
        let (services, session, size) = (self.services.clone(), session.to_string(), HISTORY_PAGE);
        self.runtime.spawn_blocking(move || services.history.forwards(&session, after + 1, None, size)).await.unwrap_or_default()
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

    /// Ticks the check (or card with one) at [path] in the reply [exchange] in [session] [done], in the history: the
    /// reply's details now. Then runs its on_done, if it has one, in the background.
    pub fn set_done(&self, session: &str, exchange: i64, path: &[usize], done: bool) -> Option<String> {
        let mut now = None;
        self.services.history.change_details(session, exchange, |details| {
            now = crate::agent::reply::set_done(details, path, done);
            now.clone()
        });
        if let Some(ticked) = now.as_deref().and_then(|details| crate::agent::reply::tickable_at(details, path)) {
            let services = self.services.clone();
            self.runtime.spawn(async move { services.ticked(ticked).await });
        }
        now
    }

    /// Answers the choices at [path] in the reply [exchange] in [session] with [chosen], in the history:
    /// the reply's details now, and the answer to send as the user's command.
    pub fn choose(&self, session: &str, exchange: i64, path: &[usize], chosen: &[String]) -> Option<(String, String)> {
        let mut answered = None;
        self.services.history.change_details(session, exchange, |details| {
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
        self.services.auto_compact.get()
    }

    /// Compacts every conversation past [share] of its model's context from the next command on.
    pub fn set_auto_compact(&self, share: f64) {
        self.services.auto_compact.set(share);
    }

    /// The conversation the chat shows (None: New conversation), however long it has gone unused.
    pub fn open_conversation(&self) -> Option<String> {
        self.services.open.shown()
    }

    /// The harness the shown conversation runs in, and those it can be switched to.
    pub fn harness(&self) -> (String, Vec<&'static str>) {
        (self.services.shown_picks().harness, self.services.harnesses.names())
    }

    pub fn switch_harness(&self, name: &str) {
        self.services.switch_harness(name);
    }

    pub fn model(&self) -> String {
        self.services.shown_picks().model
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

    pub fn switch_effort(&self, effort: &str) {
        self.services.switch_effort(effort);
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

    pub fn set_default_harness(&self, name: &str) {
        self.services.harnesses.set_default_harness(name);
    }

    pub async fn set_default_model(&self, model: &str) {
        let (services, model) = (self.services.clone(), model.to_string());
        let _ = self.runtime.spawn(async move { services.harnesses.set_default_model(&model).await }).await;
    }

    pub fn set_default_effort(&self, effort: &str) {
        self.services.harnesses.set_default_effort(effort);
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

    /// Opens a copy of [conversation], to carry on in apart from it.
    pub async fn branch(&self, conversation: &str) -> bool {
        let (services, conversation) = (self.services.clone(), conversation.to_string());
        self.runtime.spawn(async move { services.branch_off(&conversation).await.is_some() }).await.unwrap_or(false)
    }

    /// Permanently erases [conversation] from Saambha's history without touching the harness session.
    pub fn delete_conversation(&self, conversation: &str) -> bool {
        self.services.delete_conversation(conversation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // CHAT-19
    #[test]
    fn subtasks_are_grouped_under_the_conversations_that_started_them() {
        let conversations = [
            replied_at("task-b", 4.0, "", ""),
            replied_at("chat-2", 3.0, "", ""),
            replied_at("task-a", 2.0, "", ""),
            replied_at("plain", 1.5, "", ""),
            replied_at("chat-1", 1.0, "", ""),
            replied_at("orphan", 0.5, "", ""),
        ];
        let subtasks = started(&[("task-a", "saambha-code", "chat-1"), ("task-b", "saambha-test", "chat-1"), ("plain", "", "chat-1"),
                                 ("orphan", "saambha-audit", "gone")]);

        let refs: Vec<&Summary> = conversations.iter().map(|(summary, _)| summary).collect();
        let listed = nest(&refs, &subtasks, &|summary| summary.session.clone());

        let shown: Vec<_> = listed.iter()
            .map(|l| (l.session.as_str(), l.agent.as_deref(), l.subtasks.iter().map(|a| (a.session.as_str(), a.agent.as_deref())).collect::<Vec<_>>()))
            .collect();
        assert_eq!(shown, [
            ("chat-2", None, vec![]),
            ("chat-1", None, vec![("plain", None), ("task-a", Some("saambha-code")), ("task-b", Some("saambha-test"))]),
            ("orphan", Some("saambha-audit"), vec![]), // its parent isn't listed (a scheduled task's, say)
        ]);
    }

    fn task(name: &str, runs: &[&str]) -> Task {
        Task { name: name.into(), on: Some(true), runs: runs.iter().map(|s| (*s).into()).collect(), running: false, about: Default::default() }
    }

    /// A conversation of one exchange at [time], its summary and the exchange.
    fn replied_at(session: &str, time: f64, reply: &str, details: &str) -> (Summary, crate::history::Entry) {
        let summary = Summary { session: session.into(), title: String::new(), first_at: time, last_at: time, first_answered: !reply.is_empty() || !details.is_empty() };
        (summary, crate::history::Entry::exchange(time, "", reply, details, session))
    }

    /// The view gather() makes of [conversations], [current] open.
    fn see(conversations: &[(Summary, crate::history::Entry)], tasks: Vec<Task>, subtasks: &Subtasks, current: Option<String>, viewing: Option<&str>) -> View {
        let summaries: Vec<Summary> = conversations.iter().map(|(summary, _)| summary.clone()).collect();
        let entry = |session: &str| conversations.iter().find(|(summary, _)| summary.session == session).map(|(_, entry)| entry.clone());
        let page = current.as_deref().and_then(entry).map(|entry| Page { entries: vec![entry], earlier: None, later: false });
        let first = First { said: &|session| entry(session).map(|e| e.said), reply: &|session| entry(session).map(|e| (e.reply, e.details)) };
        gather(&summaries, &first, page, tasks, subtasks, current, viewing, None, None)
    }

    #[test]
    fn a_view_keeps_task_runs_out_of_conversations_and_tracks_latest_finished_run() {
        let conversations = [
            replied_at("chat", 3.0, "hi", ""),
            replied_at("news-2", 2.0, "", ""), // still running
            replied_at("news-1", 1.0, "Two headlines.", ""),
        ];
        let tasks = vec![task("news", &["news-1", "news-2"]), task("idle", &[])];

        let view = see(&conversations, tasks, &Default::default(), None, Some("news"));

        let listed: Vec<&str> = view.listings.iter().map(|l| l.session.as_str()).collect();
        assert_eq!(listed, ["chat"]);
        let lasts: Vec<(&str, Option<f64>)> = view.tasks.iter().map(|listed| (listed.task.name.as_str(), listed.last)).collect();
        assert_eq!(lasts, [("news", Some(1.0)), ("idle", None)]);
        assert_eq!(view.task.map(|t| t.name).as_deref(), Some("news"));
        assert_eq!(view.task_runs, [
            TaskRun { session: "news-1".into(), time: 1.0, finished: true, preview: "Two headlines.".into(), subtasks: Vec::new() },
            TaskRun { session: "news-2".into(), time: 2.0, finished: false, preview: String::new(), subtasks: Vec::new() },
        ]);
    }

    #[test]
    fn opening_a_task_run_shows_its_conversation_and_names_its_task() {
        let details = serde_json::json!({"type": "text", "text": "Found 3 roles.\nMore below."}).to_string();
        let conversations = [replied_at("jobs-1", 10.0, "", &details)];
        let tasks = vec![task("job-search", &["jobs-1"])];

        assert_eq!(run_preview(&conversations[0].1.reply, &conversations[0].1.details), "Found 3 roles.");

        let view = see(&conversations, tasks, &Default::default(), Some("jobs-1".into()), None);

        assert!(view.listings.is_empty());
        assert!(view.task.is_none());
        assert_eq!(view.conversation.map(|c| c.session).as_deref(), Some("jobs-1"));
        assert_eq!(view.run_task.as_deref(), Some("job-search"));
    }

    #[test]
    fn a_task_viewed_shows_only_while_no_conversation_is_open() {
        let tasks = || vec![task("idle", &[])];

        let viewed = see(&[], tasks(), &Default::default(), None, Some("idle"));
        let sent = see(&[replied_at("chat", 1.0, "hi", "")], tasks(), &Default::default(), Some("chat".into()), Some("idle"));

        assert_eq!(viewed.task.map(|t| t.name).as_deref(), Some("idle"));
        assert!(sent.task.is_none());
    }

    /// Subtasks, each as its conversation, its agent ("" for a plain one) and its parent.
    fn started(by: &[(&str, &str, &str)]) -> Subtasks {
        Subtasks {
            parents: by.iter().map(|(task, _, parent)| (task.to_string(), parent.to_string())).collect(),
            agents: by.iter().filter(|(_, agent, _)| !agent.is_empty()).map(|(task, agent, _)| (task.to_string(), agent.to_string())).collect(),
        }
    }

    // TASK-4, TASK-5
    #[test]
    fn subtasks_started_by_a_run_are_nested_under_it_in_the_tasks_view_not_in_conversations() {
        let conversations = [
            replied_at("chat", 9.0, "hi", ""),
            replied_at("own", 8.0, "", ""),
            replied_at("deeper", 7.0, "", ""),
            replied_at("later", 6.0, "", ""),
            replied_at("earlier", 5.0, "", ""),
            replied_at("news-2", 2.0, "", ""),
            replied_at("news-1", 1.0, "Two headlines.", ""),
        ];
        let agents = started(&[("later", "", "news-1"), ("earlier", "saambha-code", "news-1"),
                               ("deeper", "saambha-audit", "earlier"), ("own", "saambha-code", "chat")]);

        let view = see(&conversations, vec![task("news", &["news-1", "news-2"])], &agents, None, Some("news"));

        let listed: Vec<(&str, Vec<&str>)> = view.listings.iter()
            .map(|l| (l.session.as_str(), l.subtasks.iter().map(|a| a.session.as_str()).collect()))
            .collect();
        assert_eq!(listed, [("chat", vec!["own"])]);
        assert_eq!(view.tasks[0].subtasks, ["deeper", "earlier", "later"]);
        let nested: Vec<Vec<(&str, Option<&str>)>> = view.task_runs.iter()
            .map(|run| run.subtasks.iter().map(|a| (a.session.as_str(), a.agent.as_deref())).collect()).collect();
        assert_eq!(nested, [vec![("earlier", Some("saambha-code")), ("later", None), ("deeper", Some("saambha-audit"))], vec![]]);
    }

    // TASK-5
    #[test]
    fn opening_a_subtask_started_by_a_run_names_the_task() {
        let conversations = [replied_at("apply", 2.0, "", ""), replied_at("jobs-1", 1.0, "", "")];
        let agents = started(&[("apply", "", "jobs-1")]);

        let view = see(&conversations, vec![task("job-search", &["jobs-1"])], &agents, Some("apply".into()), None);

        assert_eq!(view.run_task.as_deref(), Some("job-search"));
        assert_eq!(view.conversation.map(|c| c.session).as_deref(), Some("apply"));
    }
}
