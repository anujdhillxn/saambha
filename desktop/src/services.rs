//! What Saambha does, for the HTTP API and the dot alike, with the services it does it with (see main.rs
//! for the real ones).

use std::io::Write;
use std::sync::{Arc, Mutex};

use crate::agent::{Answer, Assistant, Event, EventHandler, Usage};
use crate::server::auth::{DeviceRegistry, Pairing};
use crate::history::ChatHistory;
use crate::logs::LogFile;
use crate::agent::model::ModelChoice;
use crate::agent::model::ollama::Ollama;
use crate::server::mouse::{Mouse, Pacer};
use crate::agent::reply::{self, Reply};
use crate::runs::{Run, Runs};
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
    /// Where the skills are: the only scripts a check's on_done may run.
    pub skills_dir: std::path::PathBuf,
    /// Where scripts write the components a reply's refs point to, besides the skills folder.
    pub refs_dir: std::path::PathBuf,
    /// How long a check's on_done may run.
    pub on_done_timeout: std::time::Duration,
    /// Times a reply that isn't valid goes back to the agent to fix.
    pub reply_tries: u64,
    /// The share of the model's context a conversation may fill before it's compacted.
    pub auto_compact: f64,
    pub runs: Arc<Runs>,
    /// Starts Saambha over as `saambha <args>` (in place, keeping the process).
    pub restart: Box<dyn Fn(Vec<String>) + Send + Sync>,
}

/// Where a command came from, which decides how it's answered and shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    /// Said aloud: answered with a short reply to speak.
    Spoken,
    /// Typed in the chat: answered in full, to read.
    Typed,
    /// Sent by Saambha itself (the prompt it restarted with): answered as typed, its command not shown.
    Saambha,
}

#[derive(Debug, PartialEq)]
pub enum VoiceError {
    /// The recording can't be read.
    Unreadable,
    /// Nothing was said in it.
    Silent,
}

