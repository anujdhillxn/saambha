//! A text command's request (POST /command): its options, and what it answers.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::agent::McpServer;
use crate::agent::reply::Reply;

#[derive(Deserialize)]
pub(super) struct CommandRequest {
    pub(super) text: String,
    /// "desktop": speak the reply here; "none": the app speaks it.
    #[serde(default)]
    pub(super) speak: Option<String>,
    /// Typed, not spoken (e.g. `saambha ask`): answered in full, not made for speech.
    #[serde(default)]
    pub(super) typed: bool,
    /// Run as this task, in its own conversation (`saambha task <name> ...`).
    #[serde(default)]
    pub(super) task: Option<String>,
    // The rest only from this machine (specs/command.md).
    pub(super) interrupt_speech: Option<bool>,
    pub(super) ui: Option<bool>,
    pub(super) history: Option<bool>,
    pub(super) raw: Option<bool>,
    #[serde(rename = "async")]
    pub(super) background: Option<bool>,
    pub(super) system_prompt: Option<String>,
    pub(super) harness: Option<String>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    /// Checked here, so a wrong one is a 400 like the other options' wrong values.
    pub(super) max_turns: Option<Value>,
    pub(super) tools: Option<Vec<String>>,
    pub(super) mcp_servers: Option<Value>,
}

impl CommandRequest {
    /// Whether it sets an option for this run only.
    pub(super) fn overrides(&self) -> bool {
        self.system_prompt.is_some() || self.harness.is_some() || self.model.is_some() || self.effort.is_some()
            || self.max_turns.is_some() || self.tools.is_some() || self.mcp_servers.is_some()
    }

    /// Whether it sets anything only this machine may.
    pub(super) fn local_only(&self) -> bool {
        self.overrides() || [self.interrupt_speech, self.ui, self.history, self.raw, self.background].iter().any(Option::is_some)
    }
}

