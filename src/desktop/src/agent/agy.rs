//! The Antigravity CLI harness (https://antigravity.google/docs/cli): `agy -p` in a workspace of its own.
//!
//! agy reads its rules (AGENTS.md) from every folder up to the repo root, so it runs in its own folder,
//! outside this repo, whose developer guide it would otherwise follow. Before each command Saambha writes
//! there what agy reads: the system prompt as AGENTS.md, the guard (.agy/hooks.json in the agent's
//! workspace, which blocks sudo and rm -rf) and each skill's SKILL.md. They're copies, as agy skips
//! symlinks, and it loads them only in a folder it trusts, which its settings name.
//!
//! A run with options of its own (another prompt or none, no history, its own tools, turns or MCP
//! servers) runs in a folder made for it beside agy's, so it changes nothing another run reads: there
//! its hooks hold it to its tools and turns, and a workspace plugin attaches its MCP servers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::BoxFuture;
use crate::agent::{Answer, Assistant, Context, Event, EventHandler, Harness, McpServer, Options, PLAIN, TIMEOUT_REPLY, Usage, step, why_it_failed};
use crate::agent::preferences::Picks;

/// Held while agy's settings are read and written, as runs side by side each trust their own folder.
static SETTINGS: Mutex<()> = Mutex::new(());

pub struct Agy {
    /// Its workspace is agy's own folder.
    pub base: Harness,
    pub binary: String,
    /// The hooks.json with the guard.
    pub guard: PathBuf,
    /// agy's settings, where it's told to trust its folder.
    pub settings: PathBuf,
}

/// Where and how a run goes: in [folder], for Saambha's [conversation], with [picks] and [options].
#[derive(Clone, Copy)]
struct Run<'a> {
    folder: &'a Path,
    conversation: &'a str,
    picks: &'a Picks,
    options: &'a Options,
}

/// The folder a run with options of its own runs in; it's gone, and no longer trusted, once dropped.
struct RunFolder<'a> {
    folder: tempfile::TempDir,
    settings: &'a Path,
}

impl Drop for RunFolder<'_> {
    fn drop(&mut self) {
        if let Err(why) = distrust(self.settings, self.folder.path()) {
            log::warn!("{why}");
        }
    }
}

