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
    assert!(eventually(async || !app.on_screen().await.contains(&earlier)).await,
        "CHAT-1: the chat showing {session} (its reply {earlier:?}), clicked New conversation; expected it to stop showing {session}; on screen: {:?}", app.on_screen().await);
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;

    assert!(eventually(async || !app.agent_calls().is_empty()).await,
        "CHAT-1: chose New conversation (the chat was showing {session}), then typed {typed:?}; the agent (claude, the default) was never run; agy runs: {:?}; on screen: {:?}", agy_runs(&app), app.on_screen().await);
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

/// CHAT-3, CHAT-4
#[tokio::test]
async fn agy_shows_the_context_bar_across_restarts_and_compacts_on_click() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let app = App::start("agy", &[], &[]).await;
    app.click_dot().await;
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    async fn has_context(app: &App, prefix: &str) -> bool {
        app.descriptions().await.iter().any(|d| d.starts_with(prefix))
    }
    assert!(eventually(|| has_context(&app, "Context: 2.9K of 976.6K tokens")).await,
        "CHAT-3: ran {typed:?} in agy; expected the context bar (2.9K of 976.6K); descriptions: {:?}", app.descriptions().await);

    let app = app.restart(&[]).await;
    app.click_dot().await;
    assert!(eventually(|| has_context(&app, "Context: 2.9K of 976.6K tokens")).await,
        "CHAT-3: restarted after running in agy; expected the context bar to still show 2.9K of 976.6K; descriptions: {:?}", app.descriptions().await);

    app.click("Context").await;
    assert!(eventually(|| has_context(&app, "Context: 350 of 976.6K tokens")).await,
        "CHAT-4: clicked the context bar in agy; expected it to compact to 350 of 976.6K; descriptions: {:?}", app.descriptions().await);
    let agy_runs: Vec<Value> = app.file("agy/agy_calls.jsonl").lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let last = agy_runs.last().expect("agy ran /compact");
    assert_eq!(serde_json::from_str::<Value>(last["input"].as_str().unwrap()).unwrap()["message"]["content"], "/compact",
        "CHAT-4: clicked the context bar; expected agy to run /compact; got {last}");
}

/// CHAT-5
#[tokio::test]
async fn the_chat_shows_a_thinking_indicator_while_a_command_runs_and_clears_it_on_stop() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let app = App::start("claude", &[], &[]).await;
    app.click_dot().await;
    app.write("agent/claude_mode", "hang");

    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;

    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "Thinking")).await,
        "CHAT-5: typed {typed:?} while agent is working; expected \"Thinking\" indicator in chat; on screen: {:?}", app.on_screen().await);

    // Switching to another conversation hides the running conversation's indicator.
    app.click("New conversation").await;
    assert!(eventually(async || !app.on_screen().await.iter().any(|s| s == "Thinking")).await,
        "CHAT-5: switched to New conversation while another runs; expected \"Thinking\" not shown; on screen: {:?}", app.on_screen().await);

    // Switching back shows it again, and stopping clears it.
    app.pick(&typed).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "Thinking")).await,
        "CHAT-5: switched back to the running conversation; expected \"Thinking\" shown again; on screen: {:?}", app.on_screen().await);

    app.click("Stop").await;
    assert!(eventually(async || !app.on_screen().await.iter().any(|s| s == "Thinking")).await,
        "CHAT-5: clicked Stop; expected \"Thinking\" indicator to clear; on screen: {:?}", app.on_screen().await);
}

