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
const EFFORTS: [&str; 4] = ["low", "medium", "high", "xhigh"];
/// The context window of a codex model with none advertised (CHAT-3).
const FALLBACK: f64 = 272_000.0;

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

/// Available harnesses are visible together on Defaults.
async fn default_harnesses(app: &App) -> Vec<String> {
    app.click("Settings").await;
    assert!(eventually(async || {
        let shown = app.on_screen().await;
        shown.iter().any(|s| s == "Model") && shown.iter().any(|s| s == "agy")
    }).await, "AGENT-4: expected harness segments on Defaults, saw {:?}", app.on_screen().await);
    app.on_screen().await
}

/// CHAT-18: with SAAMBHA_CODEX_BIN installed, codex is offered in the chat with SAAMBHA_CODEX_MODELS and
/// its four efforts, and the picks it runs with; and under Defaults for new conversations.
#[tokio::test]
async fn codex_is_offered_with_its_models_and_efforts_and_runs_with_the_picks() {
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

    let harnesses = default_harnesses(&app).await;
    assert!(harnesses.iter().any(|s| s == "codex"), "CHAT-18, AGENT-4: {given}; opened Defaults; expected codex offered; on screen: {harnesses:?}");
}

/// CHAT-18: with no Codex CLI installed, codex isn't offered in the chat, unless SAAMBHA_HARNESS is codex, but is
/// under Defaults; its default models.
#[tokio::test]
async fn codex_is_offered_in_the_chat_only_when_installed_or_configured_with_its_default_models() {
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
    let harnesses = default_harnesses(&app).await;
    assert!(harnesses.iter().any(|s| s == "codex"), "CHAT-18: SAAMBHA_CODEX_BIN not installed; opened Defaults; expected codex offered there all the same (dimmed); on screen: {harnesses:?}");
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
    check_contract(&call, &prompt, &when);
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
    check_contract(&call, &prompt, &format!("{when}, then {second:?}"));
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
    let picked = format!("codex · {second_model}");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with(&picked))).await,
        "CHAT-11: picked {second_model} in a new conversation's picker; expected the picker to show {picked:?}; on screen: {:?}", app.on_screen().await);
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

// ---- Compaction (CHAT-4, CHAT-15, CHAT-18), its readings (CHAT-3) and activity (CHAT-5). The fake records what
// each compaction did (support/codex: codex_compactions.jsonl), so these check what it was asked to compact and
// where, not how the app talks to it.

