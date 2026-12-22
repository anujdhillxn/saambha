use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::agent::tests::{Fakes, fake, harness};

fn claude_with(fakes: &Fakes, base: Harness) -> ClaudeCode {
    let n = std::sync::atomic::AtomicUsize::new(0);
    let new_session_id = Box::new(move || format!("sess-{}", n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1));
    let mut agent = ClaudeCode::new(base, fake("claude"), new_session_id);
    agent.transcripts = transcripts(&fakes.workspace.join("claude_config"), &fakes.workspace);
    agent
}

fn claude(fakes: &Fakes) -> ClaudeCode {
    claude_with(fakes, harness(fakes, "claude", "test-model", "off"))
}

// CMD-1, CMD-2
#[tokio::test]
async fn a_run_with_options_has_them_for_that_run_and_keeps_no_session() {
    let fakes = Fakes::default();
    let claude = claude(&fakes);
    let options = Options {
        picks: Some(Picks { harness: "claude".into(), model: "sonnet".into(), effort: "high".into() }),
        system_prompt: Some("Be terse.".into()),
        ephemeral: true,
        max_turns: Some(2),
        tools: Some(vec!["Read".into()]),
        mcp_servers: [("files".to_string(), McpServer::Stdio { command: "mcp-files".into(), args: vec!["--ro".into()], env: Default::default() })].into(),
        ..Options::default()
    };

    claude.ask_with("c1", "hi", &options, &|_| {}).await;

    let [call] = fakes.calls("claude").try_into().unwrap();
    assert_eq!((call.after("--model"), call.after("--effort"), call.after("--system-prompt")), ("sonnet", "high", "Be terse."));
    assert_eq!((call.after("--max-turns"), call.after("--tools"), call.after("--allowedTools")), ("2", "Read", "Read,mcp__files"));
    let config: Value = serde_json::from_str(call.after("--mcp-config")).unwrap();
    assert_eq!(config, serde_json::json!({"mcpServers": {"files": {"type": "stdio", "command": "mcp-files", "args": ["--ro"], "env": {}}}}));
    assert!(call.args.contains(&"--no-session-persistence".to_string()) && !call.args.contains(&"--session-id".to_string()));
    assert!(!claude.knows("c1"));
}

// CMD-1, CMD-2
#[tokio::test]
async fn a_raw_run_has_neither_saambhas_prompt_nor_its_skills_and_no_tools_means_none() {
    let fakes = Fakes::default();
    let claude = claude(&fakes);

    claude.ask_with("c1", "hi", &Options { raw: true, ..Options::default() }, &|_| {}).await;
    assert!(!fakes.workspace.join(".claude/skills").exists());
    claude.ask_with("c2", "hi", &Options { tools: Some(Vec::new()), mcp_servers: [("web".to_string(), McpServer::Http {
        url: "https://mcp.example".into(), headers: [("A".to_string(), "b".to_string())].into() })].into(), ..Options::default() }, &|_| {}).await;

    let [raw, bare] = fakes.calls("claude").try_into().unwrap();
    assert!(!raw.args.contains(&"--system-prompt".to_string()));
    assert_eq!((raw.after("--tools"), raw.after("--allowedTools")), ("Bash,WebSearch,WebFetch,Read,Edit", "Bash,WebSearch,Read,Edit"));
    assert!(claude.knows("c1")); // kept, as it's not ephemeral
    assert_eq!((bare.after("--tools"), bare.after("--allowedTools")), ("", "mcp__web"));
    let config: Value = serde_json::from_str(bare.after("--mcp-config")).unwrap();
    assert_eq!(config["mcpServers"]["web"], serde_json::json!({"type": "http", "url": "https://mcp.example", "headers": {"A": "b"}}));
}

