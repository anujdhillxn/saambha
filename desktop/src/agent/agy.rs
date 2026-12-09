//! The Antigravity CLI harness (https://antigravity.google/docs/cli): `agy -p` in a workspace of its own.
//!
//! agy reads its rules (AGENTS.md) from every folder up to the repo root, so it runs in its own folder,
//! outside this repo, whose developer guide it would otherwise follow. Before each command Saambha writes
//! there what agy reads: the system prompt as AGENTS.md, the guard (.agy/hooks.json in the agent's
//! workspace, which blocks sudo and rm -rf) and each skill's SKILL.md. They're copies, as agy skips
//! symlinks, and it loads them only in a folder it trusts, which its settings name.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::BoxFuture;
use crate::agent::{Answer, Assistant, Event, EventHandler, Harness, TIMEOUT_REPLY, Usage, step, why_it_failed};

pub struct Agy {
    /// Its workspace is agy's own folder.
    pub base: Harness,
    pub binary: String,
    pub skills_dir: PathBuf,
    /// The hooks.json with the guard.
    pub guard: PathBuf,
    /// Where agy keeps its conversations, one <id>.db each.
    pub conversations: PathBuf,
    /// The conversations it ran, besides those kept there.
    ran: std::sync::Mutex<Vec<String>>,
}

impl Agy {
    /// Makes agy's folder, and has agy trust it in its settings at [agy_settings] (its conversations are
    /// kept next to them).
    pub fn new(base: Harness, binary: String, skills_dir: PathBuf, guard: PathBuf, agy_settings: &Path) -> Result<Agy, String> {
        std::fs::create_dir_all(&base.workspace).map_err(|e| format!("Can't make {}: {e}", base.workspace.display()))?;
        trust(agy_settings, &base.workspace)?;
        let conversations = agy_settings.parent().expect("agy's settings folder").join("conversations");
        Ok(Agy { base, binary, skills_dir, guard, conversations, ran: Default::default() })
    }

    /// Writes the prompt, guard and skills into agy's folder, as they are now.
    fn prepare(&self) -> Result<(), String> {
        let folder = &self.base.workspace;
        let write = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().expect("a folder")).and_then(|_| std::fs::write(path, text))
                .map_err(|e| format!("can't write {}: {e}", path.display()))
        };
        write(&folder.join("AGENTS.md"), &self.base.system_prompt())?;
        let guard = std::fs::read_to_string(&self.guard).map_err(|e| format!("can't read {}: {e}", self.guard.display()))?;
        write(&folder.join(".agents/hooks.json"), &guard)?;

        let skills = folder.join(".agents/skills");
        let _ = std::fs::remove_dir_all(&skills); // so a removed skill goes too; the folder is only ever these copies
        for entry in std::fs::read_dir(&self.skills_dir).into_iter().flatten().flatten() {
            if let Ok(text) = std::fs::read_to_string(entry.path().join("SKILL.md")) {
                write(&skills.join(entry.file_name()).join("SKILL.md"), &text)?;
            }
        }
        Ok(())
    }

    /// Runs [text] in [session], the conversation open when it was sent.
    async fn ask_locked(&self, text: &str, session: Option<&str>, on_event: EventHandler<'_>) -> Answer {
        if let Err(why) = self.prepare() {
            log::error!("Can't set up agy's folder: {why}");
            return Answer::Saambha(format!("Sorry, something went wrong: {why}"));
        }
        let mut outcome = self.run(text, session, session, on_event).await;
        if outcome.is_err() && session.is_some() {
            // e.g. the saved conversation no longer exists (or is another harness's): start fresh rather than fail.
            log::warn!("Resume failed, retrying in a new conversation");
            outcome = self.run(text, None, session, on_event).await;
        }
        outcome.unwrap_or_else(|why| Answer::Saambha(format!("Sorry, something went wrong: {why}")))
    }

    /// The reply to [text] in [session] (None: a new one), or why it failed. The conversation it ran in
    /// is kept as the open one unless another than [opened] was opened meanwhile.
    async fn run(&self, text: &str, session: Option<&str>, opened: Option<&str>, on_event: EventHandler<'_>)
                 -> Result<Answer, String> {
        let effort = match self.base.effort.get() {
            off if off == "off" => "low".to_string(), // agy can't turn it off
            effort => effort,
        };
        let mut cmd: Vec<String> = [
            &self.binary, "-p", text,
            "--output-format", "stream-json",
            "--model", &self.base.model.get(),
            "--effort", &effort,
            "--dangerously-skip-permissions", // nobody is there to ask; the guard still blocks what it should
        ].map(String::from).into();
        if let Some(session) = session {
            log::info!("Resuming conversation {session}");
            cmd.extend(["-r".to_string(), session.to_string()]);
        }

        let (mut reply, mut said, mut error, mut succeeded) = (String::new(), String::new(), None::<String>, false);
        let run = self.base.run(&cmd, session.unwrap_or_default(), &mut |event: &Value| match event["event"].as_str() {
            Some("init") => {
                if let Some(id) = event["conversation_id"].as_str() {
                    on_event(Event::Session(id.to_string()));
                }
            }
            Some("step_update") => {
                let update = &event["step_update"];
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
                    if let Some(id) = result["conversation_id"].as_str() {
                        self.base.sessions.keep(opened, id);
                        self.ran.lock().unwrap().push(id.to_string());
                    }
                    on_event(Event::Usage(usage(result)));
                } else {
                    error = result["error"].as_str().map(String::from);
                }
            }
            _ => {}
        }).await;
        if run.timed_out {
            return Ok(Answer::Saambha(TIMEOUT_REPLY.into()));
        }
        if succeeded && run.code == Some(0) {
            return Ok(Answer::Agent(reply));
        }
        Err(error.unwrap_or_else(|| why_it_failed("agy", &run))) // e.g. not logged in: agy says why on stderr
    }
}

