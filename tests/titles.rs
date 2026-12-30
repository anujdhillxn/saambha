//! Conversation titles (specs/chat.md, CHAT-12 to CHAT-14). The `builtin` harness's model is a stand-in
//! chat completions API (support/model.rs) at SAAMBHA_OLLAMA_URL, which answers with a fresh title, fails, or
//! hangs; conversations are answered by the fake Claude Code, so every request the stand-in gets is for a
//! title. Where a title shows is read from the accessibility tree: the header bar is what sits above the
//! sidebar's New conversation button, the sidebar what sits below the header and left of that button's
//! right edge (CHAT-6). The mouse clicks land on whatever is on top, so these tests take turns
//! Each test runs on its own isolated virtual display.

mod support;

use support::word;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::model::{Answer, Model};
use support::{App, HERE, desktop, eventually};


fn words(n: usize) -> Vec<String> {
    (0..n).map(|_| word()).collect()
}

/// The app, answered by the fake Claude Code, its builtin model [model] at SAAMBHA_OLLAMA_URL; and the
/// model name it's set to (SAAMBHA_BUILTIN_MODEL).
async fn start(model: &Model, extra: &[(&str, &str)]) -> (App, String) {
    let name = format!("model-{}", word());
    let mut settings = vec![("OLLAMA_URL", model.url.as_str()), ("BUILTIN_MODEL", name.as_str())];
    settings.extend_from_slice(extra);
    (App::start("claude", &settings, &[]).await, name)
}

