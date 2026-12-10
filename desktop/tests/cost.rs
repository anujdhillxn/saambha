//! The app, left alone, must cost next to nothing, and little more with its chat open. It runs the
//! release build on its own port and files (a second dot shows meanwhile) and measures what it uses while
//! it sits idle. The desktop is in use meanwhile, so it judges the quietest of a few windows.
//!
//! It needs a desktop session and the release build, so it runs on demand:
//!     cargo test --release --test cost -- --ignored

use std::collections::HashMap;
use std::fs;
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::Duration;

use serde_json::{Value, json};

const SETTLE: Duration = Duration::from_secs(10); // to start up
const WINDOW: Duration = Duration::from_secs(5);
const WINDOWS: usize = 3; // to judge the quietest
/// Budgets, a little lenient: left alone, and with the chat open on a conversation of EXCHANGES.
const IDLE: Use = Use { cpu: 0.01, wakeups: 20.0, memory: 30.0 };
const OPEN: Use = Use { cpu: 0.02, wakeups: 40.0, memory: 60.0 }; // a caret blinks, and the conversation is drawn
const EXCHANGES: usize = 30;

const TICKS_PER_S: f64 = 100.0; // USER_HZ, the unit of /proc/<pid>/stat's CPU times

/// One app at a time, so neither is measured with the other's load.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Of one core, a second, MB.
#[derive(Debug)]
struct Use {
    cpu: f64,
    wakeups: f64,
    memory: f64,
}

#[test]
#[ignore = "needs the desktop session and the release build: see tests/cost.rs"]
fn the_app_left_alone_costs_next_to_nothing() {
    within(measure(&[], &[]), IDLE);
}

#[test]
#[ignore = "needs the desktop session and the release build: see tests/cost.rs"]
fn the_open_chat_left_alone_costs_little() {
    let session = "bench-conversation";
    within(measure(&[("SAAMBHA_OPEN_CONVERSATION", session)], &conversation(session, EXCHANGES)), OPEN);
}

fn within(used: Use, budget: Use) {
    println!("{:.1}% of a core, {} wakeups a second, {:.0} MB", used.cpu * 100.0, used.wakeups, used.memory);
    assert!(used.cpu < budget.cpu, "{:.1}% of a core", used.cpu * 100.0);
    assert!(used.wakeups < budget.wakeups, "{} wakeups a second", used.wakeups);
    assert!(used.memory < budget.memory, "{:.0} MB", used.memory);
}

/// Killed however the measuring ends.
struct App(Child);

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs the app on its own port and files, with [extra] settings and [history] (its chat history), lets
/// it settle, and returns what it uses at its quietest.
fn measure(extra: &[(&str, &str)], history: &[Value]) -> Use {
    if cfg!(debug_assertions) {
        panic!("measures the release build: cargo test --release --test cost -- --ignored");
    }
    assert!(std::env::var_os("WAYLAND_DISPLAY").or(std::env::var_os("DISPLAY")).is_some(), "a desktop session");
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let work = tempfile::tempdir().unwrap();
    let file = |name: &str| work.path().join(name);
    fs::write(file("history.jsonl"), history.iter().map(|entry| format!("{entry}\n")).collect::<String>()).unwrap();
    let app = App(Command::new(env!("CARGO_BIN_EXE_saambha"))
        .env("XDG_STATE_HOME", work.path()) // where the dot was left
        .env("SAAMBHA_PORT", free_port().to_string())
        .env("SAAMBHA_DEVICES_FILE", file("devices.json"))
        .env("SAAMBHA_HISTORY_FILE", file("history.jsonl"))
        .env("SAAMBHA_SESSION_FILE", file("session_id"))
        .env("SAAMBHA_LOG_FILE", file("saambha.log"))
        // Not the running Saambha's, inherited after a restart: those would replay its prompt.
        .env("SAAMBHA_OPEN_CONVERSATION", "")
        .env("SAAMBHA_PROMPT", "")
        .envs(extra.iter().copied())
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().unwrap());
    let pid = app.0.id();
    sleep(SETTLE);
    let windows: Vec<(f64, f64)> = (0..WINDOWS).map(|_| {
        let before = counters(pid);
        sleep(WINDOW);
        let after = counters(pid);
        let seconds = WINDOW.as_secs_f64();
        (growth(&before.cpu, &after.cpu) / seconds, growth(&before.switches, &after.switches) / seconds)
    }).collect();
    Use {
        cpu: windows.iter().map(|w| w.0).fold(f64::INFINITY, f64::min),
        wakeups: windows.iter().map(|w| w.1).fold(f64::INFINITY, f64::min),
        memory: memory_mb(pid),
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
fn memory_mb(pid: u32) -> f64 {
    let kb = |p: u32| -> f64 {
        let rollup = fs::read_to_string(format!("/proc/{p}/smaps_rollup")).unwrap_or_default();
        rollup.lines().find_map(|line| line.strip_prefix("Pss:")?.split_whitespace().next()?.parse().ok()).unwrap_or(0.0)
    };
    processes(pid).into_iter().map(kb).sum::<f64>() / 1024.0
}

/// A port nothing's listening on.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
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