impl Agy {
    /// Has agy trust [folder] and writes into it the prompt, guard and skills (as they are at that moment) for a run
    /// with [options], with the hooks and MCP servers they ask for: only once it runs, so an agy that's
    /// never used leaves no trace.
    fn prepare(&self, folder: &Path, options: &Options) -> Result<(), String> {
        std::fs::create_dir_all(folder).map_err(|e| format!("Can't make {}: {e}", folder.display()))?;
        trust(&self.settings, folder)?;
        let write = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().expect("a folder")).and_then(|_| std::fs::write(path, text))
                .map_err(|e| format!("can't write {}: {e}", path.display()))
        };
        if let Some(prompt) = self.base.prompt_for(options) {
            write(&folder.join("AGENTS.md"), &prompt)?;
        }
        let guard = std::fs::read_to_string(&self.guard).map_err(|e| format!("can't read {}: {e}", self.guard.display()))?;
        let limits = limits(folder, options);
        let hooks = match limits.as_object().is_some_and(|limits| limits.is_empty()) {
            true => guard,
            false => {
                let mut hooks: Value = serde_json::from_str(&guard).map_err(|e| format!("{} isn't JSON: {e}", self.guard.display()))?;
                hooks["saambha-run"] = limits;
                serde_json::to_string_pretty(&hooks).expect("hooks as JSON")
            }
        };
        write(&folder.join(".agents/hooks.json"), &hooks)?;
        if let Some(tools) = &options.tools {
            write(&folder.join(ALLOWED), &json!({"tools": tools, "servers": options.mcp_servers.keys().collect::<Vec<_>>()}).to_string())?;
        }
        if !options.mcp_servers.is_empty() {
            let plugin = folder.join(".agents/plugins/saambha-run");
            write(&plugin.join("plugin.json"), &json!({"name": "saambha-run"}).to_string())?;
            write(&plugin.join("mcp_config.json"), &mcp_config(&options.mcp_servers).to_string())?;
        }

        let skills = folder.join(".agents/skills");
        let _ = std::fs::remove_dir_all(&skills); // so a removed skill goes too; the folder is only ever these copies
        if options.raw {
            return Ok(());
        }
        for (name, folder) in self.base.skills_dir.iter().flat_map(crate::agent::SkillsDirs::skills) {
            if let Ok(text) = std::fs::read_to_string(folder.join("SKILL.md")) {
                write(&skills.join(name).join("SKILL.md"), &text)?;
            }
        }
        Ok(())
    }

    /// A folder of its own for a run with [options], beside agy's (outside any repo, as agy's is).
    fn run_folder(&self) -> Result<RunFolder<'_>, String> {
        let beside = self.base.workspace.parent().expect("agy's folder is in one");
        std::fs::create_dir_all(beside).map_err(|e| format!("Can't make {}: {e}", beside.display()))?;
        let folder = tempfile::Builder::new().prefix("agy-run-").tempdir_in(beside)
            .map_err(|e| format!("Can't make a folder for the run in {}: {e}", beside.display()))?;
        Ok(RunFolder { folder, settings: &self.settings })
    }

    /// Runs [text] in [conversation] with [options], in its own conversation of it unless they're ephemeral.
    async fn ask_locked(&self, conversation: &str, text: &str, options: &Options, on_event: EventHandler<'_>) -> Answer {
        let picks = self.base.picks_for(conversation, options);
        let own = match options.set().is_empty() {
            true => None,
            false => match self.run_folder() {
                Ok(own) => Some(own),
                Err(why) => return Answer::Error(why),
            },
        };
        let folder = own.as_ref().map_or(self.base.workspace.as_path(), |own| own.folder.path());
        if let Err(why) = self.prepare(folder, options) {
            log::error!("Can't set up agy's folder: {why}");
            return Answer::Error(why);
        }
        let how = Run { folder, conversation, picks: &picks, options };
        let session = if options.ephemeral { None } else { self.base.sessions.get(conversation) };
        let (how, retry) = (&how, session.is_some());
        self.base.resume_or_start(session, |session| async move {
            if retry && session.is_none() {
                let _ = std::fs::remove_file(folder.join(STOPPED)); // the failed run's
            }
            self.run(how, text, session.as_deref(), on_event).await
        }).await
    }

    /// The reply to [text] in [conversation], run in [folder] with [options] in agy's conversation
    /// [session] (None: a new one, which it's then carried on in unless they're ephemeral), or why it failed.
    async fn run(&self, how: &Run<'_>, text: &str, session: Option<&str>, on_event: EventHandler<'_>) -> Result<Answer, String> {
        let Run { folder, conversation, picks, options } = *how;
        let Picks { model, effort, .. } = picks.clone();
        let effort = if effort == "off" { "low".to_string() } else { effort }; // agy can't turn it off
        let mut cmd: Vec<String> = [
            // The prompt is on its stdin, as a stream-json event: an argument can only be so long. Only an
            // empty, attached -p reads it.
            &self.binary, "-p=",
            "--input-format", "stream-json",
            "--output-format", "stream-json",
            "--model", &model,
            "--effort", &effort,
            "--dangerously-skip-permissions", // nobody is there to ask; the guard still blocks what it should
        ].map(String::from).into();
        if let Some(session) = session {
            log::info!("Resuming conversation {session}");
            cmd.extend(["-r".to_string(), session.to_string()]);
        }

        let input = format!("{}\n", json!({"event": "user", "message": {"content": text}}));
        let (mut reply, mut said, mut error, mut succeeded) = (String::new(), String::new(), None::<String>, false);
        let mut context_used = None::<usize>;
        let started = std::time::Instant::now();
        let run = self.base.run_in(folder, &cmd, conversation, &input, &[], &mut |event: &Value| match event["event"].as_str() {
            Some("step_update") => {
                let update = &event["step_update"];
                if let Some(used) = step_context(update) {
                    context_used = Some(used);
                }
                match update["step_type"].as_str() {
                    Some("tool") if update["state"] == "ACTIVE" => {
                        let tool = &update["tool_info"];
                        on_event(Event::ToolUse(tool_step(tool["name"].as_str().unwrap_or("tool"), &tool["parameters"])));
                    }
                    Some("agent_response") => {
                        said.push_str(update["text_delta"].as_str().unwrap_or_default());
                        if update["state"] == "DONE" {
                            let words = std::mem::take(&mut said);
                            if !words.trim().is_empty() {
                                on_event(Event::Text(words.trim().to_string()));
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("result") => {
                let result = &event["result"];
                if result["status"] == "SUCCESS" {
                    succeeded = true;
                    reply = result["response"].as_str().unwrap_or_default().trim().to_string();
                    if let Some(id) = result["conversation_id"].as_str().filter(|_| !options.ephemeral) {
                        self.base.sessions.set(conversation, id);
                    }
                    on_event(Event::Usage(usage(result, started.elapsed().as_secs_f64())));
                } else {
                    error = result["error"].as_str().map(String::from);
                }
            }
            _ => {}
        }).await;
        if run.timed_out {
            return Ok(Answer::Error(TIMEOUT_REPLY.into()));
        }
        if let Some(max) = options.max_turns && stopped(folder) {
            log::info!("Stopped at the limit of {max} turns");
            return Ok(Answer::Saambha(format!("I stopped at the limit of {max} turns.")));
        }
        if succeeded && options.ephemeral && run.code == Some(0) {
            return Ok(Answer::Agent(reply));
        }
        if succeeded && run.code == Some(0) {
            if let Some(used) = context_used {
                self.base.sessions.save_context(conversation, Context { used, window: context_window(&model, used) });
            }
            return Ok(Answer::Agent(reply));
        }
        Err(error.unwrap_or_else(|| why_it_failed("agy", &run))) // e.g. not logged in: agy says why on stderr
    }
}

impl Assistant for Agy {
    fn knows(&self, conversation: &str) -> bool {
        self.base.knows(conversation)
    }

    fn ask_with<'a>(&'a self, conversation: &'a str, text: &'a str, options: &'a Options, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(self.base.one_at_a_time(conversation, self.ask_locked(conversation, text, options, on_event)))
    }

    fn check(&self, options: &Options) -> Result<(), String> {
        options.only(&["system_prompt", "raw", "history", "max_turns", "tools", "mcp_servers"])
    }

    fn branch<'a>(&'a self, _from: &'a str, _to: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { Err("agy can't copy a conversation".to_string()) })
    }

    fn compact<'a>(&'a self, conversation: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.base.one_at_a_time(conversation, async move {
            let session = self.base.sessions.get(conversation).ok_or("there's no conversation to compact")?;
            let picks = (self.base.picks)(conversation);
            let how = Run { folder: &self.base.workspace, conversation, picks: &picks, options: &PLAIN };
            self.run(&how, "/compact", Some(&session), &|_| {}).await.map(|_| ())
        }))
    }

    fn context(&self, conversation: &str) -> Option<Context> {
        self.base.sessions.context(conversation)
    }

    fn busy(&self) -> bool {
        self.base.busy()
    }
}

