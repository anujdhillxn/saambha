//! Long titles in the sidebar (specs/chat.md, CHAT-20): conversation titles, nested agent titles (CHAT-19)
//! and task titles stay on one line, with no ellipsis, and fade out at the right edge of their row into the
//! row's own background, whether the row is as it rests, hovered or selected. Each title is many fresh
//! words, far wider than the sidebar. The accessibility tree tells there's no ellipsis; support/fade.py
//! screenshots the row and measures, column by column, how far the title's pixels differ from the row's
//! background: a fade shows as text at full strength that weakens to nothing just before the row's edge,
//! where an ellipsis or a hard clip stays at full strength to the end, and a fade into another colour
//! leaves a tint at the edge. The mouse hovers and clicks on whatever is
//! on top, so these tests take turns (ONE_AT_A_TIME). Needs an X display (xvfb-run) with its accessibility
//! bus.

mod support;

use support::word;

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

/// [n] fresh words: a title far wider than any sidebar row.
fn words(n: usize) -> Vec<String> {
    (0..n).map(|_| word()).collect()
}

/// Shows the chat (clicking the dot only if it's hidden).
async fn show_chat(app: &App) {
    let shown = async || app.on_screen().await.iter().any(|s| s == "New conversation" || s == "Conversations");
    if !eventually(shown).await { app.click_dot().await; }
}

/// The row whose title holds [key], screenshotted to chat-20-<shot>.png (hovered with [hover]),
/// once it's on screen; and the screenshot's path, for messages.
async fn row(app: &App, key: &str, shot: &str, hover: bool, what: &str) -> (Value, PathBuf) {
    let png = app.work.path().join(format!("chat-20-{shot}.png"));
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

/// Expands the accordion of the conversation whose title holds [parent] in Conversations, shown with [what].
async fn expand(app: &App, parent: &str, what: &str) {
    if !app.on_screen().await.iter().any(|s| s == "New conversation") { app.click("Conversations").await; }
    let toggle = std::cell::RefCell::new(None);
    let found = eventually(async || {
        app.hover(parent, "0").await; // the toggle may show only while its row is hovered (CHAT-19)
        let tree = String::from_utf8_lossy(&desktop(app.pid(), &["tree"]).await.stdout).into_owned();
        *toggle.borrow_mut() = tree.lines().filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            let name = c.get(1)?.trim_matches(['\'', '"']);
            (c.len() > 3 && c[3] != "[]" && c[0] != "label" && name.contains("2 subtasks")).then(|| name.to_string())
        }).next();
        toggle.borrow().is_some()
    }).await;
    assert!(found, "CHAT-19: {what}; expected the parent's toggle showing 2 subtasks in Conversations; on screen: {:?}", app.on_screen().await);
    let toggle = toggle.into_inner().unwrap();
    let _ = desktop(app.pid(), &["press", &toggle]).await;
    app.pointer_away().await;
}

