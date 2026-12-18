//! A stand-in for the `builtin` harness's model (specs/chat.md, CHAT-13): an OpenAI-compatible chat
//! completions API over plain HTTP on a port of its own, for SAAMBHA_OLLAMA_URL, which also reports its
//! installed models (`GET /api/tags`, CHAT-28; not kept as requests). It keeps every request it
//! gets, and answers each as it's told: with a given text, a failure, or not until released.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Debug)]
pub enum Answer {
    /// 200, its first choice's message this text.
    Text(String),
    /// 500, as when the model fails.
    Fail,
}

struct State {
    answer: Answer,
    held: bool,
    /// The prompt tokens each answer says it used (10 unless set).
    prompt_tokens: u64,
    requests: Vec<(String, Value)>,
    /// The models `GET /api/tags` reports installed (CHAT-28), by name.
    tags: Vec<String>,
}

#[derive(Clone)]
pub struct Model {
    pub url: String,
    state: Arc<Mutex<State>>,
}

impl Model {
    pub async fn start(answer: Answer) -> Model {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let state = Arc::new(Mutex::new(State { answer, held: false, prompt_tokens: 10, requests: Vec::new(), tags: Vec::new() }));
        let shared = state.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, shared.clone()));
            }
        });
        Model { url, state }
    }

    /// Has `GET /api/tags` report these models installed, as Ollama names them (none unless set).
    pub fn install(&self, names: &[String]) {
        self.state.lock().unwrap().tags = names.to_vec();
    }

    pub fn answer(&self, answer: Answer) {
        self.state.lock().unwrap().answer = answer;
    }

    /// Has every answer from now on say its request used [tokens] prompt tokens.
    pub fn use_tokens(&self, tokens: u64) {
        self.state.lock().unwrap().prompt_tokens = tokens;
    }

    /// Holds every answer (as a model that hangs) until [release].
    pub fn hold(&self) {
        self.state.lock().unwrap().held = true;
    }

    pub fn release(&self) {
        self.state.lock().unwrap().held = false;
    }

    /// Every request so far, oldest first: (method and path, JSON body).
    pub fn requests(&self) -> Vec<(String, Value)> {
        self.state.lock().unwrap().requests.clone()
    }
}

async fn serve(mut stream: tokio::net::TcpStream, state: Arc<Mutex<State>>) {
    loop {
        let mut raw = Vec::new();
        let mut buf = [0u8; 8192];
        let head_end = loop {
            if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
            }
        };
        let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
        let length: usize = head.lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")).map(|(_, v)| v.trim().parse().unwrap_or(0)))
            .unwrap_or(0);
        while raw.len() < head_end + length {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
            }
        }
        let line = head.lines().next().unwrap_or_default();
        let target = line.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        let body: Value = serde_json::from_slice(&raw[head_end..head_end + length]).unwrap_or(Value::Null);
        let tags = target.starts_with("GET /api/tags");
        if !tags {
            state.lock().unwrap().requests.push((target, body.clone()));
        }
        while !tags && state.lock().unwrap().held {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let (answer, prompt, installed) = { let s = state.lock().unwrap(); (s.answer.clone(), s.prompt_tokens, s.tags.clone()) };
        let (status, reply) = if tags {
            let models: Vec<Value> = installed.iter().map(|n| json!({"name": n, "model": n, "size": 1, "digest": "0", "details": {}})).collect();
            ("200 OK", json!({"models": models}))
        } else { match answer {
            Answer::Text(text) => ("200 OK", json!({
                "id": "chatcmpl-test", "object": "chat.completion", "created": 0, "model": body["model"],
                "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": prompt, "completion_tokens": 5, "total_tokens": prompt + 5},
            })),
            Answer::Fail => ("500 Internal Server Error", json!({"error": {"message": "model failed", "type": "server_error"}})),
        } };
        let text = reply.to_string();
        let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}", text.len());
        if stream.write_all(response.as_bytes()).await.is_err() {
            return;
        }
    }
}
