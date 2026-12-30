//! Scheduled tasks (specs/tasks.md): each run starts a new conversation with the selected harness,
//! model and effort, and is linked from the task's view while staying out of the main Conversations list.
//! Runs are `POST /commands` with "task" from this machine; which harness ran is told by which fake CLI
//! logged the run, and its model and effort by `--model`/`--effort`. Needs a desktop session (or xvfb-run)
//! with its accessibility bus.

mod support;

use support::word;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, HERE, eventually};

const PREFERENCES: &str = ".local/share/saambha/preferences.json";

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
    let sent = format!("POST /commands {body}");
    let (status, reply) = app.device(HERE).post("/commands", Some(body)).await;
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
async fn each_run_of_a_task_starts_a_new_conversation() {
    let app = App::start("claude", &[], &[]).await;
    let task = format!("task-{}", word());
    let first = run_task(&app, &task, &format!("first {}", word())).await;
    let second = run_task(&app, &task, &format!("second {}", word())).await;

    let claude = runs(&app, "claude");
    assert_eq!(claude.len(), 2, "TASK-1: sent {first} then {second}; expected two claude runs; got {claude:?}");
    let s1 = arg(&claude[0], "--session-id");
    let s2 = arg(&claude[1], "--session-id");
    assert!(s1.is_some() && s2.is_some() && s1 != s2,
        "TASK-1: sent {first} then {second}; expected two distinct fresh --session-id values; got {s1:?} and {s2:?} (args: {:?}, {:?})",
        claude[0]["args"], claude[1]["args"]);
    assert!(arg(&claude[1], "--resume").is_none(),
        "TASK-1: sent {second}; expected a fresh session rather than --resume; got {}", claude[1]["args"]);
    let convs = conversations(&app);
    assert_eq!(convs.len(), 2,
        "TASK-1: sent {first} then {second}; expected 2 separate conversations recorded in preferences.json; got {convs:?}");
}

/// TASK-2
#[tokio::test]
async fn a_task_run_uses_the_selected_harness_its_model_and_the_effort_and_records_them() {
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
        "TASK-2: with {chosen}, sent {sent}; expected it run once in agy, not claude; agy ran {agy:?}, claude ran {:?}", runs(&app, "claude"));
    let (got_model, got_effort) = (arg(&agy[0], "--model"), arg(&agy[0], "--effort"));
    assert!(got_model.as_deref() == Some(model) && got_effort.as_deref() == Some(effort),
        "TASK-2: with {chosen}, sent {sent}; expected agy run with --model {model} --effort {effort}; it was run with {}", agy[0]["args"]);

    let prefs = preferences(&app);
    let recorded: Vec<&Value> = prefs["conversations"].as_object().map(|c| c.values().collect()).unwrap_or_default();
    let expected = json!({"harness": "agy", "model": model, "effort": effort});
    assert!(recorded.iter().any(|r| **r == expected),
        "TASK-2: with {chosen}, sent {sent}; expected its conversation's picks recorded in preferences.json as {expected}; its conversations are {}", prefs["conversations"]);
    assert_eq!(active(&prefs), before,
        "TASK-2: with {chosen}, sent {sent}; expected the chat's active harness, models and effort in preferences.json left as they were");

    // Switching the selected harness for a later run of the same task applies to the new run conversation.
    let app = app.restart_with(&[], |home| edit_preferences(home, |p| {
        p["harness"] = json!("claude");
        p["effort"] = json!("low");
    })).await;
    let before2 = active(&preferences(&app));
    let second = run_task(&app, &task, &format!("{} {}", word(), word())).await;
    let claude = runs(&app, "claude");
    assert_eq!(claude.len(), 1, "TASK-2: after switching selected harness to claude, sent {second}; expected claude run once; got {claude:?}");
    assert!(arg(&claude[0], "--model").as_deref() == Some(claude_model.as_str()) && arg(&claude[0], "--effort").as_deref() == Some("low"),
        "TASK-2: sent {second}; expected claude run with --model {claude_model} --effort low; got {}", claude[0]["args"]);
    assert_eq!(active(&preferences(&app)), before2, "TASK-2: expected active picks left unchanged");
}

/// TASK-2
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
    assert_eq!(agy.len(), 1, "TASK-2: with selected harness agy in preferences.json, sent {sent}; expected one agy run; got {agy:?}");
    let model = arg(&agy[0], "--model");
    assert!(model.as_deref() != Some(claude_model.as_str()) && !model.as_deref().unwrap_or("").starts_with("claude"),
        "TASK-2: with selected harness agy, no agy model chosen and claude's model {claude_model}, sent {sent}; expected agy run with an agy model, not a Claude one; it was run with --model {model:?}");
    let prefs = preferences(&app);
    let recorded = prefs["conversations"].as_object().and_then(|c| c.values().next().cloned()).unwrap_or(Value::Null);
    assert!(recorded["harness"] == "agy" && !recorded["model"].as_str().unwrap_or("claude").starts_with("claude"),
        "TASK-2: sent {sent} with agy selected; expected its picks recorded as agy with an agy model; recorded {recorded}");
}

