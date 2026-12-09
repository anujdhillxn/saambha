//! Saambha's own harness, in this process, doing what an agent CLI does as pi (https://pi.dev) does it:
//! the model gets Saambha's prompt, the skills and the tools (read, bash, edit, write), and is asked
//! again with what its tools did until it answers. Each session's conversation is kept in session_dir, one JSON line per
//! message, so it survives a restart, and is compacted as it nears the model's context window.

pub mod chat;
pub mod compaction;
pub mod skills;
pub mod tools;

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::BoxFuture;
use crate::agent::{Answer, Assistant, Context, DONE_REPLY, Event, EventHandler, Harness, SILENT_REPLY, TIMEOUT_REPLY};
use chat::Chat;
use tools::Tools;

/// A model error that may pass (see chat::ChatError) is retried this many times, the first after
/// RETRY_DELAY and each after twice as long as the one before.
const RETRIES: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_secs(2);

pub struct Builtin {
    pub base: Harness,
    pub chat: Arc<dyn Chat>,
    pub tools: Tools,
    pub skills_dir: PathBuf,
    pub session_dir: PathBuf,
    pub new_session_id: Box<dyn Fn() -> String + Send + Sync>,
    /// Tokens the model can take in.
    pub context_window: usize,
    /// The share of the window past which the conversation is compacted (the rest is room for the reply),
    /// keeping about a quarter of the window as it was.
    pub auto_compact: f64,
}

/// A session's messages, in its file.
struct Conversation {
    path: PathBuf,
}

impl Conversation {
    fn load(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }

    fn append(&self, messages: &[Value]) {
        let lines: String = messages.iter().map(|message| format!("{message}\n")).collect();
        let written = self.path.parent().map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::OpenOptions::new().create(true).append(true).open(&self.path))
            .and_then(|mut file| file.write_all(lines.as_bytes()));
        if let Err(e) = written {
            log::error!("Can't save the conversation to {}: {e}", self.path.display());
        }
    }

    /// Saves [messages] in place of what's saved.
    fn replace(&self, messages: &[Value]) {
        let lines: String = messages.iter().map(|message| format!("{message}\n")).collect();
        let replacing = self.path.with_extension("jsonl.new");
        if let Err(e) = std::fs::write(&replacing, lines).and_then(|_| std::fs::rename(&replacing, &self.path)) {
            log::error!("Can't save the compacted conversation to {}: {e}", self.path.display());
        }
    }
}

impl Builtin {
    fn system_prompt(&self) -> String {
        format!("{}\n\n{}", self.base.system_prompt(), skills::prompt(&skills::find(&self.skills_dir)))
    }

    fn conversation(&self, session: &str) -> Conversation {
        Conversation { path: self.session_dir.join(format!("{session}.jsonl")) }
    }

    /// Runs [text] in [before], the conversation open when it was sent (None: a new one).
    async fn ask_locked(&self, text: &str, before: Option<String>, on_event: EventHandler<'_>) -> Answer {
        let session = before.clone().unwrap_or_else(|| (self.new_session_id)());
        on_event(Event::Session(session.clone()));
        let conversation = self.conversation(&session);
        let reply = tokio::time::timeout(self.base.timeout, self.converse(&session, &conversation, text, on_event)).await
            .unwrap_or_else(|_| {
                log::error!("{} timed out after {}s", self.base.name, self.base.timeout.as_secs());
                Answer::Saambha(TIMEOUT_REPLY.into())
            });
        self.base.sessions.keep(before.as_deref(), &session);
        reply
    }

