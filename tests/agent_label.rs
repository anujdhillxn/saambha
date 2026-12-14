//! The chat footer's harness and model label on an agent's task conversation (specs/agents.md AGENT-8),
//! from the desktop. An agent with a random name (and, for agy, a random model of the fake's) is written
//! to a fresh repo (SAAMBHA_AGENT_REPOS) and handed a task (POST /subtasks); once it has handed back, the
//! app is restarted showing that task's conversation (SAAMBHA_OPEN_CONVERSATION) and its footer's button
//! is read through the accessibility tree: its name, its tooltip (description) and its states, and pressed
//! to see that no picker opens. The same is checked for a regular conversation and New conversation.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::process::Command;

use reqwest::StatusCode;
use serde_json::json;
use support::{App, HERE, desktop, eventually};

/// Model ids the fake `agy models` lists, for an agent's AGENT.md to name.
const AGY_IDS: [&str; 3] = ["gemini-4-hydrogen-high", "gemini-4-hydrogen-low", "gemini-4-neon-medium"];
const BUTTONS: [&str; 4] = ["button", "push button", "toggle button", "radio button"];

/// Held for the whole of each test, so one's clicks can't land on another's app.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn random(seed: u8) -> u64 {
    RandomState::new().hash_one(seed)
}

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = random(0);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "test setup: git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
}

/// A fresh git repo with one agent [name] on [harness] ([model] if any), and its AGENT.md's path.
fn repo(name: &str, harness: &str, model: Option<&str>) -> (tempfile::TempDir, std::path::PathBuf) {
    let repo = tempfile::Builder::new().prefix(&format!("repo-{}-", word())).tempdir().unwrap();
    let dir = repo.path();
    let model = model.map(|m| format!("model: {m}\n")).unwrap_or_default();
    let agent_md = dir.join(".saambha/agents").join(name).join("AGENT.md");
    for (file, text) in [
        ("src/main.rs".into(), "fn main() {}\n".to_string()),
        (agent_md.clone(), format!("---\nname: {name}\ndescription: {} {}\nharness: {harness}\n{model}writes: claude_calls.jsonl, agy_calls.jsonl, src\nreads: src\n---\nWork on the task.\n", word(), word())),
    ] {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(dir, &["init", "-q", "-b", "master"]);
    git(dir, &["add", "-A"]);
    git(dir, &["-c", "user.name=me", "-c", "user.email=me@x", "commit", "-q", "-m", "First"]);
    (repo, agent_md)
}

/// Hands agent [name] a task; its conversation's id, what was sent, and the task's text. If [hands_back]
/// (an agent that can run it), waits for its hand-back branch (AGENT-3), so it has replied.
async fn hand_task(app: &App, repo: &Path, name: &str, hands_back: bool) -> (String, String, String) {
    let text = format!("task {} {}", word(), word());
    let body = json!({"agent": name, "text": text, "parent": format!("p-{}", word())});
    let sent = format!("POST /subtasks {body}");
    let (status, reply) = app.device(HERE, None).post("/subtasks", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "test setup: sent {sent}; expected 200, got {status} {reply}");
    let conversation = reply["conversation"].as_str().unwrap_or_else(|| panic!("test setup: sent {sent}; expected a conversation id, got {reply}")).to_string();
    if hands_back {
        let branch = format!("agents/{name}/{}", &conversation[..8.min(conversation.len())]);
        let handed = async || Command::new("git").current_dir(repo).args(["rev-parse", "--verify", "-q", &branch]).output().is_ok_and(|o| o.status.success());
        assert!(eventually(handed).await, "AGENT-3: sent {sent}; expected the agent's reply handed back on {branch}");
    }
    (conversation, sent, text)
}

/// Waits for the chat to show the task conversation: the task [text] it was given (AGENT-1).
async fn shows_task(app: &App, text: &str, conversation: &str) {
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(text))).await,
        "AGENT-1: opened agent task conversation {conversation}; expected it to show the task it was given, {text:?}; on screen: {:?}", app.on_screen().await);
}

