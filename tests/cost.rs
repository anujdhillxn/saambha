//! COST-1, COST-2, COST-3, COST-4, COST-5, COST-6, COST-7 (specs/cost.md): the app, left alone, must cost next to nothing, little more
//! with its chat open, and not much while working (runs kept going by the fake claude on hang), even with
//! several conversations working at once. It runs the release build on its own port and files (a second dot shows meanwhile) and
//! measures what it uses while it sits idle. The desktop is in use meanwhile, so it judges the quietest
//! of a few windows. It needs a desktop session and takes about a minute, so it runs on demand:
//!     cargo test --test cost -- --ignored

mod support;

use std::collections::HashMap;
use std::fs;
use std::time::Duration;

use serde_json::{Value, json};
use support::{App, HERE, eventually};
use tokio::sync::Mutex;
use tokio::time::sleep;

const SETTLE: Duration = Duration::from_secs(5); // after it first answers
const WINDOW: Duration = Duration::from_secs(5);
const WINDOWS: usize = 3; // to judge the quietest
/// Budgets, a little lenient: left alone, and with the chat open on a conversation of EXCHANGES.
const IDLE: Use = Use { cpu: 0.01, wakeups: 20.0, memory: 30.0 };
const OPEN: Use = Use { cpu: 0.02, wakeups: 40.0, memory: 60.0 }; // a caret blinks, and the conversation is drawn
const WORKING: Use = Use { cpu: 0.05, wakeups: 80.0, memory: 35.0 };
const WORKING_OPEN: Use = Use { cpu: 0.05, wakeups: 80.0, memory: 60.0 };
const EXCHANGES: usize = 30;
/// What a harness keeps of a conversation after days of work. Not more: malloc hands blocks past 32 MB
/// straight back, so reading a longer one whole would go unnoticed.
const TRANSCRIPT_MB: usize = 30;
const CONCURRENT: usize = 5; // conversations working at once, for COST-4

const TICKS_PER_S: f64 = 100.0; // USER_HZ, the unit of /proc/<pid>/stat's CPU times

/// One app at a time, so neither is measured with the other's load.
static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

/// Of one core, a second, MB.
#[derive(Debug)]
struct Use {
    cpu: f64,
    wakeups: f64,
    memory: f64,
}

/// COST-1
#[tokio::test]
#[ignore = "takes a minute on a desktop session: see tests/cost.rs"]
async fn the_app_left_alone_costs_next_to_nothing() {
    within("COST-1, left alone with the chat closed", measure(&[], &[], 0).await, IDLE);
}

/// COST-3
#[tokio::test]
#[ignore = "takes a minute on a desktop session: see tests/cost.rs"]
async fn the_app_at_work_costs_little() {
    within("COST-3, working on a command (its run going throughout) with the chat closed", measure(&[], &[], 1).await, WORKING);
}

/// COST-4
#[tokio::test]
#[ignore = "takes a minute on a desktop session: see tests/cost.rs"]
async fn the_open_chat_at_work_costs_little() {
    let session = format!("bench-{:x}", rand_word());
    let used = measure(&[("OPEN_CONVERSATION", &session)], &conversation(&session, 1), CONCURRENT).await;
    within(&format!("COST-4, with {CONCURRENT} conversations working at once (their runs going throughout) and the chat open"), used, WORKING_OPEN);
}

/// COST-2
#[tokio::test]
#[ignore = "takes a minute on a desktop session: see tests/cost.rs"]
async fn the_open_chat_left_alone_costs_little() {
    let session = "bench-conversation";
    let used = measure(&[("OPEN_CONVERSATION", session)], &conversation(session, EXCHANGES), 0).await;
    within(&format!("COST-2, left alone with the chat open on a conversation of {EXCHANGES} exchanges"), used, OPEN);
}

fn within(case: &str, used: Use, budget: Use) {
    println!("{case}: {:.1}% of a core, {} wakeups a second, {:.0} MB", used.cpu * 100.0, used.wakeups, used.memory);
    let at = "at its quietest of a few 5-second windows";
    assert!(used.cpu < budget.cpu, "{case}: expected under {:.0}% of a core {at}; it used {:.1}%", budget.cpu * 100.0, used.cpu * 100.0);
    assert!(used.wakeups < budget.wakeups, "{case}: expected under {} wakeups a second {at}; it had {}", budget.wakeups, used.wakeups);
    assert!(used.memory < budget.memory, "{case}: expected under {} MB (PSS); it used {:.0} MB", budget.memory, used.memory);
}