impl Services {
    /// Runs [text], from [source], as a command: the agent's reply, kept in the history and, if [speak],
    /// spoken here. A reply that branches the conversation does so once it's shown.
    pub async fn run_command(self: &Arc<Self>, text: &str, speak: bool, source: Source) -> Reply {
        log::info!("INPUT: {text:?}");
        let status = self.status.clone();
        let steps: Arc<Mutex<Vec<Step>>> = Arc::default();
        let taken = steps.clone();
        let usage: Arc<Mutex<Option<Usage>>> = Arc::default();
        let took = usage.clone();
        // A new conversation's session is only known once the harness starts it.
        let ran_in: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(self.assistant.session()));
        self.status.set_steps(Vec::new(), ran_in.lock().unwrap().clone());
        self.status.set_command((source != Source::Saambha).then(|| text.to_string()));
        let in_session = ran_in.clone();
        let run = self.runs.start(ran_in.lock().unwrap().clone(), source != Source::Saambha);
        let this_run = &run;
        let on_event = move |event: Event| {
            let mut steps = taken.lock().unwrap();
            // A step is done once the agent moves on: to its next step, or to saying something.
            let mut move_on = || if let Some(last) = steps.last_mut() { last.done = true };
            match event {
                Event::Session(session) => {
                    this_run.in_session(&session);
                    *in_session.lock().unwrap() = Some(session);
                }
                Event::Usage(usage) => *took.lock().unwrap() = Some(usage),
                Event::Text(text) => {
                    log::info!("STREAM text: {text:?}");
                    move_on();
                }
                Event::ToolUse(tool) => {
                    log::info!("STREAM tool: {tool}");
                    move_on();
                    status.set_task(Some(format!("Running {tool}")));
                    steps.push(Step { what: tool, done: false });
                }
            }
            status.set_steps(steps.clone(), in_session.lock().unwrap().clone());
        };
        self.compact_if_full(&*self.assistant).await;
        // Commands to read are marked, so the agent answers them in full instead of as speech.
        let asked = if source == Source::Spoken { text.to_string() } else { format!("[typed] {text}") };
        self.status.set_task(Some("Thinking".into()));
        let answer = self.ask(&*self.assistant, &asked, &on_event, &run).await;
        let ran_in = || ran_in.lock().unwrap().clone();
        let reply = self.checked(&*self.assistant, answer, &on_event, &run, || self.assistant.session() == ran_in()).await;
        let steps = std::mem::take(&mut *steps.lock().unwrap()).into_iter().map(|step| step.what).collect();
        // Kept before the panel is told the command is done, so it shows the reply. A run that never got a
        // session (it failed first, say on a usage limit) has no conversation to keep it in.
        match ran_in() {
            Some(session) => self.history.add(text, source == Source::Saambha, &reply, &session, steps, usage.lock().unwrap().take()),
            None => log::warn!("Not keeping the exchange in the history: it has no session"),
        }
        self.status.set_steps(Vec::new(), None);
        self.status.set_command(None);
        self.status.set_task(None);
        if speak && !reply.summary.is_empty() {
            self.speaker.speak(&reply.summary);
        }
        if !reply.branch.is_empty() {
            tokio::spawn(self.clone().carry_on_in_branch(reply.branch.clone()));
        }
        reply
    }

    /// Branches the open conversation and runs [text] there. Boxed, as the command can branch again.
    fn carry_on_in_branch(self: Arc<Self>, text: String) -> crate::BoxFuture<'static, ()> {
        Box::pin(async move {
            if self.branch() {
                self.run_command(&text, false, Source::Typed).await;
            }
        })
    }

    /// Opens a copy of the open conversation, which the next command continues: whether it did.
    pub fn branch(&self) -> bool {
        let branched = self.assistant.session().ok_or("there's no conversation".to_string())
            .and_then(|from| self.assistant.branch(&from).map(|to| (from, to)));
        match branched {
            Ok((from, to)) => {
                self.history.branch(&from, &to);
                log::info!("Branched the conversation {from} as {to}");
                true
            }
            Err(why) => {
                log::warn!("Can't branch the conversation: {why}");
                false
            }
        }
    }

    /// Runs [text] as the task [name], in its own conversation: the reply, kept in the history.
    pub async fn run_task(&self, name: &str, text: &str) -> Result<Reply, String> {
        let agent = self.tasks.agent(name)?;
        log::info!("TASK {name}: {text:?}");
        self.compact_if_full(&*agent).await;
        let asked = format!("[typed] [task {name}, run on its own: nobody is watching as it runs] {text}");
        let run = self.runs.start(agent.session(), false);
        let on_event = |event: Event| if let Event::Session(session) = event { run.in_session(&session) };
        let answer = self.ask(&*agent, &asked, &on_event, &run).await;
        let reply = self.checked(&*agent, answer, &on_event, &run, || true).await;
        match agent.session() {
            Some(session) => self.history.add(text, true, &reply, &session, Vec::new(), None),
            None => log::warn!("Not keeping task {name}'s run in the history: it has no session"),
        }
        Ok(reply)
    }

    /// Compacts the open conversation, to free the model's context.
    pub async fn compact(&self) -> Result<(), String> {
        self.status.set_task(Some("Compacting".into()));
        let compacted = self.assistant.compact().await;
        self.status.set_task(None);
        match &compacted {
            Ok(()) => log::info!("Compacted the conversation"),
            Err(why) => log::warn!("Can't compact the conversation: {why}"),
        }
        compacted
    }

    /// Compacts [agent]'s conversation if it fills more than auto_compact of the model's context.
    async fn compact_if_full(&self, agent: &dyn Assistant) {
        let Some(context) = agent.context() else { return };
        if (context.used as f64) < context.window as f64 * self.auto_compact {
            return;
        }
        log::info!("The conversation fills {} of {} tokens: compacting it first", context.used, context.window);
        self.status.set_task(Some("Compacting".into()));
        if let Err(why) = agent.compact().await {
            log::warn!("Can't compact the conversation: {why}");
        }
    }

    /// [agent]'s answer to [text], unless [run] is stopped first (which kills the agent's run).
    async fn ask(&self, agent: &dyn Assistant, text: &str, on_event: EventHandler<'_>, run: &Run) -> Answer {
        let answer = tokio::select! {
            answer = agent.ask(text, on_event) => answer,
            () = run.stop.notified() => {
                log::info!("Stopped by the user");
                Answer::Saambha("Stopped.".into())
            }
        };
        log::info!("RESPONSE: {answer:?}");
        answer
    }

    /// The reply [answer] is. One that isn't valid goes back to the agent with what's wrong, up to
    /// reply_tries times while its conversation is still the open one ([same_conversation]); if it's still
    /// not valid, it's shown as text.
    async fn checked(&self, agent: &dyn Assistant, mut answer: Answer, on_event: EventHandler<'_>, run: &Run,
                     same_conversation: impl Fn() -> bool) -> Reply {
        let mut tries = self.reply_tries;
        loop {
            let text = match answer {
                Answer::Saambha(text) => return reply::plain(&text),
                Answer::Agent(text) => text,
            };
            let why = match reply::check(&text, &self.skills_dir, &self.refs_dir) {
                Ok(reply) => return reply,
                Err(why) => why,
            };
            if tries == 0 || !same_conversation() {
                log::warn!("Showing a reply that isn't valid as text: {why}");
                return reply::plain(&text);
            }
            tries -= 1;
            log::warn!("The reply isn't valid, asking again: {why}");
            let again = format!("[typed] [Saambha] Your last reply couldn't be shown: {why}. Send it again as only the JSON \
                                 document the system prompt describes, nothing before or after it.");
            answer = self.ask(agent, &again, on_event, run).await;
        }
    }

    /// Runs the on_done of [ticked]'s check, if it has one: [ticked] (a check, or the card holding it, as
    /// JSON with "done" as it is now) goes to the script on its input.
    pub async fn ticked(&self, ticked: reply::Component) {
        let Some(check) = ticked.checkbox() else { return };
        if check.on_done.is_empty() {
            return;
        }
        let command = match reply::hook(&check.on_done, &self.skills_dir) {
            Ok(command) => command,
            Err(why) => return log::warn!("Not running an on_done: {why}"),
        };
        log::info!("Ticked: running {command:?}");
        let input = serde_json::to_vec(&ticked).expect("a component as JSON");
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
        match tokio::time::timeout(self.on_done_timeout, run).await {
            Ok(Ok(out)) if out.status.success() => log::info!("on_done: {}", String::from_utf8_lossy(&out.stdout).trim()),
            Ok(Ok(out)) => log::warn!("on_done failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim()),
            Ok(Err(e)) => log::warn!("on_done couldn't run: {e}"),
            Err(_) => log::warn!("on_done took over {}s, stopped it", self.on_done_timeout.as_secs()),
        }
    }

    /// Stops the user's commands running, and any speech.
    pub fn stop_commands(&self) {
        self.runs.stop_commands();
        self.speaker.stop();
    }

    /// Stops what's running in the conversation [session], a command or a task, and any speech.
    pub fn stop_in(&self, session: &str) {
        self.runs.stop_in(session);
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
    pub async fn voice(self: &Arc<Self>, audio: &[u8], suffix: &str) -> Result<(String, Reply), VoiceError> {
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
        let reply = self.run_command(&text, true, Source::Spoken).await;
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
