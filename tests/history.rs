//! The desktop's history (specs/history.md): importing a legacy JSON-lines history into its database,
//! refusing to lose or combine histories, `saambha history-export`, and long histories in the chat.
//! Needs a desktop session (or xvfb-run) with its accessibility bus. HIST-5 measures memory, so it runs
//! on demand: `cargo test --test history -- --ignored`.

mod support;

/// How long (SAAMBHA_TOAST_SECONDS) toasts last where a test looks at one: longer than any test takes.
const TOAST_LONG: &str = "600";

use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Map, Value, json};
use support::model::{Answer, Model};
use support::{App, HERE, desktop, eventually, exchanges, history_export, prepare_work};

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

fn number(below: u64) -> u64 {
    RandomState::new().hash_one(1u8) % below
}

/// [n] legacy exchanges across two fresh conversations, every few sharing a timestamp.
fn legacy(n: usize) -> Vec<Value> {
    let sessions = [format!("hist-{}", word()), format!("hist-{}", word())];
    let start = 1_700_000_000 + number(1_000_000);
    (0..n).map(|i| json!({
        "time": start + (i / 3) as u64, "said": format!("{} {} {i}", word(), word()),
        "reply": format!("Logged {} {i}.", word()), "session": sessions[i % 2],
    })).collect()
}

fn lines(history: &[Value]) -> String {
    history.iter().map(|e| format!("{e}\n")).collect()
}

/// [exchange] without its empty optional fields, which an export may omit.
fn trimmed(exchange: &Value) -> Value {
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    };
    Value::Object(exchange.as_object().unwrap().iter().filter(|(_, v)| !empty(v)).map(|(k, v)| (k.clone(), v.clone())).collect::<Map<_, _>>())
}

/// Whether [a] and [b] are the same, numbers by value (1700000000 and 1700000000.0 alike).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-6,
        _ => a == b,
    }
}

/// Whether [exported] holds every field of [seeded], with the same value.
fn keeps(exported: &Value, seeded: &Value) -> bool {
    trimmed(seeded).as_object().unwrap().iter().all(|(k, v)| same(&exported[k], v))
}

/// HIST-3's preserving of [seeded] in [exported], in order: why not, if it doesn't.
fn check_kept(id: &str, what: &str, seeded: &[Value], exported: &[Value]) {
    assert_eq!(exported.len(), seeded.len(), "{id}: {what}; expected `saambha history-export` to write its {} exchanges; it wrote {}: {exported:#?}", seeded.len(), exported.len());
    for (i, (s, e)) in seeded.iter().zip(exported).enumerate() {
        assert!(keeps(e, s), "{id}: {what}; expected exchange {} of the export (in insertion order) to be {s}; it was {e}", i + 1);
    }
}

async fn start(work: tempfile::TempDir, extra: &[(&str, &str)], what: &str) -> App {
    App::try_start(work, "claude", extra).await.unwrap_or_else(|f| panic!("HIST-1: {what}; expected it to start; {f:?}"))
}

