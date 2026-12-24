//! The first-run wizard (SETUP-1, SETUP-8, SETUP-12) and its installs (SETUP-4, SETUP-6, SETUP-9, DIST-1, HARN-1, CHAT-22), from the desktop: a fresh
//! home (no preferences, no history, SAAMBHA_HARNESS unset) opens setup; *Choose AI* shows the four harness cards
//! each with its actions directly available, and a missing hosted CLI's card offers *Install* directly, which shows the command (a stand-in installer via SAAMBHA_CLAUDE_INSTALL, so
//! nothing goes to the network) with *Run* and *Cancel*, then installs and checks it again in place; on *Voice*
//! with speech missing it shows the note, the selectable command and *Check again*, finds speech once it's there,
//! and *Skip voice* goes on; Settings → *Voice* shows the same command and *Check again*. Needs a desktop session (or
//! xvfb-run) with its accessibility bus.

mod support;

use support::word;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use support::{App, desktop, eventually, fake, fake_codex, nodes, prepare_work};

const BUTTONS: [&str; 4] = ["button", "push button", "toggle button", "radio button"];
/// What installing for this account only rules out (HARN-1, DIST-1).
const FORBIDDEN: [&str; 4] = ["sudo", "pkexec", "npm", "node"];

async fn states(app: &App, name: &str) -> Vec<String> {
    let out = desktop(app.pid(), &["states", name]).await;
    String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
}

async fn checked(app: &App, name: &str) -> bool {
    states(app, name).await.iter().any(|s| matches!(s.as_str(), "checked" | "pressed" | "selected"))
}

async fn shows_button(app: &App, name: &str) -> bool {
    buttons(app, name).await > 0
}

async fn buttons(app: &App, name: &str) -> usize {
    nodes(app).await.iter().filter(|n| n.name == name && BUTTONS.contains(&n.role.as_str())).count()
}

/// The four harness cards on *Choose AI* (SETUP-2).
const HARNESSES: [&str; 4] = ["Codex CLI", "Claude Code", "Antigravity CLI", "Local model (Ollama)"];

/// Clicks [harness]'s card's own button [name] (the first one after the card's name).
async fn click_on_card(app: &App, harness: &str, name: &str, did: &str) {
    expect(app, async || desktop(app.pid(), &["click-after", harness, name]).await.status.success(),
        format!("SETUP-2: {did}; expected {harness}'s card to offer {name} directly")).await;
}

/// Whether Claude Code's own badge (the text right after its name) says it's not installed.
async fn not_installed(app: &App) -> bool {
    let shown = app.on_screen().await;
    shown.iter().skip_while(|s| *s != "Claude Code").find(|s| *s != "Claude Code").is_some_and(|s| s.to_lowercase().contains("not installed"))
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
    expect(app, async || { let shown = app.on_screen().await; HARNESSES.iter().all(|h| shown.iter().any(|s| s == h)) },
        format!("SETUP-2: {did}; expected Choose AI showing the cards {HARNESSES:?}")).await;
}

