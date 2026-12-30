//! No display, even on a host with a desktop session.
use super::*;

async fn shutdown(mut app: App, signal: &str) {
    let sent = std::process::Command::new("kill").args([signal, &app.pid().to_string()]).output().unwrap();
    assert!(sent.status.success(), "SRV-1: expected live server to signal {signal}; got {sent:?}, {}", app.report());
    let status = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let Some(status) = app.exit_status() {
                break status;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }).await;
    assert!(matches!(&status, Ok(s) if s.code() == Some(0)),
        "SRV-1: sent {signal}; expected exit 0, got {status:?}, {}", app.report());
}

/// SRV-1
#[tokio::test]
async fn fresh_server_term() {
    shutdown(App::server(&[], &[("HARNESS", "")], &["server"]).await, "-TERM").await;
}

/// SRV-1
#[tokio::test]
async fn fresh_server_interrupt() {
    shutdown(App::server(&[], &[("HARNESS", "")], &["server"]).await, "-INT").await;
}

/// SRV-1
#[tokio::test]
async fn flags_on_either_side() {
    for first in [true, false] {
        let (session, earlier, mut history) = conversation(7200);
        history.extend(conversation(60).2);
        let prompt = format!("Remember {}.", word());
        let fake = support::fake("claude");
        let mut args = vec!["--claude-bin", &fake, "--open-conversation", &session, "--prompt", &prompt];
        args.insert(if first { 0 } else { args.len() }, "server");
        let app = App::server(&history, &[("CLAUDE_BIN", "/nonexistent")], &args).await;
        assert!(eventually(async || app.history().iter().any(|e| e["said"] == prompt && e["session"] == session
            && e["reply"].as_str().is_some_and(|r| !r.is_empty()))).await,
            "SRV-1: {args:?}; expected reply in requested session; history {:?}, {}", app.history(), app.report());
        let calls = runs(&app);
        let matching: Vec<_> = calls.iter().filter(|c| c["input"].as_str().unwrap_or_default().contains(&prompt)).collect();
        assert!(matching.len() == 1 && carries_on(matching[0], &session, &earlier),
            "SRV-1: {args:?}; expected one run continuing {session} ({earlier:?}); got {calls:?}");
    }
}

/// SRV-2
#[tokio::test]
async fn restart_stays_headless() {
    for cli in [false, true] {
        let app = App::server(&[], &[], &["server"]).await;
        // A new port distinguishes the replacement from the original listener.
        let port = support::free_port().to_string();
        let what = format!("SRV-2: {} --port {port}", if cli { "restart" } else { "POST /restart" });
        let client = app.device(HERE);
        if cli {
            let out = app.cli_command(&["restart", "--port", &port], &[], None)
                .env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY").output().unwrap();
            assert!(out.status.success(), "{what}; expected success, got {out:?}");
        } else {
            let (status, reply) = client.post("/restart", Some(json!({"args":["--port", port]}))).await;
            assert!(status == StatusCode::OK && reply["ok"] == true,
                "{what}; expected 200 ok, got {status} {reply}");
        }
        let url = format!("https://127.0.0.1:{port}/status");
        assert!(eventually(async || client.http.get(&url).send().await.is_ok_and(|r| r.status() == StatusCode::OK)).await,
            "{what}; expected 200 from {url} without display, never observed; {}", app.report());
    }
}