/// Sends [text] as a command from this machine, as the hotkey does; what was sent, for messages.
async fn command(app: &App, text: &str, spec: &str) -> String {
    let body = json!({"text": text, "speak": "none"});
    let sent = format!("POST /commands {body}");
    let (status, reply) = app.device(HERE).post("/commands", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{spec}: sent {sent}; expected 200, got {status} {reply}");
    sent
}

/// The fake Claude Code's runs, oldest first: their args and input.
fn runs(app: &App) -> Vec<Value> {
    app.file("agent/claude_calls.jsonl").lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

/// Where [name] shows in the chat: how many times in its header bar, and in its sidebar.
async fn places(app: &App, name: &str) -> (usize, usize) {
    let tree = String::from_utf8_lossy(&desktop(app.pid(), &["tree"]).await.stdout).into_owned();
    let nodes: Vec<(String, String, [i64; 4])> = tree.lines().filter_map(|line| {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 { return None; }
        let nums: Vec<i64> = cols[4].trim_matches(['(', ')']).split(',').filter_map(|n| n.trim().parse().ok()).collect();
        Some((cols[0].to_string(), cols[1].trim_matches(['\'', '"']).to_string(), <[i64; 4]>::try_from(nums).ok()?))
    }).collect();
    let Some((_, _, edge)) = nodes.iter().find(|(r, n, _)| n == "New conversation" || (r == "label" && n == "Tasks")) else { return (0, 0) };
    let shown: Vec<&[i64; 4]> = nodes.iter().filter(|(_, n, _)| n == name).map(|(_, _, at)| at).collect();
    let header = shown.iter().filter(|at| at[1] + at[3] <= edge[1]).count();
    let sidebar = shown.iter().filter(|at| at[1] + at[3] > edge[1] && at[0] < edge[0] + edge[2]).count();
    (header, sidebar)
}

/// Whether [title] comes to show in both the header bar and the sidebar.
async fn titled(app: &App, title: &str) -> bool {
    eventually(async || { let (h, s) = places(app, title).await; h > 0 && s > 0 }).await
}

/// What the chat shows, for messages.
async fn screen(app: &App) -> String {
    format!("on screen: {:?}", app.on_screen().await)
}

/// The text of a title request's messages, all together.
fn asked(request: &Value) -> String {
    request["messages"].as_array().map(|m| m.iter().map(|m| m["content"].to_string()).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

/// CHAT-12, CHAT-13
#[tokio::test]
async fn the_first_message_asks_the_builtin_model_for_a_title_which_the_chat_shows() {
    let title = words(3).join(" ");
    let model = Model::start(Answer::Text(format!("  {title}\n"))).await;
    let (app, name) = start(&model, &[]).await;
    let first = words(4);
    let sent = command(&app, &first.join(" "), "CHAT-12").await;
    app.click_dot().await;

    assert!(eventually(async || !model.requests().is_empty()).await,
        "CHAT-13: sent {sent} (a conversation's first message), SAAMBHA_OLLAMA_URL {}; expected a request for its title there; none came", model.url);
    let (target, body) = &model.requests()[0];
    assert_eq!(target, "POST /v1/chat/completions",
        "CHAT-13: sent {sent}; expected the title asked for with POST /v1/chat/completions at SAAMBHA_OLLAMA_URL; got {target} {body}");
    assert_eq!(body["model"], json!(name),
        "CHAT-13: SAAMBHA_BUILTIN_MODEL {name}, sent {sent}; expected the title asked of model {name}; the request was {body}");
    let text = asked(body);
    assert!(first.iter().all(|w| text.contains(w.as_str())),
        "CHAT-12: sent {sent}; expected the title request to carry the request to sum up ({:?}); its messages were {text}", first.join(" "));

    assert!(titled(&app, &title).await,
        "CHAT-12, CHAT-13: sent {sent}; the model answered {:?}; expected the title {title:?} (trimmed) in the chat's header bar and sidebar; header and sidebar hold it {:?} times; {}",
        format!("  {title}\n"), places(&app, &title).await, screen(&app).await);

    let calls = runs(&app);
    assert!(calls.iter().all(|c| !c.to_string().contains(&title)),
        "CHAT-12: sent {sent}; expected the title request not part of the conversation; the conversation's harness was given the title {title:?}: {calls:?}");
}

/// CHAT-12
#[tokio::test]
async fn only_the_first_message_asks_for_a_title_and_the_title_stays_out_of_the_conversation() {
    let title = words(2).join(" ");
    let model = Model::start(Answer::Text(title.clone())).await;
    let (app, _) = start(&model, &[]).await;
    let first = words(3).join(" ");
    let sent = command(&app, &first, "CHAT-12").await;
    app.click_dot().await;
    assert!(titled(&app, &title).await,
        "CHAT-12: sent {sent}, the model answering {title:?}; expected that title in the header bar and sidebar; {}", screen(&app).await);

    let second = words(3).join(" ");
    app.type_in_chat(&second).await;
    assert!(eventually(async || runs(&app).len() >= 2).await,
        "CHAT-12: then typed {second:?} in the same conversation; the agent was never run for it");
    tokio::time::sleep(Duration::from_secs(1)).await; // time for a second title request, if it makes one
    let requests = model.requests();
    assert_eq!(requests.len(), 1,
        "CHAT-12: sent {sent}, then typed {second:?} in the same conversation; expected only its first message to ask for a title; the model got {requests:?}");
    let second_run = &runs(&app)[1];
    assert!(!second_run.to_string().contains(&title),
        "CHAT-12: typed {second:?} after the title {title:?} came; expected the title request not part of the conversation's context; the harness was run with {second_run}");
    assert!(titled(&app, &title).await,
        "CHAT-12: typed a second message {second:?}; expected the title {title:?} kept; {}", screen(&app).await);
}

/// CHAT-12
#[tokio::test]
async fn the_reply_never_waits_on_the_title_and_the_first_message_titles_it_until_then() {
    let title = words(3).join(" ");
    let model = Model::start(Answer::Text(title.clone())).await;
    model.hold();
    let (app, _) = start(&model, &[]).await;
    let parts = words(4);
    let first = format!("  {}\t {}\n\n{}   {} ", parts[0], parts[1], parts[2], parts[3]);
    let collapsed = parts.join(" ");
    let sent = command(&app, &first, "CHAT-12").await; // its reply came, the model still holding the title
    app.click_dot().await;

    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&parts[3]))).await,
        "CHAT-12: sent {sent} with the builtin model not answering the title; expected the reply not to wait on it and show in the chat; {}", screen(&app).await);
    assert!(!model.requests().is_empty(), "CHAT-12: sent {sent}; expected a title request to the builtin model alongside the reply; none came");
    assert!(titled(&app, &collapsed).await,
        "CHAT-12: sent {sent}, its title not yet come; expected the conversation titled with its first message, whitespace collapsed ({collapsed:?}), in the header bar and sidebar; they hold it {:?} times; {}",
        places(&app, &collapsed).await, screen(&app).await);

    model.release();
    assert!(titled(&app, &title).await,
        "CHAT-12: sent {sent}; then the model answered the title {title:?}; expected the header bar and sidebar to show it; {}", screen(&app).await);
}

