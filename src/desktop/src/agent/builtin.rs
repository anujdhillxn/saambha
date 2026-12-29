//! Saambha's own harness, in this process, doing what an agent CLI does as pi (https://pi.dev) does it:
//! the model gets Saambha's prompt, the skills and the tools (read, bash, edit, write, and the run's MCP servers'), and is asked
//! again with what its tools did until it answers. Each session is kept in session_dir, one JSON line per
//! message, so it survives a restart, and is compacted as it nears the model's context window.

pub mod chat;
pub mod compaction;
pub mod conversation;
pub mod mcp;
pub mod skills;
pub mod tools;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::BoxFuture;
use crate::agent::{Answer, Assistant, Context, DONE_REPLY, Event, EventHandler, Harness, Options, PLAIN, SILENT_REPLY, SkillsDirs, TIMEOUT_REPLY};
use crate::agent::model::ollama::Ollama;
use crate::agent::preferences::AutoCompact;
use crate::agent::steering::Steering;
use chat::{Chat, Completion};
use conversation::Conversation;
use mcp::{Mcp, Servers};
use tools::Tools;

/// A model error that may pass (see chat::ChatError) is retried this many times, the first after
/// RETRY_DELAY and each after twice as long as the one before.
const RETRIES: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_secs(2);
/// The context window of a model Ollama doesn't tell one for.
const UNKNOWN_WINDOW: usize = 4096;
/// The field of a reply in a session that names it as a point the session can be cut at. The model isn't shown it.
const POINT: &str = "point";

pub struct Builtin {
    pub base: Harness,
    pub chat: Arc<dyn Chat>,
    pub tools: Tools,
    pub mcp: Mcp,
    pub session_dir: PathBuf,
    pub new_session_id: Box<dyn Fn() -> String + Send + Sync>,
    pub new_point: Box<dyn Fn() -> String + Send + Sync>,
    /// Tells each model's context window.
    pub ollama: Arc<dyn Ollama>,
    /// The share of the window past which the conversation is compacted (the rest is room for the reply),
    /// keeping about a quarter of the window as it was.
    pub auto_compact: Arc<AutoCompact>,
}

impl Builtin {
    /// The system prompt a run with [options] has, with the skills unless it's raw.
    fn system_prompt(&self, options: &Options) -> String {
        let prompt = self.base.prompt_for(options).unwrap_or_default();
        if options.raw {
            return prompt;
        }
        format!("{prompt}\n\n{}", skills::prompt(&skills::find(self.base.skills_dir.as_ref().map(SkillsDirs::skills).unwrap_or_default().into_values())))
    }

    /// What the model is given in a run with [options]: the system prompt (empty in a raw run without one,
    /// so it's always first), then [saved], the conversation so far.
    fn with_prompt(&self, saved: Vec<Value>, options: &Options) -> Vec<Value> {
        [json!({"role": "system", "content": self.system_prompt(options)})].into_iter().chain(saved).collect()
    }

    fn conversation(&self, session: &str) -> Conversation {
        Conversation { path: self.session_dir.join(format!("{session}.jsonl")) }
    }

    /// Runs [text] in [conversation] with [options], in its session of it (a new one, if it has none), or
    /// in one thrown away after if they're ephemeral.
    async fn ask_locked(&self, conversation: &str, text: &str, options: &Options, steering: &Steering, on_event: EventHandler<'_>) -> Answer {
        let throwaway = match options.ephemeral.then(tempfile::tempdir).transpose() {
            Ok(throwaway) => throwaway,
            Err(e) => return Answer::Error(e.to_string()),
        };
        let messages = match &throwaway {
            Some(dir) => Conversation { path: dir.path().join("session.jsonl") },
            None => self.conversation(&self.base.sessions.get(conversation).unwrap_or_else(|| {
                let new = (self.new_session_id)();
                self.base.sessions.set(conversation, &new);
                new
            })),
        };
        tokio::time::timeout(self.base.timeout, self.converse(conversation, &messages, text, options, steering, on_event)).await
            .unwrap_or_else(|_| {
                log::error!("{} timed out after {}s", self.base.name, self.base.timeout.as_secs());
                Answer::Error(TIMEOUT_REPLY.into())
            })
    }

    /// [model]'s answer, retrying an error that may pass.
    async fn complete(&self, model: &str, messages: &[Value], tools: &[Value], effort: &str, on_event: EventHandler<'_>) -> Result<Completion, String> {
        let messages: Vec<Value> = messages.iter().cloned().map(|mut message| {
            message.as_object_mut().expect("a message").remove(POINT);
            message
        }).collect();
        let mut retries = 0;
        loop {
            match self.chat.complete(model, effort, &messages, tools, on_event).await {
                Ok(message) => return Ok(message),
                Err(e) if e.transient && retries < RETRIES => {
                    let delay = RETRY_DELAY * 2u32.pow(retries);
                    retries += 1;
                    log::warn!("The model failed ({}), retrying in {}s", e.message, delay.as_secs());
                    tokio::time::sleep(delay).await;
                }
                Err(e) => return Err(e.message),
            }
        }
    }

