//! The Codex CLI harness (specs/chat.md CHAT-3, CHAT-18; specs/agents.md AGENT-9), from the outside.
//! SAAMBHA_CODEX_BIN is the tests' own fake (support/codex): it logs each run (its args, prompt, and the
//! text of every file in its CODEX_HOME) and prints Codex's JSON-lines events, with a
//! command step `echo <word>` when the prompt holds "run:<word>". Model names, prompts, windows, token
//! counts and credentials are fresh each run. Main chat is driven through the accessibility tree;
//! agents' tasks over HTTPS, read back from the branch they hand back.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::process::Command;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, HERE, desktop, eventually, fake_codex};

const PREFERENCES: &str = ".local/share/saambha/preferences.json";
const DEFAULTS: &str = "Defaults for new conversations";
const AGENTS: &str = "Agents";
const EFFORTS: [&str; 4] = ["low", "medium", "high", "xhigh"];
/// The context window of a codex model with none advertised (CHAT-3).
const FALLBACK: f64 = 272_000.0;

/// Held for the whole of each test, so one's clicks can't land on another's app.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn random(seed: u8) -> u64 {
    RandomState::new().hash_one(seed)
}

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = random(0);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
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

/// The context bar's description, if it shows.
async fn context_bar(app: &App) -> Option<String> {
    app.descriptions().await.into_iter().find(|d| d.starts_with("Context: "))
}

/// "2.9K" as tokens (K and M in 1024s, as 976.6K is a 1M window).
fn tokens(text: &str) -> Option<f64> {
    let (number, scale) = match text.chars().last()? {
        'K' => (&text[..text.len() - 1], 1024.0),
        'M' => (&text[..text.len() - 1], 1024.0 * 1024.0),
        _ => (text, 1.0),
    };
    number.replace(',', "").parse::<f64>().ok().map(|n| n * scale)
}

/// The (used, window) the bar's "Context: <used> of <window> tokens" gives.
fn bar_tokens(bar: &str) -> Option<(f64, f64)> {
    let mut parts = bar.strip_prefix("Context: ")?.split(" of ");
    Some((tokens(parts.next()?.trim())?, tokens(parts.next()?.split_whitespace().next()?)?))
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

/// The harnesses the Agents section's Defaults harness picker (showing [current]) offers, then closes it.
async fn default_harnesses(app: &App, current: &str) -> Vec<String> {
    app.click("Agents").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == DEFAULTS)).await,
        "AGENT-4, CHAT-10: clicked the rail's Agents; expected {DEFAULTS:?}; on screen: {:?}", app.on_screen().await);
    let opened = eventually(async || desktop(app.pid(), &["press-under", DEFAULTS, AGENTS, current, "\u{2400}"]).await.status.success()).await;
    assert!(opened, "AGENT-4: expected a harness picker showing {current:?} under {DEFAULTS:?}; on screen: {:?}", app.on_screen().await);
    eventually(async || app.on_screen().await.iter().any(|s| s == "agy")).await;
    app.on_screen().await
}