fn bytes(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

/// HIST-1, HIST-3
#[tokio::test]
async fn a_legacy_history_is_imported_in_order_archived_and_never_duplicated() {
    let seeded = legacy(12);
    let work = prepare_work(&seeded);
    let file = work.path().join("history.jsonl");
    // Legacy profiles may pad a line's edges with NULs before its LF or CRLF: one of each, at random.
    let (lf, crlf) = (1 + number(5) as usize, 6 + number(5) as usize);
    let mut original = Vec::new();
    for (i, e) in seeded.iter().enumerate() {
        let pad = |n: usize| vec![0u8; n];
        match i {
            _ if i == lf => { original.extend(pad(2)); original.extend(e.to_string().bytes()); original.extend(pad(3)); original.extend(b"\n"); }
            _ if i == crlf => { original.extend(pad(1)); original.extend(e.to_string().bytes()); original.extend(pad(2)); original.extend(b"\r\n"); }
            _ => { original.extend(e.to_string().bytes()); original.extend(b"\n"); }
        }
    }
    std::fs::write(&file, &original).unwrap();
    let what = format!("first start with SAAMBHA_HISTORY_FILE={} holding {} legacy exchanges, line {} NUL-padded at both edges before LF and line {} before CRLF",
        file.display(), seeded.len(), lf + 1, crlf + 1);
    let app = start(work, &[], &what).await;

    let db = app.work.path().join("history.jsonl.sqlite3");
    assert!(db.is_file(), "HIST-1: {what}; expected its database at {} (the custom path with .sqlite3 appended); not there", db.display());
    let archive = app.work.path().join("history.jsonl.pre-sqlite");
    assert!(bytes(&archive).as_deref() == Some(&original[..]),
        "HIST-1: {what}; expected the original archived byte for byte at {}; it holds {:?}", archive.display(), bytes(&archive).map(|b| String::from_utf8_lossy(&b).into_owned()));
    check_kept("HIST-1", &what, &seeded, &app.history());

    let typed = format!("{} {}", word(), word());
    let (status, reply) = app.device(HERE, None).post("/command", Some(json!({"text": typed, "speak": "none", "typed": true}))).await;
    assert_eq!(status, StatusCode::OK, "test setup: sent POST /command {typed:?}; got {status} {reply}");
    assert!(eventually(async || app.history().len() == seeded.len() + 1).await,
        "HIST-1: {what}, then sent {typed:?}; expected {} exchanges in the export; got {:#?}", seeded.len() + 1, app.history());
    let before = app.history();
    assert!(before.last().unwrap().to_string().contains(&typed), "HIST-3: sent {typed:?} last; expected it the export's last exchange; got {}", before.last().unwrap());

    let mut app = app;
    for n in 1..=2 {
        app = app.restart(&[]).await;
        assert_eq!(app.history(), before, "HIST-1: {what}, sent {typed:?}, then restarted {n} time(s); expected the same history, nothing lost or duplicated");
    }
}

/// HIST-1, HIST-3
#[tokio::test]
async fn the_default_history_file_is_imported_beside_itself() {
    let seeded = legacy(5);
    let work = prepare_work(&[]);
    std::fs::remove_file(work.path().join("history.jsonl")).unwrap();
    let dir = work.path().join(".local/share/saambha");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("history.jsonl"), lines(&seeded)).unwrap();
    let what = format!("first start with no SAAMBHA_HISTORY_FILE and {} legacy exchanges at ~/.local/share/saambha/history.jsonl", seeded.len());
    let app = start(work, &[("HISTORY_FILE", "")], &what).await;

    assert!(dir.join("history.sqlite3").is_file(), "HIST-1: {what}; expected its database at ~/.local/share/saambha/history.sqlite3; not there");
    assert_eq!(bytes(&dir.join("history.jsonl.pre-sqlite")).as_deref(), Some(lines(&seeded).as_bytes()),
        "HIST-1: {what}; expected the original archived byte for byte at ~/.local/share/saambha/history.jsonl.pre-sqlite");
    let out = history_export(app.work.path(), None);
    assert!(out.status.success(), "HIST-3: {what}; `saambha history-export` with the default file failed: {}", String::from_utf8_lossy(&out.stderr));
    check_kept("HIST-1", &what, &seeded, &exchanges(&out.stdout));
}

/// HIST-1
#[tokio::test]
async fn a_fresh_profile_needs_no_history_file() {
    let work = prepare_work(&[]);
    std::fs::remove_file(work.path().join("history.jsonl")).unwrap();
    let what = "first start with no history file at SAAMBHA_HISTORY_FILE";
    let app = start(work, &[], what).await;
    assert_eq!(app.history(), Vec::<Value>::new(), "HIST-1: {what}; expected an empty history");
    let typed = format!("{} {}", word(), word());
    let (status, reply) = app.device(HERE, None).post("/command", Some(json!({"text": typed, "speak": "none", "typed": true}))).await;
    assert_eq!(status, StatusCode::OK, "test setup: sent POST /command {typed:?}; got {status} {reply}");
    assert!(eventually(async || app.history().len() == 1).await, "HIST-1: {what}, then sent {typed:?}; expected 1 exchange; got {:#?}", app.history());
    let app = app.restart(&[]).await;
    let kept = app.history();
    assert!(kept.len() == 1 && kept[0].to_string().contains(&typed), "HIST-1: {what}, sent {typed:?}, restarted; expected just that exchange; got {kept:#?}");
}

