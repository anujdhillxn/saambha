//! Services made of fakes, for tests: what each fake was asked, and the knobs that steer it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::BoxFuture;
use crate::agent::harnesses::{Agent, Harnesses, Models};
use crate::agent::model::ollama::Ollama;
use crate::agent::preferences::Preferences;
use crate::agent::steering::Steering;
use crate::agent::reply::Reply;
use crate::agent::{Answer, Assistant, Context, Event, EventHandler, Options};
use crate::history::ChatHistory;
use crate::logs::LogFile;
use crate::open_conversation::OpenConversation;
use crate::services::shell::Shell;
use crate::services::{How, Services, Source};
use crate::status::{Status, Step};
use crate::voice_input::whisper::Transcriber;
use crate::voice_output::narrator::Speaker;

#[derive(Default)]
pub struct FakeAssistant {
    pub asked: Mutex<Vec<String>>,
    /// The conversation each command ran in.
    pub ran_in: Mutex<Vec<String>>,
    /// Whether it knows only the conversations it ran, rather than any.
    strict: bool,
    /// Else {"say": "You said: ..."}.
    pub reply: Mutex<Option<String>>,
    pub deltas: Mutex<Vec<String>>,
    /// What the dot showed while it worked.
    pub tasks: Mutex<Vec<Option<String>>>,
    /// The steps the panel showed after each thing it did.
    pub steps: Mutex<Vec<Vec<Step>>>,
    pub status: Mutex<Option<Arc<Status>>>,
    /// How full its conversation is, if it says.
    pub context: Mutex<Option<Context>>,
    /// Times it was asked to compact, each emptying its context to a tenth.
    pub compacted: AtomicUsize,
    /// While set, each run waits for [hold] before it answers.
    pub holding: AtomicBool,
    /// Whether it never takes what it's steered with, as when it's at its reply already.
    pub busy_replying: AtomicBool,
    pub unsteerable: AtomicBool,
    pub fail_branch: AtomicBool,
    /// Each session copied: from, to, and the point it was cut at.
    pub branched: Mutex<Vec<(String, String, Option<String>)>>,
    pub hold: tokio::sync::Notify,
    /// The options each command ran with.
    pub options: Mutex<Vec<Options>>,
    /// The options it can't run with.
    pub unsupported: Mutex<Vec<&'static str>>,
    /// Commands it was asked that were dropped before they were answered.
    pub dropped: AtomicUsize,
    /// When set, ask_with returns Answer::Error with this reason.
    pub error: Mutex<Option<String>>,
}

/// Counts a command dropped before it's answered.
struct Dropped<'a>(&'a AtomicUsize);