/// CHAT-20, CHAT-19
#[tokio::test]
async fn long_titles_stay_on_one_line_and_fade_out_at_rest_hovered_and_selected_in_conversations_nested_agents_and_tasks() {
    let _turn = ONE_AT_A_TIME.lock().await;
    // An agent repo, for nested agents.
    let name = format!("ag{}", word());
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

    // A history of two long conversations, the second open.
    let (c_rest, c_open) = (words(16), words(16));
    let history: Vec<Value> = [&c_rest, &c_open].iter().enumerate().map(|(i, said)| json!({
        "time": 1_700_000_000 + i as i64, "said": said.join(" "), "reply": format!("{}.", word()), "session": format!("conversation-{}", word()),
    })).collect();
    let session = history[1]["session"].as_str().unwrap().to_string();
    let app = App::start("claude", &[("AGENT_REPOS", &dir.to_string_lossy()), ("OPEN_CONVERSATION", &session)], &history).await;

    // The open conversation, which a command carries on, hands the agent two long subtasks.
    let parent_prompt = words(3).join(" ");
    let body = json!({"text": parent_prompt, "speak": "none"});
    let (status, reply) = app.device(HERE).post("/commands", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "test setup: sent POST /commands {body}; expected 200, got {status} {reply}");
    let calls: Vec<Value> = app.file("agent/claude_calls.jsonl").lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let parent = calls.iter().rev().find(|c| c["input"].as_str().is_some_and(|i| i.contains(&parent_prompt)))
        .and_then(|c| c["conversation"].as_str())
        .unwrap_or_else(|| panic!("test setup: sent POST /commands {body}; expected its run given its conversation as SAAMBHA_CONVERSATION; runs: {calls:?}"))
        .to_string();
    let (n_rest, n_open) = (words(16), words(16));
    for task in [&n_rest, &n_open] {
        let body = json!({"agent": name, "text": task.join(" "), "async": true, "parent": parent});
        let (status, reply) = app.device(HERE).post("/commands", Some(body.clone())).await;
        assert_eq!(status, StatusCode::ACCEPTED, "test setup: sent POST /commands {body}; expected 202, got {status} {reply}");
    }

    // Two long scheduled tasks.
    let (t_rest, t_open) = (words(16).join("-"), words(16).join("-"));
    for task in [&t_rest, &t_open] {
        let body = json!({"text": words(3).join(" "), "speak": "none", "task": task});
        let (status, reply) = app.device(HERE).post("/commands", Some(body.clone())).await;
        assert_eq!(status, StatusCode::OK, "test setup: sent POST /commands {body}; expected 200, got {status} {reply}");
    }

    // Conversations: as they rest, hovered, and the open one selected (nothing clicked yet).
    show_chat(&app).await;
    if !app.on_screen().await.iter().any(|s| s == "New conversation") { app.click("Conversations").await; }
    let c_what = |said: &Vec<String>| format!("history holds conversations whose first messages are 16 words, as {:?}, the second open", said.join(" "));
    let c_key = c_rest[..3].join(" ");
    check(&app, &c_key, "conversation", "as it rests", false, &c_what(&c_rest)).await;
    check(&app, &c_key, "conversation", "hovered", true, &c_what(&c_rest)).await;
    check(&app, &c_open[..3].join(" "), "conversation", "selected", false, &c_what(&c_open)).await;

    // Nested agents: as they rest and hovered.
    let parent_title = c_open[..3].join(" ");
    let n_what = |task: &Vec<String>| format!("the open conversation, sent {parent_prompt:?}, handed agent {name} two subtasks of 16 words, as {:?}, and its accordion was expanded", task.join(" "));
    expand(&app, &parent_title, &n_what(&n_rest)).await;
    let n_key = n_rest[..3].join(" ");
    check(&app, &n_key, "nested agent", "as it rests", false, &n_what(&n_rest)).await;
    check(&app, &n_key, "nested agent", "hovered", true, &n_what(&n_rest)).await;

    // Tasks: as they rest, hovered, then one clicked and selected.
    app.click("Tasks").await;
    let t_what = |task: &str| format!("scheduled tasks named with 16 words each, as {task:?}, were run, and the sidebar's Tasks opened");
    let t_key = t_rest.split('-').nth(1).unwrap().to_string(); // a word of its name, in its title as words or not
    check(&app, &t_key, "task", "as it rests", false, &t_what(&t_rest)).await;
    check(&app, &t_key, "task", "hovered", true, &t_what(&t_rest)).await;
    let t_open_key = t_open.split('-').nth(1).unwrap().to_string();
    pick(&app, &t_open_key).await;
    check(&app, &t_open_key, "task", "selected", false, &format!("{}, then task {t_open:?} was clicked", t_what(&t_open))).await;

    // Back to Conversations: a nested agent clicked and selected.
    let n_open_key = n_open[..3].join(" ");
    app.click("Conversations").await;
    let nested_shown = async || app.on_screen().await.iter().any(|s| s.contains(&n_open_key));
    if !eventually(nested_shown).await { expand(&app, &parent_title, &n_what(&n_open)).await; }
    pick(&app, &n_open_key).await;
    check(&app, &n_open_key, "nested agent", "selected", false, &format!("{}, then the agent's conversation was clicked", n_what(&n_open))).await;
}

/// CHAT-20: check the screenshot measurement against fixed single and wrapped titles.
#[test]
fn dotted_letters_do_not_count_as_extra_lines() {
    let out = Command::new("python3")
        .args(["-B", "support/test_fade.py"])
        .output()
        .expect("CHAT-20: run the fixed title measurements");
    assert!(out.status.success(), "CHAT-20: fixed title measurements failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr));
}

/// ART-3, CHAT-20
#[tokio::test]
async fn long_artifact_titles_fade() {
    let session = word();
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session)], &[json!({"time":1700000000,"session":session,"said":word(),"reply":word()})]).await;
    let title = words(16).join(" ");
    let key = title.split_whitespace().next().unwrap();
    let sent = json!({"title":title,"body":{"type":"text","text":word()}});
    let client = app.device(HERE);
    let (status, got) = client.send(client.http.put(format!("{}/artifacts/{}", app.url, word())).json(&sent)).await;
    assert_eq!(status, StatusCode::OK, "ART-2: PUT {sent}; expected 200, got {status} {got}");
    app.click("Artifacts").await;
    for state in ["as it rests", "hovered", "selected"] {
        if state == "selected" { pick(&app, key).await; }
        check(&app, key, "artifact", state, state == "hovered", &format!("saved {sent}")).await;
    }
}
