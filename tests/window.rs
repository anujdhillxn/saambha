//! The chat in a window (specs/chat-window.md): popped out of its card by the dot into an ordinary window,
//! and back. What a person sees and clicks is read through the accessibility tree (support/desktop.py);
//! the windows themselves (their titles, sizes, places and states, and the dot's) from the X display
//! (support/windows.py), which also presses F11 and Escape on them and closes them as a title bar does.
//! On a display without a window manager (xvfb), support/wm.py stands in for one: it makes windows
//! fullscreen and maximized when asked, and logs every window that comes on screen.
//! Needs an X display (xvfb-run) with its accessibility bus, and python3-xlib.

mod support;

use support::word;

use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use support::{App, HERE, desktop, eventually};

/// The dot's size, at most.
const DOT: i64 = 128;

fn number(low: i64, high: i64) -> i64 {
    low + (RandomState::new().hash_one(1u8) % (high - low) as u64) as i64
}

fn support(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("support").join(name)
}

/// The windows the X display shows of [app].
fn x(app: &App, args: &[&str]) -> std::process::Output {
    let mut cmd = std::process::Command::new("python3");
    cmd.arg(support("windows.py")).arg(app.pid().to_string()).args(args);
    app.apply_display_env(&mut cmd);
    cmd.output().unwrap()
}

fn windows(app: &App) -> Vec<Value> {
    let out = x(app, &["list"]);
    assert!(out.status.success(), "support/windows.py failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice::<Vec<Value>>(&out.stdout).unwrap().into_iter().filter(|w| w["shown"] == true).collect()
}

fn dock(window: &Value) -> bool {
    window["type"].as_array().unwrap().iter().any(|t| t == "_NET_WM_WINDOW_TYPE_DOCK")
}

/// The dot, if it's on screen: a small window kept out of the window manager's way.
fn dot(app: &App) -> Option<Value> {
    windows(app).into_iter().find(|w| dock(w) && w["width"].as_i64().unwrap() <= DOT && w["height"].as_i64().unwrap() <= DOT)
}

/// The chat's ordinary window, if it's on screen.
fn chat_window(app: &App) -> Option<Value> {
    windows(app).into_iter().find(|w| !dock(w) && w["title"] == "Saambha")
}

async fn chat_window_comes(app: &App, did: &str) -> Value {
    if !eventually(async || chat_window(app).is_some()).await {
        panic!("{did}; expected an ordinary window titled Saambha; the app's windows on screen: {}", json!(windows(app)));
    }
    chat_window(app).unwrap()
}

fn id(window: &Value) -> String {
    window["id"].to_string()
}

fn place(window: &Value) -> [i64; 4] {
    ["x", "y", "width", "height"].map(|k| window[k].as_i64().unwrap())
}

fn screen(app: &App) -> [i64; 2] {
    let mut cmd = std::process::Command::new("xwininfo");
    cmd.arg("-root");
    app.apply_display_env(&mut cmd);
    let out = cmd.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let field = |name: &str| text.lines().find_map(|l| l.trim().strip_prefix(name)).unwrap().trim().parse().unwrap();
    [field("Width:"), field("Height:")]
}

async fn shows(app: &App, name: &str) -> bool {
    app.on_screen().await.iter().any(|shown| shown == name)
}

async fn count(app: &App, name: &str) -> usize {
    app.on_screen().await.iter().filter(|shown| *shown == name).count()
}

async fn ask(app: &App, args: &[&str]) -> String {
    let out = desktop(app.pid(), args).await;
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

/// A conversation of [n] exchanges, long enough to scroll; its last reply ends in a word of its own.
fn conversation(session: &str, n: usize) -> (Vec<Value>, String) {
    let last = word();
    let history = (0..n).map(|i| {
        let said = format!("Question {i}: {}", (0..30).map(|_| word()).collect::<Vec<_>>().join(" "));
        let reply = format!("Answer {i}: {} {}", (0..50).map(|_| word()).collect::<Vec<_>>().join(" "), if i == n - 1 { &last } else { "" });
        json!({"time": 1_700_000_000 + i as i64 * 60, "said": said, "reply": reply.trim_end(), "session": session})
    }).collect();
    (history, last)
}

/// The app on a conversation, its chat open in the card.
async fn open(exchanges: usize) -> (App, String) {
    let session = format!("conversation-{}", word());
    let (history, last) = conversation(&session, exchanges);
    let app = App::start_with_wm("claude", &[("OPEN_CONVERSATION", &session)], &history).await;
    if !eventually(async || shows(&app, "Pop out").await).await {
        panic!("WIN-1: opened the chat in its card on a conversation; expected a Pop out button in its header; on screen: {:?}", app.on_screen().await);
    }
    (app, last)
}

async fn pop_out(app: &App) -> Value {
    app.click("Pop out").await;
    chat_window_comes(app, "WIN-1: clicked Pop out in the chat's header").await
}

/// Where [name] sits on screen, as (x, y, width, height), from the accessibility tree: the first node of
/// [roles] named it, or None.
fn extents(tree: &str, roles: &[&str], name: &str) -> Option<[i64; 4]> {
    tree.lines().find_map(|line| {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 || !roles.contains(&cols[0]) || cols[1].trim_matches(['\'', '"']) != name { return None; }
        let nums: Vec<i64> = cols[4].trim_matches(['(', ')']).split(',').filter_map(|n| n.trim().parse().ok()).collect();
        <[i64; 4]>::try_from(nums).ok()
    })
}

/// The header's sidebar toggle: the leftmost button above the rail.
async fn sidebar_toggle(app: &App, where_: &str) -> String {
    let tree = ask(app, &["tree"]).await;
    let top = extents(&tree, ANY_BUTTON, "Conversations").map_or(i64::MAX, |at| at[1]);
    tree.lines().filter_map(|line| {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 || !ANY_BUTTON.contains(&cols[0]) { return None; }
        let name = cols[1].trim_matches(['\'', '"']).to_string();
        let at = extents(&tree, &[cols[0]], &name)?;
        (at[1] + at[3] <= top && !name.is_empty()).then_some((at[0], name))
    }).min().map(|(_, name)| name)
        .unwrap_or_else(|| panic!("CHAT-10, CHAT-6: with the chat in its {where_}, expected the header's sidebar toggle (its leftmost button, above the rail); the accessibility tree:\n{tree}"))
}

#[path = "window/pop_out.rs"]
mod pop_out;
#[path = "window/header.rs"]
mod header;
#[path = "window/rail.rs"]
mod rail;
const ANY_BUTTON: &[&str] = &["button", "push button", "toggle button", "radio button"];
#[path = "window/card.rs"]
mod card;
