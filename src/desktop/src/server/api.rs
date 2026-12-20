//! The HTTP API the phone and watch apps, the hotkey and the agent use, served over HTTPS.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::rejection::JsonRejection;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Multipart, Path as Id, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::agent::harnesses::Overrides;
use crate::agent::reply::Reply;
use crate::agent::{McpServer, Options};
use crate::server::auth::{Refused, bearer_token, is_local};
use crate::server::touchpad;
use crate::server::commands::State as Run;
use crate::services::{Command, Services, Source, VoiceError};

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
        .route("/command/{id}", get(command_status).delete(cancel_command))
        .route("/reset", post(reset))
        .route("/status", get(status))
        .route("/restart", post(restart))
        .route("/stop", post(stop))
        .route("/watch", post(watch))
        .route("/mouse", get(touchpad::touchpad))
        .route("/agents", get(agents))
        .route("/subtasks", post(subtask))
        .route("/subtasks/continue", post(continue_subtask))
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

// Commands run in a task of their own, so that what the dot shows of one is tidied up however it ends.
// A recording's carries on if the client gives up waiting; a command sent as text is stopped then.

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
    // The rest only from this machine (specs/command.md).
    interrupt_speech: Option<bool>,
    ui: Option<bool>,
    history: Option<bool>,
    raw: Option<bool>,
    #[serde(rename = "async")]
    background: Option<bool>,
    system_prompt: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    /// Checked here, so a wrong one is a 400 like the other options' wrong values.
    max_turns: Option<Value>,
    tools: Option<Vec<String>>,
    mcp_servers: Option<Value>,
}

impl CommandRequest {
    /// Whether it sets an option for this run only.
    fn overrides(&self) -> bool {
        self.system_prompt.is_some() || self.harness.is_some() || self.model.is_some() || self.effort.is_some()
            || self.max_turns.is_some() || self.tools.is_some() || self.mcp_servers.is_some()
    }

    /// Whether it sets anything only this machine may.
    fn local_only(&self) -> bool {
        self.overrides() || [self.interrupt_speech, self.ui, self.history, self.raw, self.background].iter().any(Option::is_some)
    }
}

/// A text command: from a client that does its own speech recognition (the apps), or from this machine
/// with options for how it's run (specs/command.md). One run while the client waits is stopped if it
/// gives up; one run in the background is followed by its id.
async fn command(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, request: Result<Json<CommandRequest>, JsonRejection>)
                 -> Result<Response, Refusal> {
    let request = body(request)?;
    if request.local_only() {
        only_here(from)?;
    }
    let text = request.text.trim().to_string();
    if text.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Empty command"));
    }
    let (raw, background) = (request.raw.unwrap_or(false), request.background.unwrap_or(false));
    let stop = Arc::new(Notify::new());
    if let Some(task) = request.task.clone() {
        if request.history == Some(false) || raw || background || request.overrides() {
            return Err(error(StatusCode::BAD_REQUEST, "A task runs in its own conversation, as its own agent: it takes no history, raw, async or per-run options"));
        }
        let _stopped = StopOnDrop(stop.clone());
        let reply = tokio::spawn(async move { s.run_task(&task, &text, stop).await }).await
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "The task failed"))?
            .map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
        return Ok(Json(answered(request.text.trim(), &reply, false)).into_response());
    }
    let command = Command {
        speak: request.speak.as_deref().unwrap_or("desktop") == "desktop",
        source: if request.typed { Source::Typed } else { Source::Spoken },
        interrupt_speech: request.interrupt_speech.unwrap_or(true),
        ui: request.ui.unwrap_or(true),
        history: request.history.unwrap_or(true),
        raw,
        options: Options {
            max_turns: max_turns(request.max_turns.as_ref()).map_err(|why| error(StatusCode::BAD_REQUEST, &why))?,
            mcp_servers: mcp_servers(request.mcp_servers.as_ref()).map_err(|why| error(StatusCode::BAD_REQUEST, &why))?,
            system_prompt: request.system_prompt,
            tools: request.tools,
            ..Options::default()
        },
        overrides: Overrides { harness: request.harness, model: request.model, effort: request.effort },
        text: text.clone(),
    };
    let command = s.prepare(command).await.map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
    if background {
        let id = s.commands.start(command.ui, stop.clone());
        let started = id.clone();
        tokio::spawn(async move {
            let runner = s.clone();
            let run = tokio::spawn(async move { runner.command(command, stop).await }).await;
            s.commands.finish(&started, match run {
                Ok(reply) => Run::Done(answered(&text, &reply, raw)),
                Err(why) => Run::Failed(why.to_string()),
            });
        });
        return Ok((StatusCode::ACCEPTED, Json(json!({ "id": id }))).into_response());
    }
    let _stopped = StopOnDrop(stop.clone());
    let reply = tokio::spawn(async move { s.command(command, stop).await }).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "The command failed"))?;
    Ok(Json(answered(&text, &reply, raw)).into_response())
}

