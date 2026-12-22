//! The Codex CLI harness: `codex exec --json` in the workspace, with a CODEX_HOME of its own.
//!
//! Codex reads its skills, login and settings from CODEX_HOME, so Saambha gives it its
//! own: before each command it writes there the system prompt and each skill's SKILL.md (copies,
//! so a removed skill goes too), and links the user's login (auth.json) into it. It's told to ignore the
//! user's config.toml, so none of their own setup (MCP servers, profiles) comes along.
//!
//! Forking and compaction use `codex app-server` in the same home and workspace.

pub(crate) mod app_server;
mod schema;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::BoxFuture;
use crate::agent::{Answer, Assistant, Context, Event, EventHandler, Harness, Options, TIMEOUT_REPLY, Usage, step, why_it_failed};
use crate::agent::preferences::Picks;
use app_server::AppServer;

/// The context window of a model models_cache.json doesn't list.
const DEFAULT_WINDOW: usize = 272_000;

const SCHEMA_INSTRUCTIONS: &str = "\n\nFor the strict output schema, use empty strings and arrays for omitted values, null for an absent reply or card check, and name/value pairs for fields. Files used by ref keep the original format.";

pub struct Codex {
    pub base: Harness,
    pub binary: String,
    /// Its CODEX_HOME.
    pub home: PathBuf,
    /// The user's own Codex folder (~/.codex), whose models_cache.json tells context windows if its home's doesn't.
    pub user_home: PathBuf,
    /// The login it links to, if it's given one.
    pub auth: Option<PathBuf>,
    /// The desktop speaks and draws structured replies. Named agents return plain text.
    pub structured_reply: bool,
}

impl Codex {
    fn instructions(&self) -> String {
        format!("model_instructions_file={}", self.home.join("system-prompt.md").display())
    }

