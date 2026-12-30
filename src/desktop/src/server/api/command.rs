//! A text command's request (POST /commands): its options, and what it answers.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::agent::harnesses::Overrides;
use crate::agent::{McpServer, Options};
use crate::artifact_chats::Viewed;
use crate::runs::Outcome;
use crate::services::{Command, Source};

#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Speak {
    #[default]
    Desktop,
    None,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
pub(super) struct CommandRequest {
    text: String,
    /// Where the reply is spoken: here, or not at all.
    #[serde(default)]
    speak: Speak,
    /// Typed, not spoken (e.g. `saambha commands run`): answered in full, not made for speech.
    #[serde(default)]
    typed: bool,
    agent: Option<String>,
    conversation: Option<String>,
    parent: Option<String>,
    task: Option<String>,
    artifact: Option<ArtifactRequest>,
    #[serde(default = "yes")]
    interrupt_speech: bool,
    #[serde(default = "yes")]
    ui: bool,
    #[serde(default = "yes")]
    history: bool,
    #[serde(default)]
    raw: bool,
    #[serde(default, rename = "async")]
    pub(super) background: bool,
    system_prompt: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    /// Checked here, so a wrong one is a 400 like the other options' wrong values.
    max_turns: Option<Value>,
    tools: Option<Vec<String>>,
    mcp_servers: Option<Value>,
}

/// The artifact open as the command is sent.
#[derive(Deserialize)]
struct ArtifactRequest {
    slug: String,
    /// Checked here, as max_turns is.
    version: Option<Value>,
}

impl ArtifactRequest {
    fn viewed(self) -> Result<Viewed, String> {
        if self.slug.trim().is_empty() {
            return Err("artifact.slug is empty".into());
        }
        let version = self.version.map(|version| version.as_i64().filter(|&version| version >= 1)
            .ok_or_else(|| format!("artifact.version must be a whole number of at least 1, not {version}"))).transpose()?;
        Ok(Viewed { slug: self.slug, version })
    }
}

