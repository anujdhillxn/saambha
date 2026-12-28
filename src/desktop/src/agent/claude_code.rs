//! The Claude Code harness: `claude -p` in the workspace, given its messages on stdin as it runs.
//!
//! Claude Code finds the sudo / rm -rf guard in .claude/settings.json because it runs with the workspace
//! as its cwd. It only looks for skills in .claude/skills, so that is kept a folder of links to the skills. It reads
//! only those settings, not the user's own (their skills, plugins, MCP servers, memory), which also turn
//! off what Claude Code brings for developers (CLAUDE.md files, its bundled skills and plugins).

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::Value;
use tokio::sync::{Notify, mpsc, watch};

use crate::BoxFuture;
use crate::agent::{Answer, Assistant, Context, Event, EventHandler, Harness, McpServer, Options, PLAIN, TIMEOUT_REPLY, Usage, step, why_it_failed};
use crate::agent::preferences::Picks;
use crate::agent::process::RunResult;
use crate::agent::steering::Steering;

const TOOLS: &str = "Bash,Skill,WebSearch,WebFetch,Read,Edit";
/// The tools that run without asking: all but WebFetch, which is allowed only on the sites approved in
/// the workspace's .claude/settings.json (elsewhere it's refused, as nobody is there to ask).
const ALLOWED: &str = "Bash,Skill,WebSearch,Read,Edit";

pub struct ClaudeCode {
    pub base: Harness,
    pub binary: String,
    /// Where Claude Code keeps its sessions' transcripts, for how much of the context they fill.
    pub transcripts: PathBuf,
    /// A new session's id, chosen up front.
    pub new_session_id: Box<dyn Fn() -> String + Send + Sync>,
    /// The only tools it has, and those of them that run without asking.
    pub tools: String,
    pub allowed: String,
}

