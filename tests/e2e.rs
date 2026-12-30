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
    assert_eq!(app.device(HERE).get("/status").await.0, StatusCode::OK);
    assert_loopback_listener(&app);
    // API-2: non-localhost peers are refused.
    assert_eq!(app.device(LAN).get("/status").await.0, StatusCode::FORBIDDEN);
}

/// API-3, API-4, ANDROID-1, ANDROID-2 (desktop endpoint only; see android.md)
#[tokio::test]
async fn phone_and_watch_commands_return_replies_with_only_watch_speech_on_desktop() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let local = app.device(HERE);

        let spec = "ANDROID-1, ANDROID-2, API-3, API-4";
        for (device, speak) in [("phone", "none"), ("watch", "desktop")] {
            let text = format!("repeat {}", support::word());
            let body = json!({"text": text, "speak": speak, "typed": false});
            let sent = format!("{spec}: {harness} {device} POST /commands {body}");
            let (status, reply) = local.post("/commands", Some(body)).await;
            let expected = format!("You said: {text}");
            assert!(status == StatusCode::OK && reply["text"] == expected,
                "{sent}: expected 200 with text {expected:?}, got {status} {reply}");
            if speak == "none" {
                assert_eq!(app.spoken(), "", "{sent}: expected desktop silence");
            } else {
                assert!(eventually(async || app.spoken() == expected).await,
                    "{sent}: expected only {expected:?} spoken on desktop, got {:?}", app.spoken());
            }
        }
    }
}

/// API-4, CHAT-31
#[tokio::test]
async fn the_reply_is_spoken_on_the_desktop_and_a_new_command_cuts_it_off() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let local = app.device(HERE);
        app.click_dot().await;
        app.write("voice/speech_seconds", "30");

        local.post("/commands", Some(json!({"text": "tell me a long story"}))).await;
        assert!(eventually(async || app.spoken() == "You said: tell me a long story").await, "{harness}");
        let speaking = app.piper();
        local.post("/commands", Some(json!({"text": "stop", "speak": "none"}))).await;

        assert!(eventually(async || !running(speaking)).await, "{harness}");
        assert!(eventually(async || {
            let screen = app.on_screen().await;
            screen.iter().any(|s| s == "Send") && !screen.iter().any(|s| s == "Pause the reply" || s == "Carry on with the reply")
        }).await,
            "CHAT-31: stopped speech {speaking} with another command; expected pause control gone, saw {:?}", app.on_screen().await);
    }
}

