//! Saambha's server: what the dot and its panel show of it and ask of it. It's in this process, where commands run
//! on the server's runtime and the UI's main loop awaits them, or, with --connect or --ssh, elsewhere, over its API (see
//! remote).

use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{LocalBoxStream, StreamExt, unfold};
use gtk::prelude::*;
use gtk::{gio, glib};
use json_blocks::{Local, ProviderRegistry, Providing, Slot};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::runtime::Handle;
use tokio::sync::{Notify, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::agent::harnesses::Role;
use crate::agent::preferences::{self, Pair, Picks, Properties, Voice};
use crate::agent::readiness;
use crate::agents::Agent;
use crate::artifact_chats::Viewed;
use crate::history::Page;
use crate::refs::{self, Reply};
use crate::services::{Services, Source};
use crate::settings::{HISTORY_KEPT_PAGES, HISTORY_PAGE, Settings, Ssh};
use crate::status::Activity;
use crate::tasks::Patch;
use crate::ui::view::{ArtifactPage, Opening, Span, View, gather};
use client::Client;
use remote::Remote;
use ssh::{Link, Tunnel};

mod client;
mod remote;
mod ssh;

/// The least time between two changes to a file told of, in ms: GLib's own, 800, shows.
const RATE_LIMIT: i32 = 20;
/// How often the log is read again while its window is open.
const LOG_POLL: Duration = Duration::from_millis(700);
/// How long a server that answers gets to say what goes on there.
const GREETING: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct Server {
    backend: Backend,
    pub(super) runtime: Handle,
    pub(super) settings: Arc<Settings>,
}

#[derive(Clone)]
enum Backend {
    /// In this process.
    Here(Arc<Services>),
    There(Arc<Remote>),
}
use Backend::{Here, There};

/// Where a server elsewhere is.
#[derive(Clone, Debug, PartialEq)]
pub enum Address {
    /// --connect: its URL, and the text of the PEM file of the CA certificate it's trusted by.
    Url { url: String, ca: Vec<u8> },
    Ssh(Ssh),
}

/// A server shown, and what's kept up for it, which ends with this.
pub struct Connection {
    pub server: Server,
    tunnel: Option<Tunnel>,
}

impl Connection {
    /// Ends it once what's been asked of the server has reached it: no tunnel is left then.
    pub async fn close(mut self) {
        if let There(remote) = &self.server.backend { remote.part().await; }
        let tunnel = self.tunnel.take();
        drop(self);
        if let Some(tunnel) = tunnel { tunnel.close().await; }
    }
}

impl From<Server> for Connection {
    fn from(server: Server) -> Connection {
        Connection { server, tunnel: None }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let There(remote) = &self.server.backend { remote.close(); }
    }
}

/// A harness, as the UI offers it.
#[derive(Clone, Debug, Deserialize)]
pub struct Harness {
    pub name: String,
    pub installed: bool,
    /// Whether the chat offers it.
    pub offered: bool,
    pub default_model: String,
    /// Least first.
    pub efforts: Vec<String>,
    /// Whether it's signed in too, and what it lacks if not, where that was asked for.
    ready: Option<bool>,
    unready: Option<String>,
}

/// Has [then] use what [work] comes to: at once if it's there, as what's asked of a server in this process is.
pub(super) fn once<T: 'static>(work: impl Future<Output = T> + 'static, then: impl FnOnce(T) + 'static) {
    let mut work = Box::pin(work);
    match work.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(it) => then(it),
        std::task::Poll::Pending => {
            glib::spawn_future_local(async move { then(work.await) });
        }
    }
}

/// What the server goes on telling of, for as long as it's held.
pub(super) type Feed<T> = LocalBoxStream<'static, T>;

impl Server {
    /// [services], in this process, whose work runs on [runtime].
    pub fn new(services: Arc<Services>, runtime: Handle, settings: &Settings) -> Server {
        Server { backend: Here(services), runtime, settings: Arc::new(settings.clone()) }
    }

    /// The one at [url], trusted by the CA certificate [ca], a PEM file's text: whether or not it can be reached now.
    pub fn connect(url: &str, ca: &[u8], runtime: Handle, settings: Arc<Settings>) -> Result<Connection, String> {
        let remote = Remote::new(Client::new(url, ca)?, runtime.clone());
        Ok(Server { backend: There(remote), runtime, settings }.into())
    }

