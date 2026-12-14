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

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    use std::hash::{BuildHasher, RandomState};
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

/// Every node shown inside a list item (the sidebar's entries), as "role\tname\tdescription\tactions".
async fn listed(app: &App) -> Vec<String> {
    let out = support::desktop(app.pid(), &["listed"]).await;
    String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
}

/// What's in [more] beyond [less], counting repeats.
fn beyond(more: &[String], less: &[String]) -> Vec<String> {
    let mut left = less.to_vec();
    more.iter().filter(|line| match left.iter().position(|l| l == *line) {
        Some(i) => { left.remove(i); false }
        None => true,
    }).cloned().collect()
}

/// The conversation the fake agent's last run was in (SAAMBHA_CONVERSATION).
fn last_run_conversation(app: &App) -> String {
    app.file("agent/claude_calls.jsonl").lines().rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|v| v["conversation"].as_str().filter(|c| !c.is_empty()).map(String::from))
        .unwrap_or_default()
}

/// Ends the fake agent hung in [app]'s workspace (it `exec`s `sleep`) as if it died; how many it ended.
fn end_hung_agent(app: &App) -> usize {
    let workspace = std::fs::canonicalize(app.work.path().join("agent")).unwrap();
    let mut ended = 0;
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else { continue };
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).ok();
        if cmdline.starts_with(b"sleep\0") && cwd.as_deref() == Some(workspace.as_path())
            && std::process::Command::new("kill").arg(pid.to_string()).status().is_ok_and(|s| s.success()) {
            ended += 1;
        }
    }
    ended
}

