//! The `builtin` harness's context window (specs/chat.md, CHAT-3, CHAT-4): Ollama cloud models (`:cloud`,
//! `-cloud`, CHAT-28) use their own context length as a stand-in Ollama (support/model.rs) at SAAMBHA_OLLAMA_URL
//! reports it (`details.context_length` in `GET /api/tags`, or `<family>.context_length` in `POST /api/show`'s
//! `model_info`), else SAAMBHA_OLLAMA_CONTEXT; local models use SAAMBHA_OLLAMA_CONTEXT. Windows, names and
//! families are fresh each run. The window is read from the context bar ("Context: <used> of <window> tokens")
//! through the accessibility tree, and auto-compaction from what the model is asked.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::hash::{BuildHasher, RandomState};

use serde_json::{Value, json};
use support::model::{Answer, Model};
use support::{App, eventually};

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

/// A fresh number of K tokens (1024s) in [low, high), as tokens.
fn window(low: u64, high: u64) -> u64 {
    (low + RandomState::new().hash_one(2u8) % (high - low)) * 1024
}

async fn context_bar(app: &App) -> Option<String> {
    app.descriptions().await.into_iter().find(|d| d.starts_with("Context: "))
}

/// "2.9K" as tokens (K and M in 1024s).
fn tokens(text: &str) -> Option<f64> {
    let (number, scale) = match text.chars().last()? {
        'K' => (&text[..text.len() - 1], 1024.0),
        'M' => (&text[..text.len() - 1], 1024.0 * 1024.0),
        _ => (text, 1.0),
    };
    number.replace(',', "").parse::<f64>().ok().map(|n| n * scale)
}

/// The window the context bar's "Context: <used> of <window> tokens" gives.
fn window_of(bar: &str) -> Option<f64> {
    tokens(bar.strip_prefix("Context: ")?.split(" of ").nth(1)?.split_whitespace().next()?)
}

/// Whether the context bar comes to give a window of about [expected] tokens (as shown, rounded).
async fn bar_window_is(app: &App, expected: u64) -> bool {
    let near = |w: f64| (w - expected as f64).abs() <= expected as f64 * 0.01 + 1.0;
    eventually(async || context_bar(app).await.as_deref().and_then(window_of).is_some_and(near)).await
}

/// The app on builtin with [model] at SAAMBHA_OLLAMA_URL, using [name], SAAMBHA_OLLAMA_CONTEXT [local], with [extra].
async fn start(model: &Model, name: &str, local: u64, extra: &[(&str, &str)]) -> App {
    let local = local.to_string();
    let mut settings = vec![("OLLAMA_URL", model.url.as_str()), ("BUILTIN_MODEL", name), ("OLLAMA_CONTEXT", local.as_str())];
    settings.extend_from_slice(extra);
    App::start("builtin", &settings, &[]).await
}

/// Runs a fresh message in the chat; what was typed.
async fn run(app: &App) -> String {
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    typed
}

/// CHAT-3: a cloud model's window is its context length from GET /api/tags, kept across restarts.
#[tokio::test]
async fn a_cloud_model_uses_the_context_length_ollama_lists_across_restarts() {
    let name = format!("{}:cloud", word());
    let (own, local) = (window(100, 900), window(4, 64));
    let model = Model::start(Answer::Text(word())).await;
    model.install(&[name.clone(), format!("saambha-{}:latest", word())]);
    model.context_in_tags(&name, own);
    let given = format!("builtin model {name:?}, Ollama's GET /api/tags giving details.context_length {own}, SAAMBHA_OLLAMA_CONTEXT={local}");
    let app = start(&model, &name, local, &[]).await;
    app.click_dot().await;
    let typed = run(&app).await;
    assert!(bar_window_is(&app, own).await,
        "CHAT-3: {given}; ran {typed:?}; expected the context bar's window to be the model's own, {own} tokens; got {:?}", context_bar(&app).await);
    let local_s = local.to_string();
    let app = app.restart(&[("OLLAMA_URL", model.url.as_str()), ("BUILTIN_MODEL", name.as_str()), ("OLLAMA_CONTEXT", local_s.as_str())]).await;
    app.click_dot().await;
    assert!(bar_window_is(&app, own).await,
        "CHAT-3: {given}; ran {typed:?}, then restarted; expected the context bar still to give the window {own} tokens; got {:?}", context_bar(&app).await);
}

/// CHAT-3: a cloud model whose context length only POST /api/show reports (model_info["<family>.context_length"]) uses it.
#[tokio::test]
async fn a_cloud_model_uses_the_context_length_ollama_shows() {
    let name = format!("{}:{}b-cloud", word(), 100 + RandomState::new().hash_one(1u8) % 900);
    let family = word();
    let (own, local) = (window(100, 900), window(4, 64));
    let model = Model::start(Answer::Text(word())).await;
    model.install(std::slice::from_ref(&name));
    model.context_in_show(&name, &family, own);
    let app = start(&model, &name, local, &[]).await;
    app.click_dot().await;
    let typed = run(&app).await;
    assert!(bar_window_is(&app, own).await,
        "CHAT-3: builtin model {name:?}, no context length in GET /api/tags, POST /api/show giving model_info {{\"{family}.context_length\": {own}}}, SAAMBHA_OLLAMA_CONTEXT={local}; ran {typed:?}; expected the context bar's window to be {own} tokens; got {:?}", context_bar(&app).await);
}

