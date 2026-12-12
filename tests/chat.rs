//! The chat (specs/chat.md). CHAT-3: opening a conversation from the sidebar never stalls the panel. With
//! a large history (many conversations, a few of them very long, their replies drawn from every kind of
//! component), it clicks conversations in the sidebar, one after another, while support/stall.py checks
//! how fast the app's main loop answers: X's _NET_WM_PING (as a window manager checks an app is alive)
//! and AT-SPI reads of the command field (as a screen reader does), both answered by the loop that also
//! turns its spinners and takes clicks and keys. Each may wait no longer while conversations open than
//! the worst it waited left alone (the probe's own round trip), plus 50 ms. As the spec says, it's judged
//! with GTK drawing by cairo: the app runs with GSK_RENDERER=cairo.
//! Needs an X display (xvfb-run) with its accessibility bus, and python3-xlib.

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;

use serde_json::{Value, json};
use support::{App, LAN, eventually};
use tokio::sync::Mutex;

/// One test at a time: each judges how fast the app answers, so neither is measured with the other's load.
static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());
/// The longest the panel may pause.
const PAUSE: f64 = 0.050;
/// How GTK draws while it's judged.
const RENDERER: (&str, &str) = ("GSK_RENDERER", "cairo");
const IDLE_SECONDS: &str = "2";
/// How long it watches after each click, as the conversation opens.
const AFTER_SECONDS: &str = "2.5";

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

fn words(n: usize) -> String {
    (0..n).map(|_| word()).collect::<Vec<_>>().join(" ")
}

fn details(n: usize) -> String {
    let card = |k: usize| json!({"type": "card", "title": format!("Role {k} {}", word()), "subtitle": "Firm · London",
        "link": "https://example.com", "tags": [word()], "body": words(12), "check": {"done": k.is_multiple_of(2)}});
    json!({"type": "stack", "children": [
        {"type": "text", "text": format!("**Reply {n}**, with `code` and a [link](https://example.com). {}", words(20))},
        {"type": "grid", "columns": 2, "children": [card(1), card(2), card(3), card(4)]},
        {"type": "table", "columns": ["A", "B", "C"], "rows": (0..12).map(|r| json!([r.to_string(), word(), word()])).collect::<Vec<_>>()},
        {"type": "fields", "fields": {"Status": word(), "Size": "83 MB"}},
        {"type": "list", "items": [word(), {"type": "badge", "text": word(), "tone": "good"}]},
    ]}).to_string()
}

/// A conversation of [exchanges], its first command naming [topic] (so the sidebar shows it), from [start].
fn conversation(topic: &str, exchanges: usize, start: i64, rich: bool) -> Vec<Value> {
    let session = format!("conversation-{}", word());
    (0..exchanges).map(|n| {
        let said = if n == 0 { format!("{topic} {}", words(8)) } else { format!("Command {n}: {}", words(20)) };
        let mut entry = json!({"time": start + n as i64 * 60, "said": said, "reply": format!("Reply {n}: {}", words(60)), "session": session});
        if rich {
            entry["details"] = json!(details(n));
        }
        entry
    }).collect()
}

/// A large history: many short conversations, then (most recent) a few very long ones; the topics to open.
fn history() -> (Vec<Value>, Vec<String>, String) {
    let mut history = Vec::new();
    let mut start = 1_700_000_000;
    let mut short = Vec::new();
    for _ in 0..80 {
        let topic = format!("Topic{}", word());
        history.extend(conversation(&topic, 4, start, false));
        short.push(topic);
        start += 4 * 60 + 600;
    }
    let mut long = Vec::new();
    for exchanges in [400, 250, 300] {
        let topic = format!("Topic{}", word());
        history.extend(conversation(&topic, exchanges, start, true));
        long.push(topic);
        start += exchanges as i64 * 60 + 600;
    }
    let opened_first = short.last().unwrap().clone();
    // The long ones, back and forth, and a short one between.
    let to_open = vec![long[2].clone(), long[0].clone(), short[short.len() - 2].clone(), long[1].clone(), long[2].clone()];
    (history, to_open, opened_first)
}

fn session_of(history: &[Value], topic: &str) -> String {
    history.iter().find(|e| e["said"].as_str().unwrap().starts_with(topic)).unwrap()["session"].as_str().unwrap().to_string()
}

