//! Installing a harness from Settings' Harnesses page (HARN-1, CHAT-22), from the desktop, in one app with claude,
//! agy and codex all missing: Install shows the exact command under the readiness line with Run and Cancel, and
//! Cancel leaves everything as it was; Run (SAAMBHA_CLAUDE_INSTALL and SAAMBHA_AGY_INSTALL set to stand-in
//! installers, so nothing goes to the network) shows the command's latest output line, then checks the harness
//! again in place, or says it failed with the last error line and offers Install again. Codex keeps its
//! built-in command, which is shown but never run. Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use support::word;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use support::{App, desktop, fake, nodes, prepare_work};

const BUTTONS: [&str; 4] = ["button", "push button", "toggle button", "radio button"];
/// What installing for this account only rules out (HARN-1).
const FORBIDDEN: [&str; 4] = ["sudo", "pkexec", "npm", "node"];

async fn active(app: &App, segment: &str) -> bool {
    let out = desktop(app.pid(), &["states", segment]).await;
    String::from_utf8_lossy(&out.stdout).lines().any(|s| matches!(s, "pressed" | "checked" | "selected"))
}

async fn not_installed_line(app: &App) -> bool {
    app.on_screen().await.iter().any(|s| s.to_lowercase().contains("not installed"))
}

async fn shows_button(app: &App, name: &str) -> bool {
    nodes(app).await.iter().any(|n| n.name == name && BUTTONS.contains(&n.role.as_str()))
}

async fn expect(app: &App, condition: impl AsyncFn() -> bool, message: String) {
    if app.until(&message, condition).await { return; }
    panic!("{message}; on screen: {:?}", app.on_screen().await);
}

/// Every file under the home (and its size), but the app's own logs, state and history, which change as it runs.
fn files(home: &Path) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    let mut todo = vec![home.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(home).unwrap().to_string_lossy().into_owned();
            if rel.starts_with("state") || rel.starts_with(".local/share/saambha") || rel.contains("saambha.log") || rel.contains("history") || rel.starts_with(".cache") { continue; }
            if p.is_dir() { todo.push(p); } else { out.insert(rel, e.metadata().map(|m| m.len()).unwrap_or(0)); }
        }
    }
    out
}