/// Whether [report] names line [n] as such ("line 4", "line: 4", "line #4"), not just any 4.
fn names_line(report: &str, n: usize) -> bool {
    let report = report.to_lowercase();
    report.match_indices("line").any(|(at, _)| {
        let rest = report[at + 4..].trim_start_matches([' ', ':', '#']);
        rest.starts_with(&n.to_string()) && !rest[n.to_string().len()..].starts_with(|c: char| c.is_ascii_digit())
    })
}

/// HIST-2
#[tokio::test]
async fn a_bad_line_stops_the_import_names_its_number_and_can_be_retried() {
    let seeded = legacy(8);
    let bad = 2 + number(6) as usize; // 1-based, not the first
    let secret = format!("secret-{}-{}", word(), word());
    let mut text: Vec<String> = seeded.iter().map(Value::to_string).collect();
    text[bad - 1] = format!("{{\"said\": \"{secret}\", \"reply\": ");
    let broken = text.iter().map(|l| format!("{l}\n")).collect::<String>();
    let work = prepare_work(&[]);
    let file = work.path().join("history.jsonl");
    std::fs::write(&file, &broken).unwrap();
    let what = format!("first start with a legacy history whose line {bad} of {} is cut-off JSON holding {secret:?}", seeded.len());

    let failed = match App::try_start(work, "claude", &[]).await {
        Ok(app) => panic!("HIST-2: {what}; expected startup to report it couldn't import every exchange; it started, with history {:#?}; {}", app.history(), app.report()),
        Err(failed) => failed,
    };
    assert!(names_line(&failed.report, bad), "HIST-2: {what}; expected startup to name line {bad}; it reported {}", failed.report);
    assert!(!failed.report.contains(&secret), "HIST-2: {what}; expected the report not to expose the line's contents; it reported {}", failed.report);
    let dir = failed.work.path();
    assert_eq!(std::fs::read_to_string(dir.join("history.jsonl")).ok().as_deref(), Some(broken.as_str()), "HIST-2: {what}; expected the original left intact");
    assert!(!dir.join("history.jsonl.pre-sqlite").exists(), "HIST-2: {what}; expected no archive of an import that failed");

    std::fs::write(dir.join("history.jsonl"), lines(&seeded)).unwrap();
    let app = start(failed.work, &[], &format!("{what}, then line {bad} corrected")).await;
    check_kept("HIST-2", &format!("{what}, then line {bad} corrected and started again"), &seeded, &app.history());
}

/// Whether the failed start itself said why: its own stderr or log lines (none from earlier starts), in
/// whatever words.
fn reported(failed: &support::StartFailure) -> bool {
    failed.report.chars().any(char::is_alphabetic)
}

/// A profile that has imported [seeded] and quit: its files.
async fn imported(seeded: &[Value]) -> tempfile::TempDir {
    start(prepare_work(seeded), &[], "first start with a legacy history").await.stop()
}

/// Every file in [dir] and its bytes.
fn snapshot(dir: &Path) -> Vec<(std::ffi::OsString, Vec<u8>)> {
    let mut all: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.path().is_file())
        .map(|e| (e.file_name(), std::fs::read(e.path()).unwrap_or_default())).collect();
    all.sort();
    all
}

/// HIST-2
#[tokio::test]
async fn a_missing_database_beside_its_archive_is_an_error() {
    let work = imported(&legacy(4)).await;
    std::fs::remove_file(work.path().join("history.jsonl.sqlite3")).unwrap();
    let archive = std::fs::read(work.path().join("history.jsonl.pre-sqlite")).unwrap();
    let what = "imported a legacy history, quit, deleted history.jsonl.sqlite3 (its archive history.jsonl.pre-sqlite still there) and started again";
    match App::try_start(work, "claude", &[]).await {
        Ok(app) => panic!("HIST-2: {what}; expected an explicit error; it started with history {:#?}", app.history()),
        Err(failed) => {
            assert!(reported(&failed), "HIST-2: {what}; expected an explicit error; it reported {:?}", failed.report);
            assert_eq!(bytes(&failed.work.path().join("history.jsonl.pre-sqlite")), Some(archive), "HIST-2: {what}; expected the archive left intact");
        }
    }
}