/// Runs the app with [extra] settings and [history] (its chat history), lets it settle, and returns what
/// it uses at its quietest, while [working] conversations run throughout: one a command from this machine,
/// any more each a scheduled task's run, which has a conversation of its own.
async fn measure(extra: &[(&str, &str)], history: &[Value], working: usize) -> Use {
    let _alone = ONE_AT_A_TIME.lock().await;
    let app = App::start_on_host("claude", extra, history).await;
    let pid = app.pid();
    let mut runs = Vec::new();
    if working > 0 {
        app.write("agent/claude_mode", "hang"); // the run goes on until it's measured
        let mut sent = Vec::new();
        for n in 0..working {
            let mut command = json!({"text": format!("Bench {:x}", rand_word()), "speak": "none"});
            if n > 0 {
                command["task"] = json!(format!("bench-task-{:x}", rand_word()));
            }
            sent.push(command.to_string());
            let local_client = app.device(HERE);
            runs.push(tokio::spawn(async move { local_client.post("/command", Some(command)).await }));
        }
        assert!(eventually(async || app.agent_calls().len() >= working).await,
            "COST-3/COST-4: sent POST /command from this machine {working} time(s) to start that many conversations working at once ({sent:?}); expected the agent run {working} time(s), it was run {} time(s)", app.agent_calls().len());
    }
    sleep(SETTLE).await;
    let used = samples(pid, false).await;
    drop(runs);
    used
}

async fn samples(pid: u32, swap: bool) -> Use {
    let mut windows = Vec::new();
    for _ in 0..WINDOWS {
        let before = counters(pid);
        sleep(WINDOW).await;
        let after = counters(pid);
        let seconds = WINDOW.as_secs_f64();
        windows.push((growth(&before.cpu, &after.cpu) / seconds, growth(&before.switches, &after.switches) / seconds));
    }

    Use {
        cpu: windows.iter().map(|w| w.0).fold(f64::INFINITY, f64::min),
        wakeups: windows.iter().map(|w| w.1).fold(f64::INFINITY, f64::min),
        memory: memory_mb(pid, swap),
    }
}

/// [pid] and its descendants (started from any of its threads).
fn processes(pid: u32) -> Vec<u32> {
    let mut all = vec![pid];
    for task in tasks(pid) {
        let children = fs::read_to_string(format!("/proc/{pid}/task/{task}/children")).unwrap_or_default();
        all.extend(children.split_whitespace().flat_map(|child| processes(child.parse().unwrap())));
    }
    all
}

fn tasks(pid: u32) -> Vec<u32> {
    fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten()
        .filter_map(|task| task.ok()?.file_name().to_str()?.parse().ok()).collect()
}

/// The CPU seconds and context switches (wakeups) [pid] and its descendants have had so far, each
/// process's and thread's by its id: what one that's gone had is gone with it.
struct Counters {
    cpu: HashMap<u32, f64>,
    switches: HashMap<u32, f64>,
}

fn counters(pid: u32) -> Counters {
    let mut counters = Counters { cpu: HashMap::new(), switches: HashMap::new() };
    for p in processes(pid) {
        let Ok(stat) = fs::read_to_string(format!("/proc/{p}/stat")) else { continue };
        let fields: Vec<&str> = stat.rsplit_once(") ").unwrap().1.split(' ').collect();
        let ticks = |at: usize| fields[at].parse::<f64>().unwrap();
        counters.cpu.insert(p, (ticks(11) + ticks(12)) / TICKS_PER_S); // utime, stime
        for task in tasks(p) {
            let status = fs::read_to_string(format!("/proc/{p}/task/{task}/status")).unwrap_or_default();
            let switches = status.lines().filter(|line| line.contains("ctxt_switches:"))
                .filter_map(|line| line.split_whitespace().last()?.parse::<f64>().ok()).sum();
            counters.switches.insert(task, switches);
        }
    }
    counters
}