    /// Writes the prompt and skills into its home, as they are now, and links its login.
    fn prepare(&self) -> Result<(), String> {
        let write = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().expect("a folder")).and_then(|_| std::fs::write(path, text))
                .map_err(|e| format!("can't write {}: {e}", path.display()))
        };
        let mut prompt = self.base.system_prompt();
        // Codex reads home instructions even with project docs disabled. Remove only a duplicate prompt.
        let agents = self.home.join("AGENTS.md");
        if !prompt.is_empty() && agents.symlink_metadata().is_ok_and(|m| m.is_file())
            && std::fs::read_to_string(&agents).is_ok_and(|text| text == prompt) {
            std::fs::remove_file(&agents).map_err(|e| format!("can't remove duplicate {}: {e}", agents.display()))?;
        }
        if self.structured_reply {
            prompt.push_str(SCHEMA_INSTRUCTIONS);
            write(&self.home.join("reply.json"), &schema::schema())?;
        }
        write(&self.home.join("system-prompt.md"), &prompt)?;
        if let Some(dirs) = &self.base.skills_dir {
            let skills = self.home.join("skills");
            let _ = std::fs::remove_dir_all(&skills); // the folder is only ever these copies
            for (name, folder) in dirs.skills() {
                if let Ok(text) = std::fs::read_to_string(folder.join("SKILL.md")) {
                    write(&skills.join(name).join("SKILL.md"), &text)?;
                }
            }
        }
        if let Some(auth) = self.auth.as_ref().filter(|auth| auth.exists()) {
            let link = self.home.join("auth.json");
            if std::fs::read_link(&link).ok().as_ref() != Some(auth) {
                let _ = std::fs::remove_file(&link);
                std::os::unix::fs::symlink(auth, &link).map_err(|e| format!("can't link {}: {e}", link.display()))?;
            }
        }
        Ok(())
    }

    /// Runs [text] in [conversation], in its thread of it.
    async fn ask_locked(&self, conversation: &str, text: &str, options: &Options, on_event: EventHandler<'_>) -> Answer {
        let picks = self.base.picks_for(conversation, options);
        if let Err(why) = self.prepare() {
            log::error!("Can't set up Codex's home: {why}");
            return Answer::Error(why);
        }
        let thread = self.base.sessions.get(conversation);
        let picks = &picks;
        self.base.resume_or_start(thread, |thread| async move {
            self.run(conversation, text, thread.as_deref(), picks, on_event).await
        }).await
    }

    /// The reply to [text] in [conversation], run in Codex's [thread] (None: a new one, which it's then
    /// carried on in), or why it failed.
    async fn run(&self, conversation: &str, text: &str, thread: Option<&str>, picks: &Picks, on_event: EventHandler<'_>) -> Result<Answer, String> {
        let Picks { model, effort, .. } = picks.clone();
        let effort = if effort == "off" { "low".to_string() } else { effort }; // Codex can't turn it off
        let mut cmd: Vec<String> = vec![self.binary.clone(), "exec".into()];
        if thread.is_some() {
            cmd.push("resume".into());
        }
        cmd.extend([
            "--json",
            "--skip-git-repo-check",
            "--ignore-user-config",
            "--dangerously-bypass-approvals-and-sandbox", // nobody is there to ask; an agent's own sandbox holds it
            "-c", &self.instructions(),
            "-m", &model,
            "-c", &format!("model_reasoning_effort={effort}"),
        ].map(String::from));
        if self.structured_reply {
            cmd.extend(["-c".into(), "project_doc_max_bytes=0".into(), "--output-schema".into(), self.home.join("reply.json").display().to_string()]);
        }
        if let Some(thread) = thread {
            log::info!("Resuming thread {thread}");
            cmd.push(thread.into());
        }
        cmd.push("-".into()); // the prompt is on its stdin: an argument can only be so long

        let (mut reply, mut said, mut error, mut used, mut succeeded) = (None::<String>, None::<String>, None::<String>, None::<usize>, false);
        let mut shown = HashSet::new();
        let before = thread.and_then(|thread| self.rollout(thread))
            .and_then(|path| Some((path.clone(), std::fs::metadata(path).ok()?.len())));
        let sessions = &self.base.sessions;
        let previous = thread.and_then(|id| sessions.totals(conversation, id)).or_else(|| {
            // Read the rollout before exec appends this turn’s totals.
            let rollout = std::fs::read_to_string(&before.as_ref()?.0).ok()?;
            rollout.lines().rev().find_map(|line| {
                let event: Value = serde_json::from_str(line).ok()?;
                totals(&event["payload"]["info"]["total_token_usage"])
            })
        }).unwrap_or_default();
        let started = std::time::Instant::now();
        let home = self.home.to_string_lossy().into_owned();
        let run = self.base.run(&cmd, conversation, text, &[("CODEX_HOME", &home)], &mut |event: &Value| {
            let item = &event["item"];
            match (event["type"].as_str(), item["type"].as_str()) {
                (Some("thread.started"), _) => {
                    if let Some(id) = event["thread_id"].as_str() {
                        self.base.sessions.set(conversation, id);
                    }
                }
                (Some("item.started" | "item.completed"), Some("command_execution")) => {
                    // each command once, as it starts (or finishes, if its start wasn't told)
                    if shown.insert(item["id"].as_str().unwrap_or_default().to_string()) {
                        on_event(Event::ToolUse(step("bash", &json!({"command": item["command"]}))));
                    }
                }
                (Some("item.completed"), Some("agent_message")) => {
                    let words = item["text"].as_str().unwrap_or_default().trim().to_string();
                    if item["phase"] == "final_answer" {
                        reply = Some(words);
                    } else if !words.is_empty() {
                        on_event(Event::Text(words.clone()));
                        said = Some(words);
                    }
                }
                (Some("turn.completed"), _) => {
                    succeeded = true;
                    if let Some(total) = totals(&event["usage"]) {
                        let id = sessions.get(conversation);
                        if let Some(id) = &id {
                            sessions.save_totals(conversation, id, &total);
                        }
                        let baseline = (thread == id.as_deref()).then_some(&previous);
                        let usage = turn_usage(total, baseline, started.elapsed().as_secs_f64());
                        used = Some((usage.input_tokens + usage.cache_read_tokens) as usize);
                        on_event(Event::Usage(usage));
                    }
                }
                (Some("turn.failed"), _) => error = event["error"]["message"].as_str().map(String::from),
                (Some("error"), _) => error = error.take().or(event["message"].as_str().map(String::from)),
                _ => {}
            }
        }).await;
        if run.timed_out {
            return Ok(Answer::Error(TIMEOUT_REPLY.into()));
        }
        if succeeded && run.code == Some(0) {
            if let Some(used) = used && let Some(thread) = self.base.sessions.get(conversation) {
                self.base.sessions.save_context(conversation, self.turn_context(&thread, before.as_ref(), used, &model));
            }
            let text = reply.or(said).unwrap_or_default();
            return Ok(Answer::Agent(if self.structured_reply { schema::reply(text) } else { text }));
        }
        Err(error.unwrap_or_else(|| why_it_failed("codex", &run))) // e.g. not logged in
    }

    async fn app_server(&self, conversation: &str) -> Result<AppServer, String> {
        self.prepare()?;
        let home = self.home.to_string_lossy().into_owned();
        let mut cmd = vec![self.binary.clone(), "app-server".into(), "-c".into(), self.instructions()];
        if self.structured_reply {
            cmd.extend(["-c".into(), "project_doc_max_bytes=0".into()]);
        }
        let child = self.base.spawn(&cmd, conversation, &[("CODEX_HOME", &home)]).map_err(|e| format!("can't run {}: {e}", self.binary))?;
        AppServer::start(child).await
    }

    fn thread_params(&self, thread: &str, model: &str) -> Value {
        json!({
            "threadId": thread,
            "model": model,
            "cwd": self.base.workspace,
            "approvalPolicy": "never",
            "sandbox": "danger-full-access", // as exec runs: an agent's own sandbox holds it
        })
    }

    async fn fork_thread(&self, from: &str, to: &str) -> Result<(), String> {
        let sessions = &self.base.sessions;
        let thread = sessions.get(from).ok_or("there's no thread to fork")?;
        let model = (self.base.picks)(from).model;
        let mut server = self.app_server(to).await?;
        let result = server.request("thread/fork", self.thread_params(&thread, &model)).await?;
        let fork = result["thread"]["id"].as_str().filter(|id| !id.is_empty() && *id != thread)
            .ok_or("Codex didn't return a new thread")?;
        sessions.fork(from, &thread, to, fork)?;
        if let Some(context) = self.context(from) {
            self.base.sessions.save_context(to, context);
        }
        Ok(())
    }

    /// Compacts [thread], [conversation]'s, with [model] through Codex's app server, and keeps the context
    /// it reports after (else the last known one). Fails unless the compacting turn completes.
    async fn compact_thread(&self, conversation: &str, thread: &str, model: &str) -> Result<(), String> {
        let mut server = self.app_server(conversation).await?;
        log::info!("Compacting thread {thread}");
        server.request("thread/resume", self.thread_params(thread, model)).await?;
        server.request("thread/compact/start", json!({"threadId": thread})).await?;
        // Resuming replays earlier turns' usage: only the compacting turn's counts.
        let (mut turn, mut context, mut cumulative) = (None::<String>, None, None);
        loop {
            let (method, params) = server.notification().await?;
            if params["threadId"] != thread {
                continue;
            }
            let id = params["turn"]["id"].as_str().or(params["turnId"].as_str()).map(String::from);
            match method.as_str() {
                "turn/started" => turn = turn.or(id),
                "thread/tokenUsage/updated" if turn.is_some() && id == turn => {
                    let usage = &params["tokenUsage"];
                    cumulative = totals(&usage["total"]).or(cumulative);
                    if let Some(used) = last_request_size(&usage["last"]) {
                        let window = usage["modelContextWindow"].as_u64().filter(|&n| n > 0)
                            .map_or_else(|| self.context_window(model), |n| n as usize);
                        context = Some(Context { used, window });
                    }
                }
                "turn/completed" if turn.is_some() && id == turn => {
                    let turn = &params["turn"];
                    if turn["status"] != "completed" {
                        return Err(turn["error"]["message"].as_str().map_or_else(|| format!("compaction ended {}", turn["status"]), String::from));
                    }
                    if let Some(total) = cumulative {
                        self.base.sessions.save_totals(conversation, thread, &total);
                    }
                    if let Some(context) = context {
                        self.base.sessions.save_context(conversation, context);
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
    }

    /// The rollout Codex keeps [thread] in, if it has one yet.
    fn rollout(&self, thread: &str) -> Option<PathBuf> {
        fn entries(dir: PathBuf) -> impl Iterator<Item = PathBuf> {
            std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path())
        }

        let suffix = format!("-{thread}.jsonl");
        let days = entries(self.home.join("sessions")).flat_map(entries).flat_map(entries);
        days.flat_map(entries).find(|path| path.file_name().is_some_and(|name| name.as_encoded_bytes().ends_with(suffix.as_bytes())))
    }

    /// The context [thread]'s current turn left, which used [combined] input tokens in all: its last
    /// request's input, which only the rollout reports, read from past [before] (where the rollout ended
    /// before the turn), so an earlier turn's is never taken for it; else, [combined], however far past
    /// the window.
    fn turn_context(&self, thread: &str, before: Option<&(PathBuf, u64)>, combined: usize, model: &str) -> Context {
        use std::io::{Read, Seek, SeekFrom};

        let mut turn = String::new();
        if let Some(path) = self.rollout(thread) && let Ok(mut file) = std::fs::File::open(&path) {
            let from = before.filter(|(before, _)| *before == path).map_or(0, |(_, len)| *len);
            if file.seek(SeekFrom::Start(from)).and_then(|_| file.read_to_string(&mut turn)).is_err() {
                turn.clear();
            }
        }
        let counts: Vec<Value> = turn.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|event| event["type"] == "event_msg" && event["payload"]["type"] == "token_count")
            .map(|event| event["payload"]["info"].clone()).collect();
        let used = counts.iter().rev().find_map(|info| info["last_token_usage"]["input_tokens"].as_u64().filter(|&n| n > 0));
        let window = counts.iter().rev().find_map(|info| info["model_context_window"].as_u64().filter(|&n| n > 0));
        Context {
            used: used.map_or(combined, |n| n as usize),
            window: window.map_or_else(|| self.context_window(model), |n| n as usize),
        }
    }

    /// [model]'s context window, as models_cache.json in its home, else the user's, lists it.
    fn context_window(&self, model: &str) -> usize {
        [&self.home, &self.user_home].into_iter().find_map(|folder| {
            let cache: Value = serde_json::from_str(&std::fs::read_to_string(folder.join("models_cache.json")).ok()?).ok()?;
            cache["models"].as_array()?.iter().find(|m| m["slug"] == model)?["context_window"].as_u64()
        }).map_or(DEFAULT_WINDOW, |window| window as usize)
    }
}

impl Assistant for Codex {
    fn knows(&self, conversation: &str) -> bool {
        self.base.knows(conversation)
    }

    fn ask_with<'a>(&'a self, conversation: &'a str, text: &'a str, options: &'a Options, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(self.base.one_at_a_time(conversation, self.ask_locked(conversation, text, options, on_event)))
    }

    fn branch<'a>(&'a self, from: &'a str, to: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.base.one_at_a_time(from, async move {
            tokio::time::timeout(self.base.timeout, self.fork_thread(from, to)).await
                .unwrap_or_else(|_| Err(format!("fork took over {}s", self.base.timeout.as_secs())))
        }))
    }

    fn compact<'a>(&'a self, conversation: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.base.one_at_a_time(conversation, async move {
            let thread = self.base.sessions.get(conversation).ok_or("there's no conversation to compact")?;
            let model = (self.base.picks)(conversation).model;
            tokio::time::timeout(self.base.timeout, self.compact_thread(conversation, &thread, &model)).await
                .unwrap_or_else(|_| Err(format!("compaction took over {}s", self.base.timeout.as_secs())))
        }))
    }

    fn context(&self, conversation: &str) -> Option<Context> {
        self.base.sessions.context(conversation)
    }

    fn busy(&self) -> bool {
        self.base.busy()
    }
}