/// HIST-2
#[tokio::test]
async fn a_second_legacy_history_beside_a_database_is_an_error() {
    let (first, second) = (legacy(3), legacy(3));
    let work = imported(&first).await;
    std::fs::write(work.path().join("history.jsonl"), lines(&second)).unwrap();
    let db = bytes(&work.path().join("history.jsonl.sqlite3"));
    let what = "imported a legacy history, quit, put a different legacy history at SAAMBHA_HISTORY_FILE and started again";
    match App::try_start(work, "claude", &[]).await {
        Ok(app) => panic!("HIST-2: {what}; expected an explicit error, not a replaced or combined history; it started with {:#?}", app.history()),
        Err(failed) => {
            let dir = failed.work.path();
            assert!(reported(&failed), "HIST-2: {what}; expected an explicit error; it reported {:?}", failed.report);
            assert_eq!(std::fs::read_to_string(dir.join("history.jsonl")).ok(), Some(lines(&second)), "HIST-2: {what}; expected the new legacy file left intact");
            assert_eq!(bytes(&dir.join("history.jsonl.sqlite3")), db, "HIST-2: {what}; expected the database left as it was");
        }
    }
}

/// HIST-3
#[tokio::test]
async fn export_without_a_database_fails_and_explains() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join(format!("{}.jsonl", word()));
    let out = history_export(home.path(), Some(&file));
    assert!(!out.status.success() && !String::from_utf8_lossy(&out.stderr).trim().is_empty(),
        "HIST-3: ran `saambha history-export` with SAAMBHA_HISTORY_FILE={} and no database; expected it to fail with an explanatory error; got {:?}, stdout {:?}, stderr {:?}",
        file.display(), out.status, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!Path::new(&format!("{}.sqlite3", file.display())).exists(), "HIST-3: ran `saambha history-export` with no database; expected it to create none");
}

/// HIST-3, HIST-1
#[tokio::test]
async fn export_leaves_history_alone_and_seeds_a_fresh_profile() {
    // An exchange as the app makes it: titled, with steps and usage; the steps' and usage's field names are
    // the app's, read back from its export.
    let title = format!("{} {}", word(), word());
    let model = Model::start(Answer::Text(title.clone())).await;
    let builtin = format!("model-{}", word());
    let app = start(prepare_work(&[]), &[("OLLAMA_URL", &model.url), ("BUILTIN_MODEL", &builtin)], "a fresh profile").await;
    let command = json!({"text": format!("{} {}", word(), word()), "speak": "none", "typed": true});
    let (status, reply) = app.device(HERE, None).post("/command", Some(command.clone())).await;
    assert_eq!(status, StatusCode::OK, "test setup: sent POST /command {command}; got {status} {reply}");
    let done = async || { let h = app.history(); h.len() == 1 && h[0]["title"] == json!(title) };
    assert!(eventually(done).await, "HIST-3, CHAT-12: sent POST /command {command} (the model titling it {title:?}); expected it kept with title {title:?}; history: {:#?}", app.history());
    let made = app.history();
    let what = format!("sent POST /command {command} (titled {title:?}, the fake agent taking a Skill step and reporting usage)");
    let text = made[0].to_string();
    assert!(text.contains("spotify") && text.contains("3000"), "HIST-3: {what}; expected its export to keep the steps (the Skill spotify) and the usage (3000 cache-read tokens); it wrote {}", made[0]);
    drop(app);

    // Seeded back with fractional, equal and integer-or-float timestamps, and an automatic prompt.
    let t = 1_600_000_000 + number(1_000_000);
    let mut seeded = made.clone();
    seeded[0]["time"] = json!(t as f64 + 0.25);
    let origin = format!("hist-source-{}", word());
    seeded.push(json!({"time": t + 1, "said": format!("{} {}", word(), word()), "reply": format!("{}.", word()),
        "session": made[0]["session"], "origin": origin}));
    seeded.push(json!({"time": (t + 1) as f64, "said": format!("{} {}", word(), word()), "reply": format!("{}.", word()),
        "session": made[0]["session"], "automatic": true}));
    let work = imported(&seeded).await;
    let before = snapshot(work.path());
    let out = history_export(work.path(), Some(&work.path().join("history.jsonl"))); // with no display
    let seeding = format!("{what}; exported, then seeded a fresh profile with that, times {}, {} and {} (equal, integer vs float), an exchange copied from conversation {origin} (its origin) and an automatic prompt; quit; exported again",
        seeded[0]["time"], seeded[1]["time"], seeded[2]["time"]);
    assert!(out.status.success(), "HIST-3: {seeding}; `saambha history-export` failed: {}", String::from_utf8_lossy(&out.stderr));
    let after = snapshot(work.path());
    let changed: Vec<_> = before.iter().chain(&after).filter(|f| !(before.contains(f) && after.contains(f))).map(|f| f.0.clone()).collect();
    assert!(changed.is_empty(), "HIST-3: {seeding}, the app quit and no display; expected `saambha history-export` to leave its files as they were; it changed or made {changed:?}");
    let again = exchanges(&out.stdout);
    check_kept("HIST-3", &seeding, &seeded, &again);
}

