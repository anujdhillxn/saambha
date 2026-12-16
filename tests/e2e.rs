//! End to end, from the outside (specs/api.yaml, specs/pairing.md): the release binary driven over
//! HTTPS the way the phone and watch apps, the hotkey and the agent use it, and answered on the desktop
//! as a person would. Requests from 127.0.0.2 and 127.0.0.3 stand in for LAN devices; only 127.0.0.1
//! counts as this machine. Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::json;
use support::{App, HERE, LAN, STRANGER, eventually, running};
use tokio_tungstenite::tungstenite::Message;

const HARNESSES: [&str; 2] = ["agy", "claude"];

/// API-1
#[tokio::test]
async fn only_clients_trusting_our_ca_can_connect() {
    let app = App::start("claude", &[], &[]).await;
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap().trim().to_string();

    assert!(reqwest::get(format!("{}/discover", app.url)).await.is_err()); // the system's trust store only
    assert_eq!(app.device(LAN, None).get("/discover").await, (StatusCode::OK, json!({"service": "saambha", "name": hostname})));
}

/// PAIR-1
#[tokio::test]
async fn an_unpaired_device_is_turned_away() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let device = app.device(LAN, None);

        assert_eq!(device.get("/status").await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(device.post("/command", Some(json!({"text": "hi"}))).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(device.get("/mouse").await.0, StatusCode::UNAUTHORIZED);
        assert!(app.agent_calls().is_empty(), "{harness}");
    }
}

/// PAIR-2, API-3
#[tokio::test]
async fn pair_then_ask() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;

        let (status, reply, asked) = app.ask_to_pair(LAN, "Pixel Watch 4", true).await;
        let device = app.device(LAN, reply["token"].as_str());

        assert_eq!(asked.as_deref(), Some("Pixel Watch 4 (127.0.0.2) wants to connect"), "{harness}");
        assert_eq!(status, StatusCode::OK);
        assert_eq!(device.get("/status").await.1["ok"], true);
        let (status, reply) = device.post("/command", Some(json!({"text": "what time is it", "speak": "none"}))).await;
        assert_eq!((status, &reply["text"]), (StatusCode::OK, &json!("You said: what time is it")), "{harness}");
        assert_eq!(app.spoken(), ""); // the phone speaks this reply itself
    }
}

/// API-4
#[tokio::test]
async fn the_reply_is_spoken_on_the_desktop_and_a_new_command_cuts_it_off() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let device = app.device(LAN, Some(&app.pair("Phone").await));
        app.write("voice/speech_seconds", "30");

        device.post("/command", Some(json!({"text": "tell me a long story"}))).await;
        assert!(eventually(async || app.spoken() == "You said: tell me a long story").await, "{harness}");
        let speaking = app.piper();
        device.post("/command", Some(json!({"text": "stop", "speak": "none"}))).await;

        assert!(eventually(async || !running(speaking)).await, "{harness}");
    }
}

