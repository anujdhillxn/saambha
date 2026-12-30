//! Subtasks, from the outside (specs/subtasks.md SUBTASK-1 to SUBTASK-6; specs/chat.md CHAT-8, CHAT-16, CHAT-19).
//! A parent conversation is started with POST /commands from this machine; the conversation it runs in is
//! what the app hands the harness as SAAMBHA_CONVERSATION, which the fake CLIs log with each run (their
//! args, working directory and input), as `saambha commands run --async --parent <id>` run from it would pass on. Subtasks are started
//! with the `saambha` binary itself (SAAMBHA_CONVERSATION set to the parent) or POST /commands. Which harness
//! ran a subtask is told by which fake logged the run, its model and effort by `--model`/`--effort`. Agents
//! live in a fresh repo (SAAMBHA_AGENT_REPOS). Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use support::word;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::process::Output;
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, HERE, Node, STRANGER, desktop, eventually, named, nodes};

const BUTTON: &[&str] = &["button", "push button", "toggle button"];

const PREFERENCES: &str = ".local/share/saambha/preferences.json";

/// Held for the whole of each test, so one's clicks can't land on another's app.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// An agy model as the chat's picker offers it (from the fake `agy models`), picked at random, and the other.
fn agy_models() -> (&'static str, &'static str) {
    let all = ["gemini-4-hydrogen", "gemini-4-neon"];
    let i = RandomState::new().hash_one(1u8) as usize % 2;
    (all[i], all[(i + 1) % 2])
}

fn effort() -> &'static str {
    ["medium", "high"][RandomState::new().hash_one(2u8) as usize % 2]
}