/// The footer's harness and model button: the first button whose name starts with one of the
/// [starts]; its name, tooltip and states. None if no such button is on screen.
async fn footer_button(app: &App, starts: &[&str]) -> Option<(String, String, Vec<String>)> {
    let out = desktop(app.pid(), &["tree"]).await;
    let tree = String::from_utf8_lossy(&out.stdout).into_owned();
    let name = tree.lines().find_map(|l| {
        let mut cols = l.split('\t');
        let role = cols.next()?;
        let name = cols.next()?.trim_matches(['\'', '"']);
        (BUTTONS.contains(&role) && starts.iter().any(|s| name.starts_with(s))).then(|| name.to_string())
    })?;
    let out = desktop(app.pid(), &["states", &name]).await;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let tooltip = text.lines().find_map(|l| l.strip_prefix("description: ")).unwrap_or("").to_string();
    let states = text.lines().filter(|l| !l.starts_with("description: ")).map(String::from).collect();
    Some((name, tooltip, states))
}

/// Whether the chat's harness, model and effort picker is open: its popover offers models and efforts.
async fn picker_open(app: &App) -> bool {
    app.on_screen().await.iter().any(|s| s.contains(" Model ") && s.contains(" Effort"))
}

/// The chat's own pick label for New conversation, "<harness> · <model>" (CHAT-11).
async fn chat_pick(app: &App) -> Option<String> {
    app.on_screen().await.into_iter().find(|s| s.contains(" · ") && !s.contains('▾') && ["claude", "agy", "builtin"].iter().any(|h| s.starts_with(h)))
}

/// Shows the chat: a restart reopens it as it was left (CHAT-2), so the dot is clicked only if it's hidden.
async fn show_chat(app: &App) {
    let shown = async || app.on_screen().await.iter().any(|s| s == "New conversation" || s == "Conversations");
    if !eventually(shown).await { app.click_dot().await; }
}

/// Checks the footer shows [label] on [when], with a tooltip naming [names], and offers no switcher.
async fn check_no_switcher(app: &App, label: &str, names: &[&str], when: &str) {
    assert!(eventually(async || footer_button(app, &[label]).await.is_some()).await,
        "AGENT-8: {when}; expected the footer's harness and model label to show {label:?}; on screen: {:?}", app.on_screen().await);
    let (name, tooltip, states) = footer_button(app, &[label]).await.unwrap();
    assert!(!name.contains('▾'),
        "AGENT-8: {when}; expected the footer's label {label:?} with no dropdown arrow; its button is named {name:?}");
    assert!(names.iter().all(|n| tooltip.contains(n)),
        "AGENT-8: {when}; expected the footer's label to have a tooltip naming {names:?}; its tooltip is {tooltip:?}");
    assert!(!states.iter().any(|s| s == "sensitive" || s == "enabled"),
        "AGENT-8: {when}; expected the footer's label button {name:?} insensitive; its states are {states:?}");
    let _ = desktop(app.pid(), &["click", &name]).await;
    let _ = desktop(app.pid(), &["press", &name]).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(!picker_open(app).await,
        "AGENT-8: {when}; pressed the footer's label {name:?}; expected main Saambha's harness, model and effort picker not to open; on screen: {:?}", app.on_screen().await);
}

/// Checks main Saambha's picker is offered as usual on [when]: its button has the arrow and opens.
async fn check_switcher(app: &App, when: &str) {
    let starts = ["claude · ", "agy · ", "builtin · "];
    let arrowed = async || footer_button(app, &starts).await.is_some_and(|(n, _, _)| n.contains('▾'));
    assert!(eventually(arrowed).await,
        "AGENT-8, CHAT-11: {when}; expected main Saambha's harness and model picker in the footer, with its dropdown arrow; on screen: {:?}", app.on_screen().await);
    let (name, _, states) = footer_button(app, &starts).await.unwrap();
    assert!(states.iter().any(|s| s == "sensitive" || s == "enabled"),
        "AGENT-8, CHAT-11: {when}; expected the footer's picker button {name:?} sensitive; its states are {states:?}");
    let _ = desktop(app.pid(), &["click", &name]).await;
    assert!(eventually(async || picker_open(app).await).await,
        "AGENT-8, CHAT-11: {when}; pressed the footer's picker {name:?}; expected the harness, model and effort picker to open; on screen: {:?}", app.on_screen().await);
}

