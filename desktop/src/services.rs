//! What Saambha does, for the HTTP API and the dot alike, with the services it does it with (see main.rs
//! for the real ones).

use std::io::Write;
use std::sync::{Arc, Mutex};

use crate::agent::{Answer, Assistant, Event, EventHandler, Usage};
use crate::server::auth::{DeviceRegistry, Pairing};
use crate::history::ChatHistory;
use crate::logs::LogFile;
use crate::open_conversation::OpenConversation;
use crate::agent::harnesses::Harnesses;
use crate::server::mouse::{Mouse, Pacer};
use crate::agent::reply::{self, Reply};
use crate::runs::{Run, Runs};
use crate::status::{Status, Step};
use crate::voice_output::narrator::Speaker;
use crate::voice_input::whisper::Transcriber;

/// Of a conversation carried on in another harness, the most of its chat the new one is given.
const HANDOFF_CHARS: usize = 24_000;

pub struct Services {
    /// The harnesses that can run commands, and the one that runs them now.
    pub harnesses: Harnesses,
    pub devices: Arc<DeviceRegistry>,
    pub pairing: Pairing,
    pub speaker: Arc<dyn Speaker>,
    pub status: Arc<Status>,
    /// The conversation the next command carries on.
    pub open: OpenConversation,
    /// A new conversation's id.
    pub new_conversation_id: Box<dyn Fn() -> String + Send + Sync>,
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
    /// Runs [text], from [source], as a command in the open conversation (a new one, from now, if none is
    /// open): the agent's reply, kept in the history and, if [speak], spoken here. A reply that branches the
    /// conversation does so once it's shown.
    pub async fn run_command(self: &Arc<Self>, text: &str, speak: bool, source: Source) -> Reply {
        log::info!("INPUT: {text:?}");
        let conversation = self.open.get().unwrap_or_else(|| (self.new_conversation_id)());
        self.open.open(&conversation); // and kept open a while longer
        let status = self.status.clone();
        let steps: Arc<Mutex<Vec<Step>>> = Arc::default();
        let taken = steps.clone();
        let usage: Arc<Mutex<Option<Usage>>> = Arc::default();
        let took = usage.clone();
        let assistant = self.harnesses.assistant();
        // Commands to read are marked, so the agent answers them in full instead of as speech.
        let mut asked = if source == Source::Spoken { text.to_string() } else { format!("[typed] {text}") };
        if !assistant.knows(&conversation) && self.history.conversations().iter().any(|c| c.session == conversation) {
            log::info!("Carrying the conversation {conversation} on in the {} harness", self.harnesses.current().name);
            asked = self.handoff(&conversation) + &asked;
        }
        // Kept before the panel is told the command runs, so it shows the command in its conversation.
        let time = self.history.asked(text, source == Source::Saambha, &conversation);
        let run = self.runs.start(&conversation, source != Source::Saambha);
        self.status.set_steps(Vec::new(), Some(conversation.clone()));
        let working_in = conversation.clone();
        let on_event = move |event: Event| {
            let mut steps = taken.lock().unwrap();
            // A step is done once the agent moves on: to its next step, or to saying something.
            let mut move_on = || if let Some(last) = steps.last_mut() { last.done = true };
            match event {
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
            status.set_steps(steps.clone(), Some(working_in.clone()));
        };
        self.harnesses.unload_stale().await;
        self.compact_if_full(&*assistant, &conversation).await;
        self.status.set_task(Some("Thinking".into()));
        let answer = self.ask(&*assistant, &conversation, &asked, &on_event, &run).await;
        let reply = self.checked(&*assistant, &conversation, answer, &on_event, &run).await;
        let steps = std::mem::take(&mut *steps.lock().unwrap()).into_iter().map(|step| step.what).collect();
        // Kept before the panel is told the command is done, so it shows the reply.
        self.history.answered(&conversation, time, &reply, steps, usage.lock().unwrap().take());
        self.harnesses.ran(&conversation);
        self.status.set_steps(Vec::new(), None);
        self.status.set_task(None);
        if speak && !reply.summary.is_empty() {
            self.speaker.speak(&reply.summary);
        }
        if !reply.branch.is_empty() {
            tokio::spawn(self.clone().carry_on_in_branch(conversation, reply.branch.clone()));
        }
        reply
    }

    /// Branches [conversation] and runs [text] there. Boxed, as the command can branch again.
    fn carry_on_in_branch(self: Arc<Self>, conversation: String, text: String) -> crate::BoxFuture<'static, ()> {
        Box::pin(async move {
            self.branch_off(&conversation);
            self.run_command(&text, false, Source::Typed).await;
        })
    }