/// A fresh git repo with one claude agent [name].
fn repo(name: &str) -> tempfile::TempDir {
    let repo = support::git::temp_repo();
    let dir = repo.path();
    for (file, text) in [
        ("src/main.rs".to_string(), "fn main() {}\n".to_string()),
        (format!(".saambha/agents/{name}/AGENT.md"),
            format!("---\nname: {name}\ndescription: {} {}\nharness: claude\nwrites: claude_calls.jsonl, src\nreads: src\n---\nWork on the task.\n", word(), word())),
    ] {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    support::git::first_commit(dir);
    repo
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

/// The selected harness, each harness's model and the effort: the chat's active picks.
fn active(prefs: &Value) -> Value {
    json!({"harness": prefs["harness"], "models": prefs["models"], "effort": prefs["effort"]})
}

/// A fake CLI's runs in the main workspace, oldest first.
fn runs(app: &App, harness: &str) -> Vec<Value> {
    let folder = if harness == "agy" { "agy" } else { "agent" };
    app.file(&format!("{folder}/{harness}_calls.jsonl")).lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn arg(call: &Value, flag: &str) -> Option<String> {
    let args = call["args"].as_array()?;
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1)?.as_str().map(String::from)
}

fn input(call: &Value) -> &str {
    call["input"].as_str().unwrap_or_default()
}

/// The first run of [harness] given [text], other than in conversation [not].
fn run_with(app: &App, harness: &str, text: &str, not: &str) -> Option<Value> {
    runs(app, harness).into_iter().find(|c| input(c).contains(text) && c["conversation"] != not)
}

/// Starts a parent conversation with a fresh command; its id (as its run was given it) and what was sent.
async fn parent(app: &App) -> (String, String) {
    let text = format!("parent {} {}", word(), word());
    let body = json!({"text": text, "speak": "none"});
    let sent = format!("POST /commands {body}");
    let (status, reply) = app.device(HERE).post("/commands", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "test setup: sent {sent}; expected 200, got {status} {reply}");
    let call = runs(app, app.harness).into_iter().rev().find(|c| input(c).contains(&text))
        .unwrap_or_else(|| panic!("test setup: sent {sent}; expected the fake {} run with it", app.harness));
    let conversation = call["conversation"].as_str().unwrap_or("").to_string();
    assert!(!conversation.is_empty(), "test setup: sent {sent}; expected its run given its conversation as SAAMBHA_CONVERSATION; the run was {call}");
    (conversation, text)
}

/// Runs `saambha commands run --async --parent <id> [args] <task>` from conversation [from] (none: outside a conversation).
fn subtask(app: &App, from: Option<&str>, args: &[&str], task: &str) -> (Output, String) {
    let mut all = vec!["commands", "run", "--async", "--parent", from.unwrap_or("")];
    all.extend_from_slice(args);
    all.push(task);
    let env: Vec<(&str, &str)> = from.map(|p| vec![("SAAMBHA_CONVERSATION", p)]).unwrap_or_default();
    let ran = format!("`saambha {}` ({})", all.iter().map(|a| if a.contains(' ') { format!("{a:?}") } else { a.to_string() }).collect::<Vec<_>>().join(" "),
        from.map(|p| format!("SAAMBHA_CONVERSATION={p}")).unwrap_or("SAAMBHA_CONVERSATION unset".into()));
    (app.cli(&all, &env, None), ran)
}

/// Runs a plain subtask [task] from [parent] that must start; the subtask's conversation id, from the run
/// of [harness] it started, and what was run.
async fn plain_subtask(app: &App, parent: &str, args: &[&str], task: &str, harness: &str) -> (String, String) {
    let (out, ran) = subtask(app, Some(parent), args, task);
    assert!(out.status.success(), "SUBTASK-1: ran {ran}; expected it to succeed; it exited {} with stdout {:?} stderr {:?}",
        out.status, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(eventually(async || run_with(app, harness, task, parent).is_some()).await,
        "SUBTASK-1, SUBTASK-2: ran {ran}; expected a {harness} run given the task in a conversation of its own; {harness} runs: {:?}; where it ran instead: {}", runs(app, harness), ran_instead(app, task, parent));
    let child = run_with(app, harness, task, parent).unwrap()["conversation"].as_str().unwrap_or("").to_string();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!child.is_empty() && stdout.contains(&child),
        "SUBTASK-1: ran {ran}; expected it to print its subtask's conversation id {child:?} (what its run was given as SAAMBHA_CONVERSATION); it printed {stdout:?}");
    (child, ran)
}

/// The runs given [task] outside [parent], of any harness in the main workspace, for failure messages.
fn ran_instead(app: &App, task: &str, parent: &str) -> String {
    ["claude", "agy"].iter().flat_map(|h| run_with(app, h, task, parent).map(|r| format!("{h} run with args {} in {}", r["args"], r["cwd"]))).collect::<Vec<_>>().join("; ")
}

/// Whether [parent] was woken with a run (of [harness]) whose input holds [text], after [after] runs of it.
fn woken(app: &App, harness: &str, parent: &str, text: &str, after: usize) -> bool {
    runs(app, harness).iter().skip(after).any(|c| c["conversation"] == parent && input(c).contains(text))
}

/// Shows the chat (clicking the dot only if it's hidden).
async fn show_chat(app: &App) {
    let shown = async || app.on_screen().await.iter().any(|s| s == "New conversation" || s == "Conversations");
    if !eventually(shown).await { app.click_dot().await; }
}

/// The accessibility tree: (role, name, description, has an action), in order.
async fn tree(app: &App) -> Vec<(String, String, String, bool)> {
    let out = desktop(app.pid(), &["tree"]).await;
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| {
        let c: Vec<&str> = l.split('\t').collect();
        let unquote = |s: &str| s.trim_matches(['\'', '"']).to_string();
        Some((c.first()?.to_string(), unquote(c.get(1)?), unquote(c.get(2)?), c.get(3)? != &"[]"))
    }).collect()
}

/// Whether [text] shows the count [n] as a number of its own followed by a word ("2 subtasks").
fn counts(text: &str, n: usize) -> bool {
    let n = n.to_string();
    text.match_indices(&format!("{n} ")).any(|(i, _)| {
        let before = text[..i].chars().last();
        let after = text[i + n.len() + 1..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == ':' || c == '.') && after.is_some_and(char::is_alphabetic)
    })
}

/// The name of the clickable entry (not a label) holding all of [parts], case-insensitively, and the
/// count [count] if given.
async fn entry(app: &App, parts: &[&str], count: Option<usize>) -> Option<String> {
    tree(app).await.into_iter().find(|(role, name, desc, action)| {
        let all = format!("{name} {desc}").to_lowercase();
        *action && role != "label" && parts.iter().all(|p| all.contains(&p.to_lowercase())) && count.is_none_or(|n| counts(&all, n))
    }).map(|t| t.1)
}

/// The list items holding something named [name]: each one's text.
async fn item_texts(app: &App, name: &str) -> Vec<String> {
    let out = desktop(app.pid(), &["item", name]).await;
    String::from_utf8_lossy(&out.stdout).split("--\n").filter(|b| !b.trim().is_empty()).map(String::from).collect()
}

/// How many list items hold something named [name].
async fn items(app: &App, name: &str) -> usize {
    item_texts(app, name).await.len()
}

/// Its history, one exchange's JSON per line.
fn exported(app: &App) -> String {
    app.history().iter().map(|e| format!("{e}\n")).collect()
}

/// SUBTASK-1
#[tokio::test]
async fn a_subtask_with_empty_parent_fails_and_starts_nothing() {
    let app = App::start("claude", &[], &[]).await;
    let task = format!("orphan {} {}", word(), word());
    let (out, ran) = subtask(&app, None, &[], &task);
    assert!(!out.status.success(), "SUBTASK-1: ran {ran}; expected it to reject the empty parent; it succeeded printing {:?}", String::from_utf8_lossy(&out.stdout));
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(run_with(&app, "claude", &task, "").is_none() && !exported(&app).contains(&task),
        "SUBTASK-1: ran {ran}, which failed; expected nothing started; claude runs: {:?}; history: {}", runs(&app, "claude"), exported(&app));
}

/// SUBTASK-1, SUBTASK-2
#[tokio::test]
async fn a_plain_subtask_runs_as_main_saambha_and_its_reply_wakes_the_parent() {
    let app = App::start("claude", &[], &[]).await;
    let (parent, _) = parent(&app).await;
    let before = runs(&app, "claude").len();
    let task = format!("plain {} {}", word(), word());
    let (child, ran) = plain_subtask(&app, &parent, &[], &task, "claude").await;
    assert_ne!(child, parent, "SUBTASK-1: ran {ran}; expected the subtask in a fresh conversation, not its parent's");

    let run = run_with(&app, "claude", &task, &parent).unwrap();
    let workspace = std::fs::canonicalize(app.work.path().join("agent")).unwrap();
    let cwd = std::fs::canonicalize(run["cwd"].as_str().unwrap_or("")).ok();
    assert_eq!(cwd.as_deref(), Some(workspace.as_path()),
        "SUBTASK-2: ran {ran}; expected it run as main Saambha, in its workspace {} (no agent sandbox or worktree); it ran in {}", workspace.display(), run["cwd"]);

    assert!(eventually(async || woken(&app, "claude", &parent, &task, before)).await,
        "SUBTASK-1: ran {ran}; its subtask {child} replied (\"You said: …{task}…\"); expected the reply delivered to parent {parent}, waking it with a run given it; claude runs since: {:?}",
        &runs(&app, "claude")[before..]);
}

/// SUBTASK-1, SUBTASK-5
#[tokio::test]
async fn a_subtask_returns_at_once_and_counts_as_running() {
    let app = App::start("claude", &[], &[]).await;
    let (parent, _) = parent(&app).await;
    app.write("agent/claude_mode", "hang\n");
    let task = format!("slow {} {}", word(), word());
    let started = Instant::now();
    let (child, ran) = plain_subtask(&app, &parent, &[], &task, "claude").await;
    let took = started.elapsed();
    assert!(took < Duration::from_secs(10), "SUBTASK-1: ran {ran} with its run never answering; expected it to return at once; it took {took:?}");
    let status = async || app.descriptions().await.into_iter().find(|d| d == "Ready" || d.ends_with(" running"));
    assert!(eventually(async || status().await.is_some_and(|d| d.ends_with(" · 1 running"))).await,
        "SUBTASK-5: ran {ran}, its subtask {child} still running; expected it counted in Saambha's running status (the dot's status ending \" · 1 running\"); it is {:?}", status().await);
}

/// CHAT-19
#[tokio::test]
async fn a_parents_toggle_shows_unhovered_while_a_nested_subtask_runs() {
    let app = App::start("claude", &[], &[]).await;
    let (parent, parent_text) = parent(&app).await;
    app.write("agent/claude_mode", "hang\n");
    let task = format!("slow {} {}", word(), word());
    let (_, ran) = plain_subtask(&app, &parent, &[], &task, "claude").await;
    show_chat(&app).await;
    if !app.on_screen().await.iter().any(|s| s == "New conversation") { app.click("Conversations").await; }
    app.pointer_away().await;
    let did = format!("from conversation {parent} ({parent_text:?}) ran {ran}, its run never answering; the accordion collapsed, the pointer off the window");
    assert!(eventually(async || entry(&app, &[&parent_text], Some(1)).await.is_some()).await,
        "CHAT-19: {did}; expected the parent's toggle (counting 1 nested subtask, with a running indicator) shown while it runs; on screen: {:?}", app.on_screen().await);
}

/// SUBTASK-2, CHAT-16
#[tokio::test]
async fn a_plain_subtask_runs_with_its_parents_picks_and_keeps_its_own() {
    let app = App::start("claude", &[], &[]).await;
    let (parent, _) = parent(&app).await;
    let (model, _) = agy_models();
    let effort = effort();
    let picks = json!({"harness": "agy", "model": model, "effort": effort});
    let app = app.restart_with(&[], |home| edit_preferences(home, |p| { p["conversations"][&parent] = picks.clone(); })).await;
    let before = preferences(&app);
    let task = format!("inherit {} {}", word(), word());
    let (child, ran) = plain_subtask(&app, &parent, &[], &task, "agy").await;
    let when = format!("parent {parent} picked {picks} in preferences.json (the defaults claude), ran {ran}");
    let run = run_with(&app, "agy", &task, &parent).unwrap();
    assert!(arg(&run, "--model").as_deref() == Some(model) && arg(&run, "--effort").as_deref() == Some(effort),
        "SUBTASK-2: {when}; expected the subtask run on agy with --model {model} --effort {effort}; it was run with {}", run["args"]);
    assert!(eventually(async || preferences(&app)["conversations"][&child] == picks).await,
        "SUBTASK-2: {when}; expected its picks saved to its own entry {child} in preferences.json as {picks}; it has {}", preferences(&app)["conversations"][&child]);
    let after = preferences(&app);
    assert!(after["conversations"][&parent] == before["conversations"][&parent] && active(&after) == active(&before),
        "SUBTASK-2: {when}; expected the parent's picks and the chat's active picks left as they were; before: {before}; after: {after}");
}

/// SUBTASK-2
#[tokio::test]
async fn a_plain_subtasks_flags_override_its_parents_picks() {
    let app = App::start("claude", &[], &[]).await;
    let (parent, _) = parent(&app).await;
    let before = preferences(&app);
    let (model, _) = agy_models();
    let task = format!("override {} {}", word(), word());
    let (child, ran) = plain_subtask(&app, &parent, &["--harness", "agy", "--model", model], &task, "agy").await;
    let when = format!("parent {parent} on claude, ran {ran}");
    let run = run_with(&app, "agy", &task, &parent).unwrap();
    assert_eq!(arg(&run, "--model").as_deref(), Some(model), "SUBTASK-2: {when}; expected the subtask run on agy with --model {model}; it was run with {}", run["args"]);
    assert!(run_with(&app, "claude", &task, &parent).is_none(), "SUBTASK-2: {when}; expected it not run on claude, the parent's harness; it was: {:?}", run_with(&app, "claude", &task, &parent));
    assert!(eventually(async || { let e = &preferences(&app)["conversations"][&child]; e["harness"] == "agy" && e["model"] == model }).await,
        "SUBTASK-2: {when}; expected its picks saved to its own entry {child} in preferences.json as agy, {model}; it has {}", preferences(&app)["conversations"][&child]);

    let effort = ["low", "high"][RandomState::new().hash_one(3u8) as usize % 2];
    let task = format!("effort {} {}", word(), word());
    let (child, ran) = plain_subtask(&app, &parent, &["--effort", effort], &task, "claude").await;
    let when = format!("parent {parent} on claude with the default effort, ran {ran}");
    let run = run_with(&app, "claude", &task, &parent).unwrap();
    assert_eq!(arg(&run, "--effort").as_deref(), Some(effort), "SUBTASK-2: {when}; expected the subtask run with --effort {effort}; it was run with {}", run["args"]);
    assert!(eventually(async || preferences(&app)["conversations"][&child]["effort"] == effort).await,
        "SUBTASK-2: {when}; expected effort {effort} saved to its own entry {child} in preferences.json; it has {}", preferences(&app)["conversations"][&child]);

    let after = preferences(&app);
    assert!(after["conversations"][&parent] == before["conversations"][&parent] && active(&after) == active(&before),
        "SUBTASK-2: {when}; expected the parent's picks and the chat's active picks left as they were; before: {before}; after: {after}");
}

/// SUBTASK-2
#[tokio::test]
async fn a_harness_given_without_a_model_runs_that_harnesses_default_model() {
    let app = App::start("claude", &[], &[]).await;
    let (agy_model, _) = agy_models();
    let claude_model = format!("claude-{}", word());
    let app = app.restart_with(&[], |home| edit_preferences(home, |p| { p["models"] = json!({"claude": claude_model, "agy": agy_model}); })).await;
    let (parent, _) = parent(&app).await;
    let task = format!("harness {} {}", word(), word());
    let (_, ran) = plain_subtask(&app, &parent, &["--harness", "agy"], &task, "agy").await;
    let run = run_with(&app, "agy", &task, &parent).unwrap();
    assert_eq!(arg(&run, "--model").as_deref(), Some(agy_model),
        "SUBTASK-2: with preferences.json keeping model {claude_model} for claude and {agy_model} for agy, parent {parent} on claude, ran {ran}; expected agy's default model {agy_model}, not a model from claude; it was run with {}", run["args"]);
}

/// SUBTASK-3, SUBTASK-6
#[tokio::test]
async fn an_agent_combined_with_harness_model_or_effort_is_rejected() {
    let name = format!("ag{}", word());
    let repo = repo(&name);
    let repos = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;
    let (parent, _) = parent(&app).await;
    let (model, _) = agy_models();
    for (flag, value) in [("harness", "agy"), ("model", model), ("effort", effort())] {
        let task = format!("mixed {} {}", word(), word());
        let (out, ran) = subtask(&app, Some(&parent), &["--agent", &name, &format!("--{flag}"), value], &task);
        assert!(!out.status.success(), "SUBTASK-3: ran {ran}; expected it rejected (non-zero exit); it succeeded printing {:?}", String::from_utf8_lossy(&out.stdout));
        let body = json!({"agent": name, "text": task, "async": true, "parent": parent, flag: value});
        let (status, reply) = app.device(HERE).post("/commands", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "SUBTASK-3, SUBTASK-6: sent POST /commands {body}; expected 400, got {status} {reply}");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!exported(&app).contains(&task),
            "SUBTASK-3: ran {ran} and sent POST /commands {body}, both rejected; expected nothing started; the history holds it: {}", exported(&app));
    }
}

