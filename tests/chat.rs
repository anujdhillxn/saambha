//! The chat (specs/chat.md): which conversation a message goes to. The app starts showing a conversation
//! (SAAMBHA_OPEN_CONVERSATION), which opening uses, then lets the hour (SAAMBHA_CONVERSATION_TTL, set to a few
//! seconds) go by unused, or, once, sends well within it (a long TTL); a message is then
//! typed into the chat's text field through the accessibility tree and sent with Send, or sent as a spoken
//! command (POST /command, not typed) from a paired phone. Which conversation it went to is read from the
//! fake Claude Code's runs (resuming its session, or given its chat so far, carries one on); what the chat shows, from the screen.
//! CHAT-2: which conversation the chat keeps showing as it is hidden (its Close button) and shown again
//! (clicking the dot), and with a conversation picked by clicking it in the Conversations list, told by the conversation's earlier reply, which shows only in the conversation itself.
//! The mouse clicks land on whatever is on top there, and every app's dot sits in the same place, so these
//! tests take turns (ONE_AT_A_TIME). Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, LAN, eventually};

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

/// A conversation, its one exchange [ago] seconds back: its session, what it replied, and its history.
/// (Its reply shows only in the conversation itself; what was said also names it in the Conversations list.)
fn conversation(ago: u64) -> (String, String, Vec<Value>) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let session = format!("conversation-{}", word());
    let reply = format!("Noted {}.", word());
    let history = vec![json!({"time": now - ago, "said": format!("{} {}", word(), word()), "reply": reply, "session": session})];
    (session, reply, history)
}

/// Whether [call] carried on [session], whose earlier reply was [earlier]: resumed it, or (a conversation
/// had with another harness) was given its chat so far.
fn carries_on(call: &Value, session: &str, earlier: &str) -> bool {
    let args: Vec<String> = call["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
    resumed(&args).as_deref() == Some(session) || call["input"].as_str().unwrap().contains(earlier)
}

/// The fake Claude Code's runs, oldest first: their args and input.
fn runs(app: &App) -> Vec<Value> {
    app.file("agent/claude_calls.jsonl").lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

/// The session an agent run resumed (Claude Code's --resume), None when it started a new one.
fn resumed(args: &[String]) -> Option<String> {
    args.iter().position(|a| a == "--resume").map(|at| args[at + 1].clone())
}

/// Held for the whole of each test, so one's mouse clicks can't land on another's app.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const TWO_HOURS: u64 = 2 * 60 * 60;

/// The hour without use (SAAMBHA_CONVERSATION_TTL) in these tests, in seconds: short, so it can go by.
const TTL: u64 = 3;
/// What a check says of a conversation left that long.
const UNUSED: &str = "unused for longer than SAAMBHA_CONVERSATION_TTL (3 s) since it was opened";

/// The app showing a conversation, once it shows it (which uses it), then left unused past the TTL.
async fn showing_an_old_conversation() -> (App, String, String) {
    let (session, earlier, history) = conversation(TWO_HOURS);
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session), ("CONVERSATION_TTL", &TTL.to_string())], &history).await;
    assert!(eventually(async || app.on_screen().await.contains(&earlier)).await,
        "test setup: started showing conversation {session} (replied {earlier:?}); it isn't on screen: {:?}", app.on_screen().await);
    tokio::time::sleep(std::time::Duration::from_secs(TTL + 2)).await;
    (app, session, earlier)
}

/// CHAT-1
#[tokio::test]
async fn a_typed_message_goes_to_the_conversation_shown_after_an_hour_unused() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (app, session, earlier) = showing_an_old_conversation().await;
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;

    assert!(eventually(async || !app.agent_calls().is_empty()).await,
        "CHAT-1: typed {typed:?} in the chat showing conversation {session}, {UNUSED}; the agent was never run");
    let run = &runs(&app)[0];
    assert!(carries_on(run, &session, &earlier),
        "CHAT-1: typed {typed:?} in the chat showing conversation {session} (its reply {earlier:?}), {UNUSED}; expected it to go to that conversation (the agent resuming {session}, or given its chat so far); the agent was run with {run}");

    let reply = format!("You said: …{typed}");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&typed))).await,
        "CHAT-1: typed {typed:?} in the chat showing conversation {session}; expected its reply {reply:?} to show there; on screen: {:?}", app.on_screen().await);
    let shown = app.on_screen().await;
    assert!(shown.contains(&earlier),
        "CHAT-1: typed {typed:?} in the chat showing conversation {session}; expected the chat to stay on that conversation, its earlier reply {earlier:?} still shown with the reply; on screen: {shown:?}");
}