/// Tokens in the model's context after a finished step, if it reported usage.
fn step_context(update: &Value) -> Option<usize> {
    if update["state"] != "DONE" {
        return None;
    }
    let usage = &update["usage"];
    let tokens = |name: &str| usage[name].as_u64();
    let used = match update["step_type"].as_str() {
        Some("checkpoint") => tokens("output_tokens")?,
        _ => tokens("input_tokens")? + tokens("cache_read_tokens").unwrap_or(0),
    };
    Some(used as usize)
}

/// agy doesn't report its models' context windows; Gemini models have 1M, others 200K (1M past that).
fn context_window(model: &str, used: usize) -> usize {
    if model.to_ascii_lowercase().starts_with("gemini") || used > 200_000 { 1_000_000 } else { 200_000 }
}

/// An agy tool use as the chat lists it, named as the other harnesses' tools are.
fn tool_step(tool: &str, parameters: &Value) -> String {
    match tool {
        "run_command" => step("bash", &json!({"command": parameters["CommandLine"]})),
        "read_file" | "view_file" => step("read", &json!({"path": parameters["Path"].as_str().or(parameters["AbsolutePath"].as_str())})),
        _ => step(tool, parameters),
    }
}

/// What a run took, from its result; [seconds] is this run's own elapsed time (agy's
/// `duration_seconds` is cumulative since the conversation began).
fn usage(result: &Value, seconds: f64) -> Usage {
    let tokens = |name: &str| result["usage"][name].as_u64().unwrap_or(0);
    Usage {
        cost_usd: 0.0, // a subscription's, unpriced
        seconds,
        turns: result["num_turns"].as_u64().unwrap_or(0),
        input_tokens: tokens("input_tokens"),
        output_tokens: tokens("output_tokens"),
        cache_read_tokens: tokens("cache_read_tokens"),
        cache_write_tokens: 0,
    }
}

