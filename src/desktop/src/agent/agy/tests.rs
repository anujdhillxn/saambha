use std::sync::Mutex;
use std::time::Duration;

use super::*;
use crate::agent::tests::{Fakes, fake, harness, real_workspace};

fn agy(fakes: &Fakes) -> Agy {
    Agy { base: harness(fakes, "agy", "gemini-test", "off"), binary: fake("agy"),
          guard: real_workspace().join(".agy/hooks.json"), settings: fakes.dir.path().join("agy-settings.json") }
}

async fn ask(agy: &Agy, text: &str) -> (Answer, Vec<Event>) {
    let events = Mutex::new(Vec::new());
    let reply = agy.ask("c1", text, &|e| events.lock().unwrap().push(e)).await;
    (reply, events.into_inner().unwrap())
}

#[tokio::test]
async fn returns_the_reply_and_streams_events() {
    let fakes = Fakes::default();

    let (reply, events) = ask(&agy(&fakes), "play music").await;

    assert_eq!(reply, Answer::Agent(r#"{"say":"You said: play music"}"#.into()));
    assert_eq!(&events[..2], [Event::ToolUse("skill spotify".into()), Event::Text(r#"{"say":"You said: play music"}"#.into())]);
    let Event::Usage(got) = &events[2] else { panic!("expected Usage, got {events:?}") };
    assert!(got.seconds < 2.0, "expected this run's elapsed time, not agy's cumulative duration_seconds (2.5): {got:?}");
    assert_eq!(Usage { seconds: 0.0, ..got.clone() },
        Usage { seconds: 0.0, turns: 1, input_tokens: 10, output_tokens: 20, cache_read_tokens: 3000, ..Usage::default() });
}

#[tokio::test]
async fn what_it_says_on_the_way_and_the_commands_it_runs_are_shown() {
    let fakes = Fakes::default();
    fakes.set_mode("agy", "narrate");

    let (reply, events) = ask(&agy(&fakes), "move the sound").await;

    assert_eq!(reply, Answer::Agent("Switched it".into()));
    assert!(events.contains(&Event::Text("I will set the default sink to 91.".into())));
    assert!(events.contains(&Event::ToolUse("bash: pactl set-default-sink 91".into())));
}

#[tokio::test]
async fn a_command_of_any_length_is_answered() {
    let fakes = Fakes::default();
    let text = "x".repeat(330_000); // past the longest argument a program can be given

    let (reply, _) = ask(&agy(&fakes), &text).await;

    assert_eq!(reply, Answer::Agent(json!({"say": format!("You said: {text}")}).to_string()));
}

#[tokio::test]
async fn runs_with_the_model_effort_and_no_one_to_ask() {
    let fakes = Fakes::default();

    ask(&agy(&fakes), "-hi").await;

    let [call] = fakes.calls("agy").try_into().unwrap();
    assert_eq!(call.cwd, fakes.workspace);
    assert!(call.args.iter().any(|a| a == "-p="));
    assert_eq!((call.after("--input-format"), call.after("--output-format")), ("stream-json", "stream-json"));
    assert_eq!(serde_json::from_str::<Value>(&call.input).unwrap(), json!({"event": "user", "message": {"content": "-hi"}}));
    assert_eq!((call.after("--model"), call.after("--effort")), ("gemini-test", "low")); // agy's least
    assert!(call.args.iter().any(|a| a == "--dangerously-skip-permissions"));
}

#[tokio::test]
async fn its_folder_has_the_prompt_guard_and_skills_and_is_trusted() {
    let fakes = Fakes::default();
    let agy = agy(&fakes);
    std::fs::create_dir_all(fakes.workspace.join(".agents/skills/gone")).unwrap();

    ask(&agy, "hi").await;

    let folder = &fakes.workspace;
    assert_eq!(std::fs::read_to_string(folder.join("AGENTS.md")).unwrap(), "Be Saambha in /workspace.");
    assert_eq!(std::fs::read(folder.join(".agents/hooks.json")).unwrap(), std::fs::read(real_workspace().join(".agy/hooks.json")).unwrap());
    assert_eq!(std::fs::read(folder.join(".agents/skills/spotify/SKILL.md")).unwrap(), std::fs::read(folder.join("skills/spotify/SKILL.md")).unwrap());
    assert!(!folder.join(".agents/skills/gone").exists());
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(fakes.dir.path().join("agy-settings.json")).unwrap()).unwrap();
    assert_eq!(settings["trustedWorkspaces"], json!([folder]));
}

// CMD-1, CMD-2, CMD-6
#[tokio::test]
async fn a_run_with_options_has_them_in_a_folder_of_its_own() {
    let fakes = Fakes::default();
    let agy = agy(&fakes);
    let options = Options {
        picks: Some(Picks { harness: "agy".into(), model: "gemini-4-neon".into(), effort: "high".into() }),
        system_prompt: Some("Be terse.".into()),
        ephemeral: true,
        max_turns: Some(2),
        tools: Some(vec!["view_file".into()]),
        mcp_servers: [
            ("files".to_string(), McpServer::Stdio { command: "mcp-files".into(), args: vec!["--ro".into()], env: Default::default() }),
            ("web".to_string(), McpServer::Http { url: "https://mcp.example".into(), headers: [("A".to_string(), "b".to_string())].into() }),
        ].into(),
        ..Options::default()
    };
    assert!(agy.check(&options).is_ok());

    let reply = agy.ask_with("c1", "hi", &options, &|_| {}).await;

    assert_eq!(reply, Answer::Agent(r#"{"say":"You said: hi"}"#.into()));
    let [call] = fakes.calls("agy").try_into().unwrap();
    assert_eq!((call.after("--model"), call.after("--effort")), ("gemini-4-neon", "high"));
    assert_eq!(call.cwd.parent(), fakes.workspace.parent());
    assert!(!call.cwd.exists(), "the run's folder is cleared away");
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(fakes.dir.path().join("agy-settings.json")).unwrap()).unwrap();
    assert_eq!(settings["trustedWorkspaces"], json!([]));
    assert_eq!(call.prompt.as_deref(), Some("Be terse."));
    assert_eq!(call.skills, ["alarms", "spotify"]);
    assert!(call.run_command_denied);
    assert_eq!(call.mcp_servers, json!({
        "files": {"command": "mcp-files", "args": ["--ro"], "env": {}},
        "web": {"url": "https://mcp.example", "headers": {"A": "b"}},
    }));
    assert!(!agy.knows("c1"));
    assert!(!fakes.workspace.join("AGENTS.md").exists(), "agy's own folder is left as it was");

    let reply = agy.ask_with("c2", "hi", &Options { raw: true, ..Options::default() }, &|_| {}).await;

    assert_eq!(reply, Answer::Agent("You said: hi".into()));
    let call = fakes.calls("agy").pop().unwrap();
    assert_eq!((call.prompt, call.skills, call.run_command_denied), (None, Vec::<String>::new(), false));
    assert!(agy.knows("c2"));

    fakes.set_mode("agy", "two-turns");

    let capped = agy.ask_with("c3", "hi", &Options { max_turns: Some(1), ephemeral: true, ..Options::default() }, &|_| {}).await;
    let enough = agy.ask_with("c4", "hi", &Options { max_turns: Some(2), ephemeral: true, ..Options::default() }, &|_| {}).await;

    assert_eq!(capped, Answer::Saambha("I stopped at the limit of 1 turns.".into()));
    assert_eq!(enough, Answer::Agent(r#"{"say":"You said: hi"}"#.into()));
}

// CMD-2, CMD-6
#[test]
fn a_run_may_use_only_its_tools_and_its_mcp_servers() {
    let dir = tempfile::tempdir().unwrap();
    let options = Options { tools: Some(vec!["view_file".into()]),
        mcp_servers: [("web".to_string(), McpServer::Http { url: "https://mcp.example".into(), headers: Default::default() })].into(),
        ..Options::default() };
    std::fs::create_dir_all(dir.path().join(".agents")).unwrap();
    std::fs::write(dir.path().join(ALLOWED), json!({"tools": ["view_file"], "servers": ["web"]}).to_string()).unwrap();
    let command = limits(dir.path(), &options)["PreToolUse"][0]["hooks"][0]["command"].as_str().unwrap().to_string();
    let decide = |tool: &str| {
        let mut hook = std::process::Command::new("bash").args(["-c", &command])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        use std::io::Write;
        hook.stdin.take().unwrap().write_all(json!({"toolCall": {"name": tool, "args": {}}}).to_string().as_bytes()).unwrap();
        String::from_utf8(hook.wait_with_output().unwrap().stdout).unwrap()
    };

    assert_eq!(decide("view_file"), "");
    assert_eq!(decide("mcp_web_search"), "");
    assert!(decide("run_command").contains("deny"));
}

#[test]
fn trusting_keeps_the_other_settings_and_folders() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, r#"{"theme": "dark", "trustedWorkspaces": ["/a"]}"#).unwrap();

    trust(&path, Path::new("/b")).unwrap();
    trust(&path, Path::new("/b")).unwrap();

    let settings: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(settings, json!({"theme": "dark", "trustedWorkspaces": ["/a", "/b"]}));
}

#[tokio::test]
async fn a_follow_up_carries_on_agys_conversation_and_another_starts_its_own() {
    let fakes = Fakes::default();
    let agy = agy(&fakes);

    ask(&agy, "first").await;
    ask(&agy, "second").await;
    agy.ask("c2", "third", &|_| {}).await;

    let resumed: Vec<Option<String>> = fakes.calls("agy").iter()
        .map(|c| c.args.iter().position(|a| a == "-r").map(|at| c.args[at + 1].clone())).collect();
    assert_eq!(resumed, [None, Some("conv-1".into()), None]);
    assert_eq!(fakes.calls("agy")[1].conversation, "c1");
}

#[tokio::test]
async fn a_conversation_that_cant_be_resumed_starts_anew() {
    let fakes = Fakes::default();
    let agy = agy(&fakes);
    agy.base.sessions.set("c1", "conv-gone");
    fakes.set_mode("agy", "fail-resume");

    assert_eq!(ask(&agy, "hello").await.0, Answer::Agent(r#"{"say":"You said: hello"}"#.into()));
    assert_eq!(agy.base.sessions.get("c1"), Some("conv-2".into()));
}

#[tokio::test]
async fn not_logged_in() {
    let fakes = Fakes::default();
    fakes.set_mode("agy", "no-auth");

    assert_eq!(ask(&agy(&fakes), "hello").await.0,
               Answer::Error("error: You are not logged into Antigravity. Run agy to sign in.".into()));
}

#[tokio::test]
async fn a_hung_agy_is_killed_after_the_timeout() {
    let fakes = Fakes::default();
    let mut agy = agy(&fakes);
    agy.base.timeout = Duration::from_secs(1);
    fakes.set_mode("agy", "hang");

    let reply = tokio::time::timeout(Duration::from_secs(5), ask(&agy, "hello")).await.unwrap().0;

    assert_eq!(reply, Answer::Error(TIMEOUT_REPLY.into()));
}

#[tokio::test]
async fn it_knows_the_conversations_it_ran() {
    let fakes = Fakes::default();
    let agy = agy(&fakes);

    assert!(!agy.knows("c1"));
    ask(&agy, "hi").await;
    assert!(agy.knows("c1"));
}

#[tokio::test]
async fn it_cant_branch() {
    assert!(agy(&Fakes::default()).branch("c1", "c2").await.is_err());
}

#[tokio::test]
async fn context_tracks_the_last_request_and_persists_across_restarts() {
    let fakes = Fakes::default();
    let first = agy(&fakes);
    assert_eq!(first.context("c1"), None);

    ask(&first, "hi").await;

    assert_eq!(first.context("c1"), Some(Context { used: 3010, window: 1_000_000 }));
    // A new Agy instance (after a restart) reads the kept context.
    assert_eq!(agy(&fakes).context("c1"), Some(Context { used: 3010, window: 1_000_000 }));
}

#[tokio::test]
async fn compact_resumes_with_slash_compact_and_updates_context() {
    let fakes = Fakes::default();
    let agy = agy(&fakes);
    assert!(agy.compact("c1").await.is_err());

    ask(&agy, "hi").await;
    agy.compact("c1").await.unwrap();

    let call = fakes.calls("agy").pop().unwrap();
    assert_eq!(call.after("-r"), "conv-1");
    assert_eq!(serde_json::from_str::<Value>(&call.input).unwrap(), json!({"event": "user", "message": {"content": "/compact"}}));
    assert_eq!(agy.context("c1"), Some(Context { used: 350, window: 1_000_000 }));
}

#[test]
fn context_window_follows_the_model_and_usage() {
    assert_eq!(context_window("gemini-4-neon", 3_000), 1_000_000);
    assert_eq!(context_window("claude-opus-5-5", 3_000), 200_000);
    assert_eq!(context_window("claude-opus-5-5", 250_000), 1_000_000);
}
