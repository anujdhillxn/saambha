//! Settings' Harnesses page (CHAT-21, CHAT-22, AGENT-4), from the desktop: the page it opens on, its
//! Defaults for new conversations above the provider rows, and the rows' switches, read and flipped
//! through the accessibility tree, against the default harness choices beside them, across a restart.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use support::{App, desktop, eventually, named, nodes};

const DEFAULTS: &str = "Defaults for new conversations";
const PAGES: [&str; 5] = ["Harnesses", "Voice", "Desktop", "Advanced", "About"];
const ROWS: [&str; 4] = ["Codex CLI", "Claude Code", "Antigravity CLI", "Local model (Ollama)"];
const BUTTONS: [&str; 3] = ["button", "push button", "toggle button"];

/// What a row's on/off switch (named as the row) shows.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Switch { On, Off, Locked }

/// The switch named [row]: on, off, or on and not changeable (Locked); None if there's none.
async fn switch(app: &App, row: &str) -> Option<Switch> {
    let out = desktop(app.pid(), &["switch", row]).await;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let disabled = text.lines().any(|l| l == "disabled");
    out.status.success().then(|| match (text.lines().next(), disabled) {
        (Some("on"), true) => Switch::Locked,
        (Some("on"), false) => Switch::On,
        _ => Switch::Off,
    })
}

/// Flips the switch named [row] once it's there and changeable.
async fn flip(app: &App, row: &str, did: &str) {
    assert!(eventually(async || matches!(switch(app, row).await, Some(Switch::On | Switch::Off))).await,
        "CHAT-22: {did}; expected {row:?}'s switch on Harnesses, changeable; it's {:?}", switch(app, row).await);
    assert!(desktop(app.pid(), &["switch", row, "click"]).await.status.success(),
        "CHAT-22: {did}; {row:?}'s switch refused a click");
}

/// Whether the harness segment [segment] is offered under Defaults.
async fn offered(app: &App, segment: &str) -> bool {
    desktop(app.pid(), &["states", segment]).await.status.success()
}

/// Whether the harness segment [segment] is the active one.
async fn active(app: &App, segment: &str) -> bool {
    let out = desktop(app.pid(), &["states", segment]).await;
    String::from_utf8_lossy(&out.stdout).lines().any(|s| matches!(s, "pressed" | "checked" | "selected"))
}

async fn harnesses_selected(app: &App) -> bool {
    let out = desktop(app.pid(), &["item", "Harnesses"]).await;
    String::from_utf8_lossy(&out.stdout).lines().any(|l| l == "state: selected")
}

/// Waits until [condition] holds, failing with [message] and what the switches and segments show.
async fn expect(app: &App, condition: impl AsyncFn() -> bool, message: String) {
    if app.until(&message, condition).await { return; }
    let mut seen = Vec::new();
    for row in ROWS { seen.push(format!("{row}: {:?}", switch(app, row).await)); }
    for segment in ["claude", "agy", "builtin"] {
        seen.push(format!("{segment}: {}", if !offered(app, segment).await { "not offered" } else if active(app, segment).await { "active" } else { "offered" }));
    }
    panic!("{message}; switches and segments: {seen:?}");
}

/// Clicks [row]'s switch while it's locked as the default's, and checks it stays on and offered.
async fn stays_on(app: &App, row: &str, segment: &str, did: &str) {
    let _ = desktop(app.pid(), &["switch", row, "click"]).await;
    expect(app, async || switch(app, row).await == Some(Switch::Locked) && offered(app, segment).await,
        format!("CHAT-22: {did}, then clicked {row}'s switch; expected it still on and unchangeable, {segment} still offered (the default harness cannot be switched off)")).await;
}

