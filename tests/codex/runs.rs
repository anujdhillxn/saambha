use super::*;
use super::contract::check_contract;

/// CHAT-18, CHAT-29: with SAAMBHA_CODEX_BIN installed, codex is offered in the chat with the models
/// Codex itself reports and its four efforts, and runs with the picks; and under Defaults for new conversations.
#[tokio::test]
async fn codex_is_offered_with_its_models_and_efforts_and_runs_with_the_picks() {
    let (first, second) = ("gpt-6.3-astra".to_string(), "gpt-5.6-luna".to_string());
    let effort = EFFORTS[random(3) as usize % 4];
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let app = App::start("claude", &[("CODEX_BIN", &fake_codex()), ("CODEX_HOME", home.to_str().unwrap()), ("CODEX_MODEL", &first)], &[]).await;
    let given = format!("SAAMBHA_CODEX_BIN installed, SAAMBHA_CODEX_MODEL={first}");
    app.click_dot().await;
    app.click("New conversation").await;

    open_picker(&app, "claude · ", "codex").await;
    // The picker can expose transient slider values while updating its accessible text.
    let expected = ["gpt-6.3-astra", "gpt-6-luna", "gpt-5.6-luna"];
    assert!(eventually(async || app.on_screen().await.iter().any(|s|
        s.starts_with("codex · ") && s.contains(" Effort") && offered(s).0 == expected
    )).await, "CHAT-18, CHAT-29: {given}; picked codex in the chat's picker; expected models {expected:?} from codex app-server; saw {:?}", app.on_screen().await);
    app.click(&second).await;
    let efforts_offered = efforts(&app).await;
    assert_eq!(efforts_offered, EFFORTS, "CHAT-18: {given}; picked codex in the chat's picker and moved its Effort slider through each step; expected efforts {EFFORTS:?} (as the picker's description names them); got {efforts_offered:?}");
    set_effort(&app, effort).await;
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    let when = format!("{given}; picked codex · {second}, effort {effort}, and typed {typed:?}");
    assert!(eventually(async || !runs(home).is_empty()).await,
        "CHAT-18: {when}; codex never ran (in CODEX_HOME {}); log: {}", home.display(), app.file("saambha.log"));
    let call = &runs(home)[0];
    let ran = &call["request"];
    assert_eq!(wrong_run(call, &second, Some(effort), &typed), None, "CHAT-18: {when}; expected SAAMBHA_CODEX_BIN run with model {second} and effort {effort}, given the message; RPC: {ran:?}");
    assert!(call["request"]["thread"]["threadId"].is_null(), "CHAT-18: {when}, the conversation's first message; expected a new session, not one carried on; RPC: {ran:?}");
    assert!(replied(&app, &typed).await, "CHAT-18: {when}; expected the final agent_message as the reply (\"You said: …{typed}\"); on screen: {:?}", app.on_screen().await);

    let harnesses = default_harnesses(&app).await;
    assert!(harnesses.iter().any(|s| s == "codex"), "CHAT-18, AGENT-4: {given}; opened Defaults; expected codex offered; on screen: {harnesses:?}");
}

/// CHAT-18: with no Codex CLI installed, codex isn't offered in the chat, unless SAAMBHA_HARNESS is codex, but is
/// under Defaults; its default models.
#[tokio::test]
async fn codex_is_offered_in_the_chat_only_when_installed_or_configured_with_its_default_models() {
    let app = App::start("claude", &[], &[]).await;
    app.click_dot().await;
    app.click("New conversation").await;
    assert!(eventually(async || desktop(app.pid(), &["click-prefix", "claude · "]).await.status.success()).await,
        "CHAT-11: expected the chat's picker button; on screen: {:?}", app.on_screen().await);
    eventually(async || app.on_screen().await.iter().any(|s| s == "agy")).await;
    let shown = app.on_screen().await;
    assert!(!shown.iter().any(|s| s == "codex"), "CHAT-18: SAAMBHA_CODEX_BIN not installed, SAAMBHA_HARNESS=claude; opened the chat's picker; expected no codex; on screen: {shown:?}");
    let app = app.restart(&[]).await;
    show_chat(&app).await;
    let harnesses = default_harnesses(&app).await;
    assert!(harnesses.iter().any(|s| s == "codex"), "CHAT-18: SAAMBHA_CODEX_BIN not installed; opened Defaults; expected codex offered there all the same (dimmed); on screen: {harnesses:?}");
    drop(app);

    // Configured as SAAMBHA_HARNESS: offered, with the default models.
    let app = App::start("codex", &[], &[]).await;
    app.click_dot().await;
    app.click("New conversation").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "codex · gpt-6-luna")).await,
        "CHAT-18: SAAMBHA_HARNESS=codex (not installed), no SAAMBHA_CODEX_MODEL; expected New conversation's pick \"codex · gpt-6-luna\"; on screen: {:?}", app.on_screen().await);
    let text = open_picker(&app, "codex · ", "codex").await;
    let (models, _) = offered(&text);
    assert_eq!(models, ["gpt-6-luna"], "CHAT-18, CHAT-29: SAAMBHA_HARNESS=codex (not installed); expected only the current pick and no static fallback models; it offers: {text:?}");
}