/// CHAT-11
#[tokio::test]
async fn switching_harness_and_model_applies_only_to_the_shown_conversation() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let app = App::start("claude", &[], &[]).await;
    app.click_dot().await;

    // First message runs in the default harness (claude).
    let first = format!("{} {}", word(), word());
    app.type_in_chat(&first).await;
    assert!(eventually(async || !runs(&app).is_empty()).await,
        "CHAT-11: typed {first:?} in default harness claude; claude never ran");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&first))).await,
        "CHAT-11: waited for first reply; on screen: {:?}", app.on_screen().await);

    // Switch the open conversation to agy + gemini-4-neon in the chat UI.
    app.click("claude · claude-haiku-5-5 ▾").await;
    app.click("agy").await;
    app.click("gemini-4-neon").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "agy · gemini-4-neon")).await,
        "CHAT-11: switched open conversation to agy + gemini-4-neon; expected button label \"agy · gemini-4-neon\"; on screen: {:?}", app.on_screen().await);

    // Saved immediately on the conversation, leaving defaults untouched.
    let prefs: Value = serde_json::from_str(&app.file(".local/share/saambha/preferences.json")).unwrap();
    assert!(prefs["harness"].is_null(), "CHAT-11: expected default harness to remain unset; got {prefs}");
    let convs = prefs["conversations"].as_object().unwrap();
    assert_eq!(convs.len(), 1, "CHAT-11: expected one conversation in preferences.json; got {prefs}");
    let (session, saved) = convs.iter().next().unwrap();
    let session = session.clone();
    assert_eq!((saved["harness"].as_str(), saved["model"].as_str()), (Some("agy"), Some("gemini-4-neon")),
        "CHAT-11: expected conversation {session} saved as agy/gemini-4-neon; got {saved}");

    // Sending a typed message in this conversation runs on agy with gemini-4-neon, not claude.
    let second = format!("{} {}", word(), word());
    app.type_in_chat(&second).await;
    let agy_runs = || -> Vec<Value> {
        app.file("agy/agy_calls.jsonl").lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    };
    assert!(eventually(async || !agy_runs().is_empty()).await,
        "CHAT-11: switched conversation {session} to agy + gemini-4-neon and typed {second:?}; agy never ran (claude runs: {:?})", runs(&app));
    assert_eq!(runs(&app).len(), 1, "CHAT-11: expected claude not to run again after switching to agy; runs: {:?}", runs(&app));
    let agy_args: Vec<String> = agy_runs()[0]["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
    let model = agy_args.iter().position(|a| a == "--model").map(|i| agy_args[i + 1].as_str());
    assert_eq!(model, Some("gemini-4-neon"), "CHAT-11: expected agy --model gemini-4-neon; args: {agy_args:?}");

    // Clicking New conversation starts from the default (claude), not agy.
    app.click("New conversation").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "claude · claude-haiku-5-5")).await,
        "CHAT-11: clicked New conversation; expected default \"claude · claude-haiku-5-5\"; on screen: {:?}", app.on_screen().await);

    // Restarting and opening the conversation restores agy + gemini-4-neon.
    let app = app.restart(&[("OPEN_CONVERSATION", &session)]).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "agy · gemini-4-neon")).await,
        "CHAT-11: restarted with OPEN_CONVERSATION={session}; expected \"agy · gemini-4-neon\"; on screen: {:?}", app.on_screen().await);
}


/// The fake agy's runs, oldest first: their args, input and conversation (SAAMBHA_CONVERSATION).
fn agy_runs(app: &App) -> Vec<Value> {
    app.file("agy/agy_calls.jsonl").lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

/// What's in the chat's text field on the desktop (None when there's none).
async fn unsent(app: &App) -> Option<String> {
    let out = support::desktop(app.pid(), &["field"]).await;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())
}

/// Types [text] into the chat's text field without sending it.
async fn type_unsent(app: &App, text: &str) {
    assert!(eventually(async || support::desktop(app.pid(), &["type", text]).await.status.success()).await,
        "test setup: no text field to type {text:?} into; on screen: {:?}", app.on_screen().await);
}

/// CHAT-16
#[tokio::test]
async fn a_watch_finishing_in_a_conversation_not_shown_runs_with_its_own_picks() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (session, earlier, history) = conversation(60);
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session), ("CONVERSATION_TTL", &TWO_HOURS.to_string())], &history).await;
    assert!(shows(&app, &earlier, None).await,
        "test setup: started showing conversation {session} (replied {earlier:?}); it isn't on screen: {:?}", app.on_screen().await);

    // Pick agy + gemini-4-neon for this conversation (CHAT-11), then show a new one, on the default claude.
    app.click("claude · claude-haiku-5-5 ▾").await;
    app.click("agy").await;
    app.click("gemini-4-neon").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "agy · gemini-4-neon")).await,
        "test setup: picked agy + gemini-4-neon for {session}; on screen: {:?}", app.on_screen().await);
    app.click("New conversation").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "claude · claude-haiku-5-5")).await,
        "test setup: clicked New conversation; expected the default picks \"claude · claude-haiku-5-5\" shown; on screen: {:?}", app.on_screen().await);
    let prefs_before = app.file(".local/share/saambha/preferences.json");
    let claude_before = runs(&app).len();

    let marker = format!("watched-{}", word());
    let started = app.cli(&["watch", &format!("echo {marker}")], &[("SAAMBHA_CONVERSATION", &session)], None);
    assert!(started.status.success(), "test setup: `saambha watch` in {session} failed: {started:?}");

    let woke = async || agy_runs(&app).iter().any(|r| r["input"].as_str().unwrap_or_default().contains(&marker));
    assert!(eventually(woke).await,
        "CHAT-16: conversation {session} picked agy + gemini-4-neon, the chat showing a new conversation on claude; a watch in {session} finished (output {marker:?}); expected it to run on agy; agy runs: {:?}; claude runs: {:?}",
        agy_runs(&app), runs(&app));
    let run = agy_runs(&app).into_iter().find(|r| r["input"].as_str().unwrap_or_default().contains(&marker)).unwrap();
    let args: Vec<String> = run["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
    let model = args.iter().position(|a| a == "--model").map(|i| args[i + 1].as_str());
    assert_eq!(model, Some("gemini-4-neon"),
        "CHAT-16: the watch finishing in {session} (picked agy + gemini-4-neon) expected to run agy with --model gemini-4-neon; args: {args:?}");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let claude_after = runs(&app);
    assert!(!claude_after[claude_before..].iter().any(|r| r["input"].as_str().unwrap_or_default().contains(&marker)),
        "CHAT-16: the watch finishing in {session} (picked agy) also ran claude, the shown conversation's harness: {:?}", &claude_after[claude_before..]);

    let prefs_after = app.file(".local/share/saambha/preferences.json");
    let (before, after): (Value, Value) = (serde_json::from_str(&prefs_before).unwrap(), serde_json::from_str(&prefs_after).unwrap());
    assert_eq!(after, before, "CHAT-16: a watch finishing in {session} expected to leave preferences.json as it was; before: {before}; after: {after}");
    let shown = app.on_screen().await;
    assert!(shown.iter().any(|s| s == "claude · claude-haiku-5-5") && !shown.iter().any(|s| s == "agy · gemini-4-neon"),
        "CHAT-16: a watch finishing in {session} (agy) while the chat shows a new conversation (claude); expected the pickers still to show \"claude · claude-haiku-5-5\"; on screen: {shown:?}");
}

