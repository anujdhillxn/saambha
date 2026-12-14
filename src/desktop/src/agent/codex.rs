//! The Codex CLI harness: `codex exec --json` in the workspace, with a CODEX_HOME of its own.
//!
//! Codex reads its rules (AGENTS.md), skills, login and settings from CODEX_HOME, so Saambha gives it its
//! own: before each command it writes there the system prompt as AGENTS.md and each skill's SKILL.md (copies,
//! so a removed skill goes too), and links the user's login (auth.json) into it. It's told to ignore the
//! user's config.toml, so none of their own setup (MCP servers, profiles) comes along.
//!
//! Compacting a conversation resumes its thread in `codex app-server`, with the same home and workspace,
//! and runs Codex's own compaction there.

mod app_server;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::BoxFuture;
use crate::agent::{Answer, Assistant, Context, Event, EventHandler, Harness, TIMEOUT_REPLY, Usage, step, why_it_failed};
use crate::agent::preferences::Picks;
use app_server::AppServer;

/// The context window of a model models_cache.json doesn't list.
const DEFAULT_WINDOW: usize = 272_000;

pub struct Codex {
    pub base: Harness,
    pub binary: String,
    /// Its CODEX_HOME.
    pub home: PathBuf,
    /// The user's own Codex folder (~/.codex), whose models_cache.json tells context windows if its home's doesn't.
    pub user_home: PathBuf,
    /// The skills it's given copies of, if any.
    pub skills_dir: Option<PathBuf>,
    /// The login it links to, if it's given one.
    pub auth: Option<PathBuf>,
}