    /// The model's next message, retrying an error that may pass.
    async fn complete(&self, messages: &[Value], tools: &[Value], effort: &str) -> Result<Value, String> {
        let mut retries = 0;
        loop {
            match self.chat.complete(&self.base.model.get(), effort, messages, tools).await {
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

    /// If [messages] (the system prompt, then the conversation) with [tools] take more than [past] tokens,
    /// has the model summarize all but the last [keep]'s worth and keeps that summary in their place.
    async fn compact_past(&self, conversation: &Conversation, messages: &mut Vec<Value>, tools: &[Value], past: usize,
                          keep: usize) -> Result<(), String> {
        let used = compaction::used(messages, tools);
        if used <= past {
            return Ok(());
        }
        let Some(plan) = compaction::plan(&messages[1..], keep) else { return Ok(()) };
        let summary = self.complete(&compaction::request(&plan), &[], "off").await
            .and_then(|message| message["content"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
                .ok_or_else(|| "it summarized nothing".to_string()))?;
        let compacted: Vec<Value> = [compaction::summary_message(&summary)].into_iter().chain(plan.keep).collect();
        conversation.replace(&compacted);
        messages.truncate(1);
        messages.extend(compacted);
        log::info!("Compacted the conversation from about {used} tokens to {}", compaction::used(messages, tools));
        Ok(())
    }

    /// Asks the model in [session], runs the tools it calls, and asks again until it answers. Each step is saved
    /// whole (the model's message with what its tools gave back), so a timeout leaves the conversation
    /// as it was after the last.
    async fn converse(&self, session: &str, conversation: &Conversation, text: &str, on_event: EventHandler<'_>) -> Answer {
        let user = json!({"role": "user", "content": text});
        conversation.append(std::slice::from_ref(&user));
        let mut messages = vec![json!({"role": "system", "content": self.system_prompt()})];
        messages.extend(conversation.load());
        let tools = tools::definitions();
        let mut acted = false;
        loop {
            let past = (self.context_window as f64 * self.auto_compact) as usize;
            if let Err(why) = self.compact_past(conversation, &mut messages, &tools, past, self.context_window / 4).await {
                log::warn!("Can't compact the conversation: {why}");
            }
            let message = match self.complete(&messages, &tools, &self.base.effort.get()).await {
                Ok(message) => message,
                Err(why) => {
                    log::error!("The model failed: {why}");
                    return Answer::Saambha(format!("Sorry, something went wrong: {why}"));
                }
            };
            let said = message["content"].as_str().unwrap_or_default().trim().to_string();
            if !said.is_empty() {
                on_event(Event::Text(said.clone()));
            }
            let calls = message["tool_calls"].as_array().cloned().unwrap_or_default();
            let mut step = vec![json!({"role": "assistant", "content": said})];
            if calls.is_empty() {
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
            for call in &calls {
                let name = call["function"]["name"].as_str().unwrap_or_default();
                let args = match &call["function"]["arguments"] {
                    Value::String(args) => serde_json::from_str(args).unwrap_or(Value::Null),
                    args => args.clone(),
                };
                on_event(Event::ToolUse(super::step(name, &args)));
                let result = self.tools.run(name, &args, session).await;
                step.push(json!({"role": "tool", "tool_call_id": call["id"], "content": result}));
            }
            conversation.append(&step);
            messages.extend(step);
        }
    }
}

impl Assistant for Builtin {
    fn knows(&self, session: &str) -> bool {
        self.session_dir.join(format!("{session}.jsonl")).is_file()
    }

    fn ask<'a>(&'a self, text: &'a str, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(async move {
            let session = self.base.sessions.load(); // the one open now, not once its turn comes
            let _one_at_a_time = self.base.lock.lock().await;
            self.ask_locked(text, session, on_event).await
        })
    }

    fn reset(&self) {
        self.base.sessions.clear();
    }

    fn compact(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let _one_at_a_time = self.base.lock.lock().await;
            let session = self.base.sessions.load().ok_or("there's no conversation to compact")?;
            let conversation = self.conversation(&session);
            let mut messages = vec![json!({"role": "system", "content": self.system_prompt()})];
            messages.extend(conversation.load());
            let tools = tools::definitions();
            // Asked for, it keeps a quarter of what's there, however little.
            let keep = compaction::used(&messages, &tools) / 4;
            self.compact_past(&conversation, &mut messages, &tools, 0, keep).await
        })
    }

    fn session(&self) -> Option<String> {
        self.base.session()
    }

    fn resume(&self, session: &str) {
        self.base.resume(session);
    }

    fn branch(&self, from: &str) -> Result<String, String> {
        let session = (self.new_session_id)();
        crate::agent::copy_session(&self.conversation(from).path, &self.conversation(&session).path, from, &session)?;
        self.base.resume(&session);
        Ok(session)
    }