/// How much the counters in [after] grew since [before] (ones new since then, from nothing).
fn growth(before: &HashMap<u32, f64>, after: &HashMap<u32, f64>) -> f64 {
    after.iter().map(|(id, n)| n - before.get(id).unwrap_or(&0.0)).sum()
}

/// Their memory in MB of PSS: shared pages split between the processes sharing them.
fn memory_mb(pid: u32, swap: bool) -> f64 {
    let kb = |p: u32| -> f64 {
        let rollup = fs::read_to_string(format!("/proc/{p}/smaps_rollup")).unwrap_or_default();
        let field = |key| rollup.lines().find_map(|line| line.strip_prefix(key)?.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or_default();
        field("Pss:") + if swap { field("SwapPss:") } else { 0.0 }
    };
    processes(pid).into_iter().map(kb).sum::<f64>() / 1024.0
}

/// A long conversation, its replies drawn from every kind of component, as the open chat shows it.
fn conversation(session: &str, exchanges: usize) -> Vec<Value> {
    let card = |n: usize| json!({"type": "card", "title": format!("Role {n}"), "subtitle": "Firm · London",
        "link": "https://example.com", "tags": ["quant"], "body": "Why it *fits*, in a line.", "check": {"done": n.is_multiple_of(2)}});
    let details = |n: usize| json!({"type": "stack", "children": [
        {"type": "text", "text": format!("**Reply {n}**, with `code` and a [link](https://example.com).")},
        {"type": "grid", "columns": 2, "children": [card(1), card(2), card(3), card(4)]},
        {"type": "table", "columns": ["A", "B", "C"], "rows": (0..10).map(|r| json!([r.to_string(), "x", "y"])).collect::<Vec<_>>()},
        {"type": "fields", "fields": {"Status": "ok", "Size": "83 MB"}},
        {"type": "list", "items": ["one", {"type": "badge", "text": "two", "tone": "good"}]},
    ]}).to_string();
    (0..exchanges).map(|n| json!({"time": 1_700_000_000 + n * 60, "said": format!("Command {n}"), "reply": format!("Reply {n}."),
        "details": details(n), "session": session, "next": "Carry on"})).collect()
}

/// A fresh number, so nothing can be special-cased to pass.
fn rand_word() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(0u8)
}

/// COST-5
#[tokio::test]
#[ignore = "on-demand release build cost measurement"]
async fn closed_after_use_card() {
    after_use(false, false).await;
}

/// COST-5
#[tokio::test]
#[ignore = "on-demand release build cost measurement"]
async fn closed_after_use_window() {
    after_use(true, false).await;
}

/// COST-5
#[tokio::test]
#[ignore = "on-demand release build cost measurement"]
async fn closed_after_use_while_typing_run_continues() {
    after_use(false, true).await;
}

async fn after_use(window: bool, working: bool) {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (app, sessions) = loaded_chat(5, false).await;
    for (i, session) in sessions.iter().enumerate() {
        if i > 0 {
            app.click_dot().await;
            app.pick(session).await;
        }
        scroll_through(&app, session, "COST-5").await;
        if working && i + 1 == sessions.len() {
            app.write("agent/claude_mode", "hang");
            let text = format!("Work {:x}", rand_word());
            app.type_in_chat(&text).await;
            assert!(eventually(async || !app.agent_calls().is_empty()).await,
                "COST-5: typed {text} in {session}, expected agent to start; no calls");
        }
        if window {
            app.click("Pop out").await;
            assert!(eventually(async || {
                let mut cmd = std::process::Command::new("python3");
                app.apply_display_env(&mut cmd);
                cmd.args(["support/windows.py", &app.pid().to_string(), "close-chat"]).status().unwrap().success()
            }).await, "COST-5: popped out {session}; found no window to close by title bar");
        } else {
            app.click("Close").await;
        }
        let closed = tokio::time::Instant::now();
        assert!(eventually(async || !app.on_screen().await.iter().any(|s| s == "Send")).await,
            "COST-5: closed {session} (title bar: {window}); still shows Send");
        if i + 1 == sessions.len() {
            tokio::time::sleep_until(closed + Duration::from_secs(10)).await;
            let memory = memory_mb(app.pid(), true);
            let case = format!("COST-5: 10 s after closing five conversations (title bar: {window}, typed run: {working}, PSS + SwapPss)");
            println!("{case}: {memory:.2} MB");
            if working {
                assert!(app.descriptions().await.iter().any(|s| s.ends_with(" · 1 running")),
                    "{case}: expected typed command still running; saw {:?}", app.descriptions().await);
            }
            assert!(memory > 0.0 && memory < 40.0, "{case}: expected under 40 MB, got {memory:.2} MB");
            if working { return; }
            within(&case, samples(app.pid(), true).await, Use { memory: 40.0, ..IDLE });
        }
    }
}

