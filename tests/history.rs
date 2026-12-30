//! The desktop's history (specs/history.md): its SQLite database (specs/saambha.sql), refusing a database
//! it can't use, and long histories in the chat.
//! Needs a desktop session (or xvfb-run) with its accessibility bus. HIST-5 measures memory, so it runs
//! on demand: `cargo test --test history -- --ignored`.

mod support;

use support::word;

/// How long (SAAMBHA_TOAST_SECONDS) toasts last where a test looks at one: longer than any test takes.
const TOAST_LONG: &str = "600";

use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Map, Value, json};
use support::{App, HERE, HISTORY_DATABASE, desktop, eventually, prepare_work, read_history, seed_history};

fn number(below: u64) -> u64 {
    RandomState::new().hash_one(1u8) % below
}

/// [n] exchanges across two fresh conversations, every few sharing a timestamp.
fn exchanges(n: usize) -> Vec<Value> {
    let sessions = [format!("hist-{}", word()), format!("hist-{}", word())];
    let start = 1_700_000_000 + number(1_000_000);
    (0..n).map(|i| json!({
        "time": start + (i / 3) as u64, "said": format!("{} {} {i}", word(), word()),
        "reply": format!("Logged {} {i}.", word()), "session": sessions[i % 2],
    })).collect()
}