    /// The one [ssh] is to, started if it isn't running, through a tunnel kept up till it's closed.
    async fn over_ssh(ssh: Ssh, runtime: Handle, settings: Arc<Settings>) -> Result<Connection, String> {
        let (link, client) = Link::open(&settings.ssh_bin, ssh).await?;
        let remote = Remote::new(client, runtime.clone());
        let tunnel = Tunnel::keep(link, remote.connection(), &runtime);
        Ok(Connection { server: Server { backend: There(remote), runtime, settings }, tunnel: Some(tunnel) })
    }

    /// The one at [address], once what goes on there is known.
    pub async fn reach(address: Address, runtime: Handle, settings: Arc<Settings>) -> Result<Connection, String> {
        let (connection, place) = match address {
            Address::Url { url, ca } => {
                let answer = timeout(GREETING, Client::new(&url, &ca)?.get::<Value>("status")).await.map_err(|_| format!("{url} doesn't answer"))?;
                answer.map_err(|why| format!("Can't reach {url}: {why}"))?;
                (Server::connect(&url, &ca, runtime, settings)?, url)
            }
            Address::Ssh(ssh) => {
                let place = ssh.dest.clone();
                (Server::over_ssh(ssh, runtime, settings).await?, place)
            }
        };
        if let There(remote) = &connection.server.backend {
            timeout(GREETING, remote.connected()).await.map_err(|_| format!("Saambha on {place} doesn't say what goes on there"))?;
        }
        Ok(connection)
    }

    /// Its services, if they're in this process.
    pub(super) fn here(&self) -> Option<&Arc<Services>> {
        match &self.backend {
            Here(services) => Some(services),
            There(_) => None,
        }
    }

    pub(super) fn activity(&self) -> Activity {
        match &self.backend {
            Here(services) => services.status.activity(),
            There(remote) => remote.activity(),
        }
    }

    /// Told of every change from now on.
    pub(super) fn subscribe(&self) -> watch::Receiver<Activity> {
        match &self.backend {
            Here(services) => services.status.subscribe(),
            There(remote) => remote.subscribe(),
        }
    }

    /// The log's text, from its latest on, as it's written.
    pub(super) fn follow_log(&self) -> Feed<String> {
        match &self.backend {
            Here(services) => unfold((services.clone(), None), |(services, mut offset)| async move {
                loop {
                    if offset.is_some() { glib::timeout_future(LOG_POLL).await; }
                    let (text, end) = services.log.read(offset);
                    offset = Some(end);
                    if !text.is_empty() { return Some((text, (services, offset))); }
                }
            }).boxed_local(),
            There(remote) => remote.follow_log(),
        }
    }

    /// Stops what runs in [conversation] (None: none is open, so the user's commands), and any speech.
    pub fn stop(&self, conversation: Option<&str>) {
        match (&self.backend, conversation) {
            (Here(services), Some(conversation)) => services.stop_in(conversation),
            (Here(services), None) => services.stop_commands(),
            (There(remote), conversation) => remote.stop(conversation),
        }
    }

    /// Stops what runs in [conversation], what waits there too, and any speech.
    pub(super) fn stop_all_in(&self, conversation: &str) {
        match &self.backend {
            Here(services) => {
                services.runs.stop_all_in(conversation);
                services.speaker.stop();
            }
            There(remote) => remote.stop_all_in(conversation),
        }
    }

    pub(super) fn stop_speech(&self) {
        match &self.backend {
            Here(services) => services.speaker.stop(),
            There(remote) => remote.stop_speech(),
        }
    }

    pub(super) fn pause_speech(&self, paused: bool) {
        match &self.backend {
            Here(services) => services.speaker.pause(paused),
            There(remote) => remote.pause_speech(paused),
        }
    }

    pub(super) fn stop_watch(&self, id: u64) {
        match &self.backend {
            Here(services) => {
                services.stop_watch(id);
            }
            There(remote) => remote.stop_watch(id),
        }
    }

    /// Runs [text], from [source] (typed or Saambha's own), as a command in [conversation], the one the
    /// chat shows (None: a new one), [beside] the artifact open, if one is; the reply shows in the history (it
    /// isn't spoken). Whether its harness ran it.
    pub async fn send_command(&self, beside: Option<Viewed>, conversation: Option<&str>, text: &str, source: Source) -> bool {
        match &self.backend {
            Here(services) => {
                let (services, conversation, text) = (services.clone(), conversation.map(str::to_string), text.to_string());
                self.runtime.spawn(async move { services.run_beside(beside, conversation.as_deref(), &text, source).await.error.is_none() }).await.unwrap_or(false)
            }
            There(remote) => remote.send_command(beside, conversation, text).await,
        }
    }

