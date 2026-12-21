//! A stand-in for the `builtin` harness's model (specs/chat.md, CHAT-13): an OpenAI-compatible chat
//! completions API over plain HTTP on a port of its own, for SAAMBHA_OLLAMA_URL, which also reports its
//! installed models (`GET /api/tags`, CHAT-28) and, if told, their context lengths there or in
//! `POST /api/show` (CHAT-3; neither kept as requests). It keeps every request it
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
    /// 200, its first choice a call of the named tool with these arguments.
    Call(String, Value),
}

/// One scripted answer to a request that offers the model tools (see [Model::script]).
#[derive(Clone, Debug)]
pub enum Step {
    /// Calls the offered tool whose name contains this text, with these arguments.
    Call(String, Value),
    /// Answers with this text.
    Say(String),
}

struct State {
    answer: Answer,
    held: bool,
    /// The prompt tokens each answer says it used (10 unless set).
    prompt_tokens: u64,
    requests: Vec<(String, Value)>,
    /// The models `GET /api/tags` reports installed (CHAT-28), by name.
    tags: Vec<String>,
    /// Context lengths `GET /api/tags` reports (`details.context_length`), by model name.
    tag_contexts: std::collections::HashMap<String, u64>,
    /// (family, context length) `POST /api/show` reports (`model_info["<family>.context_length"]`), by model name.
    show_contexts: std::collections::HashMap<String, (String, u64)>,
    /// Answers, in turn, to requests that offer tools, before [answer].
    script: std::collections::VecDeque<Step>,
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
        let state = Arc::new(Mutex::new(State { answer, held: false, prompt_tokens: 10, requests: Vec::new(), tags: Vec::new(), tag_contexts: Default::default(), show_contexts: Default::default(), script: Default::default() }));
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

    /// Has `GET /api/tags` report [name]'s context length as [tokens] (`details.context_length`).
    pub fn context_in_tags(&self, name: &str, tokens: u64) {
        self.state.lock().unwrap().tag_contexts.insert(name.into(), tokens);
    }

    /// Has `POST /api/show` for [name] report its family [family] and context length [tokens]
    /// (`model_info["<family>.context_length"]`); without this, it reports no context length.
    pub fn context_in_show(&self, name: &str, family: &str, tokens: u64) {
        self.state.lock().unwrap().show_contexts.insert(name.into(), (family.into(), tokens));
    }

    /// Answers the next requests that offer the model tools (a non-empty `tools`) with these steps, in turn.
    pub fn script(&self, steps: &[Step]) {
        self.state.lock().unwrap().script = steps.iter().cloned().collect();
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
        let show = target.starts_with("POST /api/show");
        let tags = target.starts_with("GET /api/tags") || show;
        if !tags {
            state.lock().unwrap().requests.push((target, body.clone()));
        }
        while !tags && state.lock().unwrap().held {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let offers_tools = body["tools"].as_array().is_some_and(|t| !t.is_empty());
        let (tag_contexts, show_contexts) = { let s = state.lock().unwrap(); (s.tag_contexts.clone(), s.show_contexts.clone()) };
        let (answer, prompt, installed, step) = {
            let mut s = state.lock().unwrap();
            let step = if offers_tools && !tags { s.script.pop_front() } else { None };
            (s.answer.clone(), s.prompt_tokens, s.tags.clone(), step)
        };
        let answer = match step {
            Some(Step::Say(text)) => Answer::Text(text),
            Some(Step::Call(part, args)) => {
                let name = body["tools"].as_array().into_iter().flatten()
                    .filter_map(|t| t["function"]["name"].as_str())
                    .find(|n| n.contains(&part)).unwrap_or(&part).to_string();
                Answer::Call(name, args)
            }
            None => answer,
        };
        let (status, reply) = if show {
            let name = body["model"].as_str().or(body["name"].as_str()).unwrap_or_default();
            if !installed.iter().any(|n| n == name) {
                ("404 Not Found", json!({"error": format!("model '{name}' not found")}))
            } else {
                let mut info = serde_json::Map::new();
                let mut details = json!({"format": "gguf"});
                if let Some((family, tokens)) = show_contexts.get(name) {
                    info.insert("general.architecture".into(), json!(family));
                    info.insert(format!("{family}.context_length"), json!(tokens));
                    details["family"] = json!(family);
                }
                ("200 OK", json!({"modelfile": "", "parameters": "", "template": "", "details": details, "model_info": info}))
            }
        } else if tags {
            let models: Vec<Value> = installed.iter().map(|n| {
                let mut details = json!({});
                if let Some((family, _)) = show_contexts.get(n) { details["family"] = json!(family); }
                if let Some(tokens) = tag_contexts.get(n) { details["context_length"] = json!(tokens); }
                json!({"name": n, "model": n, "size": 1, "digest": "0", "details": details})
            }).collect();
            ("200 OK", json!({"models": models}))
        } else { match answer {
            Answer::Text(text) => ("200 OK", json!({
                "id": "chatcmpl-test", "object": "chat.completion", "created": 0, "model": body["model"],
                "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": prompt, "completion_tokens": 5, "total_tokens": prompt + 5},
            })),
            Answer::Call(name, args) => ("200 OK", json!({
                "id": "chatcmpl-test", "object": "chat.completion", "created": 0, "model": body["model"],
                "choices": [{"index": 0, "finish_reason": "tool_calls", "message": {"role": "assistant", "content": null,
                    "tool_calls": [{"id": format!("call_{}", name.len()), "type": "function", "function": {"name": name, "arguments": args.to_string()}}]}}],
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