/// What the fake's compactions recorded, oldest first: {event: started|refused|finished|exited, outcome, thread,
/// models, args, cwd, codex_home}.
fn compaction_events(home: &Path) -> Vec<Value> {
    std::fs::read_to_string(home.join("codex_compactions.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// The compactions tried (started or refused).
fn compactions(home: &Path) -> Vec<Value> {
    compaction_events(home).into_iter().filter(|e| e["event"] == "started" || e["event"] == "refused").collect()
}

/// Whether the [n]th compaction tried has settled: refused, finished, or its server gone since.
fn compaction_settled(home: &Path, n: usize) -> bool {
    let events = compaction_events(home);
    let Some(at) = events.iter().enumerate().filter(|(_, e)| e["event"] == "started" || e["event"] == "refused").map(|(i, _)| i).nth(n - 1) else { return false };
    events[at]["event"] == "refused" || events[at + 1..].iter().any(|e| e["event"] == "finished" || e["event"] == "exited")
}

/// A fresh number in [low, high).
fn between(low: u64, high: u64, salt: u8) -> u64 {
    low + random(salt) % (high - low)
}

/// Starts the app on codex (the tests' fake, in its own CODEX_HOME), with [model] its only model, and [extra].
async fn start_codex(home: &Path, model: &str, extra: &[(&str, &str)]) -> (App, Vec<(String, String)>) {
    let mut settings = vec![("CODEX_BIN".to_string(), fake_codex()), ("CODEX_HOME".into(), home.to_string_lossy().into_owned()),
        ("CODEX_MODELS".into(), model.to_string()), ("CODEX_MODEL".into(), model.to_string())];
    settings.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let borrowed: Vec<(&str, &str)> = settings.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let app = App::start("codex", &borrowed, &[]).await;
    app.click_dot().await;
    (app, settings)
}

/// Makes the fake's next turns use one model request per entry of [requests] (input tokens), of [window].
fn requests(home: &Path, requests: &[u64], window: u64) {
    std::fs::write(home.join("codex_requests"), requests.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(" ")).unwrap();
    std::fs::write(home.join("codex_window"), window.to_string()).unwrap();
}

/// Whether the context bar comes to show [used] of [window] tokens.
async fn bar_reads(app: &App, used: u64, window: u64) -> bool {
    eventually(async || context_bar(app).await.and_then(|b| bar_tokens(&b)).is_some_and(|(u, w)| near(u, used as f64) && near(w, window as f64))).await
}

/// Whether the context bar shows [used] of [window] now.
async fn bar_is(app: &App, used: u64, window: u64) -> bool {
    context_bar(app).await.and_then(|b| bar_tokens(&b)).is_some_and(|(u, w)| near(u, used as f64) && near(w, window as f64))
}

/// Types [text], waits for its reply; the thread the fake ran it on.
async fn exchange(app: &App, home: &Path, text: &str) -> String {
    app.type_in_chat(text).await;
    assert!(replied(app, text).await, "CHAT-18: typed {text:?} on codex; expected its reply; on screen: {:?}", app.on_screen().await);
    threads(home).last().cloned().unwrap_or_default()
}

/// How many of the fake's exec runs were given [text].
fn runs_given(home: &Path, text: &str) -> usize {
    runs(home).iter().filter(|r| r["input"].as_str().is_some_and(|i| i.contains(text))).count()
}

/// Whether the chat shows the Compacting activity (CHAT-5).
async fn compacting(app: &App) -> bool {
    app.on_screen().await.iter().any(|s| s.contains("Compacting"))
}

/// Clicks the context bar and waits for the [n]th compaction to end and Compacting to clear; [why] for messages.
async fn click_compact(app: &App, home: &Path, n: usize, why: &str) {
    app.click("Context").await;
    assert!(eventually(async || compaction_settled(home, n)).await,
        "CHAT-4, CHAT-18: {why}; clicked the context bar; expected Codex asked to compact (compaction {n}); the fake recorded {:?}", compaction_events(home));
    assert!(eventually(async || !compacting(app).await).await, "CHAT-5: {why}; the compaction ended; expected Compacting to clear; on screen: {:?}", app.on_screen().await);
}

/// What's wrong with compaction [event] for [thread] on [model], in CODEX_HOME [home] and workspace [cwd] (CHAT-18).
fn wrong_compaction(event: &Value, thread: &str, model: &str, home: &Path, cwd: &Value) -> Option<String> {
    let given: Vec<String> = event["models"].as_array().map(|m| m.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
    if event["thread"] != thread {
        return Some(format!("compacted thread {} instead of the conversation's {thread}", event["thread"]));
    }
    if !given.iter().any(|m| m == model) && !names_model(&args(event), model) {
        return Some(format!("not given the conversation's model {model} (given {given:?}, args {})", event["args"]));
    }
    if event["codex_home"] != home.to_str().unwrap() || event["cwd"] != *cwd {
        return Some(format!("ran in CODEX_HOME {} at {}, not the conversation's {} at {cwd}", event["codex_home"], event["cwd"], home.display()));
    }
    None
}

/// CHAT-3, CHAT-18: the bar shows the turn's last model request (from the rollout's token_count, with its
/// effective window), not the thread's cumulative usage the CLI reports, including after a tool call.
#[tokio::test]
async fn codex_context_bar_reads_the_last_request_not_cumulative_usage() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let (app, _) = start_codex(home.path(), &model, &[]).await;
    let window = between(150_000, 400_000, 10);
    let (first, last) = (between(10_000, 30_000, 11), between(50_000, 90_000, 12));
    requests(home.path(), &[first, last], window);
    let typed = format!("{} {}", word(), word());
    exchange(&app, home.path(), &typed).await;
    assert!(bar_reads(&app, last, window).await,
        "CHAT-3: ran {typed:?} on codex; its turn made two model requests of {first} then {last} input tokens with an effective window of {window} (rollout token_count last_token_usage / model_context_window), turn.completed reporting the cumulative {}; expected the bar to show {last} of {window}; got {:?}", first + last, context_bar(&app).await);

    let next = between(20_000, 45_000, 13);
    requests(home.path(), &[between(1_000, 9_000, 14), next], window);
    let typed = format!("{} run:{}", word(), word());
    exchange(&app, home.path(), &typed).await;
    assert!(bar_reads(&app, next, window).await,
        "CHAT-3: then ran {typed:?} (a tool call), whose last request used {next} input tokens of {window}, cumulative usage now far more; expected the bar to show {next} of {window}; got {:?}", context_bar(&app).await);
}

/// CHAT-3: after a measured turn, a turn Codex gives no request size for shows that turn's combined input,
/// not the earlier turn's request, even beyond the window.
#[tokio::test]
async fn codex_context_bar_shows_a_turns_combined_input_without_a_request_size_even_beyond_the_window() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let (app, _) = start_codex(home.path(), &model, &[]).await;
    let window = between(150_000, 250_000, 15);
    let measured = between(20_000, 60_000, 16);
    requests(home.path(), &[measured], window);
    exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    assert!(bar_reads(&app, measured, window).await, "CHAT-3: ran a turn whose request used {measured} of {window}; expected the bar to show it; got {:?}", context_bar(&app).await);

    // No fresh token_count. The CLI's cumulative total (CHAT-27) increases by more than a window.
    std::fs::remove_file(home.path().join("codex_requests")).unwrap();
    let combined = between(300_000, 500_000, 17);
    std::fs::write(home.path().join("codex_usage"), format!("{} 0 0", measured + combined)).unwrap();
    let typed = format!("{} {}", word(), word());
    exchange(&app, home.path(), &typed).await;
    let shows = async || context_bar(&app).await.and_then(|b| bar_tokens(&b)).is_some_and(|(u, w)| near(u, combined as f64) && (near(w, window as f64) || near(w, FALLBACK)));
    assert!(eventually(shows).await,
        "CHAT-3: after a turn measured at {measured} of {window}, ran {typed:?}, for which Codex gave no request size, only the running total increasing by {combined} (over the window); expected the bar to show {combined} (unclamped) of {window} or 272K; got {:?}", context_bar(&app).await);
}

/// CHAT-4, CHAT-18, CHAT-5, CHAT-3: clicking the bar compacts the conversation's thread on its model, through
/// the configured Codex in the same home and workspace, showing Compacting until it completes and keeping
/// the bar until then; then the compacting turn's own size (not cumulative), with no prompt or reply added,
/// kept across restarts; the next message carries on the same thread.
#[tokio::test]
async fn clicking_the_codex_context_bar_compacts_its_thread() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let (app, settings) = start_codex(home.path(), &model, &[("AUTO_COMPACT", "0.95")]).await;
    let window = between(150_000, 400_000, 20);
    let used = between(30_000, 60_000, 21);
    requests(home.path(), &[used], window);
    let typed = format!("{} {}", word(), word());
    let thread = exchange(&app, home.path(), &typed).await;
    assert!(bar_reads(&app, used, window).await, "CHAT-3: ran {typed:?} using {used} of {window}; expected the bar to show it; got {:?}", context_bar(&app).await);
    let exec_runs = runs(home.path()).len();

    let (compacted, new_window, total) = (between(2_000, 9_000, 22), between(150_000, 400_000, 23), between(500_000, 900_000, 24));
    std::fs::write(home.path().join("codex_compact_usage"), format!("{compacted} {new_window} {total}")).unwrap();
    std::fs::write(home.path().join("codex_compact"), "hold").unwrap();
    app.click("Context").await;
    assert!(eventually(async || !compactions(home.path()).is_empty()).await,
        "CHAT-4, CHAT-18: clicked the context bar on codex; expected the configured Codex asked to compact; the fake recorded {:?}", compaction_events(home.path()));
    assert!(eventually(async || compacting(&app).await).await,
        "CHAT-4, CHAT-5: clicked the context bar; the compaction is still running; expected the chat to show Compacting; on screen: {:?}", app.on_screen().await);
    assert!(bar_is(&app, used, window).await,
        "CHAT-18: the compaction was accepted but hasn't completed; expected the bar still at {used} of {window}; got {:?}", context_bar(&app).await);
    let exec = runs(home.path()).last().cloned().unwrap();
    if let Some(wrong) = wrong_compaction(&compactions(home.path())[0], &thread, &model, home.path(), &exec["cwd"]) {
        panic!("CHAT-18: clicked the context bar of a conversation on thread {thread}, model {model}; expected that thread compacted on that model in its CODEX_HOME and workspace; {wrong}");
    }

    std::fs::write(home.path().join("compact_go"), "").unwrap();
    assert!(bar_reads(&app, compacted, new_window).await,
        "CHAT-4, CHAT-18, CHAT-3: the compacting turn completed, its own size {compacted} input of {new_window} (cumulative {total}); expected the bar to show {compacted} of {new_window}; got {:?}", context_bar(&app).await);
    assert!(eventually(async || !compacting(&app).await).await, "CHAT-5: compaction finished; expected Compacting to clear; on screen: {:?}", app.on_screen().await);
    assert_eq!(runs(home.path()).len(), exec_runs, "CHAT-4, CHAT-18: compacting by click; expected no prompt run; codex exec ran {:?}", &runs(home.path())[exec_runs..]);
    let shown = app.on_screen().await;
    assert!(shown.iter().any(|s| s.contains(&typed)) && shown.iter().filter(|s| s.starts_with("You said: ")).count() == 1,
        "CHAT-4: compacted after one exchange ({typed:?}); expected the visible history kept, with no chat exchange added; on screen: {shown:?}");

    let borrowed: Vec<(&str, &str)> = settings.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let app = app.restart(&borrowed).await;
    show_chat(&app).await;
    assert!(bar_reads(&app, compacted, new_window).await, "CHAT-4: compacted to {compacted} of {new_window}, then restarted; expected the bar kept; got {:?}", context_bar(&app).await);
    let typed = format!("{} {}", word(), word());
    let after = exchange(&app, home.path(), &typed).await;
    assert_eq!(after, thread, "CHAT-4, CHAT-18: compacted thread {thread}; expected the next message {typed:?} to carry on it; it ran on {after}");
}

/// CHAT-18, CHAT-4, CHAT-3: with Codex replaying an earlier turn's reading on resume, only the compacting turn's
/// own size counts: its input, or with input 0 or absent its per-turn total, never the cumulative total; a
/// compaction that fails, is refused, or gives no fresh size keeps the reading; the session carries on.
#[tokio::test]
async fn codex_compaction_reads_only_the_compacting_turns_own_size_and_keeps_it_otherwise() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let (app, _) = start_codex(home.path(), &model, &[("AUTO_COMPACT", "0.95")]).await;
    let window = between(150_000, 400_000, 60);
    let used = between(30_000, 60_000, 61);
    requests(home.path(), &[used], window);
    let thread = exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    assert!(bar_reads(&app, used, window).await, "CHAT-3: ran a message using {used} of {window}; expected the bar to show it; got {:?}", context_bar(&app).await);
    let (stale, stale_window) = (between(70_000, 120_000, 62), between(150_000, 400_000, 63));
    std::fs::write(home.path().join("codex_resume_usage"), format!("{stale} {stale_window}")).unwrap();
    let replay = format!("Codex replays an earlier turn's reading ({stale} of {stale_window}) on resuming the thread");

    // Unmeasured, failed and refused compactions first: the reading stays at the message's.
    let mut reading = (used, window);
    let kept = async |mode: &str, how: &str, reading: (u64, u64)| {
        let n = compactions(home.path()).len() + 1;
        std::fs::write(home.path().join("codex_compact"), mode).unwrap();
        let why = format!("bar at {} of {}; {replay}; the compaction {how}", reading.0, reading.1);
        click_compact(&app, home.path(), n, &why).await;
        assert!(bar_is(&app, reading.0, reading.1).await,
            "CHAT-18, CHAT-4: {why}; expected the reading kept (not the replayed {stale} of {stale_window}); got {:?}", context_bar(&app).await);
    };
    kept("no-usage", "completed with no size of its own", reading).await;
    kept("fail", "failed", reading).await;
    kept("reject", "was refused", reading).await;

    // Measured: input 0, then input absent, with a positive per-turn total.
    std::fs::write(home.path().join("codex_compact"), "").unwrap();
    for (input, salt) in [("0", 64), ("-", 66)] {
        let (total, new_window, cumulative) = (between(5_000, 20_000, salt), between(150_000, 400_000, salt + 1), between(500_000, 900_000, salt));
        std::fs::write(home.path().join("codex_compact_usage"), format!("{input} {new_window} {cumulative} {total}")).unwrap();
        let how = if input == "0" { "input 0" } else { "no input count" };
        let why = format!("{replay}; the compacting turn completed with {how}, per-turn total {total} of {new_window}, cumulative {cumulative}");
        app.click("Context").await;
        assert!(bar_reads(&app, total, new_window).await, "CHAT-18, CHAT-3: {why}; expected the bar to show {total} of {new_window}; got {:?}", context_bar(&app).await);
        reading = (total, new_window);
    }
    assert!(eventually(async || compactions(home.path()).len() == 5 && compaction_settled(home.path(), 5)).await, "CHAT-18: clicked the context bar 5 times; expected 5 compactions; the fake recorded {:?}", compaction_events(home.path()));
    for event in compactions(home.path()) {
        assert_eq!(event["thread"], thread.as_str(), "CHAT-18: expected every compaction of the conversation's thread {thread}; got {event}");
    }
    kept("no-usage", "completed with no size of its own, after a measured one", reading).await;
    let typed = format!("{} {}", word(), word());
    let after = exchange(&app, home.path(), &typed).await;
    assert_eq!(after, thread, "CHAT-4, CHAT-18: after compactions of thread {thread}, some failed or refused; expected the next message {typed:?} to carry on it; it ran on {after}");
}