impl ClaudeCode {
    pub fn new(base: Harness, binary: String, new_session_id: Box<dyn Fn() -> String + Send + Sync>) -> ClaudeCode {
        let config = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".claude");
        let transcripts = transcripts(&config, &base.workspace);
        ClaudeCode { base, binary, transcripts, new_session_id, tools: TOOLS.into(), allowed: ALLOWED.into() }
    }

    /// An agent's: only [tools], each run without asking, and no skills; Claude Code's own files in
    /// [config] (its CLAUDE_CONFIG_DIR).
    pub fn agent(base: Harness, binary: String, tools: &[String], config: &Path, new_session_id: Box<dyn Fn() -> String + Send + Sync>) -> ClaudeCode {
        let transcripts = transcripts(config, &base.workspace);
        ClaudeCode { base, binary, transcripts, new_session_id, tools: tools.join(","), allowed: tools.join(",") }
    }

    /// Runs [text] in [conversation] with [options], in its session of it unless they're ephemeral.
    async fn ask_locked(&self, conversation: &str, text: &str, options: &Options, steering: &Steering, on_event: EventHandler<'_>) -> Answer {
        if !options.raw && let Some(Err(why)) = self.base.skills_dir.as_ref().map(|dirs| link_skills(&self.base.workspace, &dirs.skills())) {
            log::error!("Can't give Claude Code its skills: {why}");
            return Answer::Error(why);
        }
        let session = if options.ephemeral { None } else { self.base.sessions.get(conversation) };
        let taken = steering.taken();
        self.base.resume_or_start(session, |session| async move {
            self.run(conversation, &steering.with_taken(text, taken), session.as_deref(), options, steering, on_event).await
        }).await
    }

    /// Claude Code's command for a run with [options] in [session] (None: a new one, kept unless they're
    /// ephemeral).
    fn command(&self, conversation: &str, session: Option<&str>, options: &Options) -> Vec<String> {
        let Picks { model, effort, .. } = self.base.picks_for(conversation, options);
        let effort = if effort == "off" { "low".to_string() } else { effort }; // Claude Code can't turn it off
        let (mut tools, mut allowed) = match &options.tools {
            Some(tools) => (tools.join(","), tools.clone()), // the caller's choice: nobody is there to ask
            None => (self.tools.clone(), self.allowed.split(',').map(String::from).collect()),
        };
        if options.raw && options.tools.is_none() {
            tools = without_skills(&tools);
            allowed.retain(|tool| tool != "Skill");
        }
        allowed.extend(options.mcp_servers.keys().map(|name| format!("mcp__{name}")));
        let mut cmd: Vec<String> = [
            &self.binary, "-p",
            "--input-format", "stream-json", "--replay-user-messages", // each message on its stdin comes back as the agent gets it
            "--output-format", "stream-json", "--include-partial-messages",
            "--model", &model,
            "--effort", &effort,
            "--tools", &tools, // the only ones it has
            "--allowedTools", &allowed.join(","), // and these run without asking
            "--setting-sources", "project",
            "--strict-mcp-config",
            "--verbose",
        ].map(String::from).into();
        if let Some(prompt) = self.base.prompt_for(options) {
            cmd.extend(["--system-prompt".to_string(), prompt]);
        }
        if let Some(turns) = options.max_turns {
            cmd.extend(["--max-turns".to_string(), turns.to_string()]);
        }
        if !options.mcp_servers.is_empty() {
            cmd.extend(["--mcp-config".to_string(), mcp_config(&options.mcp_servers).to_string()]);
        }
        match session {
            Some(session) => {
                log::info!("Resuming session {session}");
                cmd.extend(["--resume".to_string(), session.to_string()]);
            }
            None if options.ephemeral => cmd.push("--no-session-persistence".into()),
            None => cmd.extend(["--session-id".to_string(), (self.new_session_id)()]),
        }
        cmd
    }

    /// The reply to [text] in [conversation], run with [options] in [session] (None: a new one, which
    /// it's then carried on in unless they're ephemeral), or why it failed. What [steering] gives it is
    /// written only while a tool runs, for Claude Code to pass on after it: one it hasn't passed on by its
    /// reply would start a turn of its own.
    async fn run(&self, conversation: &str, text: &str, session: Option<&str>, options: &Options, steering: &Steering, on_event: EventHandler<'_>)
                 -> Result<Answer, String> {
        let cmd = self.command(conversation, session, options);
        let previous = session.and_then(|id| {
            self.base.sessions.totals(conversation, id).map(|usage| usage.cost_usd).or_else(|| {
                // Recover a missing baseline to avoid charging the whole session.
                super::transcript::latest(self.transcripts.join(format!("{id}.jsonl")), |line| {
                    let record: Value = serde_json::from_str(line).ok()?;
                    (record["type"] == "cost-state").then(|| record["totalCostUSD"].as_f64()).flatten()
                })
            })
        });
        let mut reply = String::new();
        let mut point = None; // the last record of its reply in the transcript
        let mut succeeded = false;
        let mut error = None;
        let mut start = true;
        let (stdin, input) = mpsc::unbounded_channel();
        let _ = stdin.send(user_line(text));
        let stdin = Mutex::new(Some(stdin));
        let written = Mutex::new(VecDeque::new()); // the messages given that it hasn't passed on yet
        let (mut tools, running) = (HashSet::new(), watch::Sender::new(false));
        let cut = Notify::new();
        let steer = async {
            let mut next = steering.taken();
            loop {
                let text = steering.given(next).await;
                next += 1;
                let _ = running.subscribe().wait_for(|running| *running).await;
                if let Some(stdin) = &*stdin.lock().unwrap() {
                    let _ = stdin.send(user_line(&text));
                    written.lock().unwrap().push_back(text);
                }
            }
        };
        let mut handle = |event: &Value| match event["type"].as_str() {
            Some("stream_event") => {
                let part = &event["event"];
                if part["type"] == "content_block_start" || part["type"] == "message_start" {
                    start = true;
                } else if part["delta"]["type"] == "text_delta"
                    && let Some(text) = part["delta"]["text"].as_str().filter(|s| !s.is_empty()) {
                    on_event(Event::Delta { start, text: text.into() });
                    start = false;
                }
            }
            Some("assistant") => {
                point = event["uuid"].as_str().map(String::from);
                for block in event["message"]["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") => {
                            let said = block["text"].as_str().unwrap_or_default().trim();
                            if !said.is_empty() {
                                on_event(Event::Text(said.to_string()));
                            }
                            reply = said.to_string();
                        }
                        Some("tool_use") => {
                            tools.insert(block["id"].to_string());
                            running.send_replace(true);
                            on_event(Event::ToolUse(step(block["name"].as_str().unwrap_or("tool"), &block["input"])));
                        }
                        _ => {}
                    }
                }
            }
            Some("user") => {
                let content = &event["message"]["content"];
                for block in content.as_array().into_iter().flatten().filter(|block| block["type"] == "tool_result") {
                    tools.remove(&block["tool_use_id"].to_string());
                }
                running.send_replace(!tools.is_empty());
                let mut written = written.lock().unwrap();
                if written.front().is_some_and(|text| content.as_str().or(content[0]["text"].as_str()) == Some(text)) {
                    written.pop_front();
                    steering.take();
                }
            }
            Some("result") => {
                stdin.lock().unwrap().take();
                if !written.lock().unwrap().is_empty() {
                    cut.notify_one();
                }
                if event["is_error"].as_bool().unwrap_or(false) {
                    let reason = event["result"].as_str().unwrap_or_default().trim();
                    if !reason.is_empty() {
                        error = Some(reason.to_string());
                    }
                    return;
                }
                succeeded = true;
                let result = event["result"].as_str().unwrap_or_default().trim();
                if !result.is_empty() {
                    reply = result.to_string();
                }
                let mut used = usage(event);
                if let Some(id) = event["session_id"].as_str().filter(|_| !options.ephemeral) {
                    // Only the price is cumulative. The duration, turns and tokens are this invocation's.
                    let sessions = &self.base.sessions;
                    sessions.set(conversation, id);
                    if let Some(cost_usd) = event["total_cost_usd"].as_f64() {
                        if session == Some(id) && let Some(previous) = previous.filter(|&cost| cost <= cost_usd) {
                            used.cost_usd -= previous;
                        }
                        sessions.save_totals(conversation, id, &Usage { cost_usd, ..Usage::default() });
                    }
                }
                if let Some(point) = point.take() {
                    on_event(Event::Point(point));
                }
                on_event(Event::Usage(used));
                // the model's context window, kept for context()
                let window = event["modelUsage"].as_object().and_then(|models| models.values().filter_map(|m| m["contextWindow"].as_u64()).max());
                if let Some(window) = window {
                    let _ = std::fs::create_dir_all(&self.transcripts);
                    let _ = std::fs::write(self.transcripts.join("saambha-context-window"), window.to_string());
                }
            }
            _ => {}
        };
        let run = tokio::select! {
            run = self.base.run(&cmd, conversation, input, &[], &mut handle) => run,
            () = steer => unreachable!("it can always be given more"),
            // Killed before it starts on a message that came too late for its reply, which is run next instead.
            () = cut.notified() => RunResult { code: Some(0), stderr: String::new(), timed_out: false },
        };
        if run.timed_out {
            return Ok(Answer::Error(TIMEOUT_REPLY.into()));
        }
        if succeeded && run.code == Some(0) {
            return Ok(Answer::Agent(reply));
        }
        Err(error.unwrap_or_else(|| why_it_failed("claude", &run))) // rate limits come in the result event; stderr has CLI errors like not logged in
    }
}

