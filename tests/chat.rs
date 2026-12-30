//! The chat (specs/chat.md): which conversation a message goes to. The app starts showing a conversation
//! (--open-conversation), which opening uses, then lets the hour (SAAMBHA_CONVERSATION_TTL, set to a few
//! seconds) go by unused, or, once, sends well within it (a long TTL); a message is then
//! typed into the chat's text field through the accessibility tree and sent with Send, or sent as a spoken
//! command (POST /commands, not typed) from this machine. Which conversation it went to is read from the
//! fake Claude Code's runs (resuming its session, or given its chat so far, carries one on); what the chat shows, from the screen.
//! CHAT-2: which conversation the chat keeps showing as it is hidden (its Close button) and shown again
//! (clicking the dot), and with a conversation picked by clicking it in the Conversations list, told by the conversation's earlier reply, which shows only in the conversation itself.
//! The mouse clicks land on each test's own isolated virtual display. CHAT-15: the context bar's auto-compact mark is dragged with the mouse along
//! the bar (as a fraction of its width), and what it set read back from preferences.json and from what it compacts.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use support::word;
use support::context::{bar_tokens, context_bar, near};
use support::context::tokens;
use support::context::window_of;

use std::hash::{BuildHasher, RandomState};
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::model::{Answer, Context, Model};
use support::{App, HERE, desktop, eventually};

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
    let (app, session, earlier) = showing_an_old_conversation().await;
    let local_client = app.device(HERE);
    let spoken = format!("{} {}", word(), word());
    let sent = format!("POST /commands {{\"text\": {spoken:?}, \"speak\": \"none\"}}");
    let (status, reply) = local_client.post("/commands", Some(json!({"text": spoken, "speak": "none"}))).await;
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
    // Its last exchange long ago, but opened just now, so used then; the TTL long enough not to pass.
    let ttl = 120 + RandomState::new().hash_one(1u8) % 600;
    let (session, earlier, history) = conversation(TWO_HOURS);
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session), ("CONVERSATION_TTL", &ttl.to_string())], &history).await;
    // Opening counts as use even before the chat is drawn. Wait only for the API.
    let local_client = app.device(HERE);
    let spoken = format!("{} {}", word(), word());
    let sent = format!("POST /commands {{\"text\": {spoken:?}, \"speak\": \"none\"}}");
    let (status, reply) = local_client.post("/commands", Some(json!({"text": spoken, "speak": "none"}))).await;
    assert_eq!(status, StatusCode::OK, "CHAT-1: sent {sent}; expected 200, got {status} {reply}");

    let calls = runs(&app);
    assert_eq!(calls.len(), 1, "CHAT-1: sent {sent}; expected one agent run; there were {calls:?}");
    assert!(carries_on(&calls[0], &session, &earlier),
        "CHAT-1: sent {sent} with conversation {session} (its reply {earlier:?}) opened seconds ago, SAAMBHA_CONVERSATION_TTL {ttl} s; expected a spoken command within the TTL to go to it (the agent resuming {session}, or given its chat so far); the agent was run with {}", calls[0]);
    assert!(eventually(async || {
        let shown = app.on_screen().await;
        shown.contains(&earlier) && shown.iter().any(|s| s.starts_with("You said: ") && s.contains(&spoken))
    }).await,
        "CHAT-1: sent {sent} as soon as the API answered; expected the chat to show {session} with both {earlier:?} and the new reply to {spoken:?}; on screen: {:?}", app.on_screen().await);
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
    let (app, session, earlier) = showing_an_old_conversation().await;
    let times = a_few();
    hide_and_show(&app, times).await;
    assert!(shows(&app, &earlier, None).await,
        "CHAT-2: started showing conversation {session} ({UNUSED}, its reply {earlier:?}), then hid the chat (Close) and showed it again (the dot) {times} times; expected it still to show {session}, its reply {earlier:?}; on screen: {:?}", app.on_screen().await);
}