/// CHAT-1
#[tokio::test]
async fn a_typed_message_in_a_new_conversation_starts_one() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (app, session, earlier) = showing_an_old_conversation().await;
    app.click("New conversation").await;
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;

    assert!(eventually(async || !app.agent_calls().is_empty()).await,
        "CHAT-1: chose New conversation (the chat was showing {session}), then typed {typed:?}; the agent was never run");
    let run = &runs(&app)[0];
    assert!(!carries_on(run, &session, &earlier),
        "CHAT-1: chose New conversation (the chat was showing {session}, its reply {earlier:?}), then typed {typed:?}; expected it to start a new conversation (not resuming {session}, nor given its chat); the agent was run with {run}");
    let reply = format!("You said: …{typed}");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&typed))).await,
        "CHAT-1: chose New conversation, then typed {typed:?}; expected its reply {reply:?} to show in the chat; on screen: {:?}", app.on_screen().await);
}

/// CHAT-1
#[tokio::test]
async fn a_spoken_command_after_an_hour_unused_starts_a_new_conversation_and_the_chat_shows_it() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (app, session, earlier) = showing_an_old_conversation().await;
    let phone = app.device(LAN, Some(&app.pair(&format!("Phone {}", word())).await));
    let spoken = format!("{} {}", word(), word());
    let sent = format!("POST /command {{\"text\": {spoken:?}, \"speak\": \"none\"}}");
    let (status, reply) = phone.post("/command", Some(json!({"text": spoken, "speak": "none"}))).await;
    assert_eq!(status, StatusCode::OK, "CHAT-1: sent {sent}; expected 200, got {status} {reply}");

    let calls = runs(&app);
    assert_eq!(calls.len(), 1, "CHAT-1: sent {sent}; expected one agent run; there were {calls:?}");
    assert!(!carries_on(&calls[0], &session, &earlier),
        "CHAT-1: sent {sent} with the chat showing {session} (its reply {earlier:?}), {UNUSED}; expected a spoken command after the TTL without use to start a new conversation (not resuming {session}, nor given its chat); the agent was run with {}", calls[0]);

    let answer = format!("You said: …{spoken}");
    assert!(eventually(async || {
        let shown = app.on_screen().await;
        shown.iter().any(|s| s.starts_with("You said: ") && s.contains(&spoken)) && !shown.contains(&earlier)
    }).await,
        "CHAT-1: sent {sent} with the chat showing {session} (its reply {earlier:?}); expected the chat then to show the new conversation: its reply {answer:?}, and not that earlier reply; on screen: {:?}", app.on_screen().await);
}

/// CHAT-1
#[tokio::test]
async fn a_spoken_command_within_the_hour_goes_to_the_conversation_last_used() {
    let _turn = ONE_AT_A_TIME.lock().await;
    // Its last exchange long ago, but opened just now, so used then; the TTL long enough not to pass.
    let ttl = 120 + RandomState::new().hash_one(1u8) % 600;
    let (session, earlier, history) = conversation(TWO_HOURS);
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session), ("CONVERSATION_TTL", &ttl.to_string())], &history).await;
    assert!(eventually(async || app.on_screen().await.contains(&earlier)).await,
        "test setup: started showing conversation {session} (replied {earlier:?}); it isn't on screen: {:?}", app.on_screen().await);
    let phone = app.device(LAN, Some(&app.pair(&format!("Phone {}", word())).await));
    let spoken = format!("{} {}", word(), word());
    let sent = format!("POST /command {{\"text\": {spoken:?}, \"speak\": \"none\"}}");
    let (status, reply) = phone.post("/command", Some(json!({"text": spoken, "speak": "none"}))).await;
    assert_eq!(status, StatusCode::OK, "CHAT-1: sent {sent}; expected 200, got {status} {reply}");

    let calls = runs(&app);
    assert_eq!(calls.len(), 1, "CHAT-1: sent {sent}; expected one agent run; there were {calls:?}");
    assert!(carries_on(&calls[0], &session, &earlier),
        "CHAT-1: sent {sent} with conversation {session} (its reply {earlier:?}) opened seconds ago, SAAMBHA_CONVERSATION_TTL {ttl} s; expected a spoken command within the TTL to go to it (the agent resuming {session}, or given its chat so far); the agent was run with {}", calls[0]);
}