/// DOT-6
#[tokio::test]
async fn drag_dot_immediately_after_closing_card() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let session = format!("drag-{:x}", rand_word());
    let app = App::start_with_wm("claude", &[("OPEN_CONVERSATION", &session)], &conversation(&session, 1)).await;
    app.click("Close").await;
    let case = "DOT-6: dragged and dropped the dot immediately after closing the card";
    let x = |args: &[&str]| {
        let mut cmd = std::process::Command::new("python3");
        app.apply_display_env(&mut cmd);
        let out = cmd.args(["support/windows.py", &app.pid().to_string()]).args(args).output().unwrap();
        assert!(out.status.success(), "{case}: X request {args:?} failed: {out:?}");
        out.stdout
    };
    let dot = || {
        let windows: Vec<Value> = serde_json::from_slice(&x(&["list"])).unwrap();
        windows.into_iter().find(|w| w["shown"] == true && w["width"].as_i64().unwrap() <= 128
            && w["height"].as_i64().unwrap() <= 128 && w["type"].as_array().unwrap().contains(&json!("_NET_WM_WINDOW_TYPE_DOCK")))
    };
    let before = dot().unwrap_or_else(|| panic!("{case}: expected visible dot, got {}", String::from_utf8_lossy(&x(&["list"]))));
    let center = |w: &Value| [("x", "width"), ("y", "height")].map(|(pos, size)| {
        w[pos].as_i64().unwrap() + w[size].as_i64().unwrap() / 2
    });
    let from = center(&before);
    let dx = (150 + (rand_word() % 150) as i64) * if from[0] < 960 { 1 } else { -1 };
    let dy = if from[1] < 540 { 120 } else { -120 };
    x(&["drag", &before["id"].to_string(), &(before["width"].as_i64().unwrap()/2).to_string(),
        &(before["height"].as_i64().unwrap()/2).to_string(), &dx.to_string(), &dy.to_string()]);
    let target = [from[0] + dx, from[1] + dy];
    assert!(eventually(async || dot().is_some_and(|w| center(&w).iter().zip(target).all(|(a,b)| (a-b).abs() < 16))).await,
        "{case}: expected dot moved from {from:?} to {target:?}, got {:?}", dot());
    assert!(!app.on_screen().await.iter().any(|s| s == "Send"), "{case}: expected chat closed, Send is visible");
}


async fn loaded_chat(count: usize, long_replies: bool) -> (App, Vec<String>) {
    let sessions: Vec<_> = (0..count).map(|_| format!("bench-{:x}", rand_word())).collect();
    let history: Vec<_> = sessions.iter().flat_map(|session| {
        let mut entries = conversation(session, EXCHANGES);
        if long_replies {
            for entry in entries.iter_mut().rev().take(4) {
                let paragraph = |count: usize| (0..count).map(|_| format!(
                    "Compare the **batch totals** in `report.csv` with the *previous* [report](https://example.com/{:x}) before publishing the results.",
                    rand_word())).collect::<Vec<_>>().join(" ");
                let details = json!({"type": "stack", "children": [
                    json!({"type": "text", "text": paragraph(2)}),
                    json!({"type": "list", "items": [paragraph(2), paragraph(3), paragraph(2), paragraph(3)]}),
                    json!({"type": "text", "text": paragraph(6)}),
                ]});
                entry["details"] = json!(details.to_string());
            }
        }
        entries[0]["said"] = json!(format!("Command First {session}"));
        entries[0]["title"] = json!(session);
        entries[EXCHANGES - 1]["said"] = json!(format!("Command Last {session}"));
        entries
    }).collect();
    // Keep mouse clicks off the user's desktop.
    let app = App::start_with_wm("claude", &[("OPEN_CONVERSATION", &sessions[0])], &history).await;
    (app, sessions)
}