/// CHAT-12
#[tokio::test]
async fn a_failed_title_leaves_the_first_message_as_title() {
    let model = Model::start(Answer::Fail).await;
    let (app, _) = start(&model, &[]).await;
    let parts = words(3);
    let first = format!("{}  \n {}\t{}", parts[0], parts[1], parts[2]);
    let collapsed = parts.join(" ");
    let sent = command(&app, &first, "CHAT-12").await;
    app.click_dot().await;
    assert!(eventually(async || !model.requests().is_empty()).await, "CHAT-12: sent {sent}; expected a title request to the builtin model; none came");
    tokio::time::sleep(Duration::from_secs(1)).await; // its failure taken in
    assert!(titled(&app, &collapsed).await,
        "CHAT-12: sent {sent}, the builtin model failing (500); expected the conversation titled with its first message, whitespace collapsed ({collapsed:?}), in the header bar and sidebar; they hold it {:?} times; {}",
        places(&app, &collapsed).await, screen(&app).await);
}

/// CHAT-12
#[tokio::test]
async fn a_title_is_kept_across_restarts() {
    let title = words(3).join(" ");
    let model = Model::start(Answer::Text(title.clone())).await;
    let (app, name) = start(&model, &[]).await;
    let first = words(3).join(" ");
    let sent = command(&app, &first, "CHAT-12").await;
    app.click_dot().await;
    assert!(titled(&app, &title).await, "CHAT-12: sent {sent}, the model answering {title:?}; expected that title shown; {}", screen(&app).await);

    model.answer(Answer::Fail); // so it can't be asked again
    let app = app.restart(&[("OLLAMA_URL", &model.url), ("BUILTIN_MODEL", &name)]).await;
    app.click_dot().await;
    assert!(eventually(async || places(&app, &title).await.1 > 0).await,
        "CHAT-12: sent {sent}, titled {title:?}, then restarted Saambha (the model now failing); expected the sidebar still to show {title:?}; {}", screen(&app).await);
    app.pick(&title).await;
    assert!(titled(&app, &title).await,
        "CHAT-12: after the restart, picked {title:?} in the sidebar; expected the header bar to show {title:?}; {}", screen(&app).await);
    assert_eq!(model.requests().len(), 1, "CHAT-12: the title came before the restart; expected it kept, not asked for again; the model got {:?}", model.requests());
}

