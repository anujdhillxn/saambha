//! The chat in a window (specs/chat-window.md): popped out of its card by the dot into an ordinary window,
//! and back. What a person sees and clicks is read through the accessibility tree (support/desktop.py);
//! the windows themselves (their titles, sizes, places and states, and the dot's) from the X display
//! (support/windows.py), which also presses F11 and Escape on them and closes them as a title bar does.
//! On a display without a window manager (xvfb), support/wm.py stands in for one: it makes windows
//! fullscreen and maximized when asked, and logs every window that comes on screen.
//! Needs an X display (xvfb-run) with its accessibility bus, and python3-xlib.

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use support::{App, HERE, desktop, eventually};

/// The dot's size, at most.
const DOT: i64 = 128;

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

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

/// WIN-1
#[tokio::test]
async fn pop_out_moves_the_chat_into_an_ordinary_window() {
    let (app, last) = open(30).await;

    let header = ask(&app, &["buttons", "Pop out"]).await;
    let header: Vec<&str> = header.lines().collect();
    let at = |name: &str| header.iter().position(|b| *b == name);
    assert!(matches!((at("Pop out"), at("Close")), (Some(p), Some(c)) if c == p + 1),
        "WIN-1: expected the chat header's Pop out button just left of its Close button; the header's buttons, in order: {header:?}");
    assert!(at("Menu").is_none() && !app.on_screen().await.iter().any(|s| s == "Menu"),
        "CHAT-6: expected no menu button in the chat's header; the header's buttons, in order: {header:?}");

    let typed = format!("{} {} {}", word(), word(), word());
    assert!(desktop(app.pid(), &["type", &typed]).await.status.success(), "WIN-1: expected the chat's command field to take typing; on screen: {:?}", app.on_screen().await);
    let scroll = |to: Option<f64>| {
        let mut args = vec!["scroll".to_string(), "Answer".to_string()];
        args.extend(to.map(|f| f.to_string()));
        let app = &app;
        async move { serde_json::from_str::<Value>(&ask(app, &args.iter().map(String::as_str).collect::<Vec<_>>()).await).ok() }
    };
    let fraction = |s: &Value| s["at"].as_f64().unwrap() / (s["max"].as_f64().unwrap() - s["page"].as_f64().unwrap()).max(1.0);
    let wanted = number(25, 60) as f64 / 100.0;
    scroll(Some(wanted)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = scroll(None).await.expect("WIN-1: expected the conversation to scroll in the card");

    let window = pop_out(&app).await;

    assert_eq!(window["title"], "Saambha", "WIN-1: clicked Pop out; expected the window titled Saambha; it's titled {}", window["title"]);
    assert_eq!(window["icon"], true, "WIN-1: clicked Pop out; expected the window to have the app's icon (_NET_WM_ICON); it has none: {window}");
    assert_eq!(window["skip_taskbar"], false, "WIN-1: clicked Pop out; expected the window in Alt+Tab and the dock; it asks to be left out of the taskbar: {window}");
    assert!(window["type"].as_array().unwrap().iter().all(|t| t == "_NET_WM_WINDOW_TYPE_NORMAL"),
        "WIN-1: clicked Pop out; expected an ordinary window (with a title bar, in Alt+Tab and the dock); its window type is {}", window["type"]);
    assert_eq!(window["fixed"], false, "WIN-1: clicked Pop out; expected a window that can be resized; its size hints fix its size: {window}");

    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&last))).await,
        "WIN-1: clicked Pop out on a conversation whose last reply ends \"{last}\"; expected the window on that conversation; on screen: {:?}", app.on_screen().await);
    let field = ask(&app, &["field"]).await;
    assert_eq!(field, typed, "WIN-1: typed \"{typed}\" in the card's command field without sending it, then clicked Pop out; expected the window's command field to hold it; it holds \"{field}\"");
    let after = scroll(None).await.expect("WIN-1: expected the conversation in the window, in a scrolled pane");
    // The same place: the same offset, or (as the window's width rewraps the text) the same share of the
    // way down. A share alone misleads when the conversation scrolls only a little: a few pixels are many percent.
    let offset = |s: &Value| s["at"].as_f64().unwrap();
    let same_offset = (offset(&after) - offset(&before)).abs() <= 0.2 * before["page"].as_f64().unwrap();
    assert!(same_offset || (fraction(&after) - fraction(&before)).abs() <= 0.2,
        "WIN-1: scrolled the conversation {:.0}% of the way down in the card (at {} of {} px), then clicked Pop out; expected the window at the same place in it; it's {:.0}% of the way down (at {} of {} px)",
        fraction(&before) * 100.0, before["at"], before["max"], fraction(&after) * 100.0, after["at"], after["max"]);

    x(&app, &["maximize", &id(&window)]);
    let [width, height] = screen(&app);
    assert!(eventually(async || chat_window(&app).is_some_and(|w| w["maximized"] == true && place(&w)[2..] == [width, height])).await,
        "WIN-1: asked the window manager to maximize the chat's window, as its title bar's button does; expected it to fill the {width}x{height} screen; it's {}", json!(chat_window(&app)));
}