/// Stops a run when the request waiting for it is dropped, as when its client gives up: once the run is
/// done, it stops nothing.
struct StopOnDrop(Arc<Notify>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

/// What a command [input] got as [reply]: only its text if [raw].
fn answered(input: &str, reply: &Reply, raw: bool) -> Value {
    if raw {
        return json!({ "input": input, "text": reply.summary });
    }
    json!({ "input": input, "text": reply.summary, "details": crate::agent::reply::as_text(&reply.details),
            "ui": crate::agent::reply::component(&reply.details), "next": reply.next })
}

/// The max_turns [given], if any: a whole number, at least 1.
fn max_turns(given: Option<&Value>) -> Result<Option<u32>, String> {
    given.map(|turns| turns.as_u64().filter(|&turns| turns >= 1).and_then(|turns| u32::try_from(turns).ok())
        .ok_or_else(|| format!("max_turns must be a whole number of at least 1, not {turns}"))).transpose()
}

/// The MCP servers [given], by name, if any.
fn mcp_servers(given: Option<&Value>) -> Result<BTreeMap<String, McpServer>, String> {
    let Some(given) = given else { return Ok(BTreeMap::new()) };
    let servers = given.as_object().ok_or("mcp_servers must map names to servers")?;
    servers.iter().map(|(name, spec)| mcp_server(name, spec).map(|server| (name.clone(), server)).map_err(|why| format!("The MCP server {name:?} {why}"))).collect()
}

/// The MCP server [spec] describes: a URL, with headers, or a command, with args and env.
fn mcp_server(name: &str, spec: &Value) -> Result<McpServer, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err("needs a name of letters, digits, _ and - only".into());
    }
    let spec = spec.as_object().ok_or("must be an object")?;
    let only = |keys: &[&str]| match spec.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(format!("has {key:?}, which it can't with {:?}", keys[0])),
        None => Ok(()),
    };
    let texts = |key: &str| -> Result<BTreeMap<String, String>, String> {
        let Some(given) = spec.get(key) else { return Ok(BTreeMap::new()) };
        given.as_object().and_then(|map| map.iter().map(|(name, value)| Some((name.clone(), value.as_str()?.to_string()))).collect())
            .ok_or_else(|| format!("needs {key} to map names to strings"))
    };
    match (spec.get("url"), spec.get("command")) {
        (Some(url), None) => {
            only(&["url", "headers"])?;
            let url = url.as_str().filter(|url| ["http://", "https://"].iter().any(|scheme| url.strip_prefix(scheme).is_some_and(|rest| !rest.is_empty())))
                .ok_or("needs an http(s) url")?;
            Ok(McpServer::Http { url: url.into(), headers: texts("headers")? })
        }
        (None, Some(command)) => {
            only(&["command", "args", "env"])?;
            let command = command.as_str().filter(|command| !command.trim().is_empty()).ok_or("needs a command to run")?;
            let args = match spec.get("args") {
                None => Vec::new(),
                Some(args) => args.as_array().and_then(|args| args.iter().map(|arg| arg.as_str().map(String::from)).collect())
                    .ok_or("needs args to be strings")?,
            };
            Ok(McpServer::Stdio { command: command.into(), args, env: texts("env")? })
        }
        _ => Err("needs either a url or a command".into()),
    }
}

/// How the background command [id] is going (only from this machine).
async fn command_status(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    only_here(from)?;
    s.commands.get(&id).map(Json).ok_or_else(|| error(StatusCode::NOT_FOUND, "No such run"))
}

/// Stops the background command [id] (only from this machine).
async fn cancel_command(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    only_here(from)?;
    cancel(&s, &id)
}

fn cancel(s: &Services, id: &str) -> Result<Json<Value>, Refusal> {
    if s.commands.cancel(id) { Ok(Json(json!({ "ok": true }))) } else { Err(error(StatusCode::NOT_FOUND, "No such run")) }
}

async fn reset(State(s): Shared) -> Json<Value> {
    s.new_conversation();
    Json(json!({ "ok": true, "message": "Session reset" }))
}