async fn scroll_through(app: &App, session: &str, spec: &str) {
    let last = format!("Command Last {session}");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&last))).await,
        "{spec}: opened {session}; expected {last}, saw {:?}", app.on_screen().await);
    let first = format!("Command First {session}");
    let scroll = support::desktop(app.pid(), &["scroll-to-first", "Command ", &first]).await;
    assert!(scroll.status.success(),
        "{spec}: scrolled {session} to the top repeatedly, never saw {first} in the viewport: {scroll:?}");
}

fn interface_cpu(pid: u32) -> Duration {
    let path = format!("/proc/{pid}/task/{pid}/schedstat");
    let stat = fs::read_to_string(&path).unwrap_or_else(|e| panic!("COST-6: expected interface runtime in {path}: {e}"));
    let ns = stat.split_whitespace().next().and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("COST-6: expected runtime in nanoseconds in {path}, got {stat:?}"));
    Duration::from_nanos(ns)
}

/// COST-6
#[tokio::test]
#[ignore = "on-demand release build cost measurement"]
async fn open_after_switching() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (app, sessions) = loaded_chat(6, true).await;
    let mut times = Vec::new();
    let mut switched = tokio::time::Instant::now();
    for pair in sessions.windows(2) {
        scroll_through(&app, &pair[0], "COST-6").await;
        let target = &pair[1];
        let before = interface_cpu(app.pid());
        app.pick(target).await;
        switched = tokio::time::Instant::now();
        // Reading the accessibility tree itself costs interface CPU.
        sleep(Duration::from_secs(3)).await;
        let cpu = interface_cpu(app.pid()) - before;
        times.push(cpu);
        eprintln!("COST-6: picked {target}; interface CPU over 3 s: {cpu:?}");
        let last = format!("Command Last {target}");
        let shown = app.on_screen().await;
        assert!(shown.iter().any(|s| s.contains(&last)),
            "COST-6: picked {target}; expected {last} after 3 s, saw {shown:?}");
    }
    let case = "COST-6: switched after scrolling through five conversations (PSS + SwapPss)".to_string();
    times.sort_unstable();
    let median = times[times.len() / 2];
    assert!(median < Duration::from_millis(650),
        "{case}: expected median interface CPU under 0.65 s over 3 s after picking, got {median:?} across {times:?}");
    tokio::time::sleep_until(switched + Duration::from_secs(10)).await;
    let memory = memory_mb(app.pid(), true);
    assert!(memory > 0.0 && memory < 50.0, "{case}: expected under 50 MB after 10 s, got {memory:.2} MB");
    within(&case, samples(app.pid(), true).await, Use { memory: 50.0, ..OPEN });
}

/// COST-7, CHAT-3: require a fresh reading, not the fake's default or a closed chat.
async fn long_chat(app: &App, case: &str, used: u64) {
    let reading = async || support::context::context_bar(app).await;
    let matches = |bar: &str| support::context::bar_tokens(bar)
        .is_some_and(|(shown, _)| support::context::near(shown, used as f64));
    // Allow several 10 s refreshes, then leave the app alone.
    for _ in 0..40 {
        if reading().await.as_deref().is_some_and(matches) {
            break;
        }
        sleep(Duration::from_secs(1)).await;
    }
    sleep(SETTLE).await;
    let measured = samples(app.pid(), true).await;
    let bar = reading().await;
    assert!(bar.as_deref().is_some_and(matches), "COST-7, CHAT-3: {case}; expected {used} tokens, got {bar:?}");
    assert!(measured.memory > 0.0, "COST-7: {case}; no measurable process");
    within(&format!("COST-7: {case} (PSS + SwapPss)"), measured, OPEN);
}