async fn stall(app: &App, topics: &[String]) -> Value {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("support/stall.py");
    let out = tokio::process::Command::new("python3").arg(script).arg(app.pid().to_string()).arg(IDLE_SECONDS).arg(AFTER_SECONDS)
        .args(topics).output().await.unwrap();
    assert!(out.status.success(), "test setup: support/stall.py failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

/// Opens [topics] from the sidebar and checks the main loop kept answering, never pausing more than 50 ms; [doing] says what else goes on.
async fn opening_never_stalls(app: &App, history: &[Value], topics: &[String], doing: &str) {
    let first = topics[0].clone();
    if !eventually(async || app.on_screen().await.iter().any(|s| s.contains(&first))).await {
        panic!("CHAT-3: opened the chat with a history of {} entries; expected the sidebar to list the conversation whose first command starts \"{first}\"; on screen: {:?}",
            history.len(), app.on_screen().await);
    }
    let sizes: Vec<String> = topics.iter().map(|t| format!("\"{t}\" ({} exchanges)", history.iter().filter(|e| e["session"] == session_of(history, t).as_str()).count())).collect();
    let did = format!("with GSK_RENDERER=cairo, a history of {} entries{doing}, clicked these conversations in the sidebar, {AFTER_SECONDS} s apart: {}", history.len(), sizes.join(", "));

    let got = stall(app, topics).await;
    let missing = got["missing"].as_array().unwrap();
    assert!(missing.is_empty(), "CHAT-3: {did}; expected each in the sidebar as a button to click; none found for {missing:?}; on screen: {:?}", app.on_screen().await);
    let last = topics.last().unwrap().clone();
    let opened = async || {
        let shown = app.on_screen().await;
        let past_sidebar = shown.iter().position(|s| s == "Hide conversations").map_or(0, |i| i + 1);
        shown[past_sidebar..].iter().any(|s| s.starts_with(&last))
    };
    assert!(eventually(opened).await, "CHAT-3: {did}; expected the last one clicked (\"{last}\") open in the panel past the sidebar; what was clicked: {}; on screen: {:?}", got["clicks"], app.on_screen().await);
    assert!(got["idle"]["atspi"].is_number(), "test setup: the app never answered an accessibility read of its command field (is it on screen?); {got}");

    for (probe, what) in [("atspi", "a screen reader's read of the command field"), ("ping", "the window manager's _NET_WM_PING")] {
        let (Some(idle), Some(opening)) = (got["idle"][probe].as_f64(), got["opening"][probe].as_f64()) else {
            assert!(probe == "ping" && got["pinged"] == 0, "CHAT-3: {did}; the app stopped answering {what} altogether while they opened; {got}");
            continue; // none of its windows takes pings: the reads judge it alone
        };
        let limit = idle + PAUSE;
        assert!(opening <= limit,
            "CHAT-3: {did}; expected the panel never to stall: its main loop (which turns its spinners and takes clicks and keys) answering {what}, never pausing more than {:.0} ms past the {:.0} ms it took at worst left alone, so at most {:.0} ms; while they opened, it once took {:.0} ms. the mouse clicks: {}",
            PAUSE * 1000.0, idle * 1000.0, limit * 1000.0, opening * 1000.0, got["clicks"]);
    }
}

/// CHAT-3
#[tokio::test]
async fn opening_long_conversations_from_the_sidebar_never_stalls_the_panel() {
    let _one = ONE_AT_A_TIME.lock().await;
    let (history, topics, opened) = history();
    let app = App::start_in_env("claude", &[("OPEN_CONVERSATION", &session_of(&history, &opened))], &history, &[RENDERER]).await;
    opening_never_stalls(&app, &history, &topics, "").await;
}

/// CHAT-3: its spinners keep turning, with a run going on while conversations open.
#[tokio::test]
async fn opening_conversations_while_a_run_goes_on_never_stalls_the_panel() {
    let _one = ONE_AT_A_TIME.lock().await;
    let (history, topics, opened) = history();
    let app = App::start_in_env("claude", &[("OPEN_CONVERSATION", &session_of(&history, &opened))], &history, &[RENDERER]).await;
    let token = app.pair(&format!("Phone {}", word())).await;
    app.write("agent/claude_mode", "hang"); // the fake agent never answers: the run, and its spinner, go on
    let asker = app.device(LAN, Some(&token));
    let body = json!({"text": words(3), "speak": "none"});
    let _asking = tokio::spawn(async move { asker.post("/command", Some(body)).await });
    assert!(eventually(async || !app.agent_calls().is_empty()).await, "test setup: sent POST /command; the fake agent was never run");
    opening_never_stalls(&app, &history, &topics, ", a command's run going on (the fake agent never answering)").await;
}
