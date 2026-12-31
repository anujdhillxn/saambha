//! A Saambha server elsewhere, over its HTTPS API (`saambha --connect` and `--ssh`). What the UI asks for at once is answered
//! from what's known of it, kept up to date by its events; what the UI changes there is known at once and sent in
//! the order it's changed.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::stream::{StreamExt, unfold};
use json_blocks::{Component, Mode, ProviderRegistry, Slot};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, timeout};

use super::client::{Answered, Client, Failure, if_there};
use super::{Feed, Harness};
use crate::BoxFuture;
use crate::agent::harnesses::Role;
use crate::agent::preferences::{AutoCompact, Pair, Picks, Properties, Voice};
use crate::agent::{Context, ToolUse, Usage};
use crate::agents::team::Worker;
use crate::agents::Agent;
use crate::agent::sandbox::Limits;
use crate::agents::definition::Definition;
use crate::artifact_chats::{Chats, Viewed};
use crate::artifacts::{Artifact, Listed, Revision};
use crate::cli::{at, escaped};
use crate::history::{Entry, Page};
use crate::listings::{Listing, SideChat, TaskListing, TaskRun};
use crate::refs::Source;
use crate::services::replies::Replies;
use crate::settings::{HISTORY_KEPT_PAGES, HISTORY_PAGE};
use crate::status::{Activity, Draft, Waiting, Watching, Work};
use crate::ui::view::{ArtifactPage, Opened, Opening, Span, View, rows};

/// What the dot says while the server can't be reached.
const RECONNECTING: &str = "Reconnecting…";
/// How long it waits before it tries the server again: this at first, twice as long each time, up to LATEST.
pub(super) const SOONEST: Duration = Duration::from_millis(250);
pub(super) const LATEST: Duration = Duration::from_secs(4);
/// How long what a probe of the harnesses found is taken for how they are.
const PROBE_KEPT: Duration = Duration::from_secs(2);
/// How long what's been asked of the server gets to reach it once another is shown.
const PARTING: Duration = Duration::from_secs(2);

/// GET /status's answer.
#[derive(Clone, Deserialize)]
struct Snapshot {
    open: Option<String>,
    new_picks: Picks,
    listening: bool,
    speaking: bool,
    model_cold: Option<String>,
    working: Vec<Work>,
    drafts: HashMap<String, Drafted>,
    running: Vec<String>,
    waiting: Vec<Waiting>,
    unsteerable: BTreeMap<String, String>,
    watching: Vec<Watching>,
    titled: u64,
    artifacts: u64,
    refreshed: HashMap<String, u64>,
    changes: u64,
    branch_failures: u64,
}

#[derive(Clone, Deserialize)]
struct Drafted {
    component: Component,
}

/// What goes on once the server has said [now], [before] it on the same connection (None: it has just connected),
/// after [last].
fn activity(last: &Activity, before: Option<&Snapshot>, now: &Snapshot) -> Activity {
    for (conversation, draft) in &last.drafts {
        // The server lets go of one either as its run's reply is kept or as what's written is rejected, which is
        // while it runs.
        if !now.drafts.contains_key(conversation) && !now.running.contains(conversation) {
            draft.save();
        }
    }
    let drafts = now.drafts.iter().map(|(conversation, Drafted { component })| (conversation.clone(), match last.drafts.get(conversation) {
        Some(draft) if *draft.component == *component => draft.clone(),
        Some(draft) => draft.next(component.clone()),
        None => Draft::new(component.clone()),
    })).collect();
    // The server counts from its own start, and anything may have changed while it couldn't be reached.
    let changes = before.map_or(1, |before| u64::from(before.changes != now.changes));
    let failures = before.map_or(0, |before| now.branch_failures.saturating_sub(before.branch_failures));
    let now = now.clone();
    Activity {
        model_cold: now.model_cold, listening: now.listening, working: now.working, drafts, speaking: now.speaking, running: now.running,
        waiting: now.waiting, unsteerable: now.unsteerable, watching: now.watching, titled: now.titled, artifacts: now.artifacts,
        refreshed: now.refreshed, changes: last.changes + changes, branch_failures: last.branch_failures + failures,
    }
}

/// What goes on while the server can't be reached, as far as can be told.
fn unreachable(last: &Activity) -> Activity {
    Activity {
        model_cold: Some(RECONNECTING.into()), titled: last.titled, artifacts: last.artifacts, refreshed: last.refreshed.clone(),
        changes: last.changes, branch_failures: last.branch_failures, ..Activity::default()
    }
}

/// GET /preferences' answer.
#[derive(Clone, Default, Deserialize)]
struct Preferences {
    auto_compact: f64,
    roles: Roles,
    voice: Voice,
    advanced: Map<String, Value>,
}

#[derive(Clone, Default, Deserialize)]
struct Roles {
    new_chats: Option<Pair>,
    titles: Option<Pair>,
    tasks: Option<Pair>,
}

impl Roles {
    fn of(&mut self, role: Role) -> &mut Option<Pair> {
        match role {
            Role::NewChats => &mut self.new_chats,
            Role::Titles => &mut self.titles,
            Role::Tasks => &mut self.tasks,
        }
    }
}

#[derive(Deserialize)]
struct Model {
    name: String,
    properties: Properties,
}

/// GET /conversations/{id}'s answer, but for what the listings say too.
#[derive(Deserialize)]
struct Detail {
    title: String,
    first_at: f64,
    branchable: bool,
    picks: Picks,
    context: Option<Context>,
    worker: Option<Works>,
    run_task: Option<String>,
}

#[derive(Deserialize)]
struct Works {
    agent: String,
    harness: Option<String>,
    model: Option<String>,
}

#[derive(Deserialize)]
struct Exchanges {
    entries: Vec<Exchange>,
    earlier: Option<f64>,
    later: bool,
}

#[derive(Deserialize)]
struct Exchange {
    id: i64,
    time: f64,
    said: String,
    reply: String,
    details: String,
    automatic: bool,
    next: String,
    steps: Vec<String>,
    #[serde(default)]
    step_commands: Vec<Option<String>>,
    usage: Option<Usage>,
    origin: String,
}

impl Exchanges {
    /// Them as a page of [session].
    fn page(self, session: &str) -> Page {
        let entry = |Exchange { id, time, said, reply, details, automatic, next, steps, step_commands, usage, origin }| {
            let commands = step_commands.into_iter().chain(std::iter::repeat(None));
            let steps = steps.into_iter().zip(commands).map(|(what, command)| ToolUse { what, command }).collect();
            Entry { id, time, said, reply, details, session: session.into(), automatic, next, steps, usage, origin }
        };
        Page { entries: self.entries.into_iter().map(entry).collect(), earlier: self.earlier, later: self.later }
    }
}

/// GET /tasks/{name}'s answer, but for what the list says too.
#[derive(Deserialize)]
struct TaskRuns {
    runs: Vec<TaskRun>,
}

#[derive(Deserialize)]
struct ArtifactChats {
    chats: Vec<SideChat>,
    #[serde(flatten)]
    its: Chats,
}

#[derive(Deserialize)]
struct Provides {
    name: String,
    mode: String,
}

/// What a change to a reply answers.
#[derive(Deserialize)]
struct Changed {
    details: String,
    answer: Option<String>,
}

#[derive(Default)]
struct Known {
    open: Option<String>,
    new_picks: Picks,
    shown: Option<(String, Picks)>,
    harnesses: Vec<Harness>,
    properties: HashMap<(String, String), Properties>,
    preferences: Preferences,
    settings: Value,
    providers: Vec<(String, Mode)>,
    /// How many changes have been made here, sent or not.
    changed: u64,
}

impl Known {
    fn harness(&self, name: &str) -> Option<&Harness> {
        self.harnesses.iter().find(|harness| harness.name == name)
    }

