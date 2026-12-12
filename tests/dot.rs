//! The dot (specs/dot.md), read through the accessibility tree: its description is its status line
//! (DOT-2), "Ready" when idle, otherwise what it's doing, ending " · <n> running" while its badge counts
//! runs. Runs are kept going with the fake claude on hang, then stopped with /stop; a scheduled task's
//! run, which /stop leaves going (api.yaml), is ended by ending the hung fake agent. An agent's task isn't
//! checked here: a test instance has no agent definitions, sandboxes or repos (unit tests cover it).
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::hash::{BuildHasher, RandomState};
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, LAN, eventually};

/// How long a run is watched to stay shown as work, for the whole of it.
const WATCH: Duration = Duration::from_secs(3);

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

/// The dot's status line: the description on screen that is "Ready" or ends " · <n> running".
fn status_line(descriptions: &[String]) -> Option<String> {
    descriptions.iter().find(|d| *d == "Ready" || running_count(d).is_some()).cloned()
}

fn running_count(line: &str) -> Option<u32> {
    line.rsplit_once(" · ")?.1.strip_suffix(" running")?.parse().ok()
}

async fn dot(app: &App) -> Option<String> {
    status_line(&app.descriptions().await)
}

/// Sends [body] as a command the fake agent never answers, and checks the dot for the whole run and after /stop.
async fn a_run_shows_on_the_dot(kind: &str, body: Value) {
    let task = body.get("task").is_some();
    let app = App::start("claude", &[], &[]).await;
    let token = app.pair(&format!("Phone {}", word())).await;
    let device = app.device(LAN, Some(&token));
    let sent = format!("POST /command {body}");

    assert!(eventually(async || dot(&app).await.as_deref() == Some("Ready")).await,
        "DOT-2: before any run, expected the dot's description to be exactly \"Ready\"; its status line is {:?}, descriptions on screen: {:?}",
        dot(&app).await, app.descriptions().await);

    app.write("agent/claude_mode", "hang");
    let asker = app.device(LAN, Some(&token));
    let asked = body.clone();
    let asking = tokio::spawn(async move { asker.post("/command", Some(asked)).await });
    assert!(eventually(async || !app.agent_calls().is_empty()).await, "DOT-1: sent {sent}; the agent was never run");

    let busy = |line: &Option<String>| line.as_deref().is_some_and(|l| l != "Ready" && running_count(l) == Some(1));
    assert!(eventually(async || busy(&dot(&app).await)).await,
        "DOT-1, DOT-2: sent {sent} ({kind}), its run still going; expected the dot's description not \"Ready\" and ending \" · 1 running\"; it is {:?}, descriptions on screen: {:?}",
        dot(&app).await, app.descriptions().await);
    let until = tokio::time::Instant::now() + WATCH;
    while tokio::time::Instant::now() < until {
        let line = dot(&app).await;
        assert!(busy(&line), "DOT-1, DOT-2: sent {sent} ({kind}), its run still going; expected the dot to show work for the whole run (not \"Ready\", ending \" · 1 running\"); partway through it became {line:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    assert_eq!(device.post("/stop", None).await.0, StatusCode::OK, "POST /stop");
    let mut ended = "then POST /stop";
    if task {
        // /stop leaves scheduled tasks' runs going (api.yaml), so the dot still counts this one.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let line = dot(&app).await;
        assert!(busy(&line), "DOT-1, DOT-2: sent {sent} ({kind}), then POST /stop, which leaves a scheduled task's run going; expected the dot still not \"Ready\" and ending \" · 1 running\"; it is {line:?}");
        let killed = end_hung_agent(&app);
        assert!(killed > 0, "test setup: no hung fake agent to end the run with");
        ended = "then POST /stop (the run went on), then the agent's process ended";
    }
    assert!(eventually(async || dot(&app).await.as_deref() == Some("Ready")).await,
        "DOT-1, DOT-2: sent {sent} ({kind}), {ended}; expected the dot's description back to exactly \"Ready\" once the run is over; it is {:?}",
        dot(&app).await);
    let _ = tokio::time::timeout(Duration::from_secs(10), asking).await;
}

/// Ends the run of the fake agent hung in [app]'s workspace (it `exec`s `sleep`) as if it died; how many it ended.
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

/// DOT-1, DOT-2
#[tokio::test]
async fn a_command_shows_as_work_on_the_dot_until_it_ends() {
    a_run_shows_on_the_dot("a command", json!({"text": format!("{} {}", word(), word()), "speak": "none"})).await;
}

/// DOT-1, DOT-2
#[tokio::test]
async fn a_scheduled_tasks_run_shows_as_work_on_the_dot_until_it_ends() {
    a_run_shows_on_the_dot("a scheduled task's run", json!({"text": format!("{} {}", word(), word()), "speak": "none", "task": format!("task-{}", word())})).await;
}
