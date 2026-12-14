//! COST-1, COST-2, COST-3, COST-4 (specs/cost.md): the app, left alone, must cost next to nothing, little more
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
        // From this machine, which needs no pairing: pairing shows its prompt in the chat, opening it.
        let mut sent = Vec::new();
        for n in 0..working {
            let mut command = json!({"text": format!("Bench {:x}", rand_word()), "speak": "none"});
            if n > 0 {
                command["task"] = json!(format!("bench-task-{:x}", rand_word()));
            }
            sent.push(command.to_string());
            let phone = app.device(HERE, None);
            runs.push(tokio::spawn(async move { phone.post("/command", Some(command)).await }));
        }
        assert!(eventually(async || app.agent_calls().len() >= working).await,
            "COST-3/COST-4: sent POST /command from this machine {working} time(s) to start that many conversations working at once ({sent:?}); expected the agent run {working} time(s), it was run {} time(s)", app.agent_calls().len());
    }
    sleep(SETTLE).await;
    let mut windows = Vec::new();
    for _ in 0..WINDOWS {
        let before = counters(pid);
        sleep(WINDOW).await;
        let after = counters(pid);
        let seconds = WINDOW.as_secs_f64();
        windows.push((growth(&before.cpu, &after.cpu) / seconds, growth(&before.switches, &after.switches) / seconds));
    }
    drop(runs); // the request's timeout may end it, but not the run: the hung fake agent keeps that going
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