/// SUBTASK-6
#[tokio::test]
async fn subtask_requests_are_validated_and_only_accepted_from_this_machine() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let name = format!("ag{}", word());
    let repo = repo(&name);
    let repos = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;
    let (parent, _) = parent(&app).await;
    let local = app.device(HERE);
    let text = || format!("check {} {}", word(), word());
    let (model, _) = agy_models();

    for (path, body) in [("/commands", json!({"text": text(), "async": true, "parent": parent})), ("/commands", json!({"async": true, "parent": parent, "conversation": parent, "text": text()}))] {
        let (status, reply) = app.device(STRANGER).post(path, Some(body.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "SUBTASK-6: sent POST {path} {body} from a remote device; expected 403, got {status} {reply}");
    }

    let bad = |status: StatusCode| status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY;
    for body in [json!({"async": true, "parent": parent}), json!({"text": "", "async": true, "parent": parent}), json!({"text": text(), "async": true, "parent": ""})] {
        let (status, reply) = local.post("/commands", Some(body.clone())).await;
        assert!(bad(status), "SUBTASK-6: sent POST /commands {body} from this machine; expected 400 or 422 (text and parent required, non-empty), got {status} {reply}");
    }
    for (why, body) in [
        ("missing async", json!({"text": text(), "parent": parent})),
        ("no history", json!({"text": text(), "parent": parent, "async": true, "history": false})),
        ("raw", json!({"text": text(), "parent": parent, "async": true, "raw": true})),
        ("scheduled task", json!({"text": text(), "parent": parent, "async": true, "task": word()})),
        ("an unknown agent", json!({"text": text(), "async": true, "parent": parent, "agent": format!("nobody{}", word())})),
        ("an invalid harness", json!({"text": text(), "async": true, "parent": parent, "harness": format!("harness{}", word())})),
        ("an invalid effort", json!({"text": text(), "async": true, "parent": parent, "effort": format!("effort{}", word())})),
        ("a model agy doesn't offer", json!({"text": text(), "async": true, "parent": parent, "harness": "agy", "model": format!("model-{}", word())})),
    ] {
        let (status, reply) = local.post("/commands", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "SUBTASK-6: sent POST /commands {body} ({why}) from this machine; expected 400, got {status} {reply}");
    }

    for body in [json!({"text": text(), "async": true, "parent": parent}), json!({"text": text(), "async": true, "parent": parent, "harness": "agy", "model": model}), json!({"text": text(), "async": true, "parent": parent, "agent": name})] {
        let (status, reply) = local.post("/commands", Some(body.clone())).await;
        assert!(status == StatusCode::ACCEPTED && reply["conversation"].as_str().is_some_and(|c| !c.is_empty()) && reply["id"].as_str().is_some_and(|id| !id.is_empty()),
            "SUBTASK-6: sent POST /commands {body} from this machine; expected 202 with run id and {{\"conversation\": \"<id>\"}}, got {status} {reply}");
        if body["agent"].is_null() {
            let child = reply["conversation"].as_str().unwrap().to_string();
            let wrong = json!({"async":true,"parent":word(),"conversation":child,"text":text()});
            let (code,got) = local.post("/commands",Some(wrong.clone())).await;
            assert_eq!(code,StatusCode::BAD_REQUEST,"SUBTASK-6: POST /commands {wrong}; expected 400 for wrong parent (actual {parent}), got {code} {got}");
            let continued = json!({"async": true, "parent": parent, "conversation": child, "text": text()});
            let (status, reply) = local.post("/commands", Some(continued.clone())).await;
            assert!(status == StatusCode::ACCEPTED && reply["conversation"] == child && reply["id"].is_string(), "SUBTASK-6: started subtask {child} with POST /commands {body}, then sent POST /commands {continued}; expected it accepted, got {status} {reply}");
            let empty = json!({"async": true, "parent": parent, "conversation": child, "text": ""});
            let (status, reply) = local.post("/commands", Some(empty.clone())).await;
            assert!(bad(status), "SUBTASK-6: sent POST /commands {empty} (subtask {child}); expected 400 or 422 (text non-empty), got {status} {reply}");
        }
    }
    for (why, body) in [
        ("an unknown conversation", json!({"async": true, "parent": parent, "conversation": format!("c-{}", word()), "text": text()})),
        ("a conversation that is no subtask", json!({"async": true, "parent": parent, "conversation": parent, "text": text()})),
    ] {
        let (status, reply) = local.post("/commands", Some(body.clone())).await;
        assert!(bad(status), "SUBTASK-6: sent POST /commands {body} ({why}) from this machine; expected 400 or 422, got {status} {reply}");
    }
}