/// SETUP-2, SETUP-4, HARN-1, DIST-1, SETUP-9: on a first launch with claude missing, Claude Code's card
/// offers Install directly; Install shows SAAMBHA_CLAUDE_INSTALL's command with Run and Cancel (no administrator, npm or
/// Node.js); Cancel leaves everything as it was; Run installs it and it's checked again in place, no restart.
#[tokio::test]
async fn choose_ai_installs_a_missing_hosted_cli_in_place() {
    let work = prepare_work(&[]);
    let home = work.path().to_path_buf();
    let claude_bin = home.join(format!("no-claude-{}", word())).to_string_lossy().into_owned();
    let installer = home.join(format!("install-claude-{}", word())).to_string_lossy().into_owned();
    let line = format!("fetching {}", word());
    executable(Path::new(&installer), &format!("#!/bin/sh\necho '{line}'\nsleep 1\ncp '{}' '{claude_bin}'\nchmod +x '{claude_bin}'\nexit 0\n", fake("setup-cli")));

    let app = App::start_setup(work, "claude", &first_run(&[("CLAUDE_BIN", &claude_bin), ("CLAUDE_INSTALL", &installer)])).await;
    let did = format!("first launch (fresh home, SAAMBHA_HARNESS unset), claude not installed at SAAMBHA_CLAUDE_BIN, SAAMBHA_CLAUDE_INSTALL={installer:?}");
    open_choose_ai(&app, &did).await;

    let did = format!("{did}; on Choose AI");
    expect(&app, async || not_installed(&app).await && shows_button(&app, "Install").await,
        format!("SETUP-4: {did}; expected Claude Code's card saying it's not installed, with Install")).await;
    let installs = buttons(&app, "Install").await;

    let before_screen = app.on_screen().await;
    let before_files = files(&home);
    click_on_card(&app, "Claude Code", "Install", &did).await;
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
        && buttons(&app, "Install").await == installs && not_installed(&app).await,
        format!("SETUP-4, HARN-1: {cancelled}; expected everything as it was: command, Run and Cancel gone, Claude Code still not installed, with Install")).await;
    assert_eq!(files(&home), before_files, "HARN-1: {cancelled}; expected nothing installed or written");

    click_on_card(&app, "Claude Code", "Install", &cancelled).await;
    expect(&app, async || shows_button(&app, "Run").await, format!("SETUP-4: {cancelled}; clicked Install again; expected Run")).await;
    app.click("Run").await;
    let ran = format!("{cancelled}; Install again, then Run (the installer prints {line:?}, installs claude and succeeds)");
    expect(&app, async || app.on_screen().await.iter().any(|s| s.contains(&line)),
        format!("HARN-1: {ran}; expected its latest output line {line:?} shown while it runs")).await;
    let pid = app.pid();
    expect(&app, async || Path::new(&claude_bin).exists() && !not_installed(&app).await && buttons(&app, "Install").await < installs
        && !shows_button(&app, "Run").await,
        format!("SETUP-4: {ran}; expected Claude Code checked again in place: no longer 'not installed', its Install gone")).await;
    assert_eq!(app.pid(), pid, "SETUP-4: {ran}; expected no restart");
}

/// Goes from Choose AI to Voice: Claude Code (installed and signed in) tested Ready on its card, Continue.
async fn on_to_voice(app: &App, did: &str) {
    on_to_voice_with(app, did, "Claude Code").await;
}

/// Goes from Choose AI to Voice: [harness] (installed and signed in) tested Ready with its card's own Test
/// connection, Continue (SETUP-11: the other harnesses, untested, don't block it).
async fn on_to_voice_with(app: &App, did: &str, harness: &str) {
    click_on_card(app, harness, "Test connection", did).await;
    expect(app, async || app.on_screen().await.iter().any(|s| s.contains("Ready")),
        format!("SETUP-5: {did}; clicked Test connection on {harness}'s card (installed, signed in); expected Ready")).await;
    app.click("Continue").await;
    expect(app, async || shows_button(app, "Skip voice").await,
        format!("SETUP-11, SETUP-6: {did}; {harness} ready, clicked Continue; expected Voice with Skip voice")).await;
}

/// Whether [words] read as a terminal command rather than prose: a first word made only of what a program's name
/// or path is made of, and no sentence's ending. Nothing about what this machine has installed.
fn runnable(words: &str) -> bool {
    let Some(first) = words.split_whitespace().next() else { return false };
    first.chars().all(|c| c.is_ascii_alphanumeric() || "._/-+~".contains(c))
        && !words.trim_end().ends_with(['.', ':', '?', '!'])
}

