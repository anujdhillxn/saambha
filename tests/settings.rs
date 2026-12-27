//! Settings' Harnesses page (CHAT-21, CHAT-22, CHAT-23, AGENT-4), from the desktop: the page it opens on,
//! the harness segments showing which harnesses are ready (dimmed when not, read from a screenshot), the line
//! under them with Install or Sign in for the selected one, and the page's text sizes, read through the
//! accessibility tree. Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::collections::HashMap;

use support::{App, Node, desktop, fake, nodes, prepare_work};

/// How much more a segment's text must stand out once its harness is ready than it did, the same segment,
/// while it wasn't (CHAT-22: dimmed, then brightened).
const BRIGHTER: f64 = 1.25;

const PAGES: [&str; 6] = ["Harnesses & models", "Agents", "Voice", "Desktop", "Advanced", "About"];
const ROWS: [&str; 4] = ["Codex CLI", "Claude Code", "Antigravity CLI", "Local model (Ollama)"];
const BUTTONS: [&str; 4] = ["button", "push button", "toggle button", "radio button"];
const SWITCHES: [&str; 2] = ["switch", "check box"];
const FIELDS: [&str; 1] = ["Model"];

/// Whether the harness segment [segment] is the active one.
async fn active(app: &App, segment: &str) -> bool {
    let out = desktop(app.pid(), &["states", segment]).await;
    String::from_utf8_lossy(&out.stdout).lines().any(|s| matches!(s, "pressed" | "checked" | "selected"))
}

async fn harnesses_selected(app: &App) -> bool {
    let out = desktop(app.pid(), &["item", "Harnesses & models"]).await;
    String::from_utf8_lossy(&out.stdout).lines().any(|l| l == "state: selected")
}

/// How strongly each named thing's text stands out on screen (lower is dimmer); empty if any isn't shown.
async fn shade(app: &App, names: &[&str]) -> HashMap<String, f64> {
    let mut args = vec!["shade"];
    args.extend_from_slice(names);
    let out = desktop(app.pid(), &args).await;
    if !out.status.success() { return HashMap::new(); }
    serde_json::from_slice(&out.stdout).unwrap_or_default()
}

/// The readiness line under the segments: what's on screen saying a harness isn't installed or signed in.
async fn readiness_line(app: &App) -> Option<String> {
    app.on_screen().await.into_iter().find(|s| {
        let s = s.to_lowercase();
        s.contains("not installed") || s.contains("not signed in")
    })
}

async fn shows_button(app: &App, name: &str) -> bool {
    nodes(app).await.iter().any(|n| n.name == name && BUTTONS.contains(&n.role.as_str()))
}

/// Waits until [condition] holds, failing with [message] and what's on screen.
async fn expect(app: &App, condition: impl AsyncFn() -> bool, message: String) {
    if app.until(&message, condition).await { return; }
    panic!("{message}; on screen: {:?}; segment shades: {:?}", app.on_screen().await, shade(app, &["codex", "claude", "agy"]).await);
}

/// The app with SAAMBHA_HARNESS=claude, no Codex CLI installed and agy not signed in, on Settings' Harnesses.
async fn on_harnesses() -> (App, &'static str) {
    // agy signed out from the start, before Saambha first checks it.
    let work = prepare_work(&[]);
    for dir in ["agent", "agy"] {
        std::fs::create_dir_all(work.path().join(dir)).unwrap();
        std::fs::write(work.path().join(dir).join("agy_mode"), "no-auth").unwrap();
    }
    let app = App::start_with_files(work, "claude", &[]).await;
    app.click_dot().await;
    app.click("Settings").await;
    let did = "SAAMBHA_HARNESS=claude (ready), no Codex CLI installed, agy not signed in; opened Settings";
    expect(&app, async || harnesses_selected(&app).await
        && desktop(app.pid(), &["states", "codex"]).await.status.success()
        && desktop(app.pid(), &["states", "claude"]).await.status.success() && desktop(app.pid(), &["states", "agy"]).await.status.success(),
        format!("CHAT-21, AGENT-4: {did}; expected Harnesses highlighted in the list, with the harness segments codex (offered though not installed, CHAT-18), claude and agy")).await;
    (app, did)
}