/// In a run's folder: the tools and MCP servers it may use, which its hook reads.
const ALLOWED: &str = ".agents/allowed.json";
/// In a run's folder: what its hook answered when it stopped the run at its turns, if it did.
const STOPPED: &str = ".agents/stopped";

/// The hooks that hold a run in [folder] to [options]' tools and turns, by event.
fn limits(folder: &Path, options: &Options) -> Value {
    let mut hooks = serde_json::Map::new();
    if options.tools.is_some() {
        // A tool of the run's MCP servers is named with its server's name.
        let check = r#"(.toolCall.name // "") as $t | if ($run[0].tools | index($t)) != null or any($run[0].servers[]; . as $s | $t | contains($s)) then empty else {decision: "deny", reason: ($t + " is not among this run's tools")} end"#;
        let command = format!("jq -c --slurpfile run {} {}", quoted(&folder.join(ALLOWED)), quoted(Path::new(check)));
        hooks.insert("PreToolUse".into(), json!([{"matcher": ".*", "hooks": [{"command": command}]}]));
    }
    if let Some(max) = options.max_turns {
        // What it answers with when it stops the run is kept, so the run's ending is known for what it is.
        let stop = format!(r#"if .invocationNum >= {max} then {{terminationBehavior: "terminate", injectSteps: [{{errorMessage: {{userMessage: "The run has had its {max} turns."}}}}]}} else empty end"#);
        let command = format!("jq -c {} | tee {}", quoted(Path::new(&stop)), quoted(&folder.join(STOPPED)));
        hooks.insert("PreInvocation".into(), json!([{"hooks": [{"command": command}]}]));
    }
    Value::Object(hooks)
}

/// Whether the run in [folder] was stopped at its turns.
fn stopped(folder: &Path) -> bool {
    std::fs::read_to_string(folder.join(STOPPED)).is_ok_and(|said| !said.trim().is_empty())
}

/// [text] quoted for the shell.
fn quoted(text: &Path) -> String {
    format!("'{}'", text.to_string_lossy().replace('\'', r"'\''"))
}

/// [servers] as an agy plugin's mcp_config.json has them.
fn mcp_config(servers: &BTreeMap<String, McpServer>) -> Value {
    let servers: serde_json::Map<String, Value> = servers.iter().map(|(name, server)| (name.clone(), match server {
        McpServer::Http { url, headers } => json!({"url": url, "headers": headers}),
        McpServer::Stdio { command, args, env } => json!({"command": command, "args": args, "env": env}),
    })).collect();
    json!({"mcpServers": servers})
}

/// Adds [folder] to the folders agy trusts in its settings at [path], keeping the rest.
fn trust(path: &Path, folder: &Path) -> Result<(), String> {
    let _held = SETTINGS.lock().unwrap();
    let mut settings: Value = std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(json!({}));
    let folder = json!(folder.to_string_lossy());
    let trusted = settings["trustedWorkspaces"].as_array().cloned().unwrap_or_default();
    if trusted.contains(&folder) {
        return Ok(());
    }
    settings["trustedWorkspaces"] = json!(trusted.into_iter().chain([folder.clone()]).collect::<Vec<_>>());
    std::fs::create_dir_all(path.parent().expect("agy's settings folder"))
        .and_then(|_| std::fs::write(path, serde_json::to_string_pretty(&settings).expect("agy's settings as JSON") + "\n"))
        .map_err(|e| format!("Can't have agy trust its folder in {}: {e}", path.display()))?;
    log::info!("agy trusts {folder}");
    Ok(())
}

/// Takes [folder] off the folders agy trusts in its settings at [path].
fn distrust(path: &Path, folder: &Path) -> Result<(), String> {
    let _held = SETTINGS.lock().unwrap();
    let Some(mut settings) = std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else { return Ok(()) };
    let folder = json!(folder.to_string_lossy());
    if let Some(trusted) = settings["trustedWorkspaces"].as_array_mut() {
        trusted.retain(|trusted| *trusted != folder);
    }
    std::fs::write(path, serde_json::to_string_pretty(&settings).expect("agy's settings as JSON") + "\n")
        .map_err(|e| format!("Can't have agy stop trusting {folder} in {}: {e}", path.display()))
}

#[cfg(test)]
mod tests;