    /// Gives the waiting message [id] to the run going on in its conversation, if it can be given one.
    pub(super) fn steer(&self, id: u64) {
        match &self.backend {
            Here(services) => {
                let _ = services.runs.steer(id); // offered only where it can be; one run meanwhile shows as it is
            }
            There(remote) => remote.steer(id),
        }
    }

    /// Takes the message [id] out of the line, unless it no longer waits: what was said.
    pub(super) async fn take_out(&self, id: u64) -> Option<String> {
        match &self.backend {
            Here(services) => services.runs.take_out(id),
            There(remote) => remote.take_out(id).await,
        }
    }

    /// What the panel shows, gathered on the server's runtime so the main loop goes on drawing: the
    /// conversations' summaries, and only the open one's [read] span, if it's the one read, else its
    /// latest page. [viewing] is a task opened before it has a conversation, and
    /// [artifact] the artifact open, the conversation beside which is then the open one.
    pub async fn view(&self, viewing: Option<String>, read: Option<Span>, artifact: Option<Opening>) -> View {
        match &self.backend {
            Here(services) => {
                let services = services.clone();
                self.runtime.spawn_blocking(move || view(&services, viewing, read, artifact)).await.expect("gathering what the panel shows")
            }
            There(remote) => remote.view(viewing, read, artifact).await,
        }
    }

    /// The exchanges of [session] before the exchange [before], a page of them, read on the server's runtime.
    pub fn older(&self, session: &str, before: i64) -> tokio::task::JoinHandle<Page> {
        match &self.backend {
            Here(services) => {
                let (services, session) = (services.clone(), session.to_string());
                self.runtime.spawn_blocking(move || services.history.page(&session, Some(before), HISTORY_PAGE))
            }
            There(remote) => remote.page(session, format!("before={before}")),
        }
    }

    /// The exchanges of [session] after the exchange [after], a page of them, read on the server's runtime.
    pub fn newer(&self, session: &str, after: i64) -> tokio::task::JoinHandle<Page> {
        match &self.backend {
            Here(services) => {
                let (services, session) = (services.clone(), session.to_string());
                self.runtime.spawn_blocking(move || services.history.forwards(&session, after + 1, None, HISTORY_PAGE))
            }
            There(remote) => remote.page(session, format!("after={after}")),
        }
    }

    /// The conversation open.
    pub(super) fn shown(&self) -> Option<String> {
        match &self.backend {
            Here(services) => services.open.shown(),
            There(remote) => remote.shown(),
        }
    }

    pub fn resume(&self, conversation: &str) {
        match &self.backend {
            Here(services) => services.resume(conversation),
            There(remote) => remote.resume(conversation),
        }
    }

    pub(super) fn new_conversation(&self) {
        match &self.backend {
            Here(services) => services.new_conversation(),
            There(remote) => remote.new_conversation(),
        }
    }

    /// Opens a copy of [conversation], to carry on in apart from it.
    pub async fn branch(&self, conversation: &str) -> bool {
        match &self.backend {
            Here(services) => {
                let (services, conversation) = (services.clone(), conversation.to_string());
                self.runtime.spawn(async move { services.branch_off(&conversation).await.is_some() }).await.unwrap_or(false)
            }
            There(remote) => remote.branch(conversation, None).await,
        }
    }

    /// Opens a new conversation with what [conversation] holds before the exchange [before].
    pub async fn branch_before(&self, conversation: &str, before: i64) {
        match &self.backend {
            Here(services) => {
                let (services, conversation) = (services.clone(), conversation.to_string());
                let _ = self.runtime.spawn(async move { services.branch_before(&conversation, before).await }).await;
            }
            There(remote) => {
                remote.branch(conversation, Some(before)).await;
            }
        }
    }

    /// Compacts [conversation], in the background.
    pub fn compact(&self, conversation: String) {
        match &self.backend {
            Here(services) => {
                let services = services.clone();
                self.runtime.spawn(async move { services.compact(&conversation).await });
            }
            There(remote) => remote.compact(conversation),
        }
    }