/// Learns what the sidebar shows for a conversation with a run going on (sent [body], kept going by the
/// hung fake agent, with the chat moved to a new conversation), then starts a watch in that conversation and
/// checks its sidebar entry shows the same, stays a working indicator under the pointer, and ignores clicks.
async fn a_watch_spins_in_the_sidebar(kind: &str, body: Value) {
    let _turn = ONE_AT_A_TIME.lock().await;
    let app = App::start("claude", &[], &[]).await;
    let sent = format!("POST /command {body}");
    app.click_dot().await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "New conversation")).await,
        "test setup: clicked the dot; expected the chat open (a New conversation button); on screen: {:?}", app.on_screen().await);

    // A run going on, in a conversation the chat isn't showing: what its sidebar entry shows.
    app.write("agent/claude_mode", "hang");
    let asked = body.clone();
    let asker = app.device(HERE, None);
    let asking = tokio::spawn(async move { asker.post("/command", Some(asked)).await });
    assert!(eventually(async || !app.agent_calls().is_empty()).await, "test setup: sent {sent}; the agent was never run");
    let conversation = last_run_conversation(&app);
    assert!(!conversation.is_empty(), "test setup: sent {sent}; the agent's run had no SAAMBHA_CONVERSATION");
    app.click("New conversation").await;
    if body["task"].is_string() {
        app.click("Tasks").await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let running = listed(&app).await;
    assert!(end_hung_agent(&app) > 0, "test setup: no hung fake agent to end the run with");
    app.write("agent/claude_mode", "");
    assert!(eventually(async || dot(&app).await.as_deref() == Some("Ready")).await,
        "test setup: sent {sent}, then its agent's process ended; expected the dot back to \"Ready\", it is {:?}", dot(&app).await);
    let _ = tokio::time::timeout(Duration::from_secs(10), asking).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let idle = listed(&app).await;
    let indicator = beyond(&running, &idle);
    assert!(!indicator.is_empty(),
        "WATCH-6: sent {sent} ({kind}) and, its run going on, chose New conversation; expected the sidebar entry of its conversation to show the running three-dot working indicator, something it doesn't show once the run is over; the sidebar's entries showed the same during the run as after: {idle:?}");

    // A watch in that conversation, with no run going on: its entry shows the same working indicator.
    let gate = app.work.path().join(format!("release-{}", word()));
    let pid_file = app.work.path().join(format!("watched-{}.pid", word()));
    let cmd = format!("echo $$ > {}; while [ ! -f {} ]; do sleep 0.05; done", pid_file.display(), gate.display());
    let calls = app.agent_calls().len();
    let started = app.cli(&["watch", &cmd], &[("SAAMBHA_CONVERSATION", &conversation)], None);
    assert!(started.status.success(), "WATCH-1: saambha watch {cmd:?} in conversation {conversation} failed: {started:?}");
    // The working indicator is what the run's mark shows besides its text ("Running", say) and its Stop button, which a
    // watch's must not be (WATCH-6): so only what has no name.
    let indicator: Vec<String> = indicator.into_iter().filter(|l| l.split('\t').nth(1).is_some_and(str::is_empty)).collect();
    assert!(!indicator.is_empty(),
        "WATCH-6: sent {sent} ({kind}); during its run its sidebar entry showed nothing but text and a Stop button beyond what it shows once the run is over: no working indicator apart from those");
    assert!(eventually(async || { let now = listed(&app).await; beyond(&indicator, &now).is_empty() && !beyond(&now, &idle).is_empty() }).await,
        "WATCH-6: ran saambha watch {cmd:?} in the conversation of {sent} ({kind}), which has no run going on and isn't the one shown; expected its sidebar entry to show the working indicator a run going on shows there, not counting its text and Stop button ({indicator:?}), beyond what the entries show with nothing going on ({idle:?}); the sidebar's entries show {:?}", listed(&app).await);
    assert!(eventually(async || pid_file.exists()).await, "WATCH-1: watched command {cmd:?} never started");
    let watched: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();

    // Under the pointer it stays a working indicator; clicking it does nothing.
    let poked = support::desktop(app.pid(), &["poke", &indicator[0]]).await;
    assert!(poked.status.success(), "WATCH-6: couldn't point at the working indicator ({:?}) in the sidebar; {}", indicator[0], String::from_utf8_lossy(&poked.stderr));
    let hovering: Vec<String> = String::from_utf8_lossy(&poked.stdout).lines().map(String::from).collect();
    let appeared = beyond(&hovering, &listed(&app).await);
    assert!(beyond(&indicator, &hovering).is_empty() && !appeared.iter().any(|l| l.to_lowercase().contains("stop")),
        "WATCH-6: with the pointer over the sidebar working indicator of a conversation with only a watch going on, expected it to stay a working indicator ({indicator:?}), not turn into a Stop button; under the pointer the sidebar's entries showed {hovering:?}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(support::running(watched),
        "WATCH-6: clicked the sidebar working indicator of a conversation with only a watch going on; expected nothing to happen, but the watched command {cmd:?} was ended");
    assert_eq!(app.agent_calls().len(), calls,
        "WATCH-6: clicked the sidebar working indicator of a conversation with only a watch going on; expected nothing to happen, but Saambha was run");
    assert!(beyond(&indicator, &listed(&app).await).is_empty(),
        "WATCH-6: clicked the sidebar working indicator of a conversation with its watch still running; expected it still shown ({indicator:?}); the sidebar's entries show {:?}", listed(&app).await);

    std::fs::write(&gate, "go").unwrap();
    assert!(eventually(async || !support::running(watched) && dot(&app).await.as_deref() == Some("Ready")).await,
        "test setup: released the watched command; expected it to end and the dot back to \"Ready\"");
}

/// WATCH-6
#[tokio::test]
async fn a_conversation_with_a_watch_spins_in_the_conversations_list() {
    a_watch_spins_in_the_sidebar("a conversation", json!({"text": format!("{} {}", word(), word()), "speak": "none", "typed": true})).await;
}

/// WATCH-6
#[tokio::test]
async fn a_task_conversation_with_a_watch_spins_in_the_sidebar_and_tasks_list() {
    a_watch_spins_in_the_sidebar("a task's conversation", json!({"text": format!("{} {}", word(), word()), "speak": "none", "task": format!("task-{}", word())})).await;
}
