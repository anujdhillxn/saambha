//! The pi harness (https://pi.dev): `pi --mode json` in the workspace.
//!
//! pi gets saambha's prompt appended to its own, the skills in skills_dir (listed in its system prompt;
//! the model reads a skill's SKILL.md when it uses it), and the extensions given (.pi/guard.ts blocks
//! sudo and rm -rf). Saambha picks the session id, so a follow-up continues the same session.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::BoxFuture;
use crate::agent::{Answer, Assistant, DONE_REPLY, Event, EventHandler, Harness, SILENT_REPLY, TIMEOUT_REPLY, step, why_it_failed};

pub struct Pi {
    pub base: Harness,
    pub binary: String,
    pub skills_dir: PathBuf,
    pub extensions: Vec<PathBuf>,
    pub session_dir: PathBuf,
    pub new_session_id: Box<dyn Fn() -> String + Send + Sync>,
}

/// pi's models.json [config] with Ollama's [model] in it, keeping the other entries.
///
/// It's marked a reasoning model, so pi passes on its thinking level, "off" as Ollama's "none": told
/// nothing, models like Gemma 4 think at length anyway.
pub fn with_ollama_model(mut config: Value, url: &str, model: &str, context: u64) -> Value {
    if !config.is_object() {
        config = json!({});
    }
    let provider = config["providers"]["ollama"].take();
    let mut models: Vec<Value> = provider["models"].as_array().cloned().unwrap_or_default();
    models.retain(|m| m["id"] != model);
    models.push(json!({"id": model, "contextWindow": context, "reasoning": true, "thinkingLevelMap": {"off": "none"}}));
    let mut provider = if provider.is_object() { provider } else { json!({}) };
    provider["baseUrl"] = json!(format!("{}/v1", url.trim_end_matches('/')));
    provider["api"] = json!("openai-completions");
    provider["apiKey"] = json!("ollama");
    provider["models"] = json!(models);
    config["providers"]["ollama"] = provider;
    config
}

/// Tells pi about Ollama's [model], in its models.json at [path], if it doesn't know it as it should.
pub fn ensure_ollama_model(path: &Path, url: &str, model: &str, context: u64) -> std::io::Result<()> {
    let config: Value = std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(json!({}));
    let wanted = with_ollama_model(config.clone(), url, model, context);
    if wanted != config {
        std::fs::create_dir_all(path.parent().expect("pi's config folder"))?;
        std::fs::write(path, serde_json::to_string_pretty(&wanted).expect("pi's models as JSON") + "\n")?;
        log::info!("Told pi about {model} in {}", path.display());
    }
    Ok(())
}

impl Pi {
    /// Runs [text] in [before], the conversation open when it was sent (None: a new one).
    async fn ask_locked(&self, text: &str, before: Option<String>, on_event: EventHandler<'_>) -> Answer {
        let session = before.clone().unwrap_or_else(|| (self.new_session_id)());
        on_event(Event::Session(session.clone()));
        let reply = self.run(text, &session, on_event).await;
        self.base.sessions.keep(before.as_deref(), &session);
        reply
    }

    async fn run(&self, text: &str, session: &str, on_event: EventHandler<'_>) -> Answer {
        let mut cmd: Vec<String> = vec![
            self.binary.clone(), "--mode".into(), "json".into(), "--print".into(),
            "--model".into(), self.base.model.get(),
            "--thinking".into(), self.base.effort.clone(),
            "--session-id".into(), session.into(),
            "--session-dir".into(), self.session_dir.to_string_lossy().into(),
            "--append-system-prompt".into(), self.base.system_prompt(),
            "--skill".into(), self.skills_dir.to_string_lossy().into(),
            "--no-context-files".into(), // the repo's CLAUDE.md is for developing saambha, not for the assistant
        ];
        for extension in &self.extensions {
            cmd.extend(["--extension".into(), extension.to_string_lossy().into()]);
        }
        cmd.extend(["--".into(), text.into()]); // so a message starting with "-" isn't read as an option

        let (mut reply, mut error, mut acted) = (String::new(), None::<String>, false);
        let run = self.base.run(&cmd, session, &mut |event: &Value| match event["type"].as_str() {
            Some("tool_execution_start") => {
                acted = true;
                on_event(Event::ToolUse(step(event["toolName"].as_str().unwrap_or("tool"), &event["args"])));
            }
            Some("message_end") if event["message"]["role"] == "assistant" => {
                let message = &event["message"];
                if message["stopReason"] == "error" {
                    // pi retries on its own; this sticks only if nothing better follows.
                    error = Some(message["errorMessage"].as_str().unwrap_or("unknown error").to_string());
                    return;
                }
                let said: String = message["content"].as_array().into_iter().flatten()
                    .filter(|block| block["type"] == "text")
                    .filter_map(|block| block["text"].as_str())
                    .collect();
                let said = said.trim();
                if !said.is_empty() {
                    on_event(Event::Text(said.to_string()));
                }
                if message["stopReason"] != "toolUse" {
                    // the last word, not what it says on the way
                    reply = said.to_string();
                    error = None;
                }
            }
            _ => {}
        }).await;
        if run.timed_out {
            return Answer::Saambha(TIMEOUT_REPLY.into());
        }
        if run.code != Some(0) && reply.is_empty() && error.is_none() {
            // e.g. not logged in: pi says why on stderr ("No API key found for anthropic.")
            error = Some(why_it_failed("pi", &run));
        }
        match error {
            Some(why) if reply.is_empty() => {
                log::error!("pi failed: {why}");
                Answer::Saambha(format!("Sorry, something went wrong: {why}"))
            }
            _ if !reply.is_empty() => Answer::Agent(reply),
            _ if acted => Answer::Saambha(DONE_REPLY.into()),
            _ => {
                log::warn!("pi's model ended without a word or a command");
                Answer::Saambha(SILENT_REPLY.into())
            }
        }
    }
}