#[tokio::test]
async fn returns_the_reply_and_streams_events() {
    let fakes = Fakes::default();
    let events = Mutex::new(Vec::new());

    let reply = claude(&fakes).ask("c1", "what time is it", &|e| events.lock().unwrap().push(e)).await;

    assert_eq!(reply, Answer::Agent(r#"{"say":"You said: what time is it"}"#.into()));
    assert_eq!(*events.lock().unwrap(), [Event::ToolUse("skill spotify".into()), Event::Text(r#"{"say":"You said: what time is it"}"#.into()),
        Event::Usage(Usage { cost_usd: 0.0123, seconds: 2.5, turns: 2, input_tokens: 10, output_tokens: 20, cache_read_tokens: 3000, cache_write_tokens: 400 })]);
}

#[tokio::test]
async fn a_command_of_any_length_is_answered() {
    let fakes = Fakes::default();
    let text = "x".repeat(330_000); // past the longest argument a program can be given

    let reply = claude(&fakes).ask("c1", &text, &|_| {}).await;

    assert_eq!(reply, Answer::Agent(serde_json::json!({"say": format!("You said: {text}")}).to_string()));
    assert!(!fakes.calls("claude")[0].args.contains(&text));
}

#[tokio::test]
async fn an_agent_has_only_its_tools_each_without_asking_and_no_skills() {
    let fakes = Fakes::default();
    let tools = ["Read".to_string(), "Edit".into(), "Bash".into()];
    let base = Harness { skills_dir: None, ..crate::agent::tests::harness(&fakes, "claude", "opus", "low") };
    let agent = ClaudeCode::agent(base, fake("claude"), &tools,
                                  Path::new("/state/config"), Box::new(|| "sess-1".into()));

    agent.ask("c1", "hi", &|_| {}).await;

    let [call] = fakes.calls("claude").try_into().unwrap();
    assert_eq!((call.after("--tools"), call.after("--allowedTools")), ("Read,Edit,Bash", "Read,Edit,Bash"));
    assert!(!fakes.workspace.join(".claude/skills").exists());
    assert!(agent.transcripts.starts_with("/state/config/projects"));
}

#[tokio::test]
async fn compacting_runs_compact_in_the_session() {
    let fakes = Fakes::default();
    let claude = claude(&fakes);
    assert!(claude.compact("c1").await.is_err()); // no conversation yet
    claude.ask("c1", "hi", &|_| {}).await;

    claude.compact("c1").await.unwrap();

    let [_, compact] = fakes.calls("claude").try_into().unwrap();
    assert_eq!((compact.input.as_str(), compact.after("--resume")), ("/compact", "sess-1"));
}

#[test]
fn the_context_is_what_the_last_request_sent_or_a_compaction_left() {
    let fakes = Fakes::default();
    let claude = claude(&fakes);
    std::fs::create_dir_all(&claude.transcripts).unwrap();
    claude.base.sessions.set("c1", "s1");
    let request = r#"{"message": {"usage": {"input_tokens": 10, "cache_creation_input_tokens": 1000, "cache_read_input_tokens": 9000}}}"#;
    std::fs::write(claude.transcripts.join("s1.jsonl"), format!("{request}\n")).unwrap();
    assert_eq!(claude.context("c1"), Some(Context { used: 10_010, window: 200_000 }));

    let compacted = r#"{"type": "system", "subtype": "compact_boundary", "compactMetadata": {"preTokens": 10010, "postTokens": 1500}}"#;
    std::fs::write(claude.transcripts.join("s1.jsonl"), format!("{request}\n{compacted}\n")).unwrap();

    assert_eq!(claude.context("c1"), Some(Context { used: 1500, window: 200_000 }));
}

#[tokio::test]
async fn runs_in_the_workspace_with_model_and_system_prompt() {
    let fakes = Fakes::default();

    claude(&fakes).ask("c1", "hi", &|_| {}).await;

    let [call] = fakes.calls("claude").try_into().unwrap();
    assert_eq!(call.cwd, fakes.workspace);
    assert_eq!(call.after("--model"), "test-model");
    assert_eq!(call.after("--effort"), "low"); // its least, for "off"
    assert_eq!(call.after("--system-prompt"), "Be Saambha in /workspace.");
    assert_eq!(call.after("--tools"), "Bash,Skill,WebSearch,WebFetch,Read,Edit");
    assert_eq!(call.after("--allowedTools"), "Bash,Skill,WebSearch,Read,Edit");
}

#[tokio::test]
async fn none_of_the_users_own_claude_code_setup() {
    let fakes = Fakes::default();

    claude(&fakes).ask("c1", "hi", &|_| {}).await;

    let [call] = fakes.calls("claude").try_into().unwrap();
    assert_eq!(call.after("--setting-sources"), "project");
    assert!(call.args.iter().any(|a| a == "--strict-mcp-config"));
}

#[tokio::test]
async fn a_follow_up_resumes_the_conversations_session() {
    let fakes = Fakes::default();
    let claude = claude(&fakes);
    assert!(!claude.knows("c1"));

    claude.ask("c1", "first", &|_| {}).await;
    claude.ask("c1", "second", &|_| {}).await;

    let [first, second] = fakes.calls("claude").try_into().unwrap();
    assert!(!first.args.iter().any(|a| a == "--resume"));
    assert_eq!((first.after("--session-id"), first.conversation.as_str()), ("sess-1", "c1"));
    assert_eq!((second.after("--resume"), second.conversation.as_str()), ("sess-1", "c1"));
    assert!(claude.knows("c1"));
}

#[tokio::test]
async fn each_conversation_has_a_session_of_its_own() {
    let fakes = Fakes::default();
    let claude = claude(&fakes);

    claude.ask("c1", "first", &|_| {}).await;
    claude.ask("c2", "second", &|_| {}).await;

    let [first, second] = fakes.calls("claude").try_into().unwrap();
    assert_eq!((first.after("--session-id"), second.after("--session-id")), ("sess-1", "sess-2"));
}

// CHAT-27
#[tokio::test]
async fn only_the_cumulative_cost_is_subtracted_on_resume_and_after_branching() {
    let fakes = Fakes::default();
    let agent = claude(&fakes);
    std::fs::create_dir_all(&agent.transcripts).unwrap();
    agent.base.sessions.set("c1", "old");
    std::fs::write(agent.transcripts.join("old.jsonl"), r#"{"type":"cost-state","totalCostUSD":1.25}"#).unwrap();

    for (conversation, price) in [("c1", "1.5"), ("c2", "1.75"), ("c1", "1.75")] {
        std::fs::write(fakes.workspace.join("claude_price"), price).unwrap();
        let events = Mutex::new(Vec::new());
        agent.ask(conversation, "hi", &|e| events.lock().unwrap().push(e)).await;

        assert_eq!(events.into_inner().unwrap().pop(), Some(Event::Usage(Usage {
            cost_usd: 0.25, seconds: 2.5, turns: 2, input_tokens: 10, output_tokens: 20, cache_read_tokens: 3000, cache_write_tokens: 400,
        })));
        if price == "1.5" {
            agent.branch("c1", "c2").await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_branch_resumes_a_copy_of_the_transcript() {
    let fakes = Fakes::default();
    let claude = claude(&fakes);
    claude.ask("c1", "Look up sess-1", &|_| {}).await;
    let source = claude.transcripts.join("sess-1.jsonl");
    let original = std::fs::read_to_string(&source).unwrap();

    claude.branch("c1", "c2").await.unwrap();
    claude.ask("c2", "over here", &|_| {}).await;

    let copy = std::fs::read_to_string(claude.transcripts.join("sess-2.jsonl")).unwrap();
    let records: Vec<Value> = copy.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert!(records.iter().all(|record| record["sessionId"] == "sess-2"));
    assert_eq!(records[0]["message"]["content"], "Look up sess-1");
    assert_eq!(records[3]["message"]["content"], "over here");
    assert_eq!(std::fs::read_to_string(source).unwrap(), original);
    assert_eq!(fakes.calls("claude")[1].after("--resume"), "sess-2");
    assert!(claude.branch("none", "c3").await.is_err());
}

// CHAT-14
#[tokio::test]
async fn a_known_session_needs_a_readable_transcript_and_writable_copy() {
    let fakes = Fakes::default();
    let agent = claude(&fakes);
    agent.base.sessions.set("c1", "old");
    assert!(agent.branch("c1", "c2").await.is_err());
    assert!(!agent.knows("c2"));

    agent.ask("c1", "original", &|_| {}).await;
    std::fs::create_dir(agent.transcripts.join("sess-2.jsonl")).unwrap();

    assert!(agent.branch("c1", "c3").await.is_err());
    assert!(!agent.knows("c3"));
}

#[tokio::test]
async fn a_failed_resume_retries_with_a_new_session() {
    let fakes = Fakes::default();
    let claude = claude(&fakes);
    claude.ask("c1", "first", &|_| {}).await;
    fakes.set_mode("claude", "fail-resume");

    let reply = claude.ask("c1", "second", &|_| {}).await;

    assert_eq!(reply, Answer::Agent(r#"{"say":"You said: second"}"#.into()));
    let [_, failed, retried] = fakes.calls("claude").try_into().unwrap();
    assert!(failed.args.iter().any(|a| a == "--resume"));
    assert!(!retried.args.iter().any(|a| a == "--resume"));
    assert_eq!(claude.base.sessions.get("c1").as_deref(), Some("sess-2")); // the new one, not the one that failed
}

#[tokio::test]
async fn a_failure_says_why() {
    let fakes = Fakes::default();
    let claude = claude(&fakes);
    fakes.set_mode("claude", "fail");

    assert_eq!(claude.ask("c1", "hello", &|_| {}).await, Answer::Error("Not logged in. Please run /login".into()));
    assert!(!claude.knows("c1"));
}

#[tokio::test]
async fn an_error_result_on_stdout_says_why() {
    let fakes = Fakes::default();
    let claude = claude(&fakes);
    fakes.set_mode("claude", "rate-limit");

    assert_eq!(claude.ask("c1", "hello", &|_| {}).await, Answer::Error("You've hit your weekly limit · resets Dec 24, 9:30am (Asia/Kolkata)".into()));
    assert!(!claude.knows("c1"));
}

#[tokio::test]
async fn a_cli_that_isnt_there_says_so() {
    let fakes = Fakes::default();
    let mut claude = claude(&fakes);
    claude.binary = "/nowhere/claude".into();

    assert!(matches!(claude.ask("c1", "hello", &|_| {}).await, Answer::Error(why) if why.starts_with("can't run /nowhere/claude")));
}

#[tokio::test]
async fn a_hung_claude_is_killed_after_the_timeout() {
    let fakes = Fakes::default();
    let mut base = harness(&fakes, "claude", "m", "off");
    base.timeout = Duration::from_secs(1);
    let claude = claude_with(&fakes, base);
    fakes.set_mode("claude", "hang");

    let reply = tokio::time::timeout(Duration::from_secs(5), claude.ask("c1", "hello", &|_| {})).await;

    assert_eq!(reply, Ok(Answer::Error(TIMEOUT_REPLY.into())));
}

#[tokio::test]
async fn one_command_at_a_time() {
    let fakes = Fakes::default();
    let mut base = harness(&fakes, "claude", "m", "off");
    base.timeout = Duration::from_millis(500);
    let claude = Arc::new(claude_with(&fakes, base));
    fakes.set_mode("claude", "hang");

    let asking = tokio::spawn({
        let claude = claude.clone();
        async move { claude.ask("c1", "hello", &|_| {}).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(claude.busy());
    asking.await.unwrap();
    assert!(!claude.busy());
}

fn skills(pairs: &[(&str, &Path)]) -> BTreeMap<OsString, PathBuf> {
    pairs.iter().map(|(name, path)| (OsString::from(name), path.to_path_buf())).collect()
}

// SKILL-3
#[test]
fn each_skill_is_linked_where_claude_code_looks() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("elsewhere/skills/music");

    link_skills(dir.path(), &skills(&[("music", &music)])).unwrap();

    let link = dir.path().join(".claude/skills/music");
    assert_eq!(std::fs::read_link(&link).unwrap(), PathBuf::from("../../elsewhere/skills/music")); // relative, so the folders can move
}

// SKILL-3
#[test]
fn the_links_follow_added_changed_and_removed_skills() {
    let dir = tempfile::tempdir().unwrap();
    link_skills(dir.path(), &skills(&[("music", &dir.path().join("old/music")), ("gone", &dir.path().join("old/gone"))])).unwrap();

    link_skills(dir.path(), &skills(&[("music", &dir.path().join("new/music")), ("alarms", &dir.path().join("old/alarms"))])).unwrap();

    let folder = dir.path().join(".claude/skills");
    let mut names: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["alarms", "music"]);
    assert_eq!(std::fs::read_link(folder.join("music")).unwrap(), PathBuf::from("../../new/music"));
}

#[test]
fn a_real_skill_there_is_not_replaced() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".claude/skills/mine")).unwrap();

    assert!(link_skills(dir.path(), &BTreeMap::new()).unwrap_err().contains("isn't Saambha's link"));
}

#[test]
fn the_real_workspace_has_the_guard_and_none_of_claude_codes_developer_tooling() {
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(crate::agent::tests::real_workspace().join(".claude/settings.json")).unwrap()).unwrap();

    assert!(settings.to_string().contains("sudo is not allowed"));
    assert_eq!((settings["autoMemoryEnabled"].as_bool(), settings["disableBundledSkills"].as_bool()), (Some(false), Some(true)));
    assert!(settings["claudeMdExcludes"].as_array().unwrap().iter().any(|p| p == "**/CLAUDE.md"));
    assert!(settings["enabledPlugins"].as_object().unwrap().values().all(|on| on == false));
}
