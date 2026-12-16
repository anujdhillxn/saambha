//! Long titles in the sidebar (specs/chat.md, CHAT-20): conversation titles, nested agent titles (CHAT-19)
//! and task titles stay on one line, with no ellipsis, and fade out at the right edge of their row into the
//! row's own background, whether the row is as it rests, hovered or selected. Each title is many fresh
//! words, far wider than the sidebar. The accessibility tree tells there's no ellipsis; support/fade.py
//! screenshots the row and measures, column by column, how far the title's pixels differ from the row's
//! background: a fade shows as text at full strength that weakens to nothing just before the row's edge,
//! where an ellipsis or a hard clip stays at full strength to the end, and a fade into another colour
//! leaves a tint at the edge. Screenshots are kept under target/. The mouse hovers and clicks on whatever is
//! on top, so these tests take turns (ONE_AT_A_TIME). Needs an X display (xvfb-run) with its accessibility
//! bus.

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::process::Command;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, HERE, desktop, eventually};

static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Summed RGB difference under which a pixel counts as the row's background.
const NEAR: f64 = 14.0;
/// The least a title's full-strength text differs from its background (summed RGB): it shows at all.
const VISIBLE_TEXT: f64 = 150.0;
/// The share of full strength above which a column still holds the title's text.
const INK_SHARE: f64 = 0.08;
/// How far short of its room's edge (px) a title far wider than the row may stop and still have run on to it.
const EDGE_SLACK: usize = 40;
/// The fade's end: the title's last px of text, which must be well under full strength...
const FADE_END: usize = 6;
/// ...under this share of it...
const FADE_END_SHARE: f64 = 0.6;
/// ...and weaker than the text in this span (px before the end), where the fade is under way.
const FADE_BEFORE: std::ops::Range<usize> = 12..EDGE_SLACK;
/// The px at the very edge of the title's room, which must be the row's own background.
const EDGE: usize = 3;
/// How long (s) a row is given to be drawn, once laid out, before it's screenshotted.
const DRAWN: u64 = 1;

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

/// [n] fresh words: a title far wider than any sidebar row.
fn words(n: usize) -> Vec<String> {
    (0..n).map(|_| word()).collect()
}

/// Shows the chat (clicking the dot only if it's hidden).
async fn show_chat(app: &App) {
    let shown = async || app.on_screen().await.iter().any(|s| s == "New conversation" || s == "Conversations");
    if !eventually(shown).await { app.click_dot().await; }
}

/// The row whose title holds [key], screenshotted to target/chat-20-<shot>.png (hovered with [hover]),
/// once it's on screen; and the screenshot's path, for messages.
async fn row(app: &App, key: &str, shot: &str, hover: bool, what: &str) -> (Value, PathBuf) {
    let png = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("target/chat-20-{shot}.png"));
    std::fs::create_dir_all(png.parent().unwrap()).unwrap();
    let run = || {
        let mut command = Command::new("python3");
        if let Some(slot) = support::display::slot_for_pid(app.pid()) {
            slot.apply_env(&mut command);
        }
        command.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("support/fade.py")).arg(app.pid().to_string()).arg(&png).arg(key);
        if hover { command.arg("hover"); }
        let out = command.output().unwrap();
        assert!(out.status.code() != Some(3), "CHAT-20: {what}; expected the title in its sidebar row (holding {key:?}) to be measured on its own; {}", String::from_utf8_lossy(&out.stderr));
        assert!(matches!(out.status.code(), Some(0 | 2)), "support/fade.py failed: {}", String::from_utf8_lossy(&out.stderr));
        (out.status.code() == Some(0)).then(|| serde_json::from_slice::<Value>(&out.stdout).unwrap())
    };
    assert!(eventually(async || run().is_some()).await,
        "CHAT-20: {what}; expected a sidebar row titled with it (holding {key:?}); on screen: {:?}", app.on_screen().await);
    tokio::time::sleep(std::time::Duration::from_secs(DRAWN)).await; // drawn, not just laid out
    (run().unwrap(), png)
}

/// Clicks the sidebar row whose title holds [key], by the title's whole name.
async fn pick(app: &App, key: &str) {
    let (seen, _) = row(app, key, "picking", false, &format!("picking the row holding {key:?}")).await;
    app.pick(seen["name"].as_str().unwrap_or(key)).await;
}

fn numbers(seen: &Value, key: &str) -> Vec<f64> {
    seen[key].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default()
}

fn most(values: &[f64]) -> f64 {
    values.iter().copied().fold(0.0, f64::max)
}

