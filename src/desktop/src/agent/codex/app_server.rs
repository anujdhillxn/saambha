//! A session with `codex app-server`: JSON-RPC over its stdin and stdout, one message a line.

use std::collections::VecDeque;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};

pub struct AppServer {
    /// Killed when the session's dropped.
    _child: Child,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    next_id: u64,
    /// Notifications that came while waiting for a response.
    pending: VecDeque<Value>,
}

impl AppServer {
    /// Talks with [child], already started, after the handshake every session begins with.
    pub async fn start(mut child: Child) -> Result<AppServer, String> {
        let stdin = child.stdin.take().expect("its stdin");
        let stdout = BufReader::new(child.stdout.take().expect("its stdout")).lines();
        let mut server = AppServer { _child: child, stdin, stdout, next_id: 0, pending: VecDeque::new() };
        server.request("initialize", json!({"clientInfo": {"name": "saambha", "version": env!("CARGO_PKG_VERSION")}})).await?;
        server.send(json!({"method": "initialized"})).await?;
        Ok(server)
    }

    /// The result of [method], or the error it answered with.
    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"id": id, "method": method, "params": params})).await?;
        loop {
            let message = self.read().await?;
            if message["id"] == id && message.get("method").is_none() {
                return match message.get("error") {
                    Some(error) => Err(format!("{method} failed: {}", error["message"].as_str().unwrap_or("no reason given"))),
                    None => Ok(message["result"].clone()),
                };
            }
            if message.get("id").is_none() {
                self.pending.push_back(message);
            }
        }
    }

    /// The next notification it sends: its method and params.
    pub async fn notification(&mut self) -> Result<(String, Value), String> {
        loop {
            let message = match self.pending.pop_front() {
                Some(message) => message,
                None => self.read().await?,
            };
            if message.get("id").is_none() && let Some(method) = message["method"].as_str() {
                return Ok((method.to_string(), message["params"].clone()));
            }
        }
    }

    /// Resuming can replay notifications from earlier turns.
    pub async fn turn_notification(&mut self, thread: &str, turn: &str) -> Result<(String, Value), String> {
        loop {
            let (method, params) = self.notification().await?;
            if params["threadId"] == thread && (params["turnId"] == turn || params["turn"]["id"] == turn) {
                return Ok((method, params));
            }
        }
    }

    /// The usage [thread] reports next.
    pub async fn thread_usage(&mut self, thread: &str) -> Result<Value, String> {
        loop {
            let (method, params) = self.notification().await?;
            if method == "thread/tokenUsage/updated" && params["threadId"] == thread {
                return Ok(params["tokenUsage"].clone());
            }
        }
    }

    async fn send(&mut self, message: Value) -> Result<(), String> {
        let line = format!("{message}\n");
        self.stdin.write_all(line.as_bytes()).await.map_err(|e| format!("can't write to codex app-server: {e}"))
    }

    async fn read(&mut self) -> Result<Value, String> {
        loop {
            let line = self.stdout.next_line().await.map_err(|e| format!("can't read codex app-server: {e}"))?
                .ok_or("codex app-server exited")?;
            if let Ok(message) = serde_json::from_str::<Value>(&line) {
                return Ok(message);
            }
        }
    }
}