/// CHAT-2
#[tokio::test]
async fn the_chat_keeps_a_conversation_typed_in_when_hidden_and_shown_again() {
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
    let (app, session, earlier) = showing_an_old_conversation().await;
    let local_client = app.device(HERE);
    let spoken = format!("{} {}", word(), word());
    let sent = format!("POST /commands {{\"text\": {spoken:?}, \"speak\": \"none\"}}");
    let (status, reply) = local_client.post("/commands", Some(json!({"text": spoken, "speak": "none"}))).await;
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
    // A failing titles model, so the conversation is titled with its first message (CHAT-12) and found by it.
    let titles = Model::start(Answer::Fail).await;
    let app = App::start("claude", &[("OLLAMA_URL", titles.url.as_str())], &[]).await;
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
    let app = App::start("claude", &[("CLAUDE_MODEL", "claude-haiku-5-5")], &[]).await;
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
        "CHAT-11: restarted with --open-conversation {session}; expected \"agy · gemini-4-neon\"; on screen: {:?}", app.on_screen().await);
}


const PREFERENCES: &str = ".local/share/saambha/preferences.json";
/// How far the threshold a drag sets may lie from where it let go, as a fraction of the bar (a pixel or two, and the mark's own width).
const NEAR: f64 = 0.03;

/// A fraction in [low, high), fresh each run.
fn fraction(low: f64, high: f64, salt: u8) -> f64 {
    low + (high - low) * (RandomState::new().hash_one(salt) % 1000) as f64 / 1000.0
}

/// Drags with the mouse along the context bar from [from] to [to] of its width; whether there was a bar to drag.
async fn drag(app: &App, from: f64, to: f64) -> bool {
    desktop(app.pid(), &["drag", "Context:", &from.to_string(), &to.to_string()]).await.status.success()
}