/// WIN-2, WIN-3
#[tokio::test]
async fn back_to_the_card_or_closing_the_window_brings_the_dot_back() {
    let (app, _) = open(3).await;
    let was = dot(&app).unwrap_or_else(|| panic!("WIN-2: expected the dot on screen before popping the chat out; the app's windows: {}", json!(windows(&app))));
    assert_eq!(count(&app, "Close").await, 1, "WIN-2: expected the card's Close button on screen before popping out; on screen: {:?}", app.on_screen().await);

    pop_out(&app).await;
    assert!(eventually(async || dot(&app).is_none()).await, "WIN-3: clicked Pop out; expected the dot hidden while the chat is in the window; it's on screen: {}", json!(dot(&app)));
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(dot(&app).is_none(), "WIN-3: clicked Pop out; expected the dot to stay hidden while the chat is in the window; it came back: {}", json!(dot(&app)));
        let (send, pop, back, close) = (count(&app, "Send").await, count(&app, "Pop out").await, count(&app, "Back to the card").await, count(&app, "Close").await);
        assert_eq!((send, pop, back, close), (1, 0, 1, 0),
            "WIN-2, WIN-3: clicked Pop out; expected the chat in one place only, the window: one Send button, no Pop out button, one Back to the card button, no card Close button; found {send}, {pop}, {back} and {close}; on screen: {:?}", app.on_screen().await);
    }

    app.click("Back to the card").await;
    assert!(eventually(async || chat_window(&app).is_none()).await, "WIN-2: clicked Back to the card; expected the chat's window gone; it's still on screen: {}", json!(chat_window(&app)));
    assert!(eventually(async || shows(&app, "Pop out").await && shows(&app, "Send").await && shows(&app, "Close").await).await,
        "WIN-2: clicked Back to the card; expected the chat shown in its card (its Pop out, Send and Close buttons on screen); on screen: {:?}", app.on_screen().await);
    assert!(eventually(async || dot(&app).is_some_and(|d| place(&d) == place(&was))).await,
        "WIN-2: clicked Back to the card; expected the dot back where it was, {}; it's {}", json!(place(&was)), json!(dot(&app)));

    let window = pop_out(&app).await;
    x(&app, &["close", &id(&window)]);
    assert!(eventually(async || chat_window(&app).is_none()).await, "WIN-2: closed the chat's window from its title bar (WM_DELETE_WINDOW); expected it gone; it's still on screen: {}", json!(chat_window(&app)));
    assert!(eventually(async || dot(&app).is_some_and(|d| place(&d) == place(&was))).await,
        "WIN-2: closed the chat's window from its title bar; expected the dot back where it was, {}; it's {}", json!(place(&was)), json!(dot(&app)));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (send, pop) = (count(&app, "Send").await, count(&app, "Pop out").await);
    assert_eq!((send, pop), (0, 0), "WIN-2: closed the chat's window from its title bar; expected the chat back in its card, which stays hidden (no Send or Pop out button on screen); found {send} Send and {pop} Pop out; on screen: {:?}", app.on_screen().await);
    assert!(app.device(HERE, None).get("/discover").await.0.is_success(), "WIN-2: closed the chat's window from its title bar; expected Saambha still running; it no longer answers");
}

/// WIN-4
#[tokio::test]
async fn the_window_keeps_its_place_and_the_chat_stays_in_it() {
    let (app, _) = open(3).await;
    let log = app.wm_log();
    let window = pop_out(&app).await;
    let [across, down] = screen(&app); // a place on any screen, fully on it, smaller than it
    let (width, height) = (number(across / 2, across * 3 / 4), number(down / 2, down * 3 / 4));
    let wanted = [number(0, across - width), number(0, down - height), width, height];
    let wanted_args = wanted.map(|n| n.to_string());
    let window_id = id(&window);
    let mut args = vec!["move", window_id.as_str()];
    args.extend(wanted_args.iter().map(String::as_str));
    x(&app, &args);
    assert!(eventually(async || chat_window(&app).is_some_and(|w| place(&w) == wanted)).await,
        "WIN-4: moved and resized the chat's window to {} (x, y, width, height); it's {}", json!(wanted), json!(chat_window(&app)));
    tokio::time::sleep(Duration::from_millis(500)).await;

    app.click("Back to the card").await;
    assert!(eventually(async || chat_window(&app).is_none()).await, "WIN-2: clicked Back to the card; expected the chat's window gone; it's {}", json!(chat_window(&app)));
    pop_out(&app).await;
    assert!(eventually(async || chat_window(&app).is_some_and(|w| place(&w) == wanted)).await,
        "WIN-4: moved and resized the chat's window to {}, went back to the card and popped out again; expected the window there again; it's {}", json!(wanted), json!(chat_window(&app)));

    let app = app.restart(&[]).await;
    let pid = app.pid();
    assert!(eventually(async || chat_window(&app).is_some()).await,
        "WIN-4: quit Saambha with the chat in its window, and started it again; expected it to start with the chat in the window; the app's windows: {}", json!(windows(&app)));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(place(&chat_window(&app).unwrap()), wanted,
        "WIN-4: quit Saambha with the chat's window at {} (x, y, width, height), and started it again; expected the window there; it's {}", json!(wanted), json!(chat_window(&app)));
    assert!(dot(&app).is_none(), "WIN-4: started Saambha again with the chat left in its window; expected the dot hidden; it's on screen: {}", json!(dot(&app)));
    if let Some(log) = &log {
        let shown: Vec<Value> = std::fs::read_to_string(log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|w| w["pid"] == pid && dock(w) && w["width"].as_i64().unwrap() <= DOT && w["height"].as_i64().unwrap() <= DOT).collect();
        assert!(shown.is_empty(), "WIN-4: started Saambha again with the chat left in its window; expected the dot hidden from the start; it came on screen: {}", json!(shown));
    }

    let window = chat_window(&app).unwrap();
    x(&app, &["maximize", &id(&window)]);
    assert!(eventually(async || chat_window(&app).is_some_and(|w| w["maximized"] == true)).await,
        "WIN-4: maximized the chat's window from its title bar; expected it maximized; it's {}", json!(chat_window(&app)));
    tokio::time::sleep(Duration::from_millis(500)).await;
    app.click("Back to the card").await;
    assert!(eventually(async || chat_window(&app).is_none()).await, "WIN-2: clicked Back to the card; expected the chat's window gone; it's {}", json!(chat_window(&app)));
    app.click("Pop out").await;
    assert!(eventually(async || chat_window(&app).is_some_and(|w| w["maximized"] == true)).await,
        "WIN-4: maximized the chat's window, went back to the card and popped out again; expected the window maximized again; it's {}", json!(chat_window(&app)));
    let app = app.restart(&[]).await;
    assert!(eventually(async || chat_window(&app).is_some_and(|w| w["maximized"] == true)).await,
        "WIN-4: quit Saambha with the chat's window maximized, and started it again; expected the window maximized; the app's windows: {}", json!(windows(&app)));
}