/// [exchange] without its empty optional fields.
fn trimmed(exchange: &Value) -> Value {
    let empty = |v: &Value| match v {
        Value::Null | Value::Bool(false) => true,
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

/// Whether [kept] holds every field of [seeded], with the same value.
fn keeps(kept: &Value, seeded: &Value) -> bool {
    trimmed(seeded).as_object().unwrap().iter().all(|(k, v)| same(&kept[k], v))
}

/// [id]'s keeping of [seeded] in the database's exchanges [kept], in order: why not, if it doesn't.
fn check_kept(id: &str, what: &str, seeded: &[Value], kept: &[Value]) {
    assert_eq!(kept.len(), seeded.len(), "{id}: {what}; expected its database to hold its {} exchanges; it holds {}: {kept:#?}", seeded.len(), kept.len());
    for (i, (s, e)) in seeded.iter().zip(kept).enumerate() {
        assert!(keeps(e, s), "{id}: {what}; expected exchange {} of the database (in insertion order) to be {s}; it was {e}", i + 1);
    }
}

async fn start(work: tempfile::TempDir, extra: &[(&str, &str)], what: &str) -> App {
    App::try_start(work, "claude", extra).await.unwrap_or_else(|f| panic!("HIST-1: {what}; expected it to start; {f:?}"))
}

fn bytes(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

/// Why the database at [path] isn't in specs/saambha.sql's schema version 5, if it isn't.
fn schema_problem(path: &Path) -> Option<String> {
    let db = match rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(db) => db,
        Err(e) => return Some(format!("it doesn't open as SQLite: {e}")),
    };
    match db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)) {
        Ok(5) => {}
        Ok(v) => return Some(format!("its user_version is {v}, not 5")),
        Err(e) => return Some(format!("it isn't SQLite: {e}")),
    }
    let columns = |table: &str| -> Vec<String> {
        db.prepare(&format!("SELECT name FROM pragma_table_info('{table}')")).unwrap()
            .query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    for (table, wanted) in [
        ("tasks", &["name","description","schedule","prompt","exec","agent","cwd","enabled","catch_up","next_run_at","created_at","updated_at"][..]),
        ("task_runs", &["id","task_name","session","created_at"][..]),
        ("artifacts", &["slug", "latest_version", "updated_at"][..]),
        ("artifact_versions", &["slug", "version", "title", "subtitle", "body_json", "data_json", "created_at"][..]),
        ("conversations", &["id", "session", "title", "first_at", "last_at", "first_answered"][..]),
        ("exchanges", &["id", "conversation_id", "asked_at", "automatic", "said", "reply", "details", "next_command", "steps_json", "usage_json", "origin","session_point"][..]),
    ] {
        let has = columns(table);
        let missing: Vec<&&str> = wanted.iter().filter(|c| !has.iter().any(|h| h == *c)).collect();
        if !missing.is_empty() {
            return Some(format!("its table {table} lacks columns {missing:?} (it has {has:?})"));
        }
    }
    None
}

/// HIST-1
#[tokio::test]
async fn a_fresh_profile_makes_its_database_at_the_default_path_and_keeps_changes() {
    let work = prepare_work(&[]);
    let db = work.path().join(".local/share/saambha/saambha.sqlite3");
    let what = "a fresh profile, no SAAMBHA_DATABASE set";
    let app = start(work, &[("DATABASE", "")], what).await;
    assert!(eventually(async || db.is_file()).await, "HIST-1: {what}; expected it to make its database at ~/.local/share/saambha/saambha.sqlite3; not there");
    if let Some(why) = schema_problem(&db) {
        panic!("HIST-1: {what}; expected the database it made in specs/saambha.sql's schema (user_version 5); {why}");
    }
    assert_eq!(read_history(&db), Vec::<Value>::new(), "HIST-1: {what}; expected an empty history");
    let typed = format!("{} {}", word(), word());
    let (status, reply) = app.device(HERE).post("/commands", Some(json!({"text": typed, "speak": "none", "typed": true}))).await;
    assert_eq!(status, StatusCode::OK, "sent POST /commands {typed:?}; expected 200; got {status} {reply}");
    let kept = async || { let h = read_history(&db); h.len() == 1 && h[0]["said"] == json!(typed) };
    assert!(eventually(kept).await, "HIST-1: {what}, then sent POST /commands {typed:?}; expected it as the database's one exchange (said {typed:?}); it holds {:#?}", read_history(&db));
    let before = read_history(&db);
    let app = app.restart(&[("DATABASE", "")]).await;
    assert_eq!(read_history(&db), before, "HIST-1: {what}, sent {typed:?}, then restarted; expected the same history, nothing lost or duplicated");
    drop(app);
}

/// HIST-1
#[tokio::test]
async fn a_seeded_database_is_shown_and_kept_across_restarts() {
    let mut seeded = exchanges(12);
    let session = seeded[0]["session"].as_str().unwrap().to_string();
    let other = seeded[1]["session"].as_str().unwrap().to_string();
    let title = format!("{} {}", word(), word());
    seeded[0]["title"] = json!(title);
    // Steps and usage as the app writes them (specs/saambha.sql leaves their JSON to it): the fake agent's
    // Skill step and usage, from an exchange it keeps.
    let (steps, usage) = steps_and_usage().await;
    seeded[2]["steps"] = steps;
    seeded[2]["usage"] = usage;
    seeded[4]["next"] = json!(format!("{} {}", word(), word()));
    seeded[6]["automatic"] = json!(true);
    seeded[8]["details"] = json!(json!({"type": "text", "text": word()}).to_string());
    seeded[10]["origin"] = json!(other);
    // steps_json and usage_json in shapes the app doesn't write (an object, not its steps list; a list, not its usage).
    let odd = 4;
    seeded[odd]["steps"] = json!({"unreadable": word(), "n": number(1000)});
    seeded[odd]["usage"] = json!([word(), number(1000)]);
    let last = seeded.iter().rev().find(|e| e["session"] == json!(session)).unwrap()["reply"].as_str().unwrap().to_string();
    let what = format!("started on a database in specs/saambha.sql's schema holding {} exchanges in 2 conversations, written by the test, opening {session}", seeded.len());
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session)], &seeded).await;
    show_chat(&app).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&last))).await,
        "HIST-1: {what}; expected its latest reply {last:?} on screen; on screen: {:?}", app.on_screen().await);
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&title))).await,
        "HIST-1: {what}; expected its title {title:?} listed; on screen: {:?}", app.on_screen().await);
    let wanted: Vec<String> = seeded.iter().enumerate().filter(|(_, e)| e["session"] == json!(session))
        .flat_map(|(i, e)| { let mut w = vec![e["reply"].as_str().unwrap().to_string()]; if i == odd { w.push(e["said"].as_str().unwrap().to_string()); } w })
        .collect();
    let missing = async || { let s = app.on_screen().await; wanted.iter().filter(|w| !s.iter().any(|x| x.contains(w.as_str()))).cloned().collect::<Vec<_>>() };
    assert!(eventually(async || missing().await.is_empty()).await,
        "HIST-1: {what}, its exchange {} (said {:?}) holding steps_json {} and usage_json {} in shapes Saambha doesn't write; expected that exchange shown (said and reply) without its steps or usage, and the rest of {session} as usual; missing from screen: {:?}; on screen: {:?}",
        odd + 1, seeded[odd]["said"], seeded[odd]["steps"], seeded[odd]["usage"], missing().await, app.on_screen().await);
    check_kept("HIST-1", &what, &seeded, &app.history());

    let typed = format!("{} {}", word(), word());
    let (status, reply) = app.device(HERE).post("/commands", Some(json!({"text": typed, "speak": "none", "typed": true}))).await;
    assert_eq!(status, StatusCode::OK, "sent POST /commands {typed:?}; expected 200; got {status} {reply}");
    assert!(eventually(async || app.history().len() == seeded.len() + 1).await,
        "HIST-1: {what}, then sent {typed:?}; expected {} exchanges in the database; got {:#?}", seeded.len() + 1, app.history());
    let before = app.history();
    assert!(before.last().unwrap()["said"] == json!(typed), "HIST-1: sent {typed:?} last; expected it the database's last exchange; got {}", before.last().unwrap());
    let mut app = app;
    for n in 1..=2 {
        app = app.restart(&[("OPEN_CONVERSATION", &session)]).await;
        assert_eq!(app.history(), before, "HIST-1: {what}, sent {typed:?}, then restarted {n} time(s); expected the same history, nothing lost or duplicated");
    }
}