/// The auto-compact threshold saved in preferences.json, if any.
fn saved_threshold(app: &App) -> Option<f64> {
    serde_json::from_str::<Value>(&app.file(PREFERENCES)).ok().and_then(|p| p["auto_compact"].as_f64())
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
    let (session, earlier, history) = conversation(60);
    let app = App::start("claude", &[("CLAUDE_MODEL", "claude-haiku-5-5"), ("OPEN_CONVERSATION", &session), ("CONVERSATION_TTL", &TWO_HOURS.to_string())], &history).await;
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
    let started = app.cli(&["watches", "start", &format!("echo {marker}")], &[("SAAMBHA_CONVERSATION", &session)], None);
    assert!(started.status.success(), "test setup: `saambha watches start` in {session} failed: {started:?}");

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

/// CHAT-17, CHAT-30
#[tokio::test]
async fn unsent_text_is_kept_per_conversation_and_sending_clears_only_the_shown_ones() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let [(first, first_reply, first_said), (other, other_reply, other_said)] =
        [(), ()].map(|_| (format!("conversation-{}", word()), format!("Noted {}.", word()), format!("{} {}", word(), word())));
    let offer = format!("next {}", word());
    let history = [
        json!({"time": now - 120, "next": offer, "said": first_said, "reply": first_reply, "session": first}),
        json!({"time": now - 60, "said": other_said, "reply": other_reply, "session": other}),
    ];
    let app = App::start("claude", &[("OPEN_CONVERSATION", &first), ("CONVERSATION_TTL", &TWO_HOURS.to_string())], &history).await;
    assert!(shows(&app, &first_reply, None).await,
        "test setup: started showing {first} (its reply {first_reply:?}); on screen: {:?}", app.on_screen().await);
    let [a, b, n] = [(), (), ()].map(|_| format!("{} {} {}", word(), word(), word()));
    let field = async |want: &str| eventually(async || unsent(&app).await.as_deref() == Some(want)).await;

    let focus = async || desktop(app.pid(), &["focus"]).await.stdout;
    let tab = async |text: &str, moves: bool| {
        assert!(desktop(app.pid(), &["focus-field"]).await.status.success(),
            "CHAT-30: couldn't focus the command field holding {text:?}: {:?}", app.on_screen().await);
        let before = focus().await;
        assert!(desktop(app.pid(), &["key", "Tab"]).await.status.success(),
            "CHAT-30: couldn't press Tab with {text:?} in the input");
        if moves {
            assert!(eventually(async || { let after = focus().await; !after.is_empty() && after != before }).await && field(text).await,
                "CHAT-30: Tab with {text:?} should move focus and preserve text; focus {:?} -> {:?}, input {:?}",
                String::from_utf8_lossy(&before), String::from_utf8_lossy(&focus().await), unsent(&app).await);
        }
    };
    assert!(field("").await && app.on_screen().await.contains(&offer),
        "CHAT-30: expected empty input showing {offer:?}, got {:?}, screen {:?}", unsent(&app).await, app.on_screen().await);
    tab("", false).await;
    assert!(field(&offer).await && runs(&app).is_empty(),
        "CHAT-30: Tab should fill {offer:?} unsent; got {:?}, calls {:?}", unsent(&app).await, runs(&app));

    type_unsent(&app, &a).await;
    tab(&a, true).await;
    app.pick(&other_said).await;
    assert!(shows(&app, &other_reply, Some(&first_reply)).await, "test setup: picked {other}; on screen: {:?}", app.on_screen().await);
    assert!(field("").await,
        "CHAT-17: typed {a:?} unsent in {first}, then switched to {other}, which has none; expected an empty input; it holds {:?}", unsent(&app).await);
    assert!(app.on_screen().await.iter().any(|s| s.contains("Type a command")),
        "CHAT-30: switched to {other} with no offer; expected Type a command, saw {:?}", app.on_screen().await);
    tab("", true).await;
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

/// Whether the context bar comes to start [prefix].
async fn bar_shows(app: &App, prefix: &str) -> bool {
    eventually(async || context_bar(app).await.is_some_and(|d| d.starts_with(prefix))).await
}

/// Drags the mark from [from] to [to] and checks, for CHAT-15, that it saved [expected] without compacting.
async fn drag_sets(app: &App, from: f64, to: f64, expected: f64, bar: &str) {
    let before = agy_runs(app).len();
    assert!(drag(app, from, to).await, "CHAT-15: no context bar to drag; descriptions: {:?}", app.descriptions().await);
    let near = async || saved_threshold(app).is_some_and(|t| (t - expected).abs() <= NEAR);
    assert!(eventually(near).await,
        "CHAT-15: dragged the auto-compact mark along the context bar from {from:.2} to {to:.2} of its width; expected preferences.json auto_compact {expected:.2} (within {NEAR}, clamped to 0.10..=0.95); got {:?}", saved_threshold(app));
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let after = agy_runs(app);
    assert_eq!(after.len(), before,
        "CHAT-15: dragged the auto-compact mark from {from:.2} to {to:.2} of the bar; expected no compaction on release, but agy ran again: {:?}", &after[before..]);
    assert!(bar_shows(app, bar).await,
        "CHAT-15: dragged the auto-compact mark from {from:.2} to {to:.2}; expected the context bar still to show {bar:?}, uncompacted; got {:?}", context_bar(app).await);
}

/// CHAT-15, CHAT-4
#[tokio::test]
async fn dragging_the_auto_compact_mark_sets_a_clamped_saved_threshold_and_a_click_still_compacts() {
    let app = App::start("agy", &[], &[]).await;
    app.click_dot().await;
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    let full = "Context: 2.9K of 976.6K tokens";
    assert!(bar_shows(&app, full).await, "CHAT-3: ran {typed:?} in agy; expected the context bar ({full}); got {:?}", context_bar(&app).await);

    // The mark starts at the default, 0.75 (SAAMBHA_AUTO_COMPACT unset).
    let first = fraction(0.2, 0.6, 3);
    drag_sets(&app, 0.75, first, first, full).await;
    drag_sets(&app, first, fraction(1.1, 1.5, 4), 0.95, full).await;
    drag_sets(&app, 0.95, fraction(-0.5, 0.0, 5), 0.10, full).await;

    // Kept across a restart, over SAAMBHA_AUTO_COMPACT: the mark is where it was left, at 0.10.
    let app = app.restart(&[("AUTO_COMPACT", "0.75")]).await;
    app.click_dot().await;
    assert!(bar_shows(&app, full).await, "CHAT-3: restarted; expected the context bar ({full}); got {:?}", context_bar(&app).await);
    assert!(saved_threshold(&app).is_some_and(|t| (t - 0.10).abs() <= NEAR),
        "CHAT-15: dragged the threshold to 0.10 and restarted with SAAMBHA_AUTO_COMPACT=0.75; expected preferences.json still to hold auto_compact 0.10; got {:?}", saved_threshold(&app));
    let second = fraction(0.3, 0.55, 6);
    drag_sets(&app, 0.10, second, second, full).await;

    // A click away from the mark, without dragging, compacts at once.
    let spot = 0.9;
    assert!(drag(&app, spot, spot).await, "CHAT-15: no context bar to click; descriptions: {:?}", app.descriptions().await);
    assert!(bar_shows(&app, "Context: 350 of 976.6K tokens").await,
        "CHAT-15, CHAT-4: clicked the context bar at {spot} of its width without dragging (mark at {second:.2}); expected it to compact to 350 of 976.6K; got {:?}", context_bar(&app).await);
    let last = agy_runs(&app).last().cloned().expect("agy ran");
    assert_eq!(serde_json::from_str::<Value>(last["input"].as_str().unwrap()).unwrap()["message"]["content"], "/compact",
        "CHAT-15, CHAT-4: clicked the context bar without dragging; expected agy to run /compact; got {last}");
}

/// CHAT-15
#[tokio::test]
async fn a_threshold_dragged_below_the_context_used_compacts_builtin_before_the_next_command() {
    let model = Model::start(Answer::Text(json!({"say": word()}).to_string())).await;
    let name = format!("model-{}", word());
    // A large window Ollama reports (CHAT-3), so the first turn alone stays well under the thresholds.
    model.install(std::slice::from_ref(&name));
    model.context(&name, Context { num_ctx: Some(100_000 + RandomState::new().hash_one(3u8) % 100_000), ..Default::default() });
    // SAAMBHA_AUTO_COMPACT at its top, so only the dragged threshold can compact.
    let app = App::start("builtin", &[("OLLAMA_URL", model.url.as_str()), ("BUILTIN_MODEL", name.as_str()), ("AUTO_COMPACT", "0.95")], &[]).await;
    app.click_dot().await;
    let first = format!("{} {}", word(), word());
    app.type_in_chat(&first).await;
    assert!(eventually(async || context_bar(&app).await.is_some()).await,
        "CHAT-3: ran {first:?} in builtin; expected the context bar; descriptions: {:?}", app.descriptions().await);
    let bar = context_bar(&app).await.unwrap();
    let window = window_of(&bar).unwrap_or_else(|| panic!("CHAT-3: expected the context bar as \"Context: <used> of <window> tokens\"; got {bar:?}"));

    // Use about 60% of the window: under SAAMBHA_AUTO_COMPACT (0.95), so nothing compacts yet.
    let used = (window * 0.6) as u64;
    model.use_tokens(used);
    let second = format!("{} {}", word(), word());
    app.type_in_chat(&second).await;
    let reached = async || model.requests().iter().any(|(_, b)| b["messages"].as_array().and_then(|m| m.last()).is_some_and(|m| m["content"].as_str().is_some_and(|c| c.contains(&second))));
    assert!(eventually(reached).await, "CHAT-3: sent {second:?} in builtin; expected it to reach the model; it was asked {:?}", model.requests());
    assert!(eventually(async || context_bar(&app).await.and_then(|b| tokens(b.strip_prefix("Context: ")?.split(" of ").next()?)).is_some_and(|t| t / window > 0.5)).await,
        "CHAT-3: sent {second:?} with the builtin model using {used} of {window} tokens; expected the context bar to show about 60%; got {:?}", context_bar(&app).await);
    model.use_tokens(10);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    // Drag the mark below that: no compaction on release, but before the next command.
    let threshold = fraction(0.2, 0.45, 7);
    let before = model.requests().len();
    assert!(drag(&app, 0.95, threshold).await, "CHAT-15: no context bar to drag; descriptions: {:?}", app.descriptions().await);
    assert!(eventually(async || saved_threshold(&app).is_some_and(|t| (t - threshold).abs() <= NEAR)).await,
        "CHAT-15: dragged the auto-compact mark from 0.95 (SAAMBHA_AUTO_COMPACT) to {threshold:.2} of the bar; expected preferences.json auto_compact {threshold:.2}; got {:?}", saved_threshold(&app));
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(model.requests().len(), before,
        "CHAT-15: dragged the auto-compact mark to {threshold:.2} with about 60% of the context used; expected no compaction on release; the builtin model was asked {:?}", &model.requests()[before..]);

    // Uncompacted, the command's request carries the earlier turns whole: the second command's did.
    let carrying = |text: &str| model.requests().into_iter().map(|(_, body)| body)
        .find(|body| body["messages"].as_array().and_then(|m| m.last()).is_some_and(|m| m["content"].as_str().is_some_and(|c| c.contains(text))));
    let earlier = carrying(&second).expect("the second command reached the builtin model");
    assert!(earlier.to_string().contains(&first),
        "CHAT-3: sent {first:?} then {second:?} in builtin, nothing compacted; expected the second command's request to carry the first whole; it was {earlier}");

    let third = format!("{} {}", word(), word());
    app.type_in_chat(&third).await;
    assert!(eventually(async || carrying(&third).is_some()).await,
        "CHAT-15: sent {third:?}; expected it to reach the builtin model; it was asked {:?}", &model.requests()[before..]);
    let request = carrying(&third).unwrap();
    assert!(!request.to_string().contains(&first),
        "CHAT-15, CHAT-4: dragged the threshold to {threshold:.2}, under the 60% of the context used, then sent {third:?}; expected the conversation compacted before it, so its request no longer carries the earlier message {first:?} whole; it was {request}");
}

/// CHAT-14, CHAT-27: Claude's cost is cumulative, while its duration, turns and tokens are already per message.
#[tokio::test]
async fn claude_usage_is_per_message_and_a_branch_copies_the_session() {
    let bin = support::fake_claude();
    let settings = [("CLAUDE_BIN", bin.as_str())];
    let mut app = App::start("claude", &settings, &[]).await;
    app.click_dot().await;
    let mut session = None;
    let number = |base: u64| base + RandomState::new().hash_one(0u8) % 90;
    let first = word();
    for (turn, message) in [first.clone(), word(), word()].into_iter().enumerate() {
        let turn = turn + 1;
        if turn == 3 {
            app = app.restart(&settings).await;
            app.click_dot().await;
            assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&first))).await,
                "CHAT-27: restarted after two messages; expected the conversation starting with {first:?}; got {:?}", app.on_screen().await);
        }
        let cost = number(10_u64) as f64 / 100.0;
        let seconds = number(10_u64) % 8 + 1;
        let turns = number(10_u64) % 5 + 2;
        let (input, output, read, write) = (number(100), number(200), number(300), number(400));
        let counts = format!("{cost} {seconds}000 {turns} {input} {output} {read} {write}");
        app.write("agent/claude_turn", &counts);
        app.type_in_chat(&message).await;
        let sent = format!("sent {message:?} on Claude turn {turn}, adding {counts} (cost, ms, turns, input, output, read, write)");
        assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&message))).await,
            "CHAT-27: {sent}; expected its reply; got {:?}", app.on_screen().await);
        let calls = runs(&app);
        let current = &calls.last().unwrap()["session"];
        assert_eq!(session.get_or_insert(current.clone()), current, "CHAT-27: {sent}; expected the same session; got {calls:?}");
        let expected = json!({"cost_usd":cost, "seconds":seconds, "turns":turns, "input_tokens":input,
            "output_tokens":output, "cache_read_tokens":read, "cache_write_tokens":write});
        support::check_usage(&app, &message, &sent, expected).await;
    }

    // The tool result is only present in the native transcript.
    let (branch_request, branch) = (word(), word());
    let reply = json!({"say":word(), "branch":branch});
    app.write("agent/claude_reply", &reply.to_string());
    app.type_in_chat(&branch_request).await;
    let sent = format!("started with {first:?}, sent {branch_request:?} on Claude, answered {reply}");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&branch))).await,
        "CHAT-14: {sent}; expected the copy to answer {branch:?}; got {:?}", app.on_screen().await);
    let calls = runs(&app);
    assert_eq!(calls.len(), 5, "CHAT-14: {sent}; expected five messages; got {calls:?}");
    let tool = calls[1]["history"].as_str().unwrap_or_default().lines()
        .filter_map(|s| serde_json::from_str::<Value>(s).ok())
        .find_map(|v| v.pointer("/message/content/0/content")?.as_str().map(String::from));
    let copy = calls[4]["history"].as_str().unwrap_or_default();
    assert!(calls[4]["session"] != calls[3]["session"] && copy.contains(&branch_request) && tool.is_some_and(|t| copy.contains(&t)),
        "CHAT-14: {sent}; expected a separate session holding the original tool result and latest exchange; got {calls:?}");
}

