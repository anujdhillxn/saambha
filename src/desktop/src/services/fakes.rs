//! Services made of fakes, for tests: what each fake was asked, and the knobs that steer it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::BoxFuture;
use crate::agent::harnesses::{Agent, Harnesses, Models};
use crate::agent::model::ollama::Ollama;
use crate::agent::preferences::Preferences;
use crate::agent::{Answer, Assistant, Context, Event, EventHandler, Options};
use crate::logs::LogFile;
use crate::open_conversation::OpenConversation;
use crate::server::auth::{Ask, DeviceRegistry, Pairing};
use crate::server::mouse::{Mouse, Pacer};
use crate::services::Services;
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
    pub fail_branch: AtomicBool,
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
    fn ask_with<'a>(&'a self, conversation: &'a str, text: &'a str, options: &'a Options, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(async move {
            self.options.lock().unwrap().push(options.clone());
            let shown = || self.status.lock().unwrap().as_ref().map(|s| s.activity().work_in(conversation).map(|work| work.task.clone()));
            self.tasks.lock().unwrap().extend(shown());
            self.asked.lock().unwrap().push(text.into());
            self.ran_in.lock().unwrap().push(conversation.into());
            if self.holding.load(Ordering::SeqCst) {
                let dropped = Dropped(&self.dropped);
                self.hold.notified().await;
                std::mem::forget(dropped);
            }
            let steps = || self.status.lock().unwrap().as_ref().map(|s| s.activity().work_in(conversation).map(|work| work.steps.clone()).unwrap_or_default());
            on_event(Event::ToolUse("skill spotify".into()));
            self.tasks.lock().unwrap().extend(shown());
            self.steps.lock().unwrap().extend(steps());
            on_event(Event::Text(format!("You said: {text}")));
            self.steps.lock().unwrap().extend(steps());
            if let Some(why) = self.error.lock().unwrap().clone() {
                return Answer::Error(why);
            }
            Answer::Agent(self.reply.lock().unwrap().clone().unwrap_or(json!({"say": format!("You said: {text}")}).to_string()))
        })
    }

    fn check(&self, options: &Options) -> Result<(), String> {
        let unsupported = self.unsupported.lock().unwrap();
        options.only(&["system_prompt", "raw", "history", "max_turns", "tools", "mcp_servers"].into_iter().filter(|o| !unsupported.contains(o)).collect::<Vec<_>>())
    }

    fn knows(&self, conversation: &str) -> bool {
        !self.strict || self.ran_in.lock().unwrap().iter().any(|ran| ran == conversation)
    }

    fn branch<'a>(&'a self, _from: &'a str, _to: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if self.fail_branch.load(Ordering::SeqCst) { Err("copy failed".into()) } else { Ok(()) }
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

/// What the touchpad's mouse was told to do, whether it's on the desktop, and the error it fails with.
#[derive(Default)]
pub struct Desk {
    pub done: Mutex<Vec<(String, Instant)>>,
    pub there: AtomicBool,
    pub error: Mutex<Option<i32>>,
}

struct FakeMouse(Arc<Desk>);

impl FakeMouse {
    fn did(&self, what: String) -> std::io::Result<()> {
        self.0.done.lock().unwrap().push((what, Instant::now()));
        Ok(())
    }
}

impl Mouse for FakeMouse {
    fn move_by(&mut self, dx: i32, dy: i32) -> std::io::Result<()> {
        self.did(format!("move {dx} {dy}"))
    }

    fn click(&mut self, right: bool) -> std::io::Result<()> {
        self.did(format!("click {}", if right { "right" } else { "left" }))
    }

    fn scroll(&mut self, notches: i32) -> std::io::Result<()> {
        self.did(format!("scroll {notches}"))
    }
}

impl Drop for FakeMouse {
    fn drop(&mut self) {
        self.0.there.store(false, Ordering::SeqCst);
    }
}

impl Desk {
    pub fn done(&self) -> Vec<String> {
        self.done.lock().unwrap().iter().map(|(what, _)| what.clone()).collect()
    }
}

pub struct NoTimers;

impl crate::tasks::Timers for NoTimers {
    fn list(&self) -> Vec<(String, bool)> {
        Vec::new()
    }

