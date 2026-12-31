//! The local HTTPS API the hotkey, CLI, and agent use.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, Multipart, Path as Id, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::Notify;

use crate::runs::Unsteered;
use crate::server::commands::State as Run;
use crate::services::{Services, VoiceError};

type Shared = State<Arc<Services>>;

mod artifacts;
mod command;
mod conversations;
mod events;
mod harnesses;
pub(crate) mod request;
mod skills;
mod tasks;

use command::{CommandRequest, Shape, StopOnDrop, answered};
use request::body;

pub fn router(services: Arc<Services>) -> Router {
    Router::new()
        .route("/listen", post(listen).delete(stop_listening))
        .route("/voice", post(voice))
        .route("/commands", post(command))
        .route("/commands/{id}", get(command_status).delete(cancel_command))
        .route("/status", get(status))
        .route("/events", get(events::status))
        .route("/open", put(open).delete(close))
        .route("/restart", post(restart))
        .route("/stop", post(stop))
        .route("/waiting/{id}/steer", post(steer))
        .route("/waiting/{id}", delete(take_out))
        .route("/speech", patch(pause_speech).delete(stop_speech))
        .route("/conversations", get(conversations::list))
        .route("/conversations/{id}", get(conversations::get).delete(conversations::delete))
        .route("/conversations/{id}/stop", post(conversations::stop))
        .route("/conversations/{id}/branch", post(conversations::branch))
        .route("/conversations/{id}/compact", post(conversations::compact))
        .route("/conversations/{id}/picks", get(conversations::picks).patch(conversations::pick))
        .route("/conversations/{id}/exchanges", get(conversations::exchanges))
        .route("/conversations/{id}/exchanges/{exchange}/check", post(conversations::check))
        .route("/conversations/{id}/exchanges/{exchange}/choose", post(conversations::choose))
        .route("/conversations/{id}/exchanges/{exchange}/refill", post(conversations::refill))
        .route("/picks", patch(conversations::pick_new))
        .route("/watches", get(tasks::watches).post(tasks::watch))
        .route("/watches/{id}", delete(tasks::unwatch))
        .route("/tasks", get(tasks::list).post(tasks::create))
        .route("/tasks/{name}", get(tasks::get).patch(tasks::update).delete(tasks::delete))
        .route("/tasks/{name}/run", post(tasks::run))
        .route("/agents", get(harnesses::agents))
        .route("/harnesses", get(harnesses::list))
        .route("/harnesses/{name}/models", get(harnesses::models))
        .route("/harnesses/{name}/models/{model}", patch(harnesses::set_model))
        .route("/settings", get(harnesses::settings))
        .route("/preferences", get(harnesses::preferences).patch(harnesses::set_preferences))
        .route("/actions/{name}", post(skills::act))
        .route("/providers", get(skills::providers))
        .route("/providers/{name}", post(skills::provide))
        .route("/providers/{name}/stream", post(skills::stream))
        .route("/refs", get(skills::read_ref))
        .route("/refs/stream", get(skills::follow_ref))
        .route("/logs", get(skills::logs))
        .route("/logs/stream", get(skills::follow_logs))
        .route("/artifacts", get(artifacts::list))
        .route("/artifacts/{slug}", get(artifacts::get).put(artifacts::put).delete(artifacts::delete))
        .route("/artifacts/{slug}/refresh", post(artifacts::refresh))
        .route("/artifacts/{slug}/versions/{version}", get(artifacts::revision))
        .route("/artifacts/{slug}/versions/{version}/restore", post(artifacts::restore))
        .route("/artifacts/{slug}/chats", get(artifacts::chats).post(artifacts::add_chat))
        .route("/artifacts/{slug}/chats/selected", put(artifacts::select_chat))
        .fallback(|| async { error(StatusCode::NOT_FOUND, "Not Found") })
        .method_not_allowed_fallback(|| async { error(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed") })
        .layer(middleware::from_fn(require_local))
        .layer(middleware::from_fn(log_request))
        .with_state(services)
}

/// What [work] comes to, off the runtime's one thread, as it reads and writes files.
async fn blocking<T: Send + 'static>(services: Arc<Services>, work: impl FnOnce(&Services) -> T + Send + 'static) -> Result<T, Refusal> {
    tokio::task::spawn_blocking(move || work(&services)).await.map_err(|e| failed(&e.to_string()))
}

fn ok() -> Json<Value> {
    Json(json!({ "ok": true }))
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

fn failed(why: &str) -> Refusal {
    error(StatusCode::INTERNAL_SERVER_ERROR, why)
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

/// The hotkey started recording: cut off the narration and show that it's listening.
async fn listen(State(s): Shared) -> Json<Value> {
    s.listen(true);
    ok()
}

/// The hotkey stopped recording without anything to send.
async fn stop_listening(State(s): Shared) -> Json<Value> {
    s.listen(false);
    ok()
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
    let heard = tokio::spawn(async move { s.voice(&audio, &suffix).await }).await.map_err(|_| failed("The command failed"))?;
    match heard {
        Ok((text, reply)) => Ok(Json(json!({ "input": text, "text": reply.summary }))),
        Err(VoiceError::Unreadable) => Err(error(StatusCode::BAD_REQUEST, "Could not read the recording")),
        Err(VoiceError::Silent) => Err(error(StatusCode::BAD_REQUEST, "Could not transcribe audio")),
    }
}

/// A run waiting for a reply stops if its client gives up; a background run is followed by its id.
async fn command(State(s): Shared, request: Result<Json<CommandRequest>, JsonRejection>)
                 -> Result<Response, Refusal> {
    let refused = |why: String| error(StatusCode::BAD_REQUEST, &why);
    let request = body(request)?;
    let background = request.background;
    let command = s.prepare(request.command().map_err(refused)?).await.map_err(refused)?;
    let conversation = s.place(&command).await.map_err(|why| failed(&why))?;
    let shape = match s.team.task(&conversation) {
        Some(_) => Shape::Agent(conversation.clone()),
        None if command.raw => Shape::Raw,
        None => Shape::Reply,
    };
    let (text, stop) = (command.text.clone(), Arc::new(Notify::new()));
    if background {
        let id = s.commands.start(command.ui && command.parent.is_none(), stop.clone());
        let mut started = json!({ "id": id });
        if command.history || command.agent.is_some() {
            started["conversation"] = json!(conversation);
        }
        tokio::spawn(async move {
            let (parent, ui) = (command.parent.clone(), command.ui);
            let (runner, runs_in) = (s.clone(), conversation.clone());
            let run = tokio::spawn(async move { runner.command(command, &runs_in, stop).await }).await.map_err(|why| why.to_string());
            let finished = s.commands.finish(&id, match run.as_ref().map_err(Clone::clone).and_then(|outcome| answered(&text, outcome, shape)) {
                Ok(result) => Run::Done(result),
                Err(why) => Run::Failed(why),
            });
            if finished && let (Some(parent), Ok(outcome)) = (parent, run) {
                s.tell_parent(&parent, &conversation, &outcome, ui).await;
            }
        });
        return Ok((StatusCode::ACCEPTED, Json(started)).into_response());
    }
    let _stopped = StopOnDrop(stop.clone());
    let outcome = tokio::spawn(async move { s.command(command, &conversation, stop).await }).await.map_err(|_| failed("The command failed"))?;
    Ok(Json(answered(&text, &outcome, shape).map_err(|why| failed(&why))?).into_response())
}

/// How the background command [id] is going.
async fn command_status(State(s): Shared, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    s.commands.get(&id).map(Json).ok_or_else(|| error(StatusCode::NOT_FOUND, "No such run"))
}

/// Stops the background command [id].
async fn cancel_command(State(s): Shared, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    if s.commands.cancel(&id) { Ok(ok()) } else { Err(error(StatusCode::NOT_FOUND, "No such run")) }
}

#[derive(Deserialize)]
struct OpenRequest {
    conversation: String,
}

/// Has the next command carry on a conversation, which the chat shows.
async fn open(State(s): Shared, request: Result<Json<OpenRequest>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    let conversation = body(request)?.conversation;
    if conversation.trim().is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "conversation is empty"));
    }
    s.resume(conversation.trim());
    s.status.changed();
    Ok(ok())
}

/// Has the next command start a new conversation.
async fn close(State(s): Shared) -> Json<Value> {
    s.new_conversation();
    s.status.changed();
    ok()
}

/// Cancels the desktop's commands running (`saambha stop`), and any speech.
async fn stop(State(s): Shared) -> Json<Value> {
    s.commands.cancel_desktop();
    s.stop_commands();
    ok()
}

fn not_waiting() -> Refusal {
    error(StatusCode::NOT_FOUND, "No such message waiting")
}

/// Gives a waiting message to the run going on in its conversation.
async fn steer(State(s): Shared, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    match id.parse().map_err(|_| Unsteered::Unknown).and_then(|id| s.runs.steer(id)) {
        Ok(()) => Ok(ok()),
        Err(Unsteered::Unknown) => Err(not_waiting()),
        Err(Unsteered::Refused(why)) => Err(error(StatusCode::CONFLICT, why)),
    }
}

/// Takes a waiting message out before it runs.
async fn take_out(State(s): Shared, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    let said = id.parse().ok().and_then(|id| s.runs.take_out(id)).ok_or_else(not_waiting)?;
    Ok(Json(json!({ "ok": true, "said": said })))
}

#[derive(Deserialize)]
struct SpeechPatch {
    paused: bool,
}

async fn pause_speech(State(s): Shared, patch: Result<Json<SpeechPatch>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    s.speaker.pause(body(patch)?.paused);
    Ok(ok())
}

async fn stop_speech(State(s): Shared) -> Json<Value> {
    s.speaker.stop();
    ok()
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

async fn status(State(s): Shared) -> Json<Value> {
    Json(snapshot(&s))
}

/// What goes on now, what's open, and what a new conversation would run with.
fn snapshot(s: &Services) -> Value {
    let a = s.status.activity();
    let drafts: Map<String, Value> = a.drafts.iter().map(|(id, draft)| (id.clone(), json!({ "component": *draft.component, "saved": draft.saved() }))).collect();
    json!({
        "ok": true, "open": s.open.shown(), "new_picks": s.harnesses.picks(None), "listening": a.listening, "speaking": a.speaking,
        "model_cold": a.model_cold, "working": a.working, "drafts": drafts, "running": a.running, "waiting": a.waiting,
        "unsteerable": a.unsteerable, "watching": a.watching, "titled": a.titled, "artifacts": a.artifacts, "refreshed": a.refreshed,
        "changes": a.changes, "branch_failures": a.branch_failures,
    })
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

    /// A request as from [from]: its status and JSON reply.
    pub async fn call(w: &World, method: Method, path: &str, body: Option<Value>, from: IpAddr) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(path);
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

    pub async fn send(w: &World, method: Method, path: &str, body: Value) -> (StatusCode, Value) {
        call(w, method, path, Some(body), local()).await
    }

    pub async fn read(w: &World, path: &str) -> (StatusCode, Value) {
        call(w, Method::GET, path, None, local()).await
    }

    /// [method] [path] with no body.
    pub async fn ask(w: &World, method: Method, path: &str) -> (StatusCode, Value) {
        call(w, method, path, None, local()).await
    }

    async fn respond(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    fn remote() -> IpAddr {
        IpAddr::from([192, 168, 0, 12])
    }

    pub fn local() -> IpAddr {
        IpAddr::from([127, 0, 0, 1])
    }

    // API-2, CMD-5
    #[tokio::test]
    async fn non_local_requests_are_forbidden() {
        let w = world();
        for (method, path) in [
            (Method::POST, "/listen"), (Method::DELETE, "/listen"), (Method::POST, "/voice"),
            (Method::POST, "/commands"), (Method::GET, "/commands/run-1"), (Method::DELETE, "/commands/run-1"),
            (Method::GET, "/status"), (Method::GET, "/events"), (Method::PUT, "/open"), (Method::DELETE, "/open"), (Method::POST, "/restart"), (Method::POST, "/stop"),
            (Method::POST, "/waiting/1/steer"), (Method::DELETE, "/waiting/1"), (Method::PATCH, "/speech"), (Method::DELETE, "/speech"),
            (Method::GET, "/conversations"), (Method::GET, "/conversations/c1"), (Method::DELETE, "/conversations/c1"),
            (Method::POST, "/conversations/c1/stop"), (Method::POST, "/conversations/c1/branch"), (Method::POST, "/conversations/c1/compact"),
            (Method::GET, "/conversations/c1/picks"), (Method::PATCH, "/conversations/c1/picks"), (Method::GET, "/conversations/c1/exchanges"),
            (Method::POST, "/conversations/c1/exchanges/1/check"), (Method::POST, "/conversations/c1/exchanges/1/choose"), (Method::PATCH, "/picks"),
            (Method::POST, "/conversations/c1/exchanges/1/refill"), (Method::GET, "/providers"),
            (Method::GET, "/watches"), (Method::POST, "/watches"), (Method::DELETE, "/watches/1"),
            (Method::GET, "/tasks"), (Method::GET, "/tasks/a"), (Method::PATCH, "/tasks/a"), (Method::POST, "/tasks"), (Method::DELETE, "/tasks/a"), (Method::POST, "/tasks/a/run"),
            (Method::GET, "/agents"), (Method::GET, "/harnesses"), (Method::GET, "/harnesses/claude/models"), (Method::PATCH, "/harnesses/claude/models/haiku"),
            (Method::GET, "/settings"), (Method::GET, "/preferences"), (Method::PATCH, "/preferences"),
            (Method::POST, "/actions/a.b"), (Method::POST, "/providers/a.b"), (Method::GET, "/refs?path=/a"), (Method::GET, "/logs"),
            (Method::POST, "/providers/a.b/stream"), (Method::GET, "/refs/stream?path=/a"), (Method::GET, "/logs/stream"),
            (Method::GET, "/artifacts"), (Method::GET, "/artifacts/a"), (Method::PUT, "/artifacts/a"), (Method::DELETE, "/artifacts/a"),
            (Method::GET, "/artifacts/a/versions/1"), (Method::POST, "/artifacts/a/versions/1/restore"), (Method::POST, "/artifacts/a/refresh"),
            (Method::GET, "/artifacts/a/chats"), (Method::POST, "/artifacts/a/chats"), (Method::PUT, "/artifacts/a/chats/selected"),
            (Method::GET, "/docs"),
        ] {
            assert_eq!(call(&w, method.clone(), path, None, remote()).await.0, StatusCode::FORBIDDEN, "{method} {path}");
        }

        for (path, body) in [
            ("/restart", json!({"args": []})),
            ("/watches", json!({"command": "true", "conversation": "c1"})),
        ] {
            assert_eq!(call(&w, Method::POST, path, Some(body), remote()).await.0, StatusCode::FORBIDDEN, "POST {path}");
        }

        for (option, value) in [
            ("interrupt_speech", json!(false)), ("ui", json!(true)), ("history", json!(true)),
            ("raw", json!(false)), ("system_prompt", json!("x")), ("harness", json!("claude")),
            ("model", json!("haiku")), ("effort", json!("off")), ("max_turns", json!(1)),
            ("tools", json!([])), ("mcp_servers", json!({})), ("async", json!(false)),
            ("agent", json!("coder")), ("conversation", json!("c1")), ("parent", json!("p")), ("task", json!("jobs")),
        ] {
            let body = json!({"text": "hi", (option): value});
            assert_eq!(call(&w, Method::POST, "/commands", Some(body), remote()).await.0, StatusCode::FORBIDDEN, "{option}");
        }
        assert!(w.assistant.asked.lock().unwrap().is_empty() && w.claude.asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn this_machine_needs_no_token() {
        let w = world();

        assert_eq!(call(&w, Method::GET, "/status", None, local()).await.0, StatusCode::OK);
        assert_eq!(call(&w, Method::GET, "/status", None, "::ffff:127.0.0.1".parse().unwrap()).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_typed_command_is_marked_for_the_agent() {
        let w = world();

        call(&w, Method::POST, "/commands", Some(json!({"text": "hi", "speak": "none", "typed": true})), local()).await;

        assert_eq!(*w.assistant.asked.lock().unwrap(), ["[typed] hi"]);
    }

    #[tokio::test]
    async fn a_command_replies_and_speaks_on_the_desktop() {
        let w = world();

        let reply = call(&w, Method::POST, "/commands", Some(json!({"text": "  play music  "})), local()).await;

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

        let (_, reply) = call(&w, Method::POST, "/commands", Some(json!({"text": "merge or rebase"})), local()).await;

        assert_eq!(reply["text"], "Merge keeps both.");
        assert_eq!(reply["details"], "The long version.");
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

        call(&w, Method::POST, "/commands", Some(json!({"text": "hi"})), local()).await;
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 0); // under three quarters

        *w.assistant.context.lock().unwrap() = Some(Context { used: 800, window: 1000 });
        call(&w, Method::POST, "/commands", Some(json!({"text": "hi"})), local()).await;
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_reply_that_isnt_valid_goes_back_to_the_agent_with_why() {
        let w = world();
        *w.assistant.reply.lock().unwrap() = Some(r#"{"say":"Playing.","reply":{"type":"text","text":"Playing."}},"next":"Stop","branch":""}"#.into());

        let (_, reply) = call(&w, Method::POST, "/commands", Some(json!({"text": "hi"})), local()).await;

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
    async fn speak_none_returns_the_reply_without_speaking_it() {
        let w = world();

        let (_, reply) = call(&w, Method::POST, "/commands", Some(json!({"text": "play music", "speak": "none"})), local()).await;

        assert_eq!(reply["text"], "You said: play music");
        assert!(w.speaker.spoken.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_dot_shows_what_the_agent_is_doing_until_its_done() {
        let w = world();

        call(&w, Method::POST, "/commands", Some(json!({"text": "play music"})), local()).await;

        assert_eq!(*w.assistant.tasks.lock().unwrap(), [Some("Thinking".into()), Some("Running skill spotify".into())]);
        assert!(w.services.status.activity().working.is_empty());
    }

    #[tokio::test]
    async fn the_panel_shows_each_step_until_its_done_then_the_history_keeps_them() {
        let w = world();

        call(&w, Method::POST, "/commands", Some(json!({"text": "play music"})), local()).await;

        let step = |done| Step { note: false, command: None, what: "skill spotify".into(), done };
        assert_eq!(*w.assistant.steps.lock().unwrap(), [vec![step(false)], vec![step(true), Step { note: true, command: None, what: "You said: play music".into(), done: true }]]);
        assert_eq!(w.services.history.entries()[0].steps, ["skill spotify".into()]);
        assert!(w.services.status.activity().working.is_empty());
    }

    #[tokio::test]
    async fn an_empty_or_malformed_command_is_turned_away() {
        let w = world();

        assert_eq!(call(&w, Method::POST, "/commands", Some(json!({"text": "   "})), local()).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(call(&w, Method::POST, "/commands", Some(json!({})), local()).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(call(&w, Method::POST, "/commands", None, local()).await.0, StatusCode::UNPROCESSABLE_ENTITY);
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

        assert_eq!(call(&w, Method::POST, "/listen", None, local()).await.0, StatusCode::OK);
        assert!(w.services.status.activity().listening);
        assert_eq!(w.speaker.stops.load(Ordering::SeqCst), 1);

        assert_eq!(call(&w, Method::DELETE, "/listen", None, local()).await.0, StatusCode::OK);
        assert!(!w.services.status.activity().listening);
    }

    #[tokio::test]
    async fn a_restart_waits_for_every_run_to_finish() {
        let w = world();
        let (asking, other) = (w.services.runs.start("c1", true), w.services.runs.start("c2", true));

        let reply = call(&w, Method::POST, "/restart", Some(json!({"args": ["--prompt", "carry on"]})), local()).await;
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

        let reply = call(&w, Method::POST, "/commands", Some(json!({"text": "find jobs", "task": "job-search"})), local()).await;
        assert_eq!(reply.0, StatusCode::OK);
        assert!(w.assistant.asked.lock().unwrap()[0].ends_with("] find jobs"), "{:?}", w.assistant.asked.lock().unwrap());
        assert!(w.speaker.spoken.lock().unwrap().is_empty());
        assert!(w.services.history.entries().iter().any(|e| e.said == "find jobs" && e.automatic));

        let bad = call(&w, Method::POST, "/commands", Some(json!({"text": "x", "task": "../etc"})), local()).await;
        assert_eq!(bad.0, StatusCode::BAD_REQUEST);
    }

    // API-5, API-11
    #[tokio::test]
    async fn the_open_conversation_is_set_and_closed() {
        let w = world();
        let hi = || send(&w, Method::POST, "/commands", json!({"text": "hi", "speak": "none"}));
        let open = async || read(&w, "/status").await.1["open"].clone();
        assert_eq!(open().await, Value::Null);
        hi().await;
        assert_eq!(open().await, "conv-1");

        assert_eq!(call(&w, Method::DELETE, "/open", None, local()).await, (StatusCode::OK, json!({"ok": true})));
        assert_eq!(open().await, Value::Null);
        hi().await;
        assert_eq!(send(&w, Method::PUT, "/open", json!({"conversation": "conv-1"})).await, (StatusCode::OK, json!({"ok": true})));
        assert_eq!(open().await, "conv-1");
        hi().await;

        assert_eq!(*w.assistant.ran_in.lock().unwrap(), ["conv-1", "conv-2", "conv-1"]);
        assert_eq!(send(&w, Method::PUT, "/open", json!({"conversation": " "})).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(send(&w, Method::PUT, "/open", json!({})).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(open().await, "conv-1");
    }

    // API-11
    #[tokio::test]
    async fn the_status_of_an_idle_saambha_has_every_field() {
        let w = world();
        assert_eq!(read(&w, "/status").await, (StatusCode::OK, json!({
            "ok": true, "open": null, "new_picks": {"harness": "builtin", "model": "gemma4:e4b", "effort": "off"}, "listening": false, "speaking": false,
            "model_cold": null, "working": [], "drafts": {}, "running": [], "waiting": [], "unsteerable": {}, "watching": [], "titled": 0,
            "artifacts": 0, "refreshed": {}, "changes": 0, "branch_failures": 0,
        })));
    }

    // API-11, API-12
    #[tokio::test]
    async fn a_message_waiting_is_steered_with_or_taken_out() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        crate::services::fakes::start(&w, json!({"text": "one"})).await;
        soon(|| w.assistant.asked.lock().unwrap().len() == 1).await;
        crate::services::fakes::start(&w, json!({"text": "two"})).await;
        crate::services::fakes::start(&w, json!({"text": "three"})).await;
        soon(|| w.services.status.activity().waiting.len() == 2).await;

        let status = read(&w, "/status").await.1;
        assert_eq!((&status["running"], &status["working"][0]["conversation"]), (&json!(["conv-1"]), &json!("conv-1")));
        let waiting = |at: usize| status["waiting"][at].clone();
        assert_eq!((waiting(0)["conversation"].clone(), waiting(0)["said"].clone(), waiting(0)["given"].clone()), (json!("conv-1"), json!("two"), json!(false)));
        assert_eq!(call(&w, Method::DELETE, &format!("/waiting/{}", waiting(1)["id"]), None, local()).await, (StatusCode::OK, json!({"ok": true, "said": "three"})));
        let steer = format!("/waiting/{}/steer", waiting(0)["id"]);
        assert_eq!(call(&w, Method::POST, &steer, None, local()).await, (StatusCode::OK, json!({"ok": true})));
        assert_eq!(read(&w, "/status").await.1["waiting"][0]["given"], true);
        for id in ["99", "x"] {
            assert_eq!(call(&w, Method::DELETE, &format!("/waiting/{id}"), None, local()).await.0, StatusCode::NOT_FOUND);
            assert_eq!(call(&w, Method::POST, &format!("/waiting/{id}/steer"), None, local()).await.0, StatusCode::NOT_FOUND);
        }

        w.assistant.hold.notify_waiters();
        soon(|| w.services.history.entries().iter().all(|entry| !entry.reply.is_empty() || entry.said == "one")).await;
        assert!(!w.assistant.asked.lock().unwrap().iter().any(|asked| asked.contains("three")));
    }

    // API-12
    #[tokio::test]
    async fn speech_is_paused_resumed_and_stopped_leaving_the_runs() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        crate::services::fakes::start(&w, json!({"text": "hi", "interrupt_speech": false})).await;
        soon(|| w.assistant.asked.lock().unwrap().len() == 1).await;

        for paused in [true, false] {
            assert_eq!(send(&w, Method::PATCH, "/speech", json!({"paused": paused})).await, (StatusCode::OK, json!({"ok": true})));
        }
        assert_eq!(call(&w, Method::DELETE, "/speech", None, local()).await, (StatusCode::OK, json!({"ok": true})));

        assert_eq!((w.speaker.paused.lock().unwrap().clone(), w.speaker.stops.load(Ordering::SeqCst)), (vec![true, false], 1));
        assert_eq!(w.assistant.dropped.load(Ordering::SeqCst), 0);
        assert_eq!(send(&w, Method::PATCH, "/speech", json!({"paused": "no"})).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn an_earlier_conversation_is_carried_on() {
        let w = world();
        call(&w, Method::POST, "/commands", Some(json!({"text": "hi", "speak": "none"})), local()).await;

        w.services.resume("earlier");
        call(&w, Method::POST, "/commands", Some(json!({"text": "again", "speak": "none"})), local()).await;

        assert_eq!(*w.assistant.ran_in.lock().unwrap(), ["conv-1", "earlier"]);
    }

    #[tokio::test]
    async fn a_conversation_switched_to_another_harness_carries_on_there_with_its_chat() {
        let w = world();
        call(&w, Method::POST, "/commands", Some(json!({"text": "play Starboy", "speak": "none"})), local()).await;

        w.switch_harness("claude");
        call(&w, Method::POST, "/commands", Some(json!({"text": "louder", "speak": "none"})), local()).await;
        call(&w, Method::POST, "/commands", Some(json!({"text": "thanks", "speak": "none"})), local()).await;

        let asked = w.claude.asked.lock().unwrap().clone();
        assert!(asked[0].contains("User: play Starboy\nYou: You said: play Starboy\n"), "{asked:?}");
        assert!(asked[0].ends_with("The new message follows.]\n\nlouder"), "{asked:?}");
        assert_eq!(asked[1], "thanks"); // its own conversation from then on
        let entries = w.services.history.entries();
        assert!(entries.iter().all(|e| e.session == "conv-1"));
        assert_eq!(entries.iter().map(|e| e.said.as_str()).collect::<Vec<_>>(), ["play Starboy", "louder", "thanks"]);

        w.services.new_conversation();
        assert_eq!(w.shown_picks().harness, "builtin"); // default untouched
        w.services.resume("conv-1");
        assert_eq!(w.shown_picks().harness, "claude"); // the one it ran in last
    }

    #[tokio::test]
    async fn watch_validates_inputs() {
        let w = world();

        let (status, _) = call(&w, Method::POST, "/watches",
                               Some(json!({"command": "   ", "conversation": "c1"})), local()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, _) = call(&w, Method::POST, "/watches",
                               Some(json!({"command": "true", "conversation": ""})), local()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, body) = call(&w, Method::POST, "/watches",
                                  Some(json!({"command": "echo hi", "conversation": "c1"})), local()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["ok"], true);
        assert!(body["id"].as_u64().unwrap_or(0) > 0);
    }

    /// How often a test checks for what it waits for, and how long it waits.
    const WAIT_STEP: std::time::Duration = std::time::Duration::from_millis(20);
    const WAIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(4);

    /// Waits for [done], checked every WAIT_STEP, up to WAIT_LIMIT.
    pub async fn until<F: std::future::Future<Output = bool>>(mut done: impl FnMut() -> F) {
        let deadline = tokio::time::Instant::now() + WAIT_LIMIT;
        while !done().await {
            assert!(tokio::time::Instant::now() < deadline, "it never happened");
            tokio::time::sleep(WAIT_STEP).await;
        }
    }

    /// Waits for [done], as until does.
    pub async fn soon(done: impl Fn() -> bool) {
        until(|| std::future::ready(done())).await;
    }

    // CMD-1
    #[tokio::test]
    async fn a_run_kept_in_the_history_but_not_shown_carries_on_the_conversation() {
        let w = world();
        call(&w, Method::POST, "/commands", Some(json!({"text": "first", "speak": "none"})), local()).await;

        call(&w, Method::POST, "/commands", Some(json!({"text": "second", "ui": false, "speak": "none"})), local()).await;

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
            tokio::spawn(async move { http(address, "POST", "/commands", Some(body)).await })
        };

        let (first, second) = (send("one"), send("two"));
        soon(|| w.assistant.asked.lock().unwrap().len() == 2).await;
        w.assistant.hold.notify_waiters();

        assert_eq!((first.await.unwrap().0, second.await.unwrap().0), (200, 200));
        let ran_in = w.assistant.ran_in.lock().unwrap().clone();
        assert_ne!(ran_in[0], ran_in[1]);
    }

    // CMD-3
    #[tokio::test]
    async fn an_async_command_is_followed_by_its_id_until_its_done() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);

        let (status, started) = call(&w, Method::POST, "/commands", Some(json!({"text": "hi", "async": true, "raw": true, "history": false})), local()).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let id = started["id"].as_str().unwrap().to_string();
        let path = format!("/commands/{id}");
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;
        assert_eq!(call(&w, Method::GET, &path, None, local()).await, (StatusCode::OK, json!({"id": id, "status": "running"})));

        w.assistant.hold.notify_waiters();
        until(|| async { state(&w, &id).await == "done" }).await;
        let result = json!({"input": "hi", "text": r#"{"say":"You said: hi"}"#});
        assert_eq!(call(&w, Method::GET, &path, None, local()).await.1, json!({"id": id, "status": "done", "result": result}));
        assert_eq!(call(&w, Method::DELETE, &path, None, local()).await, (StatusCode::OK, json!({"ok": true})));
        assert_eq!(call(&w, Method::GET, &path, None, local()).await.1["status"], "done");
        assert_eq!(call(&w, Method::GET, "/commands/nope", None, local()).await.0, StatusCode::NOT_FOUND);
        assert_eq!(call(&w, Method::DELETE, "/commands/nope", None, local()).await.0, StatusCode::NOT_FOUND);
    }

    // CMD-3
    #[tokio::test]
    async fn cancelling_an_async_command_stops_its_run_at_once() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let (_, started) = call(&w, Method::POST, "/commands", Some(json!({"text": "hi", "async": true, "ui": false})), local()).await;
        let path = format!("/commands/{}", started["id"].as_str().unwrap());
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;

        assert_eq!(call(&w, Method::DELETE, &path, None, local()).await, (StatusCode::OK, json!({"ok": true})));

        soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 1).await;
        assert_eq!(call(&w, Method::GET, &path, None, local()).await.1["status"], "cancelled");
        assert_eq!(call(&w, Method::DELETE, &path, None, local()).await.0, StatusCode::OK);
    }

    // CMD-4
    #[tokio::test]
    async fn stop_stops_the_desktops_commands_only() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let start = |body: Value| call(&w, Method::POST, "/commands", Some(body), local());
        let hidden = start(json!({"text": "hidden", "async": true, "ui": false, "history": false})).await.1["id"].as_str().unwrap().to_string();
        let shown = start(json!({"text": "shown", "async": true, "speak": "none"})).await.1["id"].as_str().unwrap().to_string();
        soon(|| w.assistant.asked.lock().unwrap().len() == 2).await;

        assert_eq!(call(&w, Method::POST, "/stop", None, local()).await, (StatusCode::OK, json!({"ok": true})));
        soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 1).await;
        until(|| async { state(&w, &shown).await == "cancelled" }).await;
        assert_eq!(state(&w, &hidden).await, "running");
    }

    #[tokio::test]
    async fn harness_error_returns_500_for_sync_and_failed_for_async() {
        let w = world();
        *w.assistant.error.lock().unwrap() = Some("claude exited with code 1".into());
        assert_eq!(
            call(&w, Method::POST, "/commands", Some(json!({"text": "hi", "raw": true, "history": false, "ui": false, "speak": "none"})), local()).await,
            (StatusCode::INTERNAL_SERVER_ERROR, json!({"detail": "claude exited with code 1"}))
        );
        let (status, started) = call(&w, Method::POST, "/commands", Some(json!({"text": "hi", "async": true, "raw": true, "history": false, "ui": false, "speak": "none"})), local()).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let id = started["id"].as_str().unwrap();
        let path = format!("/commands/{id}");
        until(|| async { call(&w, Method::GET, &path, None, local()).await.1["status"] == "failed" }).await;
        assert_eq!(
            call(&w, Method::GET, &path, None, local()).await,
            (StatusCode::OK, json!({"id": id, "status": "failed", "error": "claude exited with code 1"}))
        );
    }

    /// How the background command [id] is going.
    async fn state(w: &World, id: &str) -> Value {
        call(w, Method::GET, &format!("/commands/{id}"), None, local()).await.1["status"].clone()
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