/// CHAT-3, CHAT-4: clicking after a restart compacts the same Claude conversation.
#[tokio::test]
async fn claude_context_survives_restart_and_click_compacts() {
    claude_compaction(false).await;
}

/// CHAT-3, CHAT-4: above the threshold, compact before resuming.
#[tokio::test]
async fn claude_compacts_before_resuming_above_threshold() {
    claude_compaction(true).await;
}

async fn claude_compaction(automatic: bool) {
    let bin = support::fake_claude();
    let settings = [("CLAUDE_BIN", bin.as_str()), ("AUTO_COMPACT", if automatic { "0.10" } else { "0.95" })];
    let app = App::start("claude", &settings, &[]).await;
    app.click_dot().await;
    let typed = word();
    let random = |salt: u8, from: u64, to: u64| from + RandomState::new().hash_one(salt) % (to - from);
    let (used, left) = (random(0, 120_000, 170_000), random(1, 2_000, 9_000));
    app.write("agent/claude_request", &json!({"input_tokens": used, "output_tokens": 10}).to_string());
    app.write("agent/claude_compacted", &left.to_string());
    app.type_in_chat(&typed).await;
    let sent = format!("sent {typed:?} on Claude with {used} input tokens");
    let shows = async |app: &App, tokens: u64, when: &str| {
        assert!(eventually(async || context_bar(app).await.and_then(|bar| bar_tokens(&bar))
            .is_some_and(|(shown, _)| near(shown, tokens as f64))).await,
            "CHAT-3, CHAT-4: {sent}; expected {tokens} tokens {when}, saw {:?}", context_bar(app).await);
    };
    shows(&app, used, "after the reply").await;
    let session = runs(&app)[0]["session"].clone();
    let app = app.restart(&settings).await;
    app.click_dot().await;
    shows(&app, used, "after a restart").await;
    if !automatic {
        assert!(drag(&app, 0.3, 0.3).await, "CHAT-4: {sent}, restarted; no bar to click: {:?}", app.descriptions().await);
        shows(&app, left, "once compacted by clicking the bar").await;
        let app = app.restart(&settings).await;
        app.click_dot().await;
        shows(&app, left, "after compacting and another restart").await;
        return;
    }
    let next = word();
    app.type_in_chat(&next).await;
    let answered = async || app.on_screen().await.iter().any(|s| s.contains("You said:") && s.contains(&next));
    assert!(eventually(answered).await, "CHAT-4: {sent}, restarted, sent {next:?}; expected its reply, saw {:?}", app.on_screen().await);
    let calls = runs(&app);
    let with_next: Vec<_> = calls.iter().filter(|call| call["input"].as_str().is_some_and(|s| s.contains(&next))).collect();
    let compacted = |call: &Value| call["history"].as_str().is_some_and(|history| history.contains("compact_boundary"));
    assert!(with_next.len() == 1 && with_next[0]["session"] == session && compacted(with_next[0]),
        "CHAT-4: {sent}, restarted, sent {next:?} above the threshold; expected it sent once, to {session}, compacted by then; got {calls:?}");
}