impl Drop for Dropped<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl Assistant for FakeAssistant {
    fn ask_with<'a>(&'a self, conversation: &'a str, text: &'a str, options: &'a Options, steering: &'a Steering, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(async move {
            self.options.lock().unwrap().push(options.clone());
            let shown = || self.status.lock().unwrap().as_ref().map(|s| s.activity().work_in(conversation).map(|work| work.task.clone()));
            self.tasks.lock().unwrap().extend(shown());
            self.asked.lock().unwrap().push(text.into());
            self.ran_in.lock().unwrap().push(conversation.into());
            for (i, text) in self.deltas.lock().unwrap().drain(..).enumerate() {
                on_event(Event::Delta { start: i == 0, text });
            }
            if self.holding.load(Ordering::SeqCst) {
                let dropped = Dropped(&self.dropped);
                self.hold.notified().await;
                std::mem::forget(dropped);
            }
            let taken = if self.busy_replying.load(Ordering::SeqCst) { 0 } else { std::iter::from_fn(|| steering.take()).count() };
            let text = steering.with_taken(text, steering.taken() - taken);
            let steps = || self.status.lock().unwrap().as_ref().map(|s| s.activity().work_in(conversation).map(|work| work.steps.clone()).unwrap_or_default());
            on_event(Event::ToolUse("skill spotify".into()));
            self.tasks.lock().unwrap().extend(shown());
            self.steps.lock().unwrap().extend(steps());
            on_event(Event::Text(format!("You said: {text}")));
            self.steps.lock().unwrap().extend(steps());
            if let Some(why) = self.error.lock().unwrap().clone() {
                return Answer::Error(why);
            }
            on_event(Event::Point(format!("point-{}", self.asked.lock().unwrap().len())));
            Answer::Agent(self.reply.lock().unwrap().clone().unwrap_or(json!({"say": format!("You said: {text}")}).to_string()))
        })
    }

    fn steerable(&self) -> bool {
        !self.unsteerable.load(Ordering::SeqCst)
    }

    fn check(&self, options: &Options) -> Result<(), String> {
        let unsupported = self.unsupported.lock().unwrap();
        options.only(&["system_prompt", "raw", "history", "max_turns", "tools", "mcp_servers"].into_iter().filter(|o| !unsupported.contains(o)).collect::<Vec<_>>())
    }

    fn knows(&self, conversation: &str) -> bool {
        !self.strict || self.ran_in.lock().unwrap().iter().any(|ran| ran == conversation)
            || self.branched.lock().unwrap().iter().any(|(_, to, _)| to == conversation)
    }

    fn branch<'a>(&'a self, from: &'a str, to: &'a str, at: Option<&'a str>) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if self.fail_branch.load(Ordering::SeqCst) {
                return Err("copy failed".into());
            }
            self.branched.lock().unwrap().push((from.into(), to.into(), at.map(String::from)));
            Ok(())
        })
    }

    fn compact<'a>(&'a self, _conversation: &'a str) -> BoxFuture<'a, Result<(), String>> {
        self.compacted.fetch_add(1, Ordering::SeqCst);
        if let Some(context) = self.context.lock().unwrap().as_mut() {
            context.used /= 10;
        }
        Box::pin(async { Ok(()) })
    }

    fn context(&self, _conversation: &str) -> Option<Context> {
        *self.context.lock().unwrap()
    }

    fn busy(&self) -> bool {
        false
    }
}

/// Ollama with two models; records what's unloaded.
#[derive(Default)]
pub struct FakeOllama {
    pub unloaded: Mutex<Vec<String>>,
}

impl Ollama for FakeOllama {
    fn installed_models(&self) -> BoxFuture<'_, Result<Vec<String>, String>> {
        Box::pin(async { Ok(vec!["gemma4:e4b".into(), "gemma4:12b".into()]) })
    }

    fn loaded_models(&self) -> BoxFuture<'_, Result<Vec<String>, String>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn load<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn unload<'a>(&'a self, model: &'a str) -> BoxFuture<'a, Result<(), String>> {
        self.unloaded.lock().unwrap().push(model.into());
        Box::pin(async { Ok(()) })
    }

    fn context_length<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Option<usize>> {
        Box::pin(async { None })
    }
}

#[derive(Default)]
pub struct FakeSpeaker {
    pub spoken: Mutex<Vec<String>>,
    pub stops: AtomicUsize,
    pub paused: Mutex<Vec<bool>>,
}

impl Speaker for FakeSpeaker {
    fn speak(&self, text: &str) {
        self.spoken.lock().unwrap().push(text.into());
    }

    fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
    }

    fn pause(&self, paused: bool) {
        self.paused.lock().unwrap().push(paused);
    }
}

pub struct FakeTranscriber {
    pub result: Arc<Mutex<Result<String, String>>>,
    pub uploads: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Transcriber for FakeTranscriber {
    fn transcribe<'a>(&'a self, audio: &'a Path) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            self.uploads.lock().unwrap().push(std::fs::read(audio).unwrap());
            self.result.lock().unwrap().clone()
        })
    }
}

/// Runs nothing.
#[derive(Default)]
pub struct FakeShell {
    /// Each command it was given, and where to run it.
    pub ran: Mutex<Vec<(String, Option<String>)>>,
    /// The command that fails, at once.
    pub failing: Mutex<Option<&'static str>>,
    /// While set, every other command waits for [hold] before it ends.
    pub holding: AtomicBool,
    pub hold: tokio::sync::Notify,
}

impl Shell for Arc<FakeShell> {
    fn run<'a>(&'a self, command: &'a str, cwd: Option<&'a str>) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let held = self.hold.notified();
            self.ran.lock().unwrap().push((command.into(), cwd.map(String::from)));
            if *self.failing.lock().unwrap() == Some(command) {
                return Err("exit status: 3".into());
            }
            if self.holding.load(Ordering::SeqCst) {
                held.await;
            }
            Ok(())
        })
    }
}

