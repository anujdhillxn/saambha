//! The MCP servers a run attaches (https://modelcontextprotocol.io): each is connected to for the run,
//! over Streamable HTTP or a stdio child's newline-delimited JSON-RPC, its tools offered to the model as
//! mcp__<server>__<tool>, and called for it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

use crate::agent::McpServer;

const PROTOCOL_VERSION: &str = "2025-06-18";

/// What runs' MCP servers are reached with.
pub struct Mcp {
    pub http: reqwest::Client,
    /// Where a stdio server runs.
    pub workspace: PathBuf,
}

impl Mcp {
    /// [servers], connected to, with their tools listed.
    pub async fn connect(&self, servers: &BTreeMap<String, McpServer>) -> Result<Servers, String> {
        let mut connected = Servers::default();
        for (name, server) in servers {
            let session = self.session(server).await.map_err(|why| format!("can't reach the MCP server {name:?}: {why}"))?;
            let tools = session.tools().await.map_err(|why| format!("can't list the MCP server {name:?}'s tools: {why}"))?;
            let at = connected.sessions.len();
            for tool in tools {
                let Some(original) = tool["name"].as_str() else { continue };
                let exposed = format!("mcp__{name}__{original}");
                connected.definitions.push(json!({"type": "function", "function": {
                    "name": exposed, "description": tool["description"].as_str().unwrap_or_default(),
                    "parameters": tool.get("inputSchema").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                }}));
                connected.routes.insert(exposed, (at, original.to_string()));
            }
            connected.sessions.push(session);
        }
        Ok(connected)
    }

    async fn session(&self, server: &McpServer) -> Result<Session, String> {
        let transport = match server {
            McpServer::Http { url, headers } => Transport::Http { http: self.http.clone(), url: url.clone(), headers: headers.clone(), id: Mutex::new(None) },
            McpServer::Stdio { command, args, env } => {
                let mut child = Command::new(command).args(args).envs(env).current_dir(&self.workspace)
                    .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true)
                    .spawn().map_err(|e| format!("can't run {command}: {e}"))?;
                let pipes = (child.stdin.take().expect("piped"), BufReader::new(child.stdout.take().expect("piped")));
                Transport::Stdio { pipes: Mutex::new(pipes), _child: child }
            }
        };
        let session = Session { transport, next_id: AtomicU64::new(1) };
        session.request("initialize", json!({
            "protocolVersion": PROTOCOL_VERSION, "capabilities": {}, "clientInfo": {"name": "saambha", "version": env!("CARGO_PKG_VERSION")},
        })).await?;
        session.transport.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), None).await?;
        Ok(session)
    }
}

/// A run's connected MCP servers: they're left (a stdio one stopped) when it's dropped.
#[derive(Default)]
pub struct Servers {
    sessions: Vec<Session>,
    /// Their tools, for the model.
    definitions: Vec<Value>,
    /// Each tool's server and its name there, by the name the model knows it by.
    routes: BTreeMap<String, (usize, String)>,
}

/// What an MCP tool gave back: its text, and its images as OpenAI's image_url content parts.
#[derive(Debug, PartialEq)]
pub struct Output {
    pub text: String,
    pub images: Vec<Value>,
}

impl Servers {
    pub fn definitions(&self) -> &[Value] {
        &self.definitions
    }

    pub fn has(&self, tool: &str) -> bool {
        self.routes.contains_key(tool)
    }

    /// Calls [tool] with [args]: what it gave back, or why it couldn't, for the model.
    pub async fn call(&self, tool: &str, args: &Value) -> Output {
        let error = |why: String| Output { text: format!("Error: {why}"), images: Vec::new() };
        let Some((at, name)) = self.routes.get(tool) else { return error(format!("there's no tool {tool:?}")) };
        let args = if args.is_object() { args.clone() } else { json!({}) };
        match self.sessions[*at].request("tools/call", json!({"name": name, "arguments": args})).await {
            Ok(result) => output(&result),
            Err(why) => error(why),
        }
    }
}

/// A tools/call [result] for the model: its text parts (and what else it gave, as JSON) and its images.
fn output(result: &Value) -> Output {
    let (mut text, mut images) = (Vec::new(), Vec::new());
    for part in result["content"].as_array().into_iter().flatten() {
        match part["type"].as_str() {
            Some("text") => text.push(part["text"].as_str().unwrap_or_default().to_string()),
            Some("image") => images.push(json!({"type": "image_url", "image_url": {
                "url": format!("data:{};base64,{}", part["mimeType"].as_str().unwrap_or("image/png"), part["data"].as_str().unwrap_or_default()),
            }})),
            _ => text.push(part.to_string()),
        }
    }
    if text.is_empty() && let Some(structured) = result.get("structuredContent") {
        text.push(structured.to_string());
    }
    let mut text = text.join("\n");
    if result["isError"] == true {
        text = format!("Error: {text}");
    }
    Output { text, images }
}

struct Session {
    transport: Transport,
    next_id: AtomicU64,
}

