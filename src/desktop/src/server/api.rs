//! The local HTTPS API the hotkey, CLI, and agent use.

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
use crate::agent::Options;
use crate::server::commands::State as Run;
use crate::services::{Command, Services, Source, VoiceError};

type Shared = State<Arc<Services>>;

mod command;

use command::{CommandRequest, StopOnDrop, answered, max_turns, mcp_servers};

pub fn router(services: Arc<Services>) -> Router {
    Router::new()
        .route("/listen", post(listen).delete(stop_listening))
        .route("/voice", post(voice))
        .route("/command", post(command))
        .route("/command/{id}", get(command_status).delete(cancel_command))
        .route("/reset", post(reset))
        .route("/status", get(status))
        .route("/restart", post(restart))
        .route("/stop", post(stop))
        .route("/watch", post(watch))
        .route("/agents", get(agents))
        .route("/subtasks", post(subtask))
        .route("/subtasks/continue", post(continue_subtask))
        .fallback(|| async { error(StatusCode::NOT_FOUND, "Not Found") })
        .layer(middleware::from_fn(require_local))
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

fn is_local(ip: IpAddr) -> bool {
    ip.to_canonical() == IpAddr::from([127, 0, 0, 1]) || (ip.is_loopback() && ip.is_ipv6())
}

async fn require_local(request: Request, next: Next) -> Response {
    if is_local(peer(&request)) {
        return next.run(request).await;
    }
    error(StatusCode::FORBIDDEN, "Only from this machine").into_response()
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

/// A run waiting for a reply stops if its client gives up; a background run is followed by its id.
async fn command(State(s): Shared, request: Result<Json<CommandRequest>, JsonRejection>)
                 -> Result<Response, Refusal> {
    let request = body(request)?;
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
        if let Some(why) = reply.error {
            return Err(error(StatusCode::INTERNAL_SERVER_ERROR, &why));
        }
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
                Ok(reply) => match reply.error {
                    Some(why) => Run::Failed(why),
                    None => Run::Done(answered(&text, &reply, raw)),
                },
                Err(why) => Run::Failed(why.to_string()),
            });
        });
        return Ok((StatusCode::ACCEPTED, Json(json!({ "id": id }))).into_response());
    }
    let _stopped = StopOnDrop(stop.clone());
    let reply = tokio::spawn(async move { s.command(command, stop).await }).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "The command failed"))?;
    if let Some(why) = reply.error {
        return Err(error(StatusCode::INTERNAL_SERVER_ERROR, &why));
    }
    Ok(Json(answered(&text, &reply, raw)).into_response())
}

/// How the background command [id] is going.
async fn command_status(State(s): Shared, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    s.commands.get(&id).map(Json).ok_or_else(|| error(StatusCode::NOT_FOUND, "No such run"))
}

/// Stops the background command [id].
async fn cancel_command(State(s): Shared, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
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
/// that background command. The body is optional.
async fn stop(State(s): Shared, body: Bytes) -> Result<Json<Value>, Refusal> {
    let request: StopRequest = if body.trim_ascii().is_empty() { StopRequest::default() } else {
        serde_json::from_slice(&body).map_err(|e| error(StatusCode::UNPROCESSABLE_ENTITY, &e.to_string()))?
    };
    match request.id {
        Some(id) => cancel(&s, &id),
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

/// Starts Saambha over with new command-line flags (`saambha restart ...`), once it's idle.
async fn restart(State(s): Shared, request: Result<Json<RestartRequest>, JsonRejection>) -> Result<Json<Value>, Refusal> {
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
async fn watch(State(s): Shared, request: Result<Json<WatchRequest>, JsonRejection>)
               -> Result<Json<Value>, Refusal> {
    let request = body(request)?;
    let id = s.watch(&request.conversation, &request.command, request.cwd)
        .map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

/// The agents tasks can be handed to (`saambha agents`).
async fn agents(State(s): Shared) -> Result<Json<Value>, Refusal> {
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
async fn subtask(State(s): Shared, request: Result<Json<SubtaskRequest>, JsonRejection>)
                 -> Result<Json<Value>, Refusal> {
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
async fn continue_subtask(State(s): Shared, request: Result<Json<ContinueRequest>, JsonRejection>)
                          -> Result<Json<Value>, Refusal> {
    let request = body(request)?;
    s.continue_subtask(&request.conversation, filled(&request.text, "text")?).map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
    Ok(Json(json!({ "conversation": request.conversation })))
}

async fn status(State(s): Shared) -> Json<Value> {
    Json(json!({ "ok": true, "has_session": s.open.get().is_some() }))
}

#[cfg(test)]
pub mod tests;