impl Assistant for Agy {
    fn knows(&self, session: &str) -> bool {
        self.ran.lock().unwrap().iter().any(|ran| ran == session) || self.conversations.join(format!("{session}.db")).is_file()
    }

    fn ask<'a>(&'a self, text: &'a str, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(async move {
            let session = self.base.sessions.load(); // the one open now, not once its turn comes
            let _one_at_a_time = self.base.lock.lock().await;
            self.ask_locked(text, session.as_deref(), on_event).await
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

    fn branch(&self, _from: &str) -> Result<String, String> {
        Err("agy can't copy a conversation".to_string())
    }

    fn busy(&self) -> bool {
        self.base.busy()
    }
}

/// An agy tool use as the chat lists it, named as the other harnesses' tools are.
fn tool_step(tool: &str, parameters: &Value) -> String {
    match tool {
        "run_command" => step("bash", &json!({"command": parameters["CommandLine"]})),
        "read_file" | "view_file" => step("read", &json!({"path": parameters["Path"].as_str().or(parameters["AbsolutePath"].as_str())})),
        _ => step(tool, parameters),
    }
}

/// What a run took, from its result.
fn usage(result: &Value) -> Usage {
    let tokens = |name: &str| result["usage"][name].as_u64().unwrap_or(0);
    Usage {
        cost_usd: 0.0, // a subscription's, unpriced
        seconds: result["duration_seconds"].as_f64().unwrap_or(0.0),
        turns: result["num_turns"].as_u64().unwrap_or(0),
        input_tokens: tokens("input_tokens"),
        output_tokens: tokens("output_tokens"),
        cache_read_tokens: tokens("cache_read_tokens"),
        cache_write_tokens: 0,
    }
}