    fn set(&self, _: &str, _: bool) -> Result<(), String> {
        Ok(())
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
    pub transcript: Arc<Mutex<Result<String, String>>>,
    pub uploads: Arc<Mutex<Vec<Vec<u8>>>>,
    pub desk: Arc<Desk>,
    /// Whether the desktop allows a device, and the devices it was asked about.
    pub allow: Arc<AtomicBool>,
    pub asked: Arc<Mutex<Vec<(String, String)>>>,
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
    let devices = Arc::new(DeviceRegistry::new(dir.path().join("devices.json")));
    let (allow, asked) = (Arc::new(AtomicBool::new(true)), Arc::new(Mutex::new(Vec::new())));
    let ask: Ask = { let (allow, asked) = (allow.clone(), asked.clone()); Box::new(move |ip, name| {
        asked.lock().unwrap().push((ip, name));
        let allowed = allow.load(Ordering::SeqCst);
        Box::pin(async move { allowed })
    }) };
    let (assistant, speaker, desk) = (Arc::new(FakeAssistant::default()), Arc::new(FakeSpeaker::default()), Arc::new(Desk::default()));
    let claude = Arc::new(FakeAssistant { strict: true, ..FakeAssistant::default() });
    let agent = Arc::new(FakeAssistant::default());
    let team = crate::agents::team::Team::new(vec![dir.path().join("saambha")], dir.path().join("agents"), {
        let agent = agent.clone();
        Box::new(move |_, _, _, _| Ok(agent.clone() as Arc<dyn crate::agent::Assistant>))
    }, std::collections::HashMap::from([("claude".into(), "sonnet".into())]));
    let (transcript, uploads) = (Arc::new(Mutex::new(Ok("what time is it".to_string()))), Arc::default());
    let status = Arc::new(Status::new(Duration::from_secs(5)));
    *assistant.status.lock().unwrap() = Some(status.clone());
    *agent.status.lock().unwrap() = Some(status.clone());
    let runs = crate::runs::Runs::new(status.clone());
    let watches = crate::watches::Watches::new(status.clone());
    let mouse_desk = desk.clone();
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
    let titler = Arc::new(crate::titles::Titler { chat: titles.clone(), model: harnesses.local_model() });
    let services = Arc::new(Services {
        team,
        subtasks: crate::subtasks::Subtasks::new(dir.path().join("subtasks.json")),
        skills_dir: crate::agent::SkillsDirs::new(std::env::temp_dir().join("saambha-test-builtin-skills"), vec![std::env::temp_dir().join("saambha-test-skills")]),
        refs_dir: std::env::temp_dir().join("saambha-test-refs"),
        on_done_timeout: std::time::Duration::from_secs(5),
        reply_tries: 2,
        auto_compact,
        preferences,
        harnesses,
        devices: devices.clone(),
        pairing: Pairing::new(devices, ask, 300.0, clock.clone()),
        speaker: speaker.clone(),
        status,
        open: OpenConversation::new(dir.path().join("conversation"), 3600.0, clock.clone()),
        new_conversation_id: Box::new(move || format!("conv-{}", conversations.fetch_add(1, Ordering::SeqCst) + 1)),
        history: crate::history::open(&dir.path().join("history.sqlite3"), &crate::history::Tuning { busy: std::time::Duration::from_secs(5), cache_kib: 64 }, clock.clone()).unwrap(),
        titler,
        log: LogFile::new(dir.path().join("saambha.log"), 1000),
        transcriber: Box::new(FakeTranscriber { result: transcript.clone(), uploads: Arc::clone(&uploads) }),
        mouse: Box::new(move || {
            if let Some(code) = *mouse_desk.error.lock().unwrap() {
                return Err(std::io::Error::from_raw_os_error(code));
            }
            mouse_desk.there.store(true, Ordering::SeqCst);
            Ok(Box::new(FakeMouse(mouse_desk.clone())))
        }),
        pacer: Box::new(|| Pacer::new(1.0, 0.15)),
        hostname: "desktop".into(),
        tasks: crate::tasks::Tasks::new(dir.path().join("tasks"), {
            let (assistant, claude) = (assistant.clone(), claude.clone());
            Box::new(move |picks| Ok(if picks.harness == "claude" { claude.clone() } else { assistant.clone() } as Arc<dyn crate::agent::Assistant>))
        }, Box::new(NoTimers)),
        runs,
        commands: Default::default(),
        watches,
        restart: Box::new(move |args| restarted_with.lock().unwrap().push(args)),
    });
    World { services, assistant, claude, agent, speaker, transcript, uploads, desk, allow, asked, now, ollama, restarts, titles, dir }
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
            .map(|c| (c.session.clone(), crate::ui::chat::title(&c.title, || w.services.history.first_said(&c.session)))).collect();
        titled.sort();
        titled
    };
    soon(|| w.services.history.summaries().iter().filter(|c| !c.title.is_empty()).count() >= n).await;
    titled()
}

pub fn title_with(w: &World, answer: Result<&str, &str>) {
    *w.titles.answer.lock().unwrap() = Some(answer.map(String::from).map_err(String::from));
}