/// The steps and usage the app keeps of a command the fake agent answers (with a Skill step and usage).
async fn steps_and_usage() -> (Value, Value) {
    let app = start(prepare_work(&[]), &[], "a fresh profile").await;
    let command = json!({"text": format!("{} {}", word(), word()), "speak": "none", "typed": true});
    let (status, reply) = app.device(HERE).post("/commands", Some(command.clone())).await;
    assert_eq!(status, StatusCode::OK, "test setup: sent POST /commands {command}; got {status} {reply}");
    let made = async || app.history().first().is_some_and(|e| e["reply"].is_string());
    assert!(eventually(made).await, "HIST-1: sent POST /commands {command}; expected it kept, answered, in the database; it holds {:#?}", app.history());
    let e = app.history().remove(0);
    let text = e.to_string();
    assert!(text.contains("spotify") && text.contains("3000"), "HIST-1: sent POST /commands {command}, the fake agent taking a Skill (spotify) step and reporting 3000 cache-read tokens; expected its steps and usage kept in the database (steps_json, usage_json); it holds {e}");
    (e["steps"].clone(), e["usage"].clone())
}

/// HIST-2: [contents] at the history database stop startup with an error naming the file, left byte for byte.
async fn refused(what: &str, contents: Vec<u8>) {
    let work = prepare_work(&[]);
    let db = work.path().join(HISTORY_DATABASE);
    std::fs::write(&db, &contents).unwrap();
    match App::try_start(work, "claude", &[]).await {
        Ok(app) => panic!("HIST-2: {what}; expected startup stopped with an error naming {}; it started; {}", db.display(), app.report()),
        Err(failed) => {
            assert!(failed.exited.is_some(), "HIST-2: {what}; expected startup stopped with an error; it kept running without answering; it reported {:?}", failed.report);
            assert!(failed.report.contains(&db.to_string_lossy().into_owned()),
                "HIST-2: {what}; expected its error to name the file {}; it reported {:?}", db.display(), failed.report);
            assert!(bytes(&failed.work.path().join(HISTORY_DATABASE)) == Some(contents),
                "HIST-2: {what}; expected {} left byte for byte as it was; it changed", db.display());
        }
    }
}

/// HIST-2
#[tokio::test]
async fn a_history_file_that_isnt_sqlite_stops_startup() {
    let text = format!("{{\"said\": \"{}\", \"reply\": \"{}\"}}\n", word(), word());
    refused(&format!("started with a history database holding JSON text ({text:?}), not SQLite"), text.into_bytes()).await;
}

/// HIST-2
#[tokio::test]
async fn a_database_of_another_schema_version_stops_startup() {
    for version in [-1, 6, 7 + number(1000) as i64] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        seed_history(&path, &exchanges(3));
        rusqlite::Connection::open(&path).unwrap().execute_batch(&format!("PRAGMA user_version = {version};")).unwrap();
        refused(&format!("started with a history database in specs/saambha.sql's tables but user_version {version}"), std::fs::read(&path).unwrap()).await;
    }
}

/// HIST-2
#[tokio::test]
async fn an_empty_version_zero_database_stops_startup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    // Force SQLite to write a real header even though there are no tables.
    rusqlite::Connection::open(&path).unwrap().execute_batch("PRAGMA user_version = 0;").unwrap();
    refused("started with an empty SQLite database at user_version 0", std::fs::read(path).unwrap()).await;
}

