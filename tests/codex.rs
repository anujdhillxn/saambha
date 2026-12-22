//! The Codex CLI harness (specs/chat.md CHAT-3, CHAT-18; specs/agents.md AGENT-9), from the outside.
//! SAAMBHA_CODEX_BIN is the tests' own fake (support/codex): it logs each run (its args, prompt, and the
//! text of every file in its CODEX_HOME) and prints Codex's JSON-lines events, with a
//! command step `echo <word>` when the prompt holds "run:<word>". Model names, prompts, windows, token
//! counts and credentials are fresh each run. Main chat is driven through the accessibility tree;
//! agents' tasks over HTTPS, read back from the branch they hand back.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use support::word;
use support::context::context_bar;
use support::context::bar_tokens;
use support::git::git_ok as git;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, HERE, desktop, eventually, fake_codex};

const PREFERENCES: &str = ".local/share/saambha/preferences.json";
const EFFORTS: [&str; 4] = ["low", "medium", "high", "xhigh"];
/// The context window of a codex model with none advertised (CHAT-3).
const FALLBACK: f64 = 272_000.0;

fn random(seed: u8) -> u64 {
    RandomState::new().hash_one(seed)
}

fn preferences(app: &App) -> Value {
    serde_json::from_str(&app.file(PREFERENCES)).unwrap_or(Value::Null)
}