    pub(super) fn delete_conversation(&self, conversation: &str) {
        match &self.backend {
            Here(services) => if let Err(why) = services.delete_conversation(conversation) {
                log::warn!("{conversation} isn't deleted: {why:?}");
            },
            There(remote) => remote.delete_conversation(conversation),
        }
    }

    /// The reply [exchange], the same for as long as anything holds it, however often it's drawn.
    pub(super) fn reply(&self, exchange: i64) -> Arc<Reply> {
        match &self.backend {
            Here(services) => services.replies.get(exchange),
            There(remote) => remote.replies.get(exchange),
        }
    }

    /// Ticks the check (or card with one) at [path] in the reply [exchange] in [session] [done], in the history: the
    /// reply's details now.
    pub(super) async fn set_done(&self, session: &str, exchange: i64, path: &[usize], done: bool) -> Option<String> {
        match &self.backend {
            Here(services) => services.set_done(session, exchange, path, done),
            There(remote) => remote.set_done(session, exchange, path, done).await,
        }
    }

    /// Answers the choices at [path] in the reply [exchange] in [session] with [chosen], in the history: the reply's
    /// details now, and the answer to send as the user's command.
    pub(super) async fn choose(&self, session: &str, exchange: i64, path: &[usize], chosen: &[String]) -> Option<(String, String)> {
        match &self.backend {
            Here(services) => services.choose(session, exchange, path, chosen),
            There(remote) => remote.choose(session, exchange, path, chosen).await,
        }
    }

    /// Keeps what's unsaved of the reply [exchange] in [session] in the history, once any such write under way
    /// is done: the reply's details as last kept, by this or any later write.
    pub async fn keep(&self, session: &str, exchange: i64) -> Option<String> {
        let services = match &self.backend {
            Here(services) => services.clone(),
            There(remote) => return remote.keep(session, exchange).await,
        };
        let reply = services.replies.get(exchange);
        let _one = reply.keeping.lock().await;
        if reply.has_unsaved() {
            let session = session.to_string();
            self.runtime.spawn_blocking(move || services.keep_unsaved(&session, exchange)).await.expect("keeping a reply");
        }
        reply.details()
    }

