//! What Saambha does, for the HTTP API and the dot alike, with the services it does it with (see main.rs
//! for the real ones).

use std::io::Write;
use std::sync::{Arc, Mutex};

use crate::agent::{Assistant, DONE_REPLY, Event, EventHandler, SILENT_REPLY, TIMEOUT_REPLY};
use crate::server::auth::{DeviceRegistry, Pairing};
use crate::history::ChatHistory;
use crate::logs::LogFile;
use crate::agent::model::ModelChoice;
use crate::agent::model::ollama::Ollama;
use crate::server::mouse::{Mouse, Pacer};
use crate::agent::reply::{self, Reply};
use crate::status::{Status, Step};
use crate::voice_output::narrator::Speaker;
use crate::voice_input::whisper::Transcriber;

/// Keeps a model switched to for the next start.
pub type KeepModel = Box<dyn Fn(&str) -> std::io::Result<()> + Send + Sync>;

/// The local models the harness can be switched to: only the builtin harness's can.
pub struct LocalModels {
    pub ollama: Arc<dyn Ollama>,
    pub keep: KeepModel,
}

/// The Claude models the claude harness can be switched to, and how to keep the choice.
pub struct ClaudeModels {
    pub models: Vec<String>,
    pub keep: KeepModel,
}

pub struct Services {
    pub assistant: Arc<dyn Assistant>,
    /// The model the harness runs.
    pub model: Arc<ModelChoice>,
    pub local_models: Option<LocalModels>,
    pub claude_models: Option<ClaudeModels>,
    pub devices: Arc<DeviceRegistry>,
    pub pairing: Pairing,
    pub speaker: Arc<dyn Speaker>,
    pub status: Arc<Status>,
    pub history: ChatHistory,
    pub log: LogFile,
    pub transcriber: Box<dyn Transcriber>,
    /// A new mouse on the desktop, there while it's kept.
    pub mouse: Box<dyn Fn() -> std::io::Result<Box<dyn Mouse>> + Send + Sync>,
    /// One for each touchpad connection.
    pub pacer: Box<dyn Fn() -> Pacer + Send + Sync>,
    pub hostname: String,
    /// Commands run on a schedule, each in a conversation of its own.
    pub tasks: crate::tasks::Tasks,
    /// Where the skills are: the only scripts a card's on_done may run.
    pub skills_dir: std::path::PathBuf,
    /// Told to stop the commands running.
    pub stop: tokio::sync::Notify,
    /// Starts Saambha over as `saambha <args>` (in place, keeping the process).
    pub restart: Box<dyn Fn(Vec<String>) + Send + Sync>,
}

#[derive(Debug, PartialEq)]
pub enum VoiceError {
    /// The recording can't be read.
    Unreadable,
    /// Nothing was said in it.
    Silent,
}

