//! The `builtin` harness's `mcp_servers` (specs/command.md, CMD-6, CMD-2), from the outside: POST /command
//! over HTTPS from this machine, with the stand-in model (support/model.rs) at SAAMBHA_OLLAMA_URL and
//! stand-in MCP servers (support/mcp.rs): one over HTTP, one over stdio (support/mcp). Tools, their
//! results and the images in them are fresh each run; what the model is offered and sent is read from
//! its requests, what the servers are asked from their logs.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::hash::{BuildHasher, RandomState};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::mcp::{HttpMcp, png, stdio_program};
use support::model::{Answer, Model, Step};
use support::{App, HERE};

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..9).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

async fn start(model: &Model) -> App {
    App::start("builtin", &[("OLLAMA_URL", model.url.as_str()), ("BUILTIN_MODEL", &format!("saambha-{}:latest", word()))], &[]).await
}

/// Sends [body] (a fresh text, raw and without history, plus [body]'s options) from this machine; expects 200.
async fn run(app: &App, model: &Model, mut body: Value) -> Value {
    body["text"] = json!(format!("please {}", word()));
    body["raw"] = json!(true);
    body["history"] = json!(false);
    let (status, reply) = app.device(HERE, None).post("/command", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "CMD-6: sent POST /command {body} from this machine on builtin, which supports mcp_servers; expected 200; got {status} {reply}; the model was asked {:?}; {}", model.requests(), app.report());
    reply
}

/// The tool names offered in each model request from the [from]th on that offers any.
fn offered(model: &Model, from: usize) -> Vec<Vec<String>> {
    model.requests().iter().skip(from)
        .filter_map(|(_, b)| b["tools"].as_array().filter(|t| !t.is_empty()).map(|t| t.iter().filter_map(|t| t["function"]["name"].as_str().map(String::from)).collect()))
        .collect()
}

/// A stdio server spec offering [tool], logging to [log], answering [say] and [image].
fn stdio(log: &std::path::Path, tool: &str, say: &str, image: &str) -> Value {
    json!({"command": stdio_program(), "args": [log.to_string_lossy(), tool], "env": {"MCP_SAY": say, "MCP_IMAGE": image}})
}

/// CMD-6, CMD-2: an HTTP server's tool is offered alongside the built-in tools; with tools: [], the HTTP and
/// stdio servers' tools are offered and nothing else (two runs on one app).
#[tokio::test]
async fn the_servers_tools_are_offered_alongside_the_allowed_built_in_tools() {
    let said = word();
    let model = Model::start(Answer::Text(said.clone())).await;
    let (remote, local) = (format!("find_{}", word()), format!("read_{}", word()));
    let server = HttpMcp::start(&remote, &word(), &png(&word())).await;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("mcp.jsonl");
    let app = start(&model).await;

    let servers = json!({word(): {"url": server.url}});
    let reply = run(&app, &model, json!({"mcp_servers": servers})).await;
    let offers = offered(&model, 0);
    let with = offers.iter().find(|t| t.iter().any(|n| n.contains(&remote)));
    assert!(with.is_some_and(|t| t.iter().any(|n| !n.contains(&remote))),
        "CMD-6: sent POST /command with mcp_servers {servers} (no tools option) on builtin, the server offering tool {remote:?}; expected a model request offering {remote:?} alongside the built-in tools; the model was offered {offers:?}; the server got {:?}", server.messages());
    assert_eq!(reply["text"].as_str(), Some(said.as_str()), "CMD-6: sent POST /command with raw and mcp_servers {servers} on builtin, whose model says {said:?}; expected that as text; got {reply}");

    let from = model.requests().len();
    let servers = json!({word(): {"url": server.url}, word(): stdio(&log, &local, &word(), &png(&word()))});
    run(&app, &model, json!({"tools": [], "mcp_servers": servers})).await;
    let offers = offered(&model, from);
    let right = |t: &Vec<String>| t.iter().any(|n| n.contains(&remote)) && t.iter().any(|n| n.contains(&local)) && t.iter().all(|n| n.contains(&remote) || n.contains(&local));
    assert!(!offers.is_empty() && offers.iter().all(right),
        "CMD-6, CMD-2: sent POST /command with tools: [] and mcp_servers {servers} on builtin, offering tools {remote:?} (HTTP) and {local:?} (stdio); expected every model request to offer both and no built-in tool; the model was offered {offers:?}; the stdio server got {:?}",
        std::fs::read_to_string(&log).unwrap_or_default());
}

