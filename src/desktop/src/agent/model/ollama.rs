//! Lists, loads and unloads Ollama's models, and tells their context length, through its HTTP API.

use std::time::Duration;

use serde_json::{Value, json};

use crate::BoxFuture;

pub trait Ollama: Send + Sync {
    fn installed_models(&self) -> BoxFuture<'_, Result<Vec<String>, String>>;
    fn loaded_models(&self) -> BoxFuture<'_, Result<Vec<String>, String>>;
    /// Loads [model] (if it isn't already) and keeps it loaded until unloaded.
    fn load<'a>(&'a self, model: &'a str) -> BoxFuture<'a, Result<(), String>>;
    fn unload<'a>(&'a self, model: &'a str) -> BoxFuture<'a, Result<(), String>>;
    /// The tokens [model] takes in, as Ollama runs it; none if Ollama doesn't say.
    fn context_length<'a>(&'a self, model: &'a str) -> BoxFuture<'a, Option<usize>>;
}

pub struct OllamaClient {
    base_url: String,
    http: reqwest::Client,
}

impl OllamaClient {
    pub fn new(base_url: &str, timeout: Duration) -> OllamaClient {
        let http = crate::http::client().timeout(timeout).build().expect("an HTTP client");
        OllamaClient { base_url: base_url.trim_end_matches('/').to_string(), http }
    }

    async fn json(request: reqwest::RequestBuilder) -> Result<Value, String> {
        request.send().await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| e.to_string())?
            .json().await
            .map_err(|e| e.to_string())
    }

    /// The models in [list] (/api/tags: installed, /api/ps: loaded).
    async fn listed(&self, list: &str) -> Result<Vec<Value>, String> {
        let models = Self::json(self.http.get(format!("{}{list}", self.base_url))).await?;
        Ok(models["models"].as_array().cloned().unwrap_or_default())
    }

    async fn models(&self, list: &str) -> Result<Vec<String>, String> {
        Ok(self.listed(list).await?.iter().filter_map(|m| m["name"].as_str().map(String::from)).collect())
    }

    /// The context set on [model] (num_ctx), else the one it was trained with.
    async fn context(&self, model: &str) -> Option<usize> {
        let shown = Self::json(self.http.post(format!("{}/api/show", self.base_url)).json(&json!({"model": model}))).await.ok();
        let set = shown.as_ref().and_then(|shown| shown["parameters"].as_str()).and_then(|parameters| {
            parameters.lines().find_map(|line| line.trim().strip_prefix("num_ctx")?.trim().parse().ok())
        });
        if set.is_some() {
            return set;
        }
        let listed = self.listed("/api/tags").await.ok().and_then(|models| {
            models.iter().find(|m| m["name"] == model)?["details"]["context_length"].as_u64()
        });
        let trained = || {
            let shown = shown.as_ref()?;
            let family = shown["details"]["family"].as_str().or_else(|| shown["model_info"]["general.architecture"].as_str())?;
            shown["model_info"][format!("{family}.context_length")].as_u64()
        };
        listed.or_else(trained).map(|n| n as usize).filter(|&n| n > 0)
    }

    async fn generate(&self, model: &str, keep_alive: i64) -> Result<(), String> {
        self.http.post(format!("{}/api/generate", self.base_url))
            .json(&json!({"model": model, "keep_alive": keep_alive}))
            .send().await
            .and_then(reqwest::Response::error_for_status)
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

impl Ollama for OllamaClient {
    fn installed_models(&self) -> BoxFuture<'_, Result<Vec<String>, String>> {
        Box::pin(self.models("/api/tags"))
    }

    fn loaded_models(&self) -> BoxFuture<'_, Result<Vec<String>, String>> {
        Box::pin(self.models("/api/ps"))
    }

    fn load<'a>(&'a self, model: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.generate(model, -1))
    }

    fn unload<'a>(&'a self, model: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.generate(model, 0))
    }

    fn context_length<'a>(&'a self, model: &'a str) -> BoxFuture<'a, Option<usize>> {
        Box::pin(self.context(model))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::Json;
    use axum::extract::State;
    use axum::http::Method;

    use super::*;

    type Requests = Arc<Mutex<Vec<(Method, String, Value)>>>;

    /// A fake Ollama API that records requests; /api/tags lists two installed models, /api/ps one loaded.
    async fn fake_ollama() -> (String, Requests) {
        let requests = Requests::default();
        let record = |requests: Requests, method: Method, path: &str, body: Value| requests.lock().unwrap().push((method, path.into(), body));
        let app = axum::Router::new()
            .route("/api/tags", axum::routing::get(|| async {
                Json(json!({"models": [{"name": "gemma4:e4b", "size": 1}, {"name": "qwen3:8b", "size": 1}]}))
            }))
            .route("/api/ps", axum::routing::get(move |State(r): State<Requests>| async move {
                record(r, Method::GET, "/api/ps", Value::Null);
                Json(json!({"models": [{"name": "gemma4:e4b", "size": 1}]}))
            }))
            .route("/api/generate", axum::routing::post(move |State(r): State<Requests>, Json(body): Json<Value>| async move {
                record(r, Method::POST, "/api/generate", body);
                Json(json!({"done": true}))
            }))
            .with_state(requests.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        (url, requests)
    }

    fn client(url: &str) -> OllamaClient {
        OllamaClient::new(url, Duration::from_secs(5))
    }

    #[tokio::test]
    async fn installed_models() {
        let (url, _) = fake_ollama().await;

        assert_eq!(client(&url).installed_models().await, Ok(vec!["gemma4:e4b".into(), "qwen3:8b".into()]));
    }

    #[tokio::test]
    async fn loaded_models() {
        let (url, requests) = fake_ollama().await;

        assert_eq!(client(&url).loaded_models().await, Ok(vec!["gemma4:e4b".into()]));
        assert_eq!(*requests.lock().unwrap(), [(Method::GET, "/api/ps".into(), Value::Null)]);
    }

    #[tokio::test]
    async fn load_keeps_the_model_loaded_and_unload_lets_it_go() {
        let (url, requests) = fake_ollama().await;

        client(&url).load("gemma4:e4b").await.unwrap();
        client(&url).unload("gemma4:e4b").await.unwrap();

        assert_eq!(*requests.lock().unwrap(), [
            (Method::POST, "/api/generate".into(), json!({"model": "gemma4:e4b", "keep_alive": -1})),
            (Method::POST, "/api/generate".into(), json!({"model": "gemma4:e4b", "keep_alive": 0})),
        ]);
    }

    #[tokio::test]
    async fn unreachable() {
        assert!(OllamaClient::new("http://127.0.0.1:1", Duration::from_secs(2)).loaded_models().await.is_err());
    }
}