/// HIST-2
#[tokio::test]
async fn a_populated_version_zero_wal_database_stops_startup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let db = rusqlite::Connection::open(&path).unwrap();
    let mode: String = db.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0)).unwrap();
    assert_eq!(mode, "wal", "HIST-2: expected SQLite to enable WAL for the version-0 fixture");
    db.execute_batch("CREATE TABLE notes (body TEXT);").unwrap();
    db.execute("INSERT INTO notes VALUES (?)", [word()]).unwrap();
    // Checkpoint the row into the main file before taking the byte snapshot.
    db.close().unwrap();
    refused("started with a populated WAL-mode SQLite database at user_version 0", std::fs::read(path).unwrap()).await;
}

/// HIST-4, CHAT-8, CHAT-9, CHAT-14
#[tokio::test]
async fn a_branch_outlives_its_deleted_source_across_restarts() {
    let seeded = exchanges(4);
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
            "HIST-4: {did}; expected the branch {copy} to keep its own copy of {e}, its origin {source}; it holds {copied:#?}");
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
    let mut replies: Vec<String> = history.iter().map(|e| e["reply"].as_str().unwrap().to_string()).collect();
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session)], &history).await;
    show_chat(&app).await;
    let what = format!("opened a conversation of {N} exchanges, every 4 with the same timestamp");
    assert!(eventually(async || shown(&app, &replies).await.contains(&(N - 1))).await,
        "HIST-4: {what}; expected its latest reply {:?} on screen; on screen: {:?}", replies[N - 1], app.on_screen().await);

    let prefix = format!("Logged {marker} ");
    let traverse = async |phase: &str, replies: &[String]| {
        let mut seen = vec![false; replies.len()];
        let what = format!("{what}, {phase}");
        let look = async |seen: &mut [bool], did: &str| -> Vec<usize> {
            let now = shown(&app, replies).await;
            assert!(!now.is_empty() && now.windows(2).all(|w| w[0] + 1 == w[1]), "HIST-4: {what}, {did}; expected its replies shown once each without gaps in insertion order; shown (by position in the conversation): {now:?}");
            for &i in &now { seen[i] = true; }
            now
        };
        // A long history may load in pages, older ones at the top, and may let go of newer ones meanwhile: up to
        // the start, a page at a time, then back down to the end.
        let mut before = look(&mut seen, "as opened").await;
        for (did, to) in [("scrolled up", 0.0), ("scrolled back down", 1.0)] {
            for _ in 0..2 * N {
                let done = if to == 0.0 { seen[0] && before.first() == Some(&0) } else { before.last() == Some(&(replies.len() - 1)) && seen.iter().all(|&s| s) };
                if done { break; }
                // SHOWING can include offscreen rows. Moving one viewport within a loaded
                // batch needn't change those names. Scroll to the batch edge instead.
                let out = desktop(app.pid(), &["scroll", &prefix, &to.to_string()]).await;
                assert!(out.status.success(), "HIST-4: {what}, {did}; expected to set the scrollbar to {to}; got {out:?}");
                let started = std::time::Instant::now();
                loop {
                    let next = look(&mut seen, did).await;
                    if next != before {
                        before = next;
                        break;
                    }
                    assert!(started.elapsed() < Duration::from_secs(10),
                        "HIST-4: {what}, {did} once to the edge; expected another page within 10s; still showing {before:?}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            let missing: Vec<usize> = (0..replies.len()).filter(|&i| !seen[i]).collect();
            let edge = if to == 0.0 { 0 } else { replies.len() - 1 };
            assert!(missing.is_empty() && before.contains(&edge),
                "HIST-4: {what}, {did}; expected to reach reply {edge} without skipping exchanges; last shown {before:?}, never saw {missing:?} (0-based)");
        }
    };
    traverse("as opened", &replies).await;

    let fresh = format!("{prefix}{} new.", word());
    app.write("agent/claude_reply", &json!({"say": fresh}).to_string());
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    assert!(eventually(async || app.history().len() == N + 1).await, "HIST-4: {what} and typed {typed:?}; expected one exchange added; history: {} exchanges", app.history().len());
    let after = app.history();
    check_kept("HIST-4", &format!("{what} and typed {typed:?}"), &history, &after[..N]);
    assert!(after[N]["session"] == json!(session) && after[N].to_string().contains(&typed),
        "HIST-4: {what} and typed {typed:?}; expected it added to that conversation; got {}", after[N]);
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&fresh))).await,
        "HIST-4: {what} and typed {typed:?}; expected refreshed chat with {fresh:?}; saw {:?}", app.on_screen().await);
    replies.push(fresh);
    traverse("after the new reply refreshed the chat", &replies).await;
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
        "HIST-5: started with --open-conversation {open}; expected that chat open at its latest reply {latest:?}; on screen: {:?}", app.on_screen().await);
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