/// SUBTASK-4
#[tokio::test]
async fn continuing_a_plain_or_agent_subtask_delivers_its_reply_to_the_parent() {
    let name = format!("ag{}", word());
    let repo = repo(&name);
    let repos = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;
    let (parent, _) = parent(&app).await;

    let task = format!("first {} {}", word(), word());
    let (plain, ran) = plain_subtask(&app, &parent, &[], &task, "claude").await;
    assert!(eventually(async || woken(&app, "claude", &parent, &task, 0)).await, "SUBTASK-1: ran {ran}; expected parent {parent} woken with its reply");

    let agent_task = format!("agent {} {}", word(), word());
    let (out, ran_agent) = subtask(&app, Some(&parent), &["--json", "--agent", &name], &agent_task);
    assert!(out.status.success(), "SUBTASK-3: ran {ran_agent}; expected it to succeed; it exited {} with stderr {:?}", out.status, String::from_utf8_lossy(&out.stderr));
    let agent = cli_child(&out, &ran_agent);
    let branch = format!("agents/{name}/{}", &agent[..8.min(agent.len())]);
    let handed = async || support::git::has_branch(repo.path(), &branch);
    assert!(eventually(handed).await, "SUBTASK-3: ran {ran_agent} (it printed {agent:?}); expected the agent to reply and hand back on {branch}; it has not; runs in main Saambha's workspace given the task instead: {:?}", ran_instead(&app, &agent_task, &parent));

    for (kind, child, started) in [("plain", &plain, &ran), ("agent", &agent, &ran_agent)] {
        let before = runs(&app, "claude").len();
        let follow = format!("follow {} {}", word(), word());
        let out = app.cli(&["commands", "run", "--async", "--parent", &parent, "--conversation", child, &follow], &[("SAAMBHA_CONVERSATION", &parent)], None);
        let did = format!("ran {started}, then `saambha commands run --async --parent {parent} --conversation {child} {follow:?}` from {parent}");
        assert!(out.status.success(), "SUBTASK-4: {did}; expected it accepted for a {kind} subtask; it exited {} with stderr {:?}", out.status, String::from_utf8_lossy(&out.stderr));
        assert!(eventually(async || woken(&app, "claude", &parent, &follow, before)).await,
            "SUBTASK-4: {did}; expected the {kind} subtask's reply (\"You said: …{follow}…\") delivered to parent {parent}, waking it; claude runs since: {:?}", &runs(&app, "claude")[before.min(runs(&app, "claude").len())..]);
    }
}