/// The fake codex's runs, oldest first, from the log it keeps in $CODEX_HOME ([home]).
fn runs(home: &Path) -> Vec<Value> {
    std::fs::read_to_string(home.join("codex_calls.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn args(call: &Value) -> Vec<String> {
    call["args"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// The thread ids the fake gave or resumed, oldest first (from $CODEX_HOME/codex_threads).
fn threads(home: &Path) -> Vec<String> {
    std::fs::read_to_string(home.join("codex_threads")).unwrap_or_default().lines().map(String::from).collect()
}

/// Whether [args] carry on thread [thread]: name it, wherever among them.
fn carries(args: &[String], thread: &str) -> bool {
    args.iter().any(|a| a.contains(thread))
}

/// Whether [args] carry on any thread the fake gave.
fn carries_any(args: &[String]) -> bool {
    args.iter().any(|a| a.contains("thread-"))
}

/// Whether [args] name [model] (as an argument of its own, or a setting's value).
fn names_model(args: &[String], model: &str) -> bool {
    args.iter().any(|a| a == model || a.ends_with(&format!("={model}")) || a.ends_with(&format!("=\"{model}\"")))
}

/// Whether [args] give the reasoning effort [effort] (in whatever form the CLI takes it).
fn names_effort(args: &[String], effort: &str) -> bool {
    args.iter().enumerate().any(|(at, a)| {
        let value = |v: &str| v == effort || v == format!("\"{effort}\"");
        a.contains("effort") && (a.rsplit('=').next().is_some_and(value) || args.get(at + 1).is_some_and(|n| value(n)))
    })
}

/// What's wrong with the run [call] of [model] (at [effort], if given) for [text], if anything (CHAT-18, AGENT-9).
fn wrong_run(call: &Value, model: &str, effort: Option<&str>, text: &str) -> Option<String> {
    let args = args(call);
    if !names_model(&args, model) {
        return Some(format!("not run with model {model}"));
    }
    if let Some(e) = effort && !names_effort(&args, e) {
        return Some(format!("not run with reasoning effort {e}"));
    }
    let given = call["input"].as_str().unwrap_or("");
    (!given.contains(text)).then(|| format!("not given the message {text:?} (its prompt was {given:?})"))
}

/// The fake's reply to [text] shows in the chat.
async fn replied(app: &App, text: &str) -> bool {
    eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(text))).await
}

/// Whether [shown] is [want] as the bar rounds it (a tenth of a K or M).
fn near(shown: f64, want: f64) -> bool {
    (shown - want).abs() <= 0.06 * 1024.0 * if want >= 1024.0 * 1024.0 { 1024.0 } else { 1.0 } + 1.0
}

/// Whether the bar comes to show [window], and used tokens from the last turn's usage [usage]
/// ((input, cached, output); input counts the cached ones, as Codex reports it).
async fn bar_shows(app: &App, usage: (u64, u64, u64), window: f64) -> bool {
    let (i, c, o) = usage;
    let used = [i, i + o, i + c, i + c + o].map(|n| n as f64);
    eventually(async || context_bar(app).await.and_then(|b| bar_tokens(&b))
        .is_some_and(|(u, w)| near(w, window) && used.iter().any(|&n| near(u, n)))).await
}

/// Usage for a turn, fresh each run: (input, cached, output).
fn usage(salt: u8) -> (u64, u64, u64) {
    let n = random(salt);
    (20_000 + n % 60_000, 1_000 + (n >> 20) % 9_000, 100 + (n >> 40) % 900)
}

/// Opens the chat's picker (its button starts [shown]) and picks harness [harness]; what it offers.
async fn open_picker(app: &App, shown: &str, harness: &str) -> String {
    assert!(eventually(async || desktop(app.pid(), &["click-prefix", shown]).await.status.success()).await,
        "CHAT-11: expected the chat's picker button starting {shown:?}; on screen: {:?}", app.on_screen().await);
    app.click(harness).await;
    let now = format!("{harness} · ");
    let found = std::cell::RefCell::new(None);
    eventually(async || {
        *found.borrow_mut() = app.on_screen().await.into_iter().find(|s| s.starts_with(&now) && s.contains(" Model ") && s.contains(" Effort"));
        found.borrow().is_some()
    }).await;
    let screen = app.on_screen().await;
    found.into_inner().unwrap_or_else(|| panic!("CHAT-18: opened the chat's picker ({shown:?}) and picked {harness}; expected it to offer {harness}'s models and efforts; on screen: {screen:?}"))
}

/// The effort the chat's picker describes ("<harness>, <model>, <effort> effort").
async fn effort_shown(app: &App) -> Option<String> {
    app.descriptions().await.into_iter().find_map(|d| d.strip_suffix(" effort").and_then(|d| d.rsplit(", ").next()).map(String::from))
}

/// The open picker's Effort slider: its (min, max, value).
async fn slider(app: &App, set: Option<f64>) -> Option<(f64, f64, f64)> {
    let value = set.map(|v| v.to_string());
    let out = desktop(app.pid(), &[&["slider"][..], value.as_slice().iter().map(String::as_str).collect::<Vec<_>>().as_slice()].concat()).await;
    let n: Vec<f64> = String::from_utf8_lossy(&out.stdout).split_whitespace().filter_map(|w| w.parse().ok()).collect();
    (n.len() == 3).then(|| (n[0], n[1], n[2]))
}

/// The efforts the open picker's Effort slider steps through, in order, as its description names them.
async fn efforts(app: &App) -> Vec<String> {
    let Some((min, max, _)) = slider(app, None).await else { panic!("CHAT-18: opened the chat's picker on codex; expected its Effort slider; on screen: {:?}", app.on_screen().await) };
    let mut named = Vec::new();
    let mut at = min;
    while at <= max {
        slider(app, Some(at)).await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        named.push(effort_shown(app).await.unwrap_or_default());
        at += 1.0;
    }
    named
}

/// Moves the open picker's Effort slider to [effort].
async fn set_effort(app: &App, effort: &str) {
    let (min, _, _) = slider(app, None).await.unwrap();
    let at = EFFORTS.iter().position(|e| *e == effort).unwrap() as f64;
    slider(app, Some(min + at)).await;
    assert!(eventually(async || effort_shown(app).await.as_deref() == Some(effort)).await,
        "CHAT-18: moved the codex picker's Effort slider to step {at} of {EFFORTS:?}; expected it to pick {effort}; it describes {:?}", effort_shown(app).await);
}

/// Expands a reply's steps ("<n> step(s) …"), if they're folded.
async fn unfold_steps(app: &App) {
    let _ = desktop(app.pid(), &["click-prefix", "1 step"]).await;
    let _ = desktop(app.pid(), &["press", "1 step"]).await;
}

/// The models and efforts an open picker's text offers.
fn offered(text: &str) -> (Vec<String>, Vec<String>) {
    let models = text.split(" Model ").nth(1).unwrap_or("").split(" Effort").next().unwrap_or("").split_whitespace().map(String::from).collect();
    let efforts = text.split(" Effort").nth(1).unwrap_or("").split_whitespace().map(|s| s.trim_matches(|c: char| !c.is_alphanumeric()).to_string()).collect();
    (models, efforts)
}

/// Available harnesses are visible together on Defaults.
async fn default_harnesses(app: &App) -> Vec<String> {
    app.click("Settings").await;
    assert!(eventually(async || {
        let shown = app.on_screen().await;
        shown.iter().any(|s| s == "Model") && shown.iter().any(|s| s == "agy")
    }).await, "AGENT-4: expected harness segments on Defaults, saw {:?}", app.on_screen().await);
    app.on_screen().await
}

/// Shows the chat: a restart reopens it as it was left (CHAT-2), so the dot is clicked only if it's hidden.
async fn show_chat(app: &App) {
    if !eventually(async || app.on_screen().await.iter().any(|s| s == "New conversation" || s == "Conversations")).await {
        app.click_dot().await;
    }
}

/// A fresh number in [low, high).
fn between(low: u64, high: u64, salt: u8) -> u64 {
    low + random(salt) % (high - low)
}

/// Types [text], waits for its reply; the thread the fake ran it on.
async fn exchange(app: &App, home: &Path, text: &str) -> String {
    app.type_in_chat(text).await;
    assert!(replied(app, text).await, "CHAT-18: typed {text:?} on codex; expected its reply; on screen: {:?}", app.on_screen().await);
    threads(home).last().cloned().unwrap_or_default()
}

/// Starts the app on codex (the tests' fake, in its own CODEX_HOME), with [model] its only model, and [extra].
async fn start_codex(home: &Path, model: &str, extra: &[(&str, &str)]) -> (App, Vec<(String, String)>) {
    let mut settings = vec![("CODEX_BIN".to_string(), fake_codex()), ("CODEX_HOME".into(), home.to_string_lossy().into_owned()),
        ("CODEX_MODEL".into(), model.to_string())];
    settings.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let borrowed: Vec<(&str, &str)> = settings.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let app = App::start("codex", &borrowed, &[]).await;
    app.click_dot().await;
    (app, settings)
}

/// How many of the fake's exec runs were given [text].
fn runs_given(home: &Path, text: &str) -> usize {
    runs(home).iter().filter(|r| r["input"].as_str().is_some_and(|i| i.contains(text))).count()
}

#[path = "codex/runs.rs"]
mod runs;
#[path = "codex/agent.rs"]
mod agent;
#[path = "codex/compaction.rs"]
mod compaction;
#[path = "codex/usage.rs"]
mod usage;
#[path = "codex/contract.rs"]
mod contract;