/// CHAT-18: with SAAMBHA_CODEX_BIN installed, codex is offered in the chat with SAAMBHA_CODEX_MODELS and
/// its four efforts, and the picks it runs with; and under Defaults for new conversations.
#[tokio::test]
async fn codex_is_offered_with_its_models_and_efforts_and_runs_with_the_picks() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (first, second) = (format!("gpt-{}", word()), format!("gpt-{}-mini", word()));
    let models = format!("{first},{second}");
    let effort = EFFORTS[random(3) as usize % 4];
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let app = App::start("claude", &[("CODEX_BIN", &fake_codex()), ("CODEX_HOME", home.to_str().unwrap()), ("CODEX_MODELS", &models), ("CODEX_MODEL", &first)], &[]).await;
    let given = format!("SAAMBHA_CODEX_BIN installed, SAAMBHA_CODEX_MODELS={models}, SAAMBHA_CODEX_MODEL={first}");
    app.click_dot().await;
    app.click("New conversation").await;

    let text = open_picker(&app, "claude · ", "codex").await;
    let (models_offered, _) = offered(&text);
    assert_eq!(models_offered, [first.clone(), second.clone()], "CHAT-18: {given}; picked codex in the chat's picker; expected models {models}; it offers: {text:?}");
    app.click(&second).await;
    let efforts_offered = efforts(&app).await;
    assert_eq!(efforts_offered, EFFORTS, "CHAT-18: {given}; picked codex in the chat's picker and moved its Effort slider through each step; expected efforts {EFFORTS:?} (as the picker's description names them); got {efforts_offered:?}");
    set_effort(&app, effort).await;
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    let when = format!("{given}; picked codex · {second}, effort {effort}, and typed {typed:?}");
    assert!(eventually(async || !runs(home).is_empty()).await,
        "CHAT-18: {when}; codex never ran (in CODEX_HOME {}); log: {}", home.display(), app.file("saambha.log"));
    let call = &runs(home)[0];
    let ran = args(call);
    assert_eq!(wrong_run(call, &second, Some(effort), &typed), None, "CHAT-18: {when}; expected SAAMBHA_CODEX_BIN run with model {second} and effort {effort}, given the message; args: {ran:?}");
    assert!(!carries_any(&ran), "CHAT-18: {when}, the conversation's first message; expected a new session, not one carried on; args: {ran:?}");
    assert!(replied(&app, &typed).await, "CHAT-18: {when}; expected the final agent_message as the reply (\"You said: …{typed}\"); on screen: {:?}", app.on_screen().await);

    let harnesses = default_harnesses(&app, "claude").await;
    assert!(harnesses.iter().any(|s| s == "codex"), "CHAT-18, AGENT-4: {given}; opened the Defaults harness picker; expected codex offered; on screen: {harnesses:?}");
}

/// CHAT-18: with no Codex CLI installed, codex isn't offered, unless SAAMBHA_HARNESS is codex; its default models.
#[tokio::test]
async fn codex_is_offered_only_when_installed_or_configured_with_its_default_models() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let app = App::start("claude", &[], &[]).await;
    app.click_dot().await;
    app.click("New conversation").await;
    assert!(eventually(async || desktop(app.pid(), &["click-prefix", "claude · "]).await.status.success()).await,
        "CHAT-11: expected the chat's picker button; on screen: {:?}", app.on_screen().await);
    eventually(async || app.on_screen().await.iter().any(|s| s == "agy")).await;
    let shown = app.on_screen().await;
    assert!(!shown.iter().any(|s| s == "codex"), "CHAT-18: SAAMBHA_CODEX_BIN not installed, SAAMBHA_HARNESS=claude; opened the chat's picker; expected no codex; on screen: {shown:?}");
    let app = app.restart(&[]).await;
    show_chat(&app).await;
    let harnesses = default_harnesses(&app, "claude").await;
    assert!(!harnesses.iter().any(|s| s == "codex"), "CHAT-18: SAAMBHA_CODEX_BIN not installed; opened the Defaults harness picker; expected no codex; on screen: {harnesses:?}");
    drop(app);

    // Configured as SAAMBHA_HARNESS: offered, with the default models.
    let app = App::start("codex", &[], &[]).await;
    app.click_dot().await;
    app.click("New conversation").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "codex · gpt-6-luna")).await,
        "CHAT-18: SAAMBHA_HARNESS=codex (not installed), no SAAMBHA_CODEX_MODEL; expected New conversation's pick \"codex · gpt-6-luna\"; on screen: {:?}", app.on_screen().await);
    let text = open_picker(&app, "codex · ", "codex").await;
    let (models, _) = offered(&text);
    assert_eq!(models, ["gpt-6-luna", "gpt-5.6-luna"], "CHAT-18: SAAMBHA_HARNESS=codex, no SAAMBHA_CODEX_MODELS; expected the default models; it offers: {text:?}");
}

