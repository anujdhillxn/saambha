//! The `builtin` harness's model list (specs/chat.md, CHAT-28), from the desktop. A stand-in Ollama
//! (support/model.rs) at SAAMBHA_OLLAMA_URL reports fresh, random models installed (`GET /api/tags`):
//! some prepared for Saambha (`saambha-…`), some cloud (`…:cloud`, `…-cloud`), and others that are neither;
//! the chat's picker and Defaults for new conversations are read through the accessibility tree.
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

/// (listed, not listed): the installed models CHAT-28 lists, and those it doesn't, all fresh.
fn installed() -> (Vec<String>, Vec<String>) {
    let listed = vec![
        format!("saambha-{}:latest", word()),
        format!("saambha-{}-{}:8b", word(), word()),
        format!("{}:cloud", word()),
        format!("{}:{}b-cloud", word(), 100 + RandomState::new().hash_one(1u8) % 900),
        format!("{}-cloud", word()),
    ];
    let unlisted = vec![
        format!("{}:latest", word()),
        format!("{}-saambha-{}:latest", word(), word()),
        format!("{}:cloudy", word()),
        format!("{}-cloud-{}:latest", word(), word()),
        format!("{}:cloud-{}", word(), word()),
    ];
    (listed, unlisted)
}

/// Checks the model list on screen ([where_]) holds every one of [listed] and none of [unlisted].
async fn check_list(app: &App, listed: &[String], unlisted: &[String], where_: &str) {
    let given = format!("Ollama at SAAMBHA_OLLAMA_URL reporting installed (GET /api/tags) {:?}", [listed, unlisted].concat());
    let all_there = async || { let w = words(app).await; listed.iter().all(|m| w.contains(m)) };
    assert!(eventually(all_there).await,
        "CHAT-28: {given}; opened {where_}; expected every saambha-, :cloud and -cloud model listed by its name, {listed:?}; on screen: {:?}", app.on_screen().await);
    let w = words(app).await;
    let extra: Vec<_> = unlisted.iter().filter(|m| w.contains(m)).collect();
    assert!(extra.is_empty(),
        "CHAT-28: {given}; opened {where_}; expected no other installed model listed; it lists {extra:?}; on screen: {:?}", app.on_screen().await);
}

/// CHAT-28, CHAT-11: the chat's picker lists, for builtin, the saambha- and cloud models Ollama reports, and no other.
#[tokio::test]
async fn the_chat_lists_the_saambha_and_cloud_models_ollama_reports() {
    let (listed, unlisted) = installed();
    let ollama = Model::start(Answer::Text(word())).await;
    ollama.install(&[unlisted[0].clone(), listed[0].clone(), unlisted[1].clone(), listed[1].clone(), listed[2].clone(), unlisted[2].clone(), listed[3].clone(), unlisted[3].clone(), listed[4].clone(), unlisted[4].clone()]);
    let app = App::start("builtin", &[("OLLAMA_URL", ollama.url.as_str()), ("BUILTIN_MODEL", listed[0].as_str())], &[]).await;
    app.click_dot().await;
    app.click("New conversation").await;
    assert!(eventually(async || desktop(app.pid(), &["click-prefix", "builtin · "]).await.status.success()).await,
        "CHAT-11: SAAMBHA_HARNESS=builtin, SAAMBHA_BUILTIN_MODEL={}; expected the chat's picker button starting \"builtin · \"; on screen: {:?}", listed[0], app.on_screen().await);
    app.click("builtin").await;
    check_list(&app, &listed, &unlisted, "the chat's harness and model picker on builtin").await;
}

/// CHAT-28, AGENT-4: Defaults for new conversations lists, for builtin, the same models.
#[tokio::test]
async fn defaults_list_the_saambha_and_cloud_models_ollama_reports() {
    let (listed, unlisted) = installed();
    let ollama = Model::start(Answer::Text(word())).await;
    ollama.install(&[listed.clone(), unlisted.clone()].concat());
    let app = App::start("builtin", &[("OLLAMA_URL", ollama.url.as_str()), ("BUILTIN_MODEL", listed[2].as_str())], &[]).await;
    app.click_dot().await;
    app.click("Settings").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "Model")).await,
        "AGENT-4: clicked the rail's Settings; expected Defaults for new conversations with its Model field; on screen: {:?}", app.on_screen().await);
    app.click("builtin").await;
    check_list(&app, &listed, &unlisted, "Defaults for new conversations on builtin").await;
}