/// CHAT-4, CHAT-15, CHAT-5: below the threshold nothing compacts; at or above it, the next message waits,
/// showing Compacting, for the thread's compaction to complete, then runs once on the same thread.
#[tokio::test]
async fn codex_compacts_before_the_next_message_at_the_threshold_and_sends_it_once() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let threshold = between(30, 70, 40) as f64 / 100.0;
    let (app, _) = start_codex(home.path(), &model, &[("AUTO_COMPACT", &threshold.to_string())]).await;
    let window = between(150_000, 400_000, 41);
    let below = (window as f64 * (threshold - 0.15)) as u64;
    requests(home.path(), &[below], window);
    let thread = exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    assert!(compactions(home.path()).is_empty(),
        "CHAT-4, CHAT-15: used {below} of {window}, under the threshold {threshold}; expected no compaction before the next message; the fake recorded {:?}", compaction_events(home.path()));

    let above = (window as f64 * (threshold + 0.1)) as u64;
    requests(home.path(), &[above], window);
    exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    assert!(bar_reads(&app, above, window).await, "CHAT-3: used {above} of {window}; expected the bar to show it; got {:?}", context_bar(&app).await);

    std::fs::write(home.path().join("codex_compact"), "hold").unwrap();
    let (compacted, new_window) = (between(2_000, 9_000, 42), between(150_000, 400_000, 43));
    std::fs::write(home.path().join("codex_compact_usage"), format!("{compacted} {new_window} 999999")).unwrap();
    requests(home.path(), &[compacted + 500], new_window);
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    let when = format!("used {above} of {window}, over the threshold {threshold}, then typed {typed:?}");
    assert!(eventually(async || compactions(home.path()).len() == 1).await, "CHAT-4, CHAT-15: {when}; expected a compaction first; the fake recorded {:?}", compaction_events(home.path()));
    assert_eq!(compactions(home.path())[0]["thread"], thread.as_str(), "CHAT-18: {when}; expected thread {thread} compacted");
    assert!(eventually(async || compacting(&app).await).await, "CHAT-5: {when}; compaction still running; expected Compacting; on screen: {:?}", app.on_screen().await);
    assert_eq!(runs_given(home.path(), &typed), 0, "CHAT-4: {when}; the compaction hasn't completed (Compacting shows); expected the message to wait for it, but codex exec already ran it");

    std::fs::write(home.path().join("compact_go"), "").unwrap();
    assert!(replied(&app, &typed).await, "CHAT-4: {when}; compaction completed; expected the message to run; on screen: {:?}", app.on_screen().await);
    assert_eq!(threads(home.path()).last(), Some(&thread), "CHAT-4: {when}; expected the message to carry on the compacted thread {thread}; threads: {:?}", threads(home.path()));
    assert!(eventually(async || !compacting(&app).await).await, "CHAT-5: the reply arrived; expected Compacting cleared; on screen: {:?}", app.on_screen().await);
    // A message after it, answered, so any second run of the first would have shown by then.
    std::fs::remove_file(home.path().join("codex_requests")).unwrap();
    std::fs::write(home.path().join("codex_usage"), "1000 0 0").unwrap();
    exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    assert_eq!(runs_given(home.path(), &typed), 1, "CHAT-4: {when}; expected the message sent once after compaction; codex exec ran it {} times", runs_given(home.path(), &typed));
    assert_eq!(compactions(home.path()).len(), 1, "CHAT-4: {when}, then a message under the threshold; expected one compaction; the fake recorded {:?}", compaction_events(home.path()));
}

