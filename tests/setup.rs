//! The first-run wizard's installs (SETUP-4, SETUP-6, SETUP-9, DIST-1, HARN-1, CHAT-22), from the desktop: a fresh
//! home (no preferences, no history, SAAMBHA_HARNESS unset) opens setup; on *Choose AI* a missing hosted CLI can
//! still be selected and its *Install* shows the command (a stand-in installer via SAAMBHA_CLAUDE_INSTALL, so
//! nothing goes to the network) with *Run* and *Cancel*, then installs and checks it again in place; on *Voice*
//! with speech missing it shows the note, the selectable command and *Check again*, finds speech once it's there,
//! and *Skip* goes on; Settings → *Voice* shows the same command and *Check again*. Needs a desktop session (or
//! xvfb-run) with its accessibility bus.

mod support;

use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use support::{App, desktop, eventually, fake, nodes, prepare_work};

const BUTTONS: [&str; 4] = ["button", "push button", "toggle button", "radio button"];
/// What installing for this account only rules out (HARN-1, DIST-1).
const FORBIDDEN: [&str; 4] = ["sudo", "pkexec", "npm", "node"];

/// A fresh word, so nothing can be special-cased to pass.
fn word(seed: u8) -> String {
    let mut n = RandomState::new().hash_one(seed);
    (0..8).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

async fn states(app: &App, name: &str) -> Vec<String> {
    let out = desktop(app.pid(), &["states", name]).await;
    String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
}

async fn checked(app: &App, name: &str) -> bool {
    states(app, name).await.iter().any(|s| matches!(s.as_str(), "checked" | "pressed" | "selected"))
}

async fn shows_button(app: &App, name: &str) -> bool {
    nodes(app).await.iter().any(|n| n.name == name && BUTTONS.contains(&n.role.as_str()))
}

async fn not_installed(app: &App) -> bool {
    app.on_screen().await.iter().any(|s| s.to_lowercase().contains("not installed"))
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

fn executable(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Settings making this a first launch (SETUP-9): SAAMBHA_HARNESS unset (given empty), with [extra].
fn first_run<'a>(extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut all = vec![("HARNESS", "")];
    all.extend_from_slice(extra);
    all
}

/// Expects setup to open on a first launch and goes on to *Choose AI* (past DIST-2's *Set up Saambha*, if shown).
async fn open_choose_ai(app: &App, did: &str) {
    expect(app, async || shows_button(app, "Set up Saambha").await || app.on_screen().await.iter().any(|s| s == "Claude Code"),
        format!("SETUP-9, SETUP-1: {did}; expected setup to open (no preferences, no history, SAAMBHA_HARNESS unset)")).await;
    if shows_button(app, "Set up Saambha").await {
        app.click("Set up Saambha").await;
    }
    expect(app, async || app.on_screen().await.iter().any(|s| s == "Claude Code"),
        format!("SETUP-2: {did}; expected Choose AI with Claude Code")).await;
}

/// SETUP-4, HARN-1, DIST-1, SETUP-9: on a first launch with claude missing, Claude Code can still be selected and
/// offers Install; Install shows SAAMBHA_CLAUDE_INSTALL's command with Run and Cancel (no administrator, npm or
/// Node.js); Cancel leaves everything as it was; Run installs it and it's checked again in place, no restart.
#[tokio::test]
async fn choose_ai_installs_a_missing_hosted_cli_in_place() {
    let work = prepare_work(&[]);
    let home = work.path().to_path_buf();
    let claude_bin = home.join(format!("no-claude-{}", word(1))).to_string_lossy().into_owned();
    let installer = home.join(format!("install-claude-{}", word(2))).to_string_lossy().into_owned();
    let line = format!("fetching {}", word(3));
    executable(Path::new(&installer), &format!("#!/bin/sh\necho '{line}'\nsleep 1\ncp '{}' '{claude_bin}'\nchmod +x '{claude_bin}'\nexit 0\n", fake("setup-cli")));

    let app = App::start_with_files(work, "claude", &first_run(&[("CLAUDE_BIN", &claude_bin), ("CLAUDE_INSTALL", &installer)])).await;
    let did = format!("first launch (fresh home, SAAMBHA_HARNESS unset), claude not installed at SAAMBHA_CLAUDE_BIN, SAAMBHA_CLAUDE_INSTALL={installer:?}");
    open_choose_ai(&app, &did).await;

    app.click("Claude Code").await;
    let did = format!("{did}; on Choose AI, selected Claude Code");
    expect(&app, async || checked(&app, "Claude Code").await && not_installed(&app).await && shows_button(&app, "Install").await,
        format!("SETUP-4: {did}; expected the missing harness selected, saying it's not installed, with Install")).await;

    let before_screen = app.on_screen().await;
    let before_files = files(&home);
    app.click("Install").await;
    let clicked = format!("{did}, clicked Install");
    expect(&app, async || shows_button(&app, "Run").await && shows_button(&app, "Cancel").await,
        format!("SETUP-4, HARN-1: {clicked}; expected the command it will run shown with Run and Cancel")).await;
    let shown = app.on_screen().await;
    let command = shown.iter().filter(|s| !before_screen.contains(s) && !matches!(s.as_str(), "Run" | "Cancel"))
        .max_by_key(|s| s.len()).cloned().unwrap_or_default();
    assert!(command.contains(&installer),
        "SETUP-4, HARN-1: {clicked}; expected SAAMBHA_CLAUDE_INSTALL's command {installer:?} shown; new on screen: {command:?} (all: {shown:?})");
    for w in FORBIDDEN {
        assert!(!command.split(|c: char| !c.is_alphanumeric()).any(|x| x == w),
            "DIST-1, HARN-1: {clicked}; expected a command for this account only (no administrator prompt, npm or Node.js); it shows {command:?}, using {w:?}");
    }
    assert_eq!(files(&home), before_files, "HARN-1: {clicked}; expected nothing installed or written before Run");

    app.click("Cancel").await;
    let cancelled = format!("{clicked}, then Cancel");
    expect(&app, async || !shows_button(&app, "Run").await && !app.on_screen().await.contains(&command)
        && shows_button(&app, "Install").await && not_installed(&app).await && checked(&app, "Claude Code").await,
        format!("SETUP-4, HARN-1: {cancelled}; expected everything as it was: command, Run and Cancel gone, Claude Code still selected and not installed, with Install")).await;
    assert_eq!(files(&home), before_files, "HARN-1: {cancelled}; expected nothing installed or written");

    app.click("Install").await;
    expect(&app, async || shows_button(&app, "Run").await, format!("SETUP-4: {cancelled}; clicked Install again; expected Run")).await;
    app.click("Run").await;
    let ran = format!("{cancelled}; Install again, then Run (the installer prints {line:?}, installs claude and succeeds)");
    expect(&app, async || app.on_screen().await.iter().any(|s| s.contains(&line)),
        format!("HARN-1: {ran}; expected its latest output line {line:?} shown while it runs")).await;
    let pid = app.pid();
    expect(&app, async || Path::new(&claude_bin).exists() && !not_installed(&app).await && !shows_button(&app, "Install").await
        && !shows_button(&app, "Run").await && checked(&app, "Claude Code").await,
        format!("SETUP-4: {ran}; expected Claude Code checked again in place: no longer 'not installed', Install gone, still selected")).await;
    assert_eq!(app.pid(), pid, "SETUP-4: {ran}; expected no restart");
}

/// Goes from Choose AI to Voice: Claude Code (installed and signed in) selected, tested Ready, Continue.
async fn on_to_voice(app: &App, did: &str) {
    app.click("Claude Code").await;
    app.click("Test connection").await;
    expect(app, async || app.on_screen().await.iter().any(|s| s.contains("Ready")),
        format!("SETUP-5: {did}; selected Claude Code (installed, signed in) and clicked Test connection; expected Ready")).await;
    app.click("Continue").await;
    expect(app, async || shows_button(app, "Skip").await,
        format!("SETUP-11, SETUP-6: {did}; Claude Code ready, clicked Continue; expected Voice with Skip")).await;
}

/// The speech note and command on screen, if shown: the note saying they're built from source with a compiler,
/// and the command (the shown text, besides the note, naming something to run, selectable).
async fn speech_missing(app: &App, note_before: &[String]) -> Option<String> {
    let shown = app.on_screen().await;
    let has_note = shown.iter().any(|s| { let s = s.to_lowercase(); s.contains("source") && s.contains("compiler") });
    if !has_note || !shows_button(app, "Check again").await { return None; }
    for s in shown.iter().filter(|s| !note_before.contains(s)) {
        let l = s.to_lowercase();
        if l.contains("source") && l.contains("compiler") { continue; }
        if s.contains(' ') && states(app, s).await.iter().any(|st| matches!(st.as_str(), "selectable" | "focusable" | "editable")) {
            return Some(s.clone());
        }
    }
    None
}

/// SETUP-6, SETUP-9: on a first launch with no speech tools or models, Voice says they're built from source and
/// need a compiler, shows the installing command (selectable, to copy) with Check again; Check again with them
/// still missing keeps it; once they're there, Check again finds them and enables the tests without a restart;
/// Skip goes on to Desktop. Settings → Voice, with speech missing, shows the same command and Check again.
#[tokio::test]
async fn voice_shows_the_speech_command_check_again_and_skip() {
    let work = prepare_work(&[]);
    let home = work.path().to_path_buf();
    let at = |name: String| home.join(name).to_string_lossy().into_owned();
    let (piper, whisper) = (at(format!("no-piper-{}", word(1))), at(format!("no-whisper-{}", word(2))));
    let (voice, model) = (at(format!("voice/{}.onnx", word(3))), at(format!("whisper/{}.bin", word(4))));
    let speech = [("CLAUDE_BIN", fake("setup-cli")), ("PIPER_BIN", piper.clone()), ("WHISPER_BIN", whisper.clone()),
        ("PIPER_VOICE", voice.clone()), ("WHISPER_MODEL", model.clone())];
    let settings: Vec<(&str, &str)> = speech.iter().map(|(n, v)| (*n, v.as_str())).collect();

    let app = App::start_with_files(work, "claude", &first_run(&settings)).await;
    let did = "first launch (fresh home, SAAMBHA_HARNESS unset), no speech tools or models at SAAMBHA_PIPER_BIN, SAAMBHA_WHISPER_BIN, SAAMBHA_PIPER_VOICE, SAAMBHA_WHISPER_MODEL".to_string();
    open_choose_ai(&app, &did).await;
    on_to_voice(&app, &did).await;
    let did = format!("{did}; reached Voice");

    let found = std::cell::RefCell::new(None);
    expect(&app, async || { *found.borrow_mut() = speech_missing(&app, &[]).await; found.borrow().is_some() },
        format!("SETUP-6: {did}; expected a note that speech tools are built from source and need a compiler, the selectable command that installs them, and Check again")).await;
    let command = found.into_inner().unwrap();
    for w in ["sudo", "pkexec"] {
        assert!(!command.split(|c: char| !c.is_alphanumeric()).any(|x| x == w),
            "DIST-1, SETUP-6: {did}; expected the speech command to need no administrator prompt; it shows {command:?}");
    }

    app.click("Check again").await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert!(speech_missing(&app, &[]).await.as_deref() == Some(command.as_str()) && shows_button(&app, "Skip").await,
        "SETUP-6: {did}; clicked Check again with speech still missing; expected the same note, command {command:?} and Check again, with Skip; on screen: {:?}", app.on_screen().await);

    // Speech arrives: the stand-in tools and models, where the settings say.
    executable(Path::new(&piper), &std::fs::read_to_string(fake("piper")).unwrap());
    executable(Path::new(&whisper), &std::fs::read_to_string(fake("whisper-cli")).unwrap());
    std::fs::write(&voice, "voice").unwrap();
    std::fs::write(format!("{voice}.json"), "{}").unwrap();
    std::fs::write(&model, "model").unwrap();
    let pid = app.pid();
    app.click("Check again").await;
    let found = format!("{did}; put the speech tools and models in place, clicked Check again");
    expect(&app, async || !app.on_screen().await.contains(&command) && !shows_button(&app, "Check again").await
        && shows_button(&app, "Test microphone").await && states(&app, "Test microphone").await.iter().any(|s| s == "sensitive" || s == "enabled"),
        format!("SETUP-6: {found}; expected them found without a restart: the command and Check again gone, Test microphone enabled")).await;
    assert_eq!(app.pid(), pid, "SETUP-6: {found}; expected no restart");

    app.click("Skip").await;
    expect(&app, async || app.on_screen().await.iter().any(|s| s == "Start on login"),
        format!("SETUP-6, SETUP-7: {found}; clicked Skip; expected Desktop with Start on login")).await;
    drop(app);

    // Settings → Voice, past setup (SAAMBHA_HARNESS set), speech missing.
    let work = prepare_work(&[]);
    let home = work.path().to_path_buf();
    let at = |name: String| home.join(name).to_string_lossy().into_owned();
    let missing = [("PIPER_BIN", at(format!("no-piper-{}", word(5)))), ("WHISPER_BIN", at(format!("no-whisper-{}", word(6)))),
        ("PIPER_VOICE", at(format!("voice/{}.onnx", word(7)))), ("WHISPER_MODEL", at(format!("whisper/{}.bin", word(8))))];
    let settings: Vec<(&str, &str)> = missing.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let app = App::start_with_files(work, "claude", &settings).await;
    app.click_dot().await;
    app.click("Settings").await;
    assert!(eventually(async || desktop(app.pid(), &["click", "Voice"]).await.status.success()
        || desktop(app.pid(), &["pick", "Voice"]).await.status.success()).await,
        "CHAT-21: opened Settings; expected a Voice page to pick; on screen: {:?}", app.on_screen().await);
    let did = "SAAMBHA_HARNESS=claude, no speech tools or models; opened Settings → Voice";
    let shown = std::cell::RefCell::new(None);
    expect(&app, async || { *shown.borrow_mut() = speech_missing(&app, &[]).await; shown.borrow().is_some() },
        format!("SETUP-6, CHAT-22: {did}; expected the same note, selectable command and Check again as setup's Voice ({command:?})")).await;
    assert_eq!(shown.into_inner().unwrap(), command, "SETUP-6: {did}; expected the same command setup's Voice showed");
}