/// Stops a run when the request waiting for it is dropped, as when its client gives up: once the run is
/// done, it stops nothing.
pub(super) struct StopOnDrop(pub(super) Arc<Notify>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

/// What a command [input] got as [reply]: only its text if [raw].
pub(super) fn answered(input: &str, reply: &Reply, raw: bool) -> Value {
    if raw {
        return json!({ "input": input, "text": reply.summary });
    }
    json!({ "input": input, "text": reply.summary, "details": crate::agent::reply::as_text(&reply.details),
            "ui": crate::agent::reply::component(&reply.details), "next": reply.next })
}

/// The max_turns [given], if any: a whole number, at least 1.
pub(super) fn max_turns(given: Option<&Value>) -> Result<Option<u32>, String> {
    given.map(|turns| turns.as_u64().filter(|&turns| turns >= 1).and_then(|turns| u32::try_from(turns).ok())
        .ok_or_else(|| format!("max_turns must be a whole number of at least 1, not {turns}"))).transpose()
}

/// The MCP servers [given], by name, if any.
pub(super) fn mcp_servers(given: Option<&Value>) -> Result<BTreeMap<String, McpServer>, String> {
    let Some(given) = given else { return Ok(BTreeMap::new()) };
    let servers = given.as_object().ok_or("mcp_servers must map names to servers")?;
    servers.iter().map(|(name, spec)| mcp_server(name, spec).map(|server| (name.clone(), server)).map_err(|why| format!("The MCP server {name:?} {why}"))).collect()
}

/// The MCP server [spec] describes: a URL, with headers, or a command, with args and env.
fn mcp_server(name: &str, spec: &Value) -> Result<McpServer, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err("needs a name of letters, digits, _ and - only".into());
    }
    let spec = spec.as_object().ok_or("must be an object")?;
    let only = |keys: &[&str]| match spec.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(format!("has {key:?}, which it can't with {:?}", keys[0])),
        None => Ok(()),
    };
    let texts = |key: &str| -> Result<BTreeMap<String, String>, String> {
        let Some(given) = spec.get(key) else { return Ok(BTreeMap::new()) };
        given.as_object().and_then(|map| map.iter().map(|(name, value)| Some((name.clone(), value.as_str()?.to_string()))).collect())
            .ok_or_else(|| format!("needs {key} to map names to strings"))
    };
    match (spec.get("url"), spec.get("command")) {
        (Some(url), None) => {
            only(&["url", "headers"])?;
            let url = url.as_str().filter(|url| ["http://", "https://"].iter().any(|scheme| url.strip_prefix(scheme).is_some_and(|rest| !rest.is_empty())))
                .ok_or("needs an http(s) url")?;
            Ok(McpServer::Http { url: url.into(), headers: texts("headers")? })
        }
        (None, Some(command)) => {
            only(&["command", "args", "env"])?;
            let command = command.as_str().filter(|command| !command.trim().is_empty()).ok_or("needs a command to run")?;
            let args = match spec.get("args") {
                None => Vec::new(),
                Some(args) => args.as_array().and_then(|args| args.iter().map(|arg| arg.as_str().map(String::from)).collect())
                    .ok_or("needs args to be strings")?,
            };
            Ok(McpServer::Stdio { command: command.into(), args, env: texts("env")? })
        }
        _ => Err("needs either a url or a command".into()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use axum::http::{Method, StatusCode};

    use super::*;
    use crate::server::api::tests::{call, lan, local, paired, serve_as, soon};
    use crate::services::fakes::world;

    // CMD-1
    #[tokio::test]
    async fn a_raw_run_without_history_answers_in_plain_text_and_leaves_the_history_and_the_dot_be() {
        let w = world();

        let request = json!({"text": " hi ", "raw": true, "history": false, "ui": false, "interrupt_speech": false, "speak": "none"});
        let reply = call(&w, Method::POST, "/command", Some(request), local(), None).await;

        assert_eq!(reply, (StatusCode::OK, json!({"input": "hi", "text": r#"{"say":"You said: hi"}"#})));
        assert_eq!(*w.assistant.asked.lock().unwrap(), ["hi"]); // not marked for Saambha's prompt
        let options = w.assistant.options.lock().unwrap()[0].clone();
        assert!(options.raw && options.ephemeral && options.picks.is_none());
        assert!(w.services.history.entries().is_empty());
        assert_eq!(w.services.open.get(), None);
        assert!(w.assistant.tasks.lock().unwrap().iter().all(Option::is_none)); // the dot showed nothing
        assert!(w.assistant.steps.lock().unwrap().iter().all(Vec::is_empty));
        assert_eq!(w.speaker.stops.load(Ordering::SeqCst), 0);
    }

    // CMD-2
    #[tokio::test]
    async fn overrides_apply_to_the_run_only() {
        let w = world();
        let request = json!({"text": "hi", "history": false, "harness": "claude", "system_prompt": "Be terse.", "max_turns": 3,
                             "tools": [], "mcp_servers": {"files": {"command": "mcp-files", "args": ["--ro"]}, "web": {"url": "https://mcp.example/x", "headers": {"A": "b"}}}});

        assert_eq!(call(&w, Method::POST, "/command", Some(request), local(), None).await.0, StatusCode::OK);

        let options = w.claude.options.lock().unwrap()[0].clone();
        assert_eq!(options.picks.map(|p| (p.harness, p.model)), Some(("claude".to_string(), "haiku".to_string())));
        assert_eq!((options.system_prompt.as_deref(), options.max_turns, options.tools), (Some("Be terse."), Some(3), Some(vec![])));
        assert_eq!(options.mcp_servers["files"], McpServer::Stdio { command: "mcp-files".into(), args: vec!["--ro".into()], env: BTreeMap::new() });
        assert_eq!(options.mcp_servers["web"], McpServer::Http { url: "https://mcp.example/x".into(), headers: BTreeMap::from([("A".into(), "b".into())]) });
        assert!(w.assistant.asked.lock().unwrap().is_empty());
        assert!(!w.dir.path().join("preferences.json").exists());
    }

    // CMD-2, CMD-5
    #[tokio::test]
    async fn wrong_options_and_what_the_harness_cant_do_are_turned_away() {
        let w = world();
        w.claude.unsupported.lock().unwrap().push("max_turns");
        for wrong in [json!({"harness": "nope"}), json!({"model": "nope"}), json!({"effort": "nope"}), json!({"harness": "claude", "effort": "off"}),
                      json!({"max_turns": 0}), json!({"max_turns": -1}), json!({"max_turns": "3"}),
                      json!({"mcp_servers": []}), json!({"mcp_servers": {"x": {}}}), json!({"mcp_servers": {"x": {"url": "ftp://a"}}}),
                      json!({"mcp_servers": {"x": {"url": "https://a", "command": "b"}}}), json!({"mcp_servers": {"x": {"command": ""}}}),
                      json!({"mcp_servers": {"x": {"command": "a", "args": [1]}}}), json!({"mcp_servers": {"x": {"url": "https://a", "headers": {"A": 1}}}}),
                      json!({"mcp_servers": {"x y": {"command": "a"}}}),
                      json!({"task": "job-search", "history": false}), json!({"task": "job-search", "raw": true}),
                      json!({"task": "job-search", "async": true}), json!({"task": "job-search", "model": "haiku"})] {
            let mut request = wrong.clone();
            request["text"] = json!("hi");
            assert_eq!(call(&w, Method::POST, "/command", Some(request), local(), None).await.0, StatusCode::BAD_REQUEST, "{wrong}");
        }
        let (status, reply) = call(&w, Method::POST, "/command", Some(json!({"text": "hi", "harness": "claude", "max_turns": 2})), local(), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(reply["detail"].as_str().unwrap().contains("max_turns"), "{reply}");
        assert!(w.assistant.asked.lock().unwrap().is_empty() && w.claude.asked.lock().unwrap().is_empty());
    }

    // CMD-5
    #[tokio::test]
    async fn the_options_are_for_this_machine_only() {
        let w = world();
        let token = paired(&w);
        for option in [json!({"ui": true}), json!({"interrupt_speech": false}), json!({"history": true}), json!({"raw": false}), json!({"async": false}),
                       json!({"system_prompt": "x"}), json!({"harness": "claude"}), json!({"model": "haiku"}), json!({"effort": "off"}),
                       json!({"max_turns": 1}), json!({"tools": []}), json!({"mcp_servers": {}})] {
            let mut request = option.clone();
            request["text"] = json!("hi");
            assert_eq!(call(&w, Method::POST, "/command", Some(request.clone()), lan(), Some(&token)).await.0, StatusCode::FORBIDDEN, "{option}");
            assert_eq!(call(&w, Method::POST, "/command", Some(request), lan(), None).await.0, StatusCode::UNAUTHORIZED, "{option}");
        }
        assert_eq!(call(&w, Method::GET, "/command/run-1", None, lan(), Some(&token)).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call(&w, Method::DELETE, "/command/run-1", None, lan(), Some(&token)).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call(&w, Method::POST, "/stop", Some(json!({"id": "run-1"})), lan(), Some(&token)).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call(&w, Method::POST, "/stop", None, lan(), Some(&token)).await.0, StatusCode::OK);
        assert!(w.assistant.asked.lock().unwrap().is_empty());
    }

    // CMD-3
    #[tokio::test]
    async fn a_client_that_gives_up_on_a_command_stops_its_run() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let address = serve_as(&w, local()).await;
        let mut tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        let body = json!({"text": "hi", "speak": "none"}).to_string();
        let request = format!("POST /command HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        tokio::io::AsyncWriteExt::write_all(&mut tcp, request.as_bytes()).await.unwrap();
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;

        drop(tcp);

        soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 1).await;
        soon(|| w.services.history.entries().first().is_some_and(|e| e.reply == "Stopped.")).await;
    }
}