    /// If [messages] (the system prompt, then the conversation) with [tools] take more than [past] tokens (as
    /// the model last reported, else as counted), has [model] summarize all but the last [keep]'s worth
    /// and keeps that summary in their place.
    async fn compact_past(&self, model: &str, conversation: &Conversation, messages: &mut Vec<Value>, tools: &[Value],
                          limits: Option<(usize, usize)>, on_event: EventHandler<'_>) -> Result<(), String> {
        let counted = compaction::used(messages, tools);
        let (past, keep) = limits.unwrap_or((0, counted / 4));
        let used = conversation.used().unwrap_or(counted);
        if used <= past {
            return Ok(());
        }
        // The messages are counted, not the model's tokens: [keep] in the model's, as counted.
        let keep = keep * counted / used.max(1);
        let Some(plan) = compaction::plan(&messages[1..], keep) else { return Ok(()) };
        let summary = self.complete(model, &compaction::request(&plan), &[], "off", &|e| { if matches!(e, Event::Usage(_)) { on_event(e); } }).await
            .and_then(|Completion { message, .. }| message["content"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
                .ok_or_else(|| "it summarized nothing".to_string()))?;
        let compacted: Vec<Value> = [compaction::summary_message(&summary)].into_iter().chain(plan.keep).collect();
        conversation.replace(&compacted);
        messages.truncate(1);
        messages.extend(compacted);
        log::info!("Compacted the conversation from {used} tokens to about {}", compaction::used(messages, tools));
        Ok(())
    }

    /// Asks the model in [conversation] (Saambha's [id]) with [options], runs the tools it calls, and asks
    /// again until it answers, or has been asked max_turns times. Each step is saved whole (the model's
    /// message with what its tools gave back), so a timeout leaves the conversation as it was after the last.
    /// What [steering] gives it goes between two steps.
    async fn converse(&self, id: &str, conversation: &Conversation, text: &str, options: &Options, steering: &Steering,
                      on_event: EventHandler<'_>) -> Answer {
        let user = json!({"role": "user", "content": text});
        conversation.append(std::slice::from_ref(&user));
        let mut messages = self.with_prompt(conversation.load(), options);
        let servers = match self.mcp.connect(&options.mcp_servers).await {
            Ok(servers) => servers,
            Err(why) => {
                log::error!("{why}");
                return Answer::Error(why);
            }
        };
        let tools = tools_for(options, &servers);
        let mut acted = false;
        let picks = self.base.picks_for(id, options);
        let mut turns = 0;
        loop {
            if options.max_turns.is_some_and(|max| turns >= max) {
                log::info!("Stopped at the limit of {turns} turns");
                return Answer::Saambha(format!("I stopped at the limit of {turns} turns."));
            }
            turns += 1;
            while acted && let Some(text) = steering.take() {
                let given = json!({"role": "user", "content": text});
                conversation.append(std::slice::from_ref(&given));
                messages.push(given);
            }
            let window = self.ollama.context_length(&picks.model).await.unwrap_or(UNKNOWN_WINDOW);
            conversation.set_window(window);
            let past = (window as f64 * self.auto_compact.get(&picks.pair())) as usize;
            if let Err(why) = self.compact_past(&picks.model, conversation, &mut messages, &tools, Some((past, window / 4)), on_event).await {
                log::warn!("Can't compact the conversation: {why}");
            }
            let message = match self.complete(&picks.model, &messages, &tools, &picks.effort, on_event).await {
                Ok(Completion { message, prompt_tokens }) => {
                    if let Some(tokens) = prompt_tokens {
                        conversation.set_used(tokens);
                    }
                    message
                }
                Err(why) => {
                    log::error!("The model failed: {why}");
                    return Answer::Error(why);
                }
            };
            let said = message["content"].as_str().unwrap_or_default().trim().to_string();
            if !said.is_empty() {
                on_event(Event::Text(said.clone()));
            }
            let calls = message["tool_calls"].as_array().cloned().unwrap_or_default();
            let mut step = vec![json!({"role": "assistant", "content": said})];
            if calls.is_empty() {
                let point = (self.new_point)();
                step[0][POINT] = json!(point);
                on_event(Event::Point(point));
                conversation.append(&step);
                return match said {
                    said if !said.is_empty() => Answer::Agent(said),
                    _ if acted => Answer::Saambha(DONE_REPLY.into()),
                    _ => {
                        log::warn!("The model ended without a word or a command");
                        Answer::Saambha(SILENT_REPLY.into())
                    }
                };
            }
            step[0]["tool_calls"] = json!(calls);
            acted = true;
            let mut images = Vec::new();
            for call in &calls {
                let name = call["function"]["name"].as_str().unwrap_or_default();
                let args = match &call["function"]["arguments"] {
                    Value::String(args) => serde_json::from_str(args).unwrap_or(Value::Null),
                    args => args.clone(),
                };
                on_event(Event::ToolUse(super::step(name, &args)));
                let output = match tools.iter().any(|tool| tool["function"]["name"] == name) {
                    true if servers.has(name) => servers.call(name, &args).await,
                    true => self.tools.run(name, &args, id).await,
                    false => format!("Error: there's no tool {name:?}").into(),
                };
                images.extend(output.images);
                step.push(json!({"role": "tool", "tool_call_id": call["id"], "content": output.text}));
            }
            // A tool's message is text only, so the images the tools gave come after, as the user's.
            if !images.is_empty() {
                let content: Vec<Value> = [json!({"type": "text", "text": "The images the tools gave back:"})].into_iter().chain(images).collect();
                step.push(json!({"role": "user", "content": content}));
            }
            conversation.append(&step);
            messages.extend(step);
        }
    }
}

/// The tools a run with [options] has: the built-in ones it allows, and its MCP [servers]'.
fn tools_for(options: &Options, servers: &Servers) -> Vec<Value> {
    let mut tools = tools::definitions();
    if let Some(only) = &options.tools {
        tools.retain(|tool| only.iter().any(|name| tool["function"]["name"] == name.as_str()));
    }
    tools.extend_from_slice(servers.definitions());
    tools
}

impl Assistant for Builtin {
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
        options.only(&["system_prompt", "raw", "history", "max_turns", "tools", "mcp_servers"])?;
        let known: Vec<Value> = tools::definitions().iter().map(|tool| tool["function"]["name"].clone()).collect();
        match options.tools.iter().flatten().find(|tool| !known.contains(&Value::from(tool.as_str()))) {
            Some(tool) => Err(format!("the builtin harness has no tool {tool:?}: it has {}", known.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))),
            None => Ok(()),
        }
    }

    fn compact<'a>(&'a self, conversation: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.base.one_at_a_time(conversation, async move {
            let session = self.base.sessions.get(conversation).ok_or("there's no conversation to compact")?;
            let model = (self.base.picks)(conversation).model;
            let conversation = self.conversation(&session);
            let mut messages = self.with_prompt(conversation.load(), &PLAIN);
            let tools = tools::definitions();
            // Asked for, it keeps a quarter of what's there, however little.
            self.compact_past(&model, &conversation, &mut messages, &tools, None, &|_| {}).await
        }))
    }

    fn branch<'a>(&'a self, from: &'a str, to: &'a str, at: Option<&'a str>) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let new = (self.new_session_id)();
            self.base.branch(from, to, &new, at.map(|at| (POINT, at)), |session| self.conversation(session).path)?;
            if let Some(window) = self.base.sessions.get(from).and_then(|session| self.conversation(&session).window()) {
                self.conversation(&new).set_window(window);
            }
            Ok(())
        })
    }

    fn context(&self, conversation: &str) -> Option<Context> {
        let saved = self.base.sessions.get(conversation).map(|session| self.conversation(&session));
        let window = saved.as_ref().and_then(Conversation::window).unwrap_or(UNKNOWN_WINDOW);
        let used = saved.as_ref().and_then(Conversation::used).unwrap_or_else(|| {
            let messages = self.with_prompt(saved.map(|saved| saved.load()).unwrap_or_default(), &PLAIN);
            compaction::used(&messages, &tools::definitions())
        });
        Some(Context { used, window })
    }

    fn busy(&self) -> bool {
        self.base.busy()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::agent::preferences::Preferences;
    use crate::agent::sessions::Sessions;
    use crate::agent::tests::{Fakes, harness};
    use chat::ChatError;

    /// A model that says what it's scripted to, then "You said: <the last thing the user said>"; or, set
    /// to hang, never answers.
    #[derive(Default)]
    struct FakeChat {
        script: Mutex<VecDeque<Result<Value, ChatError>>>,
        /// Each request's model, effort, messages and tools.
        requests: Mutex<Vec<Value>>,
        hang: std::sync::atomic::AtomicBool,
        /// What it reports each request took of the context.
        prompt_tokens: Mutex<Option<usize>>,
    }

    impl FakeChat {
        fn then(&self, message: Result<Value, ChatError>) -> &FakeChat {
            self.script.lock().unwrap().push_back(message);
            self
        }

        fn calls(&self, content: &str, calls: &[(&str, Value)]) -> &FakeChat {
            let calls: Vec<Value> = calls.iter().enumerate().map(|(i, (name, args))| json!({
                "id": format!("call_{i}"), "type": "function", "function": {"name": name, "arguments": args.to_string()},
            })).collect();
            self.then(Ok(json!({"role": "assistant", "content": content, "tool_calls": calls})))
        }

        fn says(&self, content: &str) -> &FakeChat {
            self.then(Ok(json!({"role": "assistant", "content": content})))
        }

        fn fails(&self, message: &str, transient: bool) -> &FakeChat {
            self.then(Err(ChatError { message: message.into(), transient }))
        }

        fn messages(&self, request: usize) -> Vec<Value> {
            self.requests.lock().unwrap()[request]["messages"].as_array().unwrap().clone()
        }

        fn last_messages(&self) -> Vec<Value> {
            let last = self.requests.lock().unwrap().len() - 1;
            self.messages(last)
        }
    }

    impl Chat for FakeChat {
        fn complete<'a>(&'a self, model: &'a str, effort: &'a str, messages: &'a [Value], tools: &'a [Value], _: crate::agent::EventHandler<'a>)
                        -> BoxFuture<'a, Result<Completion, ChatError>> {
            self.requests.lock().unwrap().push(json!({"model": model, "effort": effort, "messages": messages, "tools": tools}));
            Box::pin(async move {
                if self.hang.load(Ordering::SeqCst) {
                    std::future::pending::<()>().await;
                }
                let scripted = self.script.lock().unwrap().pop_front();
                let prompt_tokens = *self.prompt_tokens.lock().unwrap();
                scripted.unwrap_or_else(|| {
                    let asked = messages.iter().rfind(|m| m["role"] == "user").unwrap()["content"].as_str().unwrap();
                    Ok(json!({"role": "assistant", "content": format!("You said: {asked}")}))
                }).map(|message| Completion { message, prompt_tokens })
            })
        }
    }

    /// Ollama telling every model's context window as [0].
    struct Windows(Option<usize>);

    impl Ollama for Windows {
        fn installed_models(&self) -> BoxFuture<'_, Result<Vec<String>, String>> { unreachable!() }
        fn loaded_models(&self) -> BoxFuture<'_, Result<Vec<String>, String>> { unreachable!() }
        fn load<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), String>> { unreachable!() }
        fn unload<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), String>> { unreachable!() }
        fn context_length<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Option<usize>> {
            Box::pin(std::future::ready(self.0))
        }
    }

    fn builtin(fakes: &Fakes, chat: Arc<FakeChat>) -> Builtin {
        let n = Arc::new(AtomicUsize::new(0));
        Builtin {
            base: harness(fakes, "builtin", "gemma4:e4b", "off"),
            chat,
            tools: Tools::new(fakes.workspace.clone(), fakes.dir.path().join("home"), fakes.dir.path().to_path_buf(), None),
            mcp: Mcp { http: crate::http::client().build().expect("an HTTP client"), workspace: fakes.workspace.clone() },
            session_dir: fakes.dir.path().join("sessions"),
            new_session_id: Box::new(move || format!("session-{}", n.fetch_add(1, Ordering::SeqCst) + 1)),
            new_point: { let n = AtomicUsize::new(0); Box::new(move || format!("point-{}", n.fetch_add(1, Ordering::SeqCst) + 1)) },
            ollama: Arc::new(Windows(Some(16384))),
            auto_compact: Arc::new(AutoCompact::new(Arc::new(Preferences::new(fakes.dir.path().join("preferences.json"))), 0.75)),
        }
    }

    async fn ask(builtin: &Builtin, text: &str) -> (Answer, Vec<Event>) {
        let events = Mutex::new(Vec::new());
        let reply = builtin.ask("c1", text, &|e| events.lock().unwrap().push(e)).await;
        (reply, events.into_inner().unwrap())
    }

    fn tool_names(request: &Value) -> Vec<Value> {
        request["tools"].as_array().unwrap().iter().map(|tool| tool["function"]["name"].clone()).collect()
    }

    // CMD-1, CMD-2
    #[tokio::test]
    async fn a_raw_ephemeral_run_has_no_prompt_nor_skills_only_its_tools_and_keeps_nothing() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let builtin = builtin(&fakes, chat.clone());
        let options = Options { raw: true, ephemeral: true, tools: Some(vec!["read".into()]), ..Options::default() };

        let reply = builtin.ask_with("c1", "hello", &options, &Steering::default(), &|_| {}).await;

        assert_eq!(reply, Answer::Agent("You said: hello".into()));
        let request = chat.requests.lock().unwrap()[0].clone();
        assert_eq!(request["messages"][0], json!({"role": "system", "content": ""}));
        assert_eq!(tool_names(&request), [json!("read")]);
        assert!(!builtin.knows("c1"));
        assert!(!builtin.session_dir.exists());
    }

    // CMD-2
    #[tokio::test]
    async fn a_system_prompt_given_replaces_saambhas_and_the_skills_stay() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let picks = crate::agent::preferences::Picks { harness: "builtin".into(), model: "gemma4:12b".into(), effort: "low".into() };

        builtin(&fakes, chat.clone()).ask_with("c1", "hello", &Options { system_prompt: Some("Be terse.".into()), picks: Some(picks), ..Options::default() }, &Steering::default(), &|_| {}).await;

        let request = chat.requests.lock().unwrap()[0].clone();
        assert_eq!((&request["model"], &request["effort"]), (&json!("gemma4:12b"), &json!("low")));
        assert!(request["messages"][0]["content"].as_str().unwrap().starts_with("Be terse.\n\n<skills>"));
    }

    // CHAT-39
    #[tokio::test]
    async fn a_message_given_as_it_works_goes_after_its_tools_and_not_past_its_reply() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.calls("", &[("bash", json!({"command": "true"}))]);
        let (builtin, steering) = (builtin(&fakes, chat.clone()), Steering::default());
        let give = |event| match event {
            Event::ToolUse(_) => steering.give("and tea"),
            Event::Text(_) => steering.give("too late"),
            _ => {}
        };

        let reply = builtin.ask_with("c1", "make coffee", &PLAIN, &steering, &give).await;

        assert_eq!((reply, steering.taken()), (Answer::Agent("You said: and tea".into()), 1));
        assert_eq!(chat.messages(0).last().unwrap()["content"], "make coffee");
        let roles: Vec<Value> = chat.messages(1)[1..].iter().map(|message| message["role"].clone()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "user"]);
        builtin.ask("c1", "next", &|_| {}).await;
        assert!(chat.last_messages().contains(&json!({"role": "user", "content": "and tea"}))); // kept in the session
    }

    // CMD-2
    #[tokio::test]
    async fn a_run_stops_at_its_turn_limit_and_has_only_the_tools_it_was_given() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.calls("", &[("bash", json!({"command": "true"}))]).calls("", &[("bash", json!({"command": "true"}))]);
        let options = Options { max_turns: Some(1), tools: Some(vec!["read".into()]), ..Options::default() };

        let reply = builtin(&fakes, chat.clone()).ask_with("c1", "go", &options, &Steering::default(), &|_| {}).await;

        assert_eq!(reply, Answer::Saambha("I stopped at the limit of 1 turns.".into()));
        assert_eq!(chat.requests.lock().unwrap().len(), 1);
        let saved = std::fs::read_to_string(fakes.dir.path().join("sessions/session-1.jsonl")).unwrap();
        assert!(saved.contains(r#"Error: there's no tool \"bash\""#), "{saved}");
    }

    // CMD-6
    #[tokio::test]
    async fn a_run_has_its_mcp_servers_tools_beside_the_built_in_ones_it_allows_and_sees_their_images() {
        let fakes = Fakes::default();
        let url = mcp::tests::http_server(("Authorization", "Bearer t")).await;
        let servers = [
            ("cam".to_string(), mcp::tests::stdio_server(fakes.dir.path())),
            ("web".to_string(), crate::agent::McpServer::Http { url, headers: [("Authorization".to_string(), "Bearer t".to_string())].into() }),
        ];
        let chat = Arc::new(FakeChat::default());
        chat.calls("", &[("mcp__cam__shot", json!({"of": "a cat"})), ("mcp__web__fail", json!({}))]).says("A cat");
        let options = Options { tools: Some(vec!["read".into()]), mcp_servers: servers.into(), ..Options::default() };

        let reply = builtin(&fakes, chat.clone()).ask_with("c1", "show me", &options, &Steering::default(), &|_| {}).await;

        assert_eq!(reply, Answer::Agent("A cat".into()));
        let request = chat.requests.lock().unwrap()[0].clone();
        assert_eq!(tool_names(&request), ["read", "mcp__cam__shot", "mcp__cam__fail", "mcp__web__shot", "mcp__web__fail"]);
        let step: Vec<Value> = chat.last_messages()[3..].iter().map(|m| json!([m["role"], m["content"]])).collect();
        assert_eq!(step, [
            json!(["tool", "a picture of a cat"]),
            json!(["tool", "Error: it broke"]),
            json!(["user", [
                {"type": "text", "text": "The images the tools gave back:"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0"}},
            ]]),
        ]);
    }

    // CHAT-43
    #[tokio::test]
    async fn the_model_sees_an_image_it_reads_and_still_does_in_the_next_command() {
        let fakes = Fakes::default();
        std::fs::write(fakes.workspace.join("shot.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        let chat = Arc::new(FakeChat::default());
        chat.calls("", &[("read", json!({"path": "shot.png"})), ("bash", json!({"command": "echo hi"}))]).says("A cat");
        let builtin = builtin(&fakes, chat.clone());

        assert_eq!(ask(&builtin, "what's in shot.png?").await.0, Answer::Agent("A cat".into()));

        let step = chat.last_messages()[3..].to_vec();
        assert_eq!(step, [
            json!({"role": "tool", "tool_call_id": "call_0", "content": "Read image file (image/png)."}),
            json!({"role": "tool", "tool_call_id": "call_1", "content": "hi"}),
            json!({"role": "user", "content": [
                {"type": "text", "text": "The images the tools gave back:"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0KGgo="}},
            ]}),
        ]);
        ask(&builtin, "what colour is it?").await;
        assert_eq!(chat.last_messages()[3..6], step);
    }

    #[tokio::test]
    async fn a_run_whose_mcp_server_cannot_start_says_so() {
        let fakes = Fakes::default();
        let server = crate::agent::McpServer::Stdio { command: "/no/such".into(), args: Vec::new(), env: Default::default() };
        let options = Options { mcp_servers: [("x".to_string(), server)].into(), ..Options::default() };

        let reply = builtin(&fakes, Arc::default()).ask_with("c1", "go", &options, &Steering::default(), &|_| {}).await;

        assert!(matches!(&reply, Answer::Error(said) if said.contains("can't reach the MCP server \"x\"")), "{reply:?}");
    }

    // CMD-5
    #[test]
    fn it_turns_away_tools_it_does_not_have() {
        let fakes = Fakes::default();
        let builtin = builtin(&fakes, Arc::default());
        let server = crate::agent::McpServer::Stdio { command: "x".into(), args: Vec::new(), env: Default::default() };

        assert!(builtin.check(&Options { raw: true, ephemeral: true, max_turns: Some(1), tools: Some(vec!["bash".into()]), ..Options::default() }).is_ok());
        assert!(builtin.check(&Options { mcp_servers: [("x".to_string(), server)].into(), ..Options::default() }).is_ok());
        assert!(builtin.check(&Options { tools: Some(vec!["Bash".into()]), ..Options::default() }).unwrap_err().contains("\"Bash\""));
    }

    #[tokio::test]
    async fn a_reply() {
        let fakes = Fakes::default();

        let (reply, events) = ask(&builtin(&fakes, Arc::default()), "hello").await;

        assert_eq!(reply, Answer::Agent("You said: hello".into()));
        assert_eq!(events, [Event::Text("You said: hello".into()), Event::Point("point-1".into())]);
    }

    #[tokio::test]
    async fn the_model_gets_saambhas_prompt_the_skills_and_the_tools() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());

        ask(&builtin(&fakes, chat.clone()), "hello").await;

        let request = chat.requests.lock().unwrap()[0].clone();
        assert_eq!((&request["model"], &request["effort"]), (&json!("gemma4:e4b"), &json!("off")));
        let system = request["messages"][0]["content"].as_str().unwrap();
        assert!(system.starts_with("Be Saambha in /workspace.\n\n<skills>"), "{system}");
        assert!(system.contains(&format!("<location>{}</location>", fakes.workspace.join("skills/spotify/SKILL.md").display())));
        assert_eq!(request["tools"], json!(tools::definitions()));
        assert_eq!(request["messages"][1], json!({"role": "user", "content": "hello"}));
    }

    #[tokio::test]
    async fn using_a_skill() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.calls("", &[("read", json!({"path": "skills/spotify/SKILL.md"}))]).says("Playing music");

        let (reply, events) = ask(&builtin(&fakes, chat.clone()), "play some music").await;

        assert_eq!(reply, Answer::Agent("Playing music".into()));
        assert_eq!(events, [Event::ToolUse("skill spotify".into()), Event::Text("Playing music".into()), Event::Point("point-1".into())]);
        let skill = &chat.last_messages()[3];
        assert_eq!((&skill["role"], &skill["tool_call_id"]), (&json!("tool"), &json!("call_0")));
        assert!(skill["content"].as_str().unwrap().contains("playerctl"));
    }

    #[tokio::test]
    async fn the_reply_is_the_last_word_not_what_it_said_on_the_way() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.calls("I will set the default sink to 91.", &[("bash", json!({"command": "echo 91"}))]).says("Switched it");

        let (reply, events) = ask(&builtin(&fakes, chat.clone()), "move the sound").await;

        assert_eq!(reply, Answer::Agent("Switched it".into()));
        assert_eq!(events, [Event::Text("I will set the default sink to 91.".into()), Event::ToolUse("bash: echo 91".into()), Event::Text("Switched it".into()), Event::Point("point-1".into())]);
        assert_eq!(chat.last_messages()[3]["content"], "91");
    }

    #[tokio::test]
    async fn several_tools_at_once_each_get_their_result() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.calls("", &[("bash", json!({"command": "echo one"})), ("bash", json!({"command": "echo two"}))]).says("Both");

        ask(&builtin(&fakes, chat.clone()), "two things").await;

        let results: Vec<(Value, Value)> = chat.last_messages()[3..].iter().map(|m| (m["tool_call_id"].clone(), m["content"].clone())).collect();
        assert_eq!(results, [(json!("call_0"), json!("one")), (json!("call_1"), json!("two"))]);
    }

    #[tokio::test]
    async fn the_guard_blocks_sudo() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.calls("", &[("bash", json!({"command": "sudo ls"}))]).says("Can't");

        ask(&builtin(&fakes, chat.clone()), "run sudo ls").await;

        assert_eq!(chat.last_messages()[3]["content"], "Error: sudo is not allowed");
    }

    #[tokio::test]
    async fn ending_without_a_word_says_its_done() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.calls("I will switch it.", &[("bash", json!({"command": "true"}))]).says("");

        assert_eq!(ask(&builtin(&fakes, chat), "move the sound").await.0, Answer::Saambha(DONE_REPLY.into()));
    }

    #[tokio::test]
    async fn doing_nothing_at_all_isnt_called_done() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.says("  ");

        assert_eq!(ask(&builtin(&fakes, chat), "Play Tension").await.0, Answer::Saambha(SILENT_REPLY.into()));
    }

    #[tokio::test]
    async fn a_model_error_says_why() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.fails("model \"m\" not found", false);

        assert_eq!(ask(&builtin(&fakes, chat.clone()), "hello").await.0, Answer::Error("model \"m\" not found".into()));
        assert_eq!(chat.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_error_that_may_pass_is_retried_later_and_later() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let mut builtin = builtin(&fakes, chat.clone());
        builtin.base.timeout = Duration::from_secs(60);
        chat.fails("connection refused", true).fails("503 Service Unavailable", true).says("Back");
        let start = tokio::time::Instant::now();

        assert_eq!(ask(&builtin, "hello").await.0, Answer::Agent("Back".into()));
        assert_eq!(start.elapsed().as_secs(), 2 + 4);
    }

    #[tokio::test(start_paused = true)]
    async fn retries_run_out() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let mut builtin = builtin(&fakes, chat.clone());
        builtin.base.timeout = Duration::from_secs(60);
        for _ in 0..=RETRIES {
            chat.fails("connection refused", true);
        }

        assert_eq!(ask(&builtin, "hello").await.0, Answer::Error("connection refused".into()));
        assert_eq!(chat.requests.lock().unwrap().len(), 4);
    }

    /// A session of [n] exchanges of about 200 tokens each way, to carry on.
    fn long_session(fakes: &Fakes, n: usize) -> Conversation {
        let long = |text: String| format!("{text} {}", "word ".repeat(150));
        let conversation = Conversation { path: fakes.dir.path().join("sessions/session-1.jsonl") };
        let messages: Vec<Value> = (0..n).flat_map(|i| [
            json!({"role": "user", "content": long(format!("ask {i}"))}), json!({"role": "assistant", "content": long(format!("reply {i}"))}),
        ]).collect();
        conversation.append(&messages);
        Sessions::new(fakes.dir.path().join("harness-sessions/builtin")).set("c1", "session-1");
        conversation
    }

    #[tokio::test]
    async fn a_long_conversation_is_compacted_into_a_summary_and_the_recent_messages() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let mut builtin = builtin(&fakes, chat.clone());
        builtin.ollama = Arc::new(Windows(Some(4000)));
        let conversation = long_session(&fakes, 8);
        chat.says("## Facts and preferences\n- locker 4821");

        assert_eq!(ask(&builtin, "the last").await.0, Answer::Agent("You said: the last".into()));

        let summarizing = chat.messages(0);
        assert!(summarizing[1]["content"].as_str().unwrap().starts_with("<conversation>\n[User]: ask 0 word"));
        let compacted = chat.messages(1);
        assert_eq!(compacted[1], compaction::summary_message("## Facts and preferences\n- locker 4821"));
        assert_eq!(compacted.last().unwrap()["content"], "the last");
        assert!(compaction::tokens(&json!(compacted)) < 2000, "{}", compaction::tokens(&json!(compacted)));
        let saved = conversation.load();
        assert_eq!(saved[..saved.len() - 1], compacted[1..]);
        assert_eq!(saved.last().unwrap()["content"], "You said: the last");
    }

    #[tokio::test]
    async fn compacting_on_demand_summarizes_however_full_it_is() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let builtin = builtin(&fakes, chat.clone()); // a window the conversation is far from filling
        let conversation = long_session(&fakes, 8);
        chat.says("## Facts and preferences\n- locker 4821");

        builtin.compact("c1").await.unwrap();

        let saved = conversation.load();
        assert_eq!(saved[0], compaction::summary_message("## Facts and preferences\n- locker 4821"));
        assert!(saved.len() < 8 * 2);
    }

    #[tokio::test]
    async fn a_failed_summary_leaves_the_conversation_as_it_was() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let mut builtin = builtin(&fakes, chat.clone());
        builtin.ollama = Arc::new(Windows(Some(4000)));
        let conversation = long_session(&fakes, 8);
        chat.fails("model \"m\" not found", false);

        assert_eq!(ask(&builtin, "the last").await.0, Answer::Agent("You said: the last".into()));

        assert_eq!(chat.last_messages().len(), 1 + 8 * 2 + 1);
        assert_eq!(conversation.load().len(), 8 * 2 + 2);
    }

    #[tokio::test]
    async fn a_short_conversation_isnt_compacted() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        long_session(&fakes, 8);

        ask(&builtin(&fakes, chat.clone()), "the last").await;

        assert_eq!(chat.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_follow_up_continues_the_conversation_and_another_has_a_session_of_its_own() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.calls("", &[("bash", json!({"command": "echo 4821"}))]);
        let builtin = builtin(&fakes, chat.clone());

        ask(&builtin, "first").await;
        ask(&builtin, "second").await;
        assert!(builtin.knows("c1") && !builtin.knows("c2"));
        builtin.ask("c2", "third", &|_| {}).await;

        let roles = |messages: Vec<Value>| messages.iter().map(|m| m["role"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(roles(chat.messages(2)), ["system", "user", "assistant", "tool", "assistant", "user"]);
        assert_eq!(chat.messages(2)[1..], chat.messages(1)[1..].iter().cloned().chain([
            json!({"role": "assistant", "content": "You said: first"}), json!({"role": "user", "content": "second"}),
        ]).collect::<Vec<_>>()[..]);
        assert_eq!(roles(chat.last_messages()), ["system", "user"]);
        assert!(fakes.dir.path().join("sessions/session-1.jsonl").is_file() && fakes.dir.path().join("sessions/session-2.jsonl").is_file());
    }

    #[tokio::test]
    async fn an_earlier_conversation_is_carried_on() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let builtin = builtin(&fakes, chat.clone());
        ask(&builtin, "My locker code is 4821.").await;
        builtin.ask("c2", "something else", &|_| {}).await;

        ask(&builtin, "What was it?").await;

        let said: Vec<Value> = chat.last_messages()[1..].iter().map(|m| m["content"].clone()).collect();
        assert_eq!(said, ["My locker code is 4821.", "You said: My locker code is 4821.", "What was it?"]);
    }

    #[tokio::test]
    async fn a_branch_remembers_the_conversation_and_leaves_it_as_it_was() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let builtin = builtin(&fakes, chat.clone());
        ask(&builtin, "My locker code is 4821.").await;

        builtin.branch("c1", "c2", None).await.unwrap();
        builtin.ask("c2", "What was it?", &|_| {}).await;

        let said: Vec<Value> = chat.last_messages()[1..].iter().map(|m| m["content"].clone()).collect();
        assert_eq!(said, ["My locker code is 4821.", "You said: My locker code is 4821.", "What was it?"]);
        assert_eq!(builtin.conversation("session-1").load().len(), 2);
        assert!(builtin.branch("none", "c3", None).await.is_err());
    }

    // CHAT-42
    #[tokio::test]
    async fn a_branch_cut_at_a_reply_knows_all_up_to_there_unless_its_compacted_away() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let builtin = builtin(&fakes, chat.clone());
        chat.calls("", &[("bash", json!({"command": "echo 4821"}))]);
        for text in ["one", "two", "three"] {
            let (_, events) = ask(&builtin, text).await;
            assert!(events.iter().any(|e| matches!(e, Event::Point(_))));
        }

        builtin.branch("c1", "c2", Some("point-2")).await.unwrap();
        builtin.branch("c2", "c3", Some("point-1")).await.unwrap();
        assert!(builtin.branch("c2", "c4", Some("point-3")).await.is_err());
        assert_eq!(builtin.context("c2").unwrap().window, 16384);
        let said = || chat.last_messages()[1..].iter().map(|m| m["content"].clone()).collect::<Vec<_>>();
        builtin.ask("c2", "over here", &|_| {}).await;
        assert_eq!(said(), ["one", "", "4821", "You said: one", "two", "You said: two", "over here"]);
        assert!(chat.last_messages().iter().all(|m| m.get(POINT).is_none()), "the model isn't told the points");
        builtin.ask("c3", "and here", &|_| {}).await;
        assert_eq!(said(), ["one", "", "4821", "You said: one", "and here"]);

        ask(&builtin, &"word ".repeat(2000)).await;
        chat.says("## Facts and preferences\n- none");
        builtin.compact("c1").await.unwrap();
        assert!(builtin.branch("c1", "c5", Some("point-3")).await.is_err());
        builtin.branch("c1", "c6", Some("point-6")).await.unwrap(); // kept as it was, after the summary
        assert!(!builtin.knows("c5"));
    }

    #[tokio::test]
    async fn the_context_used_is_the_prompt_the_tools_and_the_conversation() {
        let fakes = Fakes::default();
        let builtin = builtin(&fakes, Arc::default());
        let fresh = builtin.context("c1").unwrap();

        ask(&builtin, &"word ".repeat(400)).await;

        let after = builtin.context("c1").unwrap();
        assert_eq!((fresh.window, after.window), (4096, 16384), "Ollama's window, once the conversation has run");
        assert!(fresh.used > 500 && after.used > fresh.used + 2 * 400 * 5 / 4, "{fresh:?} {after:?}");
    }

    #[tokio::test]
    async fn the_context_used_is_what_the_model_reported_for_the_last_request_kept_across_restarts() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        *chat.prompt_tokens.lock().unwrap() = Some(9830);

        ask(&builtin(&fakes, chat.clone()), "hi").await;

        let mut restarted = builtin(&fakes, chat);
        restarted.ollama = Arc::new(Windows(None)); // Ollama isn't up yet
        assert_eq!(restarted.context("c1"), Some(Context { used: 9830, window: 16384 }));
    }

    #[tokio::test]
    async fn the_context_used_after_compacting_is_counted_till_the_model_reports_it_again() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let builtin = builtin(&fakes, chat.clone());
        long_session(&fakes, 8).set_used(9830);
        assert_eq!(builtin.context("c1").unwrap().used, 9830);
        chat.says("## Facts and preferences\n- none");

        builtin.compact("c1").await.unwrap();

        assert!(builtin.context("c1").unwrap().used < 9830);
    }

    #[tokio::test]
    async fn a_conversation_the_model_reports_past_the_threshold_is_compacted_before_the_next_command() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let builtin = builtin(&fakes, chat.clone());
        long_session(&fakes, 8);
        ask(&builtin, "short").await;
        assert_eq!(chat.requests.lock().unwrap().len(), 1, "counted, it's far under 75%");

        *chat.prompt_tokens.lock().unwrap() = Some(9830); // 60% of the window
        ask(&builtin, "under").await;
        assert_eq!(chat.requests.lock().unwrap().len(), 2, "60% is under 75%");

        builtin.auto_compact.set(&crate::agent::preferences::Pair { harness: "builtin".into(), model: "gemma4:e4b".into() }, 0.5);
        chat.says("## Facts and preferences\n- none");
        ask(&builtin, "over").await;

        assert_eq!(chat.requests.lock().unwrap().len(), 4, "a summary, then the command");
        assert_eq!(chat.messages(3)[1], compaction::summary_message("## Facts and preferences\n- none"));
    }

    #[tokio::test]
    async fn the_conversation_survives_a_restart() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());

        ask(&builtin(&fakes, chat.clone()), "My locker code is 4821.").await;
        ask(&builtin(&fakes, chat.clone()), "What was it?").await;

        assert_eq!(chat.last_messages()[1]["content"], "My locker code is 4821.");
    }

    #[tokio::test]
    async fn a_hung_model_is_given_up_on_after_the_timeout_and_the_conversation_goes_on() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let mut builtin = builtin(&fakes, chat.clone());
        builtin.base.timeout = Duration::from_millis(300);
        chat.hang.store(true, Ordering::SeqCst);

        assert_eq!(ask(&builtin, "hello").await.0, Answer::Error(TIMEOUT_REPLY.into()));
        chat.hang.store(false, Ordering::SeqCst);
        assert_eq!(ask(&builtin, "again").await.0, Answer::Agent("You said: again".into()));

        assert_eq!(chat.last_messages()[1..], [json!({"role": "user", "content": "hello"}), json!({"role": "user", "content": "again"})]);
    }
}
