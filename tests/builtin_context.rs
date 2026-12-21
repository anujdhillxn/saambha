//! The `builtin` harness's context window (specs/chat.md, CHAT-3, CHAT-4), from the desktop. A stand-in
//! Ollama (support/model.rs) at SAAMBHA_OLLAMA_URL reports a fresh, random context length for the model in
//! one place or another (`num_ctx` from `POST /api/show`, `details.context_length` from `GET /api/tags`,
//! `<family>.context_length` from `POST /api/show`'s `model_info`), or nowhere; the context bar is read
//! through the accessibility tree, and auto-compaction from what the model is asked.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::hash::{BuildHasher, RandomState};

use serde_json::json;
use support::model::{Answer, Context, Model};
use support::{App, eventually};

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

/// A fresh context length in [low, low + span).
fn length(low: u64, span: u64) -> u64 {
    low + RandomState::new().hash_one(2u8) % span
}

/// The context bar's description, if it shows.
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

/// Whether the bar's window is [expected] tokens. The bar shows the window in K to one decimal (0.1K =
/// 102.4 tokens), so it may be off by up to half of that from the exact length: hence ±0.06K.
fn window_is(bar: &Option<String>, expected: u64) -> bool {
    bar.as_deref().and_then(window_of).is_some_and(|w| (w - expected as f64).abs() <= 0.06 * 1024.0)
}

/// CHAT-3: each builtin model's window is the length Ollama reports for it: `num_ctx` (POST /api/show
/// parameters) over every other, kept across restarts; else `details.context_length` (GET /api/tags);
/// else `<family>.context_length` (POST /api/show model_info); else 4096. One stand-in Ollama holds a model
/// of each kind, all with fresh lengths; the app restarts on each in turn, in a new conversation.
#[tokio::test]
async fn builtin_uses_the_context_length_ollama_reports_for_each_model() {
    let ollama = Model::start(Answer::Text(word())).await;
    let model = || format!("{}:{}b", word(), length(1, 70));
    let (by_num_ctx, by_tags, by_family, unreported) = (model(), model(), model(), model());
    ollama.install(&[by_num_ctx.clone(), by_tags.clone(), by_family.clone(), unreported.clone()]);

    let num_ctx = length(6000, 20000);
    let other = length(40000, 60000);
    let family = word();
    ollama.context(&by_num_ctx, Context { num_ctx: Some(num_ctx), tags: Some(other), family: Some((family.clone(), other)) });
    let tags = length(8000, 120000);
    ollama.context(&by_tags, Context { tags: Some(tags), ..Default::default() });
    let own = length(8000, 120000);
    let family2 = word();
    ollama.context(&by_family, Context { family: Some((family2.clone(), own)), ..Default::default() });

    let cases = [
        (&by_num_ctx, num_ctx, format!("num_ctx {num_ctx} (POST /api/show parameters), details.context_length {other} (GET /api/tags) and {family}.context_length {other} (POST /api/show model_info)")),
        (&by_tags, tags, format!("no num_ctx, details.context_length {tags} in GET /api/tags")),
        (&by_family, own, format!("no num_ctx, {family2}.context_length {own} in POST /api/show model_info (family {family2})")),
        (&unreported, 4096, "no context length (POST /api/show 404, no details.context_length)".to_string()),
    ];
    let mut app: Option<App> = None;
    let mut earlier = String::new();
    for (name, expected, reported) in &cases {
        let settings = [("OLLAMA_URL", ollama.url.as_str()), ("BUILTIN_MODEL", name.as_str())];
        let fresh = app.is_none();
        let current = match app.take() { None => App::start("builtin", &settings, &[]).await, Some(a) => a.restart(&settings).await };
        current.click_dot().await;
        if !fresh {
            current.click("New conversation").await;
            let shows_earlier = async || current.on_screen().await.iter().any(|t| t.contains(earlier.as_str()));
            assert!(eventually(async || !shows_earlier().await).await,
                "CHAT-1: restarted on {name}, clicked New conversation; expected the chat to stop showing the earlier conversation ({earlier:?}); on screen: {:?}", current.on_screen().await);
        }
        let picker = format!("builtin · {name}");
        assert!(eventually(async || current.on_screen().await.iter().any(|t| t.contains(picker.as_str()))).await,
            "CHAT-11: started on SAAMBHA_BUILTIN_MODEL={name} in a new conversation; expected the chat's picker to show {picker:?}; on screen: {:?}", current.on_screen().await);
        let typed = format!("{} {}", word(), word());
        current.type_in_chat(&typed).await;
        assert!(eventually(async || window_is(&context_bar(&current).await, *expected)).await,
            "CHAT-3: builtin on {name} (SAAMBHA_BUILTIN_MODEL), Ollama reporting {reported}; ran {typed:?} in a new conversation; expected the context bar's window {expected} tokens; got {:?}", context_bar(&current).await);
        earlier = typed.clone();
        if *name == &by_num_ctx {
            let again = current.restart(&settings).await;
            again.click_dot().await;
            assert!(eventually(async || window_is(&context_bar(&again).await, *expected)).await,
                "CHAT-3: builtin on {name}, Ollama reporting {reported}; ran {typed:?}, then restarted; expected the context bar kept with its window {expected} tokens; got {:?}", context_bar(&again).await);
            app = Some(again);
        } else {
            app = Some(current);
        }
    }
}

