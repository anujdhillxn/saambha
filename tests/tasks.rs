//! Scheduled tasks (specs/tasks.md): which harness, model and effort a task's run picks. Runs are
//! `POST /command` with "task" from this machine; which harness ran is told by which fake CLI logged the
//! run, and its model and effort by the `--model`/`--effort` it was given. Picks are set as a user's
//! choices are kept, in preferences.json (the app's data folder, ~/.local/share/saambha), changed while
//! the app is down: the selected harness ("harness"), each harness's model ("models") and the effort
//! ("effort"), and each conversation's own picks ("conversations"). Needs a desktop session (or xvfb-run).

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, HERE, eventually};

const PREFERENCES: &str = ".local/share/saambha/preferences.json";

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

/// An agy model (one `agy models` lists) and an effort, picked at random.
fn agy_model() -> &'static str {
    ["gemini-4-hydrogen-high", "gemini-4-hydrogen-low", "gemini-4-neon-medium"][RandomState::new().hash_one(1u8) as usize % 3]
}
fn effort() -> &'static str {
    ["medium", "high"][RandomState::new().hash_one(2u8) as usize % 2]
}

fn preferences(app: &App) -> Value {
    serde_json::from_str(&app.file(PREFERENCES)).unwrap_or(Value::Null)
}

fn edit_preferences(home: &Path, edit: impl FnOnce(&mut Value)) {
    let path = home.join(PREFERENCES);
    let mut prefs = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({"harness": null, "effort": null, "models": {}, "conversations": {}}));
    edit(&mut prefs);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string_pretty(&prefs).unwrap()).unwrap();
}

/// Each fake CLI's runs, oldest first: (harness, call with args and input).
fn runs(app: &App, harness: &str) -> Vec<Value> {
    let folder = if harness == "agy" { "agy" } else { "agent" };
    app.file(&format!("{folder}/{harness}_calls.jsonl")).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn arg(call: &Value, flag: &str) -> Option<String> {
    let args = call["args"].as_array()?;
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1)?.as_str().map(String::from)
}

/// Runs [text] as scheduled task [task]; what was sent, for messages.
async fn run_task(app: &App, task: &str, text: &str) -> String {
    let body = json!({"text": text, "speak": "none", "task": task});
    let sent = format!("POST /command {body}");
    let (status, reply) = app.device(HERE, None).post("/command", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "TASK-1: sent {sent}; expected 200, got {status} {reply}");
    sent
}

/// The conversations with picks in preferences.json.
fn conversations(app: &App) -> Vec<String> {
    preferences(app)["conversations"].as_object().map(|c| c.keys().cloned().collect()).unwrap_or_default()
}

/// The selected harness, each harness's model and the effort: the chat's active picks.
fn active(prefs: &Value) -> Value {
    json!({"harness": prefs["harness"], "models": prefs["models"], "effort": prefs["effort"]})
}

/// TASK-1
#[tokio::test]
async fn a_new_task_uses_the_selected_harness_its_model_and_the_effort_and_records_them() {
    let app = App::start("claude", &[], &[]).await;
    let (model, effort, claude_model) = (agy_model(), effort(), format!("claude-{}", word()));
    let app = app.restart_with(&[], |home| edit_preferences(home, |p| {
        p["harness"] = json!("agy");
        p["effort"] = json!(effort);
        p["models"] = json!({"agy": model, "claude": claude_model});
    })).await;
    let chosen = format!("selected harness agy (SAAMBHA_HARNESS=claude), its model {model}, effort {effort} in preferences.json");
    let before = active(&preferences(&app));
    let task = format!("task-{}", word());
    let sent = run_task(&app, &task, &format!("{} {}", word(), word())).await;

    let agy = runs(&app, "agy");
    assert!(runs(&app, "claude").is_empty() && agy.len() == 1,
        "TASK-1: with {chosen}, sent {sent} (a task with no saved picks); expected it run once in agy, not claude; agy ran {agy:?}, claude ran {:?}", runs(&app, "claude"));
    let (got_model, got_effort) = (arg(&agy[0], "--model"), arg(&agy[0], "--effort"));
    assert!(got_model.as_deref() == Some(model) && got_effort.as_deref() == Some(effort),
        "TASK-1: with {chosen}, sent {sent}; expected agy run with --model {model} --effort {effort}; it was run with {}", agy[0]["args"]);

    let prefs = preferences(&app);
    let recorded: Vec<&Value> = prefs["conversations"].as_object().map(|c| c.values().collect()).unwrap_or_default();
    let expected = json!({"harness": "agy", "model": model, "effort": effort});
    assert!(recorded.iter().any(|r| **r == expected),
        "TASK-1: with {chosen}, sent {sent}; expected its conversation's picks recorded in preferences.json as {expected}; its conversations are {}", prefs["conversations"]);
    assert_eq!(active(&prefs), before,
        "TASK-1: with {chosen}, sent {sent}; expected the chat's active harness, models and effort in preferences.json left as they were");
}

