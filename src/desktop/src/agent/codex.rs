//! The Codex CLI harness: `codex app-server` in the workspace, with a CODEX_HOME of its own.
//!
//! Codex reads its skills, login and settings from CODEX_HOME, so Saambha gives it its
//! own: before each command it writes there the system prompt and each skill's SKILL.md (copies,
//! so a removed skill goes too), and links the user's login (auth.json) into it.

pub(crate) mod app_server;
mod schema;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::BoxFuture;
use crate::agent::{Answer, Assistant, Context, Event, EventHandler, Harness, Options, TIMEOUT_REPLY, Usage, step};
use crate::agent::preferences::Picks;
use crate::agent::sessions::Sessions;
use crate::agent::steering::Steering;
use app_server::AppServer;

/// The context window of a model models_cache.json doesn't list.
const DEFAULT_WINDOW: usize = 272_000;

/// How long a thread just forked has to report what it has used, which it does at once if at all.
const FORK_USAGE_WAIT: Duration = Duration::from_secs(2);

const SCHEMA_INSTRUCTIONS: &str = "\n\nFor the strict output schema, use null for omitted values where it's allowed, else empty strings and arrays, and name/value pairs for fields. In a flat reply, null in an entry that fills a stub keeps what the stub has. Files used by ref keep the original format.";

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
    /// Whether it can run commands and change files.
    pub tools: bool,
}

impl Codex {
    /// This Codex for one run on its own, its home and sessions in [dir]: told only [prompt], with no tools or skills.
    fn alone(&self, dir: &Path, prompt: &str) -> std::io::Result<Codex> {
        let system_prompt_file = dir.join("prompt.md");
        std::fs::write(&system_prompt_file, prompt)?;
        Ok(Codex {
            base: Harness {
                name: self.base.name,
                workspace: self.base.workspace.clone(),
                system_prompt_file,
                default_prompt: None,
                prompt_vars: Vec::new(),
                skills_dir: None,
                picks: self.base.picks.clone(),
                sessions: Sessions::new(dir.join("sessions")),
                timeout: self.base.timeout,
                sandbox: self.base.sandbox.clone(),
                locks: Default::default(),
            },
            binary: self.binary.clone(),
            home: dir.join("home"),
            user_home: self.user_home.clone(),
            auth: self.auth.clone(),
            structured_reply: false,
            tools: false,
        })
    }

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
    async fn ask_locked(&self, conversation: &str, text: &str, options: &Options, steering: &Steering, on_event: EventHandler<'_>) -> Answer {
        let picks = self.base.picks_for(conversation, options);
        let thread = self.base.sessions.get(conversation);
        let picks = &picks;
        let taken = steering.taken();
        self.base.resume_or_start(thread, |thread| async move {
            tokio::time::timeout(self.base.timeout, self.run(conversation, &steering.with_taken(text, taken), thread.as_deref(), picks, steering, on_event)).await
                .unwrap_or_else(|_| Ok(Answer::Error(TIMEOUT_REPLY.into())))
        }).await
    }