/// SUBTASK-5, CHAT-19, CHAT-8
#[tokio::test]
async fn plain_subtasks_nest_under_their_parent_and_open_with_a_switcher_and_their_steps() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let name = format!("ag{}", word());
    let repo = repo(&name);
    let repos = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;
    let (parent, parent_text) = parent(&app).await;
    let (model, _) = agy_models();
    let (on_agy, on_claude, by_agent) = (format!("agyside {} {}", word(), word()), format!("claudeside {} {}", word(), word()), format!("agentside {} {}", word(), word()));
    let (agy_child, _) = plain_subtask(&app, &parent, &["--harness", "agy", "--model", model], &on_agy, "agy").await;
    plain_subtask(&app, &parent, &[], &on_claude, "claude").await;
    let (out, ran) = subtask(&app, Some(&parent), &["--json", "--agent", &name], &by_agent);
    assert!(out.status.success(), "test setup: ran {ran}; it failed: {:?}", String::from_utf8_lossy(&out.stderr));
    let did = format!("from conversation {parent} ({parent_text:?}) started plain subtasks {on_agy:?} (agy, {model}) and {on_claude:?} (claude), and agent {name}'s subtask {by_agent:?}");
    let finished = async || [&on_agy, &on_claude].iter().all(|t| woken(&app, "claude", &parent, t, 0));
    assert!(eventually(finished).await, "test setup: {did}; expected the plain subtasks to finish and wake the parent");

    show_chat(&app).await;
    if !app.on_screen().await.iter().any(|s| s == "New conversation") { app.click("Conversations").await; }
    // All three finished, collapsed: the toggle shows only while the parent's row is hovered.
    assert!(eventually(async || items(&app, &parent_text).await > 0).await,
        "CHAT-19: {did}; expected the parent {parent_text:?} in Conversations; on screen: {:?}", app.on_screen().await);
    app.pointer_away().await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(entry(&app, &[&parent_text], Some(3)).await.is_none(),
        "CHAT-19: {did}, all finished, the accordion collapsed, the pointer off the window; expected the parent's toggle hidden; on screen: {:?}", app.on_screen().await);
    let hovered = async || { app.hover(&parent_text, "0").await; entry(&app, &[&parent_text], Some(3)).await.is_some() };
    assert!(eventually(hovered).await,
        "CHAT-19: {did}, then hovered the parent's row; expected a toggle counting its 3 nested subtasks; the row shows {:?}", app.hover(&parent_text, "0").await);
    let row = app.hover(&parent_text, "0").await.unwrap_or_default();
    assert!(row.iter().any(|s| s == "Conversation menu"), "CHAT-8: {did}, then hovered the top-level parent's row; expected its Conversation menu button; the row shows {row:?}");
    // CHAT-8: the menu button sits directly right of the toggle, nothing between them, at the toggle's height.
    // Its place on the row's second line is checked on a row without subtasks (pins.rs).
    let toggle = entry(&app, &[&parent_text], Some(3)).await.unwrap();
    let tree = nodes(&app).await;
    let (Some(t), Some(m)) = (named(&tree, &toggle, &[]).filter(|n| n.role != "label"), named(&tree, "Conversation menu", BUTTON)) else {
        panic!("CHAT-8: {did}, then hovered the parent's row; expected both its subtask toggle {toggle:?} and its Conversation menu button on screen with extents; the tree has {tree:?}");
    };
    let about = format!("CHAT-8: {did}, then hovered the parent's row; its subtask toggle {toggle:?} is at {:?} and its Conversation menu button at {:?} (x, y, width, height)", t.at, m.at);
    // ROUNDING: extents are whole pixels of a scaled layout, so an edge may land 1 px off where it's meant to be.
    const ROUNDING: i64 = 1;
    assert!(m.at[0] >= t.right() - ROUNDING, "{about}; expected the menu button right of the toggle, not overlapping it");
    let between: Vec<&Node> = tree.iter().filter(|n| !n.holds(t) && !n.holds(m) && !t.holds(n) && !m.holds(n)
        && n.shown() && n.at[0] < m.at[0] && n.right() > t.right() && n.level_with(t)).collect();
    assert!(between.is_empty(), "{about}; expected nothing between the toggle and the menu button; between them: {between:?}");
    assert!((m.at[3] - t.at[3]).abs() <= ROUNDING, "{about}; expected the menu button the same height as the toggle");
    assert!((m.at[1] - t.at[1]).abs() <= ROUNDING, "{about}; expected the menu button level with the toggle, its top matching the toggle's");
    for t in [&on_agy, &on_claude, &by_agent] {
        assert_eq!(items(&app, t).await, 0, "CHAT-19: {did}; expected nested subtask {t:?} collapsed by default, not listed; on screen: {:?}", app.on_screen().await);
    }
    let toggle = entry(&app, &[&parent_text], Some(3)).await.unwrap();
    let _ = desktop(app.pid(), &["press", &toggle]).await;
    app.pointer_away().await;
    let shown = async || items(&app, &on_agy).await > 0 && items(&app, &on_claude).await > 0
        && item_texts(&app, &by_agent).await.iter().any(|t| t.contains(&name));
    assert!(eventually(shown).await,
        "CHAT-19: {did}, then pressed the toggle {toggle:?}; expected each nested subtask with its title (and, for the agent's, the agent's name {name:?}); on screen: {:?}", app.on_screen().await);
    assert!(entry(&app, &[&parent_text], Some(3)).await.is_some(),
        "CHAT-19: {did}, expanded the parent's accordion, the pointer off the window; expected its toggle still shown while expanded; on screen: {:?}", app.on_screen().await);
    for t in [&on_agy, &on_claude, &by_agent] {
        let row = app.hover(t, "0").await.unwrap_or_default();
        assert!(!row.iter().any(|s| s == "Conversation menu"), "CHAT-19, CHAT-8: {did}, expanded the parent, hovered nested subtask {t:?}'s row; expected no menu button on it; the row shows {row:?}");
    }
    app.pointer_away().await;

    // A plain subtask on claude keeps its steps with its reply.
    app.pick(&on_claude).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains("You said: ") && s.contains(&on_claude))).await,
        "CHAT-19: {did}, expanded the parent and picked {on_claude:?}; expected that subtask conversation open with its reply; on screen: {:?}", app.on_screen().await);
    let _ = desktop(app.pid(), &["click-prefix", "1 step"]).await; // unfold the reply's steps, if folded
    let _ = desktop(app.pid(), &["press", "1 step"]).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains("spotify"))).await,
        "SUBTASK-5: opened plain subtask {on_claude:?}, whose run used the Skill tool on \"spotify\" before replying, and unfolded its steps; expected the step (naming spotify) kept with its reply; on screen: {:?}", app.on_screen().await);

    // A plain subtask on agy shows its own picks with the switcher, and takes follow-ups.
    app.pick(&on_agy).await;
    let label = format!("agy · {model} ▾");
    assert!(eventually(async || app.on_screen().await.contains(&label)).await,
        "SUBTASK-5: {did}, then opened {on_agy:?}; expected the footer to show its picks with the switcher, {label:?}; on screen: {:?}", app.on_screen().await);
    let follow = format!("typed {} {}", word(), word());
    app.type_in_chat(&follow).await;
    assert!(eventually(async || runs(&app, "agy").iter().any(|c| c["conversation"] == agy_child.as_str() && input(c).contains(&follow))).await,
        "SUBTASK-5: opened plain subtask {agy_child} (agy) and typed {follow:?}; expected it run on agy in that conversation; agy runs: {:?}", runs(&app, "agy"));
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains("You said: ") && s.contains(&follow))).await,
        "SUBTASK-5: typed {follow:?} in plain subtask {agy_child}; expected its reply on screen before switching conversations; on screen: {:?}", app.on_screen().await);

    // An agent subtask shows no switcher.
    app.pick(&by_agent).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains("You said: ") && s.contains(&by_agent))).await,
        "CHAT-19: picked nested agent subtask {by_agent:?}; expected it open with its reply; on screen: {:?}", app.on_screen().await);
    assert!(eventually(async || !app.on_screen().await.iter().any(|s| s.contains(" · ") && s.ends_with('▾'))).await,
        "SUBTASK-5: opened agent {name}'s subtask {by_agent:?}; expected the footer's harness and model shown with no switcher; on screen: {:?}", app.on_screen().await);
    let child = cli_child(&out, &ran);
    let follow = format!("direct {}", word());
    app.type_in_chat(&follow).await;
    let branch = format!("agents/{name}/{}", &child[..8]);
    assert!(eventually(async || support::git::git_ok(repo.path(), &["show", &format!("{branch}:claude_calls.jsonl")]).contains(&follow)).await,
        "AGENT-15: typed {follow:?} in child {child}; expected the agent run on {branch}, not main runs {:?}", runs(&app, "claude"));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!runs(&app, "claude").iter().any(|c| input(c).contains(&follow)),
        "AGENT-15: direct chat {follow:?} in {child} should not wake {parent}; main runs {:?}", runs(&app, "claude"));
}