/// The speech note and command on screen, if shown with Check again: the note saying they're built from source
/// with a compiler, and the command: the words of selectable text (not a button) that run in a terminal.
async fn speech_missing(app: &App) -> Option<String> {
    let shown = app.on_screen().await;
    let has_note = shown.iter().any(|s| { let s = s.to_lowercase(); s.contains("source") && s.contains("compiler") });
    if !has_note || !shows_button(app, "Check again").await { return None; }
    let buttons: Vec<String> = nodes(app).await.into_iter().filter(|n| BUTTONS.contains(&n.role.as_str())).map(|n| n.name).collect();
    for s in shown.iter().filter(|s| !buttons.contains(s)) {
        if !states(app, s).await.iter().any(|st| matches!(st.as_str(), "selectable" | "focusable" | "editable")) { continue; }
        let out = desktop(app.pid(), &["text", s]).await;
        let words = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() && words.contains(' ') && runnable(&words) {
            return Some(words);
        }
    }
    None
}

/// SETUP-6, SETUP-9: on a first launch with no speech tools or models, Voice says they're built from source and
/// need a compiler, shows the installing command (selectable, to copy) with Check again; Check again with them
/// still missing keeps it; once they're there, Check again finds them and enables the tests without a restart;
/// Skip voice goes on to Desktop. Settings → Voice, with speech missing, shows the same command and Check again.
#[tokio::test]
async fn voice_shows_the_speech_command_check_again_and_skip() {
    let work = prepare_work(&[]);
    let home = work.path().to_path_buf();
    let at = |name: String| home.join(name).to_string_lossy().into_owned();
    let (piper, whisper) = (at(format!("no-piper-{}", word())), at(format!("no-whisper-{}", word())));
    let (voice, model) = (at(format!("voice/{}.onnx", word())), at(format!("whisper/{}.bin", word())));
    let speech = [("CLAUDE_BIN", fake("setup-cli")), ("PIPER_BIN", piper.clone()), ("WHISPER_BIN", whisper.clone()),
        ("PIPER_VOICE", voice.clone()), ("WHISPER_MODEL", model.clone())];
    let settings: Vec<(&str, &str)> = speech.iter().map(|(n, v)| (*n, v.as_str())).collect();

    let app = App::start_setup(work, "claude", &first_run(&settings)).await;
    let did = "first launch (fresh home, SAAMBHA_HARNESS unset), no speech tools or models at SAAMBHA_PIPER_BIN, SAAMBHA_WHISPER_BIN, SAAMBHA_PIPER_VOICE, SAAMBHA_WHISPER_MODEL".to_string();
    open_choose_ai(&app, &did).await;
    on_to_voice(&app, &did).await;
    let did = format!("{did}; reached Voice");

    let found = std::cell::RefCell::new(None);
    expect(&app, async || { *found.borrow_mut() = speech_missing(&app).await; found.borrow().is_some() },
        format!("SETUP-6: {did}; expected a note that speech tools are built from source and need a compiler, the selectable terminal command that installs them, and Check again")).await;
    let command = found.into_inner().unwrap();
    app.click("Check again").await;
    // The page redraws on Check again: wait for it to settle on what it shows (still missing), not a fixed time.
    let still = format!("SETUP-6: {did}; clicked Check again with speech still missing; expected the same note, command {command:?} and Check again, with Skip voice");
    expect(&app, async || speech_missing(&app).await.as_deref() == Some(command.as_str()) && shows_button(&app, "Skip voice").await, still).await;

    // Speech arrives: the stand-in tools and models, where the settings say.
    executable(Path::new(&piper), &std::fs::read_to_string(fake("piper")).unwrap());
    executable(Path::new(&whisper), &std::fs::read_to_string(fake("whisper-cli")).unwrap());
    std::fs::write(&voice, "voice").unwrap();
    std::fs::write(format!("{voice}.json"), "{}").unwrap();
    std::fs::write(&model, "model").unwrap();
    let pid = app.pid();
    app.click("Check again").await;
    let found = format!("{did}; put the speech tools and models in place, clicked Check again");
    let message = format!("SETUP-6: {found}; expected them found without a restart: the command and Check again gone, Test microphone enabled");
    let met = app.until(&message, async || !app.on_screen().await.contains(&command) && !shows_button(&app, "Check again").await
        && shows_button(&app, "Test microphone").await && states(&app, "Test microphone").await.iter().any(|s| s == "sensitive" || s == "enabled")).await;
    if !met {
        // Read now, at failure, not before the page redrew.
        panic!("{message} (command {command:?} on screen: {}; Check again offered: {}; Test microphone offered: {}; its states: {:?}; Test speaker's: {:?}; Skip voice's: {:?}); on screen: {:?}",
            app.on_screen().await.contains(&command), shows_button(&app, "Check again").await, shows_button(&app, "Test microphone").await,
            states(&app, "Test microphone").await, states(&app, "Test speaker").await, states(&app, "Skip voice").await, app.on_screen().await);
    }
    assert_eq!(app.pid(), pid, "SETUP-6: {found}; expected no restart");
    click_tab(&app, "Choose AI", &found).await;
    expect(&app, async || app.on_screen().await.iter().any(|s| s.contains("Ready")),
        format!("SETUP-1: {found}; returned to Choose AI; expected Claude Code still Ready")).await;
    app.click("Continue").await;
    expect(&app, async || buttons(&app, "Test microphone").await == 1 && buttons(&app, "Skip voice").await == 1,
        format!("SETUP-1, SETUP-6: {found}; continued back to Voice; expected one Test microphone and one Skip voice")).await;

    app.click("Skip voice").await;
    expect(&app, async || app.on_screen().await.iter().any(|s| s == "Start on login"),
        format!("SETUP-6, SETUP-7: {found}; clicked Skip voice; expected Desktop with Start on login")).await;
    drop(app);

    // Settings → Voice, past setup (SAAMBHA_HARNESS set), speech missing.
    let work = prepare_work(&[]);
    let home = work.path().to_path_buf();
    let at = |name: String| home.join(name).to_string_lossy().into_owned();
    let missing = [("PIPER_BIN", at(format!("no-piper-{}", word()))), ("WHISPER_BIN", at(format!("no-whisper-{}", word()))),
        ("PIPER_VOICE", at(format!("voice/{}.onnx", word()))), ("WHISPER_MODEL", at(format!("whisper/{}.bin", word())))];
    let settings: Vec<(&str, &str)> = missing.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let app = App::start_with_files(work, "claude", &settings).await;
    app.click_dot().await;
    app.click("Settings").await;
    assert!(eventually(async || desktop(app.pid(), &["click", "Voice"]).await.status.success()
        || desktop(app.pid(), &["pick", "Voice"]).await.status.success()).await,
        "CHAT-21: opened Settings; expected a Voice page to pick; on screen: {:?}", app.on_screen().await);
    let did = "SAAMBHA_HARNESS=claude, no speech tools or models; opened Settings → Voice";
    let shown = std::cell::RefCell::new(None);
    expect(&app, async || { *shown.borrow_mut() = speech_missing(&app).await; shown.borrow().is_some() },
        format!("SETUP-6, CHAT-22: {did}; expected the same note, selectable command and Check again as setup's Voice ({command:?})")).await;
    assert_eq!(shown.into_inner().unwrap(), command, "SETUP-6: {did}; expected the same command setup's Voice showed");
}