/// Adds [folder] to the folders agy trusts in its settings at [path], keeping the rest.
fn trust(path: &Path, folder: &Path) -> Result<(), String> {
    let mut settings: Value = std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(json!({}));
    let folder = json!(folder.to_string_lossy());
    let trusted = settings["trustedWorkspaces"].as_array().cloned().unwrap_or_default();
    if trusted.contains(&folder) {
        return Ok(());
    }
    settings["trustedWorkspaces"] = json!(trusted.into_iter().chain([folder]).collect::<Vec<_>>());
    std::fs::create_dir_all(path.parent().expect("agy's settings folder"))
        .and_then(|_| std::fs::write(path, serde_json::to_string_pretty(&settings).expect("agy's settings as JSON") + "\n"))
        .map_err(|e| format!("Can't have agy trust its folder in {}: {e}", path.display()))?;
    log::info!("agy trusts {} now", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;
    use crate::agent::tests::{Fakes, fake, harness, real_workspace};

    fn agy(fakes: &Fakes) -> Agy {
        Agy::new(harness(fakes, "agy", "gemini-test", "off"), fake("agy"), fakes.workspace.join("skills"),
                 real_workspace().join(".agy/hooks.json"), &fakes.dir.path().join("agy-settings.json")).unwrap()
    }

    async fn ask(agy: &Agy, text: &str) -> (Answer, Vec<Event>) {
        let events = Mutex::new(Vec::new());
        let reply = agy.ask(text, &|e| events.lock().unwrap().push(e)).await;
        (reply, events.into_inner().unwrap())
    }

    #[tokio::test]
    async fn returns_the_reply_and_streams_events() {
        let fakes = Fakes::default();

        let (reply, events) = ask(&agy(&fakes), "play music").await;

        assert_eq!(reply, Answer::Agent(r#"{"say":"You said: play music"}"#.into()));
        assert_eq!(events, [Event::Session("conv-1".into()), Event::ToolUse("skill spotify".into()), Event::Text(r#"{"say":"You said: play music"}"#.into()),
            Event::Usage(Usage { seconds: 2.5, turns: 1, input_tokens: 10, output_tokens: 20, cache_read_tokens: 3000, ..Usage::default() })]);
    }

    #[tokio::test]
    async fn what_it_says_on_the_way_and_the_commands_it_runs_are_shown() {
        let fakes = Fakes::default();
        fakes.set_mode("agy", "narrate");

        let (reply, events) = ask(&agy(&fakes), "move the sound").await;

        assert_eq!(reply, Answer::Agent("Switched it".into()));
        assert!(events.contains(&Event::Text("I will set the default sink to 91.".into())));
        assert!(events.contains(&Event::ToolUse("bash: pactl set-default-sink 91".into())));
    }

    #[tokio::test]
    async fn runs_with_the_model_effort_and_no_one_to_ask() {
        let fakes = Fakes::default();

        ask(&agy(&fakes), "-hi").await;

        let [call] = fakes.calls("agy").try_into().unwrap();
        assert_eq!(call.cwd, fakes.workspace);
        assert_eq!((call.after("-p"), call.after("--output-format")), ("-hi", "stream-json"));
        assert_eq!((call.after("--model"), call.after("--effort")), ("gemini-test", "low")); // agy's least
        assert!(call.args.iter().any(|a| a == "--dangerously-skip-permissions"));
    }

    #[tokio::test]
    async fn its_folder_has_the_prompt_guard_and_skills_and_is_trusted() {
        let fakes = Fakes::default();
        let agy = agy(&fakes);
        std::fs::create_dir_all(fakes.workspace.join(".agents/skills/gone")).unwrap();

        ask(&agy, "hi").await;

        let folder = &fakes.workspace;
        assert_eq!(std::fs::read_to_string(folder.join("AGENTS.md")).unwrap(), "Be Saambha in /workspace.");
        assert_eq!(std::fs::read(folder.join(".agents/hooks.json")).unwrap(), std::fs::read(real_workspace().join(".agy/hooks.json")).unwrap());
        assert_eq!(std::fs::read(folder.join(".agents/skills/spotify/SKILL.md")).unwrap(), std::fs::read(folder.join("skills/spotify/SKILL.md")).unwrap());
        assert!(!folder.join(".agents/skills/gone").exists());
        let settings: Value = serde_json::from_str(&std::fs::read_to_string(fakes.dir.path().join("agy-settings.json")).unwrap()).unwrap();
        assert_eq!(settings["trustedWorkspaces"], json!([folder]));
    }

    #[test]
    fn trusting_keeps_the_other_settings_and_folders() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"theme": "dark", "trustedWorkspaces": ["/a"]}"#).unwrap();

        trust(&path, Path::new("/b")).unwrap();
        trust(&path, Path::new("/b")).unwrap();

        let settings: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(settings, json!({"theme": "dark", "trustedWorkspaces": ["/a", "/b"]}));
    }

    #[tokio::test]
    async fn a_follow_up_continues_the_conversation_and_reset_starts_a_new_one() {
        let fakes = Fakes::default();
        let agy = agy(&fakes);

        ask(&agy, "first").await;
        ask(&agy, "second").await;
        agy.reset();
        ask(&agy, "third").await;

        let resumed: Vec<Option<String>> = fakes.calls("agy").iter()
            .map(|c| c.args.iter().position(|a| a == "-r").map(|at| c.args[at + 1].clone())).collect();
        assert_eq!(resumed, [None, Some("conv-1".into()), None]);
        assert_eq!(fakes.calls("agy")[1].conversation, "conv-1");
    }

    #[tokio::test]
    async fn a_conversation_that_cant_be_resumed_starts_anew() {
        let fakes = Fakes::default();
        let agy = agy(&fakes);
        agy.resume("conv-gone");
        fakes.set_mode("agy", "fail-resume");

        assert_eq!(ask(&agy, "hello").await.0, Answer::Agent(r#"{"say":"You said: hello"}"#.into()));
        assert_eq!(agy.session(), Some("conv-2".into()));
    }

    #[tokio::test]
    async fn not_logged_in() {
        let fakes = Fakes::default();
        fakes.set_mode("agy", "no-auth");

        assert_eq!(ask(&agy(&fakes), "hello").await.0,
                   Answer::Saambha("Sorry, something went wrong: error: You are not logged into Antigravity. Run agy to sign in.".into()));
    }

    #[tokio::test]
    async fn a_hung_agy_is_killed_after_the_timeout() {
        let fakes = Fakes::default();
        let mut agy = agy(&fakes);
        agy.base.timeout = Duration::from_secs(1);
        fakes.set_mode("agy", "hang");

        let reply = tokio::time::timeout(Duration::from_secs(5), ask(&agy, "hello")).await.unwrap().0;

        assert_eq!(reply, Answer::Saambha(TIMEOUT_REPLY.into()));
    }

    #[tokio::test]
    async fn it_knows_the_conversations_it_keeps_or_ran() {
        let fakes = Fakes::default();
        let agy = agy(&fakes);
        std::fs::create_dir_all(fakes.dir.path().join("conversations")).unwrap();
        std::fs::write(fakes.dir.path().join("conversations/conv-1.db"), "").unwrap();

        assert!(agy.knows("conv-1"));
        assert!(!agy.knows("conv-2"));
        ask(&agy, "hi").await; // conv-1 again, as the fake numbers them: run, but not kept
        ask(&agy, "again").await;
        assert!(agy.knows("conv-1"));
    }

    #[test]
    fn it_cant_branch() {
        assert!(agy(&Fakes::default()).branch("conv-1").is_err());
    }
}