/// CHAT-12, CHAT-14
#[tokio::test]
async fn a_branch_keeps_its_conversations_title_and_asks_for_none() {
    let title = words(3).join(" ");
    let model = Model::start(Answer::Text(title.clone())).await;
    let (app, _) = start(&model, &[]).await;
    let first = words(3).join(" ");
    let sent = command(&app, &first, "CHAT-14").await;
    app.click_dot().await;
    assert!(titled(&app, &title).await, "CHAT-12: sent {sent}, the model answering {title:?}; expected that title shown; {}", screen(&app).await);

    let branch = format!("carry on {}", word());
    let say = format!("Branching {}", word());
    let reply = json!({"say": say, "branch": branch});
    app.write("agent/claude_reply", &reply.to_string());
    let second = words(3).join(" ");
    app.type_in_chat(&second).await;
    // The run replying with the branch has begun; the next (the branch's own message) hangs, so it can't
    // branch again.
    assert!(eventually(async || runs(&app).len() >= 2).await, "CHAT-14: typed {second:?}; the agent was never run for it");
    app.write("agent/claude_mode", "hang");
    let did = format!("sent {sent}, titled {title:?}, then typed {second:?}, answered {reply}");

    assert!(eventually(async || runs(&app).iter().any(|r| r["input"].as_str().is_some_and(|i| i.contains(&branch)))).await,
        "CHAT-14: {did}; expected {branch:?} sent as the user's message in a copy of the conversation; the agent's runs: {:?}", runs(&app));
    let earlier = format!("You said: {first}");
    assert!(eventually(async || {
        let shown = app.on_screen().await;
        shown.iter().any(|s| s.contains(&branch)) && shown.iter().any(|s| s.starts_with("You said: ") && s.contains(&first))
    }).await,
        "CHAT-14: {did}; expected the chat to show the copy: its history (the reply {earlier:?}) and {branch:?} sent there; {}", screen(&app).await);
    assert!(eventually(async || { let (h, s) = places(&app, &title).await; h > 0 && s >= 2 }).await,
        "CHAT-12, CHAT-14: {did}; expected the copy titled {title:?} like the conversation it branched from (shown in the header bar), and both in the sidebar under it; header and sidebar hold it {:?} times; {}",
        places(&app, &title).await, screen(&app).await);
    let requests = model.requests();
    assert_eq!(requests.len(), 1, "CHAT-12: {did}; expected the branch to ask for no title of its own; the model got {requests:?}");

    // CHAT-14: the conversation branched from is left as it is.
    let _ = std::fs::remove_file(app.work.path().join("agent/claude_reply")); // no more branches
    let _ = std::fs::remove_file(app.work.path().join("agent/claude_mode")); // so it answers again
    let has = |shown: &[String], text: &str| shown.iter().any(|s| s.contains(text));
    let Some(original) = showing(&app, &title, &first, |shown| !has(shown, &branch)).await else {
        panic!("CHAT-14: {did}; expected the conversation it branched from in the sidebar (titled {title:?}) with its history as it was, without {branch:?}; no conversation titled {title:?} shows that; {}", screen(&app).await)
    };
    let was = [first.clone(), format!("You said: {first}"), second.clone(), say.clone()];
    let missing: Vec<&String> = was.iter().filter(|w| !has(&original, w)).collect();
    assert!(missing.is_empty(),
        "CHAT-14: {did}; expected the conversation it branched from to show its history as it was ({was:?}); picked it in the sidebar, it lacks {missing:?}; on screen: {original:?}");

    let third = words(3).join(" ");
    app.type_in_chat(&third).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&third))).await,
        "CHAT-14: {did}; then typed {third:?} in the conversation it branched from; expected its reply there; {}", screen(&app).await);
    let shown = app.on_screen().await;
    assert!(!has(&shown, &branch),
        "CHAT-14: {did}; then typed {third:?} in the conversation it branched from; expected that conversation still without {branch:?}; on screen: {shown:?}");
    let Some(copy) = showing(&app, &title, &branch, |_| true).await else {
        panic!("CHAT-14: {did}, then typed {third:?} in the original; expected the copy (titled {title:?}, holding {branch:?}) still in the sidebar; {}", screen(&app).await)
    };
    assert!(!has(&copy, &third),
        "CHAT-14: {did}, then typed {third:?} in the conversation it branched from; expected it not to show in the copy; picked the copy, on screen: {copy:?}");
}

