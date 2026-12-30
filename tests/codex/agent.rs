use super::*;

/// AGENT-9, AGENT-1, AGENT-3: agents on codex, with and without a model, run in their own CODEX_HOME with
/// their prompt in it (not in the repo), the user's credentials, live steps, and hand back their branch.
#[tokio::test]
async fn an_agent_on_codex_runs_in_its_own_codex_home_and_hands_back_its_branch() {
    let (named, unnamed, model, default) = (word(), format!("{}x", word()), format!("gpt-{}", word()), format!("gpt-{}-d", word()));
    let prompts = [(named.clone(), format!("Agent prompt {} {}.", word(), word())), (unnamed.clone(), format!("Agent prompt {} {}.", word(), word()))];
    let repo = support::git::temp_repo();
    let dir = repo.path();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    for (name, body) in &prompts {
        let model_line = if *name == named { format!("model: {model}\n") } else { String::new() };
        let md = format!("---\nname: {name}\ndescription: {} {}\nharness: codex\n{model_line}credentials: codex\nwrites: codex_calls.jsonl, src\nreads: src\n---\n{body}\n", word(), word());
        std::fs::create_dir_all(dir.join(".saambha/agents").join(name)).unwrap();
        std::fs::write(dir.join(".saambha/agents").join(name).join("AGENT.md"), md).unwrap();
    }
    support::git::first_commit(dir);
    let repos = dir.to_string_lossy().into_owned();
    let main_home = tempfile::tempdir().unwrap();
    let app = App::start("claude", &[("CODEX_BIN", &fake_codex()), ("CODEX_HOME", main_home.path().to_str().unwrap()), ("CODEX_MODEL", &default), ("AGENT_REPOS", &repos)], &[]).await;
    let credential = format!("{{\"token\": \"{}\"}}", word());
    std::fs::create_dir_all(app.work.path().join(".codex")).unwrap();
    std::fs::write(app.work.path().join(".codex/auth.json"), &credential).unwrap();

    let mut tasks = Vec::new();
    for (name, body) in &prompts {
        let wanted = if *name == named { &model } else { &default };
        let marker = word();
        let text = format!("task {} run:{marker}", word());
        let request = json!({"agent": name, "text": text, "async": true, "parent": format!("p-{}", word())});
        let sent = format!("POST /commands {request} (agent {name}: harness codex, {}, credentials codex; SAAMBHA_CODEX_MODEL={default})",
            if *name == named { format!("model {model}") } else { "no model".into() });
        let (status, reply) = app.device(HERE).post("/commands", Some(request)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "AGENT-9: sent {sent}; expected 202, got {status} {reply}");
        let conversation = reply["conversation"].as_str().unwrap_or_else(|| panic!("AGENT-9: sent {sent}; expected a conversation id, got {reply}")).to_string();
        let branch = format!("agents/{name}/{}", &conversation[..8.min(conversation.len())]);
        let log = async || {
            let out = support::git::git(dir, &["show", &format!("{branch}:codex_calls.jsonl")]);
            out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        };
        assert!(eventually(async || log().await.is_some_and(|l| l.contains(&marker))).await,
            "AGENT-9, AGENT-3: sent {sent}; expected codex's run handed back on {branch} (codex_calls.jsonl, which it writes); log: {}", app.file("saambha.log"));
        let call: Value = serde_json::from_str(log().await.unwrap().lines().find(|l| l.contains(&marker)).unwrap()).unwrap();
        let ran = args(&call);
        assert_eq!(wrong_run(&call, wanted, None, &text), None, "AGENT-9: sent {sent}; expected codex run with model {wanted}, given the task; args: {ran:?}");
        let codex_home = call["codex_home"].as_str().unwrap_or("");
        assert!(!codex_home.is_empty() && Path::new(codex_home) != main_home.path() && !codex_home.starts_with(call["cwd"].as_str().unwrap_or("-")),
            "AGENT-9: sent {sent}; expected a CODEX_HOME of the agent's own (not main Saambha's {}, nor in the repo's tree {}); got {codex_home:?}", main_home.path().display(), call["cwd"]);
        let files = call["files"].as_str().unwrap_or("");
        assert!(files.contains(body.as_str()), "AGENT-9: sent {sent}; expected its CODEX_HOME to hold the agent's prompt ({body:?}); its files hold: {files:?}");
        assert!(files.contains(&credential), "AGENT-9: sent {sent} (credentials: codex), ~/.codex/auth.json {credential:?}; expected its CODEX_HOME to carry that login; its files hold: {files:?}");
        let changed = git(dir, &["diff", "--name-only", "master", &branch]);
        assert!(changed.lines().all(|f| f == "codex_calls.jsonl" || f.starts_with("src/")),
            "AGENT-9, AGENT-2: sent {sent}; expected {branch} to hold only the agent's changes (no AGENTS.md in the repo); it changes {changed:?}");
        let status = git(dir, &["status", "--porcelain"]);
        assert!(status.trim().is_empty() && !dir.join("AGENTS.md").exists(),
            "AGENT-9: sent {sent}; expected the repo's working tree left as it was (the prompt not written into it); git status: {status:?}");

        tasks.push((conversation, format!("echo {marker}"), sent));
    }

    // Each task's conversation, opened, shows the step it ran with its reply (AGENT-1).
    let mut app = app;
    for (conversation, command, sent) in tasks {
        app = app.restart(&[("CODEX_BIN", &fake_codex()), ("CODEX_HOME", main_home.path().to_str().unwrap()), ("CODEX_MODEL", &default),
            ("AGENT_REPOS", &repos), ("OPEN_CONVERSATION", &conversation)]).await;
        show_chat(&app).await;
        unfold_steps(&app).await;
        assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&command))).await,
            "AGENT-9, AGENT-1: sent {sent}; codex ran the command_execution `{command}` and replied; opened its task conversation {conversation}; expected the step shown with its reply; on screen: {:?}", app.on_screen().await);
    }
}

// ---- Compaction (CHAT-4, CHAT-15, CHAT-18), its readings (CHAT-3) and activity (CHAT-5). The fake records what
// each compaction did (support/codex: codex_compactions.jsonl), so these check what it was asked to compact and
// where, not how the app talks to it.