/// CHAT-4, CHAT-3: auto-compaction measures against the length Ollama reports: under the threshold of it
/// nothing compacts (though far over 4096), at or above it the next message's request is compacted.
#[tokio::test]
async fn builtin_auto_compacts_against_the_reported_length() {
    let window = length(60000, 60000);
    let ollama = Model::start(Answer::Text(json!({"say": word()}).to_string())).await;
    let name = format!("{}:latest", word());
    ollama.install(std::slice::from_ref(&name));
    ollama.context(&name, Context { num_ctx: Some(window), ..Default::default() });
    let app = App::start("builtin", &[("OLLAMA_URL", ollama.url.as_str()), ("BUILTIN_MODEL", name.as_str()), ("AUTO_COMPACT", "0.5")], &[]).await;
    app.click_dot().await;
    let carrying = |text: &str| ollama.requests().into_iter().map(|(_, body)| body)
        .find(|body| body["messages"].as_array().and_then(|m| m.last()).is_some_and(|m| m["content"].as_str().is_some_and(|c| c.contains(text))));
    let given = format!("builtin on {name}, Ollama reporting num_ctx {window}, SAAMBHA_AUTO_COMPACT 0.5");

    let first = format!("{} {}", word(), word());
    let below = window * 2 / 5;
    ollama.use_tokens(below);
    app.type_in_chat(&first).await;
    assert!(eventually(async || window_is(&context_bar(&app).await, window)).await,
        "CHAT-3: {given}; ran {first:?}; expected the context bar's window {window} tokens; got {:?}", context_bar(&app).await);
    ollama.use_tokens(10);
    let second = format!("{} {}", word(), word());
    app.type_in_chat(&second).await;
    assert!(eventually(async || carrying(&second).is_some()).await, "CHAT-4: {given}; sent {second:?}; expected it to reach the model; it was asked {:?}", ollama.requests());
    let request = carrying(&second).unwrap();
    assert!(request.to_string().contains(&first),
        "CHAT-4, CHAT-3: {given}; {first:?} used {below} tokens (under half of {window}, over 4096), then sent {second:?}; expected nothing compacted, its request carrying {first:?} whole; it was {request}");

    let above = window * 3 / 5;
    ollama.use_tokens(above);
    let third = format!("{} {}", word(), word());
    app.type_in_chat(&third).await;
    assert!(eventually(async || carrying(&third).is_some()).await, "CHAT-4: {given}; sent {third:?}; expected it to reach the model; it was asked {:?}", ollama.requests());
    ollama.use_tokens(10);
    let fourth = format!("{} {}", word(), word());
    app.type_in_chat(&fourth).await;
    assert!(eventually(async || carrying(&fourth).is_some()).await, "CHAT-4: {given}; sent {fourth:?}; expected it to reach the model; it was asked {:?}", ollama.requests());
    let request = carrying(&fourth).unwrap();
    assert!(!request.to_string().contains(&first),
        "CHAT-4, CHAT-3: {given}; {third:?} used {above} tokens (over half of {window}), then sent {fourth:?}; expected the conversation compacted before it, so its request no longer carries {first:?} whole; it was {request}");
}