/// Picks, one after another, each conversation in the sidebar titled [title]; what the chat shows of the
/// first whose shown history holds [holding] and meets [also], or None.
async fn showing(app: &App, title: &str, holding: &str, also: impl Fn(&[String]) -> bool) -> Option<Vec<String>> {
    for nth in 0..places(app, title).await.1 {
        if !desktop(app.pid(), &["pick", title, &nth.to_string()]).await.status.success() { continue; }
        tokio::time::sleep(Duration::from_millis(500)).await;
        eventually(async || app.on_screen().await.iter().any(|s| s.contains(holding))).await;
        let shown = app.on_screen().await;
        if shown.iter().any(|s| s.contains(holding)) && also(&shown) { return Some(shown); }
    }
    None
}

const WORKER: &str = "\
---
name: worker
description: Test worker
harness: claude
writes: claude_calls.jsonl, src
reads: specs
---
Work on the task.
";

/// CHAT-12
#[tokio::test]
async fn an_agents_conversation_is_titled_from_its_task() {
    let repo = support::git::temp_repo();
    for (file, text) in [("src/main.rs", "fn main() {}\n"), ("specs/api.md", "API-1\n"), (".saambha/agents/worker/AGENT.md", WORKER)] {
        std::fs::create_dir_all(repo.path().join(file).parent().unwrap()).unwrap();
        std::fs::write(repo.path().join(file), text).unwrap();
    }
    support::git::first_commit(repo.path());

    let title = words(3).join(" ");
    let model = Model::start(Answer::Text(title.clone())).await;
    let repos = repo.path().to_string_lossy().into_owned();
    let (app, name) = start(&model, &[("AGENT_REPOS", &repos)]).await;
    let task = words(4).join(" ");
    let body = json!({"agent": "worker", "text": task, "async": true});
    let sent = format!("POST /commands {body} (as `saambha commands run --async --agent worker {task:?}`)");
    let (status, reply) = app.device(HERE).post("/commands", Some(body)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "CHAT-12: sent {sent}; expected 202, got {status} {reply}");

    assert!(eventually(async || !model.requests().is_empty()).await,
        "CHAT-12: sent {sent}; expected the agent's conversation to ask the builtin model for a title; none came");
    let (_, request) = &model.requests()[0];
    assert!(request["model"] == json!(name) && asked(request).contains(&task),
        "CHAT-12, CHAT-13: sent {sent}; expected the title asked of {name} from the task {task:?}; the request was {request}");
    app.click_dot().await;
    assert!(eventually(async || app.on_screen().await.contains(&title)).await,
        "CHAT-12: sent {sent}, the model answering {title:?}; expected the agent's conversation titled {title:?} in the chat; {}", screen(&app).await);
}

/// CHAT-12
#[tokio::test]
async fn a_tasks_conversation_is_titled_with_the_tasks_name_as_words() {
    let other = words(3).join(" ");
    let model = Model::start(Answer::Text(other.clone())).await;
    let (app, _) = start(&model, &[]).await;
    let task = words(3).join("-");
    let named = format!("{}{}", task[..1].to_uppercase(), task[1..].replace('-', " ")); // its name as words
    let body = json!({"text": words(3).join(" "), "speak": "none", "task": task});
    let sent = format!("POST /commands {body}");
    let (status, reply) = app.device(HERE).post("/commands", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "CHAT-12: sent {sent}; expected 200, got {status} {reply}");
    app.click_dot().await;
    app.click("Tasks").await;
    assert!(eventually(async || places(&app, &named).await.1 > 0).await,
        "CHAT-12: sent {sent} (scheduled task {task:?}); expected its conversation titled with its name as words, {named:?}, in the sidebar; {}", screen(&app).await);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let shown = app.on_screen().await;
    assert!(places(&app, &named).await.1 > 0 && !shown.contains(&other),
        "CHAT-12: sent {sent}, the builtin model answering titles {other:?}; expected the task's conversation to keep its name as words, {named:?}, as title; {}", screen(&app).await);
}