    fn context(&self) -> Option<Context> {
        let mut messages = vec![json!({"role": "system", "content": self.system_prompt()})];
        if let Some(session) = self.base.session() {
            messages.extend(self.conversation(&session).load());
        }
        Some(Context { used: compaction::used(&messages, &tools::definitions()), window: self.context_window })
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
        fn complete<'a>(&'a self, model: &'a str, effort: &'a str, messages: &'a [Value], tools: &'a [Value])
                        -> BoxFuture<'a, Result<Value, ChatError>> {
            self.requests.lock().unwrap().push(json!({"model": model, "effort": effort, "messages": messages, "tools": tools}));
            Box::pin(async move {
                if self.hang.load(Ordering::SeqCst) {
                    std::future::pending::<()>().await;
                }
                let scripted = self.script.lock().unwrap().pop_front();
                scripted.unwrap_or_else(|| {
                    let asked = messages.iter().rfind(|m| m["role"] == "user").unwrap()["content"].as_str().unwrap();
                    Ok(json!({"role": "assistant", "content": format!("You said: {asked}")}))
                })
            })
        }
    }

    fn builtin(fakes: &Fakes, chat: Arc<FakeChat>) -> Builtin {
        let n = Arc::new(AtomicUsize::new(0));
        Builtin {
            base: harness(fakes, "builtin", "gemma4:e4b", "off"),
            chat,
            tools: Tools::new(fakes.workspace.clone(), fakes.dir.path().join("home"), fakes.dir.path().to_path_buf()),
            skills_dir: fakes.workspace.join("skills"),
            session_dir: fakes.dir.path().join("sessions"),
            new_session_id: Box::new(move || format!("session-{}", n.fetch_add(1, Ordering::SeqCst) + 1)),
            context_window: 16384,
            auto_compact: 0.75,
        }
    }

    async fn ask(builtin: &Builtin, text: &str) -> (Answer, Vec<Event>) {
        let events = Mutex::new(Vec::new());
        let reply = builtin.ask(text, &|e| events.lock().unwrap().push(e)).await;
        (reply, events.into_inner().unwrap())
    }

    #[tokio::test]
    async fn a_reply() {
        let fakes = Fakes::default();

        let (reply, events) = ask(&builtin(&fakes, Arc::default()), "hello").await;

        assert_eq!(reply, Answer::Agent("You said: hello".into()));
        assert_eq!(events, [Event::Session("session-1".into()), Event::Text("You said: hello".into())]);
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
        assert_eq!(events, [Event::Session("session-1".into()), Event::ToolUse("skill spotify".into()), Event::Text("Playing music".into())]);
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
        assert_eq!(events, [Event::Session("session-1".into()), Event::Text("I will set the default sink to 91.".into()), Event::ToolUse("bash: echo 91".into()), Event::Text("Switched it".into())]);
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

        assert_eq!(ask(&builtin(&fakes, chat.clone()), "hello").await.0, Answer::Saambha("Sorry, something went wrong: model \"m\" not found".into()));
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

        assert_eq!(ask(&builtin, "hello").await.0, Answer::Saambha("Sorry, something went wrong: connection refused".into()));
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
        std::fs::write(fakes.dir.path().join("session_id"), "session-1").unwrap();
        conversation
    }

    #[tokio::test]
    async fn a_long_conversation_is_compacted_into_a_summary_and_the_recent_messages() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let mut builtin = builtin(&fakes, chat.clone());
        builtin.context_window = 4000;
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

        builtin.compact().await.unwrap();

        let saved = conversation.load();
        assert_eq!(saved[0], compaction::summary_message("## Facts and preferences\n- locker 4821"));
        assert!(saved.len() < 8 * 2);
    }

    #[tokio::test]
    async fn a_failed_summary_leaves_the_conversation_as_it_was() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        let mut builtin = builtin(&fakes, chat.clone());
        builtin.context_window = 4000;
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
    async fn a_follow_up_continues_the_conversation_and_reset_starts_a_new_one() {
        let fakes = Fakes::default();
        let chat = Arc::new(FakeChat::default());
        chat.calls("", &[("bash", json!({"command": "echo 4821"}))]);
        let builtin = builtin(&fakes, chat.clone());

        ask(&builtin, "first").await;
        ask(&builtin, "second").await;
        assert!(builtin.session().is_some());
        builtin.reset();
        ask(&builtin, "third").await;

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
        let earlier = builtin.session().unwrap();
        builtin.reset();
        ask(&builtin, "something else").await;

        builtin.resume(&earlier);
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
        let earlier = builtin.session().unwrap();

        let branch = builtin.branch(&earlier).unwrap();
        ask(&builtin, "What was it?").await;

        assert_eq!(builtin.session(), Some(branch));
        let said: Vec<Value> = chat.last_messages()[1..].iter().map(|m| m["content"].clone()).collect();
        assert_eq!(said, ["My locker code is 4821.", "You said: My locker code is 4821.", "What was it?"]);
        assert_eq!(builtin.conversation(&earlier).load().len(), 2);
    }

    #[tokio::test]
    async fn the_context_used_is_the_prompt_the_tools_and_the_conversation() {
        let fakes = Fakes::default();
        let builtin = builtin(&fakes, Arc::default());
        let fresh = builtin.context().unwrap();

        ask(&builtin, &"word ".repeat(400)).await;

        let after = builtin.context().unwrap();
        assert_eq!((fresh.window, after.window), (16384, 16384));
        assert!(fresh.used > 500 && after.used > fresh.used + 2 * 400 * 5 / 4, "{fresh:?} {after:?}");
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

        assert_eq!(ask(&builtin, "hello").await.0, Answer::Saambha(TIMEOUT_REPLY.into()));
        chat.hang.store(false, Ordering::SeqCst);
        assert_eq!(ask(&builtin, "again").await.0, Answer::Agent("You said: again".into()));

        assert_eq!(chat.last_messages()[1..], [json!({"role": "user", "content": "hello"}), json!({"role": "user", "content": "again"})]);
    }
}