/// HIST-4, CHAT-8, CHAT-9, CHAT-14
#[tokio::test]
async fn a_branch_outlives_its_deleted_source_across_restarts() {
    let seeded = legacy(4);
    let source = seeded[0]["session"].as_str().unwrap().to_string();
    let seeded: Vec<Value> = seeded.into_iter().map(|mut e| { e["session"] = json!(source); e }).collect();
    let app = App::start("claude", &[("OPEN_CONVERSATION", &source)], &seeded).await;
    show_chat(&app).await;
    let branch = format!("carry on {}", word());
    app.write("agent/claude_reply", &json!({"say": format!("Branching {}", word()), "branch": branch}).to_string());
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    // That run branches; the next, the branch's own message in the copy, hangs, so it can't branch again.
    let calls = || app.file("agent/claude_calls.jsonl").lines().count();
    assert!(eventually(async || calls() >= 1).await, "CHAT-14: typed {typed:?}; the agent was never run for it");
    app.write("agent/claude_mode", "hang");
    let copy = async || app.history().into_iter().find(|e| e["session"] != json!(source)).and_then(|e| e["session"].as_str().map(String::from));
    let what = format!("opened conversation {source} ({} exchanges), typed {typed:?}, the agent answering with branch {branch:?}", seeded.len());
    assert!(eventually(async || copy().await.is_some()).await, "CHAT-14: {what}; expected a copy of the conversation in the history; got {:#?}", app.history());
    let copy = copy().await.unwrap();
    let in_copy = |h: &[Value]| h.iter().filter(|e| e["session"] == json!(copy)).cloned().collect::<Vec<_>>();
    std::fs::remove_file(app.work.path().join("agent/claude_reply")).unwrap(); // no more branches
    std::fs::remove_file(app.work.path().join("agent/claude_mode")).unwrap();

    // The toast lasts while it's looked for; exiting dismisses it.
    let app = app.restart(&[("OPEN_CONVERSATION", &source), ("TOAST_SECONDS", TOAST_LONG)]).await;
    show_chat(&app).await;
    let title = seeded[0]["said"].as_str().unwrap().to_string();
    // The branch may share its title: the open (selected) row is the source's.
    let deleting = format!("CHAT-9: {what}, restarted on {source}, then picked Delete in its row's menu");
    if let Err(why) = app.row_menu(&title, "selected", "Delete").await {
        panic!("CHAT-8: {what}, restarted on {source}; hovered its (selected) row {title:?}, clicked its Conversation menu button and expected Delete offered: {why}");
    }
    let toast = async || { let s = app.on_screen().await; s.iter().any(|x| x.contains(&format!("Deleted {title}"))) && s.iter().any(|x| x == "Undo") };
    assert!(app.until(&deleting, toast).await, "{deleting}; expected a toast \"Deleted {title}\" with Undo (toasts set to last {TOAST_LONG}s); on screen: {:?}", app.on_screen().await);
    let app = app.restart(&[("OPEN_CONVERSATION", &copy)]).await; // exiting dismisses the toast: deleted for good
    let did = format!("{what}, then deleted {source} (its row's menu, Delete) and restarted");
    let kept = app.history();
    assert!(kept.iter().all(|e| e["session"] != json!(source)), "CHAT-9: {did}; expected {source} erased from the history; got {kept:#?}");
    let copied = in_copy(&kept);
    for e in &seeded {
        assert!(copied.iter().any(|c| c["said"] == e["said"] && c["reply"] == e["reply"] && c["origin"] == json!(source)),
            "HIST-4, HIST-3: {did}; expected the branch {copy} to keep its own copy of {e}, its origin {source}; it holds {copied:#?}");
    }
    show_chat(&app).await;
    let last = seeded.last().unwrap()["reply"].as_str().unwrap().to_string();
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&branch) || s.contains(&last))).await,
        "HIST-4: {did}, opening the branch {copy}; expected its history on screen; on screen: {:?}", app.on_screen().await);
}