impl Session {
    /// The result of [method] called with [params], or the server's error.
    async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let response = self.transport.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}), Some(id)).await?;
        match response.get("error") {
            Some(error) => Err(error["message"].as_str().map_or_else(|| error.to_string(), String::from)),
            None => Ok(response["result"].clone()),
        }
    }

    /// All its tools, page by page.
    async fn tools(&self) -> Result<Vec<Value>, String> {
        let (mut tools, mut cursor) = (Vec::new(), None);
        loop {
            let params = cursor.map_or_else(|| json!({}), |cursor: String| json!({"cursor": cursor}));
            let page = self.request("tools/list", params).await?;
            tools.extend(page["tools"].as_array().cloned().unwrap_or_default());
            match page["nextCursor"].as_str() {
                Some(next) => cursor = Some(next.to_string()),
                None => return Ok(tools),
            }
        }
    }
}

enum Transport {
    Http { http: reqwest::Client, url: String, headers: BTreeMap<String, String>, id: Mutex<Option<String>> },
    Stdio { pipes: Mutex<(ChildStdin, BufReader<ChildStdout>)>, _child: Child },
}

impl Transport {
    /// Sends [message]; for a request (its [id]), the response to it.
    async fn send(&self, message: &Value, id: Option<u64>) -> Result<Value, String> {
        let is_response = |m: &Value| id.is_some_and(|id| m["id"] == id) && (m.get("result").is_some() || m.get("error").is_some());
        match self {
            Transport::Http { http, url, headers, id: session } => {
                let mut request = http.post(url).json(message)
                    .header("Accept", "application/json, text/event-stream").header("MCP-Protocol-Version", PROTOCOL_VERSION);
                for (name, value) in headers {
                    request = request.header(name, value);
                }
                if let Some(session) = session.lock().await.as_ref() {
                    request = request.header("Mcp-Session-Id", session);
                }
                let response = request.send().await.map_err(|e| e.to_string())?;
                let status = response.status();
                if let Some(given) = response.headers().get("Mcp-Session-Id").and_then(|v| v.to_str().ok()) {
                    *session.lock().await = Some(given.to_string());
                }
                let events = response.headers().get("Content-Type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("text/event-stream"));
                let body = response.text().await.map_err(|e| e.to_string())?;
                if !status.is_success() {
                    return Err(format!("{status}: {}", body.trim()));
                }
                if id.is_none() {
                    return Ok(Value::Null);
                }
                let messages: Vec<Value> = match events {
                    true => body.lines().filter_map(|line| line.strip_prefix("data:")).filter_map(|data| serde_json::from_str(data.trim()).ok()).collect(),
                    false => vec![serde_json::from_str(&body).map_err(|e| format!("{e}: {body}"))?],
                };
                messages.into_iter().find(is_response).ok_or_else(|| "it didn't answer".to_string())
            }
            Transport::Stdio { pipes, .. } => {
                let mut pipes = pipes.lock().await;
                let (stdin, stdout) = &mut *pipes;
                stdin.write_all(format!("{message}\n").as_bytes()).await.map_err(|e| e.to_string())?;
                stdin.flush().await.map_err(|e| e.to_string())?;
                if id.is_none() {
                    return Ok(Value::Null);
                }
                let mut line = String::new();
                loop {
                    line.clear();
                    if stdout.read_line(&mut line).await.map_err(|e| e.to_string())? == 0 {
                        return Err("it stopped".into());
                    }
                    // What else it says (its logs, notifications, requests of its own) isn't for this request.
                    if let Ok(response) = serde_json::from_str::<Value>(&line) && is_response(&response) {
                        return Ok(response);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use axum::http::HeaderMap;

    use super::*;

    /// A fake MCP server's answer to [request]: a tool "shot" that gives text and a picture, and "fail".
    fn answer(request: &Value) -> Option<Value> {
        let id = request.get("id")?.clone();
        let result = match request["method"].as_str()? {
            "initialize" => json!({"protocolVersion": PROTOCOL_VERSION, "capabilities": {"tools": {}}, "serverInfo": {"name": "fake"}}),
            "tools/list" if request["params"]["cursor"].is_null() => json!({"tools": [
                {"name": "shot", "description": "Takes a picture", "inputSchema": {"type": "object", "properties": {"of": {"type": "string"}}}},
            ], "nextCursor": "2"}),
            "tools/list" => json!({"tools": [{"name": "fail", "inputSchema": {"type": "object"}}]}),
            "tools/call" if request["params"]["name"] == "shot" => json!({"content": [
                {"type": "text", "text": format!("a picture of {}", request["params"]["arguments"]["of"].as_str().unwrap_or("nothing"))},
                {"type": "image", "data": "iVBORw0", "mimeType": "image/png"},
            ]}),
            "tools/call" => json!({"content": [{"type": "text", "text": "it broke"}], "isError": true}),
            _ => return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no such method"}})),
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    /// A fake MCP server over Streamable HTTP, answering in server-sent events, that wants [header] and
    /// the session it gave: its URL.
    pub async fn http_server(header: (&'static str, &'static str)) -> String {
        let app = axum::Router::new().route("/mcp", axum::routing::post(move |headers: HeaderMap, axum::Json(request): axum::Json<Value>| async move {
            let has = |name: &str, value: &str| headers.get(name).is_some_and(|v| v == value);
            if !has(header.0, header.1) || (request["method"] != "initialize" && !has("Mcp-Session-Id", "s1")) {
                return (axum::http::StatusCode::UNAUTHORIZED, HeaderMap::new(), String::new());
            }
            let mut reply = HeaderMap::new();
            reply.insert("Mcp-Session-Id", "s1".parse().unwrap());
            match answer(&request) {
                Some(answer) => {
                    reply.insert("Content-Type", "text/event-stream".parse().unwrap());
                    (axum::http::StatusCode::OK, reply, format!("event: message\ndata: {answer}\n\n"))
                }
                None => (axum::http::StatusCode::ACCEPTED, reply, String::new()),
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    /// A fake stdio MCP server, a script in [dir] that answers as [answer] does and needs $NEED set: how to run it.
    pub fn stdio_server(dir: &std::path::Path) -> McpServer {
        let script = dir.join("mcp-server");
        let answers = ["initialize", "tools/list", "tools/list2", "shot", "fail"].map(|what| {
            let (method, params) = match what {
                "tools/list2" => ("tools/list", json!({"cursor": "2"})),
                "shot" => ("tools/call", json!({"name": "shot", "arguments": {"of": "a cat"}})),
                "fail" => ("tools/call", json!({"name": "fail"})),
                method => (method, json!({})),
            };
            answer(&json!({"id": 0, "method": method, "params": params})).unwrap()["result"].to_string()
        });
        std::fs::write(&script, format!(r#"#!/usr/bin/env bash
[ "$NEED" = yes ] || exit 1
echo "a log line, not JSON"
while read -r line; do
  id=$(sed -n 's/.*"id":\([0-9]*\).*/\1/p' <<<"$line")
  [ -z "$id" ] && continue
  case "$line" in
    *'"initialize"'*) r={} ;;
    *'"cursor"'*) r={} ;;
    *'"tools/list"'*) r={} ;;
    *'"shot"'*) r={} ;;
    *) r={} ;;
  esac
  echo '{{"jsonrpc":"2.0","method":"notifications/message","params":{{}}}}'
  echo "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":$r}}"
done
"#, shell(&answers[0]), shell(&answers[2]), shell(&answers[1]), shell(&answers[3]), shell(&answers[4]))).unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        McpServer::Stdio { command: script.to_string_lossy().into_owned(), args: Vec::new(), env: [("NEED".to_string(), "yes".to_string())].into() }
    }

    fn shell(text: &str) -> String {
        format!("'{}'", text.replace('\'', r"'\''"))
    }

    fn mcp(dir: &tempfile::TempDir) -> Mcp {
        Mcp { http: crate::http::client().build().unwrap(), workspace: dir.path().to_path_buf() }
    }

    async fn uses_tools_of(server: McpServer, dir: &tempfile::TempDir) {
        let servers = mcp(dir).connect(&[("cam".to_string(), server)].into()).await.unwrap();

        let names: Vec<&Value> = servers.definitions().iter().map(|tool| &tool["function"]["name"]).collect();
        assert_eq!(names, ["mcp__cam__shot", "mcp__cam__fail"]);
        assert_eq!(servers.definitions()[0]["function"]["parameters"]["properties"]["of"]["type"], "string");
        assert!(servers.has("mcp__cam__shot") && !servers.has("shot"));
        assert_eq!(servers.call("mcp__cam__shot", &json!({"of": "a cat"})).await, Output {
            text: "a picture of a cat".into(),
            images: vec![json!({"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0"}})],
        });
        assert_eq!(servers.call("mcp__cam__fail", &json!({})).await.text, "Error: it broke");
    }

    #[tokio::test]
    async fn uses_the_tools_of_an_http_server_with_its_headers() {
        let dir = tempfile::tempdir().unwrap();
        let url = http_server(("Authorization", "Bearer t")).await;

        uses_tools_of(McpServer::Http { url, headers: [("Authorization".to_string(), "Bearer t".to_string())].into() }, &dir).await;
    }

    #[tokio::test]
    async fn uses_the_tools_of_a_stdio_server_with_its_env() {
        let dir = tempfile::tempdir().unwrap();

        uses_tools_of(stdio_server(dir.path()), &dir).await;
    }

    #[tokio::test]
    async fn a_server_it_cannot_reach_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let url = http_server(("Authorization", "Bearer t")).await;

        let refused = mcp(&dir).connect(&[("web".to_string(), McpServer::Http { url, headers: BTreeMap::new() })].into()).await.err().unwrap();
        let missing = mcp(&dir).connect(&[("x".to_string(), McpServer::Stdio { command: "/no/such".into(), args: Vec::new(), env: BTreeMap::new() })].into()).await.err().unwrap();

        assert!(refused.starts_with("can't reach the MCP server \"web\": 401"), "{refused}");
        assert!(missing.starts_with("can't reach the MCP server \"x\": can't run /no/such"), "{missing}");
    }
}