#[derive(Default, Deserialize)]
struct StopRequest {
    id: Option<String>,
}

/// Cancels the desktop's commands running (e.g. `saambha stop`), and any speech; or, given its id, only
/// that background command (only from this machine). The body is optional.
async fn stop(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, body: Bytes) -> Result<Json<Value>, Refusal> {
    let request: StopRequest = if body.trim_ascii().is_empty() { StopRequest::default() } else {
        serde_json::from_slice(&body).map_err(|e| error(StatusCode::UNPROCESSABLE_ENTITY, &e.to_string()))?
    };
    match request.id {
        Some(id) => {
            only_here(from)?;
            cancel(&s, &id)
        }
        None => {
            s.commands.cancel_shown();
            s.stop_commands();
            Ok(Json(json!({ "ok": true })))
        }
    }
}

#[derive(Deserialize)]
struct RestartRequest {
    #[serde(default)]
    args: Vec<String>,
}

/// Starts Saambha over with new command-line flags (`saambha restart ...`), once it's idle: only from
/// this machine.
async fn restart(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, request: Result<Json<RestartRequest>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    only_here(from)?;
    let args = body(request)?.args;
    tokio::spawn(async move { s.restart_when_idle(args).await });
    Ok(Json(json!({ "ok": true, "message": "Restarting once idle" })))
}

#[derive(Deserialize)]
struct WatchRequest {
    command: String,
    conversation: String,
    #[serde(default)]
    cwd: Option<std::path::PathBuf>,
}

/// Runs a shell command in the background and wakes its conversation when it finishes (`saambha watch`).
async fn watch(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, request: Result<Json<WatchRequest>, JsonRejection>)
               -> Result<Json<Value>, Refusal> {
    only_here(from)?;
    let request = body(request)?;
    let id = s.watch(&request.conversation, &request.command, request.cwd)
        .map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

/// Refused unless [from] is this machine: what only main Saambha, and the agents it runs, may do.
fn only_here(from: SocketAddr) -> Result<(), Refusal> {
    if crate::server::auth::is_local(from.ip()) { Ok(()) } else { Err(error(StatusCode::FORBIDDEN, "Only from this machine")) }
}

/// The agents tasks can be handed to (`saambha agents`).
async fn agents(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>) -> Result<Json<Value>, Refusal> {
    only_here(from)?;
    let agents = s.team.agents().map_err(|why| error(StatusCode::INTERNAL_SERVER_ERROR, &why))?;
    Ok(Json(json!(agents.iter().map(|a| json!({
        "name": a.definition.name, "description": a.definition.description, "repo": a.repo,
    })).collect::<Vec<_>>())))
}

#[derive(Deserialize)]
struct SubtaskRequest {
    text: String,
    /// The conversation it's for, told what the subtask replies.
    parent: String,
    agent: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    effort: Option<String>,
}

/// [text], unless it's blank.
fn filled<'a>(text: &'a str, what: &str) -> Result<&'a str, Refusal> {
    if text.trim().is_empty() { Err(error(StatusCode::BAD_REQUEST, &format!("{what} is empty"))) } else { Ok(text) }
}

/// Starts a subtask (`saambha subtask [--agent <name>] ... <task>`): its conversation, once it's made.
async fn subtask(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, request: Result<Json<SubtaskRequest>, JsonRejection>)
                 -> Result<Json<Value>, Refusal> {
    only_here(from)?;
    let request = body(request)?;
    let (text, parent) = (filled(&request.text, "text")?, filled(&request.parent, "parent")?);
    let overrides = Overrides { harness: request.harness, model: request.model, effort: request.effort };
    let conversation = s.subtask(parent, text, request.agent.as_deref(), &overrides).await.map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
    Ok(Json(json!({ "conversation": conversation })))
}

#[derive(Deserialize)]
struct ContinueRequest {
    conversation: String,
    text: String,
}

/// Carries a subtask on (`saambha continue <conversation> <text>`).
async fn continue_subtask(State(s): Shared, ConnectInfo(from): ConnectInfo<SocketAddr>, request: Result<Json<ContinueRequest>, JsonRejection>)
                          -> Result<Json<Value>, Refusal> {
    only_here(from)?;
    let request = body(request)?;
    s.continue_subtask(&request.conversation, filled(&request.text, "text")?).map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
    Ok(Json(json!({ "conversation": request.conversation })))
}

async fn status(State(s): Shared) -> Json<Value> {
    Json(json!({ "ok": true, "has_session": s.open.get().is_some() }))
}

#[cfg(test)]
pub mod tests {
    use std::sync::atomic::Ordering;