#[path = "chat/draft.rs"]
mod draft;

/// CMD-7
#[tokio::test]
async fn startup_prompt_in_named_conversation() {
    startup_prompt(true).await;
}

/// CMD-7
#[tokio::test]
async fn startup_prompt_alone() {
    startup_prompt(false).await;
}

async fn startup_prompt(open: bool) {
    let (session, earlier, mut history) = conversation(7200);
    history.extend(conversation(60).2);
    let prompt = format!("Remember {} and {}.", word(), word());
    let mut args = vec!["--prompt", prompt.as_str()];
    if open {
        args.extend(["--open-conversation", &session]);
    }
    let (app, what) = startup_app(&history, &args, &[]).await;
    assert!(eventually(async || app.history().iter().any(|e| e["said"] == prompt && e["reply"].as_str().is_some_and(|r| !r.is_empty()) && (!open || e["session"] == session))).await,
        "{what}; expected prompt recorded in the requested conversation or, if unspecified, the default; history {:?}, calls {:?}, {}", app.history(), runs(&app), app.report());
    if open {
        assert!(eventually(async || {
            let shown = app.on_screen().await;
            shown.contains(&earlier) && shown.iter().any(|s| s.contains(&prompt))
        }).await, "{what}; expected earlier reply {earlier:?} and prompt on screen together; got {:?}", app.on_screen().await);
    }
    let calls = runs(&app);
    let matching: Vec<_> = calls.iter().filter(|c| c["input"].as_str().unwrap_or_default().contains(&prompt)).collect();
    assert_eq!(matching.len(), 1, "{what}; expected exactly one prompt run; got {calls:?}");
    if open {
        assert!(carries_on(matching[0], &session, &earlier),
            "{what}; expected run continuing {session} (earlier reply {earlier:?}); got {calls:?}");
    }
    check_settings(&app, &what);
}

