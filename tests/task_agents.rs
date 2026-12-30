//! Agent conversations started by a scheduled task's run (specs/tasks.md TASK-4, TASK-5): kept out of the
//! main Conversations list, nested under their run in the task's view, and counted in the task's running
//! state. A task is run (POST /commands with "task"); the conversation its run is given (what the app hands
//! the harness as SAAMBHA_CONVERSATION, which the fake Claude Code logs, as `saambha commands run --async --parent {parent}` run from it would
//! pass on) is the parent of agent tasks handed over POST /commands. Agents live in a fresh repo
//! (SAAMBHA_AGENT_REPOS) and run the fake Claude Code; one whose repo holds `claude_mode` "hang" stays
//! running. Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use support::word;

use std::path::Path;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{App, HERE, desktop, eventually};

/// A fresh git repo with one claude agent [name]; with [hang], its fake Claude Code never answers.
fn repo(name: &str, hang: bool) -> tempfile::TempDir {
    let repo = support::git::temp_repo();
    let dir = repo.path();
    let mut files = vec![
        ("src/main.rs".to_string(), "fn main() {}\n".to_string()),
        (format!(".saambha/agents/{name}/AGENT.md"),
            format!("---\nname: {name}\ndescription: {} {}\nharness: claude\nwrites: claude_calls.jsonl, src\nreads: src, claude_mode\n---\nWork on the task.\n", word(), word())),
    ];
    if hang { files.push(("claude_mode".into(), "hang\n".into())); }
    for (file, text) in files {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    support::git::first_commit(dir);
    repo
}

/// Runs [text] as scheduled task [task] and returns the conversation the run was given (its parent id for
/// agents it starts), and what was sent.
async fn run_task(app: &App, task: &str, text: &str) -> (String, String) {
    let body = json!({"text": text, "speak": "none", "task": task});
    let sent = format!("POST /commands {body}");
    let (status, reply) = app.device(HERE).post("/commands", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "TASK-1: sent {sent}; expected 200, got {status} {reply}");
    let calls: Vec<Value> = app.file("agent/claude_calls.jsonl").lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let call = calls.iter().rev().find(|c| c["input"].as_str().is_some_and(|i| i.contains(text)))
        .unwrap_or_else(|| panic!("test setup: sent {sent}; expected the fake Claude Code run with it; its runs: {calls:?}"));
    let conversation = call["conversation"].as_str().unwrap_or("").to_string();
    assert!(!conversation.is_empty(), "test setup: sent {sent}; expected its run given its conversation as SAAMBHA_CONVERSATION; the run was {call}");
    (conversation, sent)
}

/// Hands agent [name] a task [text] from conversation [parent]; its conversation id and what was sent. If
/// [hands_back], waits for its hand-back branch (AGENT-3), so it has finished.
async fn hand_task(app: &App, repo: &Path, name: &str, text: &str, parent: &str, hands_back: bool) -> (String, String) {
    let body = json!({"agent": name, "text": text, "async": true, "parent": parent});
    let sent = format!("POST /commands {body}");
    let (status, reply) = app.device(HERE).post("/commands", Some(body)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "test setup: sent {sent}; expected 202, got {status} {reply}");
    let conversation = reply["conversation"].as_str().unwrap_or_else(|| panic!("test setup: sent {sent}; expected a conversation id, got {reply}")).to_string();
    if hands_back {
        let branch = format!("agents/{name}/{}", &conversation[..8.min(conversation.len())]);
        let handed = async || support::git::has_branch(repo, &branch);
        assert!(eventually(handed).await, "AGENT-3: sent {sent}; expected the agent's reply handed back on {branch}; {}", evidence(app, name, &conversation));
    }
    (conversation, sent)
}

/// What the app kept of agent [name]'s conversation [conversation]: its history entries and its log's lines
/// naming either, for failure messages.
fn evidence(app: &App, name: &str, conversation: &str) -> String {
    let kept = app.history();
    let history: Vec<String> = kept.iter().map(Value::to_string).filter(|l| l.contains(conversation)).collect();
    let log = app.file("saambha.log");
    let lines: Vec<&str> = log.lines().collect();
    let near: Vec<&str> = lines.iter().enumerate().filter(|(_, l)| l.contains(name) || l.contains(conversation))
        .flat_map(|(i, _)| lines[i.saturating_sub(2)..(i + 3).min(lines.len())].to_vec()).collect();
    format!("its history entries: {history:?}; app log lines around it: {near:#?}")
}

/// Shows the chat (clicking the dot only if it's hidden).
async fn show_chat(app: &App) {
    let shown = async || app.on_screen().await.iter().any(|s| s == "New conversation" || s == "Conversations");
    if !eventually(shown).await { app.click_dot().await; }
}

/// The accessibility tree: (role, name, description, has an action, x, y), in order.
async fn tree(app: &App) -> Vec<(String, String, String, bool, i64, i64)> {
    let out = desktop(app.pid(), &["tree"]).await;
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| {
        let c: Vec<&str> = l.split('\t').collect();
        let unquote = |s: &str| s.trim_matches(['\'', '"']).to_string();
        let at: Vec<i64> = c.get(4)?.trim_matches(['(', ')']).split(", ").filter_map(|n| n.parse().ok()).collect();
        Some((c[0].to_string(), unquote(c[1]), unquote(c[2]), c[3] != "[]", *at.first()?, *at.get(1)?))
    }).collect()
}