/// Hides the chat and shows it again, [times] times.
async fn hide_and_show(app: &App, times: u64) {
    let open = async || app.on_screen().await.iter().any(|s| s == "Close");
    for round in 1..=times {
        app.click("Close").await;
        assert!(eventually(async || !open().await).await,
            "CHAT-2: clicked the chat's Close (round {round} of {times}); expected the chat hidden; on screen: {:?}", app.on_screen().await);
        app.click_dot().await;
        assert!(eventually(open).await,
            "CHAT-2: clicked the chat's Close, then the dot (round {round} of {times}); expected the chat shown again; on screen: {:?}", app.on_screen().await);
    }
}

/// A few times, fresh each run.
fn a_few() -> u64 {
    2 + RandomState::new().hash_one(2u8) % 3
}

/// Whether the chat comes to show [reply] (and, when [not] is given, not that).
async fn shows(app: &App, reply: &str, not: Option<&str>) -> bool {
    eventually(async || {
        let shown = app.on_screen().await;
        shown.iter().any(|s| s == reply) && not.is_none_or(|n| !shown.iter().any(|s| s == n))
    }).await
}

/// CHAT-2
#[tokio::test]
async fn the_chat_keeps_its_conversation_unused_and_hidden_and_shown_again() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (app, session, earlier) = showing_an_old_conversation().await;
    let times = a_few();
    hide_and_show(&app, times).await;
    assert!(shows(&app, &earlier, None).await,
        "CHAT-2: started showing conversation {session} ({UNUSED}, its reply {earlier:?}), then hid the chat (Close) and showed it again (the dot) {times} times; expected it still to show {session}, its reply {earlier:?}; on screen: {:?}", app.on_screen().await);
}

/// CHAT-2
#[tokio::test]
async fn the_chat_keeps_a_conversation_typed_in_when_hidden_and_shown_again() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (app, session, earlier) = showing_an_old_conversation().await;
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&typed))).await,
        "CHAT-2: typed {typed:?} in the chat showing {session}; its reply never showed; on screen: {:?}", app.on_screen().await);
    let times = a_few();
    hide_and_show(&app, times).await;
    assert!(eventually(async || {
        let shown = app.on_screen().await;
        shown.contains(&earlier) && shown.iter().any(|s| s.starts_with("You said: ") && s.contains(&typed))
    }).await,
        "CHAT-2: typed {typed:?} in the chat showing {session} (its reply {earlier:?}), then hid and showed the chat {times} times; expected it still to show {session}: {earlier:?} and the reply to {typed:?}; on screen: {:?}", app.on_screen().await);
}

/// CHAT-2
#[tokio::test]
async fn the_chat_shows_a_conversation_picked_and_keeps_it() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let [(first, first_reply), (other, other_reply)] = [(), ()].map(|_| (format!("conversation-{}", word()), format!("Noted {}.", word())));
    let other_said = format!("{} {}", word(), word());
    let history = [
        json!({"time": now - TWO_HOURS - 60, "said": format!("{} {}", word(), word()), "reply": first_reply, "session": first}),
        json!({"time": now - TWO_HOURS, "said": other_said, "reply": other_reply, "session": other}),
    ];
    let app = App::start("claude", &[("OPEN_CONVERSATION", &first), ("CONVERSATION_TTL", &TTL.to_string())], &history).await;
    assert!(shows(&app, &first_reply, None).await,
        "test setup: started showing conversation {first} (its reply {first_reply:?}); it isn't on screen: {:?}", app.on_screen().await);

    app.pick(&other_said).await;
    assert!(shows(&app, &other_reply, Some(&first_reply)).await,
        "CHAT-2: the chat showing {first} (its reply {first_reply:?}), picked {other} ({other_said:?}) in Conversations; expected it to show {other}, its reply {other_reply:?}, and not {first_reply:?}; on screen: {:?}", app.on_screen().await);
    let times = a_few();
    hide_and_show(&app, times).await;
    assert!(shows(&app, &other_reply, Some(&first_reply)).await,
        "CHAT-2: picked {other} (its reply {other_reply:?}) in Conversations, then hid and showed the chat {times} times; expected it still to show {other}, not {first} ({first_reply:?}); on screen: {:?}", app.on_screen().await);
}

