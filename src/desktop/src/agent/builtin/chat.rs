//! The model, through an OpenAI-compatible chat API (Ollama's).

use serde_json::{Value, json};

use crate::BoxFuture;

#[derive(Debug, PartialEq)]
pub struct ChatError {
    pub message: String,
    /// Whether asking again later may work: the API couldn't be reached, was busy or failed itself.
    pub transient: bool,
}

/// What the model answered a request with.
#[derive(Debug, PartialEq)]
pub struct Completion {
    /// Its message: its "content", and the "tool_calls" it makes.
    pub message: Value,
    /// The tokens of the model's context the request took, as the model reports them.
    pub prompt_tokens: Option<usize>,
}

pub trait Chat: Send + Sync {
    /// The model's answer to [messages] (OpenAI's chat format), offered [tools]. [effort] is how hard it
    /// thinks: "off", "low", "medium" or "high".
    fn complete<'a>(&'a self, model: &'a str, effort: &'a str, messages: &'a [Value], tools: &'a [Value])
                    -> BoxFuture<'a, Result<Completion, ChatError>>;

    /// The tokens [model] can take in, as the API reports them; none if it can't say.
    fn context_length<'a>(&'a self, _model: &'a str) -> BoxFuture<'a, Option<usize>> {
        Box::pin(async { None })
    }
}

pub struct OpenAiChat {
    url: String,
    /// Ollama's own API, which says what each model is.
    base_url: String,
    http: reqwest::Client,
}

impl OpenAiChat {
    /// The API at [base_url]; the harness times the whole command out, so a request has no timeout of its own.
    pub fn new(base_url: &str) -> OpenAiChat {
        let base_url = base_url.trim_end_matches('/').to_string();
        OpenAiChat { url: format!("{base_url}/v1/chat/completions"), base_url, http: crate::http::client().build().expect("an HTTP client") }
    }

    async fn post(&self, model: &str, effort: &str, messages: &[Value], tools: &[Value]) -> Result<Completion, ChatError> {
        // Told nothing, models like Gemma 4 think at length; Ollama's word for not at all is "none".
        let effort = if effort == "off" { "none" } else { effort };
        let mut request = json!({"model": model, "messages": messages, "reasoning_effort": effort, "stream": false});
        if !tools.is_empty() {
            request["tools"] = json!(tools);
        }
        let error = |message: String, transient| ChatError { message, transient };
        let response = self.http.post(&self.url).json(&request).send().await.map_err(|e| error(e.to_string(), true))?;
        let status = response.status();
        let transient = status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS;
        let body: Value = response.json().await.map_err(|e| error(format!("{status}: {e}"), transient))?;
        if !status.is_success() {
            return Err(error(body["error"]["message"].as_str().map_or_else(|| status.to_string(), String::from), transient));
        }
        let message = &body["choices"][0]["message"];
        let prompt_tokens = body["usage"]["prompt_tokens"].as_u64().map(|n| n as usize);
        if message.is_object() { Ok(Completion { message: message.clone(), prompt_tokens }) } else { Err(error(format!("no message in {body}"), false)) }
    }

    /// [model]'s context length: from /api/tags if it lists one, else from /api/show's model_info.
    async fn length(&self, model: &str) -> Option<usize> {
        let positive = |n: &Value| n.as_u64().filter(|&n| n > 0).map(|n| n as usize);
        let tags = self.json(self.http.get(format!("{}/api/tags", self.base_url))).await;
        let listed = tags.as_ref().and_then(|tags| tags["models"].as_array()?.iter()
            .find(|m| m["name"] == model || m["model"] == model)
            .and_then(|m| positive(&m["details"]["context_length"])));
        if listed.is_some() {
            return listed;
        }
        let show = self.json(self.http.post(format!("{}/api/show", self.base_url)).json(&json!({"model": model}))).await?;
        let info = &show["model_info"];
        info["general.architecture"].as_str().and_then(|family| positive(&info[format!("{family}.context_length")]))
            .or_else(|| info.as_object()?.iter().find(|(key, _)| key.ends_with(".context_length")).and_then(|(_, n)| positive(n)))
    }

    async fn json(&self, request: reqwest::RequestBuilder) -> Option<Value> {
        let response = request.send().await.and_then(reqwest::Response::error_for_status);
        match response {
            Ok(response) => response.json().await.map_err(|e| log::warn!("Can't read what Ollama says of a model: {e}")).ok(),
            Err(e) => {
                log::warn!("Can't ask Ollama about a model: {e}");
                None
            }
        }
    }
}