/// The list items holding something named [name]: each one's states and texts.
async fn items(app: &App, name: &str) -> Vec<(Vec<String>, Vec<String>)> {
    let out = desktop(app.pid(), &["item", name]).await;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.split("--\n").filter(|b| !b.trim().is_empty()).map(|b| {
        let (states, texts): (Vec<&str>, Vec<&str>) = b.lines().partition(|l| l.starts_with("state: "));
        (states.iter().map(|s| s["state: ".len()..].to_string()).collect(), texts.iter().map(|s| s.to_string()).collect())
    }).collect()
}

/// Where in the tree the clickable entry showing all of [parts] (case-insensitively) is: (index, x, its name).
async fn entry(app: &App, parts: &[&str]) -> Option<(usize, i64, String)> {
    tree(app).await.into_iter().enumerate().find(|(_, (role, name, desc, action, _, _))| {
        let all = format!("{name} {desc}").to_lowercase();
        *action && role != "label" && parts.iter().all(|p| match p.strip_prefix('#') {
            Some(n) => counts(&all, n),
            None => all.contains(&p.to_lowercase()),
        })
    }).map(|(i, (_, name, _, _, x, _))| (i, x, name))
}

/// Whether [text] shows the count [n] as a number of its own followed by a word ("2 subtasks"): the spec
/// gives the toggle the number of nested subtasks, not the word it's shown with.
fn counts(text: &str, n: &str) -> bool {
    text.match_indices(&format!("{n} ")).any(|(i, _)| {
        let before = text[..i].chars().last();
        let after = text[i + n.len() + 1..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == ':' || c == '.') && after.is_some_and(char::is_alphabetic)
    })
}

/// Opens task [task] from the sidebar's Tasks section.
async fn open_task(app: &App, task: &str) {
    app.click("Tasks").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == task)).await,
        "TASK-4: opened the Tasks section; expected task {task} listed; on screen: {:?}", app.on_screen().await);
    app.pick(task).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "Run now")).await,
        "TASK-3: picked task {task}; expected its view with Run now; on screen: {:?}", app.on_screen().await);
}