/// CHAT-18: the default CODEX_HOME carries Saambha's prompt, skills and login; a follow-up continues the same
/// session, and when resuming fails, a new one.
#[tokio::test]
async fn codex_runs_in_its_own_home_and_resumes_its_thread() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (prompt, skill, credential) = (format!("Prompt {} {}.", word(), word()), word(), format!("{{\"token\": \"{}\"}}", word()));
    let skill_text = format!("---\nname: {skill}\n---\nSkill {}.\n", word());
    let app = App::start("codex", &[("CODEX_BIN", &fake_codex())], &[]).await;
    let app = app.restart_with(&[("CODEX_BIN", &fake_codex())], |home| {
        std::fs::write(home.join("agent/system-prompt.md"), &prompt).unwrap();
        std::fs::create_dir_all(home.join("skills").join(&skill)).unwrap();
        std::fs::write(home.join("skills").join(&skill).join("SKILL.md"), &skill_text).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/auth.json"), &credential).unwrap();
    }).await;
    let expected_home = app.work.path().join(".local/share/saambha/codex");
    let codex_home = expected_home.as_path();
    let given = format!("SAAMBHA_HARNESS=codex, no SAAMBHA_CODEX_HOME, SAAMBHA_WORKSPACE's system-prompt.md {prompt:?}, skill {skill} in SAAMBHA_SKILLS_DIR, ~/.codex/auth.json {credential:?}");
    app.click_dot().await;
    app.click("New conversation").await;

    let first = format!("{} {}", word(), word());
    app.type_in_chat(&first).await;
    assert!(eventually(async || !runs(codex_home).is_empty()).await,
        "CHAT-18: {given}; typed {first:?}; expected codex to run in CODEX_HOME {}; log: {}", expected_home.display(), app.file("saambha.log"));
    let call = runs(codex_home)[0].clone();
    let when = format!("{given}; typed {first:?}");
    assert_eq!(call["codex_home"].as_str().map(Path::new), Some(expected_home.as_path()), "CHAT-18: {when}; expected CODEX_HOME {}; got {}", expected_home.display(), call["codex_home"]);
    assert_eq!(wrong_run(&call, "gpt-6-luna", None, &first), None, "CHAT-18: {when}; expected SAAMBHA_CODEX_BIN run with the default model gpt-6-luna, given the message; args: {:?}", args(&call));
    let files = call["files"].as_str().unwrap_or("");
    for (what, text) in [("Saambha's prompt", prompt.as_str()), ("the skill", skill_text.trim()), ("the login (~/.codex/auth.json)", credential.as_str())] {
        assert!(files.contains(text), "CHAT-18: {when}; expected CODEX_HOME to carry {what}, {text:?}; its files hold: {files:?}");
    }
    assert!(replied(&app, &first).await, "CHAT-18: {when}; expected the agent_message as the reply; on screen: {:?}", app.on_screen().await);
    let thread = runs(codex_home).len();
    let session = threads(codex_home).last().cloned().unwrap_or_else(|| panic!("CHAT-18: {when}; the fake codex started no session"));

    let second = format!("{} {}", word(), word());
    app.type_in_chat(&second).await;
    assert!(eventually(async || runs(codex_home).len() > thread).await, "CHAT-18: {when}, then {second:?}; codex didn't run again");
    let call = runs(codex_home)[thread].clone();
    let ran = args(&call);
    assert!(carries(&ran, &session), "CHAT-18: {when}, codex replied in session {session}, then typed {second:?}; expected the follow-up to continue session {session}; args: {ran:?}");
    assert_eq!(wrong_run(&call, "gpt-6-luna", None, &second), None, "CHAT-18: the follow-up {second:?}; args: {ran:?}");
    assert!(replied(&app, &second).await, "CHAT-18: the follow-up {second:?}; expected its reply; on screen: {:?}", app.on_screen().await);

    // Resume fails: a fresh session.
    std::fs::write(codex_home.join("codex_mode"), "fail-resume").unwrap();
    let before = runs(codex_home).len();
    let third = format!("{} {}", word(), word());
    app.type_in_chat(&third).await;
    let fresh = async || runs(codex_home)[before..].iter().any(|c| !carries(&args(c), &session));
    assert!(eventually(fresh).await, "CHAT-18: typed {third:?} with resuming session {session} failing; expected a retry in a new session (not naming {session}); runs: {:?}", &runs(codex_home)[before..]);
    assert!(replied(&app, &third).await, "CHAT-18: typed {third:?}, resume failed and it retried fresh; expected its reply; on screen: {:?}", app.on_screen().await);
}

