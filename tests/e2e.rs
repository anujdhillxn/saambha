//! End to end, from the outside (specs/api.yaml): the release binary driven over HTTPS the way
//! the hotkey and CLI use it, and answered on the desktop as a person would. Needs a desktop
//! session (or xvfb-run) with its accessibility bus.

mod support;

use reqwest::StatusCode;
use serde_json::json;
use support::{App, HERE, LAN, eventually, running};

const HARNESSES: [&str; 2] = ["agy", "claude"];

/// API-1, API-2
#[tokio::test]
async fn only_clients_trusting_our_ca_on_localhost_can_connect() {
    let app = App::start("claude", &[], &[]).await;

    assert!(reqwest::get(format!("{}/status", app.url)).await.is_err()); // the system's trust store only
    assert_eq!(app.device(HERE, None).get("/status").await.0, StatusCode::OK);
    // API-2: non-localhost peers are refused.
    assert_eq!(app.device(LAN, None).get("/status").await.0, StatusCode::FORBIDDEN);
}

/// API-3
#[tokio::test]
async fn a_command_with_speak_none_replies_without_speaking() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let local = app.device(HERE, None);

        let (status, reply) = local.post("/command", Some(json!({"text": "what time is it", "speak": "none"}))).await;
        assert_eq!((status, &reply["text"]), (StatusCode::OK, &json!("You said: what time is it")), "{harness}");
        assert_eq!(app.spoken(), "");
    }
}

/// API-4
#[tokio::test]
async fn the_reply_is_spoken_on_the_desktop_and_a_new_command_cuts_it_off() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let local = app.device(HERE, None);
        app.write("voice/speech_seconds", "30");

        local.post("/command", Some(json!({"text": "tell me a long story"}))).await;
        assert!(eventually(async || app.spoken() == "You said: tell me a long story").await, "{harness}");
        let speaking = app.piper();
        local.post("/command", Some(json!({"text": "stop", "speak": "none"}))).await;

        assert!(eventually(async || !running(speaking)).await, "{harness}");
    }
}

/// API-5
#[tokio::test]
async fn a_follow_up_continues_the_conversation_and_reset_starts_a_new_one() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let local = app.device(HERE, None);

        local.post("/command", Some(json!({"text": "first", "speak": "none"}))).await;
        local.post("/command", Some(json!({"text": "second", "speak": "none"}))).await;
        local.post("/reset", None).await;
        local.post("/command", Some(json!({"text": "third", "speak": "none"}))).await;

        let [first, second, third] = app.agent_calls().try_into().unwrap();
        assert_eq!(resumed(&first), None, "{harness}");
        assert_eq!(resumed(&second), Some(started(harness, &first)), "{harness}");
        assert_eq!(resumed(&third), None, "{harness}");
    }
}

/// The session an agent run resumed: Claude Code's --resume, agy's -r.
fn resumed(args: &[String]) -> Option<String> {
    args.iter().position(|a| a == "--resume" || a == "-r").map(|at| args[at + 1].clone())
}

/// The session the first run started: the one Claude Code was given, the one the fake agy made.
fn started(harness: &str, first: &[String]) -> String {
    match harness {
        "claude" => first[first.iter().position(|a| a == "--session-id").unwrap() + 1].clone(),
        _ => "conv-1".into(),
    }
}

/// API-2, API-6
#[tokio::test]
async fn the_hotkey_on_this_machine_needs_no_token() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let hotkey = app.device(HERE, None);
        app.write("voice/speech_seconds", "30");
        app.write("whisper/transcript.txt", " Hello there.\n");

        assert_eq!(hotkey.post("/listen", None).await.0, StatusCode::OK); // a recording starts
        let form = reqwest::multipart::Form::new().part("audio", reqwest::multipart::Part::bytes(b"RIFF-audio".to_vec()).file_name("rec.wav"));
        let (status, reply) = hotkey.send(hotkey.http.post(format!("{}/voice", app.url)).multipart(form)).await;

        assert_eq!((status, reply), (StatusCode::OK, json!({"input": "Hello there.", "text": "You said: Hello there."})), "{harness}");
        assert!(eventually(async || app.spoken() == "You said: Hello there.").await);
        let speaking = app.piper();
        assert_eq!(hotkey.post("/listen", None).await.0, StatusCode::OK); // the next recording cuts it off
        assert!(eventually(async || !running(speaking)).await);
        assert_eq!(hotkey.delete("/listen").await.0, StatusCode::OK); // and ends without a word
    }
}

/// API-10
#[tokio::test]
async fn a_command_of_hundreds_of_kilobytes_reaches_the_agent_whole() {
    let mut failures = vec![];
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let local = app.device(HERE, None);
        let text = random_words(300_000);

        let (status, reply) = local
            .post("/command", Some(json!({"text": text, "speak": "none"})))
            .await;
        let answer = reply["text"].as_str().unwrap_or_default();
        if status != StatusCode::OK || answer != format!("You said: {text}") {
            let short = |v: &serde_json::Value| v.to_string().chars().take(200).collect::<String>();
            failures.push(format!(
                "{harness}: sent a command of {} bytes, expected 200 with text \"You said: \" + the whole command; \
                 got {status}, text of {} bytes ({}), details {}",
                text.len(), answer.len(), short(&reply["text"]), short(&reply["details"]),
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "API-10: a long command should reach the agent whole and get its reply:\n{}",
        failures.join("\n")
    );
}

/// Random words, about [bytes] long, so no command can be expected.
fn random_words(bytes: usize) -> String {
    use std::hash::{BuildHasher, RandomState};
    let state = RandomState::new();
    let mut text = String::with_capacity(bytes + 16);
    let mut i = 0u64;
    while text.len() < bytes {
        let word = state.hash_one(i);
        i += 1;
        text.push_str(&format!("{:x} ", word & 0xffff_ffff));
    }
    text.trim_end().to_string()
}