    /// What the file at [path], a live ref's, holds each time it changes, if it has since [modified] too. Changes while
    /// it's being read are read once, after.
    pub(super) fn follow_ref(&self, path: &str, modified: u64) -> Feed<Result<Slot, String>> {
        let services = match &self.backend {
            Here(services) => services.clone(),
            There(remote) => return remote.follow_ref(path, modified),
        };
        // Told of a file renamed onto it too, as it's its folder that's watched.
        let monitor = match gio::File::for_path(path).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
            Ok(monitor) => monitor,
            Err(e) => {
                log::warn!("Can't follow {path}: {e}");
                return futures_util::stream::empty().boxed_local();
            }
        };
        monitor.set_rate_limit(RATE_LIMIT);
        let changed = Arc::new(Notify::new());
        monitor.connect_changed(glib::clone!(#[strong] changed, move |_, _, _, _| changed.notify_one()));
        if refs::modified(path).is_some_and(|now| now != modified) {
            changed.notify_one(); // while it wasn't drawn
        }
        unfold((services, self.runtime.clone(), path.to_string(), changed, monitor), |followed| async move {
            let (services, runtime, path, changed, _) = &followed;
            changed.notified().await;
            let (services, path) = (services.clone(), path.clone());
            let read = runtime.spawn_blocking(move || services.read_ref(&path)).await.expect("reading a ref's file");
            Some((read, followed))
        }).boxed_local()
    }

    /// Runs the task [name] now, off its schedule.
    pub fn run_task_now(&self, name: &str) {
        match &self.backend {
            Here(services) => {
                let _in = self.runtime.enter(); // where it runs
                if let Err(e) = services.run_task_now(name) {
                    log::error!("Can't run the task {name}: {e}");
                }
            }
            There(remote) => remote.run_task(name),
        }
    }

    /// Turns the task [name]'s schedule on or off.
    pub fn set_task_on(&self, name: &str, on: bool) {
        match &self.backend {
            Here(services) => if let Err(e) = services.update_task(name, Patch { on: Some(on), ..Patch::default() }) {
                log::error!("Can't turn the task {name} {}: {e}", if on { "on" } else { "off" });
            },
            There(remote) => remote.set_task_on(name, on),
        }
    }

    /// Runs the action [name] with what it's [given], in the background, whether or not what it prints, or why it
    /// failed, is awaited.
    pub fn act(&self, name: &str, given: Value) -> impl Future<Output = Result<String, String>> + use<> {
        let run = match &self.backend {
            Here(services) => services.actions().dispatch(name, given).map(|run| self.runtime.spawn(run)).ok_or_else(|| {
                log::warn!("No skill has the action {name:?} any more");
                format!("no skill has the action {name}")
            }),
            There(remote) => Ok(remote.act(name, given)),
        };
        async move { run?.await.map_err(|e| e.to_string())? }
    }

    /// The skills' data providers, as they are now.
    pub(super) fn providers(&self) -> ProviderRegistry {
        match &self.backend {
            Here(services) => services.providers(),
            There(remote) => remote.providers(),
        }
    }

    /// Runs [providing] on the server's runtime, till it ends or what's returned is dropped.
    pub fn provide(&self, providing: Providing) -> Local<Result<(), String>> {
        let mut run = JoinSet::new();
        run.spawn_on(providing, &self.runtime);
        Box::pin(async move { run.join_next().await.expect("the one spawned").map_err(|e| e.to_string())? })
    }

    /// The conversation to open beside the artifact [slug], if there's one by that name.
    pub(super) async fn chat_of_artifact(&self, slug: &str) -> Option<String> {
        match &self.backend {
            Here(services) => Some(services.chats_of_artifact(slug).selected),
            There(remote) => remote.selected_chat(slug).await,
        }
    }

    /// The conversation selected for the artifact [slug], if it has any.
    pub(super) async fn selected_chat(&self, slug: &str) -> Option<String> {
        match &self.backend {
            Here(services) => services.artifact_chats.all().remove(slug).map(|chats| chats.selected),
            There(remote) => remote.selected_chat(slug).await,
        }
    }

    pub(super) fn select_chat(&self, slug: &str, conversation: &str) {
        match &self.backend {
            Here(services) => services.artifact_chats.select(slug, conversation),
            There(remote) => remote.select_chat(slug, conversation),
        }
    }

    /// Selects a new conversation for the artifact [slug], unless [shown], the one its chat shows, is still empty: the
    /// one to show.
    pub(super) async fn new_chat(&self, slug: &str, shown: &str) -> String {
        match &self.backend {
            Here(services) => services.new_artifact_conversation(slug, shown),
            There(remote) => remote.add_chat(slug, None).await.unwrap_or_else(|| shown.into()),
        }
    }

    /// Moves [conversation], one of the user's own, to the artifact [slug]: whether there is such an artifact.
    pub(super) async fn move_to_artifact(&self, conversation: &str, slug: &str) -> bool {
        match &self.backend {
            Here(services) => services.move_to_artifact(conversation, slug),
            There(remote) => remote.add_chat(slug, Some(conversation)).await.is_some(),
        }
    }

    pub(super) fn restore_artifact(&self, slug: &str, version: i64) {
        match &self.backend {
            Here(services) => if let Err(why) = services.restore_artifact(slug, version) {
                log::error!("{why}");
            },
            There(remote) => remote.restore_artifact(slug, version),
        }
    }

    /// Deletes the artifact [slug], unless it's been saved since [version].
    pub(super) fn delete_artifact(&self, slug: &str, version: i64) {
        match &self.backend {
            Here(services) => if let Err(why) = services.delete_artifact(slug, Some(version)) {
                log::error!("{why}");
            },
            There(remote) => remote.delete_artifact(slug, version),
        }
    }

    /// Every harness.
    pub(super) fn harnesses(&self) -> Vec<Harness> {
        let harnesses = match &self.backend {
            Here(services) => &services.harnesses,
            There(remote) => return remote.harnesses(),
        };
        let offered = harnesses.names();
        harnesses.all().into_iter().map(|name| Harness {
            name: name.into(), installed: readiness::installed(&self.settings, name), offered: offered.contains(&name), default_model: harnesses.default_model(name),
            efforts: harnesses.get(name).expect("one of the harnesses").efforts.iter().map(|effort| effort.to_string()).collect(), ready: None, unready: None,
        }).collect()
    }

    /// What [conversation] runs with, or the one the next message starts (None).
    pub(super) fn picks(&self, conversation: Option<&str>) -> Picks {
        match &self.backend {
            Here(services) => services.harnesses.picks(conversation),
            There(remote) => remote.picks(conversation),
        }
    }

    /// The models the harness of [conversation] (None: the new one about to start) can be switched to: none if
    /// it can't.
    pub async fn models(&self, conversation: Option<String>) -> Vec<String> {
        match &self.backend {
            Here(services) => {
                let services = services.clone();
                self.runtime.spawn(async move { services.harnesses.models(conversation.as_deref()).await }).await.unwrap_or_default()
            }
            There(remote) => remote.models(conversation).await,
        }
    }

    /// Every model the harness [name] reports (none if it can't list them).
    pub async fn all_models(&self, name: &str) -> Vec<String> {
        match &self.backend {
            Here(services) => {
                let (services, name) = (services.clone(), name.to_string());
                self.runtime.spawn(async move {
                    let harnesses = &services.harnesses;
                    harnesses.models_of(harnesses.get(&name).expect("one of the harnesses")).await
                }).await.unwrap_or_default()
            }
            There(remote) => remote.all_models(name).await,
        }
    }

    pub(super) fn switch_harness(&self, name: &str, conversation: Option<&str>) {
        match &self.backend {
            Here(services) => services.harnesses.switch_harness(name, conversation),
            There(remote) => remote.switch_harness(name, conversation),
        }
    }

    /// Switches [conversation]'s (None: the new one's) harness to [model].
    pub async fn switch_model(&self, model: &str, conversation: Option<String>) {
        match &self.backend {
            Here(services) => {
                let (services, model) = (services.clone(), model.to_string());
                let _ = self.runtime.spawn(async move { services.harnesses.switch_model(&model, conversation.as_deref()).await }).await;
            }
            There(remote) => remote.switch_model(model, conversation.as_deref()),
        }
    }

    pub(super) fn switch_effort(&self, effort: &str, conversation: Option<&str>) {
        match &self.backend {
            Here(services) => services.harnesses.switch_effort(effort, conversation),
            There(remote) => remote.switch_effort(effort, conversation),
        }
    }

    /// What [pair] starts with.
    pub(super) fn starting(&self, pair: Pair) -> Picks {
        match &self.backend {
            Here(services) => services.harnesses.starting(pair),
            There(remote) => remote.starting(pair),
        }
    }

    /// The model that has [role], if one does.
    pub(super) fn holder(&self, role: Role) -> Option<Pair> {
        match &self.backend {
            Here(services) => services.harnesses.holder(role),
            There(remote) => remote.holder(role),
        }
    }

    /// Gives [pair] the role [role], taking it from the one that has it.
    pub(super) fn assign(&self, role: Role, pair: &Pair) {
        match &self.backend {
            Here(services) => services.harnesses.assign(role, pair),
            There(remote) => remote.assign(role, Some(pair)),
        }
    }

    /// Leaves [role] to its fallback. New conversations always have a default, till another is assigned.
    pub(super) fn unassign(&self, role: Role) {
        match &self.backend {
            Here(services) => services.harnesses.unassign(role),
            There(remote) => if role != Role::NewChats { remote.assign(role, None) },
        }
    }

    pub(super) fn properties(&self, pair: &Pair) -> Properties {
        match &self.backend {
            Here(services) => services.harnesses.properties(pair),
            There(remote) => remote.properties(pair),
        }
    }

    /// Changes what's set for [pair].
    pub(super) fn update_properties(&self, pair: &Pair, update: impl FnOnce(&mut Properties)) {
        match &self.backend {
            Here(services) => services.harnesses.update_properties(pair, update),
            There(remote) => remote.update_properties(pair, update),
        }
    }

    /// The share of its context past which conversations running [pair] are compacted.
    pub(super) fn auto_compact(&self, pair: &Pair) -> f64 {
        match &self.backend {
            Here(services) => services.auto_compact.get(pair),
            There(remote) => remote.auto_compact(pair),
        }
    }

    pub(super) fn set_auto_compact(&self, pair: &Pair, share: f64) {
        match &self.backend {
            Here(services) => services.auto_compact.set(pair, share),
            There(remote) => remote.set_auto_compact(pair, share),
        }
    }

    /// What [harness] lacks to run a command, if it isn't installed or signed in.
    pub async fn unready(&self, harness: &str) -> Option<String> {
        if let There(remote) = &self.backend {
            return remote.unready(harness).await;
        }
        let (settings, name) = (self.settings.clone(), harness.to_string());
        self.runtime.spawn(async move { readiness::unready(&settings, &name).await }).await.ok()?
    }

    /// Signs in to [harness], in the browser, for a server in this process.
    pub(super) async fn sign_in(&self, harness: &str) -> Result<(), String> {
        let (settings, name) = (self.settings.clone(), harness.to_string());
        self.runtime.spawn(async move { readiness::sign_in(&settings, &name).await }).await.map_err(|e| e.to_string())?
    }

    /// Whether [harness] is signed in, if that can be told.
    pub(super) async fn signed_in(&self, harness: &str) -> Option<bool> {
        if let There(remote) = &self.backend {
            return remote.signed_in(harness).await;
        }
        let (settings, name) = (self.settings.clone(), harness.to_string());
        self.runtime.spawn(async move { readiness::signed_in(&settings, &name).await }).await.ok()?
    }

    /// The agents tasks can be handed to, each with the model it runs, as their AGENT.md files say now.
    pub async fn agents(&self) -> Result<Vec<(Agent, String)>, String> {
        let services = match &self.backend {
            Here(services) => services.clone(),
            There(remote) => return remote.agents().await,
        };
        self.runtime.spawn_blocking(move || {
            let team = &services.team;
            team.agents().map(|agents| agents.into_iter().map(|agent| {
                let model = team.model(&agent);
                (agent, model)
            }).collect())
        }).await.map_err(|e| e.to_string())?
    }

    pub(super) fn voice(&self) -> Voice {
        match &self.backend {
            Here(services) => services.preferences.voice(),
            There(remote) => remote.voice(),
        }
    }

    pub(super) fn update_voice(&self, update: impl FnOnce(&mut Voice)) {
        match &self.backend {
            Here(services) => services.preferences.update_voice(update),
            There(remote) => remote.update_voice(update),
        }
    }

    /// The advanced settings changed, each with its value.
    pub(super) fn advanced(&self) -> Result<Map<String, Value>, String> {
        match &self.backend {
            Here(_) => preferences::advanced(&self.settings.preferences_file),
            There(remote) => Ok(remote.advanced()),
        }
    }

    /// Keeps [value], as preferences::advanced_value makes it, for the advanced setting [key], from the server's next start.
    pub(super) fn set_advanced(&self, key: &str, value: Value) -> Result<(), String> {
        match &self.backend {
            Here(services) => services.preferences.set_advanced(key, value).map_err(|e| e.to_string()),
            There(remote) => {
                remote.set_advanced(key, value);
                Ok(())
            }
        }
    }

    /// The value the server runs with of the setting [name].
    pub(super) fn setting(&self, name: &str) -> Value {
        match &self.backend {
            Here(_) => self.settings.json()[name].take(),
            There(remote) => remote.setting(name),
        }
    }
}

/// As Server::view, of [services].
fn view(services: &Services, viewing: Option<String>, read: Option<Span>, artifact: Option<Opening>) -> View {
    let chats = &services.artifact_chats;
    // Deleted and saved again since, it's another.
    let artifact = artifact.filter(|artifact| chats.has(&artifact.slug, &artifact.conversation)).and_then(|opening| {
        let latest = services.artifacts.get(&opening.slug)?;
        let older = opening.version.filter(|version| *version != latest.version).and_then(|version| services.artifacts.revision(&opening.slug, version));
        Some((ArtifactPage::of(latest, older)?, opening.conversation))
    });
    let (artifact, beside) = artifact.unzip();
    let current = beside.or_else(|| services.open.shown());
    let context = current.as_deref().and_then(|current| services.context(current));
    let worker = current.as_deref().and_then(|current| services.team.worker(current));
    let history = &services.history;
    let page = current.as_deref().map(|current| match read.filter(|read| read.session == current) {
        // what was read, and any exchanges since if it reached the latest
        Some(read) => history.forwards(current, read.from, read.to, (HISTORY_KEPT_PAGES + 1) * HISTORY_PAGE),
        None => history.page(current, None, HISTORY_PAGE),
    }).filter(|page| !page.entries.is_empty());
    let overview = services.overview();
    let view = gather(&overview, page, current, viewing.as_deref(), context, worker);
    let beside = artifact.as_ref().map(|page| overview.side_chats(&services.chats_of_artifact(&page.slug))).unwrap_or_default();
    View { artifacts: services.artifacts.list(), artifact, chats: beside, ..view }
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