fn cli_child(out: &Output, ran: &str) -> String {
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    v["conversation"].as_str().filter(|s| s.len() >= 8).unwrap_or_else(|| panic!("CMD-9: {ran}; expected conversation ID, got {out:?}")).into()
}

/// The list item (a sidebar row) holding a node whose name holds [text], with its extents.
async fn row(app: &App, text: &str) -> Option<Node> {
    let tree = nodes(app).await;
    // The title shows in the open conversation's header too: look at every node holding it.
    tree.iter().filter(|n| n.role != "list item" && n.name.contains(text))
        .find_map(|inner| tree.iter().filter(|n| n.role == "list item" && n.holds(inner)).min_by_key(|n| n.at[3]))
        .cloned()
}

/// CHAT-8, CHAT-19, CHAT-35
#[tokio::test]
async fn row_height_and_search_with_and_without_subtasks() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let app = App::start("claude", &[("CONVERSATION_TTL", "0")], &[]).await;
    // Each command a conversation of its own (CHAT-1: a spoken command starts one once the last has gone
    // unused SAAMBHA_CONVERSATION_TTL seconds), so each parent is a row of its own.
    let (plain, plain_text) = parent(&app).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let (with, with_text) = parent(&app).await;
    assert_ne!(plain, with, "test setup: sent {plain_text:?}, then, SAAMBHA_CONVERSATION_TTL=0, sent {with_text:?}; expected them run in two conversations");
    let task = format!("nested {} {}", word(), word());
    plain_subtask(&app, &with, &[], &task, "claude").await;
    assert!(eventually(async || woken(&app, "claude", &with, &task, 0)).await,
        "test setup: from conversation {with} ({with_text:?}) started subtask {task:?}; expected it to finish and wake the parent");
    show_chat(&app).await;
    if !app.on_screen().await.iter().any(|s| s == "New conversation") { app.click("Conversations").await; }
    for (id, text, kind) in [(&plain, &plain_text, "without subtasks"), (&with, &with_text, "with 1 finished subtask")] {
        let did = format!("conversation {id} ({text:?}, {kind}) in Conversations");
        assert!(eventually(async || row(&app, text).await.is_some()).await,
            "CHAT-8: {did}; expected its row listed as a list item; on screen: {:?}", app.on_screen().await);
        app.pointer_away().await;
        let unhovered = async || !String::from_utf8_lossy(&desktop(app.pid(), &["rowbuttons"]).await.stdout).lines().any(|l| l == text.as_str());
        assert!(app.until(&format!("CHAT-8: {did}"), unhovered).await, "CHAT-8: {did}, the pointer off the window; expected its menu button hidden");
        let away = row(&app, text).await.unwrap();
        let shown = app.hover(text, "0").await.unwrap_or_default();
        let hovered = row(&app, text).await;
        assert!(shown.iter().any(|s| s == "Conversation menu"),
            "CHAT-8: {did}, hovered its row; expected its Conversation menu button shown (to compare the row's height with it); the row shows {shown:?}");
        if kind.starts_with("with ") {
            assert!(entry(&app, &[text], Some(1)).await.is_some(),
                "CHAT-19: {did}, hovered its row; expected its subtask toggle (counting 1 nested subtask) shown; the row shows {shown:?}");
        }
        let Some(hovered) = hovered else { panic!("CHAT-8: {did}, hovered its row; expected the row still listed; on screen: {:?}", app.on_screen().await) };
        app.pointer_away().await;
        assert_eq!(hovered.at[3], away.at[3],
            "CHAT-8: {did}; expected the row's height exactly the same with the pointer away (row at {:?}) and hovered, showing its menu button{} (row at {:?}) (x, y, width, height)",
            away.at, if kind.starts_with("with ") { " and subtask toggle" } else { "" }, hovered.at);
    }
    search_titles_including_collapsed_children(&app, &with_text, &plain_text, &task).await;
}