/// CHAT-18, CHAT-5: a command execution shows as a live tool step while it runs, and stays with the reply.
#[tokio::test]
async fn codex_command_executions_show_as_live_steps() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = tempfile::tempdir().unwrap();
    let app = App::start("codex", &[("CODEX_BIN", &fake_codex()), ("CODEX_HOME", home.path().to_str().unwrap())], &[]).await;
    std::fs::write(home.path().join("codex_mode"), "hold").unwrap();
    app.click_dot().await;
    let marker = word();
    let typed = format!("{} run:{marker}", word());
    let command = format!("echo {marker}");
    app.type_in_chat(&typed).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&command))).await,
        "CHAT-18, CHAT-5: typed {typed:?}; codex started the command_execution `{command}` and holds it; expected a live tool step showing it; on screen: {:?}", app.on_screen().await);
    std::fs::write(home.path().join("go"), "").unwrap();
    assert!(replied(&app, &marker).await, "CHAT-18: the command finished; expected the agent_message reply; on screen: {:?}", app.on_screen().await);
    unfold_steps(&app).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&command))).await,
        "CHAT-5, AGENT-1: codex ran `{command}` and replied; expected the step to stay with its reply; on screen: {:?}", app.on_screen().await);
}

/// CHAT-3, CHAT-18: models with no advertised window show the context bar at 272K, with each turn's usage,
/// kept across restarts for each conversation.
#[tokio::test]
async fn codex_context_bar_shows_272k_for_models_with_no_advertised_window_across_restarts() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (first_model, second_model) = (format!("gpt-{}", word()), format!("gpt-{}-x", word()));
    let home = tempfile::tempdir().unwrap();
    let settings = [("CODEX_BIN", fake_codex()), ("CODEX_HOME", home.path().to_string_lossy().into_owned()),
        ("CODEX_MODELS", format!("{first_model},{second_model}")), ("CODEX_MODEL", first_model.clone())];
    let settings: Vec<(&str, &str)> = settings.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let app = App::start("codex", &settings, &[]).await;
    app.click_dot().await;

    let first_usage = usage(6);
    std::fs::write(home.path().join("codex_usage"), format!("{} {} {}", first_usage.0, first_usage.1, first_usage.2)).unwrap();
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    let first_when = format!("ran {typed:?} on codex · {first_model} (no context window advertised), turn usage {first_usage:?} (input, cached, output)");
    assert!(bar_shows(&app, first_usage, FALLBACK).await, "CHAT-3: {first_when}; expected the context bar to show its used tokens of 272K (272000 tokens); got {:?}", context_bar(&app).await);
    let app = app.restart(&settings).await;
    show_chat(&app).await;
    assert!(bar_shows(&app, first_usage, FALLBACK).await, "CHAT-3: {first_when}, then restarted; expected the context bar kept; got {:?}", context_bar(&app).await);
    let first_session = preferences(&app)["conversations"].as_object().and_then(|c| c.keys().next().cloned());

    // Another conversation, on the other model: its own usage, also of 272K.
    app.click("New conversation").await;
    let _ = open_picker(&app, "codex · ", "codex").await;
    app.click(&second_model).await;
    let second_usage = usage(7);
    std::fs::write(home.path().join("codex_usage"), format!("{} {} {}", second_usage.0, second_usage.1, second_usage.2)).unwrap();
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    let when = format!("ran {typed:?} in a new conversation on codex · {second_model} (no context window advertised), usage {second_usage:?}");
    assert!(bar_shows(&app, second_usage, FALLBACK).await, "CHAT-3: {when}; expected the context bar's window 272K (272000 tokens); got {:?}", context_bar(&app).await);
    let session = preferences(&app)["conversations"].as_object().and_then(|c| c.iter().find(|(_, p)| p["model"] == second_model.as_str()).map(|(s, _)| s.clone()))
        .unwrap_or_else(|| panic!("CHAT-11: picked codex · {second_model} for a conversation; expected it in preferences.json; it is {}", preferences(&app)));
    let mut reopened = settings.clone();
    reopened.push(("OPEN_CONVERSATION", &session));
    let app = app.restart(&reopened).await;
    show_chat(&app).await;
    assert!(bar_shows(&app, second_usage, FALLBACK).await, "CHAT-3: {when}, then restarted on it; expected the context bar kept at its usage of 272K; got {:?}", context_bar(&app).await);

    // The first conversation, reopened after both restarts, still shows its own.
    if let Some(first_session) = first_session.filter(|s| *s != session) {
        let mut reopened = settings.clone();
        reopened.push(("OPEN_CONVERSATION", &first_session));
        let app = app.restart(&reopened).await;
        show_chat(&app).await;
        assert!(bar_shows(&app, first_usage, FALLBACK).await, "CHAT-3: {first_when}; then another conversation ran and it restarted twice, reopening the first; expected its own context bar kept; got {:?}", context_bar(&app).await);
    }
}