impl Codex {
    /// Writes the prompt and skills into its home, as they are now, and links its login.
    fn prepare(&self) -> Result<(), String> {
        let write = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().expect("a folder")).and_then(|_| std::fs::write(path, text))
                .map_err(|e| format!("can't write {}: {e}", path.display()))
        };
        write(&self.home.join("AGENTS.md"), &self.base.system_prompt())?;
        if let Some(skills_dir) = &self.skills_dir {
            let skills = self.home.join("skills");
            let _ = std::fs::remove_dir_all(&skills); // the folder is only ever these copies
            for entry in std::fs::read_dir(skills_dir).into_iter().flatten().flatten() {
                if let Ok(text) = std::fs::read_to_string(entry.path().join("SKILL.md")) {
                    write(&skills.join(entry.file_name()).join("SKILL.md"), &text)?;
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
    async fn ask_locked(&self, conversation: &str, text: &str, on_event: EventHandler<'_>) -> Answer {
        if let Err(why) = self.prepare() {
            log::error!("Can't set up Codex's home: {why}");
            return Answer::Saambha(format!("Sorry, something went wrong: {why}"));
        }
        let thread = self.base.sessions.get(conversation);
        let mut outcome = self.run(conversation, text, thread.as_deref(), on_event).await;
        if outcome.is_err() && thread.is_some() {
            // e.g. the thread no longer exists: start a new one rather than fail.
            log::warn!("Resume failed, retrying in a new thread");
            outcome = self.run(conversation, text, None, on_event).await;
        }
        outcome.unwrap_or_else(|why| Answer::Saambha(format!("Sorry, something went wrong: {why}")))
    }

    /// The reply to [text] in [conversation], run in Codex's [thread] (None: a new one, which it's then
    /// carried on in), or why it failed.
    async fn run(&self, conversation: &str, text: &str, thread: Option<&str>, on_event: EventHandler<'_>) -> Result<Answer, String> {
        let Picks { model, effort, .. } = (self.base.picks)(conversation);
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
            "-m", &model,
            "-c", &format!("model_reasoning_effort={effort}"),
        ].map(String::from));
        if let Some(thread) = thread {
            log::info!("Resuming thread {thread}");
            cmd.push(thread.into());
        }
        cmd.push("-".into()); // the prompt is on its stdin: an argument can only be so long

        let (mut reply, mut said, mut error, mut used, mut succeeded) = (None::<String>, None::<String>, None::<String>, None::<usize>, false);
        let mut shown = HashSet::new();
        let before = thread.and_then(|thread| self.rollout(thread))
            .and_then(|path| Some((path.clone(), std::fs::metadata(path).ok()?.len())));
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
                    let usage = usage(&event["usage"], started.elapsed().as_secs_f64());
                    used = Some(usage.input_tokens as usize);
                    on_event(Event::Usage(usage));
                }
                (Some("turn.failed"), _) => error = event["error"]["message"].as_str().map(String::from),
                (Some("error"), _) => error = error.take().or(event["message"].as_str().map(String::from)),
                _ => {}
            }
        }).await;
        if run.timed_out {
            return Ok(Answer::Saambha(TIMEOUT_REPLY.into()));
        }
        if succeeded && run.code == Some(0) {
            if let Some(used) = used && let Some(thread) = self.base.sessions.get(conversation) {
                self.save_context(conversation, self.turn_context(&thread, before.as_ref(), used, &model));
            }
            return Ok(Answer::Agent(reply.or(said).unwrap_or_default()));
        }
        Err(error.unwrap_or_else(|| why_it_failed("codex", &run))) // e.g. not logged in
    }

    /// Compacts [thread], [conversation]'s, with [model] through Codex's app server, and keeps the context
    /// it reports after (else the last known one). Fails unless the compacting turn completes.
    async fn compact_thread(&self, conversation: &str, thread: &str, model: &str) -> Result<(), String> {
        self.prepare()?;
        let home = self.home.to_string_lossy().into_owned();
        let cmd = [self.binary.clone(), "app-server".into()];
        let child = self.base.spawn(&cmd, conversation, &[("CODEX_HOME", &home)]).map_err(|e| format!("can't run {}: {e}", self.binary))?;
        let mut server = AppServer::start(child).await?;
        log::info!("Compacting thread {thread}");
        server.request("thread/resume", json!({
            "threadId": thread,
            "model": model,
            "cwd": self.base.workspace,
            "approvalPolicy": "never",
            "sandbox": "danger-full-access", // as exec runs: an agent's own sandbox holds it
        })).await?;
        server.request("thread/compact/start", json!({"threadId": thread})).await?;
        // Resuming replays earlier turns' usage: only the compacting turn's counts.
        let (mut turn, mut context) = (None::<String>, None);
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
                    if let Some(context) = context {
                        self.save_context(conversation, context);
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

    fn context_path(&self, conversation: &str) -> Option<PathBuf> {
        Some(self.base.sessions.path(conversation)?.with_extension("context"))
    }

    fn save_context(&self, conversation: &str, context: Context) {
        let Some(path) = self.context_path(conversation) else { return };
        let body = json!({"used": context.used, "window": context.window}).to_string();
        if let Err(e) = path.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(&path, body)) {
            log::error!("Can't keep context for {conversation} in {}: {e}", path.display());
        }
    }
}

impl Assistant for Codex {
    fn knows(&self, conversation: &str) -> bool {
        self.base.knows(conversation)
    }

    fn ask<'a>(&'a self, conversation: &'a str, text: &'a str, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(self.base.one_at_a_time(conversation, self.ask_locked(conversation, text, on_event)))
    }

    fn branch(&self, _from: &str, _to: &str) -> Result<(), String> {
        Err("codex can't copy a conversation".to_string())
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
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(self.context_path(conversation)?).ok()?).ok()?;
        Some(Context { used: saved["used"].as_u64()? as usize, window: saved["window"].as_u64()? as usize })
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

/// What a turn took, from its [usage]; [seconds] is this run's own elapsed time.
fn usage(usage: &Value, seconds: f64) -> Usage {
    let tokens = |name: &str| usage[name].as_u64().unwrap_or(0);
    Usage {
        cost_usd: 0.0, // a subscription's, unpriced
        seconds,
        turns: 1,
        input_tokens: tokens("input_tokens"),
        output_tokens: tokens("output_tokens"),
        cache_read_tokens: tokens("cached_input_tokens"),
        cache_write_tokens: tokens("cache_write_input_tokens"),
    }
}