#[path="support/search.rs"]
mod search;

/// CHAT-35
async fn search_titles_including_collapsed_children(app: &App, parent: &str, plain: &str, child: &str) {
    use search::{action, rows};
    rows(app,"before search",&[parent,plain],&[]).await;
    let fields=async ||nodes(app).await.iter().filter(|n|matches!(n.role.as_str(),"text"|"entry")).count();
    let baseline=fields().await;
    for close in [["key","Escape"],["click","Search"]] {
        action(app,&["click","Search"]).await;
        assert!(eventually(async ||fields().await>baseline).await,
            "CHAT-35: Search expected additional text field; saw {:?}",nodes(app).await);
        rows(app,"opened blank search",&[parent,plain],&[]).await;
        for (query,yes,no) in [
            (plain[8..13].to_uppercase(),vec![plain],vec![parent]),
            (child[8..13].to_uppercase(),vec![parent],vec![plain]),
            (format!("{}{}",word(),word()),vec![],vec![parent,plain]),
        ] {
            action(app,&["search-text",&query]).await;
            rows(app,&format!("focused search {query}, child {child} of {parent}"),&yes,&no).await;
        }
        action(app,&close).await;
        rows(app,&format!("after {close:?}"),&[parent,plain],&[]).await;
        assert!(eventually(async ||fields().await==baseline).await,
            "CHAT-35: {close:?} expected search hidden; saw {:?}",nodes(app).await);
    }
}

/// CHAT-19
#[tokio::test]
async fn conversation_subtasks_double() {
    let _turn = ONE_AT_A_TIME.lock().await;
    for count in [10, 35] {
        let app = App::start("claude", &[], &[]).await;
        let (parent, title) = parent(&app).await;
        let mut names = vec![];
        for _ in 0..count {
            let text = format!("plain {}", word());
            let (_, ran) = plain_subtask(&app, &parent, &[], &text, "claude").await;
            assert!(eventually(async || woken(&app, "claude", &parent, &text, 0)).await,
                "CHAT-19: {ran}; expected wakeup; calls: {:?}", runs(&app, "claude"));
            names.push(text);
        }
        show_chat(&app).await;
        if !app.on_screen().await.iter().any(|s| s == "New conversation") { app.click("Conversations").await; }
        let hovered = async || { app.hover(&title, "0").await; entry(&app, &[&title], Some(count)).await.is_some() };
        assert!(eventually(hovered).await, "CHAT-19: started {names:?} under {title}, hovered; expected toggle counting {count}, got {:?}", app.on_screen().await);
        let toggle = entry(&app, &[&title], Some(count)).await.unwrap();
        let _ = desktop(app.pid(), &["press", &toggle]).await;
        names.reverse();
        support::pages::check(&app, "CHAT-19", &names).await;
    }
}