/// Shows the chat (clicking the dot only if it's hidden).
async fn show_chat(app: &App) {
    let shown = async || app.on_screen().await.iter().any(|s| s == "New conversation" || s == "Conversations");
    if !eventually(shown).await { app.click_dot().await; }
}

/// The positions in [replies] of those on screen, in the order shown.
async fn shown(app: &App, replies: &[String]) -> Vec<usize> {
    app.on_screen().await.iter().filter_map(|s| replies.iter().position(|r| s.contains(r.as_str()))).collect()
}

/// HIST-4
#[tokio::test]
async fn a_long_conversation_opens_at_its_latest_and_scrolls_up_through_all_of_it() {
    const N: usize = 150;
    let session = format!("hist-{}", word());
    let start_at = 1_700_000_000 + number(1_000_000);
    let marker = word();
    let history: Vec<Value> = (0..N).map(|i| json!({
        "time": start_at + (i / 4) as u64, "said": format!("{} {}", word(), word()),
        "reply": format!("Logged {marker} {} {i:03}.", word()), "session": session,
    })).collect();
    let replies: Vec<String> = history.iter().map(|e| e["reply"].as_str().unwrap().to_string()).collect();
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session)], &history).await;
    show_chat(&app).await;
    let what = format!("opened a conversation of {N} exchanges, every 4 with the same timestamp");
    assert!(eventually(async || shown(&app, &replies).await.contains(&(N - 1))).await,
        "HIST-4: {what}; expected its latest reply {:?} on screen; on screen: {:?}", replies[N - 1], app.on_screen().await);

    let prefix = format!("Logged {marker} ");
    let mut seen = [false; N];
    let look = async |seen: &mut [bool; N], did: &str| -> Vec<usize> {
        let now = shown(&app, &replies).await;
        assert!(now.windows(2).all(|w| w[0] < w[1]), "HIST-4: {what}, {did}; expected its replies shown once each in insertion order; shown (by position in the conversation): {now:?}");
        for &i in &now { seen[i] = true; }
        now
    };
    // A long history may load in pages, older ones at the top, and may let go of newer ones meanwhile: up to
    // the start, a page at a time, then back down to the end.
    let mut before = look(&mut seen, "as opened").await;
    for (did, to) in [("scrolled up", 0.0), ("scrolled back down", 1.0)] {
        loop {
            let done = if to == 0.0 { seen[0] && before.first() == Some(&0) } else { before.last() == Some(&(N - 1)) && seen.iter().all(|&s| s) };
            if done { break; }
            let at: Value = serde_json::from_str(&String::from_utf8_lossy(&desktop(app.pid(), &["scroll", &prefix]).await.stdout)).unwrap_or_default();
            let (now_at, max, page) = (at["at"].as_f64().unwrap_or(0.0), at["max"].as_f64().unwrap_or(0.0), at["page"].as_f64().unwrap_or(1.0));
            let step = if to == 0.0 { now_at - page * 0.8 } else { now_at + page * 0.8 };
            let fraction = (step / (max - page).max(1.0)).clamp(0.0, 1.0);
            desktop(app.pid(), &["scroll", &prefix, &fraction.to_string()]).await;
            let moved = eventually(async || shown(&app, &replies).await != before).await;
            if !moved { break; } // nothing further that way
            before = look(&mut seen, did).await;
        }
    }
    let missing: Vec<usize> = (0..N).filter(|&i| !seen[i]).collect();
    assert!(missing.is_empty(), "HIST-4: {what} and scrolled up to its start; expected every exchange shown along the way; never saw exchanges {missing:?} (0-based)");

    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    assert!(eventually(async || app.history().len() == N + 1).await, "HIST-4: {what} and typed {typed:?}; expected one exchange added; history: {} exchanges", app.history().len());
    let after = app.history();
    check_kept("HIST-4", &format!("{what} and typed {typed:?}"), &history, &after[..N]);
    assert!(after[N]["session"] == json!(session) && after[N].to_string().contains(&typed),
        "HIST-4: {what} and typed {typed:?}; expected it added to that conversation; got {}", after[N]);
}