    /// The reply to [text] in [conversation], run in Codex's [thread] (None: a new one, which it's then
    /// carried on in), or why it failed. What [steering] gives it goes to the turn while a tool runs, for
    /// Codex to pass on after it: any other time, the turn may already be at its reply.
    async fn run(&self, conversation: &str, text: &str, thread: Option<&str>, picks: &Picks, steering: &Steering, on_event: EventHandler<'_>) -> Result<Answer, String> {
        let Picks { model, effort, .. } = picks.clone();
        let effort = if effort == "off" { "low".to_string() } else { effort }; // Codex can't turn it off
        let before = thread.and_then(|thread| self.rollout(thread))
            .and_then(|path| Some((path.clone(), std::fs::metadata(path).ok()?.len())));
        let sessions = &self.base.sessions;
        let previous = thread.and_then(|id| sessions.totals(conversation, id)).or_else(|| {
            // Read the rollout before Codex appends this turn’s totals.
            super::transcript::latest(&before.as_ref()?.0, |line| {
                let event: Value = serde_json::from_str(line).ok()?;
                totals(&event["payload"]["info"]["total_token_usage"])
            })
        }).unwrap_or_default();
        let started = std::time::Instant::now();
        let mut server = self.app_server(conversation).await?;
        let method = if thread.is_some() { "thread/resume" } else { "thread/start" };
        let result = server.request(method, self.thread_params(thread, &model)).await?;
        let id = result["thread"]["id"].as_str().filter(|s| !s.is_empty()).ok_or("Codex returned no thread")?;
        sessions.set(conversation, id);
        let mut params = json!({
            "threadId": id, "input": [{"type":"text", "text":text}], "model":model, "effort":effort,
            "cwd":self.base.workspace, "approvalPolicy":"never", "sandboxPolicy":{"type": if self.tools { "dangerFullAccess" } else { "readOnly" }}
        });
        if self.structured_reply {
            params["outputSchema"] = schema::schema();
        }
        let result = server.request("turn/start", params).await?;
        let turn = result["turn"]["id"].as_str().ok_or("Codex returned no turn")?;
        let mut shown = HashSet::new();
        let mut streaming = None;
        let (mut reply, mut said, mut cumulative, mut size, mut window) = (None, None, None, None, None);
        let (mut tools, mut refused) = (HashSet::new(), false);
        loop {
            let (method, p) = tokio::select! {
                text = steering.given(steering.taken()), if !tools.is_empty() && !refused => {
                    let params = json!({"threadId": id, "expectedTurnId": turn, "input": [{"type": "text", "text": text}]});
                    match server.request("turn/steer", params).await {
                        Ok(_) => { steering.take(); }
                        Err(why) => {
                            log::warn!("Codex takes no more messages in this turn: {why}");
                            refused = true;
                        }
                    }
                    continue;
                }
                notification = server.turn_notification(id, turn) => notification?,
            };
            let item = &p["item"];
            if !matches!(item["type"].as_str(), None | Some("agentMessage" | "reasoning" | "userMessage")) {
                match method.as_str() {
                    "item/started" => { tools.insert(item["id"].to_string()); }
                    "item/completed" => { tools.remove(&item["id"].to_string()); }
                    _ => {}
                }
            }
            match (method.as_str(), item["type"].as_str()) {
                ("item/agentMessage/delta", _) => {
                    if let Some(text) = p["delta"].as_str().filter(|s| !s.is_empty()) {
                        let start = streaming.as_ref() != Some(&p["itemId"]);
                        streaming = Some(p["itemId"].clone());
                        on_event(Event::Delta { start, text: text.into() });
                    }
                }
                ("item/started" | "item/completed", Some("commandExecution")) => {
                    if shown.insert(item["id"].as_str().unwrap_or_default().to_string()) {
                        on_event(Event::ToolUse(step("bash", &json!({"command": item["command"]}))));
                    }
                }
                ("item/completed", Some("agentMessage")) => {
                    let words = item["text"].as_str().unwrap_or_default().trim().to_string();
                    if item["phase"] == "final_answer" {
                        reply = Some(words);
                    } else if !words.is_empty() {
                        on_event(Event::Text(words.clone()));
                        said = Some(words);
                    }
                }
                ("thread/tokenUsage/updated", _) => {
                    let usage = &p["tokenUsage"];
                    cumulative = totals(&usage["total"]).or(cumulative);
                    size = usage["last"]["inputTokens"].as_u64().filter(|&n| n > 0).or(size);
                    window = usage["modelContextWindow"].as_u64().filter(|&n| n > 0).or(window);
                }
                ("turn/completed", _) => {
                    if p["turn"]["status"] != "completed" {
                        return Err(p["turn"]["error"]["message"].as_str().unwrap_or("Codex turn failed").into());
                    }
                    break;
                }
                _ => {}
            }
        }
        on_event(Event::Point(turn.into()));
        let mut combined = 0;
        if let Some(total) = cumulative {
            sessions.save_totals(conversation, id, &total);
            let usage = turn_usage(total, (thread == Some(id)).then_some(&previous), started.elapsed().as_secs_f64());
            combined = (usage.input_tokens + usage.cache_read_tokens) as usize;
            on_event(Event::Usage(usage));
        }
        if size.is_some() || combined > 0 {
            let mut context = self.turn_context(id, before.as_ref(), combined, &model);
            if let Some(n) = size { context.used = n as usize; }
            if let Some(n) = window { context.window = n as usize; }
            sessions.save_context(conversation, context);
        }
        let text = reply.or(said).unwrap_or_default();
        Ok(Answer::Agent(if self.structured_reply { schema::reply(text) } else { text }))
    }