impl Assistant for ClaudeCode {
    fn knows(&self, conversation: &str) -> bool {
        self.base.knows(conversation)
    }

    fn ask_with<'a>(&'a self, conversation: &'a str, text: &'a str, options: &'a Options, steering: &'a Steering, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(self.base.one_at_a_time(conversation, self.ask_locked(conversation, text, options, steering, on_event)))
    }

    fn steerable(&self) -> bool {
        true
    }

    fn check(&self, options: &Options) -> Result<(), String> {
        options.only(&["system_prompt", "raw", "history", "max_turns", "tools", "mcp_servers"])
    }

    fn branch<'a>(&'a self, from: &'a str, to: &'a str, at: Option<&'a str>) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.base.branch(from, to, &(self.new_session_id)(), at.map(|at| ("uuid", at)), |session| self.transcripts.join(format!("{session}.jsonl")))
        })
    }

    fn compact<'a>(&'a self, conversation: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.base.one_at_a_time(conversation, async move {
            let session = self.base.sessions.get(conversation).ok_or("there's no conversation to compact")?;
            self.run(conversation, "/compact", Some(&session), &PLAIN, &Steering::default(), &|_| {}).await.map(|_| ())
        }))
    }

    /// From the session's transcript: what its last request to the model sent, of the model's window (as
    /// the last run reported it).
    fn context(&self, conversation: &str) -> Option<Context> {
        let session = self.base.sessions.get(conversation)?;
        let reported: Option<usize> = std::fs::read_to_string(self.transcripts.join("saambha-context-window")).ok()
            .and_then(|window| window.trim().parse().ok());
        super::transcript::latest(self.transcripts.join(format!("{session}.jsonl")), |line| {
            let record = serde_json::from_str::<Value>(line).ok()?;
            // A compaction since the last request to the model says what's left.
            let used = match record["compactMetadata"]["postTokens"].as_u64() {
                Some(left) => left,
                None => {
                    let usage = &record["message"]["usage"];
                    let tokens = |name: &str| usage[name].as_u64();
                    tokens("input_tokens")? + tokens("cache_creation_input_tokens").unwrap_or(0) + tokens("cache_read_input_tokens").unwrap_or(0)
                }
            };
            // until a run reports the window: the usual one, or the large one if it's already past that
            let window = reported.unwrap_or(if used > 200_000 { 1_000_000 } else { 200_000 });
            Some(Context { used: used as usize, window })
        })
    }

    fn busy(&self) -> bool {
        self.base.busy()
    }
}