pub struct World {
    pub services: Arc<Services>,
    /// The builtin harness's, in use at first.
    pub assistant: Arc<FakeAssistant>,
    /// The claude harness's: it knows only its own conversations.
    pub claude: Arc<FakeAssistant>,
    /// Every agent's; their repo is <dir>/saambha, once a test makes it (agents::team::tests::repo).
    pub agent: Arc<FakeAssistant>,
    pub speaker: Arc<FakeSpeaker>,
    pub shell: Arc<FakeShell>,
    pub transcript: Arc<Mutex<Result<String, String>>>,
    pub uploads: Arc<Mutex<Vec<Vec<u8>>>>,
    pub now: Arc<AtomicU64>,
    pub ollama: Arc<FakeOllama>,
    /// The flags Saambha was restarted with.
    pub restarts: Arc<Mutex<Vec<Vec<String>>>>,
    /// What titles conversations.
    pub titles: Arc<crate::titles::tests::FakeChat>,
    pub dir: tempfile::TempDir,
}

pub fn world() -> World {
    world_in(tempfile::tempdir().unwrap())
}

pub fn world_in(dir: tempfile::TempDir) -> World {
    let now = Arc::new(AtomicU64::new(1_000_000));
    let clock = { let now = now.clone(); move || now.load(Ordering::SeqCst) as f64 };
    let (assistant, speaker) = (Arc::new(FakeAssistant::default()), Arc::new(FakeSpeaker::default()));
    let claude = Arc::new(FakeAssistant { strict: true, ..FakeAssistant::default() });
    let agent = Arc::new(FakeAssistant::default());
    let team = crate::agents::team::Team::new(vec![dir.path().join("saambha")], dir.path().join("agents"), {
        let agent = agent.clone();
        Box::new(move |_, _, _, _| Ok(agent.clone() as Arc<dyn crate::agent::Assistant>))
    }, std::collections::HashMap::from([("claude".into(), "sonnet".into())]));
    let (transcript, uploads) = (Arc::new(Mutex::new(Ok("what time is it".to_string()))), Arc::default());
    let status = Arc::new(Status::new());
    *assistant.status.lock().unwrap() = Some(status.clone());
    *agent.status.lock().unwrap() = Some(status.clone());
    let runs = crate::runs::Runs::new(status.clone());
    let watches = crate::watches::Watches::new(status.clone());
    let conversations = AtomicUsize::new(0);
    let ollama = Arc::new(FakeOllama::default());
    let restarts: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
    let restarted_with = restarts.clone();
    let titles = Arc::new(crate::titles::tests::FakeChat::default());
    let preferences = Arc::new(Preferences::new(dir.path().join("preferences.json")));
    let auto_compact = Arc::new(crate::agent::preferences::AutoCompact::new(preferences.clone(), 0.75));
    let harnesses = Harnesses::new(vec![
            Agent { name: "builtin", assistant: assistant.clone(), model: "gemma4:e4b".into(),
                    models: Models::Local(ollama.clone()), efforts: &["off", "low"], binary: None },
            Agent { name: "claude", assistant: claude.clone(), model: "haiku".into(),
                    models: Models::Listed(vec!["haiku".into()]), efforts: &["low"], binary: None },
        ], "builtin", "off", preferences.clone()).unwrap();
    let shell = Arc::new(FakeShell::default());
    let titler = Arc::new(crate::titles::Titler { chat: titles.clone() });
    let db = crate::database::tests::database(dir.path());
    let settings = crate::settings::Settings::new(dir.path(), dir.path(), |key| match key {
        "SAAMBHA_CLAUDE_BIN" => Some(crate::agent::tests::fake("setup-cli")),
        "SAAMBHA_CODEX_BIN" | "SAAMBHA_AGY_BIN" => Some("/no/such/harness".into()),
        _ => None,
    }).unwrap();
    let services = Arc::new(Services {
        settings: Arc::new(settings),
        team,
        subtasks: crate::subtasks::Subtasks::new(dir.path().join("subtasks.json")),
        skills_dir: crate::agent::SkillsDirs::new(dir.path().join("builtin-skills"), vec![dir.path().join("skills")]),
        refs_dir: dir.path().join("refs"),
        on_done_timeout: std::time::Duration::from_secs(5),
        reply_tries: 2,
        auto_compact,
        preferences,
        harnesses,
        speaker: speaker.clone(),
        status,
        open: OpenConversation::new(dir.path().join("conversation"), 3600.0, clock.clone()),
        new_conversation_id: Box::new(move || format!("conv-{}", conversations.fetch_add(1, Ordering::SeqCst) + 1)),
        replies: Default::default(),
        history: ChatHistory::new(db.clone(), clock.clone()),
        artifacts: crate::artifacts::Artifacts::new(db.clone(), 50, clock.clone()),
        artifact_chats: crate::artifact_chats::ArtifactChats::new(dir.path().join("artifact_chats.json")),
        titler,
        log: LogFile::new(dir.path().join("saambha.log"), 1000),
        transcriber: Box::new(FakeTranscriber { result: transcript.clone(), uploads: Arc::clone(&uploads) }),
        tasks: crate::tasks::Tasks::new(db.clone(), {
            let (assistant, claude) = (assistant.clone(), claude.clone());
            Box::new(move |picks| Ok(if picks.harness == "claude" { claude.clone() } else { assistant.clone() } as Arc<dyn crate::agent::Assistant>))
        }, clock.clone()),
        shell: Box::new(shell.clone()),
        runs,
        commands: Default::default(),
        watches,
        restart: Box::new(move |args| restarted_with.lock().unwrap().push(args)),
    });
    World { services, assistant, claude, agent, speaker, shell, transcript, uploads, now, ollama, restarts, titles, dir }
}