async fn two_chats(n: usize) -> (App, String, String) {
    let (a, b) = (word(), word());
    let mut history = Vec::new();
    for name in [&a, &b] {
        for i in 0..n {
            // Make even a small initial page tall enough to scroll in the long chats.
            history.push(json!({"session": name, "time": 1_700_000_000 + i,
                "said": if n > 2 { word().repeat(50) } else { word() }, "reply": format!("Logged {name} {i}.")}));
        }
        let first = history.len() - n;
        history[first]["title"] = json!(name);
    }
    let app = App::start("claude", &[("OPEN_CONVERSATION", &a)], &history).await;
    show_chat(&app).await;
    let last = format!("Logged {a} {}.", n - 1);
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&last))).await,
        "HIST-4: opened {a}; expected {last}; saw {:?}", app.on_screen().await);
    (app, a, b)
}

/// CHAT-2, HIST-4
#[tokio::test]
async fn switching_during_scroll_loads_only_the_new_history() {
    let (app, a, b) = two_chats(100).await;
    let what = format!("CHAT-2, HIST-4: scrolled {a} to the top and immediately picked {b}");
    let old = format!("Logged {a} ");
    let new = format!("Logged {b} ");
    assert!(eventually(async || {
        let out = desktop(app.pid(), &["scroll-and-pick", &old, &b]).await;
        assert_ne!(out.status.code(), Some(2), "{what}; click failed after scroll: {out:?}");
        out.status.success()
    }).await, "{what}; never found a scrollable history and target row: {:?}", app.on_screen().await);
    let last = format!("{new}99.");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&last))).await,
        "{what}; expected {last}; saw {:?}", app.on_screen().await);
    let first = format!("{new}0.");
    let out = desktop(app.pid(), &["scroll-to-first", &new, &first, &old]).await;
    assert!(out.status.success(), "{what}; expected {first} and no {old} replies; got {out:?}, screen {:?}", app.on_screen().await);
}