/// WIN-5
#[tokio::test]
async fn in_a_wide_window_the_conversation_stays_readable_and_works() {
    let (app, _) = open(12).await;
    let window = pop_out(&app).await;
    let [width, height] = screen(&app);
    let wide = [0, 0, width - number(0, 20), height - number(40, 100)];
    let wide_args = wide.map(|n| n.to_string());
    let window_id = id(&window);
    let mut args = vec!["move", window_id.as_str()];
    args.extend(wide_args.iter().map(String::as_str));
    x(&app, &args);
    assert!(eventually(async || chat_window(&app).is_some_and(|w| place(&w)[2..] == wide[2..])).await,
        "WIN-5: resized the chat's window to {}x{}; it's {}", wide[2], wide[3], json!(chat_window(&app)));

    assert!(shows(&app, "New conversation").await, "WIN-5: expected the sidebar (its New conversation button) in the window as in the card; on screen: {:?}", app.on_screen().await);
    let command = format!("{} {}", word(), word());
    assert!(desktop(app.pid(), &["type", &command]).await.status.success(), "WIN-5: expected the window's command field to take typing; on screen: {:?}", app.on_screen().await);
    app.click("Send").await;
    // The fake agent echoes its whole prompt, which may carry the conversation so far before the command.
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.ends_with(&command))).await,
        "WIN-5: typed \"{command}\" in the window's command field and clicked Send; expected the agent's reply (the fake's \"You said: ...{command}\") in the conversation, as in the card; on screen: {:?}", app.on_screen().await);

    app.click(&sidebar_toggle(&app, "window").await).await; // so only the conversation spans the window
    tokio::time::sleep(Duration::from_secs(1)).await;
    // The conversation's column: from the leftmost thing it shows (a reply, a time) to the rightmost (what
    // was said), as laid out in the window. Not any one message: replies sit left in it, what was said right.
    let shown = app.on_screen().await;
    let column: Value = serde_json::from_str(&ask(&app, &["column", "You said: "]).await)
        .unwrap_or_else(|_| panic!("WIN-5: expected the conversation on screen in the window; on screen: {shown:?}"));
    let (left, right, across) = (column["left"].as_i64().unwrap(), column["right"].as_i64().unwrap(), column["window"].as_i64().unwrap());
    let (used, margins) = (right - left, [left, across - right]);
    assert!(used <= 940, "WIN-5: in a window {across} px wide, with the sidebar hidden, expected the conversation at most about 900 px wide; what it shows spans {used} px (x {left} to {right})");
    assert!((margins[0] - margins[1]).abs() <= 48, "WIN-5: in a window {across} px wide, with the sidebar hidden, expected the conversation centred; what it shows spans x {left} to {right}, {} px from the left and {} px from the right", margins[0], margins[1]);
}

/// WIN-6
#[tokio::test]
async fn the_window_header_shows_what_the_dot_would() {
    let (app, _) = open(3).await;
    pop_out(&app).await;
    let hotkey = app.device(HERE, None);
    let state = |what: &'static str| {
        let app = &app;
        async move {
            let tree = ask(app, &["tree"]).await;
            let dot_shows = tree.lines().any(|line| {
                let mut cols = line.split('\t');
                let role = cols.next().unwrap_or_default();
                let _name = cols.next();
                let desc = cols.next().unwrap_or_default();
                role == "image" && desc.to_lowercase().contains(what)
            });
            let header_label_shows = tree.lines()
                .take_while(|line| line.split('\t').nth(1).is_none_or(|n| n.trim_matches('\'') != "Back to the card"))
                .any(|line| {
                    let mut cols = line.split('\t');
                    let role = cols.next().unwrap_or_default();
                    let name = cols.next().unwrap_or_default();
                    role == "label" && name.to_lowercase().contains(what)
                });
            dot_shows && !header_label_shows
        }
    };

    let words = format!("{} {}", word(), word());
    app.write("whisper/transcript.txt", &format!(" {words}\n"));
    app.write("voice/speech_seconds", "30");
    assert!(hotkey.post("/listen", None).await.0.is_success(), "WIN-6: POST /listen; expected a recording to start");
    assert!(eventually(async || state("listening").await).await,
        "WIN-6: started listening (POST /listen) with the chat in its window; expected the window's header to show it's listening; on screen: {:?}", app.on_screen().await);
    assert!(dot(&app).is_none(), "WIN-3: listening with the chat in its window; expected the dot to stay hidden; it's on screen: {}", json!(dot(&app)));

    let form = reqwest::multipart::Form::new().part("audio", reqwest::multipart::Part::bytes(b"RIFF-audio".to_vec()).file_name("rec.wav"));
    let (status, reply) = hotkey.send(hotkey.http.post(format!("{}/voice", app.url)).multipart(form)).await;
    // The fake agent echoes its whole prompt, which may carry the conversation so far before what was said.
    let said = reply["text"].as_str().unwrap_or_default().to_string();
    assert!(said.starts_with("You said: ") && said.ends_with(&words), "WIN-6: sent a recording of \"{words}\" (POST /voice) with the chat in its window; expected voice input to work, the agent's reply to \"{words}\" (the fake's \"You said: ...{words}\"); got {status} {reply}");
    assert!(eventually(async || app.spoken() == said).await, "WIN-6: asked by voice with the chat in its window; expected the reply spoken; piper was given \"{}\"", app.spoken());
    assert!(eventually(async || state("speaking").await).await,
        "WIN-6: the reply being spoken with the chat in its window; expected the window's header to show it's speaking; on screen: {:?}", app.on_screen().await);

    app.write("agent/claude_mode", "hang");
    let thinking = tokio::spawn(async move { hotkey.post("/command", Some(json!({"text": "think it over", "speak": "none"}))).await });
    assert!(eventually(async || state("thinking").await && state("1 running").await).await,
        "WIN-6: sent a command (POST /command) the agent takes long over, with the chat in its window; expected the window's header to show it's thinking with 1 running; on screen: {:?}", app.on_screen().await);
    thinking.abort();
}