/// TASK-1
#[tokio::test]
async fn a_tasks_model_belongs_to_its_harness() {
    let app = App::start("claude", &[], &[]).await;
    let claude_model = format!("claude-{}", word());
    let app = app.restart_with(&[], |home| edit_preferences(home, |p| {
        p["harness"] = json!("agy");
        p["models"] = json!({"claude": claude_model});
    })).await;
    let sent = run_task(&app, &format!("task-{}", word()), &word()).await;
    let agy = runs(&app, "agy");
    assert_eq!(agy.len(), 1, "TASK-1: with selected harness agy in preferences.json, sent {sent}; expected one agy run; got {agy:?}");
    let model = arg(&agy[0], "--model");
    assert!(model.as_deref() != Some(claude_model.as_str()) && !model.as_deref().unwrap_or("").starts_with("claude"),
        "TASK-1: with selected harness agy, no agy model chosen and claude's model {claude_model}, sent {sent}; expected agy run with an agy model, not a Claude one; it was run with --model {model:?}");
    let prefs = preferences(&app);
    let recorded = prefs["conversations"].as_object().and_then(|c| c.values().next().cloned()).unwrap_or(Value::Null);
    assert!(recorded["harness"] == "agy" && !recorded["model"].as_str().unwrap_or("claude").starts_with("claude"),
        "TASK-1: sent {sent} with agy selected; expected its picks recorded as agy with an agy model; recorded {recorded}");
}

/// TASK-1
#[tokio::test]
async fn a_task_keeps_its_conversations_picks_whatever_is_selected() {
    let app = App::start("claude", &[], &[]).await;
    let task = format!("task-{}", word());
    let first = run_task(&app, &task, &word()).await;
    let convs = conversations(&app);
    assert_eq!(convs.len(), 1, "TASK-1: sent {first}; expected its conversation's picks recorded in preferences.json; conversations: {convs:?}");
    let picks = preferences(&app)["conversations"][&convs[0]].clone();
    let session = arg(&runs(&app, "claude")[0], "--session-id");

    let effort = effort();
    let app = app.restart_with(&[], |home| edit_preferences(home, |p| {
        p["harness"] = json!("agy");
        p["effort"] = json!(effort);
        p["models"] = json!({"agy": agy_model()});
    })).await;
    let before = active(&preferences(&app));
    let second = run_task(&app, &task, &word()).await;
    let claude = runs(&app, "claude");
    assert!(runs(&app, "agy").is_empty() && claude.len() == 2,
        "TASK-1: sent {first} (run in claude, picks {picks}), then selected agy with effort {effort}, then sent {second}; expected the task's own saved picks used: run in claude again, not agy; claude ran {claude:?}, agy ran {:?}", runs(&app, "agy"));
    let run = &claude[1];
    assert!(arg(run, "--model").as_ref() == picks["model"].as_str().map(String::from).as_ref()
        && arg(run, "--effort").as_ref() == picks["effort"].as_str().map(String::from).as_ref(),
        "TASK-1: then sent {second} with agy and effort {effort} selected; expected the task's saved picks {picks} used; claude was run with {}", run["args"]);
    assert!(session.is_some() && arg(run, "--resume") == session,
        "TASK-1: then sent {second}; expected it to carry on its claude session {session:?}; claude was run with {}", run["args"]);
    let prefs = preferences(&app);
    assert_eq!(prefs["conversations"][&convs[0]], picks, "TASK-1: after {second}, expected the task conversation's recorded picks unchanged");
    assert_eq!(active(&prefs), before, "TASK-1: after {second}, expected the chat's active harness, models and effort left as they were");
}

/// TASK-1
#[tokio::test]
async fn a_task_switched_to_another_harness_is_handed_its_chat_so_far() {
    let app = App::start("claude", &[], &[]).await;
    let task = format!("task-{}", word());
    let said = format!("{} {}", word(), word());
    let first = run_task(&app, &task, &said).await;
    let convs = conversations(&app);
    assert_eq!(convs.len(), 1, "TASK-1: sent {first}; expected its conversation's picks recorded in preferences.json; conversations: {convs:?}");
    let conv = convs[0].clone();

    let (model, effort) = (agy_model(), effort());
    let picks = json!({"harness": "agy", "model": model, "effort": effort});
    let app = app.restart_with(&[], |home| edit_preferences(home, |p| {
        p["conversations"][&conv] = picks.clone();
    })).await;
    let before = active(&preferences(&app));
    let second = run_task(&app, &task, &word()).await;
    let agy = runs(&app, "agy");
    assert_eq!(agy.len(), 1,
        "TASK-1: sent {first} (run in claude), then its conversation's picks set to {picks}, then sent {second}; expected it run once in agy; agy ran {agy:?}");
    let run = &agy[0];
    assert!(arg(run, "--model").as_deref() == Some(model) && arg(run, "--effort").as_deref() == Some(effort),
        "TASK-1: then sent {second}; expected agy run with its saved --model {model} --effort {effort}; it was run with {}", run["args"]);
    let input = run["input"].as_str().unwrap_or("");
    assert!(arg(run, "-r").is_none() && input.contains(&said),
        "TASK-1: then sent {second}, agy having no session for the conversation; expected agy started anew and handed the chat so far (holding {said:?}); it was run with {}, given {input:?}", run["args"]);
    assert!(eventually(async || preferences(&app)["conversations"][&conv] == picks).await,
        "TASK-1: after {second}, expected the conversation's picks in preferences.json to stay {picks}; they are {}", preferences(&app)["conversations"][&conv]);
    assert_eq!(active(&preferences(&app)), before, "TASK-1: after {second}, expected the chat's active harness, models and effort left as they were");
}
