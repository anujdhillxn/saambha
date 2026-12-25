//! A stand-in for the `builtin` harness's model (specs/chat.md, CHAT-13): an OpenAI-compatible chat
//! completions API over plain HTTP on a port of its own, for SAAMBHA_OLLAMA_URL, which also reports its
//! installed models (`GET /api/tags`, CHAT-28) and their context lengths (`POST /api/show`, CHAT-3), neither
//! kept as requests. It keeps every request it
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
    /// One SSE completion, released one choice at a time by the test.
    Stream(Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Value>>>),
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
    /// What Ollama reports of each model's context length (CHAT-3), by name.
    contexts: std::collections::HashMap<String, Context>,
    /// Answers, in turn, to requests that offer tools, before [answer].
    script: std::collections::VecDeque<Step>,
}

/// Where Ollama reports a model's context length (CHAT-3); unset ones aren't reported.
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// `num_ctx` in `POST /api/show`'s `parameters`.
    pub num_ctx: Option<u64>,
    /// `details.context_length` in `GET /api/tags`.
    pub tags: Option<u64>,
    /// (family, length): `<family>.context_length` in `POST /api/show`'s `model_info`.
    pub family: Option<(String, u64)>,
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
        let state = Arc::new(Mutex::new(State { answer, held: false, prompt_tokens: 10, requests: Vec::new(), tags: Vec::new(), contexts: Default::default(), script: Default::default() }));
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

    /// Has Ollama report [context] for the model [name] (nothing, unless set: `POST /api/show` answers 404).
    pub fn context(&self, name: &str, context: Context) {
        self.state.lock().unwrap().contexts.insert(name.to_string(), context);
    }

    /// Queue a gated SSE completion for the next request offering tools. Drop sender to finish.
    pub fn stream(&self) -> tokio::sync::mpsc::UnboundedSender<Value> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.state.lock().unwrap().script.push_back(Step::Stream(Arc::new(tokio::sync::Mutex::new(rx))));
        tx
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
        let tags = target.starts_with("GET /api/tags") || target.starts_with("POST /api/show");
        let show = target.starts_with("POST /api/show");
        if !tags {
            state.lock().unwrap().requests.push((target, body.clone()));
        }
        while !tags && state.lock().unwrap().held {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let offers_tools = body["tools"].as_array().is_some_and(|t| !t.is_empty());
        let (answer, prompt, installed, step, contexts) = {
            let mut s = state.lock().unwrap();
            let step = if offers_tools && !tags { s.script.pop_front() } else { None };
            (s.answer.clone(), s.prompt_tokens, s.tags.clone(), step, s.contexts.clone())
        };
        let answer = match step {
            Some(Step::Stream(rx)) => {
                if stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").await.is_err() { return; }
                let mut rx = rx.lock().await;
                while let Some(choice) = rx.recv().await {
                    let data = json!({"object":"chat.completion.chunk","model":body["model"],"choices":[choice]});
                    if stream.write_all(format!("data: {data}\n\n").as_bytes()).await.is_err() { return; }
                }
                let _ = stream.write_all(b"data: [DONE]\n\n").await;
                return;
            }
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
            match contexts.get(name) {
                None => ("404 Not Found", json!({"error": format!("model '{name}' not found")})),
                Some(c) => {
                    let parameters = c.num_ctx.map(|n| format!("stop                           \"<|end|>\"\nnum_ctx                        {n}")).unwrap_or_default();
                    let (family, info) = match &c.family {
                        Some((f, n)) => (f.clone(), json!({"general.architecture": f, format!("{f}.context_length"): n, format!("{f}.embedding_length"): 4096})),
                        None => ("llama".to_string(), json!({"general.architecture": "llama"})),
                    };
                    ("200 OK", json!({"modelfile": "", "parameters": parameters, "template": "", "details": {"format": "gguf", "family": family, "families": [family]}, "model_info": info}))
                }
            }
        } else if tags {
            let models: Vec<Value> = installed.iter().map(|n| {
                let details = match contexts.get(n).and_then(|c| c.tags) { Some(l) => json!({"format": "gguf", "context_length": l}), None => json!({"format": "gguf"}) };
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