/// Checks that, after the model [call]ed a tool, its text result [say] and image [image] were sent to the model.
fn check_result(model: &Model, given: &str, call: &str, say: &str, image: &str) {
    let requests: Vec<String> = model.requests().iter().map(|(_, b)| b.to_string()).collect();
    let after: Vec<&String> = requests.iter().skip_while(|r| !r.contains(say)).collect();
    assert!(!after.is_empty(),
        "CMD-6: {given}; {call}; expected the tool's text result {say:?} sent back to the model; it was sent {requests:?}");
    assert!(after.iter().any(|r| r.contains(image)),
        "CMD-6: {given}; {call}, whose result held a PNG image (base64 {image:?}); expected that image forwarded to the model; after the result it was sent {after:?}");
}

/// CMD-6, CMD-2: in one run with an HTTP server (with headers) and a stdio server (with args and env), the
/// model calls each one's tool; each call reaches its server, and each result's text and image reach the model.
#[tokio::test]
async fn the_servers_tools_are_called_and_their_text_and_images_reach_the_model() {
    let (said, token) = (word(), word());
    let (remote, remote_arg, remote_say, remote_image) = (format!("look_{}", word()), word(), word(), png(&word()));
    let (local, local_arg, local_say, local_image) = (format!("read_{}", word()), word(), word(), png(&word()));
    let model = Model::start(Answer::Text(said.clone())).await;
    model.script(&[Step::Call(remote.clone(), json!({"text": remote_arg})), Step::Call(local.clone(), json!({"text": local_arg})), Step::Say(said.clone())]);
    let server = HttpMcp::start(&remote, &remote_say, &remote_image).await;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("mcp.jsonl");
    let app = start(&model).await;
    let servers = json!({word(): {"url": server.url, "headers": {"X-Fresh": token}}, word(): stdio(&log, &local, &local_say, &local_image)});
    let reply = run(&app, &model, json!({"mcp_servers": servers})).await;
    let given = format!("sent POST /command with mcp_servers {servers} on builtin");

    let messages = server.messages();
    let call = messages.iter().find(|(_, m)| m["method"] == "tools/call");
    assert!(call.is_some_and(|(_, m)| m["params"]["name"] == remote.as_str() && m["params"]["arguments"]["text"] == remote_arg.as_str()),
        "CMD-6: {given}; the model called {remote:?} with {{\"text\": {remote_arg:?}}}; expected the HTTP server sent tools/call for {remote:?} with those arguments; it got {messages:?}");
    assert!(messages.iter().all(|(head, _)| head.contains(&format!("x-fresh: {token}"))),
        "CMD-2: {given}; expected every request to the HTTP server to carry header X-Fresh: {token}; it got {messages:?}");
    let stdio_got: Vec<Value> = std::fs::read_to_string(&log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    assert!(stdio_got.iter().any(|m| m["method"] == "tools/call" && m["params"]["name"] == local.as_str() && m["params"]["arguments"]["text"] == local_arg.as_str()),
        "CMD-6: {given}; the model called {local:?} with {{\"text\": {local_arg:?}}}; expected the stdio server sent tools/call for {local:?} with those arguments; it got {stdio_got:?}");

    check_result(&model, &given, &format!("the model called {remote:?} (HTTP)"), &remote_say, &remote_image);
    check_result(&model, &given, &format!("the model called {local:?} (stdio)"), &local_say, &local_image);
    assert_eq!(reply["text"].as_str(), Some(said.as_str()), "CMD-6: {given}; the model called {remote:?} and {local:?}, then said {said:?}; expected that as text; got {reply}");
}