/// CHAT-4, CHAT-15: compactions before a message that fail or are refused let each message proceed once, on
/// the same thread.
#[tokio::test]
async fn a_failed_codex_compaction_before_a_message_lets_it_proceed_once() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let (app, _) = start_codex(home.path(), &model, &[("AUTO_COMPACT", "0.5")]).await;
    let window = between(150_000, 400_000, 50);
    let above = (window as f64 * 0.8) as u64;
    requests(home.path(), &[above], window);
    let thread = exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    let mut sent = Vec::new();
    for (n, mode, how) in [(1, "fail", "its turn failed"), (2, "reject", "it was refused")] {
        std::fs::write(home.path().join("codex_compact"), mode).unwrap();
        let typed = format!("{} {}", word(), word());
        let when = format!("used {above} of {window}, over the threshold 0.5, typed {typed:?}, and the compaction before it failed ({how})");
        let on = exchange(&app, home.path(), &typed).await;
        assert_eq!(compactions(home.path()).len(), n, "CHAT-4, CHAT-15: {when}; expected one compaction tried before it; the fake recorded {:?}", compaction_events(home.path()));
        assert_eq!(on, thread, "CHAT-4: {when}; expected the session intact, the message on thread {thread}; it ran on {on}");
        sent.push((typed, when));
    }
    // Each was answered before the next was typed, and one more follows, so any second run has shown by then.
    std::fs::write(home.path().join("codex_compact"), "").unwrap();
    exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    for (typed, when) in sent {
        assert_eq!(runs_given(home.path(), &typed), 1, "CHAT-4: {when}; expected the message run once; codex exec ran it {} times", runs_given(home.path(), &typed));
    }
}