/// CHAT-18, CHAT-21, CHAT-22, AGENT-4, HARN-1: Harnesses is the defaults and readiness: the segments dim the harnesses that
/// aren't ready, all still selectable; no per-harness rows or switches; a line under the segments says why the
/// selected one isn't ready with Install or Sign in, and goes, its segment brightening, once it's ready.
#[tokio::test]
async fn harness_segments_show_readiness_with_install_or_sign_in_for_the_selected_one() {
    let (app, did) = on_harnesses().await;

    let tree = nodes(&app).await;
    let rows = PAGES.map(|page| tree.iter().position(|n| n.name == page && !BUTTONS.contains(&n.role.as_str())));
    assert!(rows.windows(2).all(|pair| pair[0] < pair[1]),
        "CHAT-21: {did}; expected Settings rows in order {PAGES:?}; positions {rows:?}; tree: {tree:?}");
    for page in PAGES {
        assert!(tree.iter().any(|n| n.name == page && !BUTTONS.contains(&n.role.as_str())),
            "CHAT-21: {did}; expected {page:?} listed as a row, not a button; tree: {tree:?}");
    }
    let switches: Vec<&Node> = tree.iter().filter(|n| SWITCHES.contains(&n.role.as_str())).collect();
    assert!(switches.len() == 4, "CHAT-22: {did}; expected only four model switches (no per-harness switches); found {switches:?}");
    let shown = app.on_screen().await;
    for no in ROWS.iter().chain(&["Save", "Continue", "Skip", "Test connection"]) {
        assert!(!shown.iter().any(|s| s == no), "CHAT-22: {did}; expected no {no:?} on Harnesses (no per-harness rows, no steps); on screen: {shown:?}");
    }

    // claude, the selected default, is ready: no line.
    expect(&app, async || active(&app, "claude").await && readiness_line(&app).await.is_none() && !shows_button(&app, "Install").await && !shows_button(&app, "Sign in").await,
        format!("CHAT-22: {did}; expected claude the selected segment and, as it's ready, no readiness line, Install or Sign in")).await;

    // codex, dimmed, can still be selected: the line says it isn't installed, with Install.
    app.click("codex").await;
    expect(&app, async || active(&app, "codex").await
        && readiness_line(&app).await.is_some_and(|l| l.to_lowercase().contains("not installed")) && shows_button(&app, "Install").await
        && !shows_button(&app, "Sign in").await,
        format!("CHAT-18, CHAT-22: {did}, then picked the dimmed codex segment; expected it selected and a line under the segments saying it's not installed, with Install (no Sign in)")).await;

    // agy, dimmed, can still be selected: its line says it's not signed in, with Sign in.
    app.click("agy").await;
    expect(&app, async || active(&app, "agy").await
        && readiness_line(&app).await.is_some_and(|l| l.to_lowercase().contains("not signed in")) && shows_button(&app, "Sign in").await
        && !shows_button(&app, "Install").await,
        format!("CHAT-22: {did}, then picked the dimmed agy segment; expected it selected and the line saying it's not signed in, with Sign in (no Install)")).await;

    // Once agy is signed in, its segment brightens against how it looked signed out, and the line goes, on the same page.
    let signed_out = shade(&app, &["agy"]).await.get("agy").copied();
    assert!(signed_out.is_some(), "CHAT-22: {did}, then picked agy; expected its segment on screen to measure");
    for dir in ["agent", "agy"] { let _ = std::fs::remove_file(app.work.path().join(dir).join("agy_mode")); }
    app.click("Sign in").await;
    let did = format!("{did}; picked agy, then signed agy in (its login status now succeeds) and clicked Sign in");
    expect(&app, async || {
        readiness_line(&app).await.is_none() && !shows_button(&app, "Sign in").await && harnesses_selected(&app).await
            && shade(&app, &["agy"]).await.get("agy").zip(signed_out).is_some_and(|(now, before)| *now >= BRIGHTER * before)
    }, format!("CHAT-22: {did}; expected the line and Sign in gone and agy's segment brightened (its text contrast at least {BRIGHTER} times the {signed_out:?} it had signed out), without leaving Harnesses")).await;

    // Once codex is installed (and signed in), its segment brightens against how it looked uninstalled.
    app.click("codex").await;
    expect(&app, async || active(&app, "codex").await && shows_button(&app, "Install").await,
        format!("CHAT-22: {did}, then picked codex again; expected it selected, still not installed, with Install")).await;
    let uninstalled = shade(&app, &["codex"]).await.get("codex").copied();
    assert!(uninstalled.is_some(), "CHAT-22: {did}, then picked codex; expected its segment on screen to measure");
    std::fs::copy(fake("codex"), app.work.path().join("no-codex")).unwrap();
    app.refocus().await;
    let did = format!("{did}; picked codex, then installed a signed-in Codex CLI at SAAMBHA_CODEX_BIN (outside Saambha), and the window lost and regained focus");
    expect(&app, async || {
        readiness_line(&app).await.is_none() && !shows_button(&app, "Install").await && harnesses_selected(&app).await
            && shade(&app, &["codex"]).await.get("codex").zip(uninstalled).is_some_and(|(now, before)| *now >= BRIGHTER * before)
    }, format!("CHAT-18, CHAT-22: {did}; expected the line and Install gone and codex's segment brightened (its text contrast at least {BRIGHTER} times the {uninstalled:?} it had uninstalled), without leaving Harnesses")).await;

    // A ready harness selected: no line.
    app.click("claude").await;
    expect(&app, async || active(&app, "claude").await && readiness_line(&app).await.is_none() && !shows_button(&app, "Install").await,
        format!("CHAT-22: {did}, then picked claude (ready); expected no readiness line, Install or Sign in")).await;
}