impl CommandRequest {
    /// The command it asks for, or why what it combines can't be.
    pub(super) fn command(self) -> Result<Command, String> {
        let text = self.text.trim().to_string();
        if text.is_empty() {
            return Err("Empty command".into());
        }
        let overrides = [
            ("harness", self.harness.is_some()), ("model", self.model.is_some()), ("effort", self.effort.is_some()),
            ("system_prompt", self.system_prompt.is_some()), ("max_turns", self.max_turns.is_some()),
            ("tools", self.tools.is_some()), ("mcp_servers", self.mcp_servers.is_some()),
        ];
        let raw = ("raw", self.raw);
        let forgotten = ("history: false", !self.history);
        let (parent, conversation, artifact) = (("parent", self.parent.is_some()), ("conversation", self.conversation.is_some()), ("artifact", self.artifact.is_some()));
        let apart = |what: &str, given: bool, others: &[(&str, bool)]| match others.iter().find(|(_, other)| given && *other) {
            Some((other, _)) => Err(format!("{what} can't be combined with {other}")),
            None => Ok(()),
        };
        apart("task", self.task.is_some(), &[forgotten, raw, ("async", self.background), parent, conversation, artifact])?;
        apart("task", self.task.is_some(), &overrides)?;
        apart("agent", self.agent.is_some(), &[conversation, raw])?;
        apart("agent", self.agent.is_some(), &overrides)?;
        apart("parent", self.parent.is_some(), &[forgotten, raw])?;
        apart("conversation", self.conversation.is_some(), &[forgotten])?;
        apart("artifact", self.artifact.is_some(), &[raw])?;
        if self.parent.as_ref().is_some_and(|parent| parent.trim().is_empty()) {
            return Err("parent is empty".into());
        }
        if self.parent.is_some() && !self.background {
            return Err("parent needs async: a subtask runs in the background".into());
        }
        Ok(Command {
            text,
            speak: self.speak == Speak::Desktop,
            source: if self.typed { Source::Typed } else { Source::Spoken },
            interrupt_speech: self.interrupt_speech,
            ui: self.ui,
            history: self.history,
            raw: self.raw,
            agent: self.agent,
            conversation: self.conversation,
            parent: self.parent,
            beside: self.artifact.map(ArtifactRequest::viewed).transpose()?,
            task: self.task,
            overridden: overrides.iter().any(|(_, given)| *given),
            options: Options {
                max_turns: max_turns(self.max_turns.as_ref())?,
                mcp_servers: mcp_servers(self.mcp_servers.as_ref())?,
                system_prompt: self.system_prompt,
                tools: self.tools,
                ..Options::default()
            },
            overrides: Overrides { harness: self.harness, model: self.model, effort: self.effort },
        })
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

/// How the answer to a command reads.
#[derive(Clone)]
pub(super) enum Shape {
    Reply,
    /// Only its text.
    Raw,
    /// A named agent's, in its conversation.
    Agent(String),
}

/// What a command [input] came to, or why it failed.
pub(super) fn answered(input: &str, outcome: &Outcome, shape: Shape) -> Result<Value, String> {
    if let Some(why) = outcome.failure() {
        return Err(why);
    }
    let reply = &outcome.reply;
    Ok(match shape {
        Shape::Raw => json!({ "input": input, "text": reply.summary }),
        Shape::Agent(conversation) => {
            let handed = outcome.handed.as_ref().ok().and_then(Option::as_ref);
            json!({ "input": input, "text": reply.summary, "conversation": conversation,
                    "branch": handed.map(|handed| &handed.branch), "files": handed.map(|handed| handed.files.as_slice()).unwrap_or_default() })
        }
        Shape::Reply => json!({ "input": input, "text": reply.summary, "details": json_blocks::saved::as_text(&reply.details),
                                "ui": json_blocks::saved::from_json(&reply.details), "next": reply.next }),
    })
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
    use crate::server::api::tests::{call, local, serve_as, soon};
    use crate::services::fakes::{picks, start, world};

    // CMD-1
    #[tokio::test]
    async fn a_raw_run_without_history_answers_in_plain_text_and_leaves_the_history_and_the_dot_be() {
        let w = world();

        let request = json!({"text": " hi ", "raw": true, "history": false, "ui": false, "interrupt_speech": false, "speak": "none"});
        let reply = call(&w, Method::POST, "/commands", Some(request), local()).await;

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

        assert_eq!(call(&w, Method::POST, "/commands", Some(request), local()).await.0, StatusCode::OK);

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
                      json!({"task": "job-search", "async": true}), json!({"task": "job-search", "model": "haiku"}),
                      json!({"task": "job-search", "parent": "p", "async": true}), json!({"task": "job-search", "conversation": "c"})] {
            let mut request = wrong.clone();
            request["text"] = json!("hi");
            assert_eq!(call(&w, Method::POST, "/commands", Some(request), local()).await.0, StatusCode::BAD_REQUEST, "{wrong}");
        }
        let (status, reply) = call(&w, Method::POST, "/commands", Some(json!({"text": "hi", "harness": "claude", "max_turns": 2})), local()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(reply["detail"].as_str().unwrap().contains("max_turns"), "{reply}");
        assert!(w.assistant.asked.lock().unwrap().is_empty() && w.claude.asked.lock().unwrap().is_empty());
    }

    // CMD-5, SUBTASK-3, SUBTASK-6
    #[tokio::test]
    async fn agents_conversations_and_parents_are_checked_before_anything_starts() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        let send = |request: Value| call(&w, Method::POST, "/commands", Some(request), local());
        let of_agent = send(json!({"text": "Look", "agent": "saambha-code"})).await.1["conversation"].clone();
        let own = start(&w, json!({"text": "hi"})).await["conversation"].clone();
        soon(|| w.assistant.asked.lock().unwrap().len() == 1).await;
        let known = (w.services.team.tasks().len(), w.agent.asked.lock().unwrap().len());

        let mut wrong = vec![
            json!({"agent": "coder"}), json!({"agent": "saambha-code", "raw": true}), json!({"agent": "saambha-code", "conversation": of_agent}),
            json!({"parent": "p"}), json!({"parent": " ", "async": true}), json!({"parent": "p", "async": true, "history": false}),
            json!({"parent": "p", "async": true, "raw": true}), json!({"parent": "p", "async": true, "harness": "nope"}),
            json!({"parent": "p", "async": true, "conversation": own}), json!({"parent": "p", "async": true, "conversation": of_agent}),
            json!({"conversation": "nope"}), json!({"conversation": own, "history": false}), json!({"conversation": of_agent, "raw": true}),
        ];
        for (option, value) in [("harness", json!("claude")), ("model", json!("haiku")), ("effort", json!("low")), ("system_prompt", json!("x")),
                                ("max_turns", json!(1)), ("tools", json!([])), ("mcp_servers", json!({"x": {"command": "mcp"}})), ("mcp_servers", json!({}))] {
            wrong.push(json!({"agent": "saambha-code", (option): value}));
            wrong.push(json!({"conversation": of_agent, (option): value}));
        }
        for mut request in wrong {
            request["text"] = json!("hi");
            let (status, reply) = send(request.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{request}");
            assert!(!reply["detail"].as_str().unwrap().is_empty());
        }
        assert_eq!(send(json!({"text": "hi", "speak": "loud"})).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!((w.services.team.tasks().len(), w.agent.asked.lock().unwrap().len()), known);
        assert!(w.services.subtasks.parents().is_empty());
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 1);
    }

    // CMD-1, CMD-5, ART-16
    #[tokio::test]
    async fn a_command_can_be_about_an_artifact_at_a_version() {
        let w = world();
        call(&w, Method::PUT, "/artifacts/board", Some(json!({"title": "Board", "body": {"type": "text", "text": "x"}})), local()).await;
        let send = |request: Value| call(&w, Method::POST, "/commands", Some(request), local());

        for artifact in [json!({"slug": "board"}), json!({"slug": "board", "version": 1})] {
            assert_eq!(send(json!({"text": "Tidy it", "artifact": artifact})).await.0, StatusCode::OK);
        }
        for asked in w.assistant.asked.lock().unwrap().iter() {
            assert!(asked.contains("[open artifact ") && asked.contains("\"board\"") && asked.ends_with("Tidy it"), "{asked}");
        }

        for wrong in [json!({"artifact": {"slug": " "}}), json!({"artifact": {"slug": "board", "version": 0}}), json!({"artifact": {"slug": "board"}, "raw": true}),
                      json!({"artifact": {"slug": "board"}, "task": "jobs"})] {
            let mut request = wrong.clone();
            request["text"] = json!("hi");
            assert_eq!(send(request).await.0, StatusCode::BAD_REQUEST, "{wrong}");
        }
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 2);
    }

    // CMD-8, CHAT-16
    #[tokio::test]
    async fn a_conversation_is_carried_on_with_its_own_picks_and_the_open_one_left_be() {
        let w = world();
        w.services.harnesses.ran_with("other", &picks("claude", "haiku", "low"));
        w.services.history.asked("hi", false, "other");
        w.services.resume("chat");
        let shown = w.shown_picks();
        let send = |request: Value| call(&w, Method::POST, "/commands", Some(request), local());

        let (status, reply) = send(json!({"text": "Go on", "conversation": "other"})).await;
        assert_eq!((status, reply["text"].as_str().unwrap().starts_with("You said: "), reply.get("conversation")), (StatusCode::OK, true, None));
        assert_eq!(send(json!({"text": "Go on", "conversation": "other", "raw": true, "harness": "builtin"})).await.0, StatusCode::OK);

        assert_eq!((w.claude.ran_in.lock().unwrap().clone(), w.assistant.ran_in.lock().unwrap().clone()), (vec!["other".to_string()], vec!["other".to_string()]));
        assert_eq!((w.services.open.shown().as_deref(), w.shown_picks()), (Some("chat"), shown));
        assert_eq!(w.services.harnesses.picks_for("other"), picks("claude", "haiku", "low"));
    }

    // CMD-3
    #[tokio::test]
    async fn a_background_command_names_its_conversation_unless_its_forgotten() {
        let w = world();
        assert_eq!(start(&w, json!({"text": "hi"})).await["conversation"], json!(w.services.open.shown()));
        assert_eq!(start(&w, json!({"text": "hi", "history": false})).await.get("conversation"), None);
    }

    // CMD-3
    #[tokio::test]
    async fn a_client_that_gives_up_on_a_command_stops_its_run() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let address = serve_as(&w, local()).await;
        let mut tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        let body = json!({"text": "hi", "speak": "none"}).to_string();
        let request = format!("POST /commands HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        tokio::io::AsyncWriteExt::write_all(&mut tcp, request.as_bytes()).await.unwrap();
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;

        drop(tcp);

        soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 1).await;
        soon(|| w.services.history.entries().first().is_some_and(|e| e.reply == "Stopped.")).await;
    }
}