/// CHAT-21, CHAT-22, AGENT-4: Settings opens on Harnesses, its defaults above a row per harness; the switches
/// and the default choices reflect each other in place, the default's switch can't go off, and a switch holds
/// across a restart.
#[tokio::test]
async fn harnesses_page_shows_defaults_and_provider_switches_that_track_each_other() {
    let app = App::start("claude", &[], &[]).await;
    app.click_dot().await;
    app.click("Settings").await;
    let did = "SAAMBHA_HARNESS=claude, no Codex CLI installed; opened Settings for the first time";
    expect(&app, async || {
        let shown = app.on_screen().await;
        shown.iter().any(|s| s == DEFAULTS) && ROWS.iter().all(|r| shown.iter().any(|s| s == r)) && harnesses_selected(&app).await
    }, format!("CHAT-21, CHAT-22: {did}; expected Harnesses highlighted in the list, showing {DEFAULTS:?} and the rows {ROWS:?}; on screen: {:?}", app.on_screen().await)).await;

    let tree = nodes(&app).await;
    for page in PAGES {
        assert!(tree.iter().any(|n| n.name == page && !BUTTONS.contains(&n.role.as_str())),
            "CHAT-21: {did}; expected {page:?} listed as a row, not a button; tree: {tree:?}");
    }
    let heading = named(&tree, DEFAULTS, &[]).expect("the Defaults heading was on screen");
    for row in ROWS {
        assert!(tree.iter().any(|n| n.name == row && n.at[1] >= heading.bottom()),
            "CHAT-21: {did}; expected the {row:?} row below {DEFAULTS:?} (at {:?}); found {:?}",
            heading.at, tree.iter().filter(|n| n.name == row).collect::<Vec<_>>());
    }
    let codex = named(&tree, "Codex CLI", &[]).unwrap();
    let claude = named(&tree, "Claude Code", &[]).unwrap();
    let codex_row = tree.iter().find(|p| p.role == "panel" && p.holds(codex) && !p.holds(claude));
    assert!(codex_row.is_some_and(|r| tree.iter().any(|n| n.name == "Install" && r.holds(n))),
        "CHAT-22: {did}; expected Install on the Codex CLI row, as it isn't installed; tree: {tree:?}");
    let shown = app.on_screen().await;
    for no in ["Save", "Continue", "Skip", "Test connection"] {
        assert!(!shown.iter().any(|s| s == no), "CHAT-22: {did}; expected no {no:?} on Harnesses; on screen: {shown:?}");
    }
    for row in ROWS {
        assert!(switch(&app, row).await.is_some(), "CHAT-22: {did}; expected an on/off switch on the {row:?} row");
    }

    // claude is the default: its switch is on and locked; agy's is on and changeable.
    expect(&app, async || active(&app, "claude").await && offered(&app, "agy").await
        && switch(&app, "Claude Code").await == Some(Switch::Locked) && switch(&app, "Antigravity CLI").await == Some(Switch::On),
        format!("AGENT-4, CHAT-22: {did}; expected claude the active default with Claude Code's switch on and unchangeable, and agy offered with Antigravity CLI's switch on")).await;
    stays_on(&app, "Claude Code", "claude", "with claude the default harness").await;

    // Switching agy off takes it out of the default choices at once, on the same page.
    flip(&app, "Antigravity CLI", "with claude the default, switching Antigravity CLI off").await;
    expect(&app, async || switch(&app, "Antigravity CLI").await == Some(Switch::Off) && !offered(&app, "agy").await && harnesses_selected(&app).await,
        "CHAT-22: switched Antigravity CLI off on Harnesses; expected its switch off and agy gone from the defaults' choices without leaving Harnesses".into()).await;

    // It's saved as made: after a restart Settings opens on Harnesses again, agy still off.
    let app = app.restart(&[]).await;
    app.click_dot().await;
    app.click("Settings").await;
    expect(&app, async || harnesses_selected(&app).await && switch(&app, "Antigravity CLI").await == Some(Switch::Off)
        && !offered(&app, "agy").await && switch(&app, "Claude Code").await == Some(Switch::Locked),
        "CHAT-21, CHAT-22: switched Antigravity CLI off on Harnesses, then restarted and opened Settings; expected Harnesses again, Antigravity CLI's switch still off, no agy choice, Claude Code still the locked default".into()).await;

    // Switching it back on offers it again at once.
    flip(&app, "Antigravity CLI", "after the restart, switching Antigravity CLI back on").await;
    expect(&app, async || switch(&app, "Antigravity CLI").await == Some(Switch::On) && offered(&app, "agy").await,
        "CHAT-22: switched Antigravity CLI back on; expected its switch on and agy offered among the defaults' choices at once".into()).await;

    // Picking agy as the default moves the lock from Claude Code to Antigravity CLI at once.
    app.click("agy").await;
    let did = "picked agy as the default harness under Defaults";
    expect(&app, async || active(&app, "agy").await && !active(&app, "claude").await
        && switch(&app, "Antigravity CLI").await == Some(Switch::Locked) && switch(&app, "Claude Code").await == Some(Switch::On),
        format!("AGENT-4, CHAT-22: {did}; expected agy the active segment, Antigravity CLI's switch on and unchangeable, Claude Code's on and changeable, without leaving the page")).await;
    stays_on(&app, "Antigravity CLI", "agy", did).await;

    // Now claude can go off, leaving the default choices at once.
    flip(&app, "Claude Code", &format!("{did}, switching Claude Code off")).await;
    expect(&app, async || switch(&app, "Claude Code").await == Some(Switch::Off) && !offered(&app, "claude").await && active(&app, "agy").await,
        format!("CHAT-22: {did}, then switched Claude Code off; expected its switch off, claude gone from the defaults' choices and agy still the default")).await;
}