/// AGENT-8: an agent naming its model shows it; with its AGENT.md gone, its name.
#[tokio::test]
async fn an_agents_task_conversation_shows_its_own_harness_and_model_without_a_switcher() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (name, model) = (word(), AGY_IDS[random(1) as usize % 3]);
    let (repo, agent_md) = repo(&name, "agy", Some(model));
    let repos = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;
    let (conversation, sent, text) = hand_task(&app, repo.path(), &name, false).await;

    let app = app.restart(&[("AGENT_REPOS", &repos), ("OPEN_CONVERSATION", &conversation)]).await;
    show_chat(&app).await;
    shows_task(&app, &text, &conversation).await;
    let label = format!("agy · {model}");
    let when = format!("agent {name:?}'s AGENT.md gives harness agy, model {model} (main Saambha runs claude); sent {sent}, then opened its task conversation {conversation}");
    check_no_switcher(&app, &label, &["agy", model], &when).await;

    // Its AGENT.md gone: the agent's name, still no switcher.
    std::fs::remove_file(&agent_md).unwrap();
    let app = app.restart(&[("AGENT_REPOS", &repos), ("OPEN_CONVERSATION", &conversation)]).await;
    show_chat(&app).await;
    shows_task(&app, &text, &conversation).await;
    let when = format!("sent {sent}, removed agent {name:?}'s AGENT.md ({}), then opened its task conversation {conversation}", agent_md.display());
    check_no_switcher(&app, &name, &[], &when).await;

    // New conversation offers main Saambha's picker as usual.
    app.click("New conversation").await;
    check_switcher(&app, &format!("{when}, then clicked New conversation")).await;
}

/// AGENT-8: an agent naming no model shows its harness's default; a regular conversation offers the picker.
#[tokio::test]
async fn an_agent_naming_no_model_shows_its_harnesses_default_and_regular_conversations_keep_the_picker() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let name = word();
    let (repo, _) = repo(&name, "claude", None);
    let repos = repo.path().to_string_lossy().into_owned();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let session = format!("chat-{}", word());
    let history = [json!({"time": now - 60, "said": format!("hello {}", word()), "reply": "Regular reply.", "session": session})];
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &history).await;
    app.click_dot().await;
    app.click("New conversation").await;
    // claude's default model: what New conversation starts from with nothing picked (CHAT-11).
    assert!(eventually(async || chat_pick(&app).await.is_some_and(|p| p.starts_with("claude · "))).await,
        "CHAT-11: opened the chat on New conversation; expected its pick \"claude · <model>\"; on screen: {:?}", app.on_screen().await);
    let claude_default = chat_pick(&app).await.unwrap().split(" · ").nth(1).unwrap().to_string();

    let (conversation, sent, text) = hand_task(&app, repo.path(), &name, true).await;
    let app = app.restart(&[("AGENT_REPOS", &repos), ("OPEN_CONVERSATION", &conversation)]).await;
    show_chat(&app).await;
    shows_task(&app, &text, &conversation).await;
    let label = format!("claude · {claude_default}");
    let when = format!("agent {name:?}'s AGENT.md gives harness claude and no model (claude's default is {claude_default}); sent {sent}, then opened its task conversation {conversation}");
    check_no_switcher(&app, &label, &["claude", &claude_default], &when).await;

    // A regular conversation offers main Saambha's picker as usual.
    let app = app.restart(&[("AGENT_REPOS", &repos), ("OPEN_CONVERSATION", &session)]).await;
    show_chat(&app).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "Regular reply.")).await,
        "test setup: opened regular conversation {session}; expected its reply shown; on screen: {:?}", app.on_screen().await);
    check_switcher(&app, &format!("opened regular conversation {session} (after agent {name:?}'s task conversation)")).await;
}