/// CHAT-31
#[tokio::test]
async fn pause_and_carry_on_with_the_rest_of_a_reply() {
    use std::os::unix::fs::PermissionsExt;
    use tokio::time::{Duration, sleep};

    // Append across invocations so restarting the reply cannot erase repeated chunks.
    let work = support::prepare_work(&[]);
    let piper = work.path().join("paced-piper");
    std::fs::write(&piper, format!(r#"#!/bin/sh
"{}" "$@" || exit 1
for chunk in $(seq 1 80); do
    echo "$chunk" >> "$HOME/chunks"
    sleep 0.05
done
"#, support::fake("piper"))).unwrap();
    std::fs::set_permissions(&piper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let app = App::start_with_files(work, "claude", &[("PIPER_BIN", piper.to_str().unwrap())]).await;
    app.click_dot().await;
    let text = support::word();
    let reply = format!("You said: {text}");
    app.device(HERE).post("/commands", Some(json!({"text": text}))).await;
    let pause = "Pause the reply";
    let resume = "Carry on with the reply";
    let shows = async |names: &[&str]| {
        let screen = app.on_screen().await;
        names.iter().all(|name| screen.iter().any(|s| s == name))
    };
    let chunks = || app.file("chunks");
    let expected: String = (1..=80).map(|n| format!("{n}\n")).collect();
    assert!(eventually(async || app.spoken() == reply && !chunks().is_empty() && shows(&[pause, "Send", "Stop"]).await).await,
        "CHAT-31: expected Pause, Send and Stop while speaking {reply:?}, got {:?}, chunks {:?}", app.on_screen().await, chunks());
    app.click(pause).await;
    assert!(eventually(async || shows(&[resume]).await).await,
        "CHAT-31: paused {reply:?}; expected Carry on, saw {:?}", app.on_screen().await);
    let paused = chunks();
    assert!(expected.starts_with(&paused) && paused != expected,
        "CHAT-31: paused {reply:?}; expected part of chunks 1–80 in order, got {paused:?}");
    // Leave the speaker several opportunities to advance while the reply is paused.
    sleep(Duration::from_secs(1)).await;
    assert!(shows(&[&reply, resume, "Stop"]).await && chunks() == paused,
        "CHAT-31: expected {reply:?} still paused at {paused:?}, got {:?}, screen {:?}", chunks(), app.on_screen().await);
    app.click(resume).await;
    assert!(eventually(async || chunks().len() > paused.len() && shows(&[pause]).await).await,
        "CHAT-31: carried on with {reply:?}; expected progress after {paused:?} with Pause available, got {:?}, screen {:?}", chunks(), app.on_screen().await);
    assert!(eventually(async || {
        let screen = app.on_screen().await;
        screen.contains(&reply) && !screen.iter().any(|s| s == pause || s == resume || s == "Stop")
    }).await, "CHAT-31: expected speech controls gone after {reply:?}, saw {:?}", app.on_screen().await);
    assert_eq!(chunks(), expected,
        "CHAT-31: carried on with {reply:?} after {paused:?}; expected chunks 1–80 exactly once in order when Pause disappeared");
}

/// API-5
#[tokio::test]
async fn a_follow_up_continues_the_conversation_and_close_starts_a_new_one() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let local = app.device(HERE);

        local.post("/commands", Some(json!({"text": "first", "speak": "none"}))).await;
        local.post("/commands", Some(json!({"text": "second", "speak": "none"}))).await;
        local.delete("/open").await;
        local.post("/commands", Some(json!({"text": "third", "speak": "none"}))).await;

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
        let hotkey = app.device(HERE);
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
        let local = app.device(HERE);
        let text = random_words(300_000);

        let (status, reply) = local
            .post("/commands", Some(json!({"text": text, "speak": "none"})))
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

/// API-2: inspect the app's listening sockets independently of its HTTP peer checks.
fn assert_loopback_listener(app: &App) {
    use std::fs;
    let port = reqwest::Url::parse(&app.url).unwrap().port_or_known_default().unwrap();
    let sockets: Vec<_> = fs::read_dir(format!("/proc/{}/fd", app.pid())).expect("API-2: cannot inspect app descriptors")
        .flatten().filter_map(|fd| fs::read_link(fd.path()).ok()).collect();
    let mut listeners = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let rows = match fs::read_to_string(table) {
            Err(e) if table.ends_with('6') && e.kind() == std::io::ErrorKind::NotFound => continue,
            result => result.unwrap_or_else(|e| panic!("API-2: cannot inspect {table}: {e}")),
        };
        for row in rows.lines().skip(1) {
            let fields: Vec<_> = row.split_whitespace().collect();
            if fields[3] == "0A" && fields[1].ends_with(&format!(":{port:04X}"))
                && sockets.contains(&format!("socket:[{}]", fields[9]).into()) {
                listeners.push(fields[1].to_owned());
            }
        }
    }
    let localhost = u32::from_ne_bytes(HERE);
    assert_eq!(listeners, [format!("{localhost:08X}:{port:04X}")],
        "API-2: started on port {port}; expected only 127.0.0.1; /proc listeners: {listeners:?}");
}

/// API-8
#[tokio::test]
async fn unknown_path_and_invalid_command_explain_the_error() {
    let app = App::start("claude", &[], &[]).await;
    let local = app.device(HERE);
    let path = format!("/{}", support::word());
    let (status, reply) = local.get(&path).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "API-8: GET {path}; expected 404, got {status} {reply}");
    for path in ["/command", "/watch", "/reset", "/subtasks", "/subtasks/continue"] {
        let body = json!({"text": support::word(), "parent": support::word()});
        let (status, reply) = local.post(path, Some(body.clone())).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "API-8: POST {path} {body}; expected removed route 404, got {status} {reply}");
    }
    let body = json!({"speak": "none"});
    let (status, reply) = local.post("/commands", Some(body.clone())).await;
    let detail = reply["detail"].as_str().unwrap_or_default().to_lowercase();
    // Ignore punctuation and filler words in e.g. “missing field `text`” or “text is required”.
    let words: Vec<_> = detail.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !matches!(*w, "" | "the" | "field" | "is" | "a")).collect();
    let missing_text = words.windows(2).any(|pair| matches!(pair,
        ["missing" | "required", "text"] | ["text", "missing" | "required"]));
    assert!(status == StatusCode::UNPROCESSABLE_ENTITY && missing_text,
        "API-8: POST /commands {body}; expected 422 with detail explaining missing text, got {status} {reply}");
}

/// API-9
#[tokio::test]
async fn local_restart_is_accepted() {
    let app = App::start("claude", &[], &[]).await;
    let body = json!({"args": []});
    let (status, reply) = app.device(HERE).post("/restart", Some(body.clone())).await;
    assert!(status == StatusCode::OK && reply["ok"] == true,
        "API-9: local POST /restart {body}; expected 200 and ok=true, got {status} {reply}");
}
