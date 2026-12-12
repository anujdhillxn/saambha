//! Background watches (specs/watch.md): `saambha watch <command>`, per-watch Stop, and `/watch`.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, HERE, LAN, eventually};

/// Desktop tests share one Xvfb display, so run one app at a time.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn running_count(line: &str) -> Option<u32> {
    line.rsplit_once(" · ")?.1.strip_suffix(" running")?.parse().ok()
}

async fn dot(app: &App) -> Option<String> {
    app.descriptions().await.into_iter().find(|d| d == "Ready" || running_count(d).is_some())
}

fn history(app: &App) -> Vec<Value> {
    app.file("history.jsonl").lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

fn last_session(app: &App) -> String {
    history(app).into_iter().rev()
        .find_map(|v| v["session"].as_str().map(String::from))
        .unwrap_or_default()
}

/// WATCH-1, WATCH-2, WATCH-3, DOT-1
#[tokio::test]
async fn watch_runs_in_caller_cwd_keeps_chat_usable_and_wakes_on_exit() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let app = App::start("claude", &[], &[]).await;
    let here = app.device(HERE, None);

    // Outside a conversation, `saambha watch` fails without starting anything.
    let outside = app.cli(&["watch", "echo nope"], &[], None);
    assert!(!outside.status.success(), "WATCH-1: expected failure outside a conversation");

    // Start a conversation so we have a real conversation id in history.
    let (status, _) = here.post("/command", Some(json!({"text": "hello", "speak": "none", "typed": true}))).await;
    assert_eq!(status, StatusCode::OK);
    let conversation = last_session(&app);
    assert!(!conversation.is_empty());

    let sub = app.work.path().join("watch-cwd");
    std::fs::create_dir_all(&sub).unwrap();
    let gate = app.work.path().join("release");
    let cmd = format!("while [ ! -f {} ]; do sleep 0.05; done; pwd; echo watch-done-marker", gate.display());

    let started = app.cli(&["watch", &cmd], &[("SAAMBHA_CONVERSATION", &conversation)], Some(&sub));
    assert!(started.status.success(), "WATCH-1: saambha watch failed: {started:?}");

    // DOT-1 / WATCH-2: dot shows work with 1 running while the watched command runs.
    assert!(eventually(async || dot(&app).await.as_deref().is_some_and(|l| running_count(l) == Some(1))).await,
        "WATCH-2, DOT-1: expected dot to show 1 running, got {:?}", dot(&app).await);

    // WATCH-2: the conversation stays usable for new messages while the watch runs.
    let (status, _) = here.post("/command", Some(json!({"text": "still chatting", "speak": "none", "typed": true}))).await;
    assert_eq!(status, StatusCode::OK);

    // Release the watched command and verify it wakes the conversation with exit status, cwd, and output.
    let before_entries = history(&app).len();
    std::fs::write(&gate, "go").unwrap();
    assert!(eventually(async || history(&app).len() > before_entries).await,
        "WATCH-3: watched command never woke the conversation");
    let last_entry = history(&app).pop().unwrap();
    let said = last_entry["said"].as_str().unwrap_or_default();
    assert_eq!(last_entry["session"].as_str(), Some(conversation.as_str()));
    assert_eq!(last_entry["automatic"].as_bool(), Some(true));
    assert!(said.contains("exited 0"), "WATCH-3: missing exit status in {said:?}");
    assert!(said.contains(&sub.display().to_string()), "WATCH-1/WATCH-3: missing cwd in {said:?}");
    assert!(said.contains("watch-done-marker"), "WATCH-3: missing output in {said:?}");
    assert!(eventually(async || dot(&app).await.as_deref() == Some("Ready")).await,
        "DOT-1: expected dot back to Ready after watch finished, got {:?}", dot(&app).await);
}

/// WATCH-4, WATCH-5
#[tokio::test]
async fn main_stop_leaves_watch_running_per_watch_stop_kills_it_and_api_is_local_only() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let app = App::start("claude", &[], &[]).await;
    let token = app.pair("Watch test phone").await;
    let lan = app.device(LAN, Some(&token));
    let here = app.device(HERE, None);

    // WATCH-5: /watch is local-only and rejects empty command/conversation.
    let (status, _) = lan.post("/watch", Some(json!({"command": "true", "conversation": "c1"}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "WATCH-5: /watch must be local-only");
    let (status, _) = here.post("/watch", Some(json!({"command": "  ", "conversation": "c1"}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "WATCH-5: empty command must be 400");
    let (status, _) = here.post("/watch", Some(json!({"command": "true", "conversation": ""}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "WATCH-5: empty conversation must be 400");

    // Open a conversation in the chat (already open from pairing) so we can see and click the watch's stop button.
    let (status, _) = here.post("/command", Some(json!({"text": "open chat", "speak": "none", "typed": true}))).await;
    assert_eq!(status, StatusCode::OK);
    let conversation = last_session(&app);
    if !app.on_screen().await.iter().any(|s| s == "Close") {
        app.click_dot().await;
    }

    let pid_file = app.work.path().join("watched-child.pid");
    let cmd = format!("sleep 60 & echo $! > {}; wait", pid_file.display());
    let started = app.cli(&["watch", &cmd], &[("SAAMBHA_CONVERSATION", &conversation)], None);
    assert!(started.status.success(), "saambha watch failed: {started:?}");

    assert!(eventually(async || pid_file.exists() && !std::fs::read_to_string(&pid_file).unwrap_or_default().trim().is_empty()).await);
    let child_pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();

    // WATCH-4: /stop leaves the watched command running.
    let before_calls = app.agent_calls().len();
    assert_eq!(here.post("/stop", None).await.0, StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(support::running(child_pid), "WATCH-4: /stop killed the watched command");

    // WATCH-2 & WATCH-4: the chat shows the watch's Stop button; clicking it kills the child without waking Saambha.
    let stop_label = format!("Stop watching {cmd}");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == &stop_label)).await,
        "WATCH-2/WATCH-4: expected {stop_label:?} on screen, got {:?}", app.on_screen().await);
    app.click(&stop_label).await;

    assert!(eventually(async || !support::running(child_pid)).await,
        "WATCH-4: clicking per-watch Stop didn't kill child process {child_pid}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(app.agent_calls().len(), before_calls, "WATCH-4: cancelled watch woke Saambha");
}