/// TASK-4, TASK-5
#[tokio::test]
async fn agents_started_by_task_runs_nest_under_their_run_and_open_as_part_of_the_task() {
    let name = format!("ag{}", word());
    let repo = repo(&name, false);
    let repos = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;

    let task = format!("task-{}", word());
    let (run1_prompt, run2_prompt) = (format!("alpha {}", word()), format!("beta {}", word()));
    let (run1, sent1) = run_task(&app, &task, &run1_prompt).await;
    let (run2, sent2) = run_task(&app, &task, &run2_prompt).await;
    let texts = [format!("one {} {}", word(), word()), format!("two {} {}", word(), word()), format!("three {} {}", word(), word())];
    let (_, ha) = hand_task(&app, repo.path(), &name, &texts[0], &run1, true).await;
    let (_, hb) = hand_task(&app, repo.path(), &name, &texts[1], &run1, true).await;
    let (_, hc) = hand_task(&app, repo.path(), &name, &texts[2], &run2, true).await;
    let did = format!("ran task {task} twice ({sent1}, then {sent2}), then from its first run's conversation {run1} sent {ha}, then {hb}, and from its second run's {run2} sent {hc}");

    // TASK-4: none of the agents' conversations are in the main Conversations list.
    show_chat(&app).await;
    app.click("Conversations").await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let listed = app.on_screen().await;
    let leaked: Vec<&String> = listed.iter().filter(|s| texts.iter().any(|t| s.contains(t.as_str()))).collect();
    assert!(leaked.is_empty(), "TASK-4: {did}; expected none of the agent conversations in the sidebar's Conversations list; it shows {leaked:?}");

    // TASK-5: in the task's view, nested agent entries are collapsed by default under an accordion toggle.
    open_task(&app, &task).await;
    let runs_and_toggles = async || {
        entry(&app, &["Finished", &run1_prompt]).await.is_some()
            && entry(&app, &["Finished", &run2_prompt]).await.is_some()
            && entry(&app, &["#2", &run1_prompt]).await.is_some()
            && entry(&app, &["#1", &run2_prompt]).await.is_some()
    };
    assert!(eventually(runs_and_toggles).await,
        "TASK-5: {did}, then opened the task; expected both runs and their accordion toggles (counting 2 and 1 nested subtasks); on screen: {:?}", app.on_screen().await);
    for t in &texts {
        assert!(entry(&app, &[&name, t, "Finished"]).await.is_none(),
            "TASK-5: {did}, then opened the task; expected agent entry {t:?} collapsed by default; on screen: {:?}", app.on_screen().await);
    }

    // Expanding run 1 reveals only run 1's agents; expanding run 2 reveals run 2's.
    let t1 = entry(&app, &["#2", &run1_prompt]).await.unwrap();
    let _ = desktop(app.pid(), &["press", &t1.2]).await;
    assert!(eventually(async || entry(&app, &[&name, &texts[0], "Finished"]).await.is_some()
        && entry(&app, &[&name, &texts[1], "Finished"]).await.is_some()).await,
        "TASK-5: clicked run 1's accordion toggle {:?}; expected its two agent entries; on screen: {:?}", t1.2, app.on_screen().await);
    assert!(entry(&app, &[&name, &texts[2], "Finished"]).await.is_none(),
        "TASK-5: expanded only run 1; expected run 2's agent entry still collapsed; on screen: {:?}", app.on_screen().await);

    let t2 = entry(&app, &["#1", &run2_prompt]).await.unwrap();
    let _ = desktop(app.pid(), &["press", &t2.2]).await;
    assert!(eventually(async || entry(&app, &[&name, &texts[2], "Finished"]).await.is_some()).await,
        "TASK-5: clicked run 2's accordion toggle {:?}; expected its agent entry; on screen: {:?}", t2.2, app.on_screen().await);

    let r1 = entry(&app, &["Finished", &run1_prompt]).await.unwrap();
    let r2 = entry(&app, &["Finished", &run2_prompt]).await.unwrap();
    let mut a = vec![];
    for t in &texts { a.push(entry(&app, &[&name, t, "Finished"]).await.unwrap()); }
    let order = [("second run", &r2), ("its agent", &a[2]), ("first run", &r1), ("its second agent", &a[1]), ("its first agent", &a[0])];
    assert!(order.windows(2).all(|w| w[0].1.0 < w[1].1.0),
        "TASK-5: {did}, then opened the task and expanded both runs; expected, top to bottom: second run, its agent, first run, its agents newest first; found {:?}",
        order.iter().map(|(what, (i, _, n))| format!("{what} at {i}: {n:?}")).collect::<Vec<_>>());
    for (agent, run) in [(&a[0], &r1), (&a[1], &r1), (&a[2], &r2)] {
        assert!(agent.1 > run.1, "TASK-5: {did}, then opened the task; expected agent entry {:?} indented under its run {:?}; it starts at x {}, the run at x {}", agent.2, run.2, agent.1, run.1);
    }

    // Clicking a nested entry opens that agent conversation, with a back link, the task still selected.
    let clicked = a[1].2.clone();
    let task_words = task.replace('-', " ")[1..].to_string(); // "ask <word>": its title, whatever the first letter's case
    let _ = desktop(app.pid(), &["press", &clicked]).await;
    let when = format!("{did}, then opened the task and clicked agent entry {clicked:?}");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains("You said: ") && s.contains(&texts[1]))).await,
        "TASK-5: {when}; expected that agent conversation open, showing its reply to {:?}; on screen: {:?}", texts[1], app.on_screen().await);
    let selected = items(&app, &task).await;
    assert!(selected.iter().any(|(states, _)| states.iter().any(|s| s == "selected")),
        "TASK-5: {when}; expected task {task} still selected in the Tasks section; its rows' states: {selected:?}");
    let back = tree(&app).await.into_iter().find(|(role, n, d, action, _, _)| *action && role != "label" && n != "Back to the card"
        && (format!("{n} {d}").to_lowercase().contains("back") || (n.starts_with('←') && n.contains(&task_words)))).map(|t| t.1);
    let Some(back) = back else {
        panic!("TASK-5: {when}; expected a back link to the task; on screen: {:?}", app.on_screen().await)
    };

    // The back link returns to the task's view.
    let _ = desktop(app.pid(), &["press", &back]).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "Run now")).await,
        "TASK-5: {when}, then clicked its back link {back:?}; expected the task's view (Run now) again; on screen: {:?}", app.on_screen().await);
}