/// API-16, CMD-1, CMD-3, CMD-5, CMD-8, CMD-9, CHAT-12, CHAT-16, AGENT-15
#[tokio::test]
async fn standalone_agent_is_top_level_and_resumes_its_branch() {
    let name = format!("ag{}", word());
    let repo = repo(&name);
    let repos = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;
    let (active_id, _) = parent(&app).await;
    let here = app.device(HERE);
    let (code, agents) = here.get("/agents").await;
    let agent = agents.as_array().into_iter().flatten().find(|a| a["name"] == name)
        .unwrap_or_else(|| panic!("API-16: GET /agents expected {name}, got {code} {agents}"));
    for key in ["description","repo","harness","model","network","limits","time_secs","tools","credentials","writes","reads"] {
        assert!(code == StatusCode::OK && agent.get(key).is_some(),
            "API-16: GET /agents expected 200 with {key} for {name}, got {code} {agents}");
    }
    let out = app.cli(&["agents","--json"], &[], None);
    assert!(out.status.success() && serde_json::from_slice::<Value>(&out.stdout).ok().as_ref() == Some(&agents),
        "CMD-9: agents --json expected {agents}, got {out:?}");
    let prompt = format!("review {} {}", word(), word());
    let body = json!({"agent":name,"text":format!("  {prompt}  "),"ui":false,"speak":"none"});
    let (status, first) = here.post("/commands", Some(body.clone())).await;
    let id = first["conversation"].as_str().unwrap_or_default();
    assert!(status == StatusCode::OK && !id.is_empty() && id != active_id, "CMD-8: POST /commands {body}; expected fresh agent conversation, got {status} {first}");
    let branch = first["branch"].as_str().unwrap_or_default();
    let check = |reply: &Value, text: &str| {
        assert!(reply["input"] == text && reply["text"].as_str().is_some_and(|s| s.contains(text))
            && reply["conversation"] == id && branch.starts_with(&format!("agents/{name}/")) && reply["branch"] == branch
            && reply["files"].as_array().is_some_and(|a| a.contains(&json!("claude_calls.jsonl")))
            && reply.as_object().is_some_and(|o| o.len() == 5),
            "CMD-8: sent {text:?} to {name} in {id}; expected trimmed input, echo and call log on branch {branch}; got {reply}");
    };
    check(&first,&prompt);
    let follow = format!("follow {}",word());
    let out = app.cli(&["commands","run","--conversation",id,"--json","--async","--ui=false",&follow],&[],None);
    assert!(out.status.success() && cli_child(&out,"commands run --conversation") == id,
        "CMD-9: async continuation {id} {follow:?}; expected same conversation, got {out:?}");
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    let path = format!("/commands/{}",started["id"].as_str().unwrap_or_default());
    assert!(eventually(async || here.get(&path).await.1["status"] == "done").await,
        "CMD-3: continued {id} with {follow}; expected done, GET {path} got {:?}",here.get(&path).await);
    check(&here.get(&path).await.1["result"],&follow);
    let log = support::git::git_ok(repo.path(),&["show",&format!("{branch}:claude_calls.jsonl")]);
    assert!(log.contains(&prompt) && log.contains(&follow),"CMD-8: expected both {prompt:?} and {follow:?} in {branch}, got {log}");
    let private = format!("private {}",word());
    let body = json!({"agent":name,"text":private,"history":false,"ui":false,"speak":"none"});
    let (status,got) = here.post("/commands",Some(body.clone())).await;
    assert!(status == StatusCode::OK && got["conversation"].is_string() && got["conversation"] != id && got["branch"].is_string()
        && got["branch"] != branch && !exported(&app).contains(&private),
        "CMD-8: POST /commands {body}; expected fresh branch but no history, got {status} {got}, history {}",exported(&app));
    let (still_active,_) = parent(&app).await;
    assert_eq!(still_active,active_id,"CHAT-16: after targeting {id} next ordinary turn must stay in {active_id}");
    show_chat(&app).await;
    if !app.on_screen().await.iter().any(|s| s == "New conversation") { app.click("Conversations").await; }
    assert!(eventually(async || item_texts(&app,&prompt).await.iter().any(|s| s.contains(&name))).await && items(&app,&private).await == 0,
        "CHAT-12 AGENT-15: expected standalone {prompt:?} with badge {name} but not {private:?} in Conversations; got {:?}",app.on_screen().await);

    let mixed = json!({"agent":name,"conversation":id,"text":word()});
    let (code,got) = here.post("/commands",Some(mixed.clone())).await;
    assert_eq!(code,StatusCode::BAD_REQUEST,"CMD-5: POST /commands {mixed}; expected 400, got {code} {got}");
    for target in [json!({"agent":name}),json!({"conversation":id})] {
        for (key,value) in [("raw",json!(true)),("system_prompt",json!(word())),("max_turns",json!(1)),("tools",json!([])),
            ("mcp_servers",json!({})),("harness",json!("claude")),("effort",json!("medium"))] {
            let mut invalid = target.clone();
            invalid[key] = value;
            invalid["text"] = json!(word());
            let (code,got) = here.post("/commands",Some(invalid.clone())).await;
            assert_eq!(code,StatusCode::BAD_REQUEST,"CMD-5: POST /commands {invalid}; expected 400, got {code} {got}");
        }
    }
}

/// CMD-5, CMD-8, CHAT-16
#[tokio::test]
async fn targeting_an_older_conversation_does_not_switch_the_active_one() {
    let app = App::start("claude", &[], &[]).await;
    let (old,_) = parent(&app).await;
    let here = app.device(HERE);
    let reset = here.delete("/open").await;
    assert_eq!(reset.0,StatusCode::OK,"CHAT-16 setup: expected reset after {old}, got {reset:?}");
    let (current,_) = parent(&app).await;
    assert_ne!(old,current,"API-5: reset should start a new conversation after {old}");
    for mut body in [json!({"conversation":word()}),json!({"conversation":old,"history":false}),
        json!({"conversation":old,"task":word()}),json!({"agent":word()})] {
        body["text"] = json!(word());
        let (code,reply) = here.post("/commands",Some(body.clone())).await;
        assert_eq!(code,StatusCode::BAD_REQUEST,"CMD-5: POST /commands {body}; expected 400, got {code} {reply}");
    }
    let text = word();
    let body = json!({"conversation":old,"text":text,"raw":true,"system_prompt":word(),"speak":"none"});
    let (code,reply) = here.post("/commands",Some(body.clone())).await;
    assert!(code == StatusCode::OK && reply["input"] == text && reply.get("details").is_none()
        && runs(&app,"claude").iter().any(|c| c["conversation"] == old && input(c).contains(&text)),
        "CMD-8: POST /commands {body}; expected raw turn in {old}; got {code} {reply}, calls {:?}",runs(&app,"claude"));
    let (after,_) = parent(&app).await;
    assert_eq!(after,current,"CHAT-16: POST /commands {body} must leave {current} active, got {after}");
}