async fn exchange_with_usage(app: &App, home: &Path, message: &str) -> String {
    let (input, read, output) = (between(300, 500, 1), between(100, 200, 2), between(200, 300, 3));
    let counts = format!("{} {read} {output}", input + read);
    std::fs::write(home.join("codex_usage"), &counts).unwrap();
    let thread = exchange(app, home, message).await;
    let sent = format!("sent {message:?} on {thread}, adding {counts} (input, cached, output) to thread totals");
    let expected = json!({"input_tokens":input, "cache_read_tokens":read, "output_tokens":output, "cache_write_tokens":0});
    support::check_usage(app, message, &sent, expected).await;
    thread
}

/// CHAT-14, CHAT-27: the fake reports running thread totals with cached tokens included in input.
#[tokio::test]
async fn codex_usage_is_per_message_and_a_branch_copies_the_thread() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let (app, settings) = start_codex(home, &format!("gpt-{}", word()), &[]).await;
    std::fs::write(home.join("codex_cumulative"), "").unwrap();
    let command = word();
    let first = format!("run:{command}");
    let source = exchange_with_usage(&app, home, &first).await;
    for message in [word(), word()] {
        let current = exchange_with_usage(&app, home, &message).await;
        assert_eq!(current, source, "CHAT-27: typed {message:?}; expected thread {source}; got {current}");
    }
    let original_id = app.history()[0]["session"].as_str().unwrap().to_owned();

    let (branch_request, answer, branch) = (word(), word(), word());
    let reply = json!({"say":answer, "branch":branch});
    std::fs::write(home.join("codex_reply"), reply.to_string()).unwrap();
    app.type_in_chat(&branch_request).await;
    let sent = format!("started with {first:?}, sent {branch_request:?} on {source}, answered {reply}");
    assert!(replied(&app, &branch).await, "CHAT-14: {sent}; expected the copy to answer {branch:?}; got {:?}", app.on_screen().await);
    let calls = runs(home);
    assert_eq!(calls.len(), 5, "CHAT-14: {sent}; expected exactly five messages; got {calls:?}");
    let copy = &calls[4];
    assert_ne!(copy["thread"], source, "CHAT-14: {sent}; expected a separate thread; got {copy}");
    let history = copy["history"].as_str().unwrap_or_default();
    assert!(history.contains("local_shell_call") && history.contains(&format!("echo {command}")) && history.contains(&branch_request) && history.contains(&answer),
        "CHAT-14: {sent}; expected the copy's prior thread history to include the command and latest exchange; got {history:?}");

    let follow = word();
    let continued = exchange(&app, home, &follow).await;
    assert_eq!(copy["thread"], continued, "CHAT-14: {sent}, typed {follow:?} in the shown chat; expected the copy; got {continued}");

    let mut reopened: Vec<_> = settings.iter().map(|(k,v)| (k.as_str(), v.as_str())).collect();
    reopened.push(("OPEN_CONVERSATION", &original_id));
    let app = app.restart(&reopened).await;
    show_chat(&app).await;
    assert!(eventually(async || {
        let shown = app.on_screen().await;
        shown.iter().any(|s| s.contains(&answer)) && !shown.iter().any(|s| s.contains(&follow) || s.contains(&branch))
    }).await, "CHAT-14: {sent}, reopened {original_id}; expected {answer:?} without the copy's messages; got {:?}", app.on_screen().await);
    let last = word();
    let original = exchange_with_usage(&app, home, &last).await;
    let calls = runs(home);
    let history = calls.last().unwrap()["history"].as_str().unwrap_or_default();
    assert!(original == source && history.contains(&answer) && !history.contains(&follow),
        "CHAT-14: {sent}, typed {follow:?} in the copy then {last:?} in the original; expected {source} without {follow:?}; got {original} with {history:?}");

    let (request, unsent) = (word(), word());
    let reply = json!({"say":word(), "branch":unsent});
    std::fs::write(home.join("codex_mode"), "fail-fork").unwrap();
    std::fs::write(home.join("codex_reply"), reply.to_string()).unwrap();
    app.type_in_chat(&request).await;
    let sent = format!("typed {request:?}, replied {reply}, Codex rejected the fork");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| {
        let text = s.to_lowercase();
        (text.contains("branch") || text.contains("fork")) &&
            ["fail", "error", "unable", "couldn", "cannot", "could not", "didn", "can’t", "can't"].iter().any(|s| text.contains(s))
    })).await, "CHAT-14: {sent}; expected a visible fork failure; got {:?}", app.on_screen().await);
    let after = word();
    let thread = exchange(&app, home, &after).await;
    assert_eq!(thread, source, "CHAT-14: {sent}, then {after:?}; expected the source thread; got {thread}");
    assert_eq!(runs_given(home, &unsent), 0, "CHAT-14: {sent}; expected no branch message sent; got {:?}", runs(home));
}