/// DOT-1, TASK-4, TASK-5
#[tokio::test]
async fn a_task_is_running_while_an_agent_its_run_started_is_running() {
    let name = format!("ag{}", word());
    let repo = repo(&name, true);
    let repos = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;

    let task = format!("task-{}", word());
    let prompt = format!("gamma {}", word());
    let (run, sent) = run_task(&app, &task, &prompt).await;
    show_chat(&app).await;
    app.click("Tasks").await;
    let row = async || items(&app, &task).await.into_iter().flat_map(|(_, t)| t).collect::<Vec<_>>();
    let running = |texts: &[String]| texts.iter().any(|s| s.to_lowercase().contains("running"));
    assert!(eventually(async || { let r = row().await; !r.is_empty() && !running(&r) }).await,
        "TASK-4: ran task {task} ({sent}) and it finished; expected its row in the Tasks section not running; it shows {:?}", row().await);

    let text = format!("four {} {}", word(), word());
    let posted = std::time::Instant::now();
    let (agent, handed) = hand_task(&app, repo.path(), &name, &text, &run, false).await;
    let did = format!("ran task {task} ({sent}), then from its run's conversation {run} sent {handed} to an agent that doesn't answer");
    assert!(eventually(async || running(&row().await)).await,
        "TASK-4: {did}; expected the task's row in the Tasks section to show it running; it shows {:?}; {}", row().await, evidence(&app, &name, &agent));
    assert!(eventually(async || app.descriptions().await.iter().any(|s| s.ends_with(" · 1 running"))).await,
        "DOT-1: {did}; expected one running while agent hangs; got {:?}", app.descriptions().await);

    app.pick(&task).await;
    assert!(eventually(async || entry(&app, &["#1", "Running", &prompt]).await.is_some()).await,
        "TASK-5: {did}, then opened the task; expected the run's accordion toggle showing a count of 1 and Running; looked {:.1}s after the POST; on screen: {:?}; {}", posted.elapsed().as_secs_f64(), app.on_screen().await, evidence(&app, &name, &agent));
    assert!(entry(&app, &[&name, &text, "Running"]).await.is_none(),
        "TASK-5: {did}, then opened the task; expected running agent entry collapsed by default; on screen: {:?}", app.on_screen().await);
    let toggle = entry(&app, &["#1", "Running", &prompt]).await.unwrap();
    let _ = desktop(app.pid(), &["press", &toggle.2]).await;
    assert!(eventually(async || entry(&app, &[&name, &text, "Running"]).await.is_some()).await,
        "TASK-5: {did}, then opened the task and expanded its toggle {:?}; expected the agent's entry showing its name {name:?}, its title (its task's text) and Running; on screen: {:?}; {}", toggle.2, app.on_screen().await, evidence(&app, &name, &agent));
}