/// CMD-7
#[tokio::test]
async fn startup_open_alone() {
    let (session, earlier, mut history) = conversation(7200);
    history.extend(conversation(60).2);
    let (app, what) = startup_app(&history, &["--open-conversation", &session], &[]).await;
    assert!(eventually(async || app.on_screen().await.contains(&earlier)).await,
        "{what}; expected earlier reply {earlier:?} on screen; got {:?}", app.on_screen().await);
    assert!(runs(&app).is_empty(), "{what}; expected no prompt run; got {:?}", runs(&app));
}

/// CMD-7
#[tokio::test]
async fn startup_environment_does_not_open_or_prompt() {
    let (session, earlier, mut history) = conversation(7200);
    history.extend(conversation(60).2);
    let prompt = word();
    let (app, what) = startup_app(&history, &[], &[("OPEN_CONVERSATION", &session), ("PROMPT", &prompt)]).await;
    let probe = word();
    let (status, reply) = app.device(HERE).post("/commands", Some(json!({"text":probe,"speak":"none"}))).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{what}; expected POST /commands {probe:?} to succeed; got {status} {reply}");
    let shown = app.on_screen().await;
    let calls = runs(&app);
    assert!(!shown.contains(&earlier) && !calls.iter().any(|c| carries_on(c, &session, &earlier)),
        "{what}; expected {session} not to open or receive {probe:?}; screen {shown:?}, calls {calls:?}");
    assert!(!calls.iter().any(|c| c["input"].as_str().unwrap_or_default().contains(&prompt)),
        "{what}; expected no run of {prompt:?}; got {calls:?}");
}