/// [pid] and its descendants.
fn processes(pid: u32) -> Vec<u32> {
    let mut all = vec![pid];
    let mut at = 0;
    while at < all.len() {
        let p = all[at];
        for task in std::fs::read_dir(format!("/proc/{p}/task")).into_iter().flatten().flatten() {
            let children = std::fs::read_to_string(task.path().join("children")).unwrap_or_default();
            all.extend(children.split_whitespace().filter_map(|c| c.parse::<u32>().ok()));
        }
        at += 1;
    }
    all
}

/// Memory, MB of PSS, of [pid] and its children.
fn memory_mb(pid: u32) -> f64 {
    processes(pid).into_iter().map(|p| {
        let rollup = std::fs::read_to_string(format!("/proc/{p}/smaps_rollup")).unwrap_or_default();
        rollup.lines().find_map(|l| l.strip_prefix("Pss:")?.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0)
    }).sum::<f64>() / 1024.0
}

/// CPU seconds [pid] and its children have used so far.
fn cpu_seconds(pid: u32) -> f64 {
    processes(pid).into_iter().filter_map(|p| {
        let stat = std::fs::read_to_string(format!("/proc/{p}/stat")).ok()?;
        let f: Vec<&str> = stat.rsplit_once(") ")?.1.split(' ').collect();
        Some((f[11].parse::<f64>().ok()? + f[12].parse::<f64>().ok()?) / 100.0) // utime, stime in USER_HZ
    }).sum()
}

/// HIST-5, COST-2
#[tokio::test]
#[ignore = "seeds 32 MiB of history and measures memory: see tests/history.rs"]
async fn unrelated_large_conversations_stay_out_of_memory() {
    const OTHERS: usize = 200;
    const PER: usize = 32 * 1024 * 1024 / OTHERS; // bytes of chat content per other conversation
    let open = format!("hist-open-{}", word());
    let start_at = 1_700_000_000 + number(1_000_000);
    let filler = |n: usize| (0..n / 8).map(|_| word()).collect::<Vec<_>>().join(" ");
    let mut history = Vec::new();
    for c in 0..OTHERS {
        let session = format!("hist-{c}-{}", word());
        for e in 0..4 {
            let mut exchange = json!({"time": start_at + (c * 4 + e) as u64, "said": filler(PER / 16), "reply": filler(PER * 3 / 16), "session": session});
            if e == 0 { exchange["title"] = json!(format!("{} {}", word(), word())); } // a conversation's title is on its first exchange
            history.push(exchange);
        }
    }
    for e in 0..30 {
        history.push(json!({"time": start_at + 10_000 + e, "said": format!("{} {e}", word()), "reply": format!("Logged {} {e}.", word()), "session": open}));
    }
    let latest = history.last().unwrap()["reply"].as_str().unwrap().to_string();
    let app = App::start("claude", &[("OPEN_CONVERSATION", &open)], &history).await;
    show_chat(&app).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&latest))).await,
        "HIST-5: started with SAAMBHA_OPEN_CONVERSATION={open}; expected that chat open at its latest reply {latest:?}; on screen: {:?}", app.on_screen().await);
    // COST-2 is for a chat left alone: measured once it's quiet (under COST-2's 2% of a core for a second).
    let quiet = async || {
        let before = cpu_seconds(app.pid());
        tokio::time::sleep(Duration::from_secs(1)).await;
        cpu_seconds(app.pid()) - before < 0.02
    };
    let mut settled = false;
    for _ in 0..60 { if quiet().await { settled = true; break; } }
    assert!(settled, "HIST-5, COST-2: a chat of 30 short exchanges open, {OTHERS} other titled conversations holding 32 MiB; expected it to settle under 2% of a core; it never did in a minute");
    let rollup = std::fs::read_to_string(format!("/proc/{}/smaps_rollup", app.pid())).unwrap_or_default();
    assert!(support::running(app.pid() as i32) && rollup.contains("Pss:"), "HIST-5: expected the app still running with its memory readable (/proc/<pid>/smaps_rollup); it isn't");
    let used = memory_mb(app.pid());
    println!("HIST-5: {used:.1} MB PSS");
    assert!(used > 1.0 && used < 60.0, "HIST-5, COST-2: a quiet open chat of 30 short exchanges, with {OTHERS} other titled conversations holding 32 MiB of chat content; expected under 60 MB (PSS); it used {used:.0} MB");
}