    /// The chat so far of [conversation], for a harness that carries it on from another.
    fn handoff(&self, conversation: &str) -> String {
        let conversation = self.history.conversations().into_iter().find(|c| c.session == conversation);
        let mut chat = String::new();
        for entry in conversation.into_iter().flat_map(|c| c.entries).rev() {
            let reply = [entry.reply.as_str(), entry.details.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n");
            let said = if entry.automatic { String::new() } else { format!("User: {}\n", entry.said) };
            let exchange = format!("{said}You: {reply}\n\n");
            if chat.len() + exchange.len() > HANDOFF_CHARS {
                break;
            }
            chat.insert_str(0, &exchange);
        }
        format!("[Saambha] This conversation was had with another agent harness until now, and carries on with you. \
                 Its chat so far, oldest first (only what was said: not what was run or read on the way):\n\n{chat}\
                 [End of the chat so far. The new message follows.]\n\n")
    }

    /// Opens a copy of the open conversation, which the next command continues.
    pub fn branch(&self) {
        match self.open.get() {
            Some(from) => self.branch_off(&from),
            None => log::warn!("Can't branch: there's no conversation"),
        }
    }

    /// Opens a copy of [from], which the next command continues. A harness that can't copy its session
    /// is handed the chat so far instead.
    fn branch_off(&self, from: &str) {
        let to = (self.new_conversation_id)();
        if let Err(why) = self.harnesses.assistant().branch(from, &to) {
            log::info!("The harness can't copy the conversation ({why}): it's handed the chat instead");
        }
        self.history.branch(from, &to);
        self.harnesses.branched(from, &to);
        self.open.open(&to);
        log::info!("Branched the conversation {from} as {to}");
    }

    /// Runs [text] as the task [name], in its own conversation: the reply, kept in the history with the
    /// steps and usage it took.
    pub async fn run_task(&self, name: &str, text: &str) -> Result<Reply, String> {
        let agent = self.tasks.agent(name)?;
        let conversation = self.tasks.conversation(name).unwrap_or_else(|| {
            let new = (self.new_conversation_id)();
            self.tasks.keep(name, &new);
            new
        });
        log::info!("TASK {name}: {text:?}");
        self.compact_if_full(&*agent, &conversation).await;
        let asked = format!("[typed] [task {name}, run on its own: nobody is watching as it runs] {text}");
        let time = self.history.asked(text, true, &conversation);
        let run = self.runs.start(&conversation, false);
        let (steps, usage) = (Mutex::new(Vec::new()), Mutex::new(None));
        let on_event = |event: Event| match event {
            Event::ToolUse(tool) => steps.lock().unwrap().push(tool),
            Event::Usage(took) => *usage.lock().unwrap() = Some(took),
            Event::Text(_) => {}
        };
        let answer = self.ask(&*agent, &conversation, &asked, &on_event, &run).await;
        let reply = self.checked(&*agent, &conversation, answer, &on_event, &run).await;
        self.history.answered(&conversation, time, &reply, steps.into_inner().unwrap(), usage.into_inner().unwrap());
        Ok(reply)
    }

    /// Compacts the open conversation, to free the model's context.
    pub async fn compact(&self) -> Result<(), String> {
        let conversation = self.open.get().ok_or("there's no conversation to compact")?;
        self.status.set_task(Some("Compacting".into()));
        let compacted = self.harnesses.assistant().compact(&conversation).await;
        self.status.set_task(None);
        match &compacted {
            Ok(()) => log::info!("Compacted the conversation"),
            Err(why) => log::warn!("Can't compact the conversation: {why}"),
        }
        compacted
    }

    /// Compacts [conversation] if it fills more than auto_compact of [agent]'s model's context.
    async fn compact_if_full(&self, agent: &dyn Assistant, conversation: &str) {
        let Some(context) = agent.context(conversation) else { return };
        if (context.used as f64) < context.window as f64 * self.auto_compact {
            return;
        }
        log::info!("The conversation fills {} of {} tokens: compacting it first", context.used, context.window);
        self.status.set_task(Some("Compacting".into()));
        if let Err(why) = agent.compact(conversation).await {
            log::warn!("Can't compact the conversation: {why}");
        }
    }

    /// [agent]'s answer to [text] in [conversation], unless [run] is stopped first (which kills the
    /// agent's run).
    async fn ask(&self, agent: &dyn Assistant, conversation: &str, text: &str, on_event: EventHandler<'_>, run: &Run) -> Answer {
        let answer = tokio::select! {
            answer = agent.ask(conversation, text, on_event) => answer,
            () = run.stop.notified() => {
                log::info!("Stopped by the user");
                Answer::Saambha("Stopped.".into())
            }
        };
        log::info!("RESPONSE: {answer:?}");
        answer
    }

    /// The reply [answer] is. One that isn't valid goes back to the agent (in [conversation]) with what's
    /// wrong, up to reply_tries times; if it's still not valid, it's shown as text.
    async fn checked(&self, agent: &dyn Assistant, conversation: &str, mut answer: Answer, on_event: EventHandler<'_>, run: &Run) -> Reply {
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
            if tries == 0 {
                log::warn!("Showing a reply that isn't valid as text: {why}");
                return reply::plain(&text);
            }
            tries -= 1;
            log::warn!("The reply isn't valid, asking again: {why}");
            let again = format!("[typed] [Saambha] Your last reply couldn't be shown: {why}. Send it again as only the JSON \
                                 document the system prompt describes, nothing before or after it.");
            answer = self.ask(agent, conversation, &again, on_event, run).await;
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

    /// Stops what's running in [conversation], a command or a task, and any speech.
    pub fn stop_in(&self, conversation: &str) {
        self.runs.stop_in(conversation);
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

    /// Closes the open conversation: the next command starts a new one.
    pub fn new_conversation(&self) {
        self.open.close();
        self.harnesses.open(None);
    }

    /// Carries on [conversation] with the next command.
    pub fn resume(&self, conversation: &str) {
        log::info!("Resuming the conversation {conversation}");
        self.harnesses.open(Some(conversation));
        self.open.open(conversation);
    }

    /// Starts Saambha over with [args] once nothing runs, in any conversation (so the run that asked can
    /// finish its reply, and none is cut off), and a moment more for the reply to be shown.
    pub async fn restart_when_idle(&self, args: Vec<String>) {
        log::info!("Restarting with {args:?} once idle");
        while !self.status.activity().running.is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        (self.restart)(args);
    }
}