/// COST-7, CHAT-3, CHAT-8, CHAT-14
#[tokio::test]
#[ignore = "on-demand release build cost measurement"]
async fn open_on_a_conversation_with_a_long_transcript() {
    use std::io::Write;
    let _alone = ONE_AT_A_TIME.lock().await;
    let (app, sessions) = loaded_chat(1, false).await;
    let message = format!("Work {:x}", rand_word());
    app.type_in_chat(&message).await;
    let case = format!("sent {message:?} on Claude, transcript of {TRANSCRIPT_MB} MB");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains("You said:") && s.contains(&message))).await,
        "COST-7: {case}; expected a reply, saw {:?}", app.on_screen().await);
    let transcripts = || fs::read_dir(app.path(".claude/projects")).unwrap().flatten()
        .flat_map(|project| fs::read_dir(project.path()).into_iter().flatten().flatten())
        .map(|file| file.path()).filter(|path| path.extension().is_some_and(|e| e == "jsonl"));
    let source = transcripts().next().unwrap_or_else(|| panic!("COST-7: {case}; no transcript"));
    let id = source.file_stem().unwrap().to_str().unwrap();
    let used = 30_000 + rand_word() % 50_000;
    let mut file = fs::OpenOptions::new().append(true).open(&source).unwrap();
    let padding = "x".repeat(50_000);
    let marker = rand_word();
    for i in 0..TRANSCRIPT_MB * 20 {
        writeln!(file, "{}", json!({"type":"user","sessionId":id,"message":{"role":"user","content":[
            {"type":"tool_result","content":format!("{marker}:{i}:{padding}")}]}})).unwrap();
    }
    writeln!(file, "{}", json!({"type":"assistant","sessionId":id,"message":{"role":"assistant","usage":{"input_tokens":used}}})).unwrap();
    writeln!(file, "{}", json!({"type":"cost-state","sessionId":id,"totalCostUSD":0.0123})).unwrap();
    drop(file);
    long_chat(&app, &case, used).await;

    app.row_menu(&sessions[0], "0", "Branch").await.unwrap_or_else(|why| panic!("CHAT-8: {case}; expected Branch: {why}"));
    let copy = || transcripts().find(|p| p != &source);
    assert!(eventually(async || copy().is_some() && app.history().iter().any(|e| e["session"] != sessions[0] && e["said"] == message)).await,
        "CHAT-8: {case}; branched, expected separate transcript and copied exchange, got {:?}", transcripts().collect::<Vec<_>>());
    long_chat(&app, &format!("branched after {case}"), used).await;
    for path in [source.clone(), copy().unwrap()] {
        let contents = fs::read_to_string(&path).unwrap();
        let count = contents.lines().filter(|line| line.contains(&marker.to_string())).enumerate()
            .take_while(|(i, line)| line.contains(&format!("{marker}:{i}:{padding}"))).count();
        assert_eq!(count, TRANSCRIPT_MB * 20, "CHAT-8, CHAT-14: {case}; expected all tool results in order after Branch in {path:?}, got {count}");
    }
}

/// COST-7, CHAT-3, CHAT-18
#[tokio::test]
#[ignore = "on-demand release build cost measurement"]
async fn open_on_a_conversation_with_a_long_rollout() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let home = tempfile::tempdir().unwrap();
    let bin = support::fake_codex();
    let model = format!("gpt-{:x}", rand_word());
    let app = App::start("codex", &[("CODEX_BIN", &bin), ("CODEX_HOME", home.path().to_str().unwrap()), ("CODEX_MODEL", &model)], &[]).await;
    app.click_dot().await;
    let used = 40_000 + rand_word() % 40_000;
    let event = json!({"type":"response_item","payload":{"type":"function_call_output","output":"x".repeat(50_000)}});
    fs::write(home.path().join("codex_events"), format!("{event}\n").repeat(TRANSCRIPT_MB * 20)).unwrap();
    fs::write(home.path().join("codex_requests"), format!("19000 {used}")).unwrap();
    let message = format!("Work {:x}", rand_word());
    app.type_in_chat(&message).await;
    long_chat(&app, &format!("sent {message:?} on Codex with {TRANSCRIPT_MB} MB rollout"), used).await;
    let rollout = fs::read_to_string(home.path().join("codex_rollout_path")).unwrap_or_default();
    let bytes = fs::metadata(&rollout).map(|m| m.len()).unwrap_or_default();
    assert!(bytes >= TRANSCRIPT_MB as u64 * 1_000_000, "COST-7: sent {message:?}, expected {TRANSCRIPT_MB} MB rollout, got {bytes} bytes at {rollout:?}");
}