    fn default_model(&self, harness: &str) -> String {
        self.harness(harness).map(|harness| harness.default_model.clone()).unwrap_or_default()
    }

    fn properties(&self, pair: &Pair) -> Properties {
        self.properties.get(&(pair.harness.clone(), pair.model.clone())).cloned().unwrap_or_default()
    }

    /// [effort], or the least of [harness]'s if it can't run at it.
    fn fit(&self, harness: &str, effort: String) -> String {
        let efforts = self.harness(harness).map(|harness| &harness.efforts[..]).unwrap_or_default();
        if efforts.contains(&effort) { effort } else { efforts.first().cloned().unwrap_or(effort) }
    }

    fn own_effort(&self, pair: &Pair) -> Option<String> {
        self.properties(pair).effort.filter(|effort| self.harness(&pair.harness).is_some_and(|harness| harness.efforts.contains(effort)))
    }

    fn starting(&self, pair: Pair) -> Picks {
        let effort = self.own_effort(&pair).unwrap_or_else(|| self.settings["effort"].as_str().unwrap_or_default().into());
        Picks { effort: self.fit(&pair.harness, effort), harness: pair.harness, model: pair.model }
    }

    fn picks(&self, conversation: Option<&str>) -> Picks {
        match &self.shown {
            Some((shown, picks)) if conversation == Some(shown) => picks.clone(),
            _ => self.new_picks.clone(),
        }
    }

    fn pick(&mut self, conversation: Option<&str>, picks: Picks) {
        match conversation {
            Some(conversation) => self.shown = Some((conversation.into(), picks)),
            None => self.new_picks = picks,
        }
    }
}

pub struct Remote {
    client: Client,
    runtime: Handle,
    known: Mutex<Known>,
    activity: watch::Sender<Activity>,
    connected: watch::Sender<bool>,
    /// The changes made here, for one task to send in order, and how many it hasn't yet.
    changes: mpsc::UnboundedSender<BoxFuture<'static, ()>>,
    unsent: watch::Sender<usize>,
    /// Held to read while a command is on its way there.
    commanding: tokio::sync::RwLock<()>,
    /// Whether another server is shown in its place, which ends whatever goes on with it.
    closed: watch::Sender<bool>,
    probed: tokio::sync::Mutex<Option<(Instant, Vec<Harness>)>>,
    pub replies: Replies,
}

/// What reading a page of a conversation starts from.
fn exchanges(session: &str, query: &str) -> String {
    format!("{}?{query}", at(&["conversations", session, "exchanges"]))
}

fn model(pair: &Pair) -> String {
    at(&["harnesses", &pair.harness, "models", &pair.model])
}

impl Remote {
    /// The server [client] asks, followed from now on, on [runtime].
    pub fn new(client: Client, runtime: Handle) -> Arc<Remote> {
        let (changes, mut made) = mpsc::unbounded_channel::<BoxFuture<'static, ()>>();
        let remote = Arc::new(Remote {
            client, runtime, known: Mutex::default(), activity: watch::Sender::new(unreachable(&Activity::default())), connected: watch::Sender::new(false),
            changes, unsent: watch::Sender::new(0), commanding: tokio::sync::RwLock::default(), closed: watch::Sender::new(false), probed: tokio::sync::Mutex::default(), replies: Replies::default(),
        });
        let unsent = remote.unsent.clone();
        remote.runtime.spawn(remote.till_closed(async move {
            while let Some(change) = made.recv().await {
                change.await;
                unsent.send_modify(|unsent| *unsent -= 1);
            }
        }));
        remote.runtime.spawn(remote.till_closed(remote.clone().follow()));
        remote
    }

    /// Lets what's been asked of the server reach it, if it can be reached.
    pub async fn part(&self) {
        if *self.connected.borrow() {
            let _ = timeout(PARTING, async {
                let _ = self.commanding.write().await;
                self.sent().await;
            }).await;
        }
    }

    /// Ends whatever goes on with the server, for good.
    pub fn close(&self) {
        self.closed.send_replace(true);
    }

    /// What [work] comes to, or nothing if it's closed first.
    fn till_closed<T: Default, F: Future<Output = T>>(&self, work: F) -> impl Future<Output = T> + use<T, F> {
        let mut closed = self.closed.subscribe();
        async move {
            tokio::select! {
                biased;
                _ = closed.wait_for(|closed| *closed) => T::default(),
                done = work => done,
            }
        }
    }