/// CHAT-19
#[tokio::test]
async fn agents_started_by_a_conversation_collapse_in_sidebar_accordion() {
    let name = format!("ag{}", word());
    let repo = repo(&name, false);
    let repos = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;

    let parent_prompt = format!("parent {}", word());
    let body = json!({"text": parent_prompt, "speak": "none"});
    let (status, reply) = app.device(HERE).post("/commands", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "CHAT-19 setup: expected 200, got {status} {reply}");
    let calls: Vec<Value> = app.file("agent/claude_calls.jsonl").lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let parent = calls.iter().rev()
        .find(|c| c["input"].as_str().is_some_and(|i| i.contains(&parent_prompt)))
        .and_then(|c| c["conversation"].as_str())
        .expect("parent conversation id")
        .to_string();

    let t1 = format!("first {} {}", word(), word());
    let t2 = format!("second {} {}", word(), word());
    let _ = hand_task(&app, repo.path(), &name, &t1, &parent, true).await;
    let _ = hand_task(&app, repo.path(), &name, &t2, &parent, true).await;

    show_chat(&app).await;
    if !app.on_screen().await.iter().any(|s| s == "New conversation") {
        app.click("Conversations").await;
    }
    let toggle = std::sync::Mutex::new(None);
    let found = eventually(async || {
        app.hover(&parent_prompt, "0").await; // the toggle shows while its row is hovered
        let found = entry(&app, &["#2", &parent_prompt]).await;
        let ok = found.is_some();
        if ok { *toggle.lock().unwrap() = found; }
        ok
    }).await;
    assert!(found, "CHAT-19: expected parent conversation with a toggle counting 2 nested subtasks in Conversations; on screen: {:?}", app.on_screen().await);
    let toggle = toggle.into_inner().unwrap().unwrap();

    // Collapsed by default: nested agent conversations are not shown in the sidebar list.
    assert!(items(&app, &t1).await.is_empty() && items(&app, &t2).await.is_empty(),
        "CHAT-19: expected nested agents collapsed by default; t1={:?}, t2={:?}", items(&app, &t1).await, items(&app, &t2).await);

    // Clicking the toggle expands both nested agents newest first.
    let _ = desktop(app.pid(), &["press", &toggle.2]).await;
    assert!(eventually(async || !items(&app, &t1).await.is_empty() && !items(&app, &t2).await.is_empty()).await,
        "CHAT-19: expanded accordion {:?}; expected both nested agents shown; on screen: {:?}", toggle.2, app.on_screen().await);

    // Clicking a nested agent opens it, and its row has no menu.
    app.pick(&t2).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains("You said: ") && s.contains(&t2))).await,
        "CHAT-19: clicked nested agent {t2:?}; expected its conversation open; on screen: {:?}", app.on_screen().await);
    let row = app.hover(&t2, "0").await.unwrap_or_default();
    assert!(!row.iter().any(|s| s == "Conversation menu"), "CHAT-19, CHAT-8: expanded the parent's accordion and hovered nested agent {t2:?}'s row; expected no menu button on it; the row shows {row:?}");
    app.pointer_away().await;

    // Clicking the toggle again collapses the nested agents.
    let _ = desktop(app.pid(), &["press", &toggle.2]).await;
    assert!(eventually(async || items(&app, &t1).await.is_empty() && items(&app, &t2).await.is_empty()).await,
        "CHAT-19: collapsed accordion {:?}; expected nested agents hidden; t1={:?}", toggle.2, items(&app, &t1).await);
}

/// Starts a plain subtask [text] from conversation [parent] with `saambha commands run --async --parent {parent}`; what was run.
fn plain_subtask(app: &App, text: &str, parent: &str) -> String {
    let out = app.cli(&["commands", "run", "--async", "--parent", parent, text], &[("SAAMBHA_CONVERSATION", parent)], None);
    let ran = format!("`saambha commands run --async --parent {parent} {text:?}` from conversation {parent}");
    assert!(out.status.success(), "test setup: ran {ran}; expected it to succeed; it exited {} with stderr {:?}", out.status, String::from_utf8_lossy(&out.stderr));
    ran
}

/// Whether [parent] was woken with a run given [text].
fn woken(app: &App, parent: &str, text: &str) -> bool {
    app.file("agent/claude_calls.jsonl").lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .any(|c| c["conversation"] == parent && c["input"].as_str().is_some_and(|i| i.contains(text)))
}