/// CHAT-23: Harnesses' text comes in three sizes: one title, field labels (Model, Effort) smaller,
/// and secondary text (the readiness line) smaller and dimmer still; the title shows once, with the harness
/// segments directly under it.
#[tokio::test]
async fn harnesses_text_comes_in_three_sizes() {
    let (app, did) = on_harnesses().await;
    app.click("codex").await;
    let did = format!("{did}, then picked codex (not installed)");
    expect(&app, async || { let shown = app.on_screen().await; readiness_line(&app).await.is_some()
        && FIELDS.iter().all(|f| shown.iter().any(|s| s == f)) },
        format!("CHAT-22, CHAT-23: {did}; expected the field labels {FIELDS:?} and the readiness line on Harnesses")).await;
    let shown = app.on_screen().await;
    assert!(!shown.iter().any(|s| s == "Harness"),
        "CHAT-23: {did}; expected the harness segments directly under the title with no \"Harness\" label of their own; on screen: {shown:?}");
    let line = readiness_line(&app).await.unwrap();
    let tree = nodes(&app).await;

    // The page's content: what's right of the Settings list's Harnesses row.
    let sidebar = tree.iter().filter(|n| n.name == "Harnesses & models").min_by_key(|n| n.at[0]).unwrap().right();
    let holders: Vec<&Node> = tree.iter().filter(|n| BUTTONS.contains(&n.role.as_str()) || n.role == "list item").collect();
    let text: Vec<&Node> = tree.iter().filter(|n| n.role == "label" && n.at[0] >= sidebar && n.at[2] > 0 && n.at[3] > 0
        && !holders.iter().any(|h| h.holds(n))).collect();
    let height = |name: &str| text.iter().find(|n| n.name == name).map(|n| n.at[3]);
    let fields: Vec<(&str, Option<i64>)> = FIELDS.iter().map(|f| (*f, height(f))).collect();
    let status = height(&line);
    let title = text.iter().map(|n| n.at[3]).max().unwrap_or(0);
    let titles: Vec<&&Node> = text.iter().filter(|n| n.at[3] + 2 >= title).collect();
    let sizes: Vec<i64> = text.iter().map(|n| n.at[3]).collect();
    let report = format!("text on the page (label, height): {:?}", text.iter().map(|n| (&n.name, n.at[3])).collect::<Vec<_>>());

    assert!(titles.len() == 1, "CHAT-23: {did}; expected one title, the page's largest text, shown once; found {:?} at the largest height {title}; {report}",
        titles.iter().map(|n| &n.name).collect::<Vec<_>>());
    let field = fields.iter().map(|(_, h)| h.unwrap_or(0)).max().unwrap_or(0);
    assert!(fields.iter().all(|(_, h)| h.is_some_and(|h| (h - field).abs() <= 2 && h + 2 < title)),
        "CHAT-23: {did}; expected the field labels one size, smaller than the title ({title}); field label heights {fields:?}; {report}");
    assert!(status.is_some_and(|s| s + 1 < field),
        "CHAT-23: {did}; expected the readiness line {line:?} (secondary text) smaller than the field labels ({field}); its height {status:?}; {report}");
    let mut kinds: Vec<i64> = Vec::new();
    for s in sizes { if !kinds.iter().any(|k| (k - s).abs() <= 2) { kinds.push(s); } }
    assert!(kinds.len() <= 3, "CHAT-23: {did}; expected text in three sizes only; found heights {kinds:?}; {report}");

    let s = shade(&app, &["Model", &line]).await;
    assert!(s.get(line.as_str()).zip(s.get("Model")).is_some_and(|(l, h)| l < h),
        "CHAT-23: {did}; expected the readiness line {line:?} dimmer than the Model label; contrasts {s:?}");
}

/// CHAT-24, AGENT-4: compare the dominant RGB inside each option before and during hover.
#[tokio::test]
async fn inspected_segment_and_model_use_gray_on_a_darker_menu() {
    let app = App::start("agy", &[], &[]).await;
    app.click_dot().await;
    app.click("Settings").await;
    app.click("agy").await;
    app.click("gemini-4-hydrogen").await;
    for (picked, other) in [("agy", "claude"), ("gemini-4-hydrogen", "gemini-4-neon")] {
        desktop(app.pid(), &["away"]).await;
        let colors = async |action: &str| {
            let out = desktop(app.pid(), &[action, other, picked]).await;
            serde_json::from_slice::<HashMap<String, [i32; 3]>>(&out.stdout).unwrap_or_default()
        };
        let normal = colors("background").await;
        let hovered = colors("mouseover").await;
        let light = |rgb: &[i32; 3]| rgb.iter().sum::<i32>();
        let gray = |[r,g,b]: &[i32; 3]| (r-g).abs().max((g-b).abs()).max((b-r).abs()) < 20;
        assert!(normal.get(picked).zip(normal.get(other)).zip(hovered.get(other))
            .is_some_and(|((p,o),h)| gray(p) && light(p) > light(o) && light(h) > light(o)),
            "CHAT-24: selected {picked}, hovered {other}; expected gray selection and lighter hover than idle; RGB before {normal:?}, during {hovered:?}");
    }
}
