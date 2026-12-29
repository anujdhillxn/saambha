//! POST /command's options, sync and async runs, and stopping them (specs/command.md, specs/api.yaml),
//! from the outside: over HTTPS from this machine (127.0.0.1) and from LAN devices (127.0.0.2, 127.0.0.3),
//! with the fake claude standing in for the agent CLI. Runs are kept going with the fake on hang; a run's
//! harness process is found as any process whose working directory is this app's own agent workspace.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use support::word;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, HERE, STRANGER, eventually};

/// The fake claude's calls, as logged: args, input (the prompt), cwd.
fn calls(app: &App) -> Vec<Value> {
    app.file("agent/claude_calls.jsonl").lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Everything a call was given: its record, plus the contents of any file its arguments name.
fn given(call: &Value) -> String {
    let mut all = call.to_string();
    for arg in call["args"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if let Ok(text) = std::fs::read_to_string(arg) {
            all.push_str(&text);
        }
    }
    all
}

/// The live processes running in this app's agent workspace: its harness runs.
fn agent_processes(app: &App) -> Vec<u32> {
    let workspace = std::fs::canonicalize(app.work.path().join("agent")).unwrap_or_else(|_| app.work.path().join("agent"));
    std::fs::read_dir("/proc").into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok() == Some(workspace.clone()))
        .filter(|pid| support::running(*pid as i32))
        .collect()
}

async fn status_of(here: &support::Client, id: &str) -> (StatusCode, Value) {
    here.get(&format!("/command/{id}")).await
}