/// TASK-3, TASK-4
#[tokio::test]
async fn task_view_links_each_run_and_clicking_one_opens_its_conversation() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let chat_session = format!("chat-{}", word());
    let chat_said = format!("regular {}", word());
    let history = vec![json!({"time": now - 60, "said": chat_said, "reply": "Regular reply.", "session": chat_session})];
    let app = App::start("claude", &[("OPEN_CONVERSATION", &chat_session)], &history).await;
    assert!(eventually(async || app.on_screen().await.contains(&"Regular reply.".to_string())).await,
        "test setup: expected chat panel showing Regular reply.; on screen: {:?}", app.on_screen().await);

    let task = format!("task-{}", word());
    let first_prompt = format!("alpha-{}", word());
    let second_prompt = format!("beta-{}", word());
    run_task(&app, &task, &first_prompt).await;
    run_task(&app, &task, &second_prompt).await;

    let claude_before = runs(&app, "claude");
    assert_eq!(claude_before.len(), 2);
    let first_session = arg(&claude_before[0], "--session-id").expect("first run session");

    // TASK-4: neither task run appears in the main Conversations list, and Tasks shows unread mark.
    assert!(eventually(async || app.descriptions().await.iter().any(|d| d == "Has unread tasks")).await,
        "TASK-4: expected unread indicator on Tasks rail button after task runs finished; descriptions: {:?}", app.descriptions().await);
    let shown_in_convs = app.on_screen().await;
    assert!(!shown_in_convs.iter().any(|s| s.contains(&first_prompt) || s.contains(&second_prompt)),
        "TASK-4: task runs leaked into Conversations list: {shown_in_convs:?}");

    // Open the Tasks section and pick the task.
    app.click("Tasks").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == &task || s == "Something new")).await,
        "TASK-4: expected task {task} with unread dot in Tasks list; on screen: {:?}", app.on_screen().await);
    app.pick(&task).await;

    // TASK-3: task view shows Run now button and both runs newest first with Finished state and previews.
    assert!(eventually(async || {
        let screen = app.on_screen().await;
        screen.iter().any(|s| s == "Run now")
            && screen.iter().any(|s| s.contains("Finished") && s.contains(&first_prompt))
            && screen.iter().any(|s| s.contains("Finished") && s.contains(&second_prompt))
    }).await, "TASK-3: expected task view with Run now and both linked runs; on screen: {:?}", app.on_screen().await);
    support::pages::hidden(&app, "TASK-3, TASK-4: one task with two runs").await;

    // Clicking the first run opens its full conversation (and not the second run).
    let first_button = app.on_screen().await.into_iter()
        .find(|s| s.contains("Finished") && s.contains(&first_prompt))
        .expect("first run button label");
    app.click(&first_button).await;

    assert!(eventually(async || {
        let screen = app.on_screen().await;
        screen.iter().any(|s| s.starts_with("You said: ") && s.contains(&first_prompt))
            && !screen.iter().any(|s| s.contains(&second_prompt))
    }).await, "TASK-3: clicking first run did not open only its conversation; on screen: {:?}", app.on_screen().await);

    // Sending a follow-up message in the opened run conversation resumes that run's session.
    let followup = format!("followup {}", word());
    app.type_in_chat(&followup).await;
    assert!(eventually(async || runs(&app, "claude").len() == 3).await,
        "TASK-3: follow-up message in run conversation never ran claude");
    let third = &runs(&app, "claude")[2];
    assert_eq!(arg(third, "--resume").as_deref(), Some(first_session.as_str()),
        "TASK-3: follow-up in first run should resume {first_session}; got {}", third["args"]);
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&followup))).await,
        "TASK-3: follow-up reply did not appear in the run conversation; on screen: {:?}", app.on_screen().await);
}

/// TASK-2, MODEL-1, MODEL-2, AGENT-5
#[tokio::test]
async fn task_role_moves_between_pairs_and_clears_to_chat_default() {
    let app = App::start("claude", &[], &[]).await;
    let role = "Default for scheduled tasks";
    let model = "gemini-4-hydrogen";
    app.click_dot().await;
    app.click("Settings").await;
    support::flip(&app, role, "on").await;
    app.click("agy").await;
    app.click(model).await;
    support::check_switch(&app, role, "off").await;
    let slider = support::desktop(app.pid(), &["slider", "2"]).await;
    assert_eq!(String::from_utf8_lossy(&slider.stdout).trim(), "0 2 2", "MODEL-2: setting high effort for {model}");
    support::flip(&app, role, "on").await;
    let app = app.restart(&[]).await;
    app.click_dot().await;
    app.click("Settings").await;
    app.click("claude").await;
    support::check_switch(&app, role, "off").await;
    let task = word();
    let before = active(&preferences(&app));
    let sent = run_task(&app, &task, &word()).await;
    let calls = runs(&app, "agy");
    assert!(calls.len() == 1 && arg(&calls[0], "--model").as_deref() == Some(model)
        && arg(&calls[0], "--effort").as_deref() == Some("high"),
        "TASK-2: designated agy {model} high, restarted, sent {sent}; expected that run, got {calls:?}");
    assert_eq!(before, active(&preferences(&app)), "TASK-2: {sent} must leave chat defaults unchanged");
    app.click("agy").await;
    app.click(model).await;
    support::flip(&app, role, "off").await;
    let sent = run_task(&app, &task, &word()).await;
    let fallback = runs(&app, "claude");
    assert_eq!(fallback.len(), 1, "TASK-2: cleared role and sent {sent}; expected Claude fallback; got {fallback:?}");
}