    async fn app_server(&self, conversation: &str) -> Result<AppServer, String> {
        self.prepare()?;
        let home = self.home.to_string_lossy().into_owned();
        let mut cmd = vec![self.binary.clone(), "app-server".into(), "-c".into(), self.instructions()];
        if self.structured_reply || !self.tools {
            cmd.extend(["-c".into(), "project_doc_max_bytes=0".into()]);
        }
        if !self.tools {
            cmd.extend(["-c", "features.shell_tool=false", "-c", "features.unified_exec=false"].map(String::from));
        }
        let child = self.base.spawn(&cmd, conversation, &[("CODEX_HOME", &home)]).map_err(|e| format!("can't run {}: {e}", self.binary))?;
        AppServer::start(child).await
    }

    fn thread_params(&self, thread: Option<&str>, model: &str) -> Value {
        let mut params = json!({
            "model": model,
            "cwd": self.base.workspace,
            "approvalPolicy": "never",
            "sandbox": if self.tools { "danger-full-access" } else { "read-only" }, // an agent's own sandbox holds it
        });
        if let Some(id) = thread { params["threadId"] = json!(id); }
        params
    }

    /// Forks the thread of [from] for [to]: up to the turn [at], if it's given.
    async fn fork_thread(&self, from: &str, to: &str, at: Option<&str>) -> Result<(), String> {
        let sessions = &self.base.sessions;
        let thread = sessions.get(from).ok_or("there's no thread to fork")?;
        let model = (self.base.picks)(from).model;
        let mut server = self.app_server(to).await?;
        let mut params = self.thread_params(Some(&thread), &model);
        if let Some(at) = at { params["lastTurnId"] = json!(at); }
        let result = server.request("thread/fork", params).await?;
        let fork = result["thread"]["id"].as_str().filter(|id| !id.is_empty() && *id != thread)
            .ok_or("Codex didn't return a new thread")?;
        if at.is_some() {
            sessions.write(to, fork)?;
            match tokio::time::timeout(FORK_USAGE_WAIT, server.thread_usage(fork)).await {
                Ok(Ok(usage)) => self.keep_usage(to, fork, &usage, &model),
                _ => log::warn!("Codex didn't tell what the fork {fork} has used"),
            }
            return Ok(());
        }
        sessions.fork(from, &thread, to, fork)?;
        if let Some(context) = self.context(from) {
            self.base.sessions.save_context(to, context);
        }
        Ok(())
    }

    /// Keeps the [usage] Codex reports of [thread], [conversation]'s, which runs [model]: its totals and context.
    fn keep_usage(&self, conversation: &str, thread: &str, usage: &Value, model: &str) {
        if let Some(total) = totals(&usage["total"]) {
            self.base.sessions.save_totals(conversation, thread, &total);
        }
        if let Some(used) = last_request_size(&usage["last"]) {
            let window = usage["modelContextWindow"].as_u64().filter(|&n| n > 0).map_or_else(|| self.context_window(model), |n| n as usize);
            self.base.sessions.save_context(conversation, Context { used, window });
        }
    }