/// API-5
#[tokio::test]
async fn a_follow_up_continues_the_conversation_and_reset_starts_a_new_one() {
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let device = app.device(LAN, Some(&app.pair("Phone").await));

        device.post("/command", Some(json!({"text": "first", "speak": "none"}))).await;
        device.post("/command", Some(json!({"text": "second", "speak": "none"}))).await;
        device.post("/reset", None).await;
        device.post("/command", Some(json!({"text": "third", "speak": "none"}))).await;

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

/// PAIR-3
#[tokio::test]
async fn a_denied_device_gets_403_and_isnt_asked_about_again() {
    let app = App::start("claude", &[], &[]).await;

    let (status, _, _) = app.ask_to_pair(STRANGER, "Stranger", false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    assert_eq!(app.device(STRANGER, None).post("/pair", Some(json!({"name": "Stranger"}))).await.0, StatusCode::FORBIDDEN); // straight away
    assert_eq!(app.prompt().await, None);
}

/// PAIR-4, PAIR-8, PAIR-1, PAIR-2
#[tokio::test]
async fn a_device_removed_from_the_devices_file_is_turned_away() {
    let app = App::start("claude", &[], &[]).await;
    let first_name = random_name();
    let token = app.pair(&first_name).await;
    let kept = app.file("devices.json");

    let removed = app.pair("Remove me").await;
    app.write("devices.json", &kept);

    assert_eq!(app.device(LAN, Some(&removed)).get("/status").await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(app.device(LAN, Some(&token)).get("/status").await.0, StatusCode::OK);

    // PAIR-8: the paired device keeps working, every request, while another pairs.
    let other_ip = random_lan_address();
    let other_name = random_name();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let polling = {
        let (device, done) = (app.device(LAN, Some(&token)), done.clone());
        tokio::spawn(async move {
            let (mut polls, mut bad) = (0, Vec::new());
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                let (status, reply) = device.get("/status").await;
                polls += 1;
                if !status.is_success() {
                    bad.push(format!("{status} {reply}"));
                }
            }
            (polls, bad)
        })
    };
    let (status, reply, asked) = app.ask_to_pair(other_ip, &other_name, true).await;
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let (polls, bad) = polling.await.unwrap();
    let expected = format!("{other_name} ({}) wants to connect", std::net::Ipv4Addr::from(other_ip));
    assert_eq!(asked.as_deref(), Some(expected.as_str()),
        "PAIR-2: sent POST /pair as {other_name:?} from {other_ip:?}, expected the desktop to ask {expected:?}; it showed {asked:?}");
    assert_eq!(status, StatusCode::OK, "PAIR-2: {other_name:?} was allowed; expected 200 with a token, got {status} {reply}");
    assert!(bad.is_empty(),
        "PAIR-8: while {other_name:?} paired, {first_name:?} polled GET /status with its token {polls} times; expected every poll 2xx, {} were not: {bad:?}",
        bad.len());
    let other = reply["token"].as_str().unwrap_or_default().to_string();
    for (name, ip, token) in [(&first_name, LAN, &token), (&other_name, other_ip, &other)] {
        let (status, reply) = app.device(ip, Some(token)).get("/status").await;
        assert_eq!(status, StatusCode::OK,
            "PAIR-8: after {other_name:?} paired, GET /status with {name:?}'s token {token:?}; expected 200, got {status} {reply}");
    }

    // PAIR-8: devices paired back to back all stay paired.
    let (third_name, fourth_name) = (random_name(), random_name());
    let third = app.pair(&third_name).await;
    let fourth = app.pair(&fourth_name).await;
    let devices = app.file("devices.json");
    for (name, token) in [(&third_name, &third), (&fourth_name, &fourth)] {
        let (status, reply) = app.device(LAN, Some(token)).get("/status").await;
        assert_eq!(status, StatusCode::OK,
            "PAIR-8: paired {third_name:?} then {fourth_name:?} back to back, both allowed; GET /status with {name:?}'s token {token:?} expected 200, got {status} {reply}");
        assert!(devices.contains(name.as_str()),
            "PAIR-8: paired {third_name:?} then {fourth_name:?} back to back, both allowed; expected {name:?} in the devices file, it holds: {devices}");
    }
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(app.work.path().join("devices.json")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode & 0o077, 0, "PAIR-8: expected the devices file readable only by its owner; its mode is {mode:o}");

    // PAIR-8: a devices file that isn't devices: no token works, and pairing is refused without replacing it.
    let garbage = format!("not devices {}", random_name());
    app.write("devices.json", &garbage);
    for (name, ip, token) in [(&first_name, LAN, &token), (&other_name, other_ip, &other), (&fourth_name, LAN, &fourth)] {
        let works = eventually(async || app.device(ip, Some(token)).get("/status").await.0 == StatusCode::UNAUTHORIZED).await;
        let (status, reply) = app.device(ip, Some(token)).get("/status").await;
        assert!(works && status == StatusCode::UNAUTHORIZED,
            "PAIR-8, PAIR-1: with the devices file holding {garbage:?}, GET /status with {name:?}'s token; expected 401, got {status} {reply}");
    }
    let (ip, name) = (random_lan_address(), random_name());
    let device = app.device(ip, None);
    let body = json!({ "name": name });
    let asking = tokio::spawn(async move { device.post("/pair", Some(body)).await });
    // If it asks anyway, allow it: pairing must still be refused.
    if app.prompt().await.is_some() {
        app.click("Allow").await;
    }
    let (status, reply) = asking.await.unwrap();
    assert!(status.is_client_error() || status.is_server_error(),
        "PAIR-8: with the devices file holding {garbage:?}, {name:?} sent POST /pair (allowed if asked); expected an error status, got {status} {reply}");
    assert_ne!(status, StatusCode::TOO_MANY_REQUESTS,
        "PAIR-8: with the devices file holding {garbage:?}, {name:?} sent POST /pair with nobody else waiting; expected an error refusing pairing, got 429 {reply}");
    let after = app.file("devices.json");
    assert_eq!(after, garbage, "PAIR-8: POST /pair with the devices file holding {garbage:?} must not replace it; it now holds {after:?}");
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

/// API-7
#[tokio::test]
async fn without_a_mouse_device_the_touchpad_says_why() {
    let app = App::start("claude", &[], &[]).await;
    let token = app.pair("Phone").await;

    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls::pki_types::pem::PemObject::pem_slice_iter(&app.ca_pem()) {
        roots.add(cert.unwrap()).unwrap();
    }
    let tls = rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth();
    let mut request = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(app.url.replace("https", "wss") + "/mouse").unwrap();
    request.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut socket, _) = tokio_tungstenite::connect_async_tls_with_config(request, None, false,
        Some(tokio_tungstenite::Connector::Rustls(tls.into()))).await.unwrap();

    let Some(Ok(Message::Close(Some(frame)))) = socket.next().await else { panic!("not closed with a reason") };
    assert_eq!(u16::from(frame.code), 1011);
    assert!(frame.reason.starts_with("Can't control the mouse: "), "{}", frame.reason);
}

/// API-10
#[tokio::test]
async fn a_command_of_hundreds_of_kilobytes_reaches_the_agent_whole() {
    let mut failures = vec![];
    for harness in HARNESSES {
        let app = App::start(harness, &[], &[]).await;
        let device = app.device(LAN, Some(&app.pair("Pixel 10").await));
        let text = random_words(300_000);

        let (status, reply) = device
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

/// A fresh device name, so no prompt can be expected.
fn random_name() -> String {
    use std::hash::{BuildHasher, RandomState};
    format!("Device {:x}", RandomState::new().hash_one(0u8) & 0xff_ffff)
}

/// A LAN address of its own, other than LAN, STRANGER and this machine.
fn random_lan_address() -> [u8; 4] {
    use std::hash::{BuildHasher, RandomState};
    [127, 0, 0, 4 + (RandomState::new().hash_one(1u8) % 200) as u8]
}

/// POST /pair from [ip] as [name], left waiting until its prompt shows, then dropped unanswered
/// (the device disconnects). Asserts the prompt showed and then closed.
async fn ask_then_hang_up(app: &App, ip: [u8; 4], name: &str) {
    let device = app.device(ip, None);
    let body = json!({ "name": name });
    let asking = tokio::spawn(async move { device.post("/pair", Some(body)).await });
    let expected = format!("{name} ({}) wants to connect", std::net::Ipv4Addr::from(ip));
    let asked = app.prompt().await;
    assert_eq!(asked.as_deref(), Some(expected.as_str()),
        "PAIR-2: sent POST /pair as {name:?} from {ip:?}, expected the desktop to ask {expected:?}; it showed {asked:?}");
    asking.abort(); // drops the request and its connection
    let _ = asking.await;
    let closed = eventually(async || !app.on_screen().await.iter().any(|shown| shown.ends_with("wants to connect"))).await;
    assert!(closed,
        "PAIR-7: the device that asked {expected:?} disconnected before anyone answered, expected its prompt to close; on screen still: {:?}",
        app.on_screen().await);
}

/// PAIR-7, PAIR-2, PAIR-3
#[tokio::test]
async fn a_device_hanging_up_while_waiting_is_not_denied_and_may_ask_again() {
    let app = App::start("claude", &[], &[]).await;
    let ip = random_lan_address();
    let name = random_name();
    ask_then_hang_up(&app, ip, &name).await;

    let (status, reply, asked) = app.ask_to_pair(ip, &name, true).await;
    let expected = format!("{name} ({}) wants to connect", std::net::Ipv4Addr::from(ip));
    assert_eq!(asked.as_deref(), Some(expected.as_str()),
        "PAIR-7: after hanging up unanswered, the same device sent POST /pair again; expected it asked as usual ({expected:?}), the desktop showed {asked:?} (status {status}, reply {reply})");
    assert_eq!(status, StatusCode::OK,
        "PAIR-7: the same device asked again after hanging up and was allowed; expected 200 (a hang-up isn't Deny), got {status} {reply}");
    let token = reply["token"].as_str();
    let (status, status_reply) = app.device(ip, token).get("/status").await;
    assert_eq!(status, StatusCode::OK,
        "PAIR-2: GET /status with the token Allow gave ({token:?}), expected 200, got {status} {status_reply}");
}

/// PAIR-7, PAIR-5, PAIR-2
#[tokio::test]
async fn after_a_device_hangs_up_another_is_asked_not_turned_away() {
    let app = App::start("claude", &[], &[]).await;
    let first = random_lan_address();
    let second = if first == LAN { STRANGER } else { LAN };
    let (first_name, second_name) = (random_name(), random_name());

    // PAIR-5 still holds while the first is really waiting.
    let device = app.device(first, None);
    let body = json!({ "name": first_name });
    let asking = tokio::spawn(async move { device.post("/pair", Some(body)).await });
    assert!(app.prompt().await.is_some(), "PAIR-2: sent POST /pair as {first_name:?}, expected a prompt on the desktop; on screen: {:?}", app.on_screen().await);
    let (status, reply) = app.device(STRANGER, None).post("/pair", Some(json!({"name": "Third"}))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS,
        "PAIR-5: while {first_name:?} waited, another device sent POST /pair; expected 429, got {status} {reply}");
    asking.abort();
    let _ = asking.await;
    let closed = eventually(async || !app.on_screen().await.iter().any(|shown| shown.ends_with("wants to connect"))).await;
    assert!(closed, "PAIR-7: {first_name:?} disconnected unanswered, expected its prompt to close; on screen still: {:?}", app.on_screen().await);

    let (status, reply, asked) = app.ask_to_pair(second, &second_name, true).await;
    let expected = format!("{second_name} ({}) wants to connect", std::net::Ipv4Addr::from(second));
    assert_ne!(status, StatusCode::TOO_MANY_REQUESTS,
        "PAIR-7: after the waiting device hung up, another sent POST /pair; expected it asked as usual, got 429 {reply}");
    assert_eq!(asked.as_deref(), Some(expected.as_str()),
        "PAIR-7: after the waiting device hung up, {second_name:?} sent POST /pair; expected the desktop to ask {expected:?}, it showed {asked:?}");
    assert_eq!(status, StatusCode::OK, "PAIR-2: {second_name:?} was allowed; expected 200 with a token, got {status} {reply}");
    let token = reply["token"].as_str();
    let (status, status_reply) = app.device(second, token).get("/status").await;
    assert_eq!(status, StatusCode::OK, "PAIR-2: GET /status with the token Allow gave ({token:?}), expected 200, got {status} {status_reply}");
}