impl Assistant for Pi {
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

    fn session(&self) -> Option<String> {
        self.base.session()
    }

    fn resume(&self, session: &str) {
        self.base.resume(session);
    }

    /// pi names a session's file by when it started and its id.
    fn branch(&self, from: &str) -> Result<String, String> {
        let file = std::fs::read_dir(&self.session_dir).into_iter().flatten().flatten().map(|entry| entry.path())
            .find(|path| path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(&format!("{from}.jsonl"))))
            .ok_or_else(|| format!("pi has no session {from}"))?;
        let session = (self.new_session_id)();
        let name = file.file_name().expect("a file name").to_string_lossy().replace(from, &session);
        crate::agent::copy_session(&file, &self.session_dir.join(name), from, &session)?;
        self.base.resume(&session);
        Ok(session)
    }

    fn busy(&self) -> bool {
        self.base.busy()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::*;
    use crate::agent::tests::{Fakes, fake, harness, real_workspace};

    fn pi(fakes: &Fakes) -> Pi {
        let n = Arc::new(AtomicUsize::new(0));
        Pi {
            base: harness(fakes, "pi", "anthropic/test-model", "medium"),
            binary: fake("pi"),
            skills_dir: fakes.workspace.join("skills"),
            extensions: vec![real_workspace().join(".pi/guard.ts")],
            session_dir: fakes.dir.path().join("pi-sessions"),
            new_session_id: Box::new(move || format!("session-{}", n.fetch_add(1, Ordering::SeqCst) + 1)),
        }
    }

    #[tokio::test]
    async fn a_branch_carries_on_a_copy_of_the_session() {
        let fakes = Fakes::default();
        let pi = pi(&fakes);
        let dir = fakes.dir.path().join("pi-sessions");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("2026-01-01T00-00-00-000Z_session-9.jsonl"), "{\"id\":\"session-9\"}\n").unwrap();

        assert_eq!(pi.branch("session-9").unwrap(), "session-1");
        ask(&pi, "over here").await;

        assert_eq!(std::fs::read_to_string(dir.join("2026-01-01T00-00-00-000Z_session-1.jsonl")).unwrap(), "{\"id\":\"session-1\"}\n");
        assert_eq!(fakes.calls("pi")[0].after("--session-id"), "session-1");
        assert!(pi.branch("session-none").is_err());
    }

    async fn ask(pi: &Pi, text: &str) -> (Answer, Vec<Event>) {
        let events = Mutex::new(Vec::new());
        let reply = pi.ask(text, &|e| events.lock().unwrap().push(e)).await;
        (reply, events.into_inner().unwrap())
    }

    #[tokio::test]
    async fn returns_the_reply_and_streams_events() {
        let fakes = Fakes::default();

        let (reply, events) = ask(&pi(&fakes), "play music").await;

        assert_eq!(reply, Answer::Agent(r#"{"say":"You said: play music"}"#.into()));
        assert_eq!(events, [Event::Session("session-1".into()), Event::ToolUse("skill spotify".into()), Event::Text(r#"{"say":"You said: play music"}"#.into())]);
    }

    #[tokio::test]
    async fn the_reply_is_the_last_word_not_what_it_said_on_the_way() {
        let fakes = Fakes::default();
        fakes.set_mode("pi", "narrate");

        let (reply, events) = ask(&pi(&fakes), "move the sound").await;

        assert_eq!(reply, Answer::Agent("Switched it".into()));
        assert!(events.contains(&Event::Text("I will set the default sink to 91.".into()))); // shown as it works
        assert!(events.contains(&Event::ToolUse("bash: pactl set-default-sink 91".into())));
    }

    #[tokio::test]
    async fn ending_without_a_word_says_its_done() {
        let fakes = Fakes::default();
        fakes.set_mode("pi", "narrate-mute");

        assert_eq!(ask(&pi(&fakes), "move the sound").await.0, Answer::Saambha(DONE_REPLY.into()));
    }

    #[tokio::test]
    async fn doing_nothing_at_all_isnt_called_done() {
        let fakes = Fakes::default();
        fakes.set_mode("pi", "mute");

        assert_eq!(ask(&pi(&fakes), "Play Tension").await.0, Answer::Saambha(SILENT_REPLY.into()));
    }

    #[tokio::test]
    async fn runs_in_the_workspace_with_prompt_skills_and_guard() {
        let fakes = Fakes::default();

        ask(&pi(&fakes), "hi").await;

        let [call] = fakes.calls("pi").try_into().unwrap();
        assert_eq!(call.cwd, fakes.workspace);
        assert!(call.after("--mode") == "json" && call.args.iter().any(|a| a == "--print"));
        assert_eq!(call.after("--model"), "anthropic/test-model");
        assert_eq!(call.after("--thinking"), "medium");
        assert_eq!(call.after("--append-system-prompt"), "Be Saambha in /workspace.");
        assert_eq!(call.after("--skill"), fakes.workspace.join("skills").to_str().unwrap());
        assert_eq!(call.after("--extension"), real_workspace().join(".pi/guard.ts").to_str().unwrap());
        assert!(call.args.iter().any(|a| a == "--no-context-files"));
        assert_eq!(call.after("--session-dir"), fakes.dir.path().join("pi-sessions").to_str().unwrap());
        assert_eq!(call.args[call.args.len() - 2..], ["--", "hi"]);
    }

    #[tokio::test]
    async fn a_message_starting_with_a_dash_is_not_an_option() {
        let fakes = Fakes::default();

        assert_eq!(ask(&pi(&fakes), "--help me").await.0, Answer::Agent(r#"{"say":"You said: --help me"}"#.into()));
    }

    #[tokio::test]
    async fn a_follow_up_continues_the_same_session_and_reset_starts_a_new_one() {
        let fakes = Fakes::default();
        let pi = pi(&fakes);

        ask(&pi, "first").await;
        ask(&pi, "second").await;
        assert!(pi.session().is_some());
        pi.reset();
        ask(&pi, "third").await;

        let sessions: Vec<String> = fakes.calls("pi").iter().map(|c| c.after("--session-id").to_string()).collect();
        assert_eq!(sessions, ["session-1", "session-1", "session-2"]);
    }

    #[tokio::test]
    async fn an_earlier_session_is_carried_on() {
        let fakes = Fakes::default();
        let pi = pi(&fakes);

        pi.resume("session-9");
        ask(&pi, "again").await;

        let [call] = fakes.calls("pi").try_into().unwrap();
        assert_eq!((call.after("--session-id"), call.conversation.as_str()), ("session-9", "session-9"));
    }

    #[tokio::test]
    async fn a_model_error_is_reported_unless_a_retry_succeeds() {
        let fakes = Fakes::default();
        let pi = pi(&fakes);

        fakes.set_mode("pi", "error");
        assert_eq!(ask(&pi, "hello").await.0, Answer::Saambha("Sorry, something went wrong: Connection error.".into()));
        fakes.set_mode("pi", "retry");
        assert_eq!(ask(&pi, "hello").await.0, Answer::Agent(r#"{"say":"You said: hello"}"#.into()));
    }

    #[tokio::test]
    async fn not_logged_in() {
        let fakes = Fakes::default();
        fakes.set_mode("pi", "no-auth");

        assert_eq!(ask(&pi(&fakes), "hello").await.0, Answer::Saambha("Sorry, something went wrong: No API key found for anthropic.".into()));
    }

    #[tokio::test]
    async fn a_hung_pi_is_killed_after_the_timeout() {
        let fakes = Fakes::default();
        let mut pi = pi(&fakes);
        pi.base.timeout = Duration::from_secs(1);
        fakes.set_mode("pi", "hang");

        let reply = tokio::time::timeout(Duration::from_secs(5), ask(&pi, "hello")).await.unwrap().0;

        assert_eq!(reply, Answer::Saambha(TIMEOUT_REPLY.into()));
    }

    #[test]
    fn an_ollama_model_is_added_to_pis_models_keeping_the_rest() {
        let config = json!({"providers": {"anthropic": {"apiKey": "k"}, "ollama": {"models": [
            {"id": "other:1b", "contextWindow": 4096}, {"id": "gemma:4b", "contextWindow": 4096}]}}});

        let updated = with_ollama_model(config, "http://127.0.0.1:11434/", "gemma:4b", 16384);

        assert_eq!(updated["providers"]["anthropic"], json!({"apiKey": "k"}));
        let ollama = &updated["providers"]["ollama"];
        assert_eq!((&ollama["baseUrl"], &ollama["api"]), (&json!("http://127.0.0.1:11434/v1"), &json!("openai-completions")));
        assert_eq!(ollama["models"], json!([
            {"id": "other:1b", "contextWindow": 4096},
            {"id": "gemma:4b", "contextWindow": 16384, "reasoning": true, "thinkingLevelMap": {"off": "none"}},
        ]));
    }

    #[test]
    fn pis_models_are_written_only_when_they_need_to_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent/models.json");

        ensure_ollama_model(&path, "http://127.0.0.1:11434", "gemma:4b", 16384).unwrap();
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        ensure_ollama_model(&path, "http://127.0.0.1:11434", "gemma:4b", 16384).unwrap();

        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), written);
        let config: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(config["providers"]["ollama"]["models"][0]["id"], "gemma:4b");
    }
}