/// The tag values permitted for the top-level component, including alternatives and local definitions.
fn component_types<'a>(schema: &'a Value, node: &'a Value, tags: &mut Vec<&'a str>) {
    if let Some(path) = node["$ref"].as_str().and_then(|s| s.strip_prefix('#'))
        && let Some(target) = schema.pointer(path) {
        component_types(schema, target, tags);
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(options) = node[key].as_array() {
            for option in options { component_types(schema, option, tags); }
        }
    }
    let tag = &node["properties"]["type"];
    if let Some(value) = tag["const"].as_str() { tags.push(value); }
    if let Some(values) = tag["enum"].as_array() { tags.extend(values.iter().filter_map(Value::as_str)); }
}

fn check_contract(call: &Value, prompt: &str, sent: &str) {
    assert!(call["instructions"].as_str().is_some_and(|s| s.contains(prompt)),
        "CHAT-18: {sent}; expected {prompt:?} as Codex's model instructions; got {}", call["instructions"]);
    let schema: Value = serde_json::from_str(call["output_schema"].as_str().unwrap_or_default())
        .unwrap_or_else(|e| panic!("CHAT-18: {sent}; expected a JSON output schema; got {} ({e})", call["output_schema"]));
    let props = &schema["properties"];
    assert!(schema["type"] == "object" && schema["additionalProperties"] == false
        && props.as_object().is_some_and(|p| p.len() == 4 && ["say", "reply", "next", "branch"].iter().all(|k| p.contains_key(*k))),
        "CHAT-18: {sent}; expected an object limited to say, reply, next and branch; got {schema}");
    let mut types = Vec::new();
    component_types(&schema, &props["reply"], &mut types);
    types.sort_unstable();
    types.dedup();
    assert_eq!(types, ["badge","card","check","choices","fields","grid","image","list","ref","stack","table","text"],
        "CHAT-18: {sent}; expected exactly the reply component types; got {types:?} from {schema}");
}