/// The size of a turn's [last] request: its input, or once compacted (which reports none), its total.
fn last_request_size(last: &Value) -> Option<usize> {
    let positive = |name: &str| last[name].as_u64().filter(|&n| n > 0);
    positive("inputTokens").or_else(|| positive("totalTokens")).map(|n| n as usize)
}

/// Codex counts cached input in both fields. Exec and rollouts use snake case, app-server uses camel case.
fn totals(usage: &Value) -> Option<Usage> {
    let tokens = |name: &str, camel: &str| usage[name].as_u64().or_else(|| usage[camel].as_u64());
    Some(Usage {
        input_tokens: tokens("input_tokens", "inputTokens")?,
        output_tokens: tokens("output_tokens", "outputTokens").unwrap_or_default(),
        cache_read_tokens: tokens("cached_input_tokens", "cachedInputTokens").unwrap_or_default(),
        cache_write_tokens: tokens("cache_write_input_tokens", "cacheWriteInputTokens").unwrap_or_default(),
        ..Usage::default()
    })
}

fn turn_usage(mut total: Usage, previous: Option<&Usage>, seconds: f64) -> Usage {
    if let Some(old) = previous.filter(|old| old.input_tokens <= total.input_tokens) {
        total.input_tokens -= old.input_tokens;
        total.output_tokens = total.output_tokens.saturating_sub(old.output_tokens);
        total.cache_read_tokens = total.cache_read_tokens.saturating_sub(old.cache_read_tokens);
        total.cache_write_tokens = total.cache_write_tokens.saturating_sub(old.cache_write_tokens);
    }
    total.input_tokens = total.input_tokens.saturating_sub(total.cache_read_tokens);
    Usage { turns: 1, seconds, ..total }
}

#[cfg(test)]
mod tests;