/// Shows the chat: a restart reopens it as it was left (CHAT-2), so the dot is clicked only if it's hidden.
async fn show_chat(app: &App) {
    if !eventually(async || app.on_screen().await.iter().any(|s| s == "New conversation" || s == "Conversations")).await {
        app.click_dot().await;
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "test setup: git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// AGENT-9, AGENT-1, AGENT-3: agents on codex, with and without a model, run in their own CODEX_HOME with
/// their prompt in it (not in the repo), the user's credentials, live steps, and hand back their branch.
#[tokio::test]
async fn an_agent_on_codex_runs_in_its_own_codex_home_and_hands_back_its_branch() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (named, unnamed, model, default) = (word(), format!("{}x", word()), format!("gpt-{}", word()), format!("gpt-{}-d", word()));
    let prompts = [(named.clone(), format!("Agent prompt {} {}.", word(), word())), (unnamed.clone(), format!("Agent prompt {} {}.", word(), word()))];
    let repo = tempfile::Builder::new().prefix(&format!("repo-{}-", word())).tempdir().unwrap();
    let dir = repo.path();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    for (name, body) in &prompts {
        let model_line = if *name == named { format!("model: {model}\n") } else { String::new() };
        let md = format!("---\nname: {name}\ndescription: {} {}\nharness: codex\n{model_line}credentials: codex\nwrites: codex_calls.jsonl, src\nreads: src\n---\n{body}\n", word(), word());
        std::fs::create_dir_all(dir.join(".saambha/agents").join(name)).unwrap();
        std::fs::write(dir.join(".saambha/agents").join(name).join("AGENT.md"), md).unwrap();
    }
    git(dir, &["init", "-q", "-b", "master"]);
    git(dir, &["add", "-A"]);
    git(dir, &["-c", "user.name=me", "-c", "user.email=me@x", "commit", "-q", "-m", "First"]);
    let repos = dir.to_string_lossy().into_owned();
    let main_home = tempfile::tempdir().unwrap();
    let app = App::start("claude", &[("CODEX_BIN", &fake_codex()), ("CODEX_HOME", main_home.path().to_str().unwrap()), ("CODEX_MODEL", &default), ("AGENT_REPOS", &repos)], &[]).await;
    let credential = format!("{{\"token\": \"{}\"}}", word());
    std::fs::create_dir_all(app.work.path().join(".codex")).unwrap();
    std::fs::write(app.work.path().join(".codex/auth.json"), &credential).unwrap();

    let mut tasks = Vec::new();
    for (name, body) in &prompts {
        let wanted = if *name == named { &model } else { &default };
        let marker = word();
        let text = format!("task {} run:{marker}", word());
        let request = json!({"agent": name, "text": text, "parent": format!("p-{}", word())});
        let sent = format!("POST /subtasks {request} (agent {name}: harness codex, {}, credentials codex; SAAMBHA_CODEX_MODEL={default})",
            if *name == named { format!("model {model}") } else { "no model".into() });
        let (status, reply) = app.device(HERE, None).post("/subtasks", Some(request)).await;
        assert_eq!(status, StatusCode::OK, "AGENT-9: sent {sent}; expected 200, got {status} {reply}");
        let conversation = reply["conversation"].as_str().unwrap_or_else(|| panic!("AGENT-9: sent {sent}; expected a conversation id, got {reply}")).to_string();
        let branch = format!("agents/{name}/{}", &conversation[..8.min(conversation.len())]);
        let log = async || {
            let out = Command::new("git").current_dir(dir).args(["show", &format!("{branch}:codex_calls.jsonl")]).output().unwrap();
            out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        };
        assert!(eventually(async || log().await.is_some_and(|l| l.contains(&marker))).await,
            "AGENT-9, AGENT-3: sent {sent}; expected codex's run handed back on {branch} (codex_calls.jsonl, which it writes); log: {}", app.file("saambha.log"));
        let call: Value = serde_json::from_str(log().await.unwrap().lines().find(|l| l.contains(&marker)).unwrap()).unwrap();
        let ran = args(&call);
        assert_eq!(wrong_run(&call, wanted, None, &text), None, "AGENT-9: sent {sent}; expected codex run with model {wanted}, given the task; args: {ran:?}");
        let codex_home = call["codex_home"].as_str().unwrap_or("");
        assert!(!codex_home.is_empty() && Path::new(codex_home) != main_home.path() && !codex_home.starts_with(call["cwd"].as_str().unwrap_or("-")),
            "AGENT-9: sent {sent}; expected a CODEX_HOME of the agent's own (not main Saambha's {}, nor in the repo's tree {}); got {codex_home:?}", main_home.path().display(), call["cwd"]);
        let files = call["files"].as_str().unwrap_or("");
        assert!(files.contains(body.as_str()), "AGENT-9: sent {sent}; expected its CODEX_HOME to hold the agent's prompt ({body:?}); its files hold: {files:?}");
        assert!(files.contains(&credential), "AGENT-9: sent {sent} (credentials: codex), ~/.codex/auth.json {credential:?}; expected its CODEX_HOME to carry that login; its files hold: {files:?}");
        let changed = git(dir, &["diff", "--name-only", "master", &branch]);
        assert!(changed.lines().all(|f| f == "codex_calls.jsonl" || f.starts_with("src/")),
            "AGENT-9, AGENT-2: sent {sent}; expected {branch} to hold only the agent's changes (no AGENTS.md in the repo); it changes {changed:?}");
        let status = git(dir, &["status", "--porcelain"]);
        assert!(status.trim().is_empty() && !dir.join("AGENTS.md").exists(),
            "AGENT-9: sent {sent}; expected the repo's working tree left as it was (the prompt not written into it); git status: {status:?}");

        tasks.push((conversation, format!("echo {marker}"), sent));
    }

    // Each task's conversation, opened, shows the step it ran with its reply (AGENT-1).
    let mut app = app;
    for (conversation, command, sent) in tasks {
        app = app.restart(&[("CODEX_BIN", &fake_codex()), ("CODEX_HOME", main_home.path().to_str().unwrap()), ("CODEX_MODEL", &default),
            ("AGENT_REPOS", &repos), ("OPEN_CONVERSATION", &conversation)]).await;
        show_chat(&app).await;
        unfold_steps(&app).await;
        assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&command))).await,
            "AGENT-9, AGENT-1: sent {sent}; codex ran the command_execution `{command}` and replied; opened its task conversation {conversation}; expected the step shown with its reply; on screen: {:?}", app.on_screen().await);
    }
}
