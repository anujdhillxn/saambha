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

async fn respond(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

pub fn local() -> IpAddr {
    IpAddr::from([127, 0, 0, 1])
}

// API-2, CMD-5
#[tokio::test]
async fn non_local_requests_are_forbidden() {
    let w = world();
    let remote = IpAddr::from([192, 168, 0, 12]);
    for (method, path) in [
        (Method::POST, "/listen"), (Method::DELETE, "/listen"), (Method::POST, "/voice"),
        (Method::POST, "/command"), (Method::GET, "/command/run-1"), (Method::DELETE, "/command/run-1"),
        (Method::POST, "/reset"), (Method::GET, "/status"), (Method::POST, "/restart"),
        (Method::POST, "/stop"), (Method::POST, "/watch"), (Method::GET, "/agents"),
        (Method::POST, "/subtasks"), (Method::POST, "/subtasks/continue"), (Method::GET, "/docs"),
    ] {
        assert_eq!(call(&w, method.clone(), path, None, remote).await.0, StatusCode::FORBIDDEN, "{method} {path}");
    }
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

    call(&w, Method::POST, "/command", Some(json!({"text": "hi", "speak": "none", "typed": true})), local()).await;

    assert_eq!(*w.assistant.asked.lock().unwrap(), ["[typed] hi"]);
}

#[tokio::test]
async fn a_command_replies_and_speaks_on_the_desktop() {
    let w = world();

    let reply = call(&w, Method::POST, "/command", Some(json!({"text": "  play music  "})), local()).await;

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

    let (_, reply) = call(&w, Method::POST, "/command", Some(json!({"text": "merge or rebase"})), local()).await;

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

    call(&w, Method::POST, "/command", Some(json!({"text": "hi"})), local()).await;
    assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 0); // under three quarters

    *w.assistant.context.lock().unwrap() = Some(Context { used: 800, window: 1000 });
    call(&w, Method::POST, "/command", Some(json!({"text": "hi"})), local()).await;
    assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_reply_that_isnt_valid_goes_back_to_the_agent_with_why() {
    let w = world();
    *w.assistant.reply.lock().unwrap() = Some(r#"{"say":"Playing.","reply":{"type":"text","text":"Playing."}},"next":"Stop","branch":""}"#.into());

    let (_, reply) = call(&w, Method::POST, "/command", Some(json!({"text": "hi"})), local()).await;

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

    let (_, reply) = call(&w, Method::POST, "/command", Some(json!({"text": "play music", "speak": "none"})), local()).await;

    assert_eq!(reply["text"], "You said: play music");
    assert!(w.speaker.spoken.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_dot_shows_what_the_agent_is_doing_until_its_done() {
    let w = world();

    call(&w, Method::POST, "/command", Some(json!({"text": "play music"})), local()).await;

    assert_eq!(*w.assistant.tasks.lock().unwrap(), [Some("Thinking".into()), Some("Running skill spotify".into())]);
    assert!(w.services.status.activity().working.is_empty());
}

#[tokio::test]
async fn the_panel_shows_each_step_until_its_done_then_the_history_keeps_them() {
    let w = world();

    call(&w, Method::POST, "/command", Some(json!({"text": "play music"})), local()).await;

    let step = |done| Step { what: "skill spotify".into(), done };
    assert_eq!(*w.assistant.steps.lock().unwrap(), [vec![step(false)], vec![step(true)]]);
    assert_eq!(w.services.history.entries()[0].steps, ["skill spotify"]);
    assert!(w.services.status.activity().working.is_empty());
}

#[tokio::test]
async fn an_empty_or_malformed_command_is_turned_away() {
    let w = world();

    assert_eq!(call(&w, Method::POST, "/command", Some(json!({"text": "   "})), local()).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(call(&w, Method::POST, "/command", Some(json!({})), local()).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(call(&w, Method::POST, "/command", None, local()).await.0, StatusCode::UNPROCESSABLE_ENTITY);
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

    let reply = call(&w, Method::POST, "/command", Some(json!({"text": "find jobs", "task": "job-search"})), local()).await;
    assert_eq!(reply.0, StatusCode::OK);
    assert!(w.assistant.asked.lock().unwrap()[0].ends_with("] find jobs"), "{:?}", w.assistant.asked.lock().unwrap());
    assert!(w.speaker.spoken.lock().unwrap().is_empty());
    assert!(w.services.history.entries().iter().any(|e| e.said == "find jobs" && e.automatic));

    let bad = call(&w, Method::POST, "/command", Some(json!({"text": "x", "task": "../etc"})), local()).await;
    assert_eq!(bad.0, StatusCode::BAD_REQUEST);
}

// SUBTASK-1, SUBTASK-3, SUBTASK-4, SUBTASK-6
#[tokio::test]
async fn agents_are_listed_given_subtasks_and_carried_on() {
    let w = world();
    crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));

    let (status, listed) = call(&w, Method::GET, "/agents", None, local()).await;
    assert_eq!((status, &listed[0]["name"], &listed[0]["description"]), (StatusCode::OK, &json!("saambha-code"), &json!("Codes")));
    let (status, started) = call(&w, Method::POST, "/subtasks", Some(json!({"agent": "saambha-code", "text": "Code", "parent": "p"})), local()).await;
    assert_eq!(status, StatusCode::OK);
    let task = started["conversation"].as_str().unwrap();
    assert!(w.services.team.task(task).is_some());
    let (status, _) = call(&w, Method::POST, "/subtasks/continue", Some(json!({"conversation": task, "text": "More"})), local()).await;
    assert_eq!(status, StatusCode::OK);
}

// SUBTASK-2, SUBTASK-4, SUBTASK-6
#[tokio::test]
async fn plain_subtasks_start_with_their_picks_and_carry_on() {
    let w = world();
    let (status, started) = call(&w, Method::POST, "/subtasks", Some(json!({"text": "Look it up", "parent": "p", "harness": "claude"})), local()).await;
    assert_eq!(status, StatusCode::OK);
    let subtask = started["conversation"].as_str().unwrap();
    assert_eq!(w.services.harnesses.picks_for(subtask).harness, "claude");
    assert_eq!(w.services.subtasks.parent(subtask).as_deref(), Some("p"));
    let (status, _) = call(&w, Method::POST, "/subtasks/continue", Some(json!({"conversation": subtask, "text": "More"})), local()).await;
    assert_eq!(status, StatusCode::OK);
}

// SUBTASK-3, SUBTASK-6
#[tokio::test]
async fn subtask_mistakes_say_what_is_wrong() {
    let w = world();
    crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));

    let (status, reply) = call(&w, Method::POST, "/subtasks", Some(json!({"agent": "coder", "text": "Code", "parent": "p"})), local()).await;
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
        assert_eq!(call(&w, Method::POST, path, Some(wrong.clone()), local()).await.0, StatusCode::BAD_REQUEST, "{wrong}");
    }
    assert_eq!(call(&w, Method::POST, "/subtasks", Some(json!({"text": "Code"})), local()).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(w.services.subtasks.parents().is_empty());
}

#[tokio::test]
async fn status_and_reset() {
    let w = world();
    w.now.store(1_000_000, Ordering::SeqCst);
    call(&w, Method::POST, "/command", Some(json!({"text": "hi", "speak": "none"})), local()).await;
    assert_eq!(call(&w, Method::GET, "/status", None, local()).await.1["has_session"], true);
    w.now.store(1_000_005, Ordering::SeqCst);

    call(&w, Method::POST, "/reset", None, local()).await;

    assert_eq!(call(&w, Method::GET, "/status", None, local()).await.1["has_session"], false);
}

#[tokio::test]
async fn an_earlier_conversation_is_carried_on() {
    let w = world();
    call(&w, Method::POST, "/command", Some(json!({"text": "hi", "speak": "none"})), local()).await;

    w.services.resume("earlier");
    call(&w, Method::POST, "/command", Some(json!({"text": "again", "speak": "none"})), local()).await;

    assert_eq!(*w.assistant.ran_in.lock().unwrap(), ["conv-1", "earlier"]);
}

#[tokio::test]
async fn a_conversation_switched_to_another_harness_carries_on_there_with_its_chat() {
    let w = world();
    call(&w, Method::POST, "/command", Some(json!({"text": "play Starboy", "speak": "none"})), local()).await;

    w.services.switch_harness("claude");
    call(&w, Method::POST, "/command", Some(json!({"text": "louder", "speak": "none"})), local()).await;
    call(&w, Method::POST, "/command", Some(json!({"text": "thanks", "speak": "none"})), local()).await;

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
async fn watch_validates_inputs() {
    let w = world();

    let (status, _) = call(&w, Method::POST, "/watch",
                           Some(json!({"command": "   ", "conversation": "c1"})), local()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = call(&w, Method::POST, "/watch",
                           Some(json!({"command": "true", "conversation": ""})), local()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = call(&w, Method::POST, "/watch",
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
    call(&w, Method::POST, "/command", Some(json!({"text": "first", "speak": "none"})), local()).await;

    call(&w, Method::POST, "/command", Some(json!({"text": "second", "ui": false, "speak": "none"})), local()).await;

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

// CMD-3
#[tokio::test]
async fn an_async_command_is_followed_by_its_id_until_its_done() {
    let w = world();
    w.assistant.holding.store(true, Ordering::SeqCst);

    let (status, started) = call(&w, Method::POST, "/command", Some(json!({"text": "hi", "async": true, "raw": true, "history": false})), local()).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let id = started["id"].as_str().unwrap().to_string();
    let path = format!("/command/{id}");
    soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;
    assert_eq!(call(&w, Method::GET, &path, None, local()).await, (StatusCode::OK, json!({"id": id, "status": "running"})));

    w.assistant.hold.notify_waiters();
    until(|| async { state(&w, &id).await == "done" }).await;
    let result = json!({"input": "hi", "text": r#"{"say":"You said: hi"}"#});
    assert_eq!(call(&w, Method::GET, &path, None, local()).await.1, json!({"id": id, "status": "done", "result": result}));
    assert_eq!(call(&w, Method::DELETE, &path, None, local()).await, (StatusCode::OK, json!({"ok": true})));
    assert_eq!(call(&w, Method::GET, &path, None, local()).await.1["status"], "done");
    assert_eq!(call(&w, Method::GET, "/command/nope", None, local()).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&w, Method::DELETE, "/command/nope", None, local()).await.0, StatusCode::NOT_FOUND);
}

// CMD-3
#[tokio::test]
async fn cancelling_an_async_command_stops_its_run_at_once() {
    let w = world();
    w.assistant.holding.store(true, Ordering::SeqCst);
    let (_, started) = call(&w, Method::POST, "/command", Some(json!({"text": "hi", "async": true, "ui": false})), local()).await;
    let path = format!("/command/{}", started["id"].as_str().unwrap());
    soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;

    assert_eq!(call(&w, Method::DELETE, &path, None, local()).await, (StatusCode::OK, json!({"ok": true})));

    soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 1).await;
    assert_eq!(call(&w, Method::GET, &path, None, local()).await.1["status"], "cancelled");
    assert_eq!(call(&w, Method::DELETE, &path, None, local()).await.0, StatusCode::OK);
}

// CMD-4
#[tokio::test]
async fn stop_stops_the_desktops_commands_and_given_an_id_only_that_run() {
    let w = world();
    w.assistant.holding.store(true, Ordering::SeqCst);
    let start = |body: Value| call(&w, Method::POST, "/command", Some(body), local());
    let hidden = start(json!({"text": "hidden", "async": true, "ui": false, "history": false})).await.1["id"].as_str().unwrap().to_string();
    let other = start(json!({"text": "other", "async": true, "ui": false, "history": false})).await.1["id"].as_str().unwrap().to_string();
    let shown = start(json!({"text": "shown", "async": true, "speak": "none"})).await.1["id"].as_str().unwrap().to_string();
    soon(|| w.assistant.asked.lock().unwrap().len() == 3).await;

    assert_eq!(call(&w, Method::POST, "/stop", None, local()).await, (StatusCode::OK, json!({"ok": true})));
    soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 1).await;
    until(|| async { state(&w, &shown).await == "cancelled" }).await;
    assert_eq!((state(&w, &hidden).await, state(&w, &other).await), (json!("running"), json!("running")));

    assert_eq!(call(&w, Method::POST, "/stop", Some(json!({"id": hidden})), local()).await, (StatusCode::OK, json!({"ok": true})));
    soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 2).await;
    assert_eq!((state(&w, &hidden).await, state(&w, &other).await), (json!("cancelled"), json!("running")));
    assert_eq!(call(&w, Method::POST, "/stop", Some(json!({"id": "nope"})), local()).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn harness_error_returns_500_for_sync_and_failed_for_async() {
    let w = world();
    *w.assistant.error.lock().unwrap() = Some("claude exited with code 1".into());
    assert_eq!(
        call(&w, Method::POST, "/command", Some(json!({"text": "hi", "raw": true, "history": false, "ui": false, "speak": "none"})), local()).await,
        (StatusCode::INTERNAL_SERVER_ERROR, json!({"detail": "claude exited with code 1"}))
    );
    let (status, started) = call(&w, Method::POST, "/command", Some(json!({"text": "hi", "async": true, "raw": true, "history": false, "ui": false, "speak": "none"})), local()).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let id = started["id"].as_str().unwrap();
    let path = format!("/command/{id}");
    until(|| async { call(&w, Method::GET, &path, None, local()).await.1["status"] == "failed" }).await;
    assert_eq!(
        call(&w, Method::GET, &path, None, local()).await,
        (StatusCode::OK, json!({"id": id, "status": "failed", "error": "claude exited with code 1"}))
    );
}

/// How the background command [id] is going.
async fn state(w: &World, id: &str) -> Value {
    call(w, Method::GET, &format!("/command/{id}"), None, local()).await.1["status"].clone()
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