/// CHAT-18, COMP-7, COMP-13, COMP-16: the default CODEX_HOME carries Saambha's prompt, skills and login; a follow-up continues the same
/// session, and when resuming fails, a new one.
#[tokio::test]
async fn codex_runs_in_its_own_home_and_resumes_its_thread() {
    let (prompt, skill, credential) = (format!("Prompt {} {}.", word(), word()), word(), format!("{{\"token\": \"{}\"}}", word()));
    let skill_text = format!("---\nname: {skill}\n---\nSkill {}.\n", word());
    let app = App::start("codex", &[("CODEX_BIN", &fake_codex())], &[]).await;
    let app = app.restart_with(&[("CODEX_BIN", &fake_codex())], |home| {
        std::fs::write(home.join("agent/system-prompt.md"), &prompt).unwrap();
        std::fs::create_dir_all(home.join("skills").join(&skill)).unwrap();
        std::fs::write(home.join("skills").join(&skill).join("SKILL.md"), &skill_text).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/auth.json"), &credential).unwrap();
    }).await;
    let expected_home = app.work.path().join(".local/share/saambha/codex");
    let codex_home = expected_home.as_path();
    let given = format!("SAAMBHA_HARNESS=codex, no SAAMBHA_CODEX_HOME, SAAMBHA_WORKSPACE's system-prompt.md {prompt:?}, skill {skill} in SAAMBHA_SKILLS_DIR, ~/.codex/auth.json {credential:?}");
    app.click_dot().await;
    app.click("New conversation").await;

    let first = format!("{} {}", word(), word());
    app.type_in_chat(&first).await;
    assert!(eventually(async || !runs(codex_home).is_empty()).await,
        "CHAT-18: {given}; typed {first:?}; expected codex to run in CODEX_HOME {}; log: {}", expected_home.display(), app.file("saambha.log"));
    let call = runs(codex_home)[0].clone();
    let when = format!("{given}; typed {first:?}");
    check_contract(&call, &prompt, &when);
    assert_eq!(call["codex_home"].as_str().map(Path::new), Some(expected_home.as_path()), "CHAT-18: {when}; expected CODEX_HOME {}; got {}", expected_home.display(), call["codex_home"]);
    assert_eq!(wrong_run(&call, "gpt-6-luna", None, &first), None, "CHAT-18: {when}; expected SAAMBHA_CODEX_BIN run with the default model gpt-6-luna, given the message; args: {:?}", args(&call));
    let files = call["files"].as_str().unwrap_or("");
    for (what, text) in [("Saambha's prompt", prompt.as_str()), ("the skill", skill_text.trim()), ("the login (~/.codex/auth.json)", credential.as_str())] {
        assert!(files.contains(text), "CHAT-18: {when}; expected CODEX_HOME to carry {what}, {text:?}; its files hold: {files:?}");
    }
    assert!(replied(&app, &first).await, "CHAT-18: {when}; expected the agent_message as the reply; on screen: {:?}", app.on_screen().await);
    let thread = runs(codex_home).len();
    let session = threads(codex_home).last().cloned().unwrap_or_else(|| panic!("CHAT-18: {when}; the fake codex started no session"));

    let second = format!("{} {}", word(), word());
    app.type_in_chat(&second).await;
    assert!(eventually(async || runs(codex_home).len() > thread).await, "CHAT-18: {when}, then {second:?}; codex didn't run again");
    let call = runs(codex_home)[thread].clone();
    check_contract(&call, &prompt, &format!("{when}, then {second:?}"));
    let ran = &call["request"];
    assert!(call["request"]["thread"]["threadId"] == session && call["thread"] == session, "CHAT-18: {when}, codex replied in session {session}, then typed {second:?}; expected the follow-up to continue session {session}; RPC: {ran:?}");
    assert_eq!(wrong_run(&call, "gpt-6-luna", None, &second), None, "CHAT-18: the follow-up {second:?}; RPC: {ran:?}");
    assert!(replied(&app, &second).await, "CHAT-18: the follow-up {second:?}; expected its reply; on screen: {:?}", app.on_screen().await);

    // Resume fails: a fresh session.
    std::fs::write(codex_home.join("codex_mode"), "fail-resume").unwrap();
    let before = runs(codex_home).len();
    let third = format!("{} {}", word(), word());
    app.type_in_chat(&third).await;
    let fresh = async || runs(codex_home)[before..].iter().any(|c| c["request"]["thread"]["threadId"].is_null() && c["thread"] != session);
    assert!(eventually(fresh).await, "CHAT-18: typed {third:?} with resuming session {session} failing; expected a retry in a new session (not naming {session}); runs: {:?}", &runs(codex_home)[before..]);
    assert!(replied(&app, &third).await, "CHAT-18: typed {third:?}, resume failed and it retried fresh; expected its reply; on screen: {:?}", app.on_screen().await);
}