/// CHAT-2, HIST-4
#[tokio::test]
async fn switching_rapidly_shows_the_last_pick_once() {
    let (app, a, b) = two_chats(2).await;
    let picks = ["pick-many", &b, &a, &b, &a, &b];
    let out = desktop(app.pid(), &picks).await;
    let what = format!("CHAT-2, HIST-4: rapid picks {picks:?}");
    assert!(out.status.success(), "{what}; could not complete picks: {out:?}");
    let replies = [a, b].iter().flat_map(|name| (0..2).map(move |i| format!("Logged {name} {i}."))).collect::<Vec<_>>();
    assert!(eventually(async || shown(&app, &replies).await == [2, 3]).await,
        "{what}; expected only {:?} once each; saw {:?}", &replies[2..], app.on_screen().await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(shown(&app, &replies).await, [2, 3],
        "{what}; expected last pick to stay shown once (indices in {replies:?}); saw {:?}", app.on_screen().await);
}

/// HIST-2
#[tokio::test]
async fn v1_upgrades_in_place_with_uncheckpointed_history() {
    let seeded = exchanges(18);
    let work = prepare_work(&seeded);
    let dir = work.path().join(".local/share/saambha");
    std::fs::create_dir_all(&dir).unwrap();
    let new = dir.join("saambha.sqlite3");
    let source = work.path().join(HISTORY_DATABASE);
    let db = rusqlite::Connection::open(&source).unwrap();
    db.execute_batch("DROP TABLE task_runs; DROP TABLE tasks; ALTER TABLE exchanges DROP COLUMN session_point; DROP TABLE artifact_versions; DROP TABLE artifacts; PRAGMA user_version=1;
        PRAGMA journal_mode=WAL; UPDATE exchanges SET reply='pending' WHERE id=(SELECT max(id) FROM exchanges);").unwrap();
    let expected = read_history(&source);
    for suffix in ["", "-wal", "-shm"] {
        std::fs::copy(work.path().join(format!("{HISTORY_DATABASE}{suffix}")), dir.join(format!("saambha.sqlite3{suffix}"))).unwrap();
    }
    drop(db);
    let what = "v1 saambha.sqlite3 with last reply in WAL";
    let _app = start(work, &[("DATABASE", "")], what).await;
    assert_eq!(schema_problem(&new), None, "HIST-2: {what}; expected migrated v5 saambha.sqlite3");
    check_kept("HIST-2", what, &expected, &read_history(&new));
}

/// HIST-1
#[tokio::test]
async fn database_overrides_default_path() {
    let work = prepare_work(&[]);
    let dir = work.path().join(".local/share/saambha");
    std::fs::create_dir_all(&dir).unwrap();
    seed_history(&dir.join("saambha.sqlite3"), &exchanges(2));
    let path = work.path().join(word());
    let seeded = exchanges(7);
    seed_history(&path, &seeded);
    let _app = start(work, &[("DATABASE", path.to_str().unwrap()), ("OPEN_CONVERSATION", seeded[0]["session"].as_str().unwrap())], "SAAMBHA_DATABASE with a populated default database").await;
    assert!(eventually(async || _app.on_screen().await.contains(&seeded[0]["reply"].as_str().unwrap().to_owned())).await,
        "HIST-1: with a populated default database, expected SAAMBHA_DATABASE reply {}, saw {:?}", seeded[0]["reply"], _app.on_screen().await);
}

/// HIST-1, HIST-2, ART-1, ART-2
#[tokio::test]
async fn v2_keeps_every_revision_and_history() {
    migrate(2).await;
}

/// HIST-1, HIST-2
#[tokio::test]
async fn v3_keeps_every_revision_and_history() {
    migrate(3).await;
}

/// HIST-1, HIST-2
#[tokio::test]
async fn v4_keeps_every_revision_and_history() {
    migrate(4).await;
}

async fn migrate(version:u8) {
    let seeded = exchanges(5);
    let work = prepare_work(&seeded);
    let path = work.path().join(HISTORY_DATABASE);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE task_runs; DROP TABLE tasks; PRAGMA user_version=4;").unwrap();
    if version<4 { db.execute_batch("ALTER TABLE exchanges DROP COLUMN session_point; PRAGMA user_version=3;").unwrap(); }
    if version==2 { db.execute_batch("ALTER TABLE artifact_versions DROP COLUMN data_json;
        CREATE INDEX artifact_versions_latest ON artifact_versions(slug,version DESC);
        PRAGMA user_version=2;").unwrap(); }
    let slug = word();
    db.execute("INSERT INTO artifacts VALUES (?,2,123)", [&slug]).unwrap();
    let titles = [word(),word()];
    for (i,title) in titles.iter().enumerate() {
        db.execute("INSERT INTO artifact_versions(slug,version,title,subtitle,body_json,created_at) VALUES (?,?,?,'',?,123)",
            rusqlite::params![slug,i+1,title,json!({"type":"text","text":title}).to_string()]).unwrap();
    }
    let data=if version>=3 {json!({"note":word()})} else {json!({})};
    if version>=3 {
        db.execute("UPDATE artifact_versions SET data_json=?", [data.to_string()]).unwrap();
    }
    drop(db);
    let app = start(work,&[],&format!("v{version} with two revisions")).await;
    assert_eq!(schema_problem(&path),None,"HIST-2: expected v{version} {slug} migrated to v5");
    let unknown=rusqlite::Connection::open(&path).unwrap()
        .query_row("SELECT count(*) FROM exchanges WHERE session_point=''",[],|r|r.get::<_,usize>(0));
    assert!(matches!(unknown,Ok(n) if n==seeded.len()),
        "HIST-2: expected all {} v{version} exchanges to have unknown session points, got {unknown:?}",seeded.len());
    check_kept("HIST-2",&format!("v{version} migration"),&seeded,&read_history(&path));
    for (suffix,title) in [("/versions/1",&titles[0]),("/versions/2",&titles[1]),("",&titles[1])] {
        let (status,got) = app.device(HERE).get(&format!("/artifacts/{slug}{suffix}")).await;
        assert!(status==200 && got["title"]==*title && got["body"]["text"]==*title && got["data"]==data,
            "HIST-2 ART-2: migrated {slug}{suffix}; expected 200, {title} and data {data}; got {status} {got}");
    }
}