#[cfg(test)]
mod tests {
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
            skills_dir: Some(fakes.workspace.join("skills")),
            auth: Some(auth),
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
            Usage { turns: 1, input_tokens: 3010, output_tokens: 20, cache_read_tokens: 3000, cache_write_tokens: 5, ..Usage::default() });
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
                               "-m", "gpt-test", "-c", "model_reasoning_effort=low", "-"]); // its least, for "off"
        assert_eq!((call.cwd, call.conversation.as_str()), (fakes.workspace.clone(), "c1"));
        assert_eq!(PathBuf::from(&call.codex_home), fakes.dir.path().join("codex-home"));
    }

    // CHAT-18
    #[tokio::test]
    async fn its_home_has_the_prompt_skills_and_the_users_login() {
        let fakes = Fakes::default();
        let codex = codex(&fakes);
        std::fs::create_dir_all(codex.home.join("skills/gone")).unwrap();

        ask(&codex, "c1", "hi").await;

        assert_eq!(std::fs::read_to_string(codex.home.join("AGENTS.md")).unwrap(), "Be Saambha in /workspace.");
        assert_eq!(std::fs::read(codex.home.join("skills/spotify/SKILL.md")).unwrap(), std::fs::read(fakes.workspace.join("skills/spotify/SKILL.md")).unwrap());
        assert!(!codex.home.join("skills/gone").exists());
        assert_eq!(std::fs::read_link(codex.home.join("auth.json")).ok(), codex.auth.clone());
        ask(&codex, "c1", "again").await; // the link is kept
    }

    #[tokio::test]
    async fn without_a_login_or_skills_it_has_neither() {
        let fakes = Fakes::default();
        let codex = Codex { skills_dir: None, auth: None, ..codex(&fakes) };

        ask(&codex, "c1", "hi").await;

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

        assert_eq!(ask(&codex(&fakes), "c1", "hello").await.0, Answer::Saambha("Sorry, something went wrong: Not logged in: run codex login".into()));
    }

    #[tokio::test]
    async fn a_hung_codex_is_killed_after_the_timeout() {
        let fakes = Fakes::default();
        let mut base = harness(&fakes, "codex", "m", "off");
        base.timeout = Duration::from_secs(1);
        let codex = codex_with(&fakes, base);
        fakes.set_mode("codex", "hang");

        let reply = tokio::time::timeout(Duration::from_secs(5), ask(&codex, "c1", "hello")).await.unwrap().0;

        assert_eq!(reply, Answer::Saambha(TIMEOUT_REPLY.into()));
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

        assert!(matches!(events.last(), Some(Event::Usage(Usage { input_tokens: 3010, .. }))));
        assert_eq!(codex(&fakes).context("c1"), Some(Context { used: 700, window: 2000 }));
    }

    // CHAT-3
    #[tokio::test]
    async fn a_turn_with_no_request_size_shows_its_combined_input_never_an_earlier_turns_size() {
        let fakes = Fakes::default();
        let agent = codex(&fakes);
        let cache = json!({"models": [{"slug": "gpt-test", "context_window": 2000}]}).to_string();
        std::fs::write(agent.user_home.join("models_cache.json"), cache).unwrap();
        for (turn, what) in [("", "nothing"), (&token_count(None) as &str, "no info"), (&token_count(Some(0)), "zero input")] {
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
        assert_eq!((call.args, call.cwd, call.conversation.as_str()), (vec!["app-server".to_string()], fakes.workspace.clone(), "c1"));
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

    #[test]
    fn it_cant_branch() {
        assert!(codex(&Fakes::default()).branch("c1", "c2").is_err());
    }
}