async fn startup_app(history: &[Value], args: &[&str], extra: &[(&str, &str)]) -> (App, String) {
    use std::os::unix::fs::PermissionsExt;
    let work = support::prepare_work(history);
    // The fake logs its input but not the environment inherited by its commands.
    let wrapper = work.path().join("claude");
    std::fs::write(&wrapper, r#"#!/bin/sh
jq -nc 'env | {SAAMBHA_OPEN_CONVERSATION, SAAMBHA_PROMPT, SAAMBHA_CLAUDE_BIN, SAAMBHA_PORT}' >> "$0.settings"
exec "$SAAMBHA_TEST_AGENT" "$@"
"#).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let fake = support::fake("claude");
    let mut env = extra.to_vec();
    env.push(("TEST_AGENT", &fake));
    let mut flags = args.to_vec();
    flags.extend(["--claude-bin", wrapper.to_str().unwrap()]);
    let what = format!("CMD-7: started with args {flags:?}, settings {env:?}");
    let app = App::start_with_args(work, "claude", &env, &flags).await
        .unwrap_or_else(|e| panic!("{what}; expected startup; got {:?}, {}", e.exited, e.report));
    (app, what)
}

fn check_settings(app: &App, what: &str) {
    let settings = app.file("claude.settings");
    assert!(!settings.is_empty(), "{what}; expected agent command to record its environment; got no records");
    for line in settings.lines() {
        let got: Value = serde_json::from_str(line).unwrap_or_default();
        assert_eq!(got, json!({"SAAMBHA_OPEN_CONVERSATION":null, "SAAMBHA_PROMPT":null,
            "SAAMBHA_CLAUDE_BIN":app.work.path().join("claude"), "SAAMBHA_PORT":app.url.rsplit(':').next()}),
            "{what}; expected agent command without either startup variable but with CLI claude-bin and environment port; got {line}");
    }
}

#[path = "chat/server.rs"]
mod server;
