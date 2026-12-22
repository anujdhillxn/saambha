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

pub struct Builtin {
    pub base: Harness,
    pub chat: Arc<dyn Chat>,
    pub tools: Tools,
    pub mcp: Mcp,
    pub session_dir: PathBuf,
    pub new_session_id: Box<dyn Fn() -> String + Send + Sync>,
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
    async fn ask_locked(&self, conversation: &str, text: &str, options: &Options, on_event: EventHandler<'_>) -> Answer {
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
        tokio::time::timeout(self.base.timeout, self.converse(conversation, &messages, text, options, on_event)).await
            .unwrap_or_else(|_| {
                log::error!("{} timed out after {}s", self.base.name, self.base.timeout.as_secs());
                Answer::Error(TIMEOUT_REPLY.into())
            })
    }

    /// [model]'s answer, retrying an error that may pass.
    async fn complete(&self, model: &str, messages: &[Value], tools: &[Value], effort: &str) -> Result<Completion, String> {
        let mut retries = 0;
        loop {
            match self.chat.complete(model, effort, messages, tools).await {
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
    async fn compact_past(&self, model: &str, conversation: &Conversation, messages: &mut Vec<Value>, tools: &[Value], past: usize,
                          keep: usize) -> Result<(), String> {
        let counted = compaction::used(messages, tools);
        let used = conversation.used().unwrap_or(counted);
        if used <= past {
            return Ok(());
        }
        // The messages are counted, not the model's tokens: [keep] in the model's, as counted.
        let keep = keep * counted / used.max(1);
        let Some(plan) = compaction::plan(&messages[1..], keep) else { return Ok(()) };
        let summary = self.complete(model, &compaction::request(&plan), &[], "off").await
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
    async fn converse(&self, id: &str, conversation: &Conversation, text: &str, options: &Options, on_event: EventHandler<'_>) -> Answer {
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
            let window = self.ollama.context_length(&picks.model).await.unwrap_or(UNKNOWN_WINDOW);
            conversation.set_window(window);
            let past = (window as f64 * self.auto_compact.get()) as usize;
            if let Err(why) = self.compact_past(&picks.model, conversation, &mut messages, &tools, past, window / 4).await {
                log::warn!("Can't compact the conversation: {why}");
            }
            let message = match self.complete(&picks.model, &messages, &tools, &picks.effort).await {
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
                let result = match tools.iter().any(|tool| tool["function"]["name"] == name) {
                    true if servers.has(name) => {
                        let output = servers.call(name, &args).await;
                        images.extend(output.images);
                        output.text
                    }
                    true => self.tools.run(name, &args, id).await,
                    false => format!("Error: there's no tool {name:?}"),
                };
                step.push(json!({"role": "tool", "tool_call_id": call["id"], "content": result}));
            }
            // A tool's message is text only, so the images its MCP tools gave come after, as the user's.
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

    fn ask_with<'a>(&'a self, conversation: &'a str, text: &'a str, options: &'a Options, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(self.base.one_at_a_time(conversation, self.ask_locked(conversation, text, options, on_event)))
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
            let keep = compaction::used(&messages, &tools) / 4;
            self.compact_past(&model, &conversation, &mut messages, &tools, 0, keep).await
        }))
    }

    fn branch<'a>(&'a self, from: &'a str, to: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { self.base.branch(from, to, &(self.new_session_id)(), |session| self.conversation(session).path) })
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
mod tests;