    use axum::body::Body;
    use axum::http::Method;
    use tokio::net::TcpListener;
    use tower::ServiceExt;

    use super::*;
    use crate::agent::Context;
    use crate::server::https::serve_connection;
    use crate::services::fakes::{World, world};
    use crate::status::Step;

    const LAN: [u8; 4] = [192, 168, 0, 12];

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

    pub fn lan() -> IpAddr {
        IpAddr::from(LAN)
    }

    pub fn local() -> IpAddr {
        IpAddr::from([127, 0, 0, 1])
    }

    /// A device on the LAN, paired: its token.
    pub fn paired(w: &World) -> String {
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
        assert_eq!(history[0].session, "conv-1"); // the conversation it's in, new as it was sent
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
    async fn a_reply_that_isnt_valid_goes_back_to_the_agent_with_why() {
        let w = world();
        *w.assistant.reply.lock().unwrap() = Some(r#"{"say":"Playing.","reply":{"type":"text","text":"Playing."}},"next":"Stop","branch":""}"#.into());

        let (_, reply) = call(&w, Method::POST, "/command", Some(json!({"text": "hi"})), local(), None).await;

        let asked = w.assistant.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 3); // the command, then twice told what's wrong
        assert!(asked[1].contains("couldn't be shown: it isn't a valid reply"), "{}", asked[1]);
        let message = "I couldn't display the agent's reply.";
        assert_eq!(reply, json!({"input": "hi", "text": message, "details": "", "ui": null, "next": ""}));
        assert_eq!(*w.speaker.spoken.lock().unwrap(), [message]);
        let history = w.services.history.entries();
        assert_eq!(history[0].reply, message);
        assert!(history[0].details.is_empty());
    }

    #[tokio::test]
    async fn a_command_for_the_phone_isnt_spoken_on_the_desktop() {
        let w = world();

        let (_, reply) = call(&w, Method::POST, "/command", Some(json!({"text": "play music", "speak": "none"})), local(), None).await;

        assert_eq!(reply["text"], "You said: play music");
        assert!(w.speaker.spoken.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_dot_shows_what_the_agent_is_doing_until_its_done() {
        let w = world();

        call(&w, Method::POST, "/command", Some(json!({"text": "play music"})), local(), None).await;

        assert_eq!(*w.assistant.tasks.lock().unwrap(), [Some("Thinking".into()), Some("Running skill spotify".into())]);
        assert!(w.services.status.activity().working.is_empty());
    }

    #[tokio::test]
    async fn the_panel_shows_each_step_until_its_done_then_the_history_keeps_them() {
        let w = world();

        call(&w, Method::POST, "/command", Some(json!({"text": "play music"})), local(), None).await;

        let step = |done| Step { what: "skill spotify".into(), done };
        assert_eq!(*w.assistant.steps.lock().unwrap(), [vec![step(false)], vec![step(true)]]);
        assert_eq!(w.services.history.entries()[0].steps, ["skill spotify"]);
        assert!(w.services.status.activity().working.is_empty());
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
    async fn a_restart_waits_for_every_run_to_finish() {
        let w = world();
        let (asking, other) = (w.services.runs.start("c1", true), w.services.runs.start("c2", true));

        let reply = call(&w, Method::POST, "/restart", Some(json!({"args": ["--prompt", "carry on"]})), local(), None).await;
        assert_eq!(reply.0, StatusCode::OK);
        drop(asking);
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        assert!(w.restarts.lock().unwrap().is_empty()); // another conversation's command still runs

        drop(other);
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

    // SUBTASK-1, SUBTASK-3, SUBTASK-4, SUBTASK-6
    #[tokio::test]
    async fn agents_are_listed_given_subtasks_and_carried_on_from_this_machine_only() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        let token = paired(&w);

        let (status, listed) = call(&w, Method::GET, "/agents", None, local(), None).await;
        assert_eq!((status, &listed[0]["name"], &listed[0]["description"]), (StatusCode::OK, &json!("saambha-code"), &json!("Codes")));
        let (status, started) = call(&w, Method::POST, "/subtasks", Some(json!({"agent": "saambha-code", "text": "Code", "parent": "p"})), local(), None).await;
        assert_eq!(status, StatusCode::OK);
        let task = started["conversation"].as_str().unwrap();
        assert!(w.services.team.task(task).is_some());
        let (status, _) = call(&w, Method::POST, "/subtasks/continue", Some(json!({"conversation": task, "text": "More"})), local(), None).await;
        assert_eq!(status, StatusCode::OK);

        assert_eq!(call(&w, Method::GET, "/agents", None, lan(), Some(&token)).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call(&w, Method::POST, "/subtasks", Some(json!({"text": "Code", "parent": "p"})), lan(), Some(&token)).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call(&w, Method::POST, "/subtasks/continue", Some(json!({"conversation": task, "text": "More"})), lan(), Some(&token)).await.0, StatusCode::FORBIDDEN);
    }

    // SUBTASK-2, SUBTASK-4, SUBTASK-6
    #[tokio::test]
    async fn plain_subtasks_start_with_their_picks_and_carry_on() {
        let w = world();
        let (status, started) = call(&w, Method::POST, "/subtasks", Some(json!({"text": "Look it up", "parent": "p", "harness": "claude"})), local(), None).await;
        assert_eq!(status, StatusCode::OK);
        let subtask = started["conversation"].as_str().unwrap();
        assert_eq!(w.services.harnesses.picks_for(subtask).harness, "claude");
        assert_eq!(w.services.subtasks.parent(subtask).as_deref(), Some("p"));
        let (status, _) = call(&w, Method::POST, "/subtasks/continue", Some(json!({"conversation": subtask, "text": "More"})), local(), None).await;
        assert_eq!(status, StatusCode::OK);
    }

    // SUBTASK-3, SUBTASK-6
    #[tokio::test]
    async fn subtask_mistakes_say_what_is_wrong() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));

        let (status, reply) = call(&w, Method::POST, "/subtasks", Some(json!({"agent": "coder", "text": "Code", "parent": "p"})), local(), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(reply["detail"].as_str().unwrap().contains("no agent \"coder\""));
        for wrong in [json!({"agent": "saambha-code", "text": "Code", "parent": "p", "harness": "claude"}),
                      json!({"agent": "saambha-code", "text": "Code", "parent": "p", "effort": "low"}),
                      json!({"text": "Code", "parent": "p", "harness": "nope"}),
                      json!({"text": "Code", "parent": "p", "model": "nope"}),
                      json!({"text": "Code", "parent": "p", "effort": "nope"}),
                      json!({"text": " ", "parent": "p"}),
                      json!({"text": "Code", "parent": ""}),
                      json!({"conversation": "none", "text": "More"})] {
            let path = if wrong.get("conversation").is_some() { "/subtasks/continue" } else { "/subtasks" };
            assert_eq!(call(&w, Method::POST, path, Some(wrong.clone()), local(), None).await.0, StatusCode::BAD_REQUEST, "{wrong}");
        }
        assert_eq!(call(&w, Method::POST, "/subtasks", Some(json!({"text": "Code"})), local(), None).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(w.services.subtasks.parents().is_empty());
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
        call(&w, Method::POST, "/command", Some(json!({"text": "again", "speak": "none"})), local(), None).await;

        assert_eq!(*w.assistant.ran_in.lock().unwrap(), ["conv-1", "earlier"]);
    }

    #[tokio::test]
    async fn a_conversation_switched_to_another_harness_carries_on_there_with_its_chat() {
        let w = world();
        call(&w, Method::POST, "/command", Some(json!({"text": "play Starboy", "speak": "none"})), local(), None).await;

        w.services.switch_harness("claude");
        call(&w, Method::POST, "/command", Some(json!({"text": "louder", "speak": "none"})), local(), None).await;
        call(&w, Method::POST, "/command", Some(json!({"text": "thanks", "speak": "none"})), local(), None).await;

        let asked = w.claude.asked.lock().unwrap().clone();
        assert!(asked[0].contains("User: play Starboy\nYou: You said: play Starboy\n"), "{asked:?}");
        assert!(asked[0].ends_with("The new message follows.]\n\nlouder"), "{asked:?}");
        assert_eq!(asked[1], "thanks"); // its own conversation from then on
        let entries = w.services.history.entries();
        assert!(entries.iter().all(|e| e.session == "conv-1"));
        assert_eq!(entries.iter().map(|e| e.said.as_str()).collect::<Vec<_>>(), ["play Starboy", "louder", "thanks"]);

        w.services.new_conversation();
        assert_eq!(w.services.shown_picks().harness, "builtin"); // default untouched
        w.services.resume("conv-1");
        assert_eq!(w.services.shown_picks().harness, "claude"); // the one it ran in last
    }

    #[tokio::test]
    async fn watch_is_local_only_and_validates_inputs() {
        let w = world();
        let token = paired(&w);

        let (status, _) = call(&w, Method::POST, "/watch",
                               Some(json!({"command": "true", "conversation": "c1"})),
                               lan(), Some(&token)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _) = call(&w, Method::POST, "/watch",
                               Some(json!({"command": "   ", "conversation": "c1"})), local(), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, _) = call(&w, Method::POST, "/watch",
                               Some(json!({"command": "true", "conversation": ""})), local(), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, body) = call(&w, Method::POST, "/watch",
                                  Some(json!({"command": "echo hi", "conversation": "c1"})), local(), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["ok"], true);
        assert!(body["id"].as_u64().unwrap_or(0) > 0);
    }

    /// How often a test checks for what it waits for, and how long it waits.
    const WAIT_STEP: std::time::Duration = std::time::Duration::from_millis(20);
    const WAIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(4);

    /// Waits for [done], checked every WAIT_STEP, up to WAIT_LIMIT.
    async fn until<F: std::future::Future<Output = bool>>(mut done: impl FnMut() -> F) {
        let deadline = tokio::time::Instant::now() + WAIT_LIMIT;
        while !done().await {
            assert!(tokio::time::Instant::now() < deadline, "it never happened");
            tokio::time::sleep(WAIT_STEP).await;
        }
    }

    /// Waits for [done], as until does.
    async fn soon(done: impl Fn() -> bool) {
        until(|| std::future::ready(done())).await;
    }

    // CMD-1
    #[tokio::test]
    async fn a_raw_run_without_history_answers_in_plain_text_and_leaves_the_history_and_the_dot_be() {
        let w = world();

        let request = json!({"text": " hi ", "raw": true, "history": false, "ui": false, "interrupt_speech": false, "speak": "none"});
        let reply = call(&w, Method::POST, "/command", Some(request), local(), None).await;

        assert_eq!(reply, (StatusCode::OK, json!({"input": "hi", "text": r#"{"say":"You said: hi"}"#})));
        assert_eq!(*w.assistant.asked.lock().unwrap(), ["hi"]); // not marked for Saambha's prompt
        let options = w.assistant.options.lock().unwrap()[0].clone();
        assert!(options.raw && options.ephemeral && options.picks.is_none());
        assert!(w.services.history.entries().is_empty());
        assert_eq!(w.services.open.get(), None);
        assert!(w.assistant.tasks.lock().unwrap().iter().all(Option::is_none)); // the dot showed nothing
        assert!(w.assistant.steps.lock().unwrap().iter().all(Vec::is_empty));
        assert_eq!(w.speaker.stops.load(Ordering::SeqCst), 0);
    }

    // CMD-1
    #[tokio::test]
    async fn a_run_kept_in_the_history_but_not_shown_carries_on_the_conversation() {
        let w = world();
        call(&w, Method::POST, "/command", Some(json!({"text": "first", "speak": "none"})), local(), None).await;

        call(&w, Method::POST, "/command", Some(json!({"text": "second", "ui": false, "speak": "none"})), local(), None).await;

        assert_eq!(*w.assistant.ran_in.lock().unwrap(), ["conv-1", "conv-1"]);
        assert_eq!(w.services.history.entries().len(), 2);
        assert_eq!(w.assistant.tasks.lock().unwrap()[2..], [None, None]);
        assert!(!w.assistant.options.lock().unwrap()[1].ephemeral);
    }

    // CMD-1
    #[tokio::test]
    async fn runs_without_history_run_beside_each_other_each_on_its_own() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let address = serve_as(&w, local()).await;
        let send = |text: &str| {
            let body = json!({"text": text, "history": false, "speak": "none"});
            tokio::spawn(async move { http(address, "POST", "/command", Some(body)).await })
        };

        let (first, second) = (send("one"), send("two"));
        soon(|| w.assistant.asked.lock().unwrap().len() == 2).await;
        w.assistant.hold.notify_waiters();

        assert_eq!((first.await.unwrap().0, second.await.unwrap().0), (200, 200));
        let ran_in = w.assistant.ran_in.lock().unwrap().clone();
        assert_ne!(ran_in[0], ran_in[1]);
    }

    // CMD-2
    #[tokio::test]
    async fn overrides_apply_to_the_run_only() {
        let w = world();
        let request = json!({"text": "hi", "history": false, "harness": "claude", "system_prompt": "Be terse.", "max_turns": 3,
                             "tools": [], "mcp_servers": {"files": {"command": "mcp-files", "args": ["--ro"]}, "web": {"url": "https://mcp.example/x", "headers": {"A": "b"}}}});

        assert_eq!(call(&w, Method::POST, "/command", Some(request), local(), None).await.0, StatusCode::OK);

        let options = w.claude.options.lock().unwrap()[0].clone();
        assert_eq!(options.picks.map(|p| (p.harness, p.model)), Some(("claude".to_string(), "haiku".to_string())));
        assert_eq!((options.system_prompt.as_deref(), options.max_turns, options.tools), (Some("Be terse."), Some(3), Some(vec![])));
        assert_eq!(options.mcp_servers["files"], McpServer::Stdio { command: "mcp-files".into(), args: vec!["--ro".into()], env: BTreeMap::new() });
        assert_eq!(options.mcp_servers["web"], McpServer::Http { url: "https://mcp.example/x".into(), headers: BTreeMap::from([("A".into(), "b".into())]) });
        assert!(w.assistant.asked.lock().unwrap().is_empty());
        assert!(!w.dir.path().join("preferences.json").exists());
    }

    // CMD-2, CMD-5
    #[tokio::test]
    async fn wrong_options_and_what_the_harness_cant_do_are_turned_away() {
        let w = world();
        w.claude.unsupported.lock().unwrap().push("max_turns");
        for wrong in [json!({"harness": "nope"}), json!({"model": "nope"}), json!({"effort": "nope"}), json!({"harness": "claude", "effort": "off"}),
                      json!({"max_turns": 0}), json!({"max_turns": -1}), json!({"max_turns": "3"}),
                      json!({"mcp_servers": []}), json!({"mcp_servers": {"x": {}}}), json!({"mcp_servers": {"x": {"url": "ftp://a"}}}),
                      json!({"mcp_servers": {"x": {"url": "https://a", "command": "b"}}}), json!({"mcp_servers": {"x": {"command": ""}}}),
                      json!({"mcp_servers": {"x": {"command": "a", "args": [1]}}}), json!({"mcp_servers": {"x": {"url": "https://a", "headers": {"A": 1}}}}),
                      json!({"mcp_servers": {"x y": {"command": "a"}}}),
                      json!({"task": "job-search", "history": false}), json!({"task": "job-search", "raw": true}),
                      json!({"task": "job-search", "async": true}), json!({"task": "job-search", "model": "haiku"})] {
            let mut request = wrong.clone();
            request["text"] = json!("hi");
            assert_eq!(call(&w, Method::POST, "/command", Some(request), local(), None).await.0, StatusCode::BAD_REQUEST, "{wrong}");
        }
        let (status, reply) = call(&w, Method::POST, "/command", Some(json!({"text": "hi", "harness": "claude", "max_turns": 2})), local(), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(reply["detail"].as_str().unwrap().contains("max_turns"), "{reply}");
        assert!(w.assistant.asked.lock().unwrap().is_empty() && w.claude.asked.lock().unwrap().is_empty());
    }

    // CMD-5
    #[tokio::test]
    async fn the_options_are_for_this_machine_only() {
        let w = world();
        let token = paired(&w);
        for option in [json!({"ui": true}), json!({"interrupt_speech": false}), json!({"history": true}), json!({"raw": false}), json!({"async": false}),
                       json!({"system_prompt": "x"}), json!({"harness": "claude"}), json!({"model": "haiku"}), json!({"effort": "off"}),
                       json!({"max_turns": 1}), json!({"tools": []}), json!({"mcp_servers": {}})] {
            let mut request = option.clone();
            request["text"] = json!("hi");
            assert_eq!(call(&w, Method::POST, "/command", Some(request.clone()), lan(), Some(&token)).await.0, StatusCode::FORBIDDEN, "{option}");
            assert_eq!(call(&w, Method::POST, "/command", Some(request), lan(), None).await.0, StatusCode::UNAUTHORIZED, "{option}");
        }
        assert_eq!(call(&w, Method::GET, "/command/run-1", None, lan(), Some(&token)).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call(&w, Method::DELETE, "/command/run-1", None, lan(), Some(&token)).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call(&w, Method::POST, "/stop", Some(json!({"id": "run-1"})), lan(), Some(&token)).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call(&w, Method::POST, "/stop", None, lan(), Some(&token)).await.0, StatusCode::OK);
        assert!(w.assistant.asked.lock().unwrap().is_empty());
    }

    // CMD-3
    #[tokio::test]
    async fn an_async_command_is_followed_by_its_id_until_its_done() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);

        let (status, started) = call(&w, Method::POST, "/command", Some(json!({"text": "hi", "async": true, "raw": true, "history": false})), local(), None).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let id = started["id"].as_str().unwrap().to_string();
        let path = format!("/command/{id}");
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;
        assert_eq!(call(&w, Method::GET, &path, None, local(), None).await, (StatusCode::OK, json!({"id": id, "status": "running"})));

        w.assistant.hold.notify_waiters();
        until(|| async { state(&w, &id).await == "done" }).await;
        let result = json!({"input": "hi", "text": r#"{"say":"You said: hi"}"#});
        assert_eq!(call(&w, Method::GET, &path, None, local(), None).await.1, json!({"id": id, "status": "done", "result": result}));
        assert_eq!(call(&w, Method::DELETE, &path, None, local(), None).await, (StatusCode::OK, json!({"ok": true})));
        assert_eq!(call(&w, Method::GET, &path, None, local(), None).await.1["status"], "done");
        assert_eq!(call(&w, Method::GET, "/command/nope", None, local(), None).await.0, StatusCode::NOT_FOUND);
        assert_eq!(call(&w, Method::DELETE, "/command/nope", None, local(), None).await.0, StatusCode::NOT_FOUND);
    }

    // CMD-3
    #[tokio::test]
    async fn cancelling_an_async_command_stops_its_run_at_once() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let (_, started) = call(&w, Method::POST, "/command", Some(json!({"text": "hi", "async": true, "ui": false})), local(), None).await;
        let path = format!("/command/{}", started["id"].as_str().unwrap());
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;

        assert_eq!(call(&w, Method::DELETE, &path, None, local(), None).await, (StatusCode::OK, json!({"ok": true})));

        soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 1).await;
        assert_eq!(call(&w, Method::GET, &path, None, local(), None).await.1["status"], "cancelled");
        assert_eq!(call(&w, Method::DELETE, &path, None, local(), None).await.0, StatusCode::OK);
    }

    // CMD-3
    #[tokio::test]
    async fn a_client_that_gives_up_on_a_command_stops_its_run() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let address = serve_as(&w, local()).await;
        let mut tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        let body = json!({"text": "hi", "speak": "none"}).to_string();
        let request = format!("POST /command HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        tokio::io::AsyncWriteExt::write_all(&mut tcp, request.as_bytes()).await.unwrap();
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;

        drop(tcp);

        soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 1).await;
        soon(|| w.services.history.entries().first().is_some_and(|e| e.reply == "Stopped.")).await;
    }

    // CMD-4
    #[tokio::test]
    async fn stop_stops_the_desktops_commands_and_given_an_id_only_that_run() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let start = |body: Value| call(&w, Method::POST, "/command", Some(body), local(), None);
        let hidden = start(json!({"text": "hidden", "async": true, "ui": false, "history": false})).await.1["id"].as_str().unwrap().to_string();
        let other = start(json!({"text": "other", "async": true, "ui": false, "history": false})).await.1["id"].as_str().unwrap().to_string();
        let shown = start(json!({"text": "shown", "async": true, "speak": "none"})).await.1["id"].as_str().unwrap().to_string();
        soon(|| w.assistant.asked.lock().unwrap().len() == 3).await;

        assert_eq!(call(&w, Method::POST, "/stop", None, local(), None).await, (StatusCode::OK, json!({"ok": true})));
        soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 1).await;
        until(|| async { state(&w, &shown).await == "cancelled" }).await;
        assert_eq!((state(&w, &hidden).await, state(&w, &other).await), (json!("running"), json!("running")));

        assert_eq!(call(&w, Method::POST, "/stop", Some(json!({"id": hidden})), local(), None).await, (StatusCode::OK, json!({"ok": true})));
        soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 2).await;
        assert_eq!((state(&w, &hidden).await, state(&w, &other).await), (json!("cancelled"), json!("running")));
        assert_eq!(call(&w, Method::POST, "/stop", Some(json!({"id": "nope"})), local(), None).await.0, StatusCode::NOT_FOUND);
    }

    /// How the background command [id] is going.
    async fn state(w: &World, id: &str) -> Value {
        call(w, Method::GET, &format!("/command/{id}"), None, local(), None).await.1["status"].clone()
    }

    /// Sends [method] [path] with [body] to the API at [address]: the status and the body.
    async fn http(address: SocketAddr, method: &str, path: &str, body: Option<Value>) -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let request = format!("{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        tcp.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        tcp.read_to_string(&mut response).await.unwrap();
        let status = response.split(' ').nth(1).unwrap().parse().unwrap();
        (status, response.split_once("\r\n\r\n").map(|(_, body)| body.to_string()).unwrap_or_default())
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
}