    /// Runs [work] on the runtime, whose clock and connections it needs, for the UI's main loop to wait for.
    async fn on_runtime<T: Default + Send + 'static>(self: &Arc<Self>, work: impl Future<Output = T> + Send + 'static) -> T {
        self.runtime.spawn(self.till_closed(work)).await.expect("asking the server doesn't panic")
    }

    /// Keeps what's known of the server up to date with its events, connecting again each time they stop.
    async fn follow(self: Arc<Self>) {
        let mut wait = SOONEST;
        loop {
            let why = match self.listen().await {
                Ok(()) => "it closed the connection".into(),
                Err(e) => e.to_string(),
            };
            if self.connected.send_replace(false) {
                log::warn!("Lost the server: {why}");
                wait = SOONEST;
            } else {
                log::debug!("Can't reach the server: {why}");
            }
            self.activity.send_modify(|last| *last = unreachable(last));
            sleep(wait).await;
            wait = (2 * wait).min(LATEST);
        }
    }

    async fn listen(&self) -> Answered<()> {
        let mut events = self.client.events(Method::GET, "events", None).await?;
        let mut before: Option<Snapshot> = None;
        while let Some((name, data)) = events.next().await? {
            if name != "status" { continue }
            let now: Snapshot = serde_json::from_value(data).map_err(|e| Failure::Garbled(format!("events: {e}")))?;
            if before.as_ref().is_none_or(|before| before.changes != now.changes) {
                self.learn().await?;
            }
            self.learn_open(&now);
            self.activity.send_modify(|last| *last = activity(last, before.as_ref(), &now));
            if !self.connected.send_replace(true) {
                log::info!("Connected to the server");
            }
            before = Some(now);
        }
        Ok(())
    }

    /// Learns what the server's events only say has changed, unless it's being changed from here: the server says so
    /// again once it is.
    async fn learn(&self) -> Answered<()> {
        let (changed, shown) = {
            let known = self.known.lock().unwrap();
            (known.changed, known.shown.as_ref().map(|(shown, _)| shown.clone()))
        };
        let picks = async {
            let Some(shown) = shown else { return Ok(None) };
            Ok(if_there(self.client.get::<Picks>(&at(&["conversations", &shown, "picks"])).await)?.map(|picks| (shown, picks)))
        };
        let (harnesses, preferences, settings, shown) =
            tokio::try_join!(self.client.get("harnesses"), self.client.get("preferences"), self.client.get("settings"), picks)?;
        let mut known = self.known.lock().unwrap();
        if known.harnesses.is_empty() || known.changed == changed && *self.unsent.borrow() == 0 {
            (known.harnesses, known.preferences, known.settings, known.shown) = (harnesses, preferences, settings, shown);
        }
        Ok(())
    }

    fn learn_open(&self, now: &Snapshot) {
        let mut known = self.known.lock().unwrap();
        if *self.unsent.borrow() == 0 {
            (known.open, known.new_picks) = (now.open.clone(), now.new_picks.clone());
        }
    }

    /// Looks what's open and picked for a new conversation, as a request has just changed it.
    async fn look_again(&self) -> Answered<()> {
        self.sent().await;
        let now = self.client.get("status").await?;
        self.learn_open(&now);
        Ok(())
    }

    pub fn activity(&self) -> Activity {
        self.activity.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Activity> {
        self.activity.subscribe()
    }

    /// Whether its events are coming, as that changes.
    pub fn connection(&self) -> watch::Receiver<bool> {
        self.connected.subscribe()
    }

    /// Waits till its events come.
    pub async fn connected(&self) {
        let _ = self.connected.subscribe().wait_for(|connected| *connected).await;
    }

    /// Waits till every change made here is known there.
    async fn sent(&self) {
        let _ = self.unsent.subscribe().wait_for(|unsent| *unsent == 0).await;
    }

    /// What [ask] comes to, once the server can be reached: asked again if the connection is lost meanwhile.
    async fn insist<T, F: Future<Output = Answered<T>>>(&self, ask: impl Fn() -> F) -> Answered<T> {
        loop {
            self.connected().await;
            match ask().await {
                Err(Failure::Unsent(why) | Failure::Cut(why)) => log::debug!("Asking the server again: {why}"),
                answer => return answer,
            }
            sleep(SOONEST).await;
        }
    }

    /// Knows [change] at once, and has the server told by [method] [path] with the body [change] gives, once those
    /// before are.
    fn change(self: &Arc<Self>, method: Method, path: String, change: impl FnOnce(&mut Known) -> Option<Value>) {
        let body = {
            let mut known = self.known.lock().unwrap();
            known.changed += 1;
            self.unsent.send_modify(|unsent| *unsent += 1);
            change(&mut known)
        };
        let me = self.clone();
        let _ = self.changes.send(Box::pin(async move {
            me.connected().await;
            if let Err(why) = me.client.ask::<Value>(method.clone(), &path, body.as_ref()).await {
                log::error!("{method} /{path}: {why}");
            }
        }));
    }

    pub fn shown(&self) -> Option<String> {
        self.known.lock().unwrap().open.clone()
    }

    pub fn resume(self: &Arc<Self>, conversation: &str) {
        self.change(Method::PUT, "open".into(), |known| {
            known.open = Some(conversation.into());
            Some(json!({ "conversation": conversation }))
        });
    }

    pub fn new_conversation(self: &Arc<Self>) {
        self.change(Method::DELETE, "open".into(), |known| {
            known.open = None;
            if let Some(default) = known.preferences.roles.new_chats.clone() { known.new_picks = known.starting(default); }
            None
        });
    }

    pub fn steer(self: &Arc<Self>, message: u64) {
        self.change(Method::POST, at(&["waiting", &message.to_string(), "steer"]), |_| None);
    }

    /// Takes the message [message] out of the line, unless it no longer waits: what was said.
    pub async fn take_out(self: &Arc<Self>, message: u64) -> Option<String> {
        let me = self.clone();
        self.on_runtime(async move {
            let taken: Value = me.client.ask(Method::DELETE, &at(&["waiting", &message.to_string()]), None).await
                .inspect_err(|why| log::warn!("Can't take the message out: {why}")).ok()?;
            taken["said"].as_str().map(String::from)
        }).await
    }

    pub fn stop(self: &Arc<Self>, conversation: Option<&str>) {
        self.change(Method::POST, conversation.map_or_else(|| "stop".into(), |conversation| at(&["conversations", conversation, "stop"])), |_| None);
    }

    /// Stops what runs in [conversation], and what waits there.
    pub fn stop_all_in(self: &Arc<Self>, conversation: &str) {
        for message in self.activity().waiting_in(conversation) {
            self.change(Method::DELETE, at(&["waiting", &message.id.to_string()]), |_| None);
        }
        self.stop(Some(conversation));
    }

    pub fn stop_speech(self: &Arc<Self>) {
        self.change(Method::DELETE, "speech".into(), |_| None);
    }

    pub fn pause_speech(self: &Arc<Self>, paused: bool) {
        self.change(Method::PATCH, "speech".into(), |_| Some(json!({ "paused": paused })));
    }

    pub fn stop_watch(self: &Arc<Self>, id: u64) {
        self.change(Method::DELETE, at(&["watches", &id.to_string()]), |_| None);
    }

    pub fn delete_conversation(self: &Arc<Self>, conversation: &str) {
        self.change(Method::DELETE, at(&["conversations", conversation]), |_| None);
    }

    pub fn run_task(self: &Arc<Self>, name: &str) {
        self.change(Method::POST, at(&["tasks", name, "run"]), |_| None);
    }

    pub fn set_task_on(self: &Arc<Self>, name: &str, on: bool) {
        self.change(Method::PATCH, at(&["tasks", name]), |_| Some(json!({ "on": on })));
    }

    /// As Server::view, once there's an answer: while the server can't be reached the chat keeps what it shows.
    pub async fn view(self: &Arc<Self>, viewing: Option<String>, read: Option<Span>, artifact: Option<Opening>) -> View {
        let me = self.clone();
        self.on_runtime(async move {
            loop {
                match me.insist(|| me.gather(&viewing, &read, &artifact)).await {
                    Ok(view) => return view,
                    Err(why) => log::error!("Can't read what the chat shows: {why}"),
                }
                sleep(LATEST).await;
            }
        }).await
    }

    async fn gather(&self, viewing: &Option<String>, read: &Option<Span>, artifact: &Option<Opening>) -> Answered<View> {
        self.sent().await;
        let (artifact, chats) = match artifact {
            Some(opening) => self.artifact(opening).await?.unzip(),
            None => (None, None),
        };
        let current = match (&artifact, &chats) {
            (Some(_), Some((beside, _))) => Some(beside.clone()),
            _ => self.shown(),
        };
        let detail = async {
            let Some(current) = &current else { return Ok(None) };
            if_there(self.client.get::<Detail>(&at(&["conversations", current])).await)
        };
        let page = async {
            let Some(current) = &current else { return Ok(None) };
            let query = match read.as_ref().filter(|read| read.session == *current) {
                Some(Span { from, to, .. }) => {
                    let to = to.map(|to| format!("&to={to}")).unwrap_or_default();
                    format!("from={from}{to}&limit={}", (HISTORY_KEPT_PAGES + 1) * HISTORY_PAGE)
                }
                None => format!("limit={HISTORY_PAGE}"),
            };
            Ok(if_there(self.client.get::<Exchanges>(&exchanges(current, &query)).await)?.map(|page| page.page(current)))
        };
        let runs = async {
            let Some(viewing) = viewing.as_ref().filter(|_| current.is_none()) else { return Ok(None) };
            if_there(self.client.get::<TaskRuns>(&at(&["tasks", viewing])).await)
        };
        let (listings, tasks, artifacts, detail, page, runs) = tokio::try_join!(
            self.client.get::<Vec<Listing>>("conversations"), self.client.get::<Vec<TaskListing>>("tasks"), self.client.get::<Vec<Listed>>("artifacts"),
            detail, page, runs)?;
        if let Some((current, detail)) = current.as_ref().zip(detail.as_ref()) {
            let mut known = self.known.lock().unwrap();
            if *self.unsent.borrow() == 0 { known.shown = Some((current.clone(), detail.picks.clone())); }
        }
        let conversation = current.as_ref().zip(detail.as_ref()).zip(page.filter(|page| !page.entries.is_empty()))
            .map(|((session, detail), page)| Opened { session: session.clone(), title: detail.title.clone(), first_at: detail.first_at, page });
        let task = runs.as_ref().zip(viewing.as_ref()).and_then(|(_, viewing)| tasks.iter().find(|listed| listed.task.name == *viewing)).map(|listed| listed.task.clone());
        Ok(View {
            rows: conversation.as_ref().map(rows).unwrap_or_default(),
            branchable: detail.as_ref().is_some_and(|detail| detail.branchable),
            run_task: detail.as_ref().and_then(|detail| detail.run_task.clone()),
            context: detail.as_ref().and_then(|detail| detail.context),
            worker: detail.and_then(|detail| detail.worker).map(|works| Worker { agent: works.agent, runs: works.harness.zip(works.model) }),
            task_runs: runs.map(|runs| runs.runs).unwrap_or_default(),
            chats: chats.map(|(_, chats)| chats).unwrap_or_default(),
            current, listings, tasks, conversation, task, artifacts, artifact,
        })
    }

    /// The page [opening] is of, with the conversation beside it and all of the artifact's, unless either is gone.
    async fn artifact(&self, opening: &Opening) -> Answered<Option<(ArtifactPage, (String, Vec<SideChat>))>> {
        let slug = &opening.slug;
        let providers = async {
            let provided: Vec<Provides> = self.client.get("providers").await?;
            self.known.lock().unwrap().providers = provided.into_iter()
                .map(|Provides { name, mode }| (name, if mode == "stream" { Mode::Stream } else { Mode::Once })).collect();
            Ok(())
        };
        let (path, chats) = (at(&["artifacts", slug]), at(&["artifacts", slug, "chats"]));
        let latest = async { if_there(self.client.get::<Artifact>(&path).await) };
        let chats = async { if_there(self.client.get::<ArtifactChats>(&chats).await) };
        let (latest, chats, ()) = tokio::try_join!(latest, chats, providers)?;
        let Some((latest, chats)) = latest.zip(chats).filter(|(_, chats)| chats.its.owns(&opening.conversation)) else { return Ok(None) };
        let older = match opening.version.filter(|version| *version != latest.version) {
            Some(version) => if_there(self.client.get::<Revision>(&at(&["artifacts", slug, "versions", &version.to_string()])).await)?,
            None => None,
        };
        Ok(ArtifactPage::of(latest, older).map(|page| (page, (opening.conversation.clone(), chats.chats))))
    }

    /// The page of [session] that [query] asks for: an empty one if it's deleted.
    pub fn page(self: &Arc<Self>, session: &str, query: String) -> tokio::task::JoinHandle<Page> {
        let (me, session) = (self.clone(), session.to_string());
        self.runtime.spawn(self.till_closed(async move {
            let path = exchanges(&session, &format!("{query}&limit={HISTORY_PAGE}"));
            me.insist(|| me.client.get::<Exchanges>(&path)).await.map(|page| page.page(&session))
                .inspect_err(|why| log::warn!("Can't read more of {session}: {why}")).unwrap_or_default()
        }))
    }

    /// As Server::send_command. It runs on if the connection is lost.
    pub async fn send_command(self: &Arc<Self>, beside: Option<Viewed>, conversation: Option<&str>, text: &str) -> bool {
        let mut command = json!({ "text": text, "typed": true, "speak": "none", "interrupt_speech": false, "async": true });
        if let Some(conversation) = conversation { command["conversation"] = conversation.into(); }
        if let Some(Viewed { slug, version }) = beside { command["artifact"] = json!({ "slug": slug, "version": version }); }
        let me = self.clone();
        self.on_runtime(async move {
            let commanding = me.commanding.read().await;
            let started: Value = loop {
                me.connected().await;
                me.sent().await;
                match me.client.ask(Method::POST, "commands", Some(&command)).await {
                    Ok(started) => break started,
                    Err(Failure::Unsent(why)) => log::debug!("Sending the command again: {why}"),
                    Err(why) => {
                        log::error!("The command wasn't run: {why}");
                        return true;
                    }
                }
                sleep(SOONEST).await;
            };
            drop(commanding);
            me.finished(started["id"].as_str().unwrap_or_default(), started["conversation"].as_str().unwrap_or_default()).await
        }).await
    }

    /// Whether the command [id], running in [conversation], came to a reply, once it's over.
    async fn finished(&self, id: &str, conversation: &str) -> bool {
        let (mut activity, path) = (self.activity.subscribe(), at(&["commands", id]));
        loop {
            match self.insist(|| self.client.get::<Value>(&path)).await {
                Ok(command) if command["status"] == "running" => {}
                Ok(command) => return command["status"] != "failed",
                Err(_) => return true, // a server started over knows nothing of it
            }
            let _ = activity.wait_for(|activity| !activity.running.iter().any(|running| running == conversation)).await;
            sleep(SOONEST).await; // it's over a moment after its run is
        }
    }

    /// Opens a copy of [conversation], of all of it or what's [before] an exchange: whether there's one.
    pub async fn branch(self: &Arc<Self>, conversation: &str, before: Option<i64>) -> bool {
        let (me, path) = (self.clone(), at(&["conversations", conversation, "branch"]));
        self.on_runtime(async move {
            me.sent().await;
            let branched = me.client.ask::<Value>(Method::POST, &path, Some(&json!({ "before": before }))).await;
            let branched = match branched {
                Ok(_) => me.look_again().await,
                Err(why) => Err(why),
            };
            branched.inspect_err(|why| log::error!("Can't branch the conversation: {why}")).is_ok()
        }).await
    }

    pub fn compact(self: &Arc<Self>, conversation: String) {
        let me = self.clone();
        // Beside the changes, as it can take minutes.
        self.runtime.spawn(async move {
            if let Err(why) = me.client.ask::<Value>(Method::POST, &at(&["conversations", &conversation, "compact"]), None).await {
                log::error!("Can't compact {conversation}: {why}");
            }
        });
    }

    /// Keeps what's unsaved of the reply [exchange] in [session]: its details as last kept, by this or any later write.
    pub async fn keep(self: &Arc<Self>, session: &str, exchange: i64) -> Option<String> {
        self.change_reply(session, exchange, None).await.0
    }

    pub async fn set_done(self: &Arc<Self>, session: &str, exchange: i64, path: &[usize], done: bool) -> Option<String> {
        let change = ("check", json!({ "path": path, "done": done }));
        let (details, changed) = self.change_reply(session, exchange, Some(change)).await;
        changed.and(details)
    }

    pub async fn choose(self: &Arc<Self>, session: &str, exchange: i64, path: &[usize], chosen: &[String]) -> Option<(String, String)> {
        let change = ("choose", json!({ "path": path, "chosen": chosen }));
        let (details, changed) = self.change_reply(session, exchange, Some(change)).await;
        details.zip(changed.and_then(|changed| changed.answer))
    }

    /// Keeps what's unsaved of the reply [exchange] in [session], then makes [change], a kind and its body, if there's
    /// one: the reply's details as last kept, and what the change came to, if it was made.
    async fn change_reply(self: &Arc<Self>, session: &str, exchange: i64, change: Option<(&'static str, Value)>) -> (Option<String>, Option<Changed>) {
        let (me, reply) = (self.clone(), self.replies.get(exchange));
        let (session, exchange) = (session.to_string(), exchange.to_string());
        self.on_runtime(async move {
            let _one = reply.keeping.lock().await;
            let path = |what: &str| at(&["conversations", &session, "exchanges", &exchange, what]);
            for (at, slot) in reply.unsaved() {
                let body = json!({ "path": at, "slot": slot });
                match me.client.ask::<Changed>(Method::POST, &path("refill"), Some(&body)).await {
                    Ok(kept) => {
                        reply.refilled(&at, &slot);
                        reply.kept_last(kept.details);
                    }
                    Err(why) => log::warn!("Can't keep what a live ref holds: {why}"),
                }
            }
            let Some((what, body)) = change else { return (reply.details(), None) };
            let changed = me.client.ask::<Changed>(Method::POST, &path(what), Some(&body)).await;
            let changed = changed.inspect_err(|why| log::error!("Can't {what} it: {why}")).ok();
            if let Some(changed) = &changed { reply.kept_last(changed.details.clone()); }
            (reply.details(), changed)
        }).await
    }

    /// What the live ref to [path] comes to hold, once that's not what was there at [modified].
    pub fn follow_ref(self: &Arc<Self>, path: &str, modified: u64) -> Feed<Result<Slot, String>> {
        let (me, path) = (self.clone(), format!("refs/stream?path={}", escaped(path)));
        self.feed(move |told| async move {
            let mut last = modified;
            me.stream(|| path.clone(), |name, data| {
                let _ = told.send(if name == "ref" {
                    let slot = serde_json::from_value::<Slot>(data).map_err(|e| e.to_string());
                    let modified = slot.as_ref().ok().and_then(Source::of).map(|source| source.modified);
                    if modified == Some(last) { return }
                    last = modified.unwrap_or(last);
                    slot
                } else {
                    Err(detail(&data))
                });
            }).await;
        })
    }

    /// The log's text, from its latest on, as it's written.
    pub fn follow_log(self: &Arc<Self>) -> Feed<String> {
        let me = self.clone();
        self.feed(move |told| async move {
            let offset = std::sync::atomic::AtomicI64::new(-1);
            let path = || match offset.load(std::sync::atomic::Ordering::Relaxed) {
                -1 => "logs/stream".into(),
                offset => format!("logs/stream?offset={offset}"),
            };
            me.stream(path, |_, data| {
                offset.store(data["offset"].as_i64().unwrap_or(-1), std::sync::atomic::Ordering::Relaxed);
                let _ = told.send(data["text"].as_str().unwrap_or_default().into());
            }).await;
        })
    }

    fn feed<T: Send + 'static, F: Future<Output = ()> + Send + 'static>(&self, work: impl FnOnce(mpsc::UnboundedSender<T>) -> F) -> Feed<T> {
        let (told, news) = mpsc::unbounded_channel();
        let mut work_on = tokio::task::JoinSet::new();
        work_on.spawn_on(self.till_closed(work(told)), &self.runtime);
        unfold((news, work_on), |(mut news, work_on)| async move { Some((news.recv().await?, (news, work_on))) }).boxed_local()
    }

    /// Tells [event] of each event of the stream at [path], opening it again each time the connection is lost, till
    /// the server refuses it.
    async fn stream(&self, path: impl Fn() -> String, mut event: impl FnMut(&str, Value)) {
        loop {
            let path = path();
            let mut events = match self.insist(|| self.client.events(Method::GET, &path, None)).await {
                Ok(events) => events,
                Err(why) => return log::warn!("Can't follow {path}: {why}"),
            };
            while let Ok(Some((name, data))) = events.next().await {
                event(&name, data);
            }
            sleep(SOONEST).await;
        }
    }

    pub fn act(self: &Arc<Self>, name: &str, given: Value) -> tokio::task::JoinHandle<Result<String, String>> {
        let (me, path) = (self.clone(), at(&["actions", name]));
        self.runtime.spawn(async move {
            let ran: Value = me.client.ask(Method::POST, &path, Some(&given)).await.map_err(|why| why.to_string())
                .inspect_err(|why| log::warn!("/{path}: {why}"))?;
            Ok(ran["output"].as_str().unwrap_or_default().into())
        })
    }

    pub fn providers(self: &Arc<Self>) -> ProviderRegistry {
        let mut registry = ProviderRegistry::default();
        for (name, mode) in self.known.lock().unwrap().providers.iter().cloned() {
            let (me, path) = (self.clone(), at(&["providers", &name]));
            registry.register(name, mode, Box::new(move |given, mut give| {
                let (me, path) = (me.clone(), path.clone());
                Box::pin(async move {
                    if mode == Mode::Once {
                        let gave: Value = me.client.ask(Method::POST, &path, Some(&given)).await.map_err(|why| why.to_string())?;
                        give(Ok(gave["data"].clone()));
                        return Ok(());
                    }
                    let mut events = me.client.events(Method::POST, &format!("{path}/stream"), Some(&given)).await.map_err(|why| why.to_string())?;
                    // Why it failed is the last thing said of one that did.
                    let mut wrong = None;
                    while let Some((event, data)) = events.next().await.map_err(|why| why.to_string())? {
                        if let Some(why) = wrong.take() { give(Err(why)); }
                        if event == "data" { give(Ok(data["data"].clone())) } else { wrong = Some(detail(&data)) }
                    }
                    wrong.map_or(Ok(()), Err)
                })
            }));
        }
        registry
    }

    /// The conversation selected for the artifact [slug], if there's one by that name.
    pub async fn selected_chat(self: &Arc<Self>, slug: &str) -> Option<String> {
        let (me, path) = (self.clone(), at(&["artifacts", slug, "chats"]));
        self.on_runtime(async move {
            me.sent().await;
            me.insist(|| me.client.get::<ArtifactChats>(&path)).await.inspect_err(|why| log::warn!("Can't read an artifact's chats: {why}")).ok()
                .map(|chats| chats.its.selected)
        }).await
    }

    pub fn select_chat(self: &Arc<Self>, slug: &str, conversation: &str) {
        self.change(Method::PUT, at(&["artifacts", slug, "chats", "selected"]), |_| Some(json!({ "conversation": conversation })));
    }

    /// Selects a new conversation for the artifact [slug], or moves [conversation] there: the one selected, if it did.
    pub async fn add_chat(self: &Arc<Self>, slug: &str, conversation: Option<&str>) -> Option<String> {
        let (me, path) = (self.clone(), at(&["artifacts", slug, "chats"]));
        let body = conversation.map_or_else(|| json!({}), |conversation| json!({ "conversation": conversation }));
        self.on_runtime(async move {
            me.sent().await;
            let added = me.client.ask::<Value>(Method::POST, &path, Some(&body)).await.inspect_err(|why| log::error!("Can't add a chat: {why}")).ok()?;
            me.look_again().await.ok()?; // one moved there is no longer open
            added["conversation"].as_str().map(String::from)
        }).await
    }

    pub fn restore_artifact(self: &Arc<Self>, slug: &str, version: i64) {
        self.change(Method::POST, at(&["artifacts", slug, "versions", &version.to_string(), "restore"]), |_| None);
    }

    pub fn delete_artifact(self: &Arc<Self>, slug: &str, version: i64) {
        self.change(Method::DELETE, format!("{}?version={version}", at(&["artifacts", slug])), |_| None);
    }

    pub fn harnesses(&self) -> Vec<Harness> {
        self.known.lock().unwrap().harnesses.clone()
    }

    pub fn picks(&self, conversation: Option<&str>) -> Picks {
        self.known.lock().unwrap().picks(conversation)
    }

    pub fn starting(&self, pair: Pair) -> Picks {
        self.known.lock().unwrap().starting(pair)
    }

    pub fn holder(&self, role: Role) -> Option<Pair> {
        self.known.lock().unwrap().preferences.roles.of(role).clone()
    }

    /// Gives [pair] the role [role], or, for none, leaves it to its fallback.
    pub fn assign(self: &Arc<Self>, role: Role, pair: Option<&Pair>) {
        self.change(Method::PATCH, "preferences".into(), |known| {
            *known.preferences.roles.of(role) = pair.cloned();
            if role == Role::NewChats && let Some(pair) = pair && let Some(harness) = known.harnesses.iter_mut().find(|harness| harness.name == pair.harness) {
                harness.default_model.clone_from(&pair.model);
            }
            let role = serde_json::to_value(role).expect("a role as JSON");
            Some(json!({ "roles": { role.as_str().expect("its name"): pair } }))
        });
    }

    pub fn properties(&self, pair: &Pair) -> Properties {
        self.known.lock().unwrap().properties(pair)
    }

    pub fn update_properties(self: &Arc<Self>, pair: &Pair, update: impl FnOnce(&mut Properties)) {
        self.change(Method::PATCH, model(pair), |known| {
            let properties = known.properties.entry((pair.harness.clone(), pair.model.clone())).or_default();
            update(properties);
            Some(json!({ "effort": properties.effort, "auto_compact": properties.auto_compact, "hidden": properties.hidden }))
        });
    }

    pub fn auto_compact(&self, pair: &Pair) -> f64 {
        let known = self.known.lock().unwrap();
        AutoCompact::clamp(known.properties(pair).auto_compact.unwrap_or(known.preferences.auto_compact))
    }

    pub fn set_auto_compact(self: &Arc<Self>, pair: &Pair, share: f64) {
        let share = AutoCompact::clamp(share);
        if self.properties(pair).auto_compact.is_some() {
            return self.update_properties(pair, |properties| properties.auto_compact = Some(share));
        }
        self.change(Method::PATCH, "preferences".into(), |known| {
            known.preferences.auto_compact = share;
            Some(json!({ "auto_compact": share }))
        });
    }

    /// Has [conversation] (None: the new one) run with the [what] ("harness", say) [picked], and with what [pick] says
    /// that makes of the rest, till the server does.
    fn switch(self: &Arc<Self>, conversation: Option<&str>, what: &str, picked: &str, pick: impl FnOnce(&Known, Picks) -> Picks) {
        let path = conversation.map_or_else(|| "picks".into(), |conversation| at(&["conversations", conversation, "picks"]));
        self.change(Method::PATCH, path, |known| {
            let picks = pick(known, known.picks(conversation));
            known.pick(conversation, picks);
            Some(json!({ what: picked }))
        });
    }

    pub fn switch_harness(self: &Arc<Self>, name: &str, conversation: Option<&str>) {
        self.switch(conversation, "harness", name, |known, before| {
            let pair = Pair { harness: name.into(), model: known.default_model(name) };
            let effort = known.own_effort(&pair).unwrap_or(before.effort);
            Picks { effort: known.fit(name, effort), harness: pair.harness, model: pair.model }
        });
    }

    pub fn switch_model(self: &Arc<Self>, model: &str, conversation: Option<&str>) {
        self.switch(conversation, "model", model, |known, before| {
            let effort = known.own_effort(&Pair { harness: before.harness.clone(), model: model.into() }).unwrap_or(before.effort);
            Picks { effort, harness: before.harness, model: model.into() }
        });
    }

    pub fn switch_effort(self: &Arc<Self>, effort: &str, conversation: Option<&str>) {
        self.switch(conversation, "effort", effort, |_, before| Picks { effort: effort.into(), ..before });
    }

    /// The models [conversation]'s harness (None: the new one's) can be switched to, with what it runs with known again.
    pub async fn models(self: &Arc<Self>, conversation: Option<String>) -> Vec<String> {
        let me = self.clone();
        self.on_runtime(async move {
            me.sent().await;
            if let Some(conversation) = &conversation {
                let path = at(&["conversations", conversation, "picks"]);
                match me.insist(|| me.client.get::<Picks>(&path)).await {
                    Ok(picks) => me.known.lock().unwrap().pick(Some(conversation), picks),
                    Err(why) => log::debug!("Can't read what {conversation} runs with: {why}"),
                }
            }
            let picks = me.picks(conversation.as_deref());
            let mut models = me.models_of(&picks.harness).await;
            let known = me.known.lock().unwrap();
            models.retain(|model| *model == picks.model || !known.properties(&Pair { harness: picks.harness.clone(), model: model.clone() }).hidden);
            models
        }).await
    }

    pub async fn all_models(self: &Arc<Self>, harness: &str) -> Vec<String> {
        let (me, harness) = (self.clone(), harness.to_string());
        self.on_runtime(async move { me.models_of(&harness).await }).await
    }

    /// Every model of [harness], what's set for each then being known.
    async fn models_of(&self, harness: &str) -> Vec<String> {
        self.sent().await;
        let changed = self.known.lock().unwrap().changed;
        let path = format!("{}?all=true", at(&["harnesses", harness, "models"]));
        let models = self.insist(|| self.client.get::<Vec<Model>>(&path)).await.inspect_err(|why| log::warn!("Can't list {harness}'s models: {why}")).unwrap_or_default();
        let mut known = self.known.lock().unwrap();
        let is_new = known.changed == changed && models.iter().fold(false, |is_new, model| {
            let was = known.properties.insert((harness.into(), model.name.clone()), model.properties.clone());
            is_new | (was.unwrap_or_default() != model.properties)
        });
        drop(known);
        if is_new {
            self.activity.send_modify(|activity| activity.changes += 1); // the chat shows some of it
        }
        models.into_iter().map(|model| model.name).collect()
    }

    /// The harnesses, with whether each is ready.
    async fn probe(self: &Arc<Self>) -> Vec<Harness> {
        let me = self.clone();
        self.on_runtime(async move {
            let mut probed = me.probed.lock().await;
            if let Some((at, harnesses)) = &*probed && at.elapsed() < PROBE_KEPT {
                return harnesses.clone();
            }
            let harnesses: Vec<Harness> = me.client.get("harnesses?probe=true").await.inspect_err(|why| log::warn!("Can't check the harnesses: {why}")).unwrap_or_default();
            *probed = Some((Instant::now(), harnesses.clone()));
            harnesses
        }).await
    }

    pub async fn unready(self: &Arc<Self>, harness: &str) -> Option<String> {
        self.probe().await.into_iter().find(|probed| probed.name == harness)?.unready
    }

    /// Whether [harness] is signed in, if that can be told.
    pub async fn signed_in(self: &Arc<Self>, harness: &str) -> Option<bool> {
        self.probe().await.into_iter().find(|probed| probed.name == harness)?.ready
    }

    pub async fn agents(self: &Arc<Self>) -> Result<Vec<(Agent, String)>, String> {
        let me = self.clone();
        let answer: Option<Answered<Vec<Value>>> = self.on_runtime(async move { Some(me.client.get("agents").await) }).await;
        let agents = answer.unwrap_or_else(|| Ok(Vec::new())).map_err(|why| why.to_string())?;
        Ok(agents.iter().map(|agent| {
            let text = |name: &str| agent[name].as_str().unwrap_or_default().to_string();
            let texts = |name: &str| agent[name].as_array().into_iter().flatten().filter_map(|text| text.as_str().map(String::from)).collect();
            let definition = Definition {
                name: text("name"), description: text("description"), harness: text("harness"), model: None, tools: texts("tools"),
                credentials: texts("credentials"), network: agent["network"] == true, writes: texts("writes"), reads: texts("reads"), watches: Vec::new(),
                limits: Limits { cpus: agent["limits"]["cpus"].as_f64(), memory_mb: agent["limits"]["memory_mb"].as_u64() },
                time: agent["time_secs"].as_u64().map(Duration::from_secs), prompt: String::new(),
            };
            (Agent { repo: text("repo").into(), definition }, text("model"))
        }).collect())
    }

    pub fn voice(&self) -> Voice {
        self.known.lock().unwrap().preferences.voice.clone()
    }

    pub fn update_voice(self: &Arc<Self>, update: impl FnOnce(&mut Voice)) {
        self.change(Method::PATCH, "preferences".into(), |known| {
            update(&mut known.preferences.voice);
            Some(json!({ "voice": known.preferences.voice }))
        });
    }

    pub fn advanced(&self) -> Map<String, Value> {
        self.known.lock().unwrap().preferences.advanced.clone()
    }

    pub fn setting(&self, name: &str) -> Value {
        self.known.lock().unwrap().settings[name].clone()
    }

    pub fn set_advanced(self: &Arc<Self>, key: &str, value: Value) {
        self.change(Method::PATCH, "preferences".into(), |known| {
            known.preferences.advanced.insert(key.into(), value.clone());
            Some(json!({ "advanced": { key: value } }))
        });
    }
}

/// What an error event says.
fn detail(data: &Value) -> String {
    data["detail"].as_str().unwrap_or("it failed").into()
}

#[cfg(test)]
pub mod tests {
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::sync::LazyLock;
    use std::sync::atomic::Ordering;

    use tokio::runtime::Runtime;

    use super::*;
    use crate::agent::reply::plain;
    use crate::history::Took;
    use crate::server::api::router;
    use crate::server::api::tests::soon;
    use crate::server::https;
    use crate::services::fakes::{World, world};

    /// A CA and the server certificate it signed, made as Saambha's are.
    static CERTIFICATES: LazyLock<tempfile::TempDir> = LazyLock::new(|| {
        let dir = tempfile::tempdir().unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/gen_certs.sh");
        assert!(std::process::Command::new("bash").arg(script).arg(dir.path()).output().unwrap().status.success());
        dir
    });

    pub fn pem(name: &str) -> PathBuf {
        CERTIFICATES.path().join(name)
    }

    pub fn ca() -> Vec<u8> {
        std::fs::read(pem("ca.pem")).unwrap()
    }

    /// A world's server, on a runtime of its own so that stopping it ends all its connections.
    pub struct Host {
        runtime: Option<Runtime>,
        pub port: u16,
    }

    impl Host {
        pub fn new(w: &World, port: u16) -> Host {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
            // A program another test is just starting holds a copy of a stopped host's socket till it's its own.
            let listener = (0..100).find_map(|_| {
                TcpListener::bind(("127.0.0.1", port)).inspect_err(|_| std::thread::sleep(Duration::from_millis(20))).ok()
            }).expect("the port, free again");
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let listener = { let _in = runtime.enter(); tokio::net::TcpListener::from_std(listener).unwrap() };
            runtime.spawn(https::serve(listener, https::tls(&pem("cert.pem"), &pem("key.pem")).unwrap(), router(w.services.clone())));
            Host { runtime: Some(runtime), port }
        }

        fn remote(&self) -> Arc<Remote> {
            Remote::new(Client::new(&format!("https://127.0.0.1:{}", self.port), &ca()).unwrap(), Handle::current())
        }

        async fn stop(mut self) {
            let runtime = self.runtime.take().unwrap();
            tokio::task::spawn_blocking(move || runtime.shutdown_timeout(Duration::from_secs(5))).await.unwrap();
        }
    }

    impl Drop for Host {
        fn drop(&mut self) {
            if let Some(runtime) = self.runtime.take() { runtime.shutdown_background(); }
        }
    }

    /// One connected to [w]'s server, for as long as that's held.
    async fn connected(w: &World) -> (Host, Arc<Remote>) {
        let host = Host::new(w, 0);
        let remote = host.remote();
        remote.connected().await;
        (host, remote)
    }

    fn replies(w: &World, reply: Value) {
        *w.assistant.reply.lock().unwrap() = Some(json!({ "say": "Here.", "reply": reply }).to_string());
    }

    async fn shows(remote: &Arc<Remote>) -> View {
        remote.view(None, None, None).await
    }

    /// The exchange last shown: its id and details.
    async fn last(remote: &Arc<Remote>) -> (i64, String) {
        let entry = shows(remote).await.conversation.unwrap().page.entries.pop().unwrap();
        (entry.id, entry.details)
    }

    fn file(w: &World, name: &str, text: &str) -> PathBuf {
        let path = w.dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    // SRV-5
    #[tokio::test]
    async fn commands_run_fail_and_are_stopped_there() {
        let w = world();
        let (_host, remote) = connected(&w).await;
        let send = |text: &'static str| tokio::spawn({ let remote = remote.clone(); async move { remote.send_command(None, None, text).await } });
        assert!(shows(&remote).await.conversation.is_none());

        w.assistant.holding.store(true, Ordering::SeqCst);
        let run = send("hello");
        soon(|| remote.activity().running == ["conv-1"]).await;
        assert!(!run.is_finished());
        w.assistant.hold.notify_one();
        assert!(run.await.unwrap());
        let view = shows(&remote).await;
        assert_eq!((view.current.as_deref(), view.branchable, view.listings.len()), (Some("conv-1"), true, 1));
        assert_eq!(view.conversation.unwrap().page.entries[0].said, "hello");
        assert!(!view.rows.is_empty());

        let stopped = send("stop me");
        soon(|| w.assistant.asked.lock().unwrap().len() == 2).await;
        remote.stop(Some("conv-1"));
        stopped.await.unwrap();
        assert_eq!(w.assistant.dropped.load(Ordering::SeqCst), 1);

        w.assistant.holding.store(false, Ordering::SeqCst);
        *w.assistant.error.lock().unwrap() = Some("no model".into());
        assert!(!send("fail").await.unwrap());
    }

    // SRV-5
    #[tokio::test]
    async fn conversations_are_opened_branched_paged_and_deleted_there() {
        let w = world();
        let (_host, remote) = connected(&w).await;
        for text in ["one", "two"] {
            w.now.fetch_add(1, Ordering::SeqCst);
            remote.send_command(None, None, text).await;
        }
        let (second, _) = last(&remote).await;

        assert!(remote.branch("conv-1", Some(second)).await);
        let copy = shows(&remote).await;
        assert_eq!((copy.current.as_deref(), copy.listings.len()), (w.services.open.shown().as_deref(), 2));
        assert_eq!(copy.conversation.unwrap().page.entries.iter().map(|entry| entry.said.as_str()).collect::<Vec<_>>(), ["one"]);

        remote.resume("conv-1");
        assert_eq!(remote.shown().as_deref(), Some("conv-1"));
        let entries = shows(&remote).await.conversation.unwrap().page.entries;
        let earlier = remote.page("conv-1", format!("before={}", entries[1].id)).await.unwrap();
        assert_eq!(earlier.entries.iter().map(|entry| entry.said.as_str()).collect::<Vec<_>>(), ["one"]);

        remote.new_conversation();
        assert!(shows(&remote).await.current.is_none());
        remote.delete_conversation("conv-1");
        assert_eq!(shows(&remote).await.listings.len(), 1);
        assert!(!w.services.history.has("conv-1"));
    }

    // SRV-5, CHAT-44
    #[tokio::test]
    async fn the_steps_taken_there_come_with_their_commands() {
        let w = world();
        let steps = ["skill spotify".into(), ToolUse { what: "Bash: Build".into(), command: Some("make\nmake install".into()) }];
        for steps in [&steps[..], &steps[..1]] {
            let id = w.services.history.asked("hello", false, "s1");
            w.services.history.answered("s1", id, &plain("Hello"), Took { steps: steps.to_vec(), ..Took::default() });
        }
        let (_host, remote) = connected(&w).await;

        let entries = remote.page("s1", String::new()).await.unwrap().entries;

        assert_eq!(entries.iter().map(|entry| &entry.steps[..]).collect::<Vec<_>>(), [&steps[..], &steps[..1]]);
    }

    // SRV-5
    #[tokio::test]
    async fn checks_choices_and_live_refs_are_kept_there() {
        let w = world();
        let path = file(&w, "refs/a.json", r#"{"type": "text", "text": "first"}"#);
        replies(&w, json!({ "type": "stack", "children": [
            { "type": "check", "text": "Milk", "done": false }, { "type": "ref", "path": path, "live": true },
        ] }));
        let (_host, remote) = connected(&w).await;
        remote.send_command(None, None, "hello").await;
        let (exchange, details) = last(&remote).await;
        assert!(details.contains("first"), "{details}");

        let modified = crate::refs::modified(path.to_str().unwrap()).unwrap();
        let mut news = remote.follow_ref(path.to_str().unwrap(), modified);
        file(&w, "refs/a.json", r#"{"type": "text", "text": "second"}"#);
        let slot = news.next().await.unwrap().unwrap();
        let drawn = remote.replies.get(exchange);
        drawn.add(&[1], slot);
        let kept = remote.keep("conv-1", exchange).await.unwrap();

        assert!(kept.contains("second") && !drawn.has_unsaved(), "{kept}");
        let ticked = remote.set_done("conv-1", exchange, &[0], true).await.unwrap();
        assert!(ticked.contains("second") && ticked != kept, "{ticked}");
        assert_eq!(last(&remote).await.1, ticked);
        assert_eq!(remote.set_done("conv-1", exchange, &[9], true).await, None);
    }

    // SRV-5
    #[tokio::test]
    async fn what_a_conversation_runs_with_changes_at_once_here_then_there() {
        let w = world();
        let (_host, remote) = connected(&w).await;
        assert_eq!(remote.picks(None), w.services.harnesses.picks(None));

        remote.switch_harness("claude", None);
        let picks = remote.picks(None);
        remote.sent().await;

        assert_eq!((picks.harness.as_str(), picks.model.as_str(), picks.effort.as_str()), ("claude", "haiku", "low"));
        assert_eq!(w.services.harnesses.picks(None), picks);
        assert_eq!(remote.models(None).await, ["haiku"]);
    }

    // SRV-5
    #[tokio::test]
    async fn preferences_are_changed_there_and_changes_made_there_are_known() {
        let w = world();
        let (_host, remote) = connected(&w).await;
        let titles = Pair { harness: "claude".into(), model: "haiku".into() };

        remote.assign(Role::Titles, Some(&titles));
        remote.update_voice(|voice| voice.microphone = "desk".into());
        remote.set_auto_compact(&titles, 0.5);
        remote.update_properties(&titles, |properties| properties.hidden = true);
        remote.sent().await;

        assert_eq!(w.services.harnesses.holder(Role::Titles), Some(titles.clone()));
        assert_eq!(w.services.preferences.voice().microphone, "desk");
        assert_eq!((remote.auto_compact(&titles), w.services.auto_compact.get(&titles)), (0.5, 0.5));
        assert!(w.services.preferences.properties(&titles).hidden);

        w.services.preferences.update_voice(|voice| voice.speaker = "hall".into());
        w.services.status.changed();
        soon(|| remote.voice().speaker == "hall").await;
    }

    // SRV-5
    #[tokio::test]
    async fn an_artifact_is_shown_with_its_data_and_chats_and_acted_on_there() {
        let w = world();
        file(&w, "builtin-skills/jobs/SKILL.md", "---\nactions:\n  mark: [sh, cat.sh]\n  fail: [sh, bad.sh]\ndata:\n  list: [sh, cat.sh]\n  live: {run: [sh, live.sh], stream: true}\n---\n");
        for (name, script) in [("cat.sh", "cat"), ("bad.sh", "echo no >&2; exit 1"), ("live.sh", "echo 1; echo 2; echo offline >&2; exit 1")] {
            file(&w, &format!("builtin-skills/jobs/{name}"), script);
        }
        let (_host, remote) = connected(&w).await;
        for title in ["Board", "Newer"] {
            let body = json!({ "title": title, "body": { "type": "text", "text": "x" } });
            remote.client.ask::<Value>(Method::PUT, "artifacts/board", Some(&body)).await.unwrap();
        }
        let conversation = remote.selected_chat("board").await.unwrap();
        let opening = |version| Some(Opening { slug: "board".into(), version, conversation: conversation.clone() });

        let page = remote.view(None, None, opening(None)).await.artifact.unwrap();
        assert_eq!((page.title.as_str(), &page.versions[..]), ("Newer", &[2, 1][..]));
        assert_eq!(remote.view(None, None, opening(Some(1))).await.artifact.unwrap().title, "Board");
        let another = remote.add_chat("board", None).await.unwrap();
        assert_eq!(remote.selected_chat("board").await, Some(another));

        let provide = async |name: &str| {
            let given = Arc::new(Mutex::new(Vec::new()));
            let give = { let given = given.clone(); Box::new(move |data: Result<Value, String>| given.lock().unwrap().push(data)) };
            let ended = remote.providers().provide(name, json!({ "a": 1 }), give).unwrap().await;
            let given = given.lock().unwrap().clone();
            (given, ended)
        };
        assert_eq!(provide("jobs.list").await, (vec![Ok(json!({ "a": 1 }))], Ok(())));
        assert_eq!(provide("jobs.live").await, (vec![Ok(json!(1)), Ok(json!(2))], Err("offline".into())));
        assert_eq!(remote.act("jobs.mark", json!({ "a": 1 })).await.unwrap().unwrap().trim(), r#"{"a":1}"#);
        assert_eq!(remote.act("jobs.fail", json!({})).await.unwrap(), Err("no".into()));

        remote.delete_artifact("board", 2);
        assert!(remote.view(None, None, opening(None)).await.artifact.is_none());
    }

    // SRV-5, SRV-6
    #[tokio::test]
    async fn the_log_is_followed_without_a_gap_or_a_repeat_across_a_restart() {
        let w = world();
        file(&w, "saambha.log", "one\n");
        let (host, remote) = connected(&w).await;
        let mut log = remote.follow_log();
        assert_eq!(log.next().await.unwrap(), "one\n");

        let port = host.port;
        host.stop().await;
        file(&w, "saambha.log", "one\ntwo\n");
        let _host = Host::new(&w, port);

        assert_eq!(log.next().await.unwrap(), "two\n");
    }

    // SRV-6
    #[tokio::test]
    async fn the_dot_says_its_reconnecting_till_it_is_and_knows_what_changed_meanwhile() {
        let w = world();
        let (host, remote) = connected(&w).await;
        assert_eq!(remote.activity().model_cold, None);
        let port = host.port;

        host.stop().await;
        soon(|| remote.activity().model_cold.as_deref() == Some(RECONNECTING)).await;
        assert_eq!(remote.activity().look().0, crate::status::State::Cold);
        let changes = remote.activity().changes;
        w.services.resume("elsewhere");
        w.services.preferences.update_voice(|voice| voice.speaker = "hall".into());
        let sent = tokio::spawn({ let remote = remote.clone(); async move { remote.send_command(None, None, "hello").await } });
        let _host = Host::new(&w, port);

        soon(|| remote.activity().model_cold.is_none()).await;
        assert!(remote.activity().changes > changes, "the chat reads what it shows again");
        assert_eq!(remote.voice().speaker, "hall");
        assert!(sent.await.unwrap(), "what's sent meanwhile is run once it can be");
        assert_eq!(*w.assistant.asked.lock().unwrap(), ["[typed] hello"]);
    }

    // SRV-11
    #[tokio::test]
    async fn once_closed_what_was_asked_has_reached_it_and_nothing_goes_on() {
        let w = world();
        let (host, remote) = connected(&w).await;
        w.assistant.holding.store(true, Ordering::SeqCst);
        let sent = tokio::spawn({ let remote = remote.clone(); async move { remote.send_command(None, None, "hello").await } });
        while remote.commanding.try_write().is_ok() { tokio::task::yield_now().await; }
        remote.update_voice(|voice| voice.speaker = "hall".into());
        let mut log = remote.follow_log();

        remote.part().await;
        remote.close();

        assert_eq!(w.services.preferences.voice().speaker, "hall");
        soon(|| w.assistant.asked.lock().unwrap().len() == 1).await;
        sent.await.unwrap();
        while log.next().await.is_some() {}
        drop(log);
        host.stop().await;
        assert!(remote.view(None, None, None).await.listings.is_empty(), "nothing waits for it any more");
        let remote = { let weak = Arc::downgrade(&remote); drop(remote); weak };
        soon(|| remote.upgrade().is_none()).await;
    }

    // SRV-4
    #[tokio::test]
    async fn a_server_not_there_yet_is_waited_for() {
        let w = world();
        let port = { let host = Host::new(&w, 0); let port = host.port; host.stop().await; port };
        let remote = Remote::new(Client::new(&format!("https://127.0.0.1:{port}"), &ca()).unwrap(), Handle::current());
        assert_eq!(remote.activity().model_cold.as_deref(), Some(RECONNECTING));
        remote.resume("c1");

        let _host = Host::new(&w, port);
        remote.sent().await;

        assert_eq!(w.services.open.shown().as_deref(), Some("c1"));
    }
}
