//! The HTTP API the phone and watch apps, the hotkey and the agent use, served over HTTPS.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::Router;
use axum::extract::rejection::JsonRejection;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Multipart, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::server::auth::{Refused, bearer_token, is_local};
use crate::server::mouse::play;
use crate::services::{Services, Source, VoiceError};

type Shared = State<Arc<Services>>;

/// Reachable without a token: the apps' LAN scan and the pairing request.
const PUBLIC_PATHS: [&str; 2] = ["/discover", "/pair"];

pub fn router(services: Arc<Services>) -> Router {
    Router::new()
        .route("/discover", get(discover))
        .route("/pair", post(pair))
        .route("/listen", post(listen).delete(stop_listening))
        .route("/voice", post(voice))
        .route("/command", post(command))
        .route("/reset", post(reset))
        .route("/status", get(status))
        .route("/restart", post(restart))
        .route("/stop", post(stop))
        .route("/mouse", get(touchpad))
        .fallback(|| async { error(StatusCode::NOT_FOUND, "Not Found") })
        .layer(middleware::from_fn_with_state(services.clone(), require_paired_device))
        .layer(middleware::from_fn(log_request))
        .with_state(services)
}

/// A request turned away: its status, and why.
struct Refusal(StatusCode, String);

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "detail": self.1 }))).into_response()
    }
}

fn error(status: StatusCode, detail: &str) -> Refusal {
    Refusal(status, detail.into())
}

/// Where a request comes from, as https::serve_connection says; IPv4 as IPv4, not mapped into IPv6.
fn peer(request: &Request) -> IpAddr {
    request.extensions().get::<ConnectInfo<SocketAddr>>().map_or(IpAddr::from([0, 0, 0, 0]), |c| c.0.ip().to_canonical())
}

async fn require_paired_device(State(s): Shared, request: Request, next: Next) -> Response {
    let token = bearer_token(request.headers().get("authorization").and_then(|v| v.to_str().ok()));
    if is_local(peer(&request)) || PUBLIC_PATHS.contains(&request.uri().path()) || s.devices.is_valid(token) {
        return next.run(request).await;
    }
    error(StatusCode::UNAUTHORIZED, "Not paired").into_response()
}

async fn log_request(request: Request, next: Next) -> Response {
    let line = format!("{} - \"{} {}\"", peer(&request), request.method(), request.uri());
    let response = next.run(request).await;
    log::info!("{line} {}", response.status().as_u16());
    response
}

/// A JSON body, or 422 saying what's wrong with it.
fn body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, Refusal> {
    body.map(|Json(body)| body).map_err(|e| error(StatusCode::UNPROCESSABLE_ENTITY, &e.body_text()))
}

/// Identifies this server to the apps' LAN scan.
async fn discover(State(s): Shared) -> Json<Value> {
    Json(json!({ "service": "saambha", "name": s.hostname }))
}

#[derive(Deserialize)]
struct PairRequest {
    #[serde(default = "unknown_device")]
    name: String,
}

fn unknown_device() -> String {
    "Unknown device".into()
}

/// Asks on the desktop whether to allow this device (waiting up to a minute for the answer); its token
/// if allowed.
async fn pair(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, request: Result<Json<PairRequest>, JsonRejection>)
              -> Result<Json<Value>, Refusal> {
    let request = body(request)?;
    match s.pairing.request(&from.ip().to_canonical().to_string(), request.name.trim()).await {
        Ok(token) => Ok(Json(json!({ "token": token, "name": s.hostname }))),
        Err(Refused::Busy) => Err(error(StatusCode::TOO_MANY_REQUESTS, "Another device is awaiting approval")),
        Err(Refused::Denied) => Err(error(StatusCode::FORBIDDEN, "Denied on the desktop")),
    }
}

/// The hotkey started recording: cut off the narration and show that it's listening.
async fn listen(State(s): Shared) -> Json<Value> {
    s.listen(true);
    Json(json!({ "ok": true }))
}

/// The hotkey stopped recording without anything to send.
async fn stop_listening(State(s): Shared) -> Json<Value> {
    s.listen(false);
    Json(json!({ "ok": true }))
}

// Commands run in a task of their own, which carries on if the client gives up waiting: the agent's
// work and what the dot shows of it shouldn't be cut off halfway.

/// The hotkey's recording, as the "audio" file of a form.
async fn voice(State(s): Shared, mut form: Multipart) -> Result<Json<Value>, Refusal> {
    let mut audio = None;
    while let Ok(Some(field)) = form.next_field().await {
        if field.name() == Some("audio") {
            let suffix = field.file_name().and_then(|name| Path::new(name).extension()).map_or(".wav".into(), |e| format!(".{}", e.to_string_lossy()));
            audio = field.bytes().await.ok().map(|bytes| (bytes, suffix));
        }
    }
    let (audio, suffix) = audio.ok_or_else(|| error(StatusCode::UNPROCESSABLE_ENTITY, "No audio file"))?;
    let heard = tokio::spawn(async move { s.voice(&audio, &suffix).await }).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "The command failed"))?;
    match heard {
        Ok((text, reply)) => Ok(Json(json!({ "input": text, "text": reply.summary }))),
        Err(VoiceError::Unreadable) => Err(error(StatusCode::BAD_REQUEST, "Could not read the recording")),
        Err(VoiceError::Silent) => Err(error(StatusCode::BAD_REQUEST, "Could not transcribe audio")),
    }
}