/// Writes an executable stand-in installer at [path] running [body] (sh).
fn installer(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Picks [harness] (not installed) and expects its line with Install.
async fn pick_missing(app: &App, harness: &str, did: &str) {
    app.click(harness).await;
    expect(app, async || active(app, harness).await && not_installed_line(app).await && shows_button(app, "Install").await,
        format!("CHAT-22: {did}, then picked {harness}; expected it selected, with the line saying it's not installed and Install")).await;
}

/// Clicks Install for the selected [harness] and expects its command shown with Run and Cancel, needing no
/// administrator, npm or Node.js, and nothing written yet. Returns the command shown.
async fn install(app: &App, harness: &str, home: &Path, did: &str) -> String {
    let before_screen = app.on_screen().await;
    let before_files = files(home);
    app.click("Install").await;
    let did = format!("{did}; picked {harness} and clicked Install");
    expect(app, async || shows_button(app, "Run").await && shows_button(app, "Cancel").await,
        format!("HARN-1: {did}; expected the command it will run shown with Run and Cancel")).await;
    let shown = app.on_screen().await;
    let command = shown.iter().filter(|s| !before_screen.contains(s) && !matches!(s.as_str(), "Run" | "Cancel"))
        .max_by_key(|s| s.len()).cloned();
    let Some(command) = command else {
        panic!("HARN-1: {did}; expected the exact command it will run shown under the line; nothing new besides Run and Cancel: {shown:?}");
    };
    for word in FORBIDDEN {
        assert!(!command.split(|c: char| !c.is_alphanumeric()).any(|w| w == word),
            "HARN-1: {did}; expected a command for this account only (no administrator prompt, npm or Node.js); it shows {command:?}, using {word:?}");
    }
    assert_eq!(files(home), before_files, "HARN-1: {did}; expected nothing installed or written before Run");
    command
}

/// Clicks Cancel and expects everything as it was for [harness].
async fn cancel(app: &App, harness: &str, command: &str, home: &Path, did: &str) {
    let before_files = files(home);
    app.click("Cancel").await;
    let did = format!("{did}; picked {harness}, clicked Install, then Cancel");
    expect(app, async || !shows_button(app, "Run").await && !shows_button(app, "Cancel").await
        && !app.on_screen().await.iter().any(|s| s == command) && not_installed_line(app).await && shows_button(app, "Install").await
        && active(app, harness).await,
        format!("HARN-1: {did}; expected everything as it was: the command {command:?}, Run and Cancel gone, {harness} still selected and not installed, with Install")).await;
    assert_eq!(files(home), before_files, "HARN-1: {did}; expected nothing installed or written in the home");
}

/// HARN-1, CHAT-22: with claude, agy and codex all missing, each one's Install shows its command with Run and
/// Cancel, and Cancel leaves everything as it was; codex's built-in command fetches the standalone binary from
/// OpenAI's releases into ~/.local/bin; a SAAMBHA_*_INSTALL setting is the command shown and run; Run shows
/// the latest output line, and on success checks the harness again in place (claude), or on failure says so
/// with the last error line and offers Install again (agy).
#[tokio::test]
async fn install_shows_its_command_cancel_leaves_it_and_run_installs_or_reports_failure() {
    let work = prepare_work(&[]);
    let home = work.path().to_path_buf();
    let path = |name: &str| home.join(name).to_string_lossy().into_owned();

    // claude's stand-in installer: each step waits for the test to have seen the line before (a file it writes),
    // so no line can pass unseen; then installs a ready claude at SAAMBHA_CLAUDE_BIN.
    let (first, second) = (format!("fetching {}", word()), format!("unpacking {}", word()));
    let claude_bin = path("no-claude");
    let claude_installer = path(&format!("install-claude-{}", word()));
    installer(Path::new(&claude_installer), &format!(
        "echo '{first}'\nwhile [ ! -e '{claude_bin}.seen1' ]; do sleep 0.2; done\necho '{second}'\nwhile [ ! -e '{claude_bin}.seen2' ]; do sleep 0.2; done\ncp '{}' '{claude_bin}'\nchmod +x '{claude_bin}'\nexit 0",
        fake("claude")));
    // agy's: writes two error lines and fails.
    let (early, last) = (format!("warning {}", word()), format!("error {}", word()));
    let agy_bin = path("no-agy");
    let agy_installer = path(&format!("install-agy-{}", word()));
    installer(Path::new(&agy_installer), &format!("echo 'downloading {}'\necho '{early}' >&2\nsleep 1\necho '{last}' >&2\nexit 3", word()));

    let app = App::start_with_files(work, "claude", &[("CLAUDE_BIN", &claude_bin), ("AGY_BIN", &agy_bin),
        ("CLAUDE_INSTALL", &claude_installer), ("AGY_INSTALL", &agy_installer)]).await;
    app.click_dot().await;
    app.click("Settings").await;
    let did = format!("claude, agy and codex not installed, SAAMBHA_CLAUDE_INSTALL={claude_installer:?}, SAAMBHA_AGY_INSTALL={agy_installer:?}, no SAAMBHA_CODEX_INSTALL; opened Settings' Harnesses");

    // codex: the built-in command, then Cancel.
    pick_missing(&app, "codex", &did).await;
    let command = install(&app, "codex", &home, &did).await;
    assert!(command.contains(".local/bin") && command.to_lowercase().contains("openai"),
        "HARN-1: {did}; picked codex and clicked Install; expected the command to fetch the standalone codex binary from OpenAI's releases into ~/.local/bin; it shows {command:?}");
    cancel(&app, "codex", &command, &home, &did).await;

    // agy: its setting's command, Cancel, then Install again and Run, which fails.
    pick_missing(&app, "agy", &did).await;
    let command = install(&app, "agy", &home, &did).await;
    assert!(command.contains(&agy_installer), "HARN-1: {did}; picked agy and clicked Install; expected SAAMBHA_AGY_INSTALL's command {agy_installer:?} shown in place of the built-in one; it shows {command:?}");
    cancel(&app, "agy", &command, &home, &did).await;
    install(&app, "agy", &home, &did).await;
    app.click("Run").await;
    let ran = format!("{did}; picked agy, clicked Install, then Run (the installer writes {early:?} then {last:?} to its errors and exits 3)");
    expect(&app, async || {
        let shown = app.on_screen().await;
        shown.iter().any(|s| s.to_lowercase().contains("fail")) && shown.iter().any(|s| s.contains(&last))
            && shows_button(&app, "Install").await && !shows_button(&app, "Run").await && active(&app, "agy").await
    }, format!("HARN-1: {ran}; expected the line to say it failed, with its last error line {last:?}, and Install offered again")).await;
    assert!(!Path::new(&agy_bin).exists(), "HARN-1: {ran}; expected nothing installed");

    // claude: its setting's command, Cancel, then Install again and Run, which succeeds.
    pick_missing(&app, "claude", &did).await;
    let command = install(&app, "claude", &home, &did).await;
    assert!(command.contains(&claude_installer), "HARN-1: {did}; picked claude and clicked Install; expected SAAMBHA_CLAUDE_INSTALL's command {claude_installer:?} shown in place of the built-in one; it shows {command:?}");
    cancel(&app, "claude", &command, &home, &did).await;
    install(&app, "claude", &home, &did).await;
    app.click("Run").await;
    let ran = format!("{did}; picked claude, clicked Install, then Run (the installer prints {first:?}, then {second:?}, then installs a ready claude at SAAMBHA_CLAUDE_BIN and succeeds)");
    expect(&app, async || app.on_screen().await.iter().any(|s| s.contains(&first)),
        format!("HARN-1: {ran}; expected its latest output line {first:?} shown while it runs")).await;
    std::fs::write(format!("{claude_bin}.seen1"), "").unwrap();
    expect(&app, async || { let shown = app.on_screen().await;
        shown.iter().any(|s| s.contains(&second)) && !shown.iter().any(|s| s.contains(&first)) },
        format!("HARN-1: {ran}; expected the latest output line {second:?} shown in place of {first:?}")).await;
    std::fs::write(format!("{claude_bin}.seen2"), "").unwrap();
    expect(&app, async || !not_installed_line(&app).await && !shows_button(&app, "Install").await && !shows_button(&app, "Run").await
        && active(&app, "claude").await && app.on_screen().await.iter().any(|s| s == "Model"),
        format!("HARN-1, CHAT-22: {ran}; expected claude checked again in place once it succeeded: ready, its line and Install gone, still selected on Harnesses")).await;
}

/// HARN-1: Run installs for this account even when the user goes back to Conversations.
#[tokio::test]
async fn settings_install_finishes_away_from_settings() {
    let work = prepare_work(&[]);
    let home = work.path().to_owned();
    let bin = home.join(word());
    let script = home.join(word());
    let release = home.join(word());
    let line = word();
    installer(&script, &format!(
        "echo '{line}'\nfor i in $(seq 100); do\n if [ -e '{}' ]; then exec cp '{}' '{}'; fi\n sleep 0.2\ndone\nexit 1",
        release.display(), fake("claude"), bin.display()));
    let app = App::start_with_files(work, "claude", &[("CLAUDE_BIN", bin.to_str().unwrap()),
        ("CLAUDE_INSTALL", script.to_str().unwrap())]).await;
    app.click_dot().await;
    app.click("Settings").await;
    let did = "opened Settings with Claude Code missing";
    pick_missing(&app, "claude", did).await;
    install(&app, "claude", &home, did).await;
    app.click("Run").await;
    expect(&app, async || app.on_screen().await.iter().any(|s| s.contains(&line)),
        format!("HARN-1: {did}; clicked Install then Run; expected installer output {line:?}")).await;
    app.click("Conversations").await;
    expect(&app, async || !app.on_screen().await.contains(&"Harnesses & models".into()),
        format!("CHAT-21: {did}; clicked Conversations while installing; expected to leave Settings")).await;
    std::fs::write(&release, "").unwrap();
    expect(&app, async || bin.is_file(),
        format!("HARN-1: {did}; ran installer, left Settings and let it finish; expected Claude Code installed at {bin:?}, missing")).await;
}