/// Checks the title in row [key], in [state] ("as it rests", "hovered", "selected"), against CHAT-20.
async fn check(app: &App, key: &str, kind: &str, state: &str, hover: bool, what: &str) {
    let shot = format!("{kind}-{state}").replace(' ', "-");
    let (seen, png) = row(app, key, &shot, hover, what).await;
    let at = format!("(screenshot: {}; row at {}, title at {}, its room ends at x {}, background {})",
        png.display(), seen["item"], seen["label"], seen["cut"], seen["bg"]);
    let about = format!("CHAT-20: {what}; the {kind} {state}");

    let name = seen["name"].as_str().unwrap_or("");
    assert!(!name.contains('…') && !name.ends_with("..."),
        "{about}: expected its title without an ellipsis; the sidebar names it {name:?}");
    // On screen in the sidebar's list (not the main pane, which may shorten what it shows of a run).
    let listed: Vec<&str> = seen["listed"].as_array().map(|l| l.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let cut_short: Vec<&&str> = listed.iter().filter(|t| t.contains('…') || t.ends_with("...")).collect();
    assert!(cut_short.is_empty(), "{about}: expected the sidebar's titles without an ellipsis; its list shows {cut_short:?}");

    let bands = seen["bands"].as_u64().unwrap_or(0);
    assert_eq!(bands, 1, "{about}: expected its title on a single line; its title's own bounds show {bands} lines of text {at}");

    let peak = numbers(&seen, "peak");
    let median = numbers(&seen, "median");
    let full = most(&peak);
    assert!(full > VISIBLE_TEXT, "{about}: expected its title's text to show in its row; nothing there differs from the background by more than {full} {at}");
    let end = peak.iter().rposition(|&p| p > INK_SHARE * full).unwrap_or(0);
    let room = peak.len();
    assert!(room - 1 - end <= EDGE_SLACK,
        "{about}: its title {name:?} is far wider than its row; expected it to run on to the row's right edge and clip there; its text stops {} px short of the edge {at}",
        room - 1 - end);
    assert!(end >= EDGE_SLACK, "{about}: expected its title's text across its row; it shows only {end} px of it {at}");

    // A fade: full strength well before the end, weakening to nothing at it.
    let last = most(&peak[end + 1 - FADE_END..=end]);
    let before = most(&peak[end - FADE_BEFORE.end..end - FADE_BEFORE.start]);
    assert!(last < FADE_END_SHARE * full && before > last,
        "{about}: expected its title to fade smoothly at the right edge; its last {FADE_END} px of text differ from the background by up to {last} (full-strength text: {full}), and the {} px before them by up to {before}: it stays strong to the end, as an ellipsis or a hard clip does {at}",
        FADE_BEFORE.len());

    // Into the row's own background: no tint left at the edge.
    let edge = most(&median[room.saturating_sub(EDGE)..]);
    assert!(edge < NEAR,
        "{about}: expected the fade to end in the row's own background {}; the last {EDGE} px before its edge differ from it by {edge} (median over the title's rows) {at}", seen["bg"]);
}

/// CHAT-20
#[tokio::test]
async fn long_conversation_titles_stay_on_one_line_and_fade_out_at_rest_hovered_and_selected() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (rest, open) = (words(16), words(16));
    let history: Vec<Value> = [&rest, &open].iter().enumerate().map(|(i, said)| json!({
        "time": 1_700_000_000 + i as i64, "said": said.join(" "), "reply": format!("{}.", word()), "session": format!("conversation-{}", word()),
    })).collect();
    let session = history[1]["session"].as_str().unwrap().to_string();
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session)], &history).await;
    show_chat(&app).await;
    if !app.on_screen().await.iter().any(|s| s == "New conversation") { app.click("Conversations").await; }

    let what = |said: &Vec<String>| format!("history holds conversations whose first messages are 16 words, as {:?}, the second open", said.join(" "));
    let key = rest[..3].join(" ");
    check(&app, &key, "conversation", "as it rests", false, &what(&rest)).await;
    check(&app, &key, "conversation", "hovered", true, &what(&rest)).await;
    check(&app, &open[..3].join(" "), "conversation", "selected", false, &what(&open)).await;
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "test setup: git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
}