#[derive(Deserialize)]
struct CommandRequest {
    text: String,
    /// "desktop": speak the reply here; "none": the app speaks it.
    #[serde(default)]
    speak: Option<String>,
    /// Typed, not spoken (e.g. `saambha ask`): answered in full, not made for speech.
    #[serde(default)]
    typed: bool,
    /// Run as this task, in its own conversation (`saambha task <name> ...`).
    #[serde(default)]
    task: Option<String>,
}

/// A text command from a client that does its own speech recognition (the apps).
async fn command(State(s): Shared, request: Result<Json<CommandRequest>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    let request = body(request)?;
    let text = request.text.trim().to_string();
    if text.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Empty command"));
    }
    if let Some(task) = request.task {
        let reply = tokio::spawn(async move { s.run_task(&task, &text).await }).await
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "The task failed"))?
            .map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
        return Ok(Json(json!({ "input": request.text.trim(), "text": reply.summary, "details": crate::agent::reply::as_text(&reply.details), "ui": crate::agent::reply::component(&reply.details), "next": reply.next })));
    }
    s.speaker.stop();
    let speak = request.speak.as_deref().unwrap_or("desktop") == "desktop";
    let (input, source) = (text.clone(), if request.typed { Source::Typed } else { Source::Spoken });
    let reply = tokio::spawn(async move { s.run_command(&text, speak, source).await }).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "The command failed"))?;
    Ok(Json(json!({ "input": input, "text": reply.summary, "details": crate::agent::reply::as_text(&reply.details), "ui": crate::agent::reply::component(&reply.details), "next": reply.next })))
}

async fn reset(State(s): Shared) -> Json<Value> {
    s.new_conversation();
    Json(json!({ "ok": true, "message": "Session reset" }))
}

/// Stops the commands running (e.g. `saambha stop`), and any speech.
async fn stop(State(s): Shared) -> Json<Value> {
    s.stop_commands();
    Json(json!({ "ok": true }))
}

#[derive(Deserialize)]
struct RestartRequest {
    #[serde(default)]
    args: Vec<String>,
}

/// Starts Saambha over with new command-line flags (`saambha restart ...`), once it's idle: only from
/// this machine.
async fn restart(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, request: Result<Json<RestartRequest>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    if !crate::server::auth::is_local(from.ip()) {
        return Err(error(StatusCode::FORBIDDEN, "Only from this machine"));
    }
    let args = body(request)?.args;
    tokio::spawn(async move { s.restart_when_idle(args).await });
    Ok(Json(json!({ "ok": true, "message": "Restarting once idle" })))
}

async fn status(State(s): Shared) -> Json<Value> {
    Json(json!({ "ok": true, "has_session": s.harnesses.assistant().session().is_some() }))
}

/// The apps' touchpad: moves, clicks and scrolls a mouse on the desktop while it's connected. Each
/// message says when it happened on the device ("t", in ms), so it's played at that pace.
async fn touchpad(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| move_the_mouse(s, from.ip().to_canonical(), socket))
}

/// [error]'s description, without the "(os error 13)".
fn describe(error: &std::io::Error) -> String {
    let text = error.to_string();
    text.split(" (os error").next().unwrap_or(&text).to_string()
}

async fn move_the_mouse(s: Arc<Services>, from: IpAddr, mut socket: WebSocket) {
    let mut mouse = match (s.mouse)() {
        Ok(mouse) => mouse,
        Err(e) => {
            log::warn!("MOUSE: can't make a mouse: {e}");
            let close = CloseFrame { code: 1011, reason: format!("Can't control the mouse: {}", describe(&e)).into() };
            let _ = socket.send(Message::Close(Some(close))).await;
            return;
        }
    };
    log::info!("MOUSE: {from} connected");
    let start = Instant::now();
    let mut pacer = (s.pacer)();
    let (moves, mut to_play) = tokio::sync::mpsc::unbounded_channel::<(f64, Value)>();
    let receiving = tokio::spawn(async move {
        while let Some(Ok(message)) = socket.recv().await {
            let Message::Text(text) = message else { continue };
            let Ok(message) = serde_json::from_str::<Value>(&text) else { continue };
            let arrived = start.elapsed().as_secs_f64();
            let play_at = message["t"].as_f64().map_or(arrived, |happened| pacer.play_at(happened / 1000.0, arrived));
            let _ = moves.send((play_at, message));
        }
    });
    // What's left to play when it disconnects is played first.
    while let Some((play_at, message)) = to_play.recv().await {
        tokio::time::sleep_until((start + Duration::from_secs_f64(play_at.max(0.0))).into()).await;
        if let Err(e) = play(mouse.as_mut(), &message) {
            log::warn!("MOUSE: {e}");
        }
    }
    let _ = receiving.await;
    log::info!("MOUSE: {from} disconnected");
}