/// CHAT-3: a cloud model whose context length Ollama doesn't report falls back to SAAMBHA_OLLAMA_CONTEXT.
#[tokio::test]
async fn a_cloud_model_without_a_reported_context_length_uses_ollama_context() {
    let name = format!("{}-cloud", word());
    let local = window(8, 200);
    let model = Model::start(Answer::Text(word())).await;
    model.install(std::slice::from_ref(&name));
    let app = start(&model, &name, local, &[]).await;
    app.click_dot().await;
    let typed = run(&app).await;
    assert!(bar_window_is(&app, local).await,
        "CHAT-3: builtin model {name:?}, Ollama reporting no context length (neither in GET /api/tags nor POST /api/show), SAAMBHA_OLLAMA_CONTEXT={local}; ran {typed:?}; expected the context bar's window to be {local} tokens; got {:?}", context_bar(&app).await);
}

/// CHAT-3: a local model uses SAAMBHA_OLLAMA_CONTEXT, whatever context length Ollama reports for it.
#[tokio::test]
async fn a_local_model_uses_ollama_context() {
    let name = format!("saambha-{}:latest", word());
    let family = word();
    let (reported, local) = (window(300, 900), window(8, 200));
    let model = Model::start(Answer::Text(word())).await;
    model.install(std::slice::from_ref(&name));
    model.context_in_tags(&name, reported);
    model.context_in_show(&name, &family, reported);
    let app = start(&model, &name, local, &[]).await;
    app.click_dot().await;
    let typed = run(&app).await;
    assert!(bar_window_is(&app, local).await,
        "CHAT-3: local builtin model {name:?}, Ollama reporting context length {reported} (GET /api/tags and POST /api/show), SAAMBHA_OLLAMA_CONTEXT={local}; ran {typed:?}; expected the context bar's window to be SAAMBHA_OLLAMA_CONTEXT, {local} tokens; got {:?}", context_bar(&app).await);
}

/// CHAT-3, CHAT-4: auto-compaction for a cloud model measures against its own window, not SAAMBHA_OLLAMA_CONTEXT.
#[tokio::test]
async fn a_cloud_model_auto_compacts_against_its_own_window() {
    let name = format!("{}:cloud", word());
    let (own, local) = (window(200, 900), window(4, 32));
    let model = Model::start(Answer::Text(json!({"say": word()}).to_string())).await;
    model.install(std::slice::from_ref(&name));
    model.context_in_tags(&name, own);
    let given = format!("builtin model {name:?} with its own context length {own} (GET /api/tags), SAAMBHA_OLLAMA_CONTEXT={local}, SAAMBHA_AUTO_COMPACT=0.5");
    let app = start(&model, &name, local, &[("AUTO_COMPACT", "0.5")]).await;
    app.click_dot().await;
    let carrying = |text: &str| model.requests().into_iter().map(|(_, body)| body)
        .find(|body: &Value| body["messages"].as_array().and_then(|m| m.last()).is_some_and(|m| m["content"].as_str().is_some_and(|c| c.contains(text))));

    // A third of its own window: far past SAAMBHA_OLLAMA_CONTEXT, but under the threshold of its own.
    let third = own / 3;
    model.use_tokens(third);
    let first = run(&app).await;
    assert!(bar_window_is(&app, own).await, "CHAT-3: {given}; ran {first:?}; expected the context bar's window {own}; got {:?}", context_bar(&app).await);
    model.use_tokens(10);
    let second = run(&app).await;
    assert!(eventually(async || carrying(&second).is_some()).await, "CHAT-3: {given}; sent {second:?}; expected it to reach the model; it was asked {:?}", model.requests());
    let request = carrying(&second).unwrap();
    assert!(request.to_string().contains(&first),
        "CHAT-4: {given}; {first:?} used {third} tokens (under half of {own}, over SAAMBHA_OLLAMA_CONTEXT), then sent {second:?}; expected no compaction, its request carrying {first:?} whole; it was {request}");

    // Past the threshold of its own window: compacts before the next message.
    let most = own * 7 / 10;
    model.use_tokens(most);
    let third_msg = run(&app).await;
    let used = async || context_bar(&app).await.and_then(|b| tokens(b.strip_prefix("Context: ")?.split(" of ").next()?)).is_some_and(|t| t > own as f64 / 2.0);
    assert!(eventually(used).await, "CHAT-3: {given}; sent {third_msg:?}, the model using {most} tokens; expected the context bar to show over half of {own}; got {:?}", context_bar(&app).await);
    model.use_tokens(10);
    let fourth = run(&app).await;
    assert!(eventually(async || carrying(&fourth).is_some()).await, "CHAT-4: {given}; sent {fourth:?}; expected it to reach the model; it was asked {:?}", model.requests());
    let request = carrying(&fourth).unwrap();
    assert!(!request.to_string().contains(&first),
        "CHAT-4: {given}; the last request used {most} tokens (over half of {own}), then sent {fourth:?}; expected the conversation compacted before it, its request no longer carrying {first:?} whole; it was {request}");
}