/// TASK-4, TASK-5
#[tokio::test]
async fn plain_subtasks_started_by_a_task_run_nest_under_their_run() {
    let app = App::start("claude", &[], &[]).await;
    let task = format!("task-{}", word());
    let prompt = format!("delta {}", word());
    let (run, sent) = run_task(&app, &task, &prompt).await;
    let text = format!("plain {} {}", word(), word());
    let ran = plain_subtask(&app, &text, &run);
    let did = format!("ran task {task} ({sent}), then from its run's conversation {run} ran {ran}");
    assert!(eventually(async || woken(&app, &run, &text)).await, "SUBTASK-1: {did}; expected its reply to wake the run's conversation");

    show_chat(&app).await;
    app.click("Conversations").await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let leaked: Vec<String> = app.on_screen().await.into_iter().filter(|s| s.contains(&text)).collect();
    assert!(leaked.is_empty(), "TASK-4: {did}; expected the plain subtask kept out of the sidebar's Conversations list; it shows {leaked:?}");

    open_task(&app, &task).await;
    assert!(eventually(async || entry(&app, &["#1", &prompt]).await.is_some()).await,
        "TASK-5: {did}, then opened the task; expected the run with a toggle counting 1 nested subtask; on screen: {:?}", app.on_screen().await);
    assert!(entry(&app, &[&text, "Finished"]).await.is_none(),
        "TASK-5: {did}, then opened the task; expected the subtask's entry collapsed by default; on screen: {:?}", app.on_screen().await);
    let toggle = entry(&app, &["#1", &prompt]).await.unwrap();
    let _ = desktop(app.pid(), &["press", &toggle.2]).await;
    assert!(eventually(async || entry(&app, &[&text, "Finished"]).await.is_some()).await,
        "TASK-5: {did}, then opened the task and pressed its toggle {:?}; expected the plain subtask's entry with its title {text:?} and Finished; on screen: {:?}", toggle.2, app.on_screen().await);
    let run_at = entry(&app, &["Finished", &prompt]).await.map(|e| e.1);
    let sub = entry(&app, &[&text, "Finished"]).await.unwrap();
    assert!(run_at.is_some_and(|x| sub.1 > x), "TASK-5: {did}; expected the subtask's entry {:?} indented under its run (at x {run_at:?}); it starts at x {}", sub.2, sub.1);

    let _ = desktop(app.pid(), &["press", &sub.2]).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains("You said: ") && s.contains(&text))).await,
        "TASK-5: {did}, then clicked its nested entry {:?}; expected that subtask conversation open with its reply; on screen: {:?}", sub.2, app.on_screen().await);
    let selected = items(&app, &task).await;
    assert!(selected.iter().any(|(states, _)| states.iter().any(|s| s == "selected")),
        "TASK-5: {did}, then opened its nested subtask; expected task {task} still selected in the Tasks section; its rows' states: {selected:?}");
}

/// TASK-4, TASK-5
#[tokio::test]
async fn a_task_is_running_while_a_plain_subtask_its_run_started_is_running() {
    let app = App::start("claude", &[], &[]).await;
    let task = format!("task-{}", word());
    let prompt = format!("epsilon {}", word());
    let (run, sent) = run_task(&app, &task, &prompt).await;
    show_chat(&app).await;
    app.click("Tasks").await;
    let row = async || items(&app, &task).await.into_iter().flat_map(|(_, t)| t).collect::<Vec<_>>();
    let running = |texts: &[String]| texts.iter().any(|s| s.to_lowercase().contains("running"));
    assert!(eventually(async || { let r = row().await; !r.is_empty() && !running(&r) }).await,
        "TASK-4: ran task {task} ({sent}) and it finished; expected its row not running; it shows {:?}", row().await);

    app.write("agent/claude_mode", "hang\n");
    let text = format!("plain {} {}", word(), word());
    let ran = plain_subtask(&app, &text, &run);
    let did = format!("ran task {task} ({sent}), then from its run's conversation {run} ran {ran}, whose run never answers");
    assert!(eventually(async || running(&row().await)).await,
        "TASK-4: {did}; expected the task's row in the Tasks section to show it running; it shows {:?}", row().await);
    app.pick(&task).await;
    assert!(eventually(async || entry(&app, &["#1", "Running", &prompt]).await.is_some()).await,
        "TASK-5: {did}, then opened the task; expected the run's toggle counting 1 nested subtask, with Running; on screen: {:?}", app.on_screen().await);
}

/// TASK-3, TASK-4
#[tokio::test]
async fn runs_load_more_newest_first() {
    let app = App::start("claude", &[], &[]).await;
    let task = format!("task-{}", word());
    let mut prompts = vec![];
    for _ in 0..45 {
        let text = format!("check {}", word());
        run_task(&app, &task, &text).await;
        prompts.push(text);
    }
    show_chat(&app).await;
    support::pages::pop_out(&app, "TASK-3").await;
    open_task(&app, &task).await;
    prompts.reverse();
    support::pages::check(&app, "TASK-3", &prompts).await;
}