#[cfg(test)]
pub mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    use axum::body::Body;
    use axum::http::Method;

    use super::*;
    use crate::server::https::serve_connection;
    use tower::ServiceExt;
    use tokio::net::TcpListener;
    use crate::BoxFuture;
    use crate::agent::{Answer, Assistant, Context, Event, EventHandler};
    use crate::server::auth::{Ask, DeviceRegistry, Pairing};
    use crate::history::ChatHistory;
    use crate::logs::LogFile;
    use crate::agent::model::Choice;
    use crate::agent::model::ollama::Ollama;
    use crate::server::mouse::{Mouse, Pacer};
    use crate::agent::harnesses::{Agent, Harnesses, Models};
    use crate::agent::preferences::Preferences;
    use crate::status::{Status, Step};
    use crate::voice_output::narrator::Speaker;
    use crate::voice_input::whisper::Transcriber;

    const LAN: [u8; 4] = [192, 168, 0, 12];

    #[derive(Default)]
    pub struct FakeAssistant {
        pub asked: Mutex<Vec<String>>,
        /// The open conversation, which the harnesses share (as they share the file that keeps it).
        session: Arc<Mutex<Option<String>>>,
        /// A new conversation's session: "fake-session" if none.
        new_session: &'static str,
        /// Whether it knows only the conversations it started, rather than any.
        strict: bool,
        started: Mutex<Vec<String>>,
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
        /// The command the panel showed as running, as each run started.
        pub commands: Mutex<Vec<Option<String>>>,
        /// While set, each run waits for [hold] before it answers.
        pub holding: AtomicBool,
        pub hold: tokio::sync::Notify,
    }

    impl Assistant for FakeAssistant {
        fn ask<'a>(&'a self, text: &'a str, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
            Box::pin(async move {
                let shown = || self.status.lock().unwrap().as_ref().map(|s| s.activity().task);
                self.tasks.lock().unwrap().extend(shown());
                self.commands.lock().unwrap().extend(self.status.lock().unwrap().as_ref().map(|s| s.activity().command));
                self.asked.lock().unwrap().push(text.into());
                if self.holding.load(Ordering::SeqCst) {
                    self.hold.notified().await;
                }
                let new = if self.new_session.is_empty() { "fake-session" } else { self.new_session };
                let session = self.session.lock().unwrap().get_or_insert_with(|| new.into()).clone();
                self.started.lock().unwrap().push(session.clone());
                on_event(Event::Session(session));
                let steps = || self.status.lock().unwrap().as_ref().map(|s| s.activity().steps);
                on_event(Event::ToolUse("skill spotify".into()));
                self.tasks.lock().unwrap().extend(shown());
                self.steps.lock().unwrap().extend(steps());
                on_event(Event::Text(format!("You said: {text}")));
                self.steps.lock().unwrap().extend(steps());
                Answer::Agent(self.reply.lock().unwrap().clone().unwrap_or(json!({"say": format!("You said: {text}")}).to_string()))
            })
        }

        fn reset(&self) {
            *self.session.lock().unwrap() = None;
        }

        fn session(&self) -> Option<String> {
            self.session.lock().unwrap().clone()
        }

        fn resume(&self, session: &str) {
            *self.session.lock().unwrap() = Some(session.into());
        }

        fn knows(&self, session: &str) -> bool {
            !self.strict || self.started.lock().unwrap().iter().any(|s| s == session)
        }

        fn branch(&self, from: &str) -> Result<String, String> {
            let session = format!("{from}-branch");
            self.resume(&session);
            Ok(session)
        }

        fn compact(&self) -> BoxFuture<'_, Result<(), String>> {
            self.compacted.fetch_add(1, Ordering::SeqCst);
            if let Some(context) = self.context.lock().unwrap().as_mut() {
                context.used /= 10;
            }
            Box::pin(async { Ok(()) })
        }

        fn context(&self) -> Option<Context> {
            *self.context.lock().unwrap()
        }

        fn busy(&self) -> bool {
            false
        }
    }

    /// Ollama with two models made for Saambha and one not; records what's unloaded.
    #[derive(Default)]
    pub struct FakeOllama {
        pub unloaded: Mutex<Vec<String>>,
    }

    impl Ollama for FakeOllama {
        fn installed_models(&self) -> BoxFuture<'_, Result<Vec<String>, String>> {
            Box::pin(async { Ok(vec!["gemma4:e4b".into(), "saambha-gemma4:e4b".into(), "saambha-gemma4:12b".into()]) })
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
        pub speaker: Arc<FakeSpeaker>,
        pub transcript: Arc<Mutex<Result<String, String>>>,
        pub uploads: Arc<Mutex<Vec<Vec<u8>>>>,
        pub desk: Arc<Desk>,
        /// Whether the desktop allows a device, and the devices it was asked about.
        pub allow: Arc<AtomicBool>,
        pub asked: Arc<Mutex<Vec<(String, String)>>>,
        pub now: Arc<AtomicU64>,
        /// What the dot showed each time the history was written.
        pub shown_when_kept: Arc<Mutex<Vec<Option<String>>>>,
        pub ollama: Arc<FakeOllama>,
        /// The flags Saambha was restarted with.
        pub restarts: Arc<Mutex<Vec<Vec<String>>>>,
        pub dir: tempfile::TempDir,
    }

    pub fn world() -> World {
        let dir = tempfile::tempdir().unwrap();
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
        let claude = Arc::new(FakeAssistant { session: assistant.session.clone(), new_session: "claude-session", strict: true, ..FakeAssistant::default() });
        let (transcript, uploads) = (Arc::new(Mutex::new(Ok("what time is it".to_string()))), Arc::default());
        let status = Arc::new(Status::new(Duration::from_secs(5)));
        *assistant.status.lock().unwrap() = Some(status.clone());
        let runs = crate::runs::Runs::new(status.clone());
        let mouse_desk = desk.clone();
        let shown_when_kept = Arc::new(Mutex::new(Vec::new()));
        let history_clock = { let (status, shown, clock) = (status.clone(), shown_when_kept.clone(), clock.clone()); move || {
            shown.lock().unwrap().push(status.activity().task);
            clock()
        } };
        let ollama = Arc::new(FakeOllama::default());
        let restarts: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
        let restarted_with = restarts.clone();
        let services = Arc::new(Services {
            skills_dir: std::env::temp_dir().join("saambha-test-skills"),
            refs_dir: std::env::temp_dir().join("saambha-test-refs"),
            on_done_timeout: std::time::Duration::from_secs(5),
            reply_tries: 2,
            auto_compact: 0.75,
            harnesses: Harnesses::new(vec![
                Agent { name: "builtin", assistant: assistant.clone(), model: Arc::new(Choice::new("saambha-gemma4:e4b")),
                        models: Models::Local(ollama.clone()), efforts: &["off", "low"] },
                Agent { name: "claude", assistant: claude.clone(), model: Arc::new(Choice::new("haiku")),
                        models: Models::Listed(vec!["haiku".into()]), efforts: &["low"] },
            ], "builtin", Arc::new(Choice::new("off")), Preferences::new(dir.path().join("preferences.json"))).unwrap(),
            devices: devices.clone(),
            pairing: Pairing::new(devices, ask, 300.0, clock.clone()),
            speaker: speaker.clone(),
            status,
            history: ChatHistory::new(dir.path().join("history.jsonl"), history_clock),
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
                let assistant = assistant.clone();
                Box::new(move |_| Ok(assistant.clone() as Arc<dyn crate::agent::Assistant>))
            }, Box::new(NoTimers)),
            runs,
            restart: Box::new(move |args| restarted_with.lock().unwrap().push(args)),
        });
        World { services, assistant, claude, speaker, transcript, uploads, desk, allow, asked, now, shown_when_kept, ollama, restarts, dir }
    }

    /// A request as from [from], with [token] if given: its status and JSON reply.
    pub async fn call(w: &World, method: Method, path: &str, body: Option<Value>, from: IpAddr, token: Option<&str>) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let body = match body {
            Some(body) => {
                request = request.header("content-type", "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        let mut request = request.body(body).unwrap();
        request.extensions_mut().insert(ConnectInfo(SocketAddr::new(from, 50000)));
        respond(router(w.services.clone()).oneshot(request).await.unwrap()).await
    }

    async fn respond(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    fn lan() -> IpAddr {
        IpAddr::from(LAN)
    }

    fn local() -> IpAddr {
        IpAddr::from([127, 0, 0, 1])
    }

    /// A device on the LAN, paired: its token.
    fn paired(w: &World) -> String {
        w.services.devices.add("Phone", "192.168.0.12").unwrap()
    }

    #[tokio::test]
    async fn discover_identifies_the_server_without_a_token() {
        let w = world();

        assert_eq!(call(&w, Method::GET, "/discover", None, lan(), None).await, (StatusCode::OK, json!({"service": "saambha", "name": "desktop"})));
    }

    #[tokio::test]
    async fn an_unpaired_device_is_turned_away() {
        let w = world();
        for (method, path) in [(Method::GET, "/status"), (Method::POST, "/command"), (Method::POST, "/voice"), (Method::POST, "/reset"),
                               (Method::POST, "/listen"), (Method::DELETE, "/listen"), (Method::GET, "/mouse"), (Method::GET, "/docs")] {
            assert_eq!(call(&w, method.clone(), path, None, lan(), None).await.0, StatusCode::UNAUTHORIZED, "{method} {path}");
        }
        assert_eq!(call(&w, Method::GET, "/status", None, lan(), Some("nope")).await.0, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn this_machine_needs_no_token() {
        let w = world();

        assert_eq!(call(&w, Method::GET, "/status", None, local(), None).await.0, StatusCode::OK);
        assert_eq!(call(&w, Method::GET, "/status", None, "::ffff:127.0.0.1".parse().unwrap(), None).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn pairing_returns_a_working_token_when_allowed() {
        let w = world();

        let (status, reply) = call(&w, Method::POST, "/pair", Some(json!({"name": " Pixel Watch 4 "})), lan(), None).await;

        assert_eq!((status, &reply["name"]), (StatusCode::OK, &json!("desktop")));
        let token = reply["token"].as_str().unwrap();
        assert_eq!(call(&w, Method::GET, "/status", None, lan(), Some(token)).await.0, StatusCode::OK);
        assert_eq!(*w.asked.lock().unwrap(), [("192.168.0.12".to_string(), "Pixel Watch 4".to_string())]);
    }

    #[tokio::test]
    async fn pairing_without_a_name_says_unknown_device() {
        let w = world();

        call(&w, Method::POST, "/pair", Some(json!({})), "::ffff:192.168.0.12".parse().unwrap(), None).await;

        assert_eq!(*w.asked.lock().unwrap(), [("192.168.0.12".to_string(), "Unknown device".to_string())]);
    }

    #[tokio::test]
    async fn pairing_denied() {
        let w = world();
        w.allow.store(false, Ordering::SeqCst);

        let (status, reply) = call(&w, Method::POST, "/pair", Some(json!({"name": "Phone"})), lan(), None).await;

        assert_eq!((status, reply), (StatusCode::FORBIDDEN, json!({"detail": "Denied on the desktop"})));
    }

    #[tokio::test]
    async fn a_typed_command_is_marked_for_the_agent() {
        let w = world();
        let token = paired(&w);

        call(&w, Method::POST, "/command", Some(json!({"text": "hi", "speak": "none", "typed": true})), lan(), Some(&token)).await;

        assert_eq!(*w.assistant.asked.lock().unwrap(), ["[typed] hi"]);
    }

    #[tokio::test]
    async fn a_command_replies_and_speaks_on_the_desktop() {
        let w = world();
        let token = paired(&w);

        let reply = call(&w, Method::POST, "/command", Some(json!({"text": "  play music  "})), lan(), Some(&token)).await;

        assert_eq!(reply, (StatusCode::OK, json!({"input": "play music", "text": "You said: play music", "details": "", "ui": null, "next": ""})));
        assert_eq!(*w.assistant.asked.lock().unwrap(), ["play music"]);
        assert_eq!(*w.speaker.spoken.lock().unwrap(), ["You said: play music"]);
        assert_eq!(w.speaker.stops.load(Ordering::SeqCst), 1); // cuts off the previous reply first
        let history = w.services.history.entries();
        assert_eq!((history[0].said.as_str(), history[0].reply.as_str()), ("play music", "You said: play music"));
        assert_eq!(history[0].session, "fake-session"); // the conversation it's in
    }

    #[tokio::test]
    async fn only_the_summary_is_spoken_and_the_details_stay_in_the_chat() {
        let w = world();
        *w.assistant.reply.lock().unwrap() = Some(json!({"say": "Merge keeps both.", "next": "Show me an example", "reply": {"type": "text", "text": "The long version."}}).to_string());

        let (_, reply) = call(&w, Method::POST, "/command", Some(json!({"text": "merge or rebase"})), local(), None).await;

        assert_eq!(reply["text"], "Merge keeps both.");
        assert_eq!(reply["details"], "The long version."); // as text, for the phone
        assert_eq!(reply["ui"], json!({"type": "text", "text": "The long version."}));
        assert_eq!(reply["next"], "Show me an example");
        assert_eq!(w.services.history.entries()[0].next, "Show me an example");
        assert_eq!(*w.speaker.spoken.lock().unwrap(), ["Merge keeps both."]);
        assert_eq!(w.services.history.entries()[0].details, r#"{"type":"text","text":"The long version."}"#);
    }

    #[tokio::test]
    async fn ticking_a_card_runs_its_on_done_with_the_card() {
        let w = world();
        std::fs::create_dir_all(&w.services.skills_dir).unwrap();
        let (script, out) = (w.services.skills_dir.join("mark.sh"), w.services.skills_dir.join("ticked.json"));
        std::fs::write(&script, format!("cat > {}\n", out.display())).unwrap();
        let check = crate::agent::reply::Check { done: true, on_done: vec!["sh".into(), script.display().to_string()], text: String::new() };
        let card = crate::agent::reply::Component::Card { title: "A".into(), check: Some(check),
            subtitle: String::new(), link: "https://a".into(), fields: Default::default(), tags: Vec::new(), body: String::new(), children: Vec::new() };

        w.services.ticked(card).await;

        let ticked: serde_json::Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
        assert_eq!((ticked["check"]["done"].clone(), ticked["link"].clone()), (json!(true), json!("https://a")));
    }

    #[tokio::test]
    async fn a_conversation_past_auto_compact_is_compacted_before_the_command() {
        let w = world();
        *w.assistant.context.lock().unwrap() = Some(Context { used: 700, window: 1000 });

        call(&w, Method::POST, "/command", Some(json!({"text": "hi"})), local(), None).await;
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 0); // under three quarters

        *w.assistant.context.lock().unwrap() = Some(Context { used: 800, window: 1000 });
        call(&w, Method::POST, "/command", Some(json!({"text": "hi"})), local(), None).await;
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn what_saambha_sends_itself_is_answered_as_typed_and_kept_as_its_own() {
        let w = world();

        w.services.run_command("carry on", false, Source::Saambha).await;

        assert_eq!(*w.assistant.asked.lock().unwrap(), ["[typed] carry on"]);
        assert!(w.services.history.entries()[0].automatic);
    }

    #[tokio::test]
    async fn a_reply_that_branches_carries_on_in_a_copy_of_the_conversation() {
        let w = world();
        *w.assistant.reply.lock().unwrap() = Some(json!({"say": "Over there.", "branch": "Discuss options"}).to_string());
        w.services.run_command("let's discuss options elsewhere", false, Source::Typed).await;
        *w.assistant.reply.lock().unwrap() = None;

        while w.assistant.asked.lock().unwrap().len() < 2 || w.services.history.entries().len() < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        assert_eq!(w.assistant.asked.lock().unwrap()[1], "[typed] Discuss options");
        assert_eq!(w.assistant.session().as_deref(), Some("fake-session-branch"));
        let mut conversations: Vec<(String, Vec<String>)> = w.services.history.conversations().into_iter()
            .map(|c| (c.session, c.entries.into_iter().map(|e| e.said).collect())).collect();
        conversations.sort();
        assert_eq!(conversations, [
            ("fake-session".to_string(), vec!["let's discuss options elsewhere".to_string()]),
            ("fake-session-branch".to_string(), vec!["let's discuss options elsewhere".to_string(), "Discuss options".to_string()]),
        ]);
    }

    #[tokio::test]
    async fn a_reply_that_isnt_valid_goes_back_to_the_agent_with_why() {
        let w = world();
        *w.assistant.reply.lock().unwrap() = Some("Just text.".into());

        let (_, reply) = call(&w, Method::POST, "/command", Some(json!({"text": "hi"})), local(), None).await;

        let asked = w.assistant.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 3); // the command, then twice told what's wrong
        assert!(asked[1].contains("couldn't be shown: it isn't a valid reply"), "{}", asked[1]);
        assert_eq!(reply["text"], "Just text."); // kept as text in the end
    }

    #[tokio::test]
    async fn a_command_for_the_phone_isnt_spoken_on_the_desktop() {
        let w = world();

        let (_, reply) = call(&w, Method::POST, "/command", Some(json!({"text": "play music", "speak": "none"})), local(), None).await;

        assert_eq!(reply["text"], "You said: play music");
        assert!(w.speaker.spoken.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_dot_shows_what_the_agent_is_doing_until_the_history_has_the_reply() {
        let w = world();

        call(&w, Method::POST, "/command", Some(json!({"text": "play music"})), local(), None).await;

        assert_eq!(*w.assistant.tasks.lock().unwrap(), [Some("Thinking".into()), Some("Running skill spotify".into())]);
        // so the panel, told the dot is done, shows the reply
        assert_eq!(*w.shown_when_kept.lock().unwrap(), [Some("Running skill spotify".into())]);
        assert_eq!(w.services.status.activity().task, None);
    }

    #[tokio::test]
    async fn the_panel_shows_each_step_until_its_done_then_the_history_keeps_them() {
        let w = world();

        call(&w, Method::POST, "/command", Some(json!({"text": "play music"})), local(), None).await;

        let step = |done| Step { what: "skill spotify".into(), done };
        assert_eq!(*w.assistant.steps.lock().unwrap(), [vec![step(false)], vec![step(true)]]);
        assert_eq!(w.services.history.entries()[0].steps, ["skill spotify"]);
        assert!(w.services.status.activity().steps.is_empty());
    }

    #[tokio::test]
    async fn an_empty_or_malformed_command_is_turned_away() {
        let w = world();

        assert_eq!(call(&w, Method::POST, "/command", Some(json!({"text": "   "})), local(), None).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(call(&w, Method::POST, "/command", Some(json!({})), local(), None).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(call(&w, Method::POST, "/command", None, local(), None).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(w.assistant.asked.lock().unwrap().is_empty());
    }

    /// A /voice request with [audio] as its "audio" file: its status and JSON reply.
    async fn voice(w: &World, audio: &[u8]) -> (StatusCode, Value) {
        let boundary = "saambha-test";
        let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"audio\"; filename=\"rec.wav\"\r\nContent-Type: audio/wav\r\n\r\n").into_bytes();
        body.extend_from_slice(audio);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let mut request = Request::builder().method(Method::POST).uri("/voice")
            .header("content-type", format!("multipart/form-data; boundary={boundary}"))
            .body(Body::from(body)).unwrap();
        request.extensions_mut().insert(ConnectInfo(SocketAddr::new(local(), 50000)));
        respond(router(w.services.clone()).oneshot(request).await.unwrap()).await
    }

    #[tokio::test]
    async fn the_hotkeys_recording_is_transcribed_and_run() {
        let w = world();
        w.services.status.set_listening(true);

        let (_, reply) = voice(&w, b"RIFF-audio").await;

        assert_eq!(reply, json!({"input": "what time is it", "text": "You said: what time is it"}));
        assert_eq!(*w.uploads.lock().unwrap(), [b"RIFF-audio".to_vec()]);
        assert_eq!(*w.speaker.spoken.lock().unwrap(), ["You said: what time is it"]);
        assert_eq!(w.speaker.stops.load(Ordering::SeqCst), 1);
        assert!(!w.services.status.activity().listening);
    }

    #[tokio::test]
    async fn a_recording_that_cant_be_read_or_says_nothing() {
        let w = world();

        *w.transcript.lock().unwrap() = Err("bad audio".into());
        assert_eq!(voice(&w, b"").await, (StatusCode::BAD_REQUEST, json!({"detail": "Could not read the recording"})));
        *w.transcript.lock().unwrap() = Ok(String::new());
        assert_eq!(voice(&w, b"RIFF").await, (StatusCode::BAD_REQUEST, json!({"detail": "Could not transcribe audio"})));
        assert!(w.assistant.asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn listening_cuts_off_the_narration_until_its_done() {
        let w = world();

        assert_eq!(call(&w, Method::POST, "/listen", None, local(), None).await.0, StatusCode::OK);
        assert!(w.services.status.activity().listening);
        assert_eq!(w.speaker.stops.load(Ordering::SeqCst), 1);

        assert_eq!(call(&w, Method::DELETE, "/listen", None, local(), None).await.0, StatusCode::OK);
        assert!(!w.services.status.activity().listening);
    }

    #[tokio::test]
    async fn a_restart_waits_for_the_command_to_finish() {
        let w = world();
        w.services.status.set_task(Some("Thinking".into()));

        let reply = call(&w, Method::POST, "/restart", Some(json!({"args": ["--prompt", "carry on"]})), local(), None).await;
        assert_eq!(reply.0, StatusCode::OK);
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        assert!(w.restarts.lock().unwrap().is_empty());

        w.services.status.set_task(None);
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        assert_eq!(*w.restarts.lock().unwrap(), [vec!["--prompt".to_string(), "carry on".into()]]);
    }

    #[tokio::test]
    async fn a_task_runs_with_its_own_agent_and_is_kept() {
        let w = world();

        let reply = call(&w, Method::POST, "/command", Some(json!({"text": "find jobs", "task": "job-search"})), local(), None).await;
        assert_eq!(reply.0, StatusCode::OK);
        assert!(w.assistant.asked.lock().unwrap()[0].ends_with("] find jobs"), "{:?}", w.assistant.asked.lock().unwrap());
        assert!(w.speaker.spoken.lock().unwrap().is_empty());
        assert!(w.services.history.entries().iter().any(|e| e.said == "find jobs" && e.automatic));

        let bad = call(&w, Method::POST, "/command", Some(json!({"text": "x", "task": "../etc"})), local(), None).await;
        assert_eq!(bad.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn the_users_command_shows_as_running_until_its_reply() {
        let w = world();

        w.services.run_command("play music", false, Source::Typed).await;
        w.services.run_command("carry on", false, Source::Saambha).await;

        assert_eq!(*w.assistant.commands.lock().unwrap(), [Some("play music".into()), None]);
        assert_eq!(w.services.status.activity().command, None);
    }

    #[tokio::test]
    async fn stop_stops_the_command_but_not_a_task_running_beside_it() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let services = w.services.clone();
        let task = tokio::spawn(async move { services.run_task("job-search", "find jobs").await });
        let services = w.services.clone();
        let command = tokio::spawn(async move { services.run_command("play music", false, Source::Typed).await });
        while w.assistant.asked.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }

        w.services.stop_commands();
        assert_eq!(command.await.unwrap().summary, "Stopped.");
        w.assistant.hold.notify_waiters();

        assert_eq!(task.await.unwrap().unwrap().summary, "You said: [typed] [task job-search, run on its own: nobody is watching as it runs] find jobs");
    }

    #[tokio::test]
    async fn stopping_a_conversation_stops_only_what_runs_in_it() {
        let w = world();
        w.assistant.resume("task-session");
        w.assistant.holding.store(true, Ordering::SeqCst);
        let services = w.services.clone();
        let task = tokio::spawn(async move { services.run_task("job-search", "find jobs").await });
        while w.services.status.activity().running != ["task-session"] {
            tokio::task::yield_now().await;
        }

        w.services.stop_in("other-session");
        w.services.stop_in("task-session");

        assert_eq!(task.await.unwrap().unwrap().summary, "Stopped.");
        assert!(w.services.status.activity().running.is_empty());
    }

    #[tokio::test]
    async fn only_this_machine_can_restart() {
        let w = world();
        let token = paired(&w);

        let reply = call(&w, Method::POST, "/restart", Some(json!({"args": []})), lan(), Some(&token)).await;

        assert_eq!(reply.0, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn status_and_reset() {
        let w = world();
        w.now.store(1_000_000, Ordering::SeqCst);
        call(&w, Method::POST, "/command", Some(json!({"text": "hi", "speak": "none"})), local(), None).await;
        assert_eq!(call(&w, Method::GET, "/status", None, local(), None).await.1["has_session"], true);
        w.now.store(1_000_005, Ordering::SeqCst);

        call(&w, Method::POST, "/reset", None, local(), None).await;

        assert_eq!(call(&w, Method::GET, "/status", None, local(), None).await.1["has_session"], false);
    }

    #[tokio::test]
    async fn an_earlier_conversation_is_carried_on() {
        let w = world();
        call(&w, Method::POST, "/command", Some(json!({"text": "hi", "speak": "none"})), local(), None).await;

        w.services.resume("earlier");

        assert_eq!(w.assistant.session().as_deref(), Some("earlier"));
    }

    #[tokio::test]
    async fn the_models_to_switch_to_are_those_made_for_saambha() {
        assert_eq!(world().services.harnesses.models().await, ["saambha-gemma4:e4b", "saambha-gemma4:12b"]);
    }

    #[tokio::test]
    async fn a_conversation_switched_to_another_harness_carries_on_there_with_its_chat() {
        let w = world();
        call(&w, Method::POST, "/command", Some(json!({"text": "play Starboy", "speak": "none"})), local(), None).await;

        w.services.harnesses.switch_harness("claude");
        call(&w, Method::POST, "/command", Some(json!({"text": "louder", "speak": "none"})), local(), None).await;
        call(&w, Method::POST, "/command", Some(json!({"text": "thanks", "speak": "none"})), local(), None).await;

        let asked = w.claude.asked.lock().unwrap().clone();
        assert!(asked[0].contains("User: play Starboy\nYou: You said: play Starboy\n"), "{asked:?}");
        assert!(asked[0].ends_with("The new message follows.]\n\nlouder"), "{asked:?}");
        assert_eq!(asked[1], "thanks"); // its own conversation from then on
        let conversations = w.services.history.conversations();
        assert_eq!(conversations.len(), 1);
        assert_eq!(conversations[0].session, "claude-session");
        assert_eq!(conversations[0].entries.iter().map(|e| e.said.as_str()).collect::<Vec<_>>(), ["play Starboy", "louder", "thanks"]);

        w.services.harnesses.switch_harness("builtin");
        w.services.resume("claude-session");
        assert_eq!(w.services.harnesses.current().name, "claude"); // the one it ran in last
        w.services.new_conversation();
        assert_eq!(w.services.harnesses.current().name, "builtin"); // the one picked last
    }

    #[tokio::test]
    async fn switching_the_model_unloads_the_old_one_and_keeps_the_choice() {
        let w = world();

        w.services.harnesses.switch_model("saambha-gemma4:12b").await;
        w.services.harnesses.switch_model("saambha-gemma4:12b").await;

        assert_eq!(w.services.harnesses.current().model.get(), "saambha-gemma4:12b");
        assert_eq!(*w.ollama.unloaded.lock().unwrap(), ["saambha-gemma4:e4b"]);
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.model("builtin").as_deref(), Some("saambha-gemma4:12b"));
    }

    /// Serves the API over plain TCP, every connection as from [from]: its address.
    pub async fn serve_as(w: &World, from: IpAddr) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = router(w.services.clone());
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                tokio::spawn(serve_connection(tcp, SocketAddr::new(from, 50000), app.clone()));
            }
        });
        address
    }

    type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

    async fn touchpad(address: SocketAddr, token: Option<&str>) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut request = format!("ws://{address}/mouse").into_client_request().unwrap();
        if let Some(token) = token {
            request.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
        }
        // Without Nagle's algorithm holding small writes back, as the apps open it.
        tokio_tungstenite::connect_async_with_config(request, None, true).await.map(|(socket, _)| socket)
    }

    async fn send(socket: &mut Socket, message: Value) {
        use futures_util::SinkExt;
        socket.send(tokio_tungstenite::tungstenite::Message::text(message.to_string())).await.unwrap();
    }

    async fn wait_until(condition: impl Fn() -> bool) -> bool {
        for _ in 0..250 {
            if condition() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    #[tokio::test]
    async fn the_touchpad_moves_clicks_and_scrolls_the_mouse_while_its_there() {
        let w = world();
        let token = paired(&w);
        let mut socket = touchpad(serve_as(&w, lan()).await, Some(&token)).await.unwrap();

        for message in [json!({"type": "move", "dx": 12, "dy": -3, "t": 1000}), json!({"type": "click", "button": "left", "t": 1010}),
                        json!({"type": "click", "button": "right", "t": 1020}), json!({"type": "scroll", "notches": -2, "t": 1030}),
                        json!({"type": "teleport"}), json!({"type": "move", "dx": "far"})] {
            send(&mut socket, message).await;
        }
        assert!(wait_until(|| w.desk.done().len() == 4).await);
        assert!(w.desk.there.load(Ordering::SeqCst));
        drop(socket);

        assert!(wait_until(|| !w.desk.there.load(Ordering::SeqCst)).await);
        assert_eq!(w.desk.done(), ["move 12 -3", "click left", "click right", "scroll -2"]);
    }

    #[tokio::test]
    async fn bunched_moves_are_played_at_the_pace_they_happened() {
        let w = world();
        let mut socket = touchpad(serve_as(&w, local()).await, None).await.unwrap();

        for t in (0..100).step_by(20) {
            // sent together, though they happened 20ms apart
            send(&mut socket, json!({"type": "move", "dx": 1, "dy": 0, "t": t})).await;
        }
        assert!(wait_until(|| w.desk.done().len() == 5).await);

        let played: Vec<Instant> = w.desk.done.lock().unwrap().iter().map(|(_, at)| *at).collect();
        let gaps: Vec<u128> = played.windows(2).map(|pair| (pair[1] - pair[0]).as_millis()).collect();
        assert!(gaps.iter().all(|gap| (18..=30).contains(gap)), "{gaps:?}");
    }

    #[tokio::test]
    async fn the_touchpad_needs_a_paired_device() {
        let w = world();

        assert!(touchpad(serve_as(&w, lan()).await, Some("nope")).await.is_err());
        assert!(w.desk.done().is_empty());
    }

    #[tokio::test]
    async fn the_touchpad_says_why_there_is_no_mouse() {
        use futures_util::StreamExt;
        let w = world();
        *w.desk.error.lock().unwrap() = Some(libc::EACCES);
        let mut socket = touchpad(serve_as(&w, local()).await, None).await.unwrap();

        let closed = socket.next().await.unwrap().unwrap();

        let tokio_tungstenite::tungstenite::Message::Close(Some(frame)) = closed else { panic!("{closed:?}") };
        assert_eq!((u16::from(frame.code), frame.reason.as_str()), (1011, "Can't control the mouse: Permission denied"));
    }
}
