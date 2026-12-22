use std::sync::Mutex;
use std::time::Duration;

use super::*;
use crate::agent::tests::{Fakes, fake, harness};

fn codex_with(fakes: &Fakes, base: Harness) -> Codex {
    let auth = fakes.dir.path().join("user-codex/auth.json");
    std::fs::create_dir_all(auth.parent().unwrap()).unwrap();
    std::fs::write(&auth, "{}").unwrap();
    Codex {
        base,
        binary: fake("codex"),
        home: fakes.dir.path().join("codex-home"),
        user_home: fakes.dir.path().join("user-codex"),
        auth: Some(auth),
        structured_reply: true,
    }
}

fn codex(fakes: &Fakes) -> Codex {
    codex_with(fakes, harness(fakes, "codex", "gpt-test", "off"))
}

async fn ask(codex: &Codex, conversation: &str, text: &str) -> (Answer, Vec<Event>) {
    let events = Mutex::new(Vec::new());
    let reply = codex.ask(conversation, text, &|e| events.lock().unwrap().push(e)).await;
    (reply, events.into_inner().unwrap())
}

// CHAT-18, CHAT-5
#[tokio::test]
async fn returns_the_final_answer_and_streams_commands_commentary_and_usage() {
    let fakes = Fakes::default();

    let (reply, events) = ask(&codex(&fakes), "c1", "play music").await;

    assert_eq!(reply, Answer::Agent(r#"{"say":"You said: play music"}"#.into()));
    assert_eq!(&events[..2], [Event::ToolUse("bash: ls skills".into()), Event::Text("Looking at the skills.".into())]);
    let [_, _, Event::Usage(got)] = &events[..] else { panic!("expected one step, commentary and usage: {events:?}") };
    assert_eq!(Usage { seconds: 0.0, ..got.clone() },
        Usage { turns: 1, input_tokens: 10, output_tokens: 20, cache_read_tokens: 3000, cache_write_tokens: 5, ..Usage::default() });
}

// CHAT-18
#[tokio::test]
async fn runs_exec_with_the_model_effort_and_none_of_the_users_config_the_prompt_on_stdin() {
    let fakes = Fakes::default();
    let text = "x".repeat(330_000); // past the longest argument a program can be given

    let (reply, _) = ask(&codex(&fakes), "c1", &text).await;

    assert_eq!(reply, Answer::Agent(json!({"say": format!("You said: {text}")}).to_string()));
    let [call] = fakes.calls("codex").try_into().unwrap();
    assert_eq!(call.args, ["exec", "--json", "--skip-git-repo-check", "--ignore-user-config", "--dangerously-bypass-approvals-and-sandbox",
                           "-c", &format!("model_instructions_file={}/system-prompt.md", call.codex_home),
                           "-m", "gpt-test", "-c", "model_reasoning_effort=low", "-c", "project_doc_max_bytes=0",
                           "--output-schema", &format!("{}/reply.json", call.codex_home), "-"]); // its least, for "off"
    assert_eq!((call.cwd, call.conversation.as_str()), (fakes.workspace.clone(), "c1"));
    assert_eq!(PathBuf::from(&call.codex_home), fakes.dir.path().join("codex-home"));
}

// CHAT-18
#[tokio::test]
async fn its_home_has_the_prompt_skills_and_the_users_login() {
    let fakes = Fakes::default();
    let codex = codex(&fakes);
    std::fs::create_dir_all(codex.home.join("skills/gone")).unwrap();
    std::fs::write(codex.home.join("AGENTS.md"), codex.base.system_prompt()).unwrap();

    ask(&codex, "c1", "hi").await;

    assert_eq!(std::fs::read_to_string(codex.home.join("system-prompt.md")).unwrap(), format!("Be Saambha in /workspace.{SCHEMA_INSTRUCTIONS}"));
    assert!(!codex.home.join("AGENTS.md").exists());
    assert_eq!(std::fs::read(codex.home.join("skills/spotify/SKILL.md")).unwrap(), std::fs::read(fakes.workspace.join("skills/spotify/SKILL.md")).unwrap());
    assert!(!codex.home.join("skills/gone").exists());
    assert_eq!(std::fs::read_link(codex.home.join("auth.json")).ok(), codex.auth.clone());
    ask(&codex, "c1", "again").await; // the link is kept
}

#[test]
fn preserves_home_instructions_and_symlinks() {
    let fakes = Fakes::default();
    let codex = codex(&fakes);
    std::fs::create_dir_all(&codex.home).unwrap();
    let agents = codex.home.join("AGENTS.md");
    std::fs::write(&agents, "Custom instructions").unwrap();
    codex.prepare().unwrap();
    assert_eq!(std::fs::read_to_string(&agents).unwrap(), "Custom instructions");

    std::fs::remove_file(&agents).unwrap();
    let target = codex.home.join("mine.md");
    std::fs::write(&target, codex.base.system_prompt()).unwrap();
    std::os::unix::fs::symlink(&target, &agents).unwrap();
    codex.prepare().unwrap();
    assert_eq!(std::fs::read_link(agents).unwrap(), target);
}

#[tokio::test]
async fn named_agents_without_a_login_or_skills_reply_in_plain_text() {
    let fakes = Fakes::default();
    let mut codex = Codex { auth: None, structured_reply: false, ..codex(&fakes) };
    codex.base.skills_dir = None;

    ask(&codex, "c1", "hi").await;

    assert!(!fakes.calls("codex")[0].args.iter().any(|arg| arg == "--output-schema"));
    assert!(!codex.home.join("skills").exists() && !codex.home.join("auth.json").exists());
}

// CHAT-18
#[tokio::test]
async fn a_follow_up_resumes_the_conversations_thread_and_another_starts_its_own() {
    let fakes = Fakes::default();
    let codex = codex(&fakes);
    assert!(!codex.knows("c1"));

    ask(&codex, "c1", "first").await;
    ask(&codex, "c1", "second").await;
    ask(&codex, "c2", "third").await;

    let calls = fakes.calls("codex");
    for call in &calls {
        assert!(call.args.contains(&codex.instructions()));
        assert_eq!(std::fs::read_to_string(call.after("--output-schema")).unwrap(), schema::schema());
    }
    assert_eq!(&calls[1].args[..2], ["exec", "resume"]);
    assert_eq!(&calls[1].args[calls[1].args.len() - 2..], ["thread-1", "-"]);
    assert!(!calls[2].args.contains(&"resume".to_string()));
    assert_eq!((codex.base.sessions.get("c1").as_deref(), codex.base.sessions.get("c2").as_deref()), (Some("thread-1"), Some("thread-3")));
}

// CHAT-18
#[tokio::test]
async fn a_thread_that_cant_be_resumed_starts_anew() {
    let fakes = Fakes::default();
    let codex = codex(&fakes);
    codex.base.sessions.set("c1", "thread-gone");
    fakes.set_mode("codex", "fail-resume");

    assert_eq!(ask(&codex, "c1", "hello").await.0, Answer::Agent(r#"{"say":"You said: hello"}"#.into()));
    assert_eq!(codex.base.sessions.get("c1").as_deref(), Some("thread-2"));
}

#[tokio::test]
async fn a_failure_says_why() {
    let fakes = Fakes::default();
    fakes.set_mode("codex", "fail");

    assert_eq!(ask(&codex(&fakes), "c1", "hello").await.0, Answer::Error("Not logged in: run codex login".into()));
}

#[tokio::test]
async fn a_hung_codex_is_killed_after_the_timeout() {
    let fakes = Fakes::default();
    let mut base = harness(&fakes, "codex", "m", "off");
    base.timeout = Duration::from_secs(1);
    let codex = codex_with(&fakes, base);
    fakes.set_mode("codex", "hang");

    let reply = tokio::time::timeout(Duration::from_secs(5), ask(&codex, "c1", "hello")).await.unwrap().0;

    assert_eq!(reply, Answer::Error(TIMEOUT_REPLY.into()));
}

fn token_count(used: Option<u64>) -> String {
    let info = used.map(|used| json!({"total_token_usage": {"input_tokens": 99_999}, "last_token_usage": {"input_tokens": used},
                                      "model_context_window": 2000}));
    format!("{}\n", json!({"type": "event_msg", "payload": {"type": "token_count", "info": info}}))
}

/// [codex] with c1 resumed in thread-1, whose rollout so far is [earlier].
fn with_rollout(codex: &Codex, earlier: &str) {
    let day = codex.home.join("sessions/2026/12/14");
    std::fs::create_dir_all(&day).unwrap();
    std::fs::write(day.join("rollout-2026-12-14T17-11-55-thread-1.jsonl"), earlier).unwrap();
    std::fs::write(day.join("rollout-other-thread-2.jsonl"), token_count(Some(30))).unwrap();
    codex.base.sessions.set("c1", "thread-1");
}

// CHAT-3
#[tokio::test]
async fn context_is_the_turns_last_request_even_when_its_combined_input_exceeds_the_window() {
    let fakes = Fakes::default();
    let agent = codex(&fakes);
    with_rollout(&agent, &token_count(Some(400)));
    std::fs::write(fakes.workspace.join("codex_turn_rollout"), [Some(1800), Some(700), None].map(token_count).concat()).unwrap();

    let (_, events) = ask(&agent, "c1", "hi").await;

    assert!(matches!(events.last(), Some(Event::Usage(Usage { input_tokens: 10, .. }))));
    assert_eq!(codex(&fakes).context("c1"), Some(Context { used: 700, window: 2000 }));
}

// CHAT-3
#[tokio::test]
async fn a_turn_with_no_request_size_shows_its_combined_input_never_an_earlier_turns_size() {
    for (turn, what) in [("", "nothing"), (&token_count(None) as &str, "no info"), (&token_count(Some(0)), "zero input")] {
        let fakes = Fakes::default();
        let agent = codex(&fakes);
        let cache = json!({"models": [{"slug": "gpt-test", "context_window": 2000}]}).to_string();
        std::fs::write(agent.user_home.join("models_cache.json"), cache).unwrap();
        with_rollout(&agent, &token_count(Some(700)));
        std::fs::write(fakes.workspace.join("codex_turn_rollout"), turn).unwrap();

        ask(&agent, "c1", "hi").await;

        assert_eq!(agent.context("c1"), Some(Context { used: 3010, window: 2000 }), "the turn's rollout has {what}");
    }
}

// CHAT-3
#[tokio::test]
async fn the_context_is_the_last_turns_input_of_the_window_models_cache_lists_kept_across_restarts() {
    let fakes = Fakes::default();
    let codex = codex(&fakes);
    assert_eq!(codex.context("c1"), None);

    ask(&codex, "c1", "hi").await;
    assert_eq!(codex.context("c1"), Some(Context { used: 3010, window: DEFAULT_WINDOW }));

    let cache = json!({"models": [{"slug": "other", "context_window": 1}, {"slug": "gpt-test", "context_window": 400_000}]}).to_string();
    std::fs::write(codex.user_home.join("models_cache.json"), &cache).unwrap();
    std::fs::write(fakes.workspace.join("codex_usage"), r#"{"input_tokens":6020,"cached_input_tokens":6000}"#).unwrap();
    ask(&codex, "c1", "again").await;
    assert_eq!(super::tests::codex(&fakes).context("c1"), Some(Context { used: 3010, window: 400_000 }));

    std::fs::write(codex.home.join("models_cache.json"), cache.replace("400000", "300000")).unwrap(); // its own home's first
    assert_eq!(codex.context_window("gpt-test"), 300_000);
}

fn rpc(fakes: &Fakes) -> Vec<Value> {
    let log = std::fs::read_to_string(fakes.workspace.join("codex_rpc.jsonl")).unwrap_or_default();
    log.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

/// [codex] after a turn in c1 (thread-1, 3010 tokens of the default window), compacted with the fake in [mode].
async fn compacted(fakes: &Fakes, mode: &str) -> (Codex, Result<(), String>) {
    let codex = codex(fakes);
    ask(&codex, "c1", "hi").await;
    fakes.set_mode("codex", mode);
    let compacted = codex.compact("c1").await;
    (codex, compacted)
}

// CHAT-4, CHAT-18
#[tokio::test]
async fn compacting_resumes_the_same_thread_in_the_app_server() {
    let fakes = Fakes::default();
    assert!(codex(&fakes).compact("c1").await.is_err(), "nothing to compact yet");

    let (codex, compacted) = compacted(&fakes, "").await;

    compacted.unwrap();
    let call = fakes.calls("codex").pop().unwrap();
    assert_eq!(call.args, ["app-server", "-c", &codex.instructions(), "-c", "project_doc_max_bytes=0"]);
    assert_eq!((call.cwd, call.conversation.as_str()), (fakes.workspace.clone(), "c1"));
    assert_eq!(PathBuf::from(&call.codex_home), codex.home);
    let rpc = rpc(&fakes);
    let methods: Vec<_> = rpc.iter().map(|m| m["method"].as_str().unwrap()).collect();
    assert_eq!(methods, ["initialize", "initialized", "thread/resume", "thread/compact/start"]);
    assert_eq!((&rpc[2]["params"]["threadId"], &rpc[2]["params"]["model"]), (&json!("thread-1"), &json!("gpt-test")));
    assert_eq!(rpc[3]["params"], json!({"threadId": "thread-1"}));
    assert_eq!(codex.base.sessions.get("c1").as_deref(), Some("thread-1"));
}

// CHAT-4, CHAT-18
#[tokio::test]
async fn a_compacted_thread_is_sized_by_its_compacting_turn_alone_kept_across_restarts() {
    // The fake replays an earlier turn's 1800 and another thread's 5 first, and reports 99999 in all.
    for (mode, size, why) in [("", 1200, "no input: the turn's own total"), ("compact-input", 900, "its input"),
                              ("compact-no-usage", 3010, "no fresh size: the last known")] {
        let fakes = Fakes::default();
        let (_, compacted) = compacted(&fakes, mode).await;

        compacted.unwrap();
        let window = if mode == "compact-no-usage" { DEFAULT_WINDOW } else { 2000 };
        assert_eq!(codex(&fakes).context("c1"), Some(Context { used: size, window }), "{why}");
    }
}

#[test]
fn a_requests_size_is_its_input_else_its_own_total_never_none() {
    assert_eq!(last_request_size(&json!({"inputTokens": 900, "totalTokens": 1500})), Some(900));
    assert_eq!(last_request_size(&json!({"inputTokens": 0, "totalTokens": 14544})), Some(14544));
    assert_eq!(last_request_size(&json!({"totalTokens": 14544})), Some(14544));
    assert_eq!(last_request_size(&json!({"inputTokens": 0, "totalTokens": 0})), None);
}

// CHAT-4
#[tokio::test]
async fn a_failed_compaction_fails_and_leaves_the_thread_and_context_alone() {
    for mode in ["compact-fail", "fail-resume"] {
        let fakes = Fakes::default();
        let (codex, compacted) = compacted(&fakes, mode).await;

        assert!(compacted.is_err(), "{mode}");
        assert_eq!(codex.base.sessions.get("c1").as_deref(), Some("thread-1"), "{mode}");
        assert_eq!(codex.context("c1"), Some(Context { used: 3010, window: DEFAULT_WINDOW }), "{mode}");
    }
}

// CHAT-4
#[tokio::test]
async fn a_hung_compaction_times_out() {
    let fakes = Fakes::default();
    let mut base = harness(&fakes, "codex", "gpt-test", "off");
    base.timeout = Duration::from_secs(1);
    let codex = codex_with(&fakes, base);
    ask(&codex, "c1", "hi").await;
    fakes.set_mode("codex", "hang");

    let compacted = tokio::time::timeout(Duration::from_secs(5), codex.compact("c1")).await.unwrap();

    assert!(compacted.is_err());
    assert_eq!(codex.context("c1"), Some(Context { used: 3010, window: DEFAULT_WINDOW }));
}

// CHAT-14, CHAT-27
#[tokio::test]
async fn a_fork_resumes_a_separate_thread_with_its_own_copy_of_the_usage_baseline() {
    let fakes = Fakes::default();
    let agent = codex(&fakes);
    ask(&agent, "c1", "first").await;
    agent.branch("c1", "c2").await.unwrap();

    let messages = rpc(&fakes);
    assert_eq!(messages[2]["method"], "thread/fork");
    assert_eq!(messages[2]["params"]["threadId"], "thread-1");
    assert_eq!(agent.context("c2"), agent.context("c1"));
    let restarted = codex(&fakes);
    std::fs::write(fakes.workspace.join("codex_usage"), r#"{"input_tokens":3060,"cached_input_tokens":3040,"output_tokens":27,"cache_write_input_tokens":9}"#).unwrap();
    for (conversation, expected) in [("c2", "thread-1-fork"), ("c1", "thread-1")] {
        let (_, events) = ask(&restarted, conversation, "next").await;

        let call = fakes.calls("codex").pop().unwrap();
        assert_eq!(&call.args[call.args.len() - 2..], [expected, "-"]);
        let Some(Event::Usage(used)) = events.last() else { panic!("{events:?}") };
        assert_eq!(Usage { seconds: 0.0, ..used.clone() },
            Usage { turns: 1, input_tokens: 10, output_tokens: 7, cache_read_tokens: 40, cache_write_tokens: 4, ..Usage::default() });
        assert_eq!(restarted.context(conversation).unwrap().used, 50);
    }
}

// CHAT-27
#[tokio::test]
async fn a_resume_without_saved_usage_uses_the_rollout_before_the_turn() {
    let fakes = Fakes::default();
    let agent = codex(&fakes);
    with_rollout(&agent, &token_count(Some(500)).replace("99999", "5"));
    std::fs::write(fakes.workspace.join("codex_turn_rollout"), token_count(Some(400))).unwrap();

    let (_, events) = ask(&agent, "c1", "hi").await;

    assert!(matches!(events.last(), Some(Event::Usage(Usage { input_tokens: 5, cache_read_tokens: 3000, .. }))));
}

// CHAT-27
#[tokio::test]
async fn the_next_turn_excludes_work_done_by_compaction() {
    let fakes = Fakes::default();
    let (agent, result) = compacted(&fakes, "").await;
    result.unwrap();
    std::fs::write(fakes.workspace.join("codex_usage"), r#"{"input_tokens":100100,"cached_input_tokens":90}"#).unwrap();

    let (_, events) = ask(&agent, "c1", "hi").await;

    assert!(matches!(events.last(), Some(Event::Usage(Usage { input_tokens: 11, cache_read_tokens: 90, .. }))));
}

// CHAT-14
#[tokio::test]
async fn a_rejected_fork_leaves_the_original_and_does_not_create_a_session() {
    let fakes = Fakes::default();
    let agent = codex(&fakes);
    ask(&agent, "c1", "first").await;
    fakes.set_mode("codex", "fail-fork");

    assert!(agent.branch("c1", "c2").await.unwrap_err().contains("fork failed"));
    assert_eq!(agent.base.sessions.get("c1").as_deref(), Some("thread-1"));
    assert!(!agent.knows("c2"));
}

#[tokio::test]
async fn a_missing_thread_cant_branch() {
    assert!(codex(&Fakes::default()).branch("c1", "c2").await.is_err());
}