/// TASK-4
#[tokio::test]
async fn tasks_load_more_without_skips() {
    let app = App::start("claude", &[], &[]).await;
    let mut tasks = vec![];
    for _ in 0..51 {
        let task = format!("task-{}", word());
        run_task(&app, &task, &word()).await;
        tasks.push(task);
    }
    show_chat(&app).await;
    support::pages::pop_out(&app, "TASK-4").await;
    app.click("Tasks").await;
    support::pages::check(&app, "TASK-4", &tasks).await;
}

/// TASK-5
#[tokio::test]
async fn task_subtasks_double() {
    for count in [10, 35] {
        let app = App::start("claude", &[], &[]).await;
        let task = format!("task-{}", word());
        let prompt = format!("check {}", word());
        let (run, sent) = run_task(&app, &task, &prompt).await;
        let mut names = vec![];
        for _ in 0..count {
            let text = format!("plain {}", word());
            let ran = plain_subtask(&app, &text, &run);
            assert!(eventually(async || woken(&app, &run, &text)).await,
                "TASK-5: {sent}, {ran}; expected wakeup; calls: {}", app.file("agent/claude_calls.jsonl"));
            names.push(text);
        }
        show_chat(&app).await;
        open_task(&app, &task).await;
        let toggle = entry(&app, &[&format!("#{count}"), &prompt]).await;
        assert!(toggle.is_some(), "TASK-5: {sent}, started {names:?}; expected toggle counting {count}, got {:?}", app.on_screen().await);
        let _ = desktop(app.pid(), &["press", &toggle.unwrap().2]).await;
        names.reverse();
        support::pages::check(&app, "TASK-5", &names).await;
    }
}

/// TASK-6, CMD-8, CMD-9, AGENT-15
#[tokio::test]
async fn scheduled_agent_runs_are_fresh_and_take_direct_followups() {
    let name = format!("ag{}", word());
    let repo = repo(&name, false);
    let repos = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;
    let task = format!("task-{}", word());
    let a = format!("alpha {}", word());
    let b = format!("beta {}", word());
    let body = json!({"text":a,"agent":name,"task":task,"speak":"none"});
    let (status,first) = app.device(HERE).post("/commands",Some(body.clone())).await;
    assert_eq!(status,StatusCode::OK,"TASK-6: POST /commands {body}; expected 200, got {status} {first}");
    let args = ["commands","run","--task",&task,"--agent",&name,"--json",&b];
    let out = app.cli(&args,&[],None);
    let second: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    assert!(out.status.success() && first["conversation"] != second["conversation"] && first["branch"] != second["branch"],
        "TASK-6: after {body} returned {first}, expected fresh conversation and branch for {args:?}, got {out:?}");
    for (prompt,reply) in [(&a,&first),(&b,&second)] {
        assert!(reply["conversation"].is_string() && reply["input"] == *prompt && reply["text"].as_str().is_some_and(|t| t.contains(prompt))
            && reply["files"].as_array().is_some_and(|a| a.contains(&json!("claude_calls.jsonl")))
            && reply["branch"].as_str().is_some_and(|s| support::git::has_branch(repo.path(),s)),
            "TASK-6: {task} agent {name} sent {prompt:?}; expected agent conversation, echo and call log handed back on branch, got {reply}");
    }
    show_chat(&app).await;
    open_task(&app,&task).await;
    assert!(eventually(async || entry(&app,&["Finished",&a]).await.is_some() && entry(&app,&["Finished",&b]).await.is_some()).await,
        "TASK-6: expected both finished runs {a:?}, {b:?} under {task}; got {:?}",app.on_screen().await);
    let row = entry(&app,&["Finished",&a]).await.unwrap();
    let _ = desktop(app.pid(),&["press",&row.2]).await;
    assert!(eventually(async || {
        let screen = app.on_screen().await;
        screen.iter().any(|s| s.contains("You said: ") && s.contains(&a)) && screen.iter().any(|s| s.starts_with("claude · ") && !s.ends_with('▾'))
    }).await,"TASK-6: opened {a:?}; expected reply and read-only claude model footer, got {:?}",app.on_screen().await);
    let follow = format!("direct {}",word());
    app.type_in_chat(&follow).await;
    let branch = first["branch"].as_str().unwrap();
    let log = || support::git::git_ok(repo.path(),&["show",&format!("{branch}:claude_calls.jsonl")]);
    assert!(eventually(async || log().contains(&follow)).await,"AGENT-15: typed {follow:?} in {a:?}; expected agent call on {branch}, got {}",log());
}