/// Whether run [id] reaches [want] within 10 seconds, and what GET /command/{id} last said.
async fn reaches(here: &support::Client, id: &str, want: &str) -> (bool, Value) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let last = status_of(here, id).await.1;
        if last["status"] == want || tokio::time::Instant::now() > deadline {
            return (last["status"] == want, last);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Starts [body] with async: true from this machine and returns its run id.
async fn start_async(here: &support::Client, mut body: Value) -> String {
    body["async"] = json!(true);
    let (status, reply) = here.post("/command", Some(body.clone())).await;
    if body["history"] != false { assert!(reply["conversation"].as_str().is_some_and(|c| !c.is_empty()), "CMD-3: POST /command {body}; expected persisted conversation ID, got {reply}"); }
    assert_eq!(status, StatusCode::ACCEPTED, "CMD-3: sent POST /command {body} from this machine; expected 202 with {{\"id\"}}; got {status} {reply}");
    reply["id"].as_str().unwrap_or_else(|| panic!("CMD-3: sent POST /command {body}; expected 202 {{\"id\": \"<run_id>\"}}; got {reply}")).to_string()
}

/// CMD-5
#[tokio::test]
async fn local_only_options_are_refused_from_other_devices() {
    let app = App::start("claude", &[], &[]).await;
    let stranger = app.device(STRANGER);
    let text = word();
    let options = [
        json!({"interrupt_speech": false}), json!({"ui": false}), json!({"history": false}), json!({"raw": true}),
        json!({"system_prompt": word()}), json!({"harness": "claude"}), json!({"model": word()}), json!({"effort": "low"}),
        json!({"max_turns": 2}), json!({"tools": []}), json!({"mcp_servers": {"s": {"command": "true"}}}), json!({"async": true}),
    ];
    for option in options {
        let mut body = option.clone();
        body["text"] = json!(text);
        let (status, reply) = stranger.post("/command", Some(body.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "CMD-5: sent POST /command {body} from a remote device; expected 403; got {status} {reply}");
    }
    let id = word();
    let got = stranger.get(&format!("/command/{id}")).await.0;
    assert_eq!(got, StatusCode::FORBIDDEN, "CMD-5: sent GET /command/{id} from a remote device; expected 403; got {got}");
    let got = stranger.delete(&format!("/command/{id}")).await.0;
    assert_eq!(got, StatusCode::FORBIDDEN, "CMD-5: sent DELETE /command/{id} from a remote device; expected 403; got {got}");
    let got = stranger.post("/stop", Some(json!({"id": id}))).await.0;
    assert_eq!(got, StatusCode::FORBIDDEN, "CMD-5: sent POST /stop {{\"id\": \"{id}\"}} from a remote device; expected 403; got {got}");
    assert!(calls(&app).is_empty(), "CMD-5: every request above should have been refused; the agent was run anyway: {:?}", calls(&app));
}

/// CMD-5
#[tokio::test]
async fn a_task_cannot_be_combined_with_run_options() {
    let app = App::start("claude", &[], &[]).await;
    let here = app.device(HERE);
    let options = [
        json!({"history": false}), json!({"raw": true}), json!({"async": true}), json!({"system_prompt": word()}),
        json!({"harness": "claude"}), json!({"model": word()}), json!({"effort": "low"}), json!({"max_turns": 2}),
        json!({"tools": []}), json!({"mcp_servers": {"s": {"command": "true"}}}),
    ];
    for option in options {
        let mut body = option.clone();
        body["text"] = json!(word());
        body["task"] = json!(word());
        let (status, reply) = here.post("/command", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "CMD-5: sent POST /command {body} from this machine (task with a run option); expected 400; got {status} {reply}");
    }
    assert!(calls(&app).is_empty(), "CMD-5: every request above should have been refused; the agent was run anyway: {:?}", calls(&app));
}

/// CMD-2
#[tokio::test]
async fn invalid_overrides_are_refused() {
    let app = App::start("claude", &[], &[]).await;
    let here = app.device(HERE);
    let invalid = [
        json!({"max_turns": 0}), json!({"harness": word()}), json!({"effort": word()}),
        json!({"mcp_servers": {"s": {}}}), json!({"mcp_servers": {"s": {"url": format!("ftp://{}/", word())}}}),
        json!({"mcp_servers": {"s": "not a spec"}}),
    ];
    for option in invalid {
        let mut body = option.clone();
        body["text"] = json!(word());
        let (status, reply) = here.post("/command", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "CMD-2: sent POST /command {body} from this machine (an invalid override); expected 400; got {status} {reply}");
    }
}

/// CMD-2
#[tokio::test]
async fn valid_overrides_are_accepted_and_kept_to_the_run() {
    let app = App::start("claude", &[], &[]).await;
    let here = app.device(HERE);
    let preferences = app.file("preferences.json");
    let marker = word();
    let text = word();
    let body = json!({"text": text, "speak": "none", "system_prompt": format!("Always say {marker}."), "harness": "claude",
        "max_turns": 3, "tools": [], "mcp_servers": {"a": {"url": "https://127.0.0.1:9/mcp", "headers": {"X-K": word()}}, "b": {"command": "true", "args": [word()], "env": {"K": word()}}}});
    let (status, reply) = here.post("/command", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "CMD-2: sent POST /command {body} from this machine; expected 200; got {status} {reply}, {}", app.report());
    let call = calls(&app).into_iter().find(|c| c["input"].as_str().unwrap_or_default().contains(&text));
    let call = call.unwrap_or_else(|| panic!("CMD-2: sent POST /command {body}; the agent was never run with it: {:?}", calls(&app)));
    assert!(given(&call).contains(&marker), "CMD-2: sent POST /command {body}; expected the run's system prompt to be the one given (containing {marker:?}); the agent was given {call}");
    assert_eq!(app.file("preferences.json"), preferences, "CMD-2: sent POST /command {body}; expected preferences.json unchanged by per-run overrides");
}

/// CMD-3
#[tokio::test]
async fn an_async_run_reports_its_result() {
    let app = App::start("claude", &[], &[]).await;
    let here = app.device(HERE);
    let text = word();
    let id = start_async(&here, json!({"text": text, "speak": "none"})).await;
    let (done, last) = reaches(&here, &id, "done").await;
    assert!(done, "CMD-3: async POST /command {{\"text\": \"{text}\"}}; expected GET /command/{id} to reach status done; last got {last}");
    let (status, reply) = status_of(&here, &id).await;
    assert_eq!((status, &reply["id"]), (StatusCode::OK, &json!(id)), "CMD-3: GET /command/{id}; expected 200 with its id; got {status} {reply}");
    assert!(reply["result"]["text"].as_str().is_some_and(|t| t.contains(&text)) && reply["result"]["input"] == json!(text),
        "CMD-3: GET /command/{id} once done; expected \"result\" the sync reply ({{\"input\": \"{text}\", \"text\": the fake's echo}}); got {reply}");
    let (status, reply) = here.delete(&format!("/command/{id}")).await;
    assert_eq!((status, reply), (StatusCode::OK, json!({"ok": true})), "CMD-3: DELETE /command/{id} of a finished run; expected 200 {{\"ok\": true}} (idempotent)");

    let unknown = word();
    let got = status_of(&here, &unknown).await.0;
    assert_eq!(got, StatusCode::NOT_FOUND, "CMD-3: GET /command/{unknown} (never issued); expected 404; got {got}");
    let got = here.delete(&format!("/command/{unknown}")).await.0;
    assert_eq!(got, StatusCode::NOT_FOUND, "CMD-3: DELETE /command/{unknown} (never issued); expected 404; got {got}");
    let got = here.post("/stop", Some(json!({"id": unknown}))).await.0;
    assert_eq!(got, StatusCode::NOT_FOUND, "CMD-4: POST /stop {{\"id\": \"{unknown}\"}} (never issued); expected 404; got {got}");
}

/// CMD-3
#[tokio::test]
async fn cancelling_an_async_run_ends_its_harness_process() {
    let app = App::start("claude", &[], &[]).await;
    let here = app.device(HERE);
    app.write("agent/claude_mode", "hang");
    let id = start_async(&here, json!({"text": word(), "speak": "none"})).await;
    assert!(app.until("started an async run", async || !agent_processes(&app).is_empty()).await, "CMD-3: started an async run; the agent was never run");
    let (status, reply) = status_of(&here, &id).await;
    assert_eq!(reply["status"], "running", "CMD-3: GET /command/{id} of a hanging run; expected status running; got {status} {reply}");

    let (status, reply) = here.delete(&format!("/command/{id}")).await;
    assert_eq!((status, &reply), (StatusCode::OK, &json!({"ok": true})), "CMD-3: DELETE /command/{id} of a running run; expected 200 {{\"ok\": true}}; got {status} {reply}");
    assert!(eventually(async || agent_processes(&app).is_empty()).await,
        "CMD-3: DELETE /command/{id}; expected its harness process ended at once; still running: {:?}", agent_processes(&app));
    let (_, reply) = status_of(&here, &id).await;
    assert_eq!(reply["status"], "cancelled", "CMD-3: GET /command/{id} after DELETE; expected status cancelled; got {reply}");
    let (status, reply) = here.delete(&format!("/command/{id}")).await;
    assert_eq!((status, reply), (StatusCode::OK, json!({"ok": true})), "CMD-3: DELETE /command/{id} again; expected 200 {{\"ok\": true}} (idempotent)");
}

/// CMD-3
#[tokio::test]
async fn a_sync_run_ends_when_its_client_goes_away() {
    let app = App::start("claude", &[], &[]).await;
    app.write("agent/claude_mode", "hang");
    let here = app.device(HERE);
    let body = json!({"text": word(), "speak": "none", "ui": false});
    let sent = here.http.post(format!("{}/command", app.url)).json(&body).timeout(Duration::from_secs(3)).send().await;
    assert!(sent.is_err(), "CMD-3: sync POST /command {body} on a hanging agent; expected no reply within 3 s; got {sent:?}");
    assert!(app.until("closed a sync request", async || agent_processes(&app).is_empty() && !calls(&app).is_empty()).await,
        "CMD-3: closed the connection of sync POST /command {body} before it finished; expected its harness process cancelled at once; still running: {:?}, calls: {:?}",
        agent_processes(&app), calls(&app));
}


/// CMD-1: interrupt_speech, history, raw, ui and concurrent history: false runs, on one app.
#[tokio::test]
async fn run_flags_change_only_their_side_effects() {
    let work = support::prepare_work(&[]);
    let desktop_prompt = word();
    std::fs::write(work.path().join("agent/system-prompt.md"), format!("Reply to the user, {desktop_prompt}.")).unwrap();
    let app = App::start_with_files(work, "claude", &[]).await;
    let here = app.device(HERE);

    // interrupt_speech
    app.write("voice/speech_seconds", "30");
    let story = word();
    here.post("/command", Some(json!({"text": story}))).await;
    assert!(eventually(async || app.spoken().contains(&story)).await,
        "CMD-1 (setup): sent POST /command {{\"text\": \"{story}\"}} from this machine, expecting its reply spoken on the desktop to then test interrupt_speech; spoken: {:?}", app.spoken());
    let speaking = app.piper();
    let body = json!({"text": word(), "speak": "none", "interrupt_speech": false});
    let (status, reply) = here.post("/command", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "CMD-1: sent POST /command {body}; expected 200; got {status} {reply}");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(support::running(speaking), "CMD-1: sent POST /command {body} while the desktop was speaking; expected speech left playing; it stopped");
    let body = json!({"text": word(), "speak": "none", "interrupt_speech": true});
    here.post("/command", Some(body.clone())).await;
    assert!(eventually(async || !support::running(speaking)).await, "CMD-1: sent POST /command {body} while the desktop was speaking; expected speech stopped");

    // history: false
    let before = app.history();
    let secret = word();
    let body = json!({"text": secret, "speak": "none", "history": false});
    let (status, reply) = here.post("/command", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "CMD-1: sent POST /command {body} from this machine; expected 200; got {status} {reply}");
    let call = calls(&app).into_iter().last().unwrap_or_default();
    let resumed = call["args"].as_array().into_iter().flatten().any(|a| a == "--resume");
    assert!(!resumed, "CMD-1: sent POST /command {body} after earlier commands in the conversation; expected an ephemeral run not resuming its session; the agent was given {call}");
    assert!(!call["input"].as_str().unwrap_or_default().contains(&story), "CMD-1: sent {body}; expected no history read into the run; the prompt held the earlier command {story:?}: {call}");
    let after = app.history();
    assert!(!serde_json::to_string(&after).unwrap().contains(&secret), "CMD-1: sent POST /command {body}; expected nothing written to history; history now: {after:?}");
    assert_eq!(after.len(), before.len(), "CMD-1: sent POST /command {body}; expected history unchanged; before {before:?}, after {after:?}");

    // raw
    let text = word();
    let body = json!({"text": format!("  {text}  "), "raw": true, "speak": "none"});
    let (status, reply) = here.post("/command", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "CMD-1: sent POST /command {body} from this machine; expected 200; got {status} {reply}, {}", app.report());
    let keys: Vec<&String> = reply.as_object().map(|o| o.keys().collect()).unwrap_or_default();
    assert_eq!(keys.len(), 2, "CMD-1: sent POST /command {body}; expected exactly {{\"input\", \"text\"}} (no details, ui or next); got {reply}");
    assert_eq!(reply["input"], json!(text), "CMD-1: sent POST /command {body}; expected \"input\" the trimmed text; got {reply}");
    assert!(reply["text"].as_str().is_some_and(|t| t.contains(&text)), "CMD-1: sent POST /command {body}; expected \"text\" the model's plain reply (the fake echoes the prompt); got {reply}");
    let call = calls(&app).into_iter().last().unwrap_or_default();
    assert!(!given(&call).contains(&desktop_prompt), "CMD-1: sent POST /command {body}; expected Saambha's desktop system prompt (system-prompt.md, containing {desktop_prompt:?}) left out; the agent was given {call}");

    // ui: false, and history: false runs at the same time
    assert!(eventually(async || app.descriptions().await.iter().any(|d| d == "Ready")).await,
        "CMD-1 (setup): with no run going, expected the dot \"Ready\"; descriptions: {:?}", app.descriptions().await);
    app.write("agent/claude_mode", "hang");
    let (ta, tb) = (word(), word());
    let a = start_async(&here, json!({"text": ta, "history": false, "ui": false, "speak": "none"})).await;
    let b = start_async(&here, json!({"text": tb, "history": false, "ui": false, "speak": "none"})).await;
    assert!(app.until("started two async history: false, ui: false runs", async || agent_processes(&app).len() >= 2).await,
        "CMD-1: started two async history: false runs on a hanging agent; expected both running at once; running: {:?}, calls: {:?}", agent_processes(&app), calls(&app));
    for id in [&a, &b] {
        let (status, reply) = status_of(&here, id).await;
        assert_eq!((status, reply["status"].clone()), (StatusCode::OK, json!("running")), "CMD-1, CMD-3: GET /command/{id} of one of two concurrent history: false runs; expected 200 status running; got {status} {reply}");
    }
    let until = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < until {
        let shown = app.descriptions().await;
        assert!(shown.iter().any(|d| d == "Ready"), "CMD-1: two ui: false runs are going; expected the dot left \"Ready\"; descriptions: {shown:?}");
        let names = app.on_screen().await;
        assert!(!names.iter().any(|n| n.contains(&ta) || n.contains(&tb)), "CMD-1: ui: false runs of {ta:?} and {tb:?} are going; expected the chat panel untouched; on screen: {names:?}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    here.delete(&format!("/command/{a}")).await;
    here.delete(&format!("/command/{b}")).await;
}

/// CMD-4: /stop with an id, then without one, on one app.
#[tokio::test]
async fn stop_cancels_desktop_runs_or_the_one_named() {
    let app = App::start("claude", &[], &[]).await;
    let here = app.device(HERE);
    app.write("voice/speech_seconds", "30");
    let story = word();
    here.post("/command", Some(json!({"text": story}))).await;
    assert!(eventually(async || app.spoken().contains(&story)).await,
        "CMD-4 (setup): sent POST /command {{\"text\": \"{story}\"}}, expecting its reply spoken on the desktop; spoken: {:?}", app.spoken());
    let speaking = app.piper();

    app.write("agent/claude_mode", "hang");
    let quiet = json!({"interrupt_speech": false, "speak": "none"});
    let with = |extra: Value| { let mut b = quiet.clone(); b["text"] = json!(word()); for (k, v) in extra.as_object().unwrap() { b[k] = v.clone(); } b };
    let desktop = start_async(&here, with(json!({}))).await;
    let named = start_async(&here, with(json!({"ui": false, "history": false}))).await;
    let headless = start_async(&here, with(json!({"ui": false, "history": false}))).await;
    assert!(app.until("started three runs", async || agent_processes(&app).len() >= 3).await,
        "CMD-4 (setup): started three hanging async runs; expected all running; running: {:?}, calls: {:?}", agent_processes(&app), calls(&app));

    let (status, reply) = here.post("/stop", Some(json!({"id": named}))).await;
    assert_eq!(status, StatusCode::OK, "CMD-4: POST /stop {{\"id\": \"{named}\"}}; expected 200; got {status} {reply}");
    let (cancelled, last) = reaches(&here, &named, "cancelled").await;
    assert!(cancelled, "CMD-4: POST /stop {{\"id\": \"{named}\"}}; expected that run cancelled; GET says {last}");
    for other in [&desktop, &headless] {
        let (_, reply) = status_of(&here, other).await;
        assert_eq!(reply["status"], "running", "CMD-4: POST /stop {{\"id\": \"{named}\"}}; expected only that run cancelled, {other} left running; GET says {reply}");
    }
    assert!(support::running(speaking), "CMD-4: POST /stop {{\"id\": \"{named}\"}}; expected only that run cancelled, desktop speech left playing; it stopped");

    let (status, _) = here.post("/stop", None).await;
    assert_eq!(status, StatusCode::OK, "CMD-4: POST /stop with no body; expected 200");
    let (cancelled, last) = reaches(&here, &desktop, "cancelled").await;
    assert!(cancelled, "CMD-4: POST /stop with no body; expected the async ui: true run {desktop} status \"cancelled\"; GET says {last}");
    assert!(eventually(async || !support::running(speaking)).await, "CMD-4: POST /stop with no body; expected desktop speech stopped");
    let (_, reply) = status_of(&here, &headless).await;
    assert_eq!(reply["status"], "running", "CMD-4: POST /stop with no body; expected the ui: false run {headless} left running; GET says {reply}");
    assert!(eventually(async || agent_processes(&app).len() == 1).await,
        "CMD-4: POST /stop with no body; expected only the ui: false run's harness process left; running: {:?}", agent_processes(&app));
    here.delete(&format!("/command/{headless}")).await;
}

/// CMD-5: a harness that doesn't support an option refuses it by name. The spec doesn't say which harness
/// lacks which option, so each is tried on every harness but the fully featured claude and agy (CMD-6): any 400
/// must name the option, a 200 means it's supported, and at least one harness must refuse at least one of them.
#[tokio::test]
async fn an_unsupported_option_is_refused_by_name() {
    let app = App::start("claude", &[("CODEX_BIN", &support::fake_codex())], &[]).await;
    let here = app.device(HERE);
    let options = [
        ("mcp_servers", json!({"s": {"command": "true"}})),
        ("max_turns", json!(2)),
        ("tools", json!([])),
    ];
    let mut refused = Vec::new();
    let mut answers = Vec::new();
    for harness in ["codex", "builtin"] {
        for (name, value) in &options {
            let body = json!({"text": word(), "speak": "none", "harness": harness, name.to_string(): value});
            let request = here.http.post(format!("{}/command", app.url)).json(&body).timeout(Duration::from_secs(10)).send().await;
            let Ok(response) = request else { answers.push(format!("{body} -> no answer in 10 s")); continue };
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            answers.push(format!("{body} -> {status} {text}"));
            if status == StatusCode::BAD_REQUEST {
                assert!(text.contains(name), "CMD-5: sent POST /command {body} from this machine; got 400 for an option {harness} doesn't support, expected the body to name {name:?}; got {text:?}");
                refused.push(format!("{harness}/{name}"));
            }
        }
    }
    assert!(!refused.is_empty(), "CMD-5: tried mcp_servers, max_turns and tools on codex and builtin; expected some harness to refuse some unsupported option with 400 naming it; none did: {answers:?}");
}

/// The app, with agy's folder (its AGY_WORKSPACE) in place, where the fake agy logs runs made in their own folders.
async fn start_with_agy() -> App {
    let app = App::start("claude", &[], &[]).await;
    std::fs::create_dir_all(app.work.path().join("agy")).unwrap();
    app
}

/// The fake agy's calls, as logged in agy's folder: args, input, the prompt it saw, its MCP servers, and
/// whether it was denied the shell.
fn agy_calls(app: &App) -> Vec<Value> {
    app.file("agy/agy_calls.jsonl").lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Sends [body] (with harness agy) from this machine, expecting 200, and returns the reply and agy's call for it.
async fn run_on_agy(app: &App, mut body: Value) -> (Value, Value) {
    let text = word();
    body["text"] = json!(text);
    body["speak"] = json!("none");
    body["harness"] = json!("agy");
    let (status, reply) = app.device(HERE).post("/command", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "CMD-6: sent POST /command {body} from this machine; agy supports every run option, so expected 200; got {status} {reply}, {}", app.report());
    let call = agy_calls(app).into_iter().find(|c| c["input"].as_str().unwrap_or_default().contains(&text));
    let call = call.unwrap_or_else(|| panic!("CMD-6: sent POST /command {body}; got 200 {reply} but agy was never run with {text:?}; agy calls: {:?}", agy_calls(app)));
    (reply, call)
}

/// CMD-6, CMD-1, CMD-2: on agy, each run option takes effect (one app for all, to save startups):
/// - history: false runs without resuming the active conversation's session.
/// - raw: true returns the plain text reply, without Saambha's prompt or details/ui/next.
/// - a per-run system_prompt is the prompt agy sees.
/// - tools: [] takes away the shell.
/// - mcp_servers attaches exactly the servers given, url and command alike.
#[tokio::test]
async fn agy_takes_every_run_option() {
    let app = start_with_agy().await;
    {
        let (_, first) = run_on_agy(&app, json!({})).await;
        let (_, second) = run_on_agy(&app, json!({})).await;
        let resumes = |c: &Value| c["args"].as_array().is_some_and(|a| a.iter().any(|x| x == "-r"));
        assert!(resumes(&second), "CMD-6: sent two POST /command runs on agy with history (the default); expected the second to resume the first's session ({first}); agy was given {second}");
        let (_, ephemeral) = run_on_agy(&app, json!({"history": false})).await;
        assert!(!resumes(&ephemeral), "CMD-6: sent POST /command with history: false on agy after earlier runs; expected it not to resume their session; agy was given {ephemeral}");
    }
    {
        let (reply, call) = run_on_agy(&app, json!({"raw": true})).await;
        let said = format!("You said: {}", reply["input"].as_str().unwrap_or_default());
        assert_eq!(reply["text"].as_str(), Some(said.as_str()), "CMD-6: sent POST /command with raw: true on agy, whose reply is {said:?}; expected text to be that plain reply; got {reply}");
        for key in ["details", "ui", "next"] {
            assert!(reply.get(key).is_none(), "CMD-6: sent POST /command with raw: true on agy; expected no {key:?} in the reply; got {reply}");
        }
        assert!(call["prompt"].is_null(), "CMD-6: sent POST /command with raw: true on agy; expected Saambha's desktop system prompt omitted; agy saw prompt {}", call["prompt"]);
    }
    {
        let marker = word();
        let (_, call) = run_on_agy(&app, json!({"system_prompt": format!("Always say {marker}.")})).await;
        assert!(call["prompt"].as_str().unwrap_or_default().contains(&marker), "CMD-6: sent POST /command with system_prompt \"Always say {marker}.\" on agy; expected agy's prompt to contain {marker:?}; agy saw prompt {}", call["prompt"]);
    }
    {
        let (_, call) = run_on_agy(&app, json!({"tools": []})).await;
        assert_eq!(call["run_command_denied"], json!(true), "CMD-6: sent POST /command with tools: [] on agy; expected its shell (run_command) denied; agy was given {call}");
    }
    {
        let (remote, local, arg, url) = (word(), word(), word(), format!("https://127.0.0.1:9/{}", word()));
        let servers = json!({remote.clone(): {"url": url}, local.clone(): {"command": "true", "args": [arg]}});
        let (_, call) = run_on_agy(&app, json!({"mcp_servers": servers})).await;
        let got = &call["mcp_servers"];
        let attached = |name: &str, want: &str| got.get(name).is_some_and(|s| s.to_string().contains(want));
        assert!(attached(&remote, &url) && attached(&local, &arg), "CMD-6: sent POST /command with mcp_servers {servers} on agy; expected agy given server {remote:?} at {url:?} and {local:?} running `true {arg}`; agy was given MCP servers {got}");
    }
}

/// CMD-6, CMD-2: on agy, max_turns caps the agent's turns: with an agent that needs two turns, max_turns: 1
/// ends the run before its reply, and max_turns: 2 lets it finish.
#[tokio::test]
async fn agy_stops_at_max_turns() {
    let app = start_with_agy().await;
    std::fs::write(app.work.path().join("agy/agy_mode"), "two-turns").unwrap();
    let (reply, call) = run_on_agy(&app, json!({"max_turns": 2, "raw": true})).await;
    let said = format!("You said: {}", reply["input"].as_str().unwrap_or_default());
    assert_eq!(reply["text"].as_str(), Some(said.as_str()), "CMD-6: sent POST /command with max_turns: 2 (and raw) on agy, to an agent taking two turns; expected it to finish with {said:?}; got {reply}; agy was given {call}");
    let text = word();
    let body = json!({"text": text, "speak": "none", "harness": "agy", "max_turns": 1, "raw": true});
    let (status, reply) = app.device(HERE).post("/command", Some(body.clone())).await;
    assert!(!reply.to_string().contains(&format!("You said: {text}")), "CMD-6: sent POST /command {body} on agy, to an agent taking two turns; expected the run stopped after one turn, before its reply; got {status} {reply}; agy calls: {:?}", agy_calls(&app));
}


fn cli_json(app: &App, args: &[&str]) -> Value {
    let out = app.cli(args, &[], None);
    assert!(out.status.success(), "CMD-9: expected saambha {args:?} to succeed; got {out:?}");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("CMD-9: expected JSON from saambha {args:?}; got {out:?}"))
}

/// CMD-3, CMD-4, CMD-9, SUBTASK-5, DOT-1
#[tokio::test]
async fn cli_controls_the_same_background_runs_as_https() {
    let app = App::start("claude", &[], &[]).await;
    let here = app.device(HERE);
    let prompt = format!("--{}", word());
    let reply = cli_json(&app, &["command","run","--json","--raw","--async=false","--typed=true","--ui","false",
        "--interrupt-speech=false","--tools","","--max-turns=2","--mcp-servers","{}","--",&prompt]);
    assert!(reply["input"] == prompt && reply["text"].as_str().is_some_and(|s| s.contains(&prompt)) && reply.get("details").is_none(),
        "CMD-9: raw CLI run with -- {prompt}; expected raw echo, got {reply}");
    let status = cli_json(&app, &["status"]);
    assert!(status["ok"] == true && status["has_session"] == true, "CMD-9: status after {prompt}; expected open session, got {status}");
    let parent = calls(&app).last().map(|c| c["conversation"].clone()).unwrap_or_default();
    let parent = parent.as_str().unwrap_or_else(|| panic!("CMD-3: expected parent ID after {prompt}; calls {:?}", calls(&app)));
    app.write("agent/claude_mode", "hang");
    let child = cli_json(&app, &["command","run","--async","--json","--parent",parent,&word()]);
    let id = child["id"].as_str().unwrap_or_else(|| panic!("CMD-9: async child of {parent}; expected run ID, got {child}"));
    assert!(child["conversation"].is_string() && child["conversation"] != parent && eventually(async || app.descriptions().await.iter().any(|s| s.ends_with(" · 1 running"))).await,
        "SUBTASK-5 DOT-1: expected fresh child of {parent} and one running, got {child}, {:?}", app.descriptions().await);
    assert_eq!(cli_json(&app, &["stop"])["ok"], true, "CMD-9: stop with child {child}; expected ok");
    let got = cli_json(&app, &["command","get",id]);
    assert!(got["id"] == id && got["status"] == "running", "CMD-4: stop must spare child {child}; got {got}");
    assert_eq!(cli_json(&app, &["command","delete",id])["ok"], true, "CMD-9: delete {id}; expected ok");
    let (cancelled,last) = reaches(&here,id,"cancelled").await;
    assert!(cancelled, "CMD-3: CLI deleted {id}; expected cancelled over HTTPS, got {last}");
    let run = start_async(&here,json!({"text":word(),"history":false,"ui":false})).await;
    assert_eq!(cli_json(&app,&["stop","--id",&run])["ok"],true,"CMD-9: stop --id {run}; expected ok");
    let (cancelled,last) = reaches(&here,&run,"cancelled").await;
    assert!(cancelled,"CMD-4: CLI stopped {run}; expected cancelled, got {last}");
    assert_eq!(cli_json(&app,&["reset"])["ok"],true,"CMD-9: reset after {parent}; expected ok");
    for args in [vec!["command","run","--unknown",&prompt],vec!["command","get"],vec!["command","delete",&prompt[2..]]] {
        let out = app.cli(&args,&[],None);
        assert!(!out.status.success() && !out.stderr.is_empty(),"CMD-9: {args:?}; expected failure with reason, got {out:?}");
    }
}