impl Services {
    /// Runs [text] as a command: the agent's reply, kept in the history and, if [speak], spoken here.
    /// [typed] commands were typed, not spoken, and get a full answer instead of one made for speech.
    pub async fn run_command(&self, text: &str, speak: bool, typed: bool) -> Reply {
        log::info!("INPUT: {text:?}");
        self.status.set_task(Some("Thinking".into()));
        let status = self.status.clone();
        // A step is done once the agent moves on: to its next step, or to saying something.
        let steps: Arc<Mutex<Vec<Step>>> = Arc::default();
        let taken = steps.clone();
        // The conversation it runs in: a new one has its session once the harness starts it.
        let ran_in: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(self.assistant.session()));
        let in_session = ran_in.clone();
        let on_event = move |event: Event| {
            if let Event::Session(session) = event {
                *in_session.lock().unwrap() = Some(session);
                return;
            }
            let mut steps = taken.lock().unwrap();
            if let Some(last) = steps.last_mut() {
                last.done = true;
            }
            match event {
                Event::Text(text) => log::info!("STREAM text: {text:?}"),
                Event::Session(_) => unreachable!("taken above"),
                Event::ToolUse(tool) => {
                    log::info!("STREAM tool: {tool}");
                    status.set_task(Some(format!("Running {tool}")));
                    steps.push(Step { what: tool, done: false });
                }
            }
            status.set_steps(steps.clone(), in_session.lock().unwrap().clone());
        };
        // Typed commands are marked, so the agent answers them in full instead of as speech.
        let asked = if !typed { text.to_string() } else { format!("[typed] {text}") };
        // Stopping drops the agent's run, which kills its process.
        let response = tokio::select! {
            response = self.assistant.ask(&asked, &on_event) => response,
            () = self.stop.notified() => {
                log::info!("Stopped by the user");
                "Stopped.".to_string()
            }
        };
        log::info!("RESPONSE: {response:?}");
        let started_in = ran_in.lock().unwrap().clone();
        let assistant = self.assistant.clone();
        let reply = self.checked(&*self.assistant, response, &on_event, || started_in.is_none() || assistant.session() == started_in).await;
        let steps = std::mem::take(&mut *steps.lock().unwrap()).into_iter().map(|step| step.what).collect();
        // before the change that tells the panel to show it. A run that never got a session (it failed
        // before the harness started one, say on a usage limit) isn't kept: there'd be nothing to resume.
        // In the conversation it ran in, whichever is open now.
        let ran_in = ran_in.lock().unwrap().clone().or_else(|| self.assistant.session());
        match ran_in {
            Some(session) => self.history.add_reply(text, &reply, &session, steps),
            None => log::warn!("Not keeping the exchange in the history: it has no session"),
        }
        self.status.set_steps(Vec::new(), None);
        self.status.set_task(None);
        if speak && !reply.summary.is_empty() {
            self.speaker.speak(&reply.summary);
        }
        reply
    }

    /// Runs [text] as the task [name], in its own conversation: the reply, kept in the history.
    pub async fn run_task(&self, name: &str, text: &str) -> Result<Reply, String> {
        let agent = self.tasks.agent(name)?;
        log::info!("TASK {name}: {text:?}");
        let asked = format!("[typed] [task {name}, run on its own: nobody is watching as it runs] {text}");
        let response = tokio::select! {
            response = agent.ask(&asked, &|_| {}) => response,
            () = self.stop.notified() => "Stopped.".to_string(),
        };
        log::info!("TASK {name} RESPONSE: {response:?}");
        let reply = self.checked(&*agent, response, &|_| {}, || true).await;
        match agent.session() {
            Some(session) => self.history.add_reply(text, &reply, &session, Vec::new()),
            None => log::warn!("Not keeping task {name}'s run in the history: it has no session"),
        }
        Ok(reply)
    }

    /// The reply [response] is, once the agent has made it valid: told what's wrong with it, it gets two
    /// more tries, while its conversation is still the one it asks in ([same_conversation]). Saambha's own
    /// replies (a failure, "Stopped.") and one still not valid are kept as text.
    async fn checked(&self, agent: &dyn Assistant, mut response: String, on_event: EventHandler<'_>,
                     same_conversation: impl Fn() -> bool) -> Reply {
        for tries_left in (0..=2).rev() {
            if saambhas(&response) {
                return reply::plain(&response);
            }
            let why = match reply::check(&response, &self.skills_dir) {
                Ok(reply) => return reply,
                Err(why) => why,
            };
            if tries_left == 0 || !same_conversation() {
                log::warn!("Keeping a reply that isn't valid as text: {why}");
                return reply::plain(&response);
            }
            log::warn!("The reply isn't valid, asking again: {why}");
            let again = format!("[typed] [Saambha] Your last reply couldn't be shown: {why}. Send it again as only the JSON \
                                 document the system prompt describes, nothing before or after it.");
            response = tokio::select! {
                response = agent.ask(&again, on_event) => response,
                () = self.stop.notified() => "Stopped.".to_string(),
            };
            log::info!("RESPONSE: {response:?}");
        }
        unreachable!("the last try returns")
    }

    /// Runs [card]'s on_done, if it has one, now that it's ticked [done]: the card (as JSON, with "done"
    /// as it is now) goes to the script on its input. Waits for it, but not past 30s.
    pub async fn card_ticked(&self, card: reply::Component) {
        let reply::Component::Card { on_done, .. } = &card else { return };
        if on_done.is_empty() {
            return;
        }
        let command = match reply::hook(on_done, &self.skills_dir) {
            Ok(command) => command,
            Err(why) => return log::warn!("Not running a card's on_done: {why}"),
        };
        log::info!("Card ticked: running {command:?}");
        let input = serde_json::to_vec(&card).expect("a card as JSON");
        let run = async {
            let mut child = tokio::process::Command::new(&command[0]).args(&command[1..]).current_dir(&self.skills_dir)
                .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped())
                .kill_on_drop(true).spawn()?;
            if let Some(mut stdin) = child.stdin.take() {
                use tokio::io::AsyncWriteExt;
                stdin.write_all(&input).await?;
            }
            child.wait_with_output().await
        };
        match tokio::time::timeout(std::time::Duration::from_secs(30), run).await {
            Ok(Ok(out)) if out.status.success() => log::info!("on_done: {}", String::from_utf8_lossy(&out.stdout).trim()),
            Ok(Ok(out)) => log::warn!("on_done failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim()),
            Ok(Err(e)) => log::warn!("on_done couldn't run: {e}"),
            Err(_) => log::warn!("on_done took over 30s, stopped it"),
        }
    }

    /// Stops the commands running, and any speech.
    pub fn stop_commands(&self) {
        self.stop.notify_waiters();
        self.speaker.stop();
    }

    /// The hotkey started recording (cutting off the narration) or stopped without anything to send.
    pub fn listen(&self, listening: bool) {
        if listening {
            self.speaker.stop();
        }
        self.status.set_listening(listening);
    }

    /// Runs what's said in the hotkey's recording ([audio], its file's [suffix] e.g. ".wav") as a command:
    /// what was said, and the reply.
    pub async fn voice(&self, audio: &[u8], suffix: &str) -> Result<(String, Reply), VoiceError> {
        self.status.set_listening(false);
        self.speaker.stop();
        log::info!("VOICE upload: {} bytes ({suffix})", audio.len());
        let file = tempfile::Builder::new().prefix("saambha-voice-").suffix(suffix).tempfile()
            .and_then(|mut file| file.write_all(audio).map(|_| file));
        let file = file.map_err(|e| {
            log::error!("Can't keep the recording: {e}");
            VoiceError::Unreadable
        })?;
        let text = self.transcriber.transcribe(file.path()).await.map_err(|e| {
            log::warn!("Could not decode audio ({} bytes): {e}", audio.len());
            VoiceError::Unreadable
        })?;
        if text.is_empty() {
            return Err(VoiceError::Silent);
        }
        let reply = self.run_command(&text, true, false).await;
        Ok((text, reply))
    }

    /// Forgets the conversation: the next command starts a new one.
    pub fn new_conversation(&self) {
        self.assistant.reset();
    }

    /// Carries on the conversation of [session] (see history::Conversation) with the next command.
    pub fn resume(&self, session: &str) {
        log::info!("Resuming the conversation {session}");
        self.assistant.resume(session);
    }

    /// Starts Saambha over with [args] once no command is running (so the one that asked can finish its
    /// reply), and a moment more for the reply to be kept.
    pub async fn restart_when_idle(&self, args: Vec<String>) {
        log::info!("Restarting with {args:?} once idle");
        while self.status.activity().task.is_some() {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        (self.restart)(args);
    }

    /// The local models the harness can be switched to: those made for Saambha ("saambha-<model>",
    /// with the context window settings.ollama_context that compaction counts on).
    pub async fn models(&self) -> Vec<String> {
        if let Some(claude) = &self.claude_models {
            return claude.models.clone();
        }
        let Some(local) = &self.local_models else { return Vec::new() };
        match local.ollama.installed_models().await {
            Ok(models) => models.into_iter().filter(|model| model.starts_with("saambha-")).collect(),
            Err(e) => {
                log::warn!("Can't list Ollama's models: {e}");
                Vec::new()
            }
        }
    }

    /// Switches the harness to the local [model], unloading the one it ran, and keeps the choice for the
    /// next start.
    pub async fn switch_model(&self, model: &str) {
        if let Some(claude) = &self.claude_models {
            let old = self.model.get();
            if old == model || !claude.models.iter().any(|m| m == model) {
                return;
            }
            self.model.set(model);
            log::info!("Switched the model from {old} to {model}");
            if let Err(e) = (claude.keep)(model) {
                log::error!("Can't keep {model} for the next start: {e}");
            }
            return;
        }
        let (Some(local), old) = (&self.local_models, self.model.get()) else { return };
        if old == model {
            return;
        }
        self.model.set(model);
        log::info!("Switched the model from {old} to {model}");
        if let Err(e) = local.ollama.unload(&old).await {
            log::warn!("Can't unload {old}: {e}");
        }
        if let Err(e) = (local.keep)(model) {
            log::error!("Can't keep {model} for the next start: {e}");
        }
    }
}

/// Whether [response] is Saambha's own, not the agent's: why it failed, or that it was stopped.
fn saambhas(response: &str) -> bool {
    response.starts_with("Sorry, something went wrong") || [TIMEOUT_REPLY, DONE_REPLY, SILENT_REPLY, "Stopped."].contains(&response)
}