/// The user's message [text], as Claude Code reads it on its stdin.
fn user_line(text: &str) -> String {
    format!("{}\n", serde_json::json!({"type": "user", "message": {"role": "user", "content": text}}))
}

/// Claude Code's [tools] (comma-separated) but Skill.
fn without_skills(tools: &str) -> String {
    tools.split(',').filter(|tool| *tool != "Skill").collect::<Vec<_>>().join(",")
}

/// [servers] as Claude Code's --mcp-config takes them.
fn mcp_config(servers: &std::collections::BTreeMap<String, McpServer>) -> Value {
    let servers: serde_json::Map<String, Value> = servers.iter().map(|(name, server)| (name.clone(), match server {
        McpServer::Http { url, headers } => serde_json::json!({"type": "http", "url": url, "headers": headers}),
        McpServer::Stdio { command, args, env } => serde_json::json!({"type": "stdio", "command": command, "args": args, "env": env}),
    })).collect();
    serde_json::json!({"mcpServers": servers})
}

/// What a run took, from its result event.
fn usage(result: &Value) -> Usage {
    let tokens = |name: &str| result["usage"][name].as_u64().unwrap_or(0);
    Usage {
        cost_usd: result["total_cost_usd"].as_f64().unwrap_or(0.0),
        seconds: result["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0,
        turns: result["num_turns"].as_u64().unwrap_or(0),
        input_tokens: tokens("input_tokens"),
        output_tokens: tokens("output_tokens"),
        cache_read_tokens: tokens("cache_read_input_tokens"),
        cache_write_tokens: tokens("cache_creation_input_tokens"),
    }
}

/// Where Claude Code, its files in [config], keeps the transcripts of its sessions in [workspace]: it
/// names a project's folder by its path, each character but letters and digits a dash.
fn transcripts(config: &Path, workspace: &Path) -> PathBuf {
    let project: String = workspace.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    config.join("projects").join(project)
}

/// Makes the workspace's .claude/skills a folder of links to [skills] (each skill's folder by name), relative,
/// so the folders can move together. Only links are ever in it: one that's a skill of its own isn't replaced.
fn link_skills(workspace: &Path, skills: &BTreeMap<OsString, PathBuf>) -> Result<(), String> {
    let folder = workspace.join(".claude/skills");
    let failed = |e: std::io::Error| format!("Can't link the skills in {}: {e}", folder.display());
    std::fs::create_dir_all(&folder).map_err(failed)?;
    for entry in std::fs::read_dir(&folder).map_err(failed)?.flatten() {
        if !entry.path().is_symlink() {
            return Err(format!("{} isn't Saambha's link; move it to your skills folder", entry.path().display()));
        }
        if std::fs::read_link(entry.path()).ok() != skills.get(&entry.file_name()).map(|target| relative(target, &folder)) {
            std::fs::remove_file(entry.path()).map_err(failed)?;
        }
    }
    for (name, target) in skills {
        let link = folder.join(name);
        if !link.is_symlink() {
            std::os::unix::fs::symlink(relative(target, &folder), &link).map_err(failed)?;
        }
    }
    Ok(())
}

/// [path] relative to [from], both absolute.
fn relative(path: &Path, from: &Path) -> PathBuf {
    let (path, from): (Vec<_>, Vec<_>) = (path.components().collect(), from.components().collect());
    let shared = path.iter().zip(&from).take_while(|(a, b)| a == b).count();
    std::iter::repeat_n(std::path::Component::ParentDir, from.len() - shared).chain(path[shared..].iter().copied()).collect()
}

#[cfg(test)]
mod tests {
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

        claude.ask_with("c1", "hi", &options, &Steering::default(), &|_| {}).await;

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

        claude.ask_with("c1", "hi", &Options { raw: true, ..Options::default() }, &Steering::default(), &|_| {}).await;
        assert!(!fakes.workspace.join(".claude/skills").exists());
        claude.ask_with("c2", "hi", &Options { tools: Some(Vec::new()), mcp_servers: [("web".to_string(), McpServer::Http {
            url: "https://mcp.example".into(), headers: [("A".to_string(), "b".to_string())].into() })].into(), ..Options::default() }, &Steering::default(), &|_| {}).await;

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
        let mut events = events.into_inner().unwrap();
        assert!(matches!(events.remove(3), Event::Point(_)));
        assert_eq!(events, [Event::ToolUse("skill spotify".into()), Event::Delta { start: true, text: "{".into() }, Event::Text(r#"{"say":"You said: what time is it"}"#.into()),
            Event::Usage(Usage { cost_usd: 0.0123, seconds: 2.5, turns: 2, input_tokens: 10, output_tokens: 20, cache_read_tokens: 3000, cache_write_tokens: 400 })]);
    }

    // CHAT-39
    #[tokio::test]
    async fn a_message_given_as_a_tool_runs_is_answered_with_the_first() {
        let fakes = Fakes::default();
        let (claude, steering) = (claude(&fakes), Steering::default());
        std::fs::write(fakes.workspace.join("claude_tool"), "").unwrap();
        steering.give("and tea");

        let (reply, ()) = tokio::join!(claude.ask_with("c1", "make coffee", &PLAIN, &steering, &|_| {}), fakes.end_tool_once_given("claude_tool", "claude_given.jsonl", "and tea"));

        assert_eq!(reply, Answer::Agent(r#"{"say":"You said: make coffee\nand tea"}"#.into()));
        assert_eq!((steering.taken(), fakes.calls("claude").len()), (1, 1));
    }

    // CHAT-39
    #[tokio::test]
    async fn a_message_given_as_it_replies_is_left_for_the_next_run() {
        let fakes = Fakes::default();
        let (claude, steering, replying) = (claude(&fakes), Steering::default(), tokio::sync::Notify::new());
        std::fs::write(fakes.workspace.join("claude_replying"), "").unwrap();

        let give = async {
            replying.notified().await;
            steering.give("and tea");
            std::fs::remove_file(fakes.workspace.join("claude_replying")).unwrap();
        };
        let on_event = |e| if matches!(e, Event::Delta { .. }) { replying.notify_one() };
        let (reply, ()) = tokio::join!(claude.ask_with("c1", "make coffee", &PLAIN, &steering, &on_event), give);

        assert_eq!(reply, Answer::Agent(r#"{"say":"You said: make coffee"}"#.into()));
        assert_eq!((steering.taken(), fakes.calls("claude").len()), (0, 1));
    }

    // CHAT-39
    #[tokio::test]
    async fn a_steered_run_that_starts_over_has_all_it_was_given() {
        let fakes = Fakes::default();
        let (claude, steering) = (claude(&fakes), Steering::default());
        claude.ask("c1", "hi", &|_| {}).await;
        fakes.set_mode("claude", "fail-steered");
        std::fs::write(fakes.workspace.join("claude_tool"), "").unwrap();
        steering.give("and tea");

        let (reply, ()) = tokio::join!(claude.ask_with("c1", "make coffee", &PLAIN, &steering, &|_| {}), fakes.end_tool_once_given("claude_tool", "claude_given.jsonl", "and tea"));

        assert_eq!(reply, Answer::Agent(r#"{"say":"You said: make coffee\n\nand tea"}"#.into()));
        assert_eq!(steering.taken(), 1);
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
                agent.branch("c1", "c2", None).await.unwrap();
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

        claude.branch("c1", "c2", None).await.unwrap();
        claude.ask("c2", "over here", &|_| {}).await;

        let copy = std::fs::read_to_string(claude.transcripts.join("sess-2.jsonl")).unwrap();
        let records: Vec<Value> = copy.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert!(records.iter().all(|record| record["sessionId"] == "sess-2"));
        assert_eq!(records[0]["message"]["content"], "Look up sess-1");
        assert_eq!(records[3]["message"]["content"], "over here");
        assert_eq!(std::fs::read_to_string(source).unwrap(), original);
        assert_eq!(fakes.calls("claude")[1].after("--resume"), "sess-2");
        assert!(claude.branch("none", "c3", None).await.is_err());
    }

    // CHAT-42, CHAT-27
    #[tokio::test]
    async fn a_branch_cut_at_a_reply_knows_what_was_said_up_to_there_and_pays_from_there() {
        let fakes = Fakes::default();
        let claude = claude(&fakes);
        let price = |price: &str| std::fs::write(fakes.workspace.join("claude_price"), price).unwrap();
        let events = Mutex::new(Vec::new());
        for (text, total) in [("one", "1"), ("two", "2"), ("three", "4")] {
            price(total);
            claude.ask("c1", text, &|e| events.lock().unwrap().push(e)).await;
        }
        let points: Vec<String> = events.into_inner().unwrap().into_iter().filter_map(|e| if let Event::Point(at) = e { Some(at) } else { None }).collect();
        let knows = || -> Value {
            let log = std::fs::read_to_string(fakes.workspace.join("claude_knows.jsonl")).unwrap();
            serde_json::from_str::<Value>(log.lines().last().unwrap()).unwrap()["knows"].clone()
        };
        let said = |text: &str| serde_json::json!({"say": format!("You said: {text}")}).to_string();

        claude.branch("c1", "c2", Some(&points[1])).await.unwrap();
        claude.branch("c2", "c3", Some(&points[0])).await.unwrap();
        assert!(claude.branch("c2", "c4", Some(&points[2])).await.is_err());
        assert!(!claude.knows("c4"));

        price("1.5"); // the copy has the price up to the reply before the one it's cut at
        let paid = Mutex::new(None);
        claude.ask("c2", "over here", &|e| if let Event::Usage(usage) = e { *paid.lock().unwrap() = Some(usage.cost_usd) }).await;
        assert_eq!(paid.into_inner().unwrap(), Some(0.5));
        assert_eq!(knows(), serde_json::json!(["one", said("one"), "two", said("two")]));
        claude.ask("c3", "and here", &|_| {}).await;
        assert_eq!(knows(), serde_json::json!(["one", said("one")]));
    }

    // CHAT-14
    #[tokio::test]
    async fn a_known_session_needs_a_readable_transcript_and_writable_copy() {
        let fakes = Fakes::default();
        let agent = claude(&fakes);
        agent.base.sessions.set("c1", "old");
        assert!(agent.branch("c1", "c2", None).await.is_err());
        assert!(!agent.knows("c2"));

        agent.ask("c1", "original", &|_| {}).await;
        std::fs::create_dir(agent.transcripts.join("sess-2.jsonl")).unwrap();

        assert!(agent.branch("c1", "c3", None).await.is_err());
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
}