/// CHAT-2
#[tokio::test]
async fn the_chat_keeps_a_new_conversation_when_hidden_and_shown_again() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (app, session, earlier) = showing_an_old_conversation().await;
    app.click("New conversation").await;
    assert!(eventually(async || !app.on_screen().await.contains(&earlier)).await,
        "CHAT-2: the chat showing {session} (its reply {earlier:?}), clicked New conversation; expected it to stop showing {session}; on screen: {:?}", app.on_screen().await);
    let times = a_few();
    hide_and_show(&app, times).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await; // long enough to have gone back, if it does
    let shown = app.on_screen().await;
    assert!(!shown.contains(&earlier),
        "CHAT-2: clicked New conversation (the chat was showing {session}), then hid and showed the chat {times} times; expected it still to show the new conversation, not {session} (its reply {earlier:?}); on screen: {shown:?}");

    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    assert!(eventually(async || !runs(&app).is_empty()).await, "CHAT-2: then typed {typed:?}; the agent was never run");
    let run = &runs(&app)[0];
    assert!(!carries_on(run, &session, &earlier),
        "CHAT-2: clicked New conversation, hid and showed the chat {times} times, then typed {typed:?}; expected it to go to the new conversation shown, not {session} (its reply {earlier:?}); the agent was run with {run}");
}

/// CHAT-2
#[tokio::test]
async fn the_chat_keeps_the_conversation_a_spoken_command_starts() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (app, session, earlier) = showing_an_old_conversation().await;
    let phone = app.device(LAN, Some(&app.pair(&format!("Phone {}", word())).await));
    let spoken = format!("{} {}", word(), word());
    let sent = format!("POST /command {{\"text\": {spoken:?}, \"speak\": \"none\"}}");
    let (status, reply) = phone.post("/command", Some(json!({"text": spoken, "speak": "none"}))).await;
    assert_eq!(status, StatusCode::OK, "CHAT-2: sent {sent}; expected 200, got {status} {reply}");
    let new_one = async || {
        let shown = app.on_screen().await;
        shown.iter().any(|s| s.starts_with("You said: ") && s.contains(&spoken)) && !shown.contains(&earlier)
    };
    assert!(eventually(new_one).await,
        "CHAT-2: sent {sent} with {session} (its reply {earlier:?}) {UNUSED}; expected the chat to show the new conversation it started (its reply to {spoken:?}), not {session}; on screen: {:?}", app.on_screen().await);
    let times = a_few();
    hide_and_show(&app, times).await;
    assert!(eventually(new_one).await,
        "CHAT-2: sent {sent}, which started a new conversation, then hid and showed the chat {times} times; expected it still to show that one (its reply to {spoken:?}), not {session} (its reply {earlier:?}); on screen: {:?}", app.on_screen().await);
}

// CHAT-3: opening a conversation from the sidebar never stalls the panel.

/// The longest the panel may pause.
const PAUSE: f64 = 0.050;
/// How GTK draws while it's judged.
const RENDERER: (&str, &str) = ("GSK_RENDERER", "cairo");
const IDLE_SECONDS: &str = "2";
/// How long it watches after each click, as the conversation opens.
const AFTER_SECONDS: &str = "2.5";

/// A fresh lower-case word, so nothing can be special-cased to pass.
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
fn rich_conversation(topic: &str, exchanges: usize, start: i64, rich: bool) -> Vec<Value> {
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
        history.extend(rich_conversation(&topic, 4, start, false));
        short.push(topic);
        start += 4 * 60 + 600;
    }
    let mut long = Vec::new();
    for exchanges in [400, 250, 300] {
        let topic = format!("Topic{}", word());
        history.extend(rich_conversation(&topic, exchanges, start, true));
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