/// CHAT-17
#[tokio::test]
async fn unsent_text_is_kept_per_conversation_and_sending_clears_only_the_shown_ones() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let [(first, first_reply, first_said), (other, other_reply, other_said)] =
        [(), ()].map(|_| (format!("conversation-{}", word()), format!("Noted {}.", word()), format!("{} {}", word(), word())));
    let history = [
        json!({"time": now - 120, "said": first_said, "reply": first_reply, "session": first}),
        json!({"time": now - 60, "said": other_said, "reply": other_reply, "session": other}),
    ];
    let app = App::start("claude", &[("OPEN_CONVERSATION", &first), ("CONVERSATION_TTL", &TWO_HOURS.to_string())], &history).await;
    assert!(shows(&app, &first_reply, None).await,
        "test setup: started showing {first} (its reply {first_reply:?}); on screen: {:?}", app.on_screen().await);
    let [a, b, n] = [(), (), ()].map(|_| format!("{} {} {}", word(), word(), word()));
    let field = async |want: &str| eventually(async || unsent(&app).await.as_deref() == Some(want)).await;

    type_unsent(&app, &a).await;
    app.pick(&other_said).await;
    assert!(shows(&app, &other_reply, Some(&first_reply)).await, "test setup: picked {other}; on screen: {:?}", app.on_screen().await);
    assert!(field("").await,
        "CHAT-17: typed {a:?} unsent in {first}, then switched to {other}, which has none; expected an empty input; it holds {:?}", unsent(&app).await);
    type_unsent(&app, &b).await;
    app.click("New conversation").await;
    assert!(eventually(async || !app.on_screen().await.contains(&other_reply)).await, "test setup: clicked New conversation; on screen: {:?}", app.on_screen().await);
    assert!(field("").await,
        "CHAT-17: typed {b:?} unsent in {other}, then clicked New conversation; expected its input empty; it holds {:?}", unsent(&app).await);
    type_unsent(&app, &n).await;

    app.pick(&first_said).await;
    assert!(shows(&app, &first_reply, None).await, "test setup: picked {first} again; on screen: {:?}", app.on_screen().await);
    assert!(field(&a).await,
        "CHAT-17: typed {a:?} unsent in {first}, switched away and back; expected the input to hold {a:?}; it holds {:?}", unsent(&app).await);
    app.pick(&other_said).await;
    assert!(shows(&app, &other_reply, Some(&first_reply)).await, "test setup: picked {other} again; on screen: {:?}", app.on_screen().await);
    assert!(field(&b).await,
        "CHAT-17: typed {b:?} unsent in {other}, switched away and back; expected the input to hold {b:?}; it holds {:?}", unsent(&app).await);

    // Send what's typed in the shown one: only its input clears.
    let before = runs(&app).len();
    app.click("Send").await;
    assert!(eventually(async || runs(&app).len() > before).await, "CHAT-17: clicked Send with {b:?} in {other}; the agent never ran");
    assert!(field("").await,
        "CHAT-17: sent {b:?} in {other}; expected its input cleared; it holds {:?}", unsent(&app).await);
    app.pick(&first_said).await;
    assert!(shows(&app, &first_reply, None).await, "test setup: picked {first} after sending; on screen: {:?}", app.on_screen().await);
    assert!(field(&a).await,
        "CHAT-17: sent {b:?} in {other}, then switched to {first}; expected {first}'s unsent {a:?} kept; its input holds {:?}", unsent(&app).await);
}