const STEPS: [&str; 4] = ["Choose AI", "Voice", "Desktop", "Skills"];

/// Whether [label] names step [step]: the step's name, after its number if shown ("1   Choose AI").
fn names_step(label: &str, step: &str) -> bool {
    label.trim_start_matches(|c: char| c.is_ascii_digit() || c.is_whitespace() || c == '.') == step
}

/// The tab for [step], if shown as one (a tab, not a button or label).
async fn tab(app: &App, step: &str) -> Option<String> {
    nodes(app).await.into_iter().find(|n| names_step(&n.name, step) && (n.role.contains("tab") || BUTTONS.contains(&n.role.as_str())) && !n.role.contains("list")).map(|n| n.name)
}

async fn is_tab(app: &App, step: &str) -> bool { tab(app, step).await.is_some() }

/// Every node naming [step], with its role, for messages.
async fn roles_of(app: &App, step: &str) -> Vec<(String, String)> {
    nodes(app).await.into_iter().filter(|n| names_step(&n.name, step)).map(|n| (n.role, n.name)).collect()
}

async fn click_tab(app: &App, step: &str, did: &str) {
    let Some(name) = tab(app, step).await else {
        panic!("SETUP-1: {did}; expected a {step:?} tab to click; nodes naming it: {:?}", roles_of(app, step).await)
    };
    app.click(&name).await;
}