/// CHAT-20, CHAT-19
#[tokio::test]
async fn long_nested_agent_titles_stay_on_one_line_and_fade_out_at_rest_hovered_and_selected() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let name = format!("ag{}", word());
    let repo = tempfile::Builder::new().prefix(&format!("repo-{}-", word())).tempdir().unwrap();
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
    git(dir, &["init", "-q", "-b", "master"]);
    git(dir, &["add", "-A"]);
    git(dir, &["-c", "user.name=me", "-c", "user.email=me@x", "commit", "-q", "-m", "First"]);
    let app = App::start("claude", &[("AGENT_REPOS", &dir.to_string_lossy())], &[]).await;

    let parent_prompt = words(3).join(" ");
    let body = json!({"text": parent_prompt, "speak": "none"});
    let (status, reply) = app.device(HERE, None).post("/command", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "test setup: sent POST /command {body}; expected 200, got {status} {reply}");
    let calls: Vec<Value> = app.file("agent/claude_calls.jsonl").lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let parent = calls.iter().rev().find(|c| c["input"].as_str().is_some_and(|i| i.contains(&parent_prompt)))
        .and_then(|c| c["conversation"].as_str())
        .unwrap_or_else(|| panic!("test setup: sent POST /command {body}; expected its run given its conversation as SAAMBHA_CONVERSATION; runs: {calls:?}"))
        .to_string();

    let (rest, open) = (words(16), words(16));
    for task in [&rest, &open] {
        let body = json!({"agent": name, "text": task.join(" "), "parent": parent});
        let (status, reply) = app.device(HERE, None).post("/subtasks", Some(body.clone())).await;
        assert_eq!(status, StatusCode::OK, "test setup: sent POST /subtasks {body}; expected 200, got {status} {reply}");
    }

    show_chat(&app).await;
    if !app.on_screen().await.iter().any(|s| s == "New conversation") { app.click("Conversations").await; }
    let what = |task: &Vec<String>| format!("conversation {parent_prompt:?} handed agent {name} two subtasks of 16 words, as {:?}, and its accordion was expanded", task.join(" "));
    let toggle = std::cell::RefCell::new(None);
    let found = eventually(async || {
        app.hover(&parent_prompt, "0").await; // the toggle may show only while its row is hovered (CHAT-19)
        let tree = String::from_utf8_lossy(&desktop(app.pid(), &["tree"]).await.stdout).into_owned();
        *toggle.borrow_mut() = tree.lines().filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            let name = c.get(1)?.trim_matches(['\'', '"']);
            (c.len() > 3 && c[3] != "[]" && c[0] != "label" && name.contains("2 subtasks")).then(|| name.to_string())
        }).next();
        toggle.borrow().is_some()
    }).await;
    assert!(found, "CHAT-19: {}; expected the parent's toggle showing 2 subtasks in Conversations; on screen: {:?}", what(&rest), app.on_screen().await);
    let toggle = toggle.into_inner().unwrap();
    let _ = desktop(app.pid(), &["press", &toggle]).await;
    app.pointer_away().await;

    let key = rest[..3].join(" ");
    check(&app, &key, "nested agent", "as it rests", false, &what(&rest)).await;
    check(&app, &key, "nested agent", "hovered", true, &what(&rest)).await;
    let open_key = open[..3].join(" ");
    pick(&app, &open_key).await;
    check(&app, &open_key, "nested agent", "selected", false, &format!("{}, then the agent's conversation was clicked", what(&open))).await;
}

/// CHAT-20
#[tokio::test]
async fn long_task_titles_stay_on_one_line_and_fade_out_at_rest_hovered_and_selected() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let app = App::start("claude", &[], &[]).await;
    let (rest, open) = (words(16).join("-"), words(16).join("-"));
    for task in [&rest, &open] {
        let body = json!({"text": words(3).join(" "), "speak": "none", "task": task});
        let (status, reply) = app.device(HERE, None).post("/command", Some(body.clone())).await;
        assert_eq!(status, StatusCode::OK, "test setup: sent POST /command {body}; expected 200, got {status} {reply}");
    }
    show_chat(&app).await;
    app.click("Tasks").await;

    let what = |task: &str| format!("scheduled tasks named with 16 words each, as {task:?}, were run, and the sidebar's Tasks opened");
    let key = rest.split('-').nth(1).unwrap().to_string(); // a word of its name, in its title as words or not
    check(&app, &key, "task", "as it rests", false, &what(&rest)).await;
    check(&app, &key, "task", "hovered", true, &what(&rest)).await;
    let open_key = open.split('-').nth(1).unwrap().to_string();
    pick(&app, &open_key).await;
    check(&app, &open_key, "task", "selected", false, &format!("{}, then task {open:?} was clicked", what(&open))).await;
}