/// WIN-7
#[tokio::test]
async fn f11_makes_the_window_fullscreen_and_back() {
    let (app, _) = open(3).await;

    let card: Vec<Value> = windows(&app);
    for window in &card {
        x(&app, &["key", &id(window), "F11"]);
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let now = windows(&app);
    assert_eq!(json!(now), json!(card), "WIN-7: pressed F11 with the chat in its card; expected nothing to change; its windows were {}, and are {}", json!(card), json!(now));
    assert!(shows(&app, "Pop out").await, "WIN-7: pressed F11 in the card; expected the chat still in the card; on screen: {:?}", app.on_screen().await);

    let window = pop_out(&app).await;
    let was = place(&window);
    let [width, height] = screen(&app);
    let window_id = id(&window);
    let full = async || chat_window(&app).is_some_and(|w| w["fullscreen"] == true && place(&w)[2..] == [width, height]);
    let back = async || chat_window(&app).is_some_and(|w| w["fullscreen"] == false && place(&w)[2..] == was[2..]);

    x(&app, &["key", &window_id, "F11"]);
    assert!(eventually(full).await, "WIN-7: pressed F11 in the chat's window ({}x{}); expected it fullscreen on the {width}x{height} screen; it's {}", was[2], was[3], json!(chat_window(&app)));
    x(&app, &["key", &window_id, "F11"]);
    assert!(eventually(back).await, "WIN-7: pressed F11 again in the fullscreen window; expected it back to {}x{}; it's {}", was[2], was[3], json!(chat_window(&app)));

    x(&app, &["key", &window_id, "F11"]);
    assert!(eventually(full).await, "WIN-7: pressed F11 in the chat's window; expected it fullscreen; it's {}", json!(chat_window(&app)));
    x(&app, &["key", &window_id, "Escape"]);
    assert!(eventually(back).await, "WIN-7: pressed Escape in the fullscreen window; expected it back to {}x{}; it's {}", was[2], was[3], json!(chat_window(&app)));

    x(&app, &["key", &window_id, "Escape"]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(chat_window(&app).is_some() && shows(&app, "Back to the card").await && shows(&app, "Send").await,
        "WIN-7: pressed Escape in the chat's window (not fullscreen); expected the chat to stay in its window; the window is {}, and on screen: {:?}", json!(chat_window(&app)), app.on_screen().await);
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

/// The header bar's place against the sidebar's and the conversation's, wherever the chat shows.
async fn header_spans_sidebar_and_conversation(app: &App, where_: &str) {
    const BUTTON: &[&str] = &["button", "push button", "toggle button"];
    // The spec doesn't name the sidebar toggle: it's the header's leftmost button.
    let toggle_name = sidebar_toggle(app, where_).await;
    let tree = ask(app, &["tree"]).await;
    let find = |name: &str, roles: &[&str]| extents(&tree, roles, name)
        .unwrap_or_else(|| panic!("CHAT-6: with the chat in its {where_}, expected {name:?} on screen; the accessibility tree:\n{tree}"));
    let toggle = find(&toggle_name, BUTTON);
    let new = find("New conversation", BUTTON);
    let send = find("Send", BUTTON);
    let mut header = vec![("the sidebar toggle", toggle)];
    // In the window, the header is its title bar, with the window's controls at its right end (WIN-1).
    let last = "Close";
    header.push(if where_ == "card" { ("Pop out", find("Pop out", BUTTON)) } else { ("Back to the card", find("Back to the card", BUTTON)) });
    let end = if where_ == "card" { find(last, BUTTON) } else {
        button_starting(&tree, CONTROLS[2].1).map(|(_, at)| at)
            .unwrap_or_else(|| panic!("CHAT-6, WIN-1: with the chat in its window, expected the window's close control (a button named Close…) at the right of its header; the accessibility tree:\n{tree}"))
    };
    header.push((last, end));
    let below = new[1].min(send[1]);
    for (name, at) in &header {
        assert!(at[1] + at[3] <= below,
            "CHAT-6: with the chat in its {where_}, expected the header bar above both the sidebar and the conversation; its {name} button spans y {} to {}, but the sidebar's New conversation starts at y {} and the conversation's Send at y {}",
            at[1], at[1] + at[3], new[1], send[1]);
    }
    let sidebar_right = new[0] + new[2];
    assert!(toggle[0] < sidebar_right,
        "CHAT-6: with the chat in its {where_}, expected the header bar to span the sidebar too, its sidebar toggle at the left above the sidebar; the toggle starts at x {}, right of the sidebar's New conversation (x {} to {sidebar_right})", toggle[0], new[0]);
    let end = header.last().unwrap().1;
    assert!(end[0] >= send[0],
        "CHAT-6: with the chat in its {where_}, expected the header bar to span the conversation's width, its {last} button at the right; {last} starts at x {}, left of the conversation's Send (x {})", end[0], send[0]);
    assert!(new[0] + new[2] <= send[0],
        "CHAT-6: with the chat in its {where_}, expected the sidebar on the left of the conversation, below the header; New conversation spans x {} to {}, Send starts at x {}", new[0], new[0] + new[2], send[0]);
}

/// CHAT-6
#[tokio::test]
async fn the_header_bar_spans_the_sidebar_and_the_conversation() {
    let (app, _) = open(3).await;
    header_spans_sidebar_and_conversation(&app, "card").await;
    pop_out(&app).await;
    assert!(eventually(async || shows(&app, "Back to the card").await).await,
        "WIN-2: clicked Pop out; expected a Back to the card button in the window's header; on screen: {:?}", app.on_screen().await);
    header_spans_sidebar_and_conversation(&app, "window").await;
}


/// The window's own controls in its header, by the start of their names (the maximize one may read Restore).
const CONTROLS: [(&str, &[&str]); 3] = [("minimize", &["Minimi"]), ("maximize", &["Maximi", "Restore", "Unmaximi"]), ("close", &["Close"])];

/// The first button in [tree] whose name starts with one of [starts], with its name and extents.
fn button_starting(tree: &str, starts: &[&str]) -> Option<(String, [i64; 4])> {
    tree.lines().find_map(|line| {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 || !["button", "push button"].contains(&cols[0]) { return None; }
        let name = cols[1].trim_matches(['\'', '"']);
        if !starts.iter().any(|s| name.starts_with(s)) { return None; }
        extents(tree, &[cols[0]], name).map(|at| (name.to_string(), at))
    })
}

/// WIN-1
#[tokio::test]
async fn the_windows_title_bar_is_the_chats_header() {
    let (app, _) = open(3).await;
    let window = pop_out(&app).await;
    assert!(eventually(async || shows(&app, "Back to the card").await).await,
        "WIN-2: clicked Pop out; expected a Back to the card button in the window's header; on screen: {:?}", app.on_screen().await);
    assert_eq!(window["decorated"], false,
        "WIN-1: clicked Pop out; expected the chat's header bar to be the window's title bar, so the window asks for no title bar of the window manager's own (_MOTIF_WM_HINTS decorations off, or client-side decorations); it leaves the window manager to draw one: {window}");

    // The header, left to right: sidebar toggle, title; status, Back to the card, minimize, maximize, close.
    let all_there = eventually(async || {
        let tree = ask(&app, &["tree"]).await;
        CONTROLS.iter().all(|(_, starts)| button_starting(&tree, starts).is_some())
    }).await;
    let tree = ask(&app, &["tree"]).await;
    assert!(all_there, "WIN-1: clicked Pop out; expected the window's minimize, maximize and close controls in the chat's header (buttons named Minimize, Maximize, Close); the accessibility tree:\n{tree}");
    let find = |name: &str, roles: &[&str]| extents(&tree, roles, name)
        .unwrap_or_else(|| panic!("WIN-1: with the chat in its window, expected {name:?} in its header; the accessibility tree:\n{tree}"));
    const BUTTON: &[&str] = &["button", "push button", "toggle button"];
    let toggle_name = sidebar_toggle(&app, "window").await;
    let toggle = find(&toggle_name, BUTTON);
    let back = find("Back to the card", BUTTON);
    let status = tree.lines().find_map(|line| {
        let cols: Vec<&str> = line.split('\t').collect();
        let at = extents(line, &[cols[0]], cols.get(1)?.trim_matches(['\'', '"']))?;
        (cols.get(2)? .trim_matches(['\'', '"']) == "Ready" && at[0] > toggle[0] && at[0] < back[0] && at[1] < back[1] + back[3]).then_some(at)
    }).unwrap_or_else(|| panic!("WIN-1: with the chat in its window, ready, expected its status indicator (described Ready) in the header left of Back to the card; the accessibility tree:\n{tree}"));
    assert!(extents(&tree, BUTTON, "Menu").is_none(), "CHAT-6, WIN-1: with the chat in its window, expected no menu button in its header; the accessibility tree:\n{tree}");
    let mut row = vec![(format!("the sidebar toggle ({toggle_name})"), toggle), ("the status indicator".to_string(), status),
        ("Back to the card".to_string(), back)];
    for (what, starts) in CONTROLS {
        let (name, at) = button_starting(&tree, starts).unwrap();
        row.push((format!("the {what} control ({name})"), at));
    }
    let width = place(&window)[2];
    let middle = |at: &[i64; 4]| at[1] + at[3] / 2;
    for pair in row.windows(2) {
        let ((a, at_a), (b, at_b)) = (&pair[0], &pair[1]);
        assert!(at_a[0] + at_a[2] <= at_b[0] + 1,
            "WIN-1: expected the window's header to read, left to right: sidebar toggle, title; status, Back to the card, minimize, maximize, close; {a} spans x {} to {}, but {b} starts at x {}", at_a[0], at_a[0] + at_a[2], at_b[0]);
    }
    for (name, at) in &row {
        assert!((middle(at) - middle(&back)).abs() <= back[3] && at[1] < 80,
            "WIN-1: expected {name} in the window's header, its top bar, in one row with Back to the card (y {} to {}); it spans y {} to {}", back[1], back[1] + back[3], at[1], at[1] + at[3]);
    }
    assert!(row[0].1[0] < width / 4, "WIN-1: expected the sidebar toggle at the left of the {width}-pixel-wide window's title bar; it starts at x {}", row[0].1[0]);
    let close = row.last().unwrap().1;
    assert!(close[0] + close[2] > width * 3 / 4, "WIN-1: expected the close control at the right of the {width}-pixel-wide window's title bar; it ends at x {}", close[0] + close[2]);

    // Dragging the title bar moves the window: grab it between the sidebar toggle and the status indicator.
    let before = place(&chat_window(&app).unwrap());
    let grab = [(toggle[0] + toggle[2] + status[0]) / 2, middle(&toggle)];
    let [dx, dy] = [number(40, 120), number(30, 90)];
    let out = x(&app, &["drag", &id(&window), &grab[0].to_string(), &grab[1].to_string(), &dx.to_string(), &dy.to_string()]);
    assert!(out.status.success(), "support/windows.py drag failed: {}", String::from_utf8_lossy(&out.stderr));
    let moved = |w: &Value| { let p = place(w); (p[0] - before[0] - dx).abs() <= 10 && (p[1] - before[1] - dy).abs() <= 10 && p[2..] == before[2..] };
    assert!(eventually(async || chat_window(&app).is_some_and(|w| moved(&w))).await,
        "WIN-1: dragged the window's title bar (the chat's header, at x {}, y {} in the window) by {dx}, {dy} pixels; expected the window moved by as much, from {}; it's at {}",
        grab[0], grab[1], json!(before), json!(chat_window(&app).map(|w| place(&w))));

    // Its maximize control maximizes it.
    let (maximize, _) = button_starting(&tree, CONTROLS[1].1).unwrap();
    app.click(&maximize).await;
    let [sw, sh] = screen(&app);
    assert!(eventually(async || chat_window(&app).is_some_and(|w| w["maximized"] == true && place(&w)[2..] == [sw, sh])).await,
        "WIN-1: clicked the maximize control ({maximize}) in the window's header; expected the window maximized, filling the {sw}x{sh} screen; it's {}", json!(chat_window(&app)));

    // Its minimize control minimizes it, the chat staying in the window.
    let (minimize, _) = button_starting(&tree, CONTROLS[0].1).unwrap();
    app.click(&minimize).await;
    assert!(eventually(async || chat_window(&app).is_none()).await,
        "WIN-1: clicked the minimize control ({minimize}) in the window's header; expected the window minimized (off screen); it's still shown: {}", json!(chat_window(&app)));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(dot(&app).is_none(), "WIN-3: minimized the chat's window; expected the chat still in it and the dot hidden; the dot is on screen: {}", json!(dot(&app)));
}

/// The rail's buttons (CHAT-10), top to bottom.
const RAIL: [&str; 4] = ["Conversations", "Tasks", "Agents", "Settings"];
/// The rail's button above Settings (CHAT-10), opening the logs window rather than a section.
const LOGS: &str = "Logs";
/// The detailed logs window's title (CHAT-10).
const LOGS_TITLE: &str = "Saambha logs";
/// What marks the Settings section: Harnesses, the page it opens on, is the defaults for new conversations,
/// starting with its Harness field (CHAT-21, CHAT-23).
const SETTINGS_MARK: &str = "Harness";
const ANY_BUTTON: &[&str] = &["button", "push button", "toggle button", "radio button"];

/// The states of the button named [name] and its description, or None if it's not on screen.
async fn button_states(app: &App, name: &str) -> Option<(Vec<String>, String)> {
    let out = desktop(app.pid(), &["states", name]).await;
    if !out.status.success() { return None; }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut states = Vec::new();
    let mut description = String::new();
    for line in text.lines() {
        match line.strip_prefix("description: ") { Some(d) => description = d.into(), None => states.push(line.to_string()) }
    }
    Some((states, description))
}

/// Whether the rail's button [name] is marked as the active one: checked, pressed or selected.
async fn marked_active(app: &App, name: &str) -> bool {
    button_states(app, name).await.is_some_and(|(s, _)| s.iter().any(|s| ["checked", "pressed", "selected"].contains(&s.as_str())))
}

/// Which of the rail's buttons are marked active, for messages.
async fn rail_marks(app: &App) -> Vec<(&'static str, Option<Vec<String>>)> {
    let mut marks = Vec::new();
    for name in RAIL { marks.push((name, button_states(app, name).await.map(|(s, _)| s))); }
    marks
}

/// Where the rail's buttons sit, top to bottom, checking they're all there, in order, at the far left
/// below the header; [where_] and [sidebar] (open or closed) for messages.
async fn rail_in_place(app: &App, where_: &str, sidebar: &str) -> [[i64; 4]; 4] {
    let tree = ask(app, &["tree"]).await;
    let at = RAIL.map(|name| extents(&tree, ANY_BUTTON, name)
        .unwrap_or_else(|| panic!("CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail's {name} button on screen; the accessibility tree:\n{tree}")));
    let toggle_name = sidebar_toggle(app, where_).await;
    let toggle = extents(&tree, ANY_BUTTON, &toggle_name)
        .unwrap_or_else(|| panic!("CHAT-6: with the chat in its {where_} and the sidebar {sidebar}, expected the header's sidebar toggle ({toggle_name:?}) on screen; the accessibility tree:\n{tree}"));
    // CHAT-6: the sidebar toggle aligns horizontally with the rail's icon buttons below it.
    assert!(((toggle[0] * 2 + toggle[2]) - (at[0][0] * 2 + at[0][2])).abs() <= 2,
        "CHAT-6: with the chat in its {where_} and the sidebar {sidebar}, expected the sidebar toggle to align horizontally with the rail's Conversations button; toggle is x {}..{}, Conversations is x {}..{}",
        toggle[0], toggle[0] + toggle[2], at[0][0], at[0][0] + at[0][2]);
    // CHAT-10: 9px vertical gap between the sidebar toggle and Conversations, matching consecutive rail buttons.
    let toggle_gap = at[0][1] - (toggle[1] + toggle[3]);
    assert!((toggle_gap - 9).abs() <= 1,
        "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected a 9px vertical gap between the sidebar toggle (y {}..{}) and Conversations (y {}), got {toggle_gap}",
        toggle[1], toggle[1] + toggle[3], at[0][1]);
    for i in 0..3 {
        assert!(at[i][1] + at[i][3] <= at[i + 1][1] + 2,
            "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail's buttons top to bottom {RAIL:?}; {} spans y {} to {}, {} starts at y {}", RAIL[i], at[i][1], at[i][1] + at[i][3], RAIL[i + 1], at[i + 1][1]);
        assert!((at[i][0] - at[i + 1][0]).abs() <= 8,
            "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail's buttons in one narrow column; {} starts at x {}, {} at x {}", RAIL[i], at[i][0], RAIL[i + 1], at[i + 1][0]);
        if i == 2 { continue; }
        let rail_gap = at[i + 1][1] - (at[i][1] + at[i][3]);
        assert!((rail_gap - toggle_gap).abs() <= 1,
            "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the vertical gap between {} and {} ({rail_gap}px) to match the gap from the sidebar toggle to Conversations ({toggle_gap}px)", RAIL[i], RAIL[i + 1]);
    }
    let send = extents(&tree, ANY_BUTTON, "Send")
        .unwrap_or_else(|| panic!("CHAT-10: with the chat in its {where_}, expected the conversation's Send on screen; the accessibility tree:\n{tree}"));
    let close = extents(&tree, ANY_BUTTON, "Close").or_else(|| extents(&tree, ANY_BUTTON, "Back to the card"))
        .unwrap_or_else(|| panic!("CHAT-10: with the chat in its {where_}, expected the header's Close (card) or Back to the card (window) on screen; the accessibility tree:\n{tree}"));
    assert!(close[1] + close[3] <= at[0][1],
        "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail below the header bar; the header's right-hand button spans y {} to {}, the rail's Conversations starts at y {}", close[1], close[1] + close[3], at[0][1]);
    // CHAT-10: Logs directly above Settings, in the rail's column.
    let logs = extents(&tree, ANY_BUTTON, LOGS)
        .unwrap_or_else(|| panic!("CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail's {LOGS} button on screen; the accessibility tree:\n{tree}"));
    let settings = at[3];
    let between = settings[1] - (logs[1] + logs[3]);
    assert!(between >= -1 && between <= toggle_gap + 1 && (logs[0] - settings[0]).abs() <= 8 && logs[1] > at[2][1] + at[2][3],
        "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail's {LOGS} button directly above Settings, below Agents, in the rail's column; Logs is at {logs:?}, Settings at {settings:?}, Agents at {:?} (x, y, width, height)", at[2]);
    assert!(at[0][0] + at[0][2] <= send[0],
        "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail left of the conversation; Conversations spans x {} to {}, Send starts at x {}", at[0][0], at[0][0] + at[0][2], send[0]);
    // At the far left: nothing on screen below the header starts left of it.
    let leftmost = tree.lines().filter_map(|line| {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 || ["frame", "panel", "filler", "scroll pane", "viewport", "window", "scroll bar", "separator"].contains(&cols[0]) { return None; }
        let n: Vec<i64> = cols[4].trim_matches(['(', ')']).split(',').filter_map(|n| n.trim().parse().ok()).collect();
        (n.len() == 4 && n[2] > 0 && n[1] >= at[0][1]).then(|| (n[0], format!("{} {}", cols[0], cols[1])))
    }).min_by_key(|(x, _)| *x);
    if let Some((x, what)) = leftmost {
        assert!(at[0][0] <= x,
            "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail on the far left; {what} starts at x {x}, left of the rail (x {})", at[0][0]);
    }
    at
}

/// Clicks the rail's [name] and checks the sidebar opens on its section, [name] marked active and the others not.
async fn open_section(app: &App, name: &str, where_: &str, had: &str, task: &str) {
    app.click(name).await;
    let others: Vec<&str> = RAIL.into_iter().filter(|n| *n != name).collect();
    let marked = async || {
        if !marked_active(app, name).await { return false; }
        for other in &others { if marked_active(app, other).await { return false; } }
        true
    };
    assert!(eventually(marked).await,
        "CHAT-10: with the chat in its {where_} ({had}), clicked the rail's {name}; expected {name} alone marked active (checked, pressed or selected); the rail's states: {:?}", rail_marks(app).await);
    let section = async || {
        let shown = app.on_screen().await;
        let new = shown.iter().any(|s| s == "New conversation");
        let listed = shown.iter().any(|s| s.contains(task));
        match name { "Conversations" => new, "Tasks" => !new && listed, "Agents" => !new && !listed && !shown.iter().any(|s| s == SETTINGS_MARK), _ => !new && !listed && shown.iter().any(|s| s == SETTINGS_MARK) }
    };
    let wanted = match name {
        "Conversations" => "the conversation list and New conversation".to_string(),
        "Tasks" => format!("the scheduled tasks (task {task:?}), and not New conversation"),
        "Agents" => "the named agents".into(),
        _ => format!("the Settings section (Harnesses, with its {SETTINGS_MARK:?} field), neither New conversation nor task {task:?}"),
    };
    assert!(eventually(section).await,
        "CHAT-10: with the chat in its {where_} ({had}), clicked the rail's {name}; expected the sidebar to show {wanted}; on screen: {:?}", app.on_screen().await);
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

/// Closed: no section's content shown, and no rail button marked active.
async fn sidebar_closed(app: &App, task: &str) -> bool {
    for name in RAIL { if marked_active(app, name).await { return false; } }
    let shown = app.on_screen().await;
    !shown.iter().any(|s| s == "New conversation" || s == SETTINGS_MARK || s.contains(task))
}

/// The rail, its sections, its active marks and the toggle, wherever the chat shows; [task] a task that's run.
async fn rail_works(app: &App, where_: &str, task: &str) {
    rail_in_place(app, where_, "open").await;
    assert!(eventually(async || marked_active(app, "Conversations").await && !marked_active(app, "Tasks").await && !marked_active(app, "Agents").await).await,
        "CHAT-10: opened the chat in its {where_}; expected it on Conversations, the rail's Conversations alone marked active (checked, pressed or selected); the rail's states: {:?}", rail_marks(app).await);
    assert!(app.on_screen().await.iter().any(|s| s == "New conversation"),
        "CHAT-10: opened the chat in its {where_}; expected the sidebar on Conversations (its New conversation); on screen: {:?}", app.on_screen().await);

    // Each section in a random order, then clicking the active one leaves the sidebar open on it.
    let mut order = RAIL.to_vec();
    let n = RandomState::new().hash_one(3u8) as usize;
    order.rotate_left(n % RAIL.len());
    if n % 2 == 1 { order.swap(1, 2); }
    let mut had = "the sidebar on Conversations".to_string();
    for name in &order {
        open_section(app, name, where_, &had, task).await;
        had = format!("the sidebar on {name}");
    }
    let last = *order.last().unwrap();
    open_section(app, last, where_, &format!("{had}, clicking the active {last} again"), task).await;

    // Only the header's toggle closes it.
    let toggle = sidebar_toggle(app, where_).await;
    // Once: clicking renames it (it reads Show… once the sidebar's closed), so a retry wouldn't find it.
    desktop(app.pid(), &["click", &toggle]).await;
    assert!(eventually(async || sidebar_closed(app, task).await).await,
        "CHAT-10: with the chat in its {where_} ({had}), clicked the header's sidebar toggle ({toggle:?}); expected the sidebar closed (no section shown, no rail button marked active); on screen: {:?}; the rail's states: {:?}", app.on_screen().await, rail_marks(app).await);
    rail_in_place(app, where_, "closed").await;

    // Closed, a rail button opens the sidebar on its section.
    let pick = order[0];
    open_section(app, pick, where_, "the sidebar closed", task).await;

    // The header's toggle closes it, and opens it again on the section last shown.
    let toggle = sidebar_toggle(app, where_).await;
    // Once: clicking renames it (it reads Show… once the sidebar's closed), so a retry wouldn't find it.
    desktop(app.pid(), &["click", &toggle]).await;
    assert!(eventually(async || sidebar_closed(app, task).await).await,
        "CHAT-10: with the chat in its {where_} (the sidebar on {pick}), clicked the header's sidebar toggle ({toggle:?}); expected the sidebar closed (no section shown, no rail button marked active); on screen: {:?}; the rail's states: {:?}", app.on_screen().await, rail_marks(app).await);
    rail_in_place(app, where_, "closed").await;
    let toggle = sidebar_toggle(app, where_).await;
    // Once: clicking renames it (it reads Show… once the sidebar's closed), so a retry wouldn't find it.
    desktop(app.pid(), &["click", &toggle]).await;
    let section = async || {
        let shown = app.on_screen().await;
        let new = shown.iter().any(|s| s == "New conversation");
        let listed = shown.iter().any(|s| s.contains(task));
        marked_active(app, pick).await && match pick { "Conversations" => new, "Tasks" => !new && listed, "Agents" => !new && !listed && !shown.iter().any(|s| s == SETTINGS_MARK), _ => !new && !listed && shown.iter().any(|s| s == SETTINGS_MARK) }
    };
    assert!(eventually(section).await,
        "CHAT-10: with the chat in its {where_}, closed the sidebar on {pick} with the header's toggle, then clicked the toggle ({toggle:?}) again; expected the sidebar open again on {pick}, {pick} marked active; on screen: {:?}; the rail's states: {:?}", app.on_screen().await, rail_marks(app).await);
}

/// Runs scheduled task [task]; what was sent, for messages.
async fn run_task(app: &App, task: &str) -> String {
    let body = json!({"text": format!("{} {}", word(), word()), "speak": "none", "task": task});
    let sent = format!("POST /command {body}");
    let (status, reply) = app.device(HERE, None).post("/command", Some(body)).await;
    assert_eq!(status, reqwest::StatusCode::OK, "CHAT-10: ran a scheduled task, {sent}; expected 200, got {status} {reply}");
    sent
}

/// CHAT-10
#[tokio::test]
async fn the_rail_picks_the_sidebars_section_in_the_card_and_the_window() {
    let session = format!("conversation-{}", word());
    let (history, _) = conversation(&session, 3);
    let app = App::start_with_wm("claude", &[("OPEN_CONVERSATION", &session)], &history).await;
    assert!(eventually(async || shows(&app, "Pop out").await).await, "WIN-1: opened the chat in its card; expected its Pop out; on screen: {:?}", app.on_screen().await);
    let task = format!("task-{}", word());
    run_task(&app, &task).await;
    rail_works(&app, "card", &task).await;
    // The window opens as the chat does, on Conversations: start it afresh, on the same files.
    let app = app.restart(&[("OPEN_CONVERSATION", &session)]).await;
    assert!(eventually(async || shows(&app, "Pop out").await).await, "WIN-1: restarted; expected the chat's Pop out; on screen: {:?}", app.on_screen().await);
    pop_out(&app).await;
    assert!(eventually(async || shows(&app, "Back to the card").await).await,
        "WIN-2: clicked Pop out; expected a Back to the card button in the window's header; on screen: {:?}", app.on_screen().await);
    rail_works(&app, "window", &task).await;
}

/// The shown logs windows.
fn logs_windows(app: &App) -> Vec<Value> {
    windows(app).into_iter().filter(|w| w["title"] == LOGS_TITLE).collect()
}

/// What's marked active in the rail and whether each section's content shows, for comparing before and after.
async fn sidebar_state(app: &App, task: &str) -> (Vec<(&'static str, bool)>, bool, bool, bool) {
    let mut marks = Vec::new();
    for name in RAIL { marks.push((name, marked_active(app, name).await)); }
    let shown = app.on_screen().await;
    (marks, shown.iter().any(|s| s == "New conversation"), shown.iter().any(|s| s.contains(task)), shown.iter().any(|s| s == SETTINGS_MARK))
}

/// CHAT-10
#[tokio::test]
async fn the_rails_logs_button_opens_the_logs_window_leaving_the_sidebar_be() {
    let (app, _) = open(2).await;
    let task = format!("task-{}", word());
    run_task(&app, &task).await;
    let (states, _) = button_states(&app, LOGS).await
        .unwrap_or_else(|| panic!("CHAT-10: opened the chat in its card; expected a button named {LOGS} in the rail"));
    // Its tooltip isn't checked: the toolkit doesn't expose tooltips to the accessibility tree (Settings' shows none either).
    assert!(states.iter().any(|s| s == "focusable"), "CHAT-10: expected the rail's {LOGS} button keyboard-activatable (focusable); its states: {states:?}");
    assert!(logs_windows(&app).is_empty(), "test setup: opened the chat; expected no {LOGS_TITLE:?} window yet; windows: {}", json!(windows(&app)));

    // On a section other than Conversations, so that a change would show.
    let section = ["Tasks", "Agents", "Settings"][RandomState::new().hash_one(5u8) as usize % 3];
    open_section(&app, section, "card", "the sidebar on Conversations", &task).await;
    let before = sidebar_state(&app, &task).await;
    app.click(LOGS).await;
    let did = format!("with the chat in its card and the sidebar on {section}, clicked the rail's {LOGS}");
    assert!(eventually(async || logs_windows(&app).len() == 1).await,
        "CHAT-10: {did}; expected one window titled {LOGS_TITLE:?}; windows: {}", json!(windows(&app)));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let after = sidebar_state(&app, &task).await;
    assert_eq!(after, before, "CHAT-10: {did}; expected neither the sidebar nor its section changed (rail marks, then whether Conversations', Tasks' and Settings' content show)");

    app.click(LOGS).await;
    let did = format!("{did} twice");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(logs_windows(&app).len(), 1, "CHAT-10: {did}; expected the open {LOGS_TITLE:?} window brought to the front, not a second one; windows: {}", json!(windows(&app)));
    let after = sidebar_state(&app, &task).await;
    assert_eq!(after, before, "CHAT-10: {did}; expected neither the sidebar nor its section changed");
}

/// What the Tasks button shows, besides its states: its description.
async fn tasks_button(app: &App) -> Option<(Vec<String>, String)> {
    button_states(app, "Tasks").await
}

/// Checks the Tasks button gets a dot once a task has run (something unread), and loses it once read.
async fn tasks_dot(app: &App, where_: &str) {
    let before = tasks_button(app).await;
    assert!(before.is_some(), "CHAT-10: with the chat in its {where_}, expected the rail's Tasks button; on screen: {:?}", app.on_screen().await);
    let task = format!("task-{}", word());
    let sent = run_task(app, &task).await;
    let carries = async || tasks_button(app).await.is_some_and(|(_, d)| d.to_lowercase().contains("unread"));
    assert!(eventually(carries).await,
        "CHAT-10: with the chat in its {where_}, the rail's Tasks button {before:?} (states, description); ran a scheduled task, {sent}; expected the Tasks button to carry a dot (its accessible description telling of something unread); it's {:?}", tasks_button(app).await);
    if !marked_active(app, "Tasks").await { app.click("Tasks").await; }
    assert!(eventually(async || marked_active(app, "Tasks").await && app.on_screen().await.iter().any(|s| s.contains(&task))).await,
        "CHAT-10: with the chat in its {where_}, task {task:?} ran ({sent}); opened the Tasks section; expected it listed there; on screen: {:?}", app.on_screen().await);
    // Let the sidebar settle where it'll stay before clicking it with the mouse.
    tokio::time::sleep(Duration::from_millis(700)).await;
    app.pick(&task).await;
    assert!(eventually(async || !carries().await).await,
        "CHAT-10: with the chat in its {where_}, a task {task:?} ran ({sent}), its Tasks dot shown; opened the Tasks section and picked {task:?} so nothing is unread; expected the dot gone; the Tasks button is {:?}", tasks_button(app).await);
}

/// CHAT-10
#[tokio::test]
async fn the_tasks_button_carries_a_dot_while_a_task_has_something_unread() {
    let (app, _) = open(3).await;
    tasks_dot(&app, "card").await;
    pop_out(&app).await;
    assert!(eventually(async || shows(&app, "Back to the card").await).await,
        "WIN-2: clicked Pop out; expected a Back to the card button in the window's header; on screen: {:?}", app.on_screen().await);
    tasks_dot(&app, "window").await;
}