/// The skills folder shown on screen, if any: a text naming `saambha-skills` or a path inside the home.
async fn skills_folder_shown(app: &App, home: &Path) -> Option<String> {
    let home = home.to_string_lossy().into_owned();
    app.on_screen().await.into_iter().find(|s| s.contains("~/saambha-skills") || s.contains(&format!("{home}/saambha-skills")))
}

/// SETUP-1, SETUP-12, SETUP-8, SETUP-9: a first launch shows the tabs Choose AI, Voice, Desktop and Skills (Review
/// isn't one); Skills shows ~/saambha-skills and Choose folder, which opens a folder picker; a tab goes back to its
/// step keeping completed work; Review shows the skills folder and has no Edit; Finish creates the folder, saves it
/// as advanced.skills_dir in preferences.json and opens a chat, whose next codex run carries a skill put in the
/// folder after Finish (no restart); the next launch skips setup.
#[tokio::test]
async fn skills_step_tabs_and_review_finish() {
    let work = prepare_work(&[]);
    let home = work.path().to_path_buf();
    let skills = home.join("saambha-skills");
    assert!(!skills.exists());
    // Codex: the setup stand-in answers setup's connection test (an --ephemeral exec), the fake Codex CLI the chat.
    let codex = home.join(format!("codex-{}", word())).to_string_lossy().into_owned();
    executable(Path::new(&codex), &format!("#!/bin/sh\ncase \"$*\" in *--ephemeral*) exec '{}' \"$@\" ;; esac\nexec '{}' \"$@\"\n", fake("setup-cli"), fake_codex()));
    let missing_claude = home.join(format!("no-claude-{}", word())).to_string_lossy().into_owned();
    let settings = [("CODEX_BIN", codex.as_str()), ("CLAUDE_BIN", missing_claude.as_str()), ("SKILLS_DIR", ""), ("CODEX_HOME", "")];
    let app = App::start_setup(work, "codex", &first_run(&settings)).await;
    let did = "first launch (fresh home, SAAMBHA_HARNESS and SAAMBHA_SKILLS_DIR unset, no ~/saambha-skills)".to_string();
    open_choose_ai(&app, &did).await;
    for step in STEPS {
        expect(&app, async || is_tab(&app, step).await,
            format!("SETUP-1: {did}; expected {step:?} shown as a tab (tabs: {STEPS:?}); nodes naming it (role, name): {:?}", roles_of(&app, step).await)).await;
    }
    let marks = async |step: &str| match tab(&app, step).await { Some(n) => checked(&app, &n).await, None => false };
    expect(&app, async || marks("Choose AI").await && !marks("Voice").await && !marks("Desktop").await && !marks("Skills").await,
        format!("SETUP-1: {did}; on Choose AI, expected the tabs to show it's the current step (only the Choose AI tab selected, checked or pressed); Choose AI tab's states: {:?}",
            states(&app, &tab(&app, "Choose AI").await.unwrap_or_default()).await)).await;
    assert!(!is_tab(&app, "Review").await, "SETUP-1: {did}; expected Review not to be a tab; tree: {:?}",
        nodes(&app).await.iter().filter(|n| n.role.contains("tab")).map(|n| (&n.role, &n.name)).collect::<Vec<_>>());

    on_to_voice_with(&app, &did, "Codex CLI").await;
    app.click("Skip voice").await;
    expect(&app, async || app.on_screen().await.iter().any(|s| s == "Start on login"),
        format!("SETUP-7: {did}; Codex CLI ready, skipped voice; expected Desktop with Start on login")).await;
    let did = format!("{did}; Codex CLI ready, voice skipped, on Desktop");
    app.click("Continue").await;
    let on_skills = format!("{did}; clicked Continue");
    expect(&app, async || skills_folder_shown(&app, &home).await.is_some(),
        format!("SETUP-12: {on_skills}; expected Skills showing the folder ~/saambha-skills")).await;

    // Choose folder opens a folder picker; Cancel leaves the folder as it was.
    expect(&app, async || shows_button(&app, "Choose folder").await,
        format!("SETUP-12: {on_skills}; expected a Choose folder button")).await;
    app.click("Choose folder").await;
    expect(&app, async || nodes(&app).await.iter().any(|n| n.role == "file chooser" || (n.role == "dialog" || n.role == "window") && n.name.to_lowercase().contains("folder")),
        format!("SETUP-12: {on_skills}; clicked Choose folder; expected a folder picker (a file chooser, or a dialog naming a folder) open")).await;
    let _ = desktop(app.pid(), &["press", "Cancel"]).await;
    expect(&app, async || skills_folder_shown(&app, &home).await.is_some(),
        format!("SETUP-12: {on_skills}; opened the folder picker with Choose folder and cancelled; expected ~/saambha-skills still shown")).await;

    // A tab goes back to its step, completed work kept.
    click_tab(&app, "Choose AI", &on_skills).await;
    let back = format!("{on_skills}; clicked the Choose AI tab");
    expect(&app, async || app.on_screen().await.iter().any(|s| s.contains("Ready")),
        format!("SETUP-1: {back}; expected Choose AI with Codex CLI still Ready")).await;
    click_tab(&app, "Skills", &back).await;
    expect(&app, async || skills_folder_shown(&app, &home).await.is_some(),
        format!("SETUP-1: {back}, then the Skills tab; expected Skills again showing ~/saambha-skills")).await;

    app.click("Continue").await;
    let review = format!("{did}; on Skills (~/saambha-skills), clicked Continue");
    expect(&app, async || shows_button(&app, "Finish").await,
        format!("SETUP-8: {review}; expected Review with Finish")).await;
    let shown = app.on_screen().await;
    assert!(shown.iter().any(|s| s.contains("Codex CLI")), "SETUP-8: {review}; expected the ready harness Codex CLI listed; on screen: {shown:?}");
    assert!(skills_folder_shown(&app, &home).await.is_some(), "SETUP-8: {review}; expected the skills folder ~/saambha-skills shown; on screen: {shown:?}");
    assert!(!nodes(&app).await.iter().any(|n| BUTTONS.contains(&n.role.as_str()) && n.name.starts_with("Edit")),
        "SETUP-8: {review}; expected no Edit buttons; on screen: {shown:?}");
    assert!(!skills.exists(), "SETUP-12: {review}; expected ~/saambha-skills not created before Finish");

    app.click("Finish").await;
    let finished = format!("{review}; clicked Finish");
    let prefs = || std::fs::read_to_string(home.join(".local/share/saambha/preferences.json")).ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let want = skills.to_string_lossy().into_owned();
    // The choice, as the folder's path (or the same folder written from the home, `~/saambha-skills`).
    let saved = |p: &serde_json::Value| p["advanced"]["skills_dir"].as_str().is_some_and(|s| s == want || s == "~/saambha-skills");
    let message = format!("SETUP-12: {finished}; expected {want:?} created as a folder and saved as advanced.skills_dir in preferences.json");
    if !app.until(&message, async || skills.is_dir() && prefs().is_some_and(|p| saved(&p))).await {
        panic!("{message}; folder exists: {}; advanced.skills_dir: {:?}", skills.is_dir(), prefs().map(|p| p["advanced"]["skills_dir"].clone()));
    }
    expect(&app, async || !shows_button(&app, "Finish").await && !is_tab(&app, "Skills").await,
        format!("SETUP-8: {finished}; expected setup closed and a new chat open")).await;


    // Used from then on, with no restart: a skill put in the folder now reaches the next run.
    let pid = app.pid();
    let skill = word();
    let skill_text = format!("---\nname: {skill}\n---\nSkill {}.\n", word());
    std::fs::create_dir_all(skills.join(&skill)).unwrap();
    std::fs::write(skills.join(&skill).join("SKILL.md"), &skill_text).unwrap();
    let codex_home = home.join(".local/share/saambha/codex");
    let runs = || std::fs::read_to_string(codex_home.join("codex_calls.jsonl")).unwrap_or_default().lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).filter(|c| c["files"].is_string()).collect::<Vec<_>>();
    let message_text = format!("{} {}", word(), word());
    app.type_in_chat(&message_text).await;
    let used = format!("SETUP-12: {finished}; then put skill {skill} in {want} and typed {message_text:?} in the new chat (codex); expected codex's run to carry the skill, with no restart");
    if !app.until(&used, async || runs().iter().any(|c| c["files"].as_str().is_some_and(|f| f.contains(skill_text.trim())))).await {
        panic!("{used}; codex runs logged: {}; their CODEX_HOME files: {:?}", runs().len(), runs().iter().map(|c| c["files"].clone()).collect::<Vec<_>>());
    }
    assert_eq!(app.pid(), pid, "SETUP-12: {used}; it restarted");

    let app = app.restart(&first_run(&settings)).await;
    let again = format!("{finished}; launched again");
    assert!(!shows_button(&app, "Set up Saambha").await && !is_tab(&app, "Skills").await && !shows_button(&app, "Finish").await,
        "SETUP-8, SETUP-9: {again}; expected setup skipped; on screen: {:?}", app.on_screen().await);
}