impl World {
    /// What the open conversation runs with.
    pub fn shown_picks(&self) -> crate::agent::preferences::Picks {
        self.services.harnesses.picks(self.services.open.shown().as_deref())
    }

    /// Switches the open conversation's harness, as the chat does.
    pub fn switch_harness(&self, name: &str) {
        self.services.harnesses.switch_harness(name, self.services.open.shown().as_deref());
    }
}

/// What POST /commands answers [request], which it accepts to run in the background.
pub async fn start(w: &World, mut request: Value) -> Value {
    use crate::server::api::tests::{call, local};
    request["async"] = json!(true);
    let (status, started) = call(w, axum::http::Method::POST, "/commands", Some(request), local()).await;
    assert_eq!(status, axum::http::StatusCode::ACCEPTED, "{started}");
    started
}

/// Starts [text] as a subtask of [parent], by [agent] if one's given: its conversation.
pub async fn subtask(w: &World, parent: &str, text: &str, agent: Option<&str>) -> String {
    let started = start(w, json!({"parent": parent, "text": text, "agent": agent, "speak": "none"})).await;
    started["conversation"].as_str().unwrap().into()
}

/// Runs [text] as the task [name], in a conversation of its own: the reply.
pub async fn run_task(services: &Arc<Services>, name: &str, text: &str) -> Reply {
    let conversation = (services.new_conversation_id)();
    services.run_task(name, &conversation, text, &How::desktop(Source::Task)).await.reply
}

/// Waits for [done], a while.
pub async fn soon(done: impl Fn() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("it never happened");
}

pub fn picks(harness: &str, model: &str, effort: &str) -> crate::agent::preferences::Picks {
    crate::agent::preferences::Picks { harness: harness.into(), model: model.into(), effort: effort.into() }
}

/// The title each conversation has, once [n] have one.
pub async fn titles(w: &World, n: usize) -> Vec<(String, String)> {
    let titled = || {
        let mut titled: Vec<(String, String)> = w.services.history.summaries().iter()
            .map(|c| (c.session.clone(), crate::titles::shown(&c.title, || w.services.history.first_said(&c.session)))).collect();
        titled.sort();
        titled
    };
    soon(|| w.services.history.summaries().iter().filter(|c| !c.title.is_empty()).count() >= n).await;
    titled()
}

pub fn title_with(w: &World, answer: Result<&str, &str>) {
    *w.titles.answer.lock().unwrap() = Some(answer.map(String::from).map_err(String::from));
}
