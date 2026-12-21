//! The `builtin` harness's model list (specs/chat.md, CHAT-28), from the desktop. A stand-in Ollama
//! (support/model.rs) at SAAMBHA_OLLAMA_URL reports fresh, random models installed (`GET /api/tags`):
//! plain, cloud (`…:cloud`, `…-cloud`) and `saambha-…` names alike, all of which it lists; the chat's picker and Defaults for new conversations are read through the accessibility tree.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::hash::{BuildHasher, RandomState};

use support::model::{Answer, Model};
use support::{App, desktop, eventually};

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

/// Every whitespace-separated word on screen.
async fn words(app: &App) -> Vec<String> {
    app.on_screen().await.iter().flat_map(|s| s.split_whitespace().map(String::from).collect::<Vec<_>>()).collect()
}

/// Fresh installed models of every kind Ollama names: plain, tagged, `saambha-…`, cloud and look-alikes.
fn installed() -> Vec<String> {
    vec![
        format!("{}:latest", word()),
        format!("{}-{}:8b", word(), word()),
        format!("saambha-{}:latest", word()),
        format!("{}:cloud", word()),
        format!("{}:{}b-cloud", word(), 100 + RandomState::new().hash_one(1u8) % 900),
        format!("{}-cloud", word()),
        format!("{}-saambha-{}:latest", word(), word()),
        format!("{}/{}:q4_K_M", word(), word()),
    ]
}

/// Checks the model list on screen ([where_]) holds every one of [listed] by its name.
async fn check_list(app: &App, listed: &[String], where_: &str) {
    let given = format!("Ollama at SAAMBHA_OLLAMA_URL reporting installed (GET /api/tags) {listed:?}");
    let all_there = async || { let w = words(app).await; listed.iter().all(|m| w.contains(m)) };
    assert!(eventually(all_there).await,
        "CHAT-28: {given}; opened {where_}; expected every installed model listed by its name as Ollama reports it (none filtered out); missing {:?}; on screen: {:?}",
        { let w = words(app).await; listed.iter().filter(|m| !w.contains(m)).cloned().collect::<Vec<_>>() }, app.on_screen().await);
}

/// CHAT-28, CHAT-11: the chat's picker lists, for builtin, every model Ollama reports installed.
#[tokio::test]
async fn the_chat_lists_every_model_ollama_reports() {
    let listed = installed();
    let ollama = Model::start(Answer::Text(word())).await;
    ollama.install(&listed);
    let app = App::start("builtin", &[("OLLAMA_URL", ollama.url.as_str()), ("BUILTIN_MODEL", listed[0].as_str())], &[]).await;
    app.click_dot().await;
    app.click("New conversation").await;
    assert!(eventually(async || desktop(app.pid(), &["click-prefix", "builtin · "]).await.status.success()).await,
        "CHAT-11: SAAMBHA_HARNESS=builtin, SAAMBHA_BUILTIN_MODEL={}; expected the chat's picker button starting \"builtin · \"; on screen: {:?}", listed[0], app.on_screen().await);
    app.click("builtin").await;
    check_list(&app, &listed, "the chat's harness and model picker on builtin").await;
}

/// CHAT-28, AGENT-4: Defaults for new conversations lists, for builtin, the same models.
#[tokio::test]
async fn defaults_list_every_model_ollama_reports() {
    let listed = installed();
    let ollama = Model::start(Answer::Text(word())).await;
    ollama.install(&listed);
    let app = App::start("builtin", &[("OLLAMA_URL", ollama.url.as_str()), ("BUILTIN_MODEL", listed[2].as_str())], &[]).await;
    app.click_dot().await;
    app.click("Settings").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "Model")).await,
        "AGENT-4: clicked the rail's Settings; expected Defaults for new conversations with its Model field; on screen: {:?}", app.on_screen().await);
    app.click("builtin").await;
    check_list(&app, &listed, "Defaults for new conversations on builtin").await;
}