    /// Compacts [thread], [conversation]'s, with [model] through Codex's app server, and keeps the context
    /// it reports after (else the last known one). Fails unless the compacting turn completes.
    async fn compact_thread(&self, conversation: &str, thread: &str, model: &str) -> Result<(), String> {
        let mut server = self.app_server(conversation).await?;
        log::info!("Compacting thread {thread}");
        server.request("thread/resume", self.thread_params(Some(thread), model)).await?;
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
    /// request's input, read from past [before] (where the rollout ended
    /// before the turn), so an earlier turn's is never taken for it; else, [combined], however far past
    /// the window.
    fn turn_context(&self, thread: &str, before: Option<&(PathBuf, u64)>, combined: usize, model: &str) -> Context {
        use std::io::{BufRead, BufReader, Seek, SeekFrom};

        let (used, window) = self.rollout(thread).and_then(|path| {
            let mut file = std::fs::File::open(&path).ok()?;
            let from = before.filter(|(before, _)| *before == path).map_or(0, |(_, len)| *len);
            file.seek(SeekFrom::Start(from)).ok()?;
            let (mut used, mut window) = (None, None);
            for line in BufReader::new(file).lines() {
                let Ok(event) = serde_json::from_str::<Value>(&line.ok()?) else { continue };
                if event["type"] == "event_msg" && event["payload"]["type"] == "token_count" {
                    let info = &event["payload"]["info"];
                    used = info["last_token_usage"]["input_tokens"].as_u64().filter(|&n| n > 0).or(used);
                    window = info["model_context_window"].as_u64().filter(|&n| n > 0).or(window);
                }
            }
            Some((used, window))
        }).unwrap_or_default();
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

    fn ask_with<'a>(&'a self, conversation: &'a str, text: &'a str, options: &'a Options, steering: &'a Steering, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(self.base.one_at_a_time(conversation, self.ask_locked(conversation, text, options, steering, on_event)))
    }

    fn steerable(&self) -> bool {
        true
    }

    fn ask_alone<'a>(&'a self, id: &'a str, prompt: &'a str, text: &'a str, picks: Picks) -> BoxFuture<'a, Answer> {
        Box::pin(async move {
            let made = tempfile::tempdir().and_then(|dir| Ok((self.alone(dir.path(), prompt)?, dir)));
            match made {
                Ok((codex, _dir)) => codex.ask_with(id, text, &Options { picks: Some(picks), ..Options::default() }, &Steering::default(), &|_| {}).await,
                Err(e) => Answer::Error(format!("can't set Codex up: {e}")),
            }
        })
    }

    fn branch<'a>(&'a self, from: &'a str, to: &'a str, at: Option<&'a str>) -> BoxFuture<'a, Result<(), String>> {
        let fork = async move {
            tokio::time::timeout(self.base.timeout, self.fork_thread(from, to, at)).await
                .unwrap_or_else(|_| Err(format!("fork took over {}s", self.base.timeout.as_secs())))
        };
        // A run going on is past the point, so there's no waiting for it.
        if at.is_some() { Box::pin(fork) } else { Box::pin(self.base.one_at_a_time(from, fork)) }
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

/// Codex counts cached input in both fields. Rollouts use snake case, app-server uses camel case.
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
mod tests {
    use std::sync::Mutex;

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
            tools: true,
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
        let [_, _, Event::Delta { start: true, .. }, Event::Point(_), Event::Usage(got)] = &events[..] else { panic!("expected one step, commentary and usage: {events:?}") };
        assert_eq!(Usage { seconds: 0.0, ..got.clone() },
            Usage { turns: 1, input_tokens: 10, output_tokens: 20, cache_read_tokens: 3000, cache_write_tokens: 5, ..Usage::default() });
    }

    // CHAT-39
    #[tokio::test]
    async fn a_message_given_as_a_command_runs_is_answered_with_the_first() {
        let fakes = Fakes::default();
        let (codex, steering) = (codex(&fakes), Steering::default());
        std::fs::write(fakes.workspace.join("codex_tool"), "").unwrap();
        steering.give("and tea");

        let (reply, ()) = tokio::join!(codex.ask_with("c1", "make coffee", &crate::agent::PLAIN, &steering, &|_| {}), fakes.end_tool_once_given("codex_tool", "codex_rpc.jsonl", "and tea"));

        assert_eq!(reply, Answer::Agent(r#"{"say":"You said: make coffee\nand tea"}"#.into()));
        assert_eq!(steering.taken(), 1);
        let steer = &rpc(&fakes)[4];
        assert_eq!((&steer["method"], &steer["params"]),
                   (&json!("turn/steer"), &json!({"threadId": "thread-1", "expectedTurnId": "turn-1", "input": [{"type": "text", "text": "and tea"}]})));
    }

    // CHAT-18
    #[tokio::test]
    async fn runs_app_server_with_the_model_effort_and_none_of_the_users_config_the_prompt_on_stdin() {
        let fakes = Fakes::default();
        let text = "x".repeat(330_000); // past the longest argument a program can be given

        let (reply, _) = ask(&codex(&fakes), "c1", &text).await;

        assert_eq!(reply, Answer::Agent(json!({"say": format!("You said: {text}")}).to_string()));
        let [call] = fakes.calls("codex").try_into().unwrap();
        let messages = rpc(&fakes);
        let thread = &messages[2]["params"];
        assert_eq!(thread["approvalPolicy"], "never");
        assert_eq!(thread["sandbox"], "danger-full-access");
        let turn = &messages[3]["params"];
        assert_eq!(turn["approvalPolicy"], "never");
        assert_eq!(turn["sandboxPolicy"], json!({"type": "dangerFullAccess"}));
        assert_eq!(turn["model"], "gpt-test");
        assert_eq!(turn["effort"], "low");
        assert_eq!(turn["outputSchema"], schema::schema());
        assert_eq!(turn["input"][0]["text"], text);
        assert_eq!((call.cwd, call.conversation.as_str()), (fakes.workspace.clone(), "c1"));
        assert_eq!(PathBuf::from(&call.codex_home), fakes.dir.path().join("codex-home"));
    }

    // CHAT-13
    #[tokio::test]
    async fn asked_alone_it_has_only_the_prompt_given_no_tools_and_keeps_nothing() {
        let fakes = Fakes::default();
        std::fs::write(fakes.workspace.join("codex_reply"), r#"{"say":"ignored"}"#).unwrap();
        let codex = codex(&fakes);
        let picks = Picks { harness: "codex".into(), model: "gpt-title".into(), effort: "off".into() };

        let reply = codex.ask_alone("c1-title", "Give a title.", "play music", picks).await;

        assert_eq!(reply, Answer::Agent(r#"{"say":"ignored"}"#.into()));
        let [call] = fakes.calls("codex").try_into().unwrap();
        assert!(["project_doc_max_bytes=0", "features.shell_tool=false", "features.unified_exec=false"].iter().all(|set| call.args.iter().any(|a| a == set)));
        assert!(!Path::new(&call.codex_home).exists() && !codex.home.exists());
        let messages = rpc(&fakes);
        assert_eq!((&messages[2]["method"], &messages[2]["params"]["sandbox"]), (&json!("thread/start"), &json!("read-only")));
        let turn = &messages[3]["params"];
        assert_eq!((&turn["model"], &turn["input"][0]["text"]), (&json!("gpt-title"), &json!("play music")));
        assert_eq!((&turn["sandboxPolicy"]["type"], turn.get("outputSchema")), (&json!("readOnly"), None));
        assert!(!codex.knows("c1-title"));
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

        assert!(rpc(&fakes)[3]["params"].get("outputSchema").is_none());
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
        }
        let messages = rpc(&fakes);
        assert_eq!(messages[6]["method"], "thread/resume");
        assert_eq!(messages[6]["params"]["threadId"], "thread-1");
        assert_eq!(messages[10]["method"], "thread/start");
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

    #[test]
    fn last_positive_request_and_window_can_come_from_different_counts() {
        let fakes = Fakes::default();
        let agent = codex(&fakes);
        let last = token_count(Some(0)).replace("2000", "4000");
        with_rollout(&agent, &format!("{}not json\n{}", token_count(Some(700)), last.trim_end()));

        assert_eq!(agent.turn_context("thread-1", None, 900, "gpt-test"), Context { used: 700, window: 4000 });
    }

    // CHAT-3
    #[tokio::test]
    async fn server_reports_the_last_request_without_a_rollout() {
        let fakes = Fakes::default();
        fakes.set_mode("codex", "last-request");
        ask(&codex(&fakes), "c1", "hi").await;
        assert_eq!(codex(&fakes).context("c1"), Some(Context { used: 700, window: 2000 }));
    }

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

    // CHAT-4, CHAT-18, CHAT-27
    #[tokio::test]
    async fn compacting_resumes_the_same_thread_sized_by_its_compacting_turn_alone_which_the_next_turn_excludes() {
        // The fake replays an earlier turn's 1800 and another thread's 5 first, and reports 99999 in all.
        for (mode, size, why) in [("", 1200, "no input: the turn's own total"), ("compact-input", 900, "its input"),
                                  ("compact-no-usage", 3010, "no fresh size: the last known")] {
            let fakes = Fakes::default();
            assert!(codex(&fakes).compact("c1").await.is_err(), "nothing to compact yet");

            let (agent, compacted) = compacted(&fakes, mode).await;

            compacted.unwrap();
            let window = if mode == "compact-no-usage" { DEFAULT_WINDOW } else { 2000 };
            assert_eq!(codex(&fakes).context("c1"), Some(Context { used: size, window }), "{why}");
            if !mode.is_empty() {
                continue;
            }

            let call = fakes.calls("codex").pop().unwrap();
            assert_eq!(call.args, ["app-server", "-c", &agent.instructions(), "-c", "project_doc_max_bytes=0"]);
            assert_eq!((call.cwd, call.conversation.as_str()), (fakes.workspace.clone(), "c1"));
            assert_eq!(PathBuf::from(&call.codex_home), agent.home);
            let rpc = &rpc(&fakes)[4..];
            let methods: Vec<_> = rpc.iter().map(|m| m["method"].as_str().unwrap()).collect();
            assert_eq!(methods, ["initialize", "initialized", "thread/resume", "thread/compact/start"]);
            assert_eq!((&rpc[2]["params"]["threadId"], &rpc[2]["params"]["model"]), (&json!("thread-1"), &json!("gpt-test")));
            assert_eq!(rpc[3]["params"], json!({"threadId": "thread-1"}));
            assert_eq!(agent.base.sessions.get("c1").as_deref(), Some("thread-1"));

            std::fs::write(fakes.workspace.join("codex_usage"), r#"{"input_tokens":100100,"cached_input_tokens":90}"#).unwrap();
            let (_, events) = ask(&agent, "c1", "hi").await;
            assert!(matches!(events.last(), Some(Event::Usage(Usage { input_tokens: 11, cache_read_tokens: 90, .. }))));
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
        base.timeout = Duration::from_secs(2);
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
        agent.branch("c1", "c2", None).await.unwrap();

        let messages = rpc(&fakes);
        assert_eq!(messages[6]["method"], "thread/fork");
        assert_eq!(messages[6]["params"]["threadId"], "thread-1");
        assert_eq!(agent.context("c2"), agent.context("c1"));
        let restarted = codex(&fakes);
        std::fs::write(fakes.workspace.join("codex_usage"), r#"{"input_tokens":3060,"cached_input_tokens":3040,"output_tokens":27,"cache_write_input_tokens":9}"#).unwrap();
        for (conversation, expected) in [("c2", "thread-1-fork"), ("c1", "thread-1")] {
            let (_, events) = ask(&restarted, conversation, "next").await;

            assert_eq!(rpc(&fakes).last().unwrap()["params"]["threadId"], expected);
            let Some(Event::Usage(used)) = events.last() else { panic!("{events:?}") };
            assert_eq!(Usage { seconds: 0.0, ..used.clone() },
                Usage { turns: 1, input_tokens: 10, output_tokens: 7, cache_read_tokens: 40, cache_write_tokens: 4, ..Usage::default() });
            assert_eq!(restarted.context(conversation).unwrap().used, 50);
        }
    }

    // CHAT-42, CHAT-27
    #[tokio::test]
    async fn a_fork_cut_at_a_reply_knows_what_was_said_up_to_there_and_counts_its_usage_from_there() {
        let fakes = Fakes::default();
        let agent = codex(&fakes);
        let usage = |input: u64| std::fs::write(fakes.workspace.join("codex_usage"), json!({"inputTokens": input}).to_string()).unwrap();
        let mut points = Vec::new();
        for (text, input) in [("one", 100), ("two", 250), ("three", 900)] {
            usage(input);
            points.extend(ask(&agent, "c1", text).await.1.into_iter().filter_map(|e| if let Event::Point(at) = e { Some(at) } else { None }));
        }
        let knows = || -> Value {
            let log = std::fs::read_to_string(fakes.workspace.join("codex_knows.jsonl")).unwrap();
            serde_json::from_str::<Value>(log.lines().last().unwrap()).unwrap()["knows"].clone()
        };
        let said = |text: &str| json!({"say": format!("You said: {text}")}).to_string();

        agent.branch("c1", "c2", Some(&points[1])).await.unwrap();
        agent.branch("c2", "c3", Some(&points[0])).await.unwrap(); // a fork keeps its turns' ids
        assert!(agent.branch("c2", "c4", Some(&points[2])).await.unwrap_err().contains("turn not found"));
        assert!(!agent.knows("c4"));

        usage(260);
        let (_, events) = ask(&agent, "c2", "over here").await;
        assert_eq!(knows(), json!(["one", said("one"), "two", said("two")]));
        assert!(matches!(events.last(), Some(Event::Usage(Usage { input_tokens: 10, .. }))), "{events:?}");
        ask(&agent, "c3", "and here").await;
        assert_eq!(knows(), json!(["one", said("one")]));
    }

    // CHAT-41
    #[tokio::test]
    async fn a_cut_doesnt_wait_for_the_run_going_on() {
        let fakes = Fakes::default();
        let agent = codex(&fakes);
        ask(&agent, "c1", "one").await;

        let cut = agent.base.one_at_a_time("c1", agent.branch("c1", "c2", Some("turn-1"))).await;

        cut.unwrap();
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

    // CHAT-14
    #[tokio::test]
    async fn a_rejected_fork_leaves_the_original_and_does_not_create_a_session() {
        let fakes = Fakes::default();
        let agent = codex(&fakes);
        ask(&agent, "c1", "first").await;
        fakes.set_mode("codex", "fail-fork");

        assert!(agent.branch("c1", "c2", None).await.unwrap_err().contains("fork failed"));
        assert_eq!(agent.base.sessions.get("c1").as_deref(), Some("thread-1"));
        assert!(!agent.knows("c2"));
    }

    #[tokio::test]
    async fn a_missing_thread_cant_branch() {
        assert!(codex(&Fakes::default()).branch("c1", "c2", None).await.is_err());
    }
}
