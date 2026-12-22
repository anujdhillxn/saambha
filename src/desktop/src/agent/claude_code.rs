//! The Claude Code harness: `claude -p` in the workspace.
//!
//! Claude Code finds the sudo / rm -rf guard in .claude/settings.json because it runs with the workspace
//! as its cwd. It only looks for skills in .claude/skills, so that is kept a folder of links to the skills. It reads
//! only those settings, not the user's own (their skills, plugins, MCP servers, memory), which also turn
//! off what Claude Code brings for developers (CLAUDE.md files, its bundled skills and plugins).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::BoxFuture;
use crate::agent::{Answer, Assistant, Context, Event, EventHandler, Harness, McpServer, Options, PLAIN, TIMEOUT_REPLY, Usage, step, why_it_failed};
use crate::agent::preferences::Picks;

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
    async fn ask_locked(&self, conversation: &str, text: &str, options: &Options, on_event: EventHandler<'_>) -> Answer {
        if !options.raw && let Some(Err(why)) = self.base.skills_dir.as_ref().map(|dirs| link_skills(&self.base.workspace, &dirs.skills())) {
            log::error!("Can't give Claude Code its skills: {why}");
            return Answer::Error(why);
        }
        let session = if options.ephemeral { None } else { self.base.sessions.get(conversation) };
        self.base.resume_or_start(session, |session| async move {
            self.run(conversation, text, session.as_deref(), options, on_event).await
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
            &self.binary, "-p", // the prompt is on its stdin: an argument can only be so long
            "--output-format", "stream-json",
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
    /// it's then carried on in unless they're ephemeral), or why it failed.
    async fn run(&self, conversation: &str, text: &str, session: Option<&str>, options: &Options, on_event: EventHandler<'_>)
                 -> Result<Answer, String> {
        let cmd = self.command(conversation, session, options);
        let previous = session.and_then(|id| {
            self.base.sessions.totals(conversation, id).map(|usage| usage.cost_usd).or_else(|| {
                // Recover a missing baseline to avoid charging the whole session.
                let transcript = std::fs::read_to_string(self.transcripts.join(format!("{id}.jsonl"))).ok()?;
                transcript.lines().rev().find_map(|line| {
                    let record: Value = serde_json::from_str(line).ok()?;
                    (record["type"] == "cost-state").then(|| record["totalCostUSD"].as_f64()).flatten()
                })
            })
        });
        let mut reply = String::new();
        let mut succeeded = false;
        let mut error = None;
        let run = self.base.run(&cmd, conversation, text, &[], &mut |event: &Value| match event["type"].as_str() {
            Some("assistant") => {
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
                            on_event(Event::ToolUse(step(block["name"].as_str().unwrap_or("tool"), &block["input"])));
                        }
                        _ => {}
                    }
                }
            }
            Some("result") if !event["is_error"].as_bool().unwrap_or(false) => {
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
                on_event(Event::Usage(used));
                // the model's context window, kept for context()
                let window = event["modelUsage"].as_object().and_then(|models| models.values().filter_map(|m| m["contextWindow"].as_u64()).max());
                if let Some(window) = window {
                    let _ = std::fs::create_dir_all(&self.transcripts);
                    let _ = std::fs::write(self.transcripts.join("saambha-context-window"), window.to_string());
                }
            }
            Some("result") if event["is_error"].as_bool().unwrap_or(false) => {
                let reason = event["result"].as_str().unwrap_or_default().trim();
                if !reason.is_empty() {
                    error = Some(reason.to_string());
                }
            }
            _ => {}
        }).await;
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

    fn ask_with<'a>(&'a self, conversation: &'a str, text: &'a str, options: &'a Options, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(self.base.one_at_a_time(conversation, self.ask_locked(conversation, text, options, on_event)))
    }

    fn check(&self, options: &Options) -> Result<(), String> {
        options.only(&["system_prompt", "raw", "history", "max_turns", "tools", "mcp_servers"])
    }

    fn branch<'a>(&'a self, from: &'a str, to: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { self.base.branch(from, to, &(self.new_session_id)(), |session| self.transcripts.join(format!("{session}.jsonl"))) })
    }

    fn compact<'a>(&'a self, conversation: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.base.one_at_a_time(conversation, async move {
            let session = self.base.sessions.get(conversation).ok_or("there's no conversation to compact")?;
            self.run(conversation, "/compact", Some(&session), &PLAIN, &|_| {}).await.map(|_| ())
        }))
    }

    /// From the session's transcript: what its last request to the model sent, of the model's window (as
    /// the last run reported it).
    fn context(&self, conversation: &str) -> Option<Context> {
        let session = self.base.sessions.get(conversation)?;
        let reported: Option<usize> = std::fs::read_to_string(self.transcripts.join("saambha-context-window")).ok()
            .and_then(|window| window.trim().parse().ok());
        let transcript = std::fs::read_to_string(self.transcripts.join(format!("{session}.jsonl"))).ok()?;
        transcript.lines().rev().find_map(|line| {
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
mod tests;
