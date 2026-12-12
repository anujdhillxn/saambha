use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};
use gtk::prelude::*;
use gtk::{gdk, glib};
use saambha::{compose, settings::Settings, ui::{panel::Panel, saved::Saved, server::Server, theme}};
use serde_json::json;

fn main() {
    gtk::init().unwrap();
    theme::apply(&gdk::Display::default().unwrap());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = |n: &str| dir.path().join(n).to_string_lossy().into_owned();
    std::fs::write(dir.path().join("system-prompt.md"), "Be.").unwrap();
    let details = json!({"type": "stack", "children": [
        {"type": "grid", "columns": 2, "children": [
            {"type": "card", "check": {"done": false}, "title": "Software Developer", "subtitle": "DRW · London", "tags": ["a","b"],
             "link": "https://example.com/x", "fields": {"Level": "Mid", "Posted": "3 Dec"}, "body": "Trading **quant** firm."},
            {"type": "card", "title": "Full Stack", "subtitle": "Palantir", "body": "text"}]},
        {"type": "table", "columns": ["Role", "Company", "Where"], "rows": [["SWE", "Netflix", "Warsaw"], ["UI", "Netflix", "Warsaw"]]},
        {"type": "fields", "fields": {"a": "b", "c": "d"}},
        {"type": "choices", "text": "Which?", "options": ["A", "B"]},
        {"type": "check", "done": false, "text": "do **it**"},
        {"type": "text", "text": "# Heading\n\nSome *text* with a [link](https://x.y) and `code`.\n\n> a quote\n\n- a\n- b\n\n```\nlet x = 1;\n```"},
        {"type": "stack", "direction": "horizontal", "children": [{"type": "badge", "text": "x"}, {"type": "badge", "text": "y", "tone": "bad"}]},
        {"type": "choices", "text": "Many?", "multiple": true, "options": ["A", "B", "C"], "chosen": ["A"]},
        {"type": "list", "items": ["one", {"type": "badge", "text": "new", "tone": "good"}]}]}).to_string();
    let mut lines = Vec::new();
    let mut t = 1_700_000_000.0;
    for (name, n) in [("long-a", 400), ("long-b", 250), ("long-c", 300)] {
        for i in 0..n { t += 60.0; lines.push(json!({"time": t, "said": format!("{name} {i}"), "reply": "a reply of some length, here and there **bold** and `code`", "details": details, "session": name}).to_string()); }
    }
    for c in 0..80 { for i in 0..4 { t += 60.0; lines.push(json!({"time": t, "said": format!("s{c} {i}"), "reply": "ok", "session": format!("short-{c}")}).to_string()); } }
    std::fs::write(dir.path().join("history.jsonl"), lines.join("\n") + "\n").unwrap();
    for d in ["tasks", "agents"] { std::fs::create_dir_all(dir.path().join(d)).unwrap(); }
    let vars: HashMap<String, String> = [
        ("HARNESS", "builtin".to_string()), ("WORKSPACE", path("")), ("SKILLS_DIR", path("skills")), ("OLLAMA_URL", "http://127.0.0.1:9".into()),
        ("HISTORY_FILE", path("history.jsonl")), ("CONVERSATION_FILE", path("conversation")), ("BUILTIN_SESSION_DIR", path("sessions")),
        ("DEVICES_FILE", path("devices.json")), ("LOG_FILE", path("saambha.log")), ("TASKS_DIR", path("tasks")), ("AGENTS_DIR", path("agents")),
        ("TASK_TIMERS", "no-such-".to_string()), ("CLAUDE_BIN", path("x")), ("AGY_BIN", path("x")),
    ].into_iter().map(|(n, v)| (format!("SAAMBHA_{n}"), v)).collect();
    let settings = Settings::new(Path::new(env!("CARGO_MANIFEST_DIR")), dir.path(), |n| vars.get(n).cloned()).unwrap();
    let server = Server::new(compose::services(&settings).unwrap(), runtime.handle().clone());
    let panel = Panel::new(server, Saved::new(dir.path().join("c.json")), || {}, || {}, || {}, || {});
    let window = gtk::Window::builder().child(panel.widget()).default_width(1000).default_height(800).build();
    window.present();
    panel.show(None);
    let run = |d: Duration| { let s = Instant::now(); while s.elapsed() < d { if !glib::MainContext::default().iteration(false) { std::thread::sleep(Duration::from_micros(200)); } } };
    run(Duration::from_secs(2));
    let clock = window.frame_clock().unwrap();
    for (sig, start) in [("before-paint", true), ("layout", false), ("paint", false), ("after-paint", false)] {
        let t0 = Rc::new(Cell::new(Instant::now()));
        let t0b = t0.clone();
        let _ = t0b;
        thread_local!(static T0: Cell<Option<Instant>> = const { Cell::new(None) });
        clock.connect_local(sig, false, move |_| { if start { T0.set(Some(Instant::now())) } else if let Some(t) = T0.get() { let e = t.elapsed(); if e > Duration::from_millis(20) { eprintln!("BENCH frame {sig} at {e:?}") } } let _ = &t0; None });
    }
    let worst = Rc::new(Cell::new(Duration::ZERO));
    let last = Rc::new(Cell::new(Instant::now()));
    glib::timeout_add_local(Duration::from_millis(1), glib::clone!(#[strong] worst, #[strong] last, move || {
        let gap = last.get().elapsed(); last.set(Instant::now());
        if gap > Duration::from_millis(30) { eprintln!("BENCH GAP {gap:?}") }
        if gap > worst.get() { worst.set(gap) }
        glib::ControlFlow::Continue }));
    fn walk(w: &gtk::Widget, v: &mut Vec<gtk::ListBox>) { if let Some(l) = w.downcast_ref::<gtk::ListBox>() { v.push(l.clone()) } let mut c = w.first_child(); while let Some(x) = c { walk(&x, v); c = x.next_sibling(); } }
    let mut lists = Vec::new(); walk(panel.widget().upcast_ref(), &mut lists);
    let conv = lists[1].clone();
    let n = (0..).take_while(|r| conv.row_at_index(*r).is_some()).count() as i32;
    let mut all = Duration::ZERO;
    for row in [n - 1, n - 2, 3, n - 3, n - 1] {
        worst.set(Duration::ZERO); last.set(Instant::now());
        eprintln!("BENCH click {row}");
        conv.row_at_index(row).unwrap().emit_activate();
        run(Duration::from_millis(2500));
        all = all.max(worst.get());
    }
    eprintln!("BENCH WORST {all:?}");
}