/// CHAT-11, SETUP-8, SETUP-11: setup with only Codex CLI tested Ready (Claude Code and agy installed but untested,
/// which doesn't block Continue); after Finish the chat's picker still offers every installed harness, and does so
/// again after a restart.
#[tokio::test]
async fn the_chat_picker_offers_installed_harnesses_not_tested_in_setup() {
    let work = prepare_work(&[]);
    let home = work.path().to_path_buf();
    let codex = home.join(format!("codex-{}", word())).to_string_lossy().into_owned();
    executable(Path::new(&codex), &format!("#!/bin/sh\ncase \"$*\" in *--ephemeral*) exec '{}' \"$@\" ;; esac\nexec '{}' \"$@\"\n", fake("setup-cli"), fake_codex()));
    let settings = [("CODEX_BIN", codex.as_str()), ("CODEX_HOME", "")];
    let app = App::start_setup(work, "codex", &first_run(&settings)).await;
    let did = "first launch, Claude Code, agy and Codex CLI installed".to_string();
    open_choose_ai(&app, &did).await;
    on_to_voice_with(&app, &did, "Codex CLI").await;
    let did = format!("{did}; tested only Codex CLI in setup");
    app.click("Skip voice").await;
    expect(&app, async || app.on_screen().await.iter().any(|s| s == "Start on login"),
        format!("SETUP-7: {did}; skipped voice; expected Desktop with Start on login")).await;
    app.click("Continue").await;
    expect(&app, async || app.on_screen().await.iter().any(|s| s == "Skills folder"),
        format!("SETUP-12: {did}; clicked Continue on Desktop; expected Skills")).await;
    app.click("Continue").await;
    expect(&app, async || shows_button(&app, "Finish").await, format!("SETUP-8: {did}; expected Review with Finish")).await;
    app.click("Finish").await;
    let did = format!("{did}; clicked Finish");
    expect(&app, async || !shows_button(&app, "Finish").await, format!("SETUP-8: {did}; expected setup closed and the chat open")).await;

    let check = async |app: &App, did: &str| {
        expect(app, async || desktop(app.pid(), &["click-prefix", "codex · "]).await.status.success(),
            format!("CHAT-11: {did}; expected the chat's picker button \"codex · …\"")).await;
        for harness in ["claude", "agy", "codex"] {
            expect(app, async || app.on_screen().await.iter().any(|s| s == harness),
                format!("CHAT-11: {did}; opened the chat's picker; expected harness {harness:?} offered (installed, whatever setup tested)")).await;
        }
    };
    check(&app, &did).await;
    let app = app.restart(&first_run(&settings)).await;
    let did = format!("{did}; launched again");
    if !app.on_screen().await.iter().any(|s| s.starts_with("codex · ")) {
        app.click_dot().await;
    }
    check(&app, &did).await;
}