/// CHAT-12, SUBTASK-5
#[tokio::test]
async fn a_plain_subtasks_conversation_is_titled_from_its_task() {
    let model = Model::start(Answer::Text(words(3).join(" "))).await;
    let (app, name) = start(&model, &[]).await;
    let first = words(3).join(" ");
    let sent = command(&app, &first, "CHAT-12").await;
    let parent = runs(&app).iter().rev().find(|c| c["input"].as_str().unwrap_or_default().contains(&first))
        .and_then(|c| c["conversation"].as_str().map(String::from)).unwrap_or_default();
    assert!(!parent.is_empty(), "test setup: sent {sent}; expected its run given its conversation as SAAMBHA_CONVERSATION; runs: {:?}", runs(&app));
    let task = words(4).join(" ");
    let out = app.cli(&["commands", "run", "--async", "--parent", &parent, &task], &[("SAAMBHA_CONVERSATION", &parent)], None);
    let ran = format!("`saambha commands run --async --parent {parent} {task:?}` from conversation {parent}");
    assert!(out.status.success(), "SUBTASK-1: ran {ran}; it failed: {}", String::from_utf8_lossy(&out.stderr));
    let asked_for = async || model.requests().iter().any(|(_, r)| r["model"] == json!(name) && asked(r).contains(&task));
    assert!(eventually(asked_for).await,
        "CHAT-12, SUBTASK-5: ran {ran}; expected the subtask's conversation to ask the builtin model {name} for a title from its task; the requests were {:?}",
        model.requests().iter().map(|(_, r)| r.clone()).collect::<Vec<_>>());
}

/// MODEL-1, CHAT-12, CHAT-13
#[tokio::test]
async fn titles_use_designated_model_then_builtin_default_when_cleared() {
    let server = Model::start(Answer::Text(word())).await;
    let names = words(2);
    server.install(&names);
    let app = App::start("claude", &[("OLLAMA_URL", &server.url), ("BUILTIN_MODEL", &names[0])], &[]).await;
    app.click_dot().await;
    app.click("Settings").await;
    let role = "Writes chat titles";
    support::flip(&app, role, "on").await;
    app.click("builtin").await;
    app.click(&names[1]).await;
    assert!(eventually(async || {
        let states = desktop(app.pid(), &["states", &names[1]]).await;
        String::from_utf8_lossy(&states.stdout).lines().any(|s| matches!(s, "pressed" | "checked" | "selected"))
    }).await, "AGENT-4: expected {} selected; got {:?}", names[1], app.on_screen().await);
    support::flip(&app, role, "on").await;
    app.click("claude").await;
    support::check_switch(&app, role, "off").await;
    for (clear, expected) in [(false, &names[1]), (true, &names[0])] {
        if clear {
            app.click("Settings").await;
            app.click("builtin").await;
            app.click(&names[1]).await;
            support::check_switch(&app, role, "on").await;
            support::flip(&app, role, "off").await;
        }
        app.click("Conversations").await;
        app.click("New conversation").await;
        assert!(eventually(async || app.on_screen().await.iter().filter(|s| *s == "New conversation").count() >= 2).await,
            "CHAT-12: expected a fresh conversation before asking {expected} for a title; {}", screen(&app).await);
        let text = word();
        let title = word();
        server.answer(Answer::Text(title.clone()));
        app.type_in_chat(&text).await;
        assert!(eventually(async || server.requests().iter().any(|(path, body)|
            path == "POST /v1/chat/completions" && body["model"] == expected.as_str() && asked(body).contains(&text))).await,
            "CHAT-12, CHAT-13: sent {text} to Claude; expected title from builtin {expected} (default {}, designated {}), got {:?}", names[0], names[1], server.requests());
        assert!(titled(&app, &title).await && eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.contains(&text))).await,
            "CHAT-12: sent {text}; expected title {title} and Claude reply before leaving the conversation; {}", screen(&app).await);
    }
}
