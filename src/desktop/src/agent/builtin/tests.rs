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
    fn complete<'a>(&'a self, model: &'a str, effort: &'a str, messages: &'a [Value], tools: &'a [Value])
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

    let reply = builtin.ask_with("c1", "hello", &options, &|_| {}).await;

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

    builtin(&fakes, chat.clone()).ask_with("c1", "hello", &Options { system_prompt: Some("Be terse.".into()), picks: Some(picks), ..Options::default() }, &|_| {}).await;

    let request = chat.requests.lock().unwrap()[0].clone();
    assert_eq!((&request["model"], &request["effort"]), (&json!("gemma4:12b"), &json!("low")));
    assert!(request["messages"][0]["content"].as_str().unwrap().starts_with("Be terse.\n\n<skills>"));
}

// CMD-2
#[tokio::test]
async fn a_run_stops_at_its_turn_limit_and_has_only_the_tools_it_was_given() {
    let fakes = Fakes::default();
    let chat = Arc::new(FakeChat::default());
    chat.calls("", &[("bash", json!({"command": "true"}))]).calls("", &[("bash", json!({"command": "true"}))]);
    let options = Options { max_turns: Some(1), tools: Some(vec!["read".into()]), ..Options::default() };

    let reply = builtin(&fakes, chat.clone()).ask_with("c1", "go", &options, &|_| {}).await;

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

    let reply = builtin(&fakes, chat.clone()).ask_with("c1", "show me", &options, &|_| {}).await;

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

#[tokio::test]
async fn a_run_whose_mcp_server_cannot_start_says_so() {
    let fakes = Fakes::default();
    let server = crate::agent::McpServer::Stdio { command: "/no/such".into(), args: Vec::new(), env: Default::default() };
    let options = Options { mcp_servers: [("x".to_string(), server)].into(), ..Options::default() };

    let reply = builtin(&fakes, Arc::default()).ask_with("c1", "go", &options, &|_| {}).await;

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
    assert_eq!(events, [Event::Text("You said: hello".into())]);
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
    assert_eq!(events, [Event::ToolUse("skill spotify".into()), Event::Text("Playing music".into())]);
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
    assert_eq!(events, [Event::Text("I will set the default sink to 91.".into()), Event::ToolUse("bash: echo 91".into()), Event::Text("Switched it".into())]);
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

    builtin.branch("c1", "c2").await.unwrap();
    builtin.ask("c2", "What was it?", &|_| {}).await;

    let said: Vec<Value> = chat.last_messages()[1..].iter().map(|m| m["content"].clone()).collect();
    assert_eq!(said, ["My locker code is 4821.", "You said: My locker code is 4821.", "What was it?"]);
    assert_eq!(builtin.conversation("session-1").load().len(), 2);
    assert!(builtin.branch("none", "c3").await.is_err());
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

    builtin.auto_compact.set(0.5);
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