/// Starts [action] in the wizard, then closes it ([close]) or goes to another step: what [action] ran is stopped.
async fn stops(action: &str, close: bool) {
    let work = prepare_work(&[]);
    let home = work.path().to_owned();
    let cli = home.join(word());
    let installer = home.join(word());
    let marker = home.join(word());
    let wait = format!("echo $$ > '{}'\nexec sleep 60", marker.display());
    let status = match action {
        "Install" => { executable(&installer, &format!("#!/bin/sh\n{wait}\n")); None }
        "Sign in" => Some(1),
        _ => Some(0),
    };
    if let Some(code) = status {
        executable(&cli, &format!("#!/bin/sh\ncase \"$*\" in\n'auth status') exit {code};;\n'auth login'|--no-session-persistence*) {wait};;\n*) exit 1;;\nesac\n"));
    }
    if action == "Test microphone" {
        executable(&cli, &std::fs::read_to_string(fake("setup-cli")).unwrap());
        std::fs::create_dir(home.join("test-bin")).unwrap();
        executable(&home.join("test-bin/sox"), &format!("#!/bin/sh\n{wait}\n"));
        for file in ["voice/voice.onnx", "voice/voice.onnx.json", "whisper/model.bin"] {
            std::fs::write(home.join(file), "{}").unwrap();
        }
    }
    let app = App::start_setup(work, "claude", &first_run(&[
        ("CLAUDE_BIN", cli.to_str().unwrap()), ("CLAUDE_INSTALL", installer.to_str().unwrap()),
    ])).await;
    let did = format!("fresh setup, Claude Code {action}");
    open_choose_ai(&app, &did).await;
    if action == "Test microphone" {
        on_to_voice(&app, &did).await;
        app.click(action).await;
    } else {
        click_on_card(&app, "Claude Code", action, &did).await;
    }
    if action == "Install" { app.click("Run").await; }
    let pid = || std::fs::read_to_string(&marker).ok()?.trim().parse::<i32>().ok();
    expect(&app, async || pid().is_some_and(support::running),
        format!("SETUP-1: {did}; expected its command running")).await;
    let child = pid().unwrap();
    if close {
        let x = |args: &[&str]| {
            let mut cmd = std::process::Command::new("python3");
            app.apply_display_env(&mut cmd);
            let out = cmd.args(["support/windows.py", &app.pid().to_string()]).args(args).output().unwrap();
            assert!(out.status.success(), "SETUP-1: {did}; expected window action {args:?} to succeed: {out:?}");
            out.stdout
        };
        let windows: Vec<serde_json::Value> = serde_json::from_slice(&x(&["list"])).unwrap();
        let window = windows.iter().filter(|w| w["shown"] == true)
            .max_by_key(|w| w["width"].as_i64()).unwrap_or_else(|| panic!("SETUP-1: {did}; expected setup window; got {windows:?}"));
        x(&["close", &window["id"].to_string()]);
    } else {
        click_tab(&app, if action == "Test microphone" { "Desktop" } else { "Voice" }, &did).await;
    }
    assert!(eventually(async || !support::running(child)).await,
        "SETUP-1: {did}; close={close}; expected its command stopped; PID {child} still running");
}

const STEP_WORK: [&str; 4] = ["Install", "Sign in", "Test connection", "Test microphone"];

/// SETUP-1, SETUP-4, SETUP-5, SETUP-6
#[tokio::test]
async fn leaving_a_step_stops_its_work() {
    for action in STEP_WORK { stops(action, false).await; }
}

/// SETUP-1, SETUP-4, SETUP-5, SETUP-6
#[tokio::test]
async fn closing_the_wizard_stops_its_work() {
    for action in STEP_WORK { stops(action, true).await; }
}