impl Chat for OpenAiChat {
    fn complete<'a>(&'a self, model: &'a str, effort: &'a str, messages: &'a [Value], tools: &'a [Value])
                    -> BoxFuture<'a, Result<Completion, ChatError>> {
        Box::pin(self.post(model, effort, messages, tools))
    }

    fn context_length<'a>(&'a self, model: &'a str) -> BoxFuture<'a, Option<usize>> {
        Box::pin(self.length(model))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::Json;
    use axum::extract::State;
    use axum::http::StatusCode;

    use super::*;

    type Requests = Arc<Mutex<Vec<Value>>>;

    /// A fake chat API that records requests and answers with [status] and [body].
    async fn fake_api(status: StatusCode, body: Value) -> (String, Requests) {
        let requests = Requests::default();
        let app = axum::Router::new()
            .route("/v1/chat/completions", axum::routing::post(move |State(r): State<Requests>, Json(request): Json<Value>| async move {
                r.lock().unwrap().push(request);
                (status, Json(body))
            }))
            .with_state(requests.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        (url, requests)
    }

    fn said(text: &str) -> Value {
        json!({"choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}]})
    }

    #[tokio::test]
    async fn sends_the_conversation_and_tools_and_returns_the_message() {
        let (url, requests) = fake_api(StatusCode::OK, said("Hi")).await;
        let messages = [json!({"role": "user", "content": "hello"})];
        let tools = [json!({"type": "function", "function": {"name": "bash"}})];

        let message = OpenAiChat::new(&url).complete("gemma4:e4b", "high", &messages, &tools).await;

        assert_eq!(message, Ok(Completion { message: json!({"role": "assistant", "content": "Hi"}), prompt_tokens: None }));
        let [request] = requests.lock().unwrap().clone().try_into().unwrap();
        assert_eq!(request, json!({"model": "gemma4:e4b", "messages": messages, "tools": tools, "reasoning_effort": "high", "stream": false}));
    }

    #[tokio::test]
    async fn the_context_the_model_reports_using_comes_back() {
        let mut answer = said("Hi");
        answer["usage"] = json!({"prompt_tokens": 9830, "completion_tokens": 2, "total_tokens": 9832});
        let (url, _) = fake_api(StatusCode::OK, answer).await;

        let completion = OpenAiChat::new(&url).complete("m", "off", &[], &[]).await.unwrap();

        assert_eq!(completion.prompt_tokens, Some(9830));
    }

    #[tokio::test]
    async fn no_effort_is_none_to_ollama() {
        let (url, requests) = fake_api(StatusCode::OK, said("Hi")).await;

        OpenAiChat::new(&url).complete("m", "off", &[], &[]).await.unwrap();

        assert_eq!(requests.lock().unwrap()[0]["reasoning_effort"], "none");
    }

    #[tokio::test]
    async fn without_tools_none_are_offered() {
        let (url, requests) = fake_api(StatusCode::OK, said("Hi")).await;

        OpenAiChat::new(&url).complete("m", "off", &[], &[]).await.unwrap();

        assert!(requests.lock().unwrap()[0].get("tools").is_none());
    }

    #[tokio::test]
    async fn an_error_says_what_the_api_said() {
        let (url, _) = fake_api(StatusCode::NOT_FOUND, json!({"error": {"message": "model \"m\" not found, try pulling it first"}})).await;

        let error = OpenAiChat::new(&url).complete("m", "off", &[], &[]).await.unwrap_err();

        assert_eq!(error, ChatError { message: "model \"m\" not found, try pulling it first".into(), transient: false });
    }

    #[tokio::test]
    async fn a_busy_or_failing_api_may_work_later() {
        for status in [StatusCode::INTERNAL_SERVER_ERROR, StatusCode::SERVICE_UNAVAILABLE, StatusCode::TOO_MANY_REQUESTS] {
            let (url, _) = fake_api(status, json!({"error": {"message": "busy"}})).await;

            assert!(OpenAiChat::new(&url).complete("m", "off", &[], &[]).await.unwrap_err().transient, "{status}");
        }
    }

    /// A fake Ollama API whose /api/tags and /api/show answer [tags] and [show].
    async fn fake_ollama(tags: Value, show: Value) -> String {
        let app = axum::Router::new()
            .route("/api/tags", axum::routing::get(move || async move { Json(tags) }))
            .route("/api/show", axum::routing::post(move |Json(request): Json<Value>| async move {
                if request["model"] == "qwen3-coder:cloud" { (StatusCode::OK, Json(show)) } else { (StatusCode::NOT_FOUND, Json(json!({}))) }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    #[tokio::test]
    async fn the_context_length_comes_from_the_models_listed() {
        let tags = json!({"models": [{"name": "other:cloud", "details": {"context_length": 1}},
                                     {"name": "qwen3-coder:cloud", "details": {"context_length": 262144}}]});
        let url = fake_ollama(tags, json!({})).await;

        assert_eq!(OpenAiChat::new(&url).context_length("qwen3-coder:cloud").await, Some(262144));
    }

    #[tokio::test]
    async fn else_the_context_length_comes_from_the_models_info() {
        let tags = json!({"models": [{"name": "qwen3-coder:cloud", "details": {}}]});
        let show = json!({"model_info": {"general.architecture": "qwen3moe", "qwen3moe.context_length": 131072}});
        let url = fake_ollama(tags, show).await;

        assert_eq!(OpenAiChat::new(&url).context_length("qwen3-coder:cloud").await, Some(131072));
        assert_eq!(OpenAiChat::new(&url).context_length("missing:cloud").await, None);
        assert_eq!(OpenAiChat::new("http://127.0.0.1:1").context_length("qwen3-coder:cloud").await, None);
    }

    #[tokio::test]
    async fn unreachable_may_work_later() {
        assert!(OpenAiChat::new("http://127.0.0.1:1").complete("m", "off", &[], &[]).await.unwrap_err().transient);
    }
}