/// CHAT-18, CHAT-5: a command execution shows as a live tool step while it runs, and stays with the reply.
#[tokio::test]
async fn codex_command_executions_show_as_live_steps() {
    let home = tempfile::tempdir().unwrap();
    let app = App::start("codex", &[("CODEX_BIN", &fake_codex()), ("CODEX_HOME", home.path().to_str().unwrap())], &[]).await;
    std::fs::write(home.path().join("codex_mode"), "hold").unwrap();
    app.click_dot().await;
    let marker = word();
    let typed = format!("{} run:{marker}", word());
    let command = format!("echo {marker}");
    app.type_in_chat(&typed).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&command))).await,
        "CHAT-18, CHAT-5: typed {typed:?}; codex started the command_execution `{command}` and holds it; expected a live tool step showing it; on screen: {:?}", app.on_screen().await);
    std::fs::write(home.path().join("go"), "").unwrap();
    assert!(replied(&app, &marker).await, "CHAT-18: the command finished; expected the agent_message reply; on screen: {:?}", app.on_screen().await);
    unfold_steps(&app).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&command))).await,
        "CHAT-5, AGENT-1: codex ran `{command}` and replied; expected the step to stay with its reply; on screen: {:?}", app.on_screen().await);
}

/// CHAT-3, CHAT-18: models with no advertised window show the context bar at 272K, with each turn's usage,
/// kept across restarts for each conversation.
#[tokio::test]
async fn codex_context_bar_shows_272k_for_models_with_no_advertised_window_across_restarts() {
    let (first_model, second_model) = ("gpt-6.3-astra".to_string(), "gpt-5.6-luna".to_string());
    let home = tempfile::tempdir().unwrap();
    let settings = [("CODEX_BIN", fake_codex()), ("CODEX_HOME", home.path().to_string_lossy().into_owned()),
        ("CODEX_MODEL", first_model.clone())];
    let settings: Vec<(&str, &str)> = settings.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let app = App::start("codex", &settings, &[]).await;
    app.click_dot().await;

    let first_usage = usage(6);
    std::fs::write(home.path().join("codex_usage"), format!("{} {} {}", first_usage.0, first_usage.1, first_usage.2)).unwrap();
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    let first_when = format!("ran {typed:?} on codex · {first_model} (no context window advertised), turn usage {first_usage:?} (input, cached, output)");
    assert!(bar_shows(&app, first_usage, FALLBACK).await, "CHAT-3: {first_when}; expected the context bar to show its used tokens of 272K (272000 tokens); got {:?}", context_bar(&app).await);
    let app = app.restart(&settings).await;
    show_chat(&app).await;
    assert!(bar_shows(&app, first_usage, FALLBACK).await, "CHAT-3: {first_when}, then restarted; expected the context bar kept; got {:?}", context_bar(&app).await);
    let first_session = preferences(&app)["conversations"].as_object().and_then(|c| c.keys().next().cloned());

    // Another conversation, on the other model: its own usage, also of 272K.
    app.click("New conversation").await;
    let _ = open_picker(&app, "codex · ", "codex").await;
    app.click(&second_model).await;
    let picked = format!("codex · {second_model}");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with(&picked))).await,
        "CHAT-11: picked {second_model} in a new conversation's picker; expected the picker to show {picked:?}; on screen: {:?}", app.on_screen().await);
    let second_usage = usage(7);
    std::fs::write(home.path().join("codex_usage"), format!("{} {} {}", second_usage.0, second_usage.1, second_usage.2)).unwrap();
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    let when = format!("ran {typed:?} in a new conversation on codex · {second_model} (no context window advertised), usage {second_usage:?}");
    assert!(bar_shows(&app, second_usage, FALLBACK).await, "CHAT-3: {when}; expected the context bar's window 272K (272000 tokens); got {:?}", context_bar(&app).await);
    let session = preferences(&app)["conversations"].as_object().and_then(|c| c.iter().find(|(_, p)| p["model"] == second_model.as_str()).map(|(s, _)| s.clone()))
        .unwrap_or_else(|| panic!("CHAT-11: picked codex · {second_model} for a conversation; expected it in preferences.json; it is {}", preferences(&app)));
    let mut reopened = settings.clone();
    reopened.push(("OPEN_CONVERSATION", &session));
    let app = app.restart(&reopened).await;
    show_chat(&app).await;
    assert!(bar_shows(&app, second_usage, FALLBACK).await, "CHAT-3: {when}, then restarted on it; expected the context bar kept at its usage of 272K; got {:?}", context_bar(&app).await);

    // The first conversation, reopened after both restarts, still shows its own.
    if let Some(first_session) = first_session.filter(|s| *s != session) {
        let mut reopened = settings.clone();
        reopened.push(("OPEN_CONVERSATION", &first_session));
        let app = app.restart(&reopened).await;
        show_chat(&app).await;
        assert!(bar_shows(&app, first_usage, FALLBACK).await, "CHAT-3: {first_when}; then another conversation ran and it restarted twice, reopening the first; expected its own context bar kept; got {:?}", context_bar(&app).await);
    }
}
