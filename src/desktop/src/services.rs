//! What Saambha does, for the HTTP API and the dot alike, with the services it does it with (see main.rs
//! for the real ones).

use std::io::Write;
use std::sync::{Arc, Mutex};

use crate::agent::{Answer, Assistant, EventHandler, Options};
use crate::server::auth::{DeviceRegistry, Pairing};
use crate::history::ChatHistory;
use crate::logs::LogFile;
use crate::open_conversation::OpenConversation;
use crate::agent::harnesses::{Harnesses, Overrides};
use crate::agent::preferences::Picks;
use crate::server::mouse::{Mouse, Pacer};
use crate::agent::reply::{self, Reply};
use crate::runs::{Run, Runs};
use crate::status::Status;
use crate::voice_output::narrator::Speaker;
use crate::voice_input::whisper::Transcriber;
use crate::watches::{Watch, Watches};
use output::{drain_output, kill_group, OutputTail};
use steps::StepTracker;

/// Of a conversation carried on in another harness, the most of its chat the new one is given.
const HANDOFF_CHARS: usize = 24_000;

pub struct Services {
    /// The agents main Saambha hands tasks to, and their tasks.
    pub team: crate::agents::team::Team,
    /// The plain subtasks main Saambha starts, by their conversations.
    pub subtasks: crate::subtasks::Subtasks,
    /// The harnesses that can run commands, and the one that runs them now.
    pub harnesses: Harnesses,
    pub preferences: Arc<crate::agent::preferences::Preferences>,
    pub devices: Arc<DeviceRegistry>,
    pub pairing: Pairing,
    pub speaker: Arc<dyn Speaker>,
    pub status: Arc<Status>,
    /// The conversation the next command carries on.
    pub open: OpenConversation,
    /// A new conversation's id.
    pub new_conversation_id: Box<dyn Fn() -> String + Send + Sync>,
    pub history: ChatHistory,
    /// Titles each conversation from its first message.
    pub titler: Arc<crate::titles::Titler>,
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
    pub skills_dir: crate::agent::SkillsDir,
    /// Where scripts write the components a reply's refs point to, besides the skills folder.
    pub refs_dir: std::path::PathBuf,
    /// How long a check's on_done may run.
    pub on_done_timeout: std::time::Duration,
    /// Times a reply that isn't valid goes back to the agent to fix.
    pub reply_tries: u64,
    /// The share of the model's context a conversation may fill before it's compacted.
    pub auto_compact: Arc<crate::agent::preferences::AutoCompact>,
    pub runs: Arc<Runs>,
    /// The commands the API runs in the background.
    pub commands: crate::server::commands::Commands,
    /// Background commands being watched, each stopped on its own.
    pub watches: Arc<Watches>,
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
    /// Handed over by another conversation, as a subtask: answered as typed, its command shown, but not
    /// one of the user's commands.
    Subtask,
}

/// A command as the API gives it, with how it's run (specs/command.md).
pub struct Command {
    pub text: String,
    /// Whether its reply is spoken here.
    pub speak: bool,
    /// Spoken or typed.
    pub source: Source,
    /// Whether it cuts off what's being said first.
    pub interrupt_speech: bool,
    /// Whether the dot and the chat show it.
    pub ui: bool,
    /// Whether it runs in the open conversation, kept in the history, rather than on its own and forgotten.
    pub history: bool,
    /// Whether it's answered in the model's own words, without Saambha's prompt, skills or reply format.
    pub raw: bool,
    /// What it runs with instead of the conversation's picks.
    pub overrides: Overrides,
    /// Its system_prompt, max_turns, tools and mcp_servers; the rest follow from the above.
    pub options: Options,
}

/// How a run goes, besides its command.
struct How {
    /// Whether the dot and the chat show it.
    ui: bool,
    /// For the harness: ephemeral unless it's kept in the history.
    options: Options,
    /// Stops it, besides stopping it in [Runs].
    stop: Arc<tokio::sync::Notify>,
}

impl How {
    /// A command on the desktop, shown and kept, with its conversation's picks.
    fn desktop() -> How {
        How { ui: true, options: Options::default(), stop: Arc::default() }
    }
}

#[derive(Debug, PartialEq)]
pub enum VoiceError {
    /// The recording can't be read.
    Unreadable,
    /// Nothing was said in it.
    Silent,
}

impl Services {
    /// Runs [text], from [source], as a command in the conversation last used (a new one, from now, if none is
    /// used within the hour): the agent's reply, kept in the history and, if [speak], spoken here. A reply that branches the
    /// conversation does so once it's shown.
    pub async fn run_command(self: &Arc<Self>, text: &str, speak: bool, source: Source) -> Reply {
        let conversation = self.open.get().unwrap_or_else(|| self.start_conversation());
        self.open.open(&conversation); // and kept open a while longer
        self.run_in(&conversation, text, speak, source, &How::desktop()).await
    }

    /// [command] as it would run, with the options it runs with, or why it can't run.
    pub async fn prepare(&self, mut command: Command) -> Result<Command, String> {
        command.options.raw = command.raw;
        command.options.ephemeral = !command.history;
        if command.overrides.any() {
            let conversation = if command.history { self.open.get() } else { None };
            command.options.picks = Some(self.harnesses.overridden(conversation.as_deref(), &command.overrides).await?);
        }
        let picks = command.options.picks.clone().unwrap_or_else(|| match command.history.then(|| self.open.get()).flatten() {
            Some(conversation) => self.harnesses.picks_for(&conversation),
            None if command.history => self.harnesses.picks(None),
            None => self.harnesses.defaults(),
        });
        self.harnesses.assistant(&picks).check(&command.options)?;
        Ok(command)
    }

    /// Runs [command] (as [prepare] made it) until it's done or [stop] stops it: the reply. One kept in the
    /// history runs in the open conversation, as run_command does; one that isn't, in one of its own,
    /// beside any other.
    pub async fn command(self: &Arc<Self>, command: Command, stop: Arc<tokio::sync::Notify>) -> Reply {
        if command.interrupt_speech {
            self.speaker.stop();
        }
        let conversation = match command.history {
            true => {
                let conversation = self.open.get().unwrap_or_else(|| self.start_conversation());
                self.open.open(&conversation);
                conversation
            }
            false => (self.new_conversation_id)(),
        };
        let how = How { ui: command.ui, options: command.options, stop };
        self.run_in(&conversation, &command.text, command.speak, command.source, &how).await
    }

    /// Runs [text], from [source], as a command in [conversation], the one the chat shows (a new one if
    /// it shows none), however long it has gone unused: it's opened, so its reply shows there.
    pub async fn run_in_shown(self: &Arc<Self>, conversation: Option<&str>, text: &str, source: Source) -> Reply {
        let conversation = match conversation {
            Some(id) => {
                // Kept open a while longer, unless the chat moved on since it was sent.
                if self.open.shown().as_deref() == Some(id) {
                    self.open.open(id);
                }
                id.to_string()
            }
            None => {
                let id = self.start_conversation();
                self.open.open(&id);
                id
            }
        };
        self.run_in(&conversation, text, false, source, &How::desktop()).await
    }

    /// A new conversation, running with what *New conversation* picked.
    fn start_conversation(&self) -> String {
        let id = (self.new_conversation_id)();
        self.harnesses.start(&id);
        id
    }

    /// Runs [text] as a command in [conversation], open or not, with its own picks (unless [how] gives
    /// others): as run_command does. One that's ephemeral leaves the history be; one not shown, the dot
    /// and the chat.
    async fn run_in(self: &Arc<Self>, conversation: &str, text: &str, speak: bool, source: Source, how: &How) -> Reply {
        log::info!("INPUT: {text:?}");
        let conversation = conversation.to_string();
        let options = &how.options;
        let steps = if how.ui { StepTracker::new(self.status.clone(), &conversation) } else { StepTracker::unshown(&conversation) };
        let (picks, assistant) = match &options.picks {
            Some(picks) => (picks.clone(), self.harnesses.assistant(picks)),
            None if options.ephemeral => {
                let picks = self.harnesses.defaults();
                (picks.clone(), self.harnesses.assistant(&picks))
            }
            None => self.harnesses.running(&conversation),
        };
        // Commands to read are marked, so the agent answers them in full instead of as speech.
        let mut asked = match source {
            _ if options.raw => text.to_string(),
            Source::Spoken => text.to_string(),
            Source::Subtask => format!("[typed] [subtask, run in the background: your reply goes back to the conversation that started it] {text}"),
            Source::Typed | Source::Saambha => format!("[typed] {text}"),
        };
        let exchange = if options.ephemeral {
            None
        } else {
            let started = self.started(&conversation).await;
            if !assistant.knows(&conversation) && started {
                log::info!("Carrying the conversation {conversation} on in the {} harness", picks.harness);
                let from = conversation.clone();
                asked = self.in_history(move |history| handoff(history, &from)).await + &asked;
            }
            // Kept before the panel is told the command runs, so it shows the command in its conversation.
            let exchange = self.ask_in(&conversation, text, source == Source::Saambha).await;
            if !started {
                self.title(&conversation, text);
            }
            Some(exchange)
        };
        let command = how.ui && matches!(source, Source::Spoken | Source::Typed);
        let run = self.runs.start_with(&conversation, command, how.ui, how.stop.clone());
        if how.ui {
            self.status.set_task(&conversation, "Thinking");
            self.harnesses.unload_stale(&picks.model).await;
        }
        if !options.ephemeral {
            self.compact_if_full(&*assistant, &conversation, how.ui).await;
        }
        if how.ui {
            self.status.set_task(&conversation, "Thinking");
        }
        let on_event = |event| steps.on_event(event);
        let answer = self.ask(&*assistant, &conversation, &asked, options, &on_event, &run).await;
        let reply = match answer {
            Answer::Agent(text) | Answer::Saambha(text) if options.raw => reply::plain(&text),
            answer => self.checked(&*assistant, &conversation, answer, options, &on_event, &run).await,
        };
        let (steps, usage) = steps.taken();
        if let Some(exchange) = exchange {
            // Kept before the panel is told the command is done, so it shows the reply.
            self.answer_in(&conversation, exchange, reply.clone(), steps, usage).await;
        }
        drop(run);
        if how.ui {
            self.status.done(&conversation);
        }
        if speak && !reply.summary.is_empty() {
            self.speaker.speak(&reply.summary);
        }
        if !reply.branch.is_empty() && !options.ephemeral {
            tokio::spawn(self.clone().carry_on_in_branch(conversation, reply.branch.clone()));
        }
        reply
    }

    /// Runs [read] on the history off the runtime's threads, as it can wait for the database.
    async fn in_history<T: Send + 'static>(self: &Arc<Self>, read: impl FnOnce(&ChatHistory) -> T + Send + 'static) -> T {
        let me = self.clone();
        tokio::task::spawn_blocking(move || read(&me.history)).await.expect("the history doesn't panic")
    }

    /// Whether [conversation] has anything in the history yet.
    async fn started(self: &Arc<Self>, conversation: &str) -> bool {
        let conversation = conversation.to_string();
        self.in_history(move |history| history.has(&conversation)).await
    }

    /// Keeps [said] (Saambha's own if [automatic]) as it's sent in [conversation]: its exchange.
    async fn ask_in(self: &Arc<Self>, conversation: &str, said: &str, automatic: bool) -> i64 {
        let (conversation, said) = (conversation.to_string(), said.to_string());
        self.in_history(move |history| history.asked(&said, automatic, &conversation)).await
    }

    /// Keeps [reply] to the [exchange] in [conversation], and the [steps] and [usage] it took.
    async fn answer_in(self: &Arc<Self>, conversation: &str, exchange: i64, reply: Reply, steps: Vec<String>, usage: Option<crate::agent::Usage>) {
        let conversation = conversation.to_string();
        self.in_history(move |history| history.answered(&conversation, exchange, &reply, steps, usage)).await
    }

    /// Asks for a title for [conversation] from [request], its first message, in the background, and
    /// keeps it once it comes.
    fn title(self: &Arc<Self>, conversation: &str, request: &str) {
        let (me, conversation, request) = (self.clone(), conversation.to_string(), request.to_string());
        tokio::spawn(async move {
            match me.titler.title(&request).await {
                Ok(title) => {
                    let titled = conversation.clone();
                    me.in_history(move |history| history.titled(&titled, &title)).await;
                    me.status.titled();
                }
                Err(why) => log::warn!("Can't title the conversation {conversation}: {why}"),
            }
        });
    }

    /// Branches [conversation] and runs [text] there. Boxed, as the command can branch again.
    fn carry_on_in_branch(self: Arc<Self>, conversation: String, text: String) -> crate::BoxFuture<'static, ()> {
        Box::pin(async move {
            if let Some(to) = self.branch_off(&conversation).await {
                self.run_in(&to, &text, false, Source::Typed, &How::desktop()).await;
            }
        })
    }

    /// Copy history alone when there's no session. A failed session copy must stop the follow-up.
    pub async fn branch_off(self: &Arc<Self>, from: &str) -> Option<String> {
        let to = (self.new_conversation_id)();
        let (picks, assistant) = self.harnesses.running(from);
        if assistant.knows(from) && let Err(why) = assistant.branch(from, &to).await {
            if matches!(picks.harness.as_str(), "claude" | "codex") {
                log::warn!("Can't branch the conversation {from}: {why}");
                self.status.branch_failed();
                return None;
            }
            log::info!("The harness can't copy the conversation ({why}): it's handed the chat instead");
        }
        let (original, copy) = (from.to_string(), to.clone());
        self.in_history(move |history| history.branch(&original, &copy)).await;
        self.harnesses.ran_with(&to, &picks);
        self.open.open(&to);
        log::info!("Branched the conversation {from} as {to}");
        Some(to)
    }

    /// Runs [text] as the task [name], in a new conversation of its own, with the default picks,
    /// leaving the chat's active picks be: the reply, kept in the history.
    /// [stop] stops it.
    pub async fn run_task(self: &Arc<Self>, name: &str, text: &str, stop: Arc<tokio::sync::Notify>) -> Result<Reply, String> {
        crate::tasks::Tasks::check(name)?;
        let conversation = (self.new_conversation_id)();
        let picks = self.harnesses.picks_for(&conversation);
        let agent = self.tasks.agent(name, &picks)?;
        log::info!("TASK {name} in {conversation} with {picks:?}: {text:?}");
        let steps = StepTracker::new(self.status.clone(), &conversation);
        let asked = format!("[typed] [task {name}, run on its own: nobody is watching as it runs] {text}");
        let exchange = self.ask_in(&conversation, text, true).await;
        self.tasks.record(name, &conversation);
        let run = self.runs.start_with(&conversation, false, true, stop);
        self.status.set_task(&conversation, &format!("Running task {name}"));
        let on_event = |event| steps.on_event(event);
        let answer = self.ask(&*agent, &conversation, &asked, &Options::default(), &on_event, &run).await;
        let reply = self.checked(&*agent, &conversation, answer, &Options::default(), &on_event, &run).await;
        let (steps, usage) = steps.taken();
        self.answer_in(&conversation, exchange, reply.clone(), steps, usage).await;
        self.harnesses.ran_with(&conversation, &picks);
        drop(run);
        self.status.done(&conversation);
        Ok(reply)
    }

    /// Starts [text] as a subtask of [parent], in a new conversation of its own (returned) that works on
    /// it in the background, its reply going back to [parent]: run by the agent [agent], or else by
    /// Saambha with [parent]'s picks as [overrides] changes them.
    pub async fn subtask(self: &Arc<Self>, parent: &str, text: &str, agent: Option<&str>, overrides: &Overrides) -> Result<String, String> {
        match agent {
            Some(_) if overrides.any() => Err("an agent's subtask runs with the harness, model and effort its AGENT.md gives it".into()),
            Some(name) => self.delegate(name, parent, text).await,
            None => {
                let picks = self.harnesses.overridden(Some(parent), overrides).await?;
                let conversation = (self.new_conversation_id)();
                self.harnesses.ran_with(&conversation, &picks);
                self.subtasks.start(&conversation, parent);
                tokio::spawn(self.clone().run_subtask(conversation.clone(), text.to_string()));
                Ok(conversation)
            }
        }
    }

    /// Hands [text] to the agent [name] as a task, for [parent]: the task's conversation, once its
    /// workspace is made. The agent works on it in the background; what it replies, and what it
    /// changed, come back to [parent].
    async fn delegate(self: &Arc<Self>, name: &str, parent: &str, text: &str) -> Result<String, String> {
        let conversation = (self.new_conversation_id)();
        let (me, made) = (self.clone(), conversation.clone());
        let (name, parent) = (name.to_string(), parent.to_string());
        tokio::task::spawn_blocking(move || me.team.start(&name, &parent, &made)).await.map_err(|e| e.to_string())??;
        // Kept before the task's conversation is handed out, so opening it shows the task.
        let exchange = self.agent_asked(&conversation, text).await;
        tokio::spawn(self.clone().work_on(conversation.clone(), text.to_string(), exchange));
        Ok(conversation)
    }

    /// Carries the subtask in [conversation] on with [text] (an answer, or more to do), in the background.
    pub fn continue_subtask(self: &Arc<Self>, conversation: &str, text: &str) -> Result<(), String> {
        let (conversation, text) = (conversation.to_string(), text.to_string());
        if self.team.task(&conversation).is_some() {
            let me = self.clone();
            tokio::spawn(async move {
                let exchange = me.agent_asked(&conversation, &text).await;
                me.work_on(conversation, text, exchange).await;
            });
        } else if self.subtasks.parent(&conversation).is_some() {
            tokio::spawn(self.clone().run_subtask(conversation, text));
        } else {
            return Err("there's no subtask in that conversation".into());
        }
        Ok(())
    }

    /// Every subtask's parent (plain or an agent's), by its conversation.
    pub fn subtask_parents(&self) -> std::collections::HashMap<String, String> {
        let mut parents = self.subtasks.parents();
        parents.extend(self.team.tasks().into_iter().map(|(task, started)| (task, started.parent)));
        parents
    }

    /// Saambha works on [text] in the plain subtask's [conversation], and its parent is told the reply.
    async fn run_subtask(self: Arc<Self>, conversation: String, text: String) {
        let Some(parent) = self.subtasks.parent(&conversation) else { return };
        log::info!("SUBTASK in {conversation} for {parent}: {text:?}");
        let reply = self.run_in(&conversation, &text, false, Source::Subtask, &How::desktop()).await;
        let said = [reply.summary, reply::as_text(&reply.details)].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
        let message = format!("[The subtask replied in its conversation {conversation}]\n\n{said}");
        self.run_in(&parent, &message, false, Source::Saambha, &How::desktop()).await;
    }

    /// Keeps [text], handed to the agent in its task's [conversation], in the history: its exchange.
    async fn agent_asked(self: &Arc<Self>, conversation: &str, text: &str) -> i64 {
        let started = self.started(conversation).await;
        let exchange = self.ask_in(conversation, text, false).await;
        if !started {
            self.title(conversation, text);
        }
        exchange
    }

    /// The agent works on [text], kept as [exchange], in its task's [conversation], then hands back
    /// what it changed, and its parent is told both.
    async fn work_on(self: Arc<Self>, conversation: String, text: String, exchange: i64) {
        let Some(task) = self.team.task(&conversation) else { return };
        log::info!("AGENT {} in {conversation}: {text:?}", task.agent);
        let run = self.runs.start(&conversation, false);
        self.status.set_task(&conversation, "Working");
        let steps = StepTracker::new(self.status.clone(), &conversation);
        let said = match self.team.assistant(&conversation) {
            Ok(agent) => match self.ask(&*agent, &conversation, &text, &Options::default(), &|event| steps.on_event(event), &run).await {
                Answer::Agent(text) | Answer::Saambha(text) => text,
            },
            Err(why) => format!("blocked: it couldn't start: {why}"),
        };
        let (steps, usage) = steps.taken();
        self.answer_in(&conversation, exchange, reply::plain(&said), steps, usage).await;
        self.status.set_task(&conversation, "Handing back");
        let summary: String = text.lines().next().unwrap_or_default().chars().take(72).collect();
        let (me, from, message) = (self.clone(), conversation.clone(), format!("{}: {summary}", task.agent));
        let changes = match tokio::task::spawn_blocking(move || me.team.hand_back(&from, &message)).await {
            Ok(Ok(Some(handed))) => format!("Its changes are on the branch {} ({}).", handed.branch, handed.files.join(", ")),
            Ok(Ok(None)) => "It changed nothing.".to_string(),
            Ok(Err(why)) => format!("Its changes couldn't be handed back: {why}"),
            Err(why) => format!("Its changes couldn't be handed back: {why}"),
        };
        drop(run);
        self.status.done(&conversation);
        let message = format!("[The agent {} replied in its task's conversation {conversation}]\n\n{said}\n\n{changes}", task.agent);
        self.run_in(&task.parent, &message, false, Source::Saambha, &How::desktop()).await;
    }

    /// Compacts the conversation the chat shows, to free the model's context.
    pub async fn compact(&self) -> Result<(), String> {
        let conversation = self.open.shown().ok_or("there's no conversation to compact")?;
        self.status.set_task(&conversation, "Compacting");
        let (_, assistant) = self.harnesses.running(&conversation);
        let compacted = assistant.compact(&conversation).await;
        self.status.done(&conversation);
        match &compacted {
            Ok(()) => log::info!("Compacted the conversation"),
            Err(why) => log::warn!("Can't compact the conversation: {why}"),
        }
        compacted
    }

    /// Compacts [conversation] if it fills more than auto_compact of [agent]'s model's context, showing it
    /// if [shown].
    async fn compact_if_full(&self, agent: &dyn Assistant, conversation: &str, shown: bool) {
        let Some(context) = agent.context(conversation) else { return };
        if (context.used as f64) < context.window as f64 * self.auto_compact.get() {
            return;
        }
        log::info!("The conversation fills {} of {} tokens: compacting it first", context.used, context.window);
        if shown {
            self.status.set_task(conversation, "Compacting");
        }
        if let Err(why) = agent.compact(conversation).await {
            log::warn!("Can't compact the conversation: {why}");
        }
        if shown {
            self.status.done(conversation);
        }
    }

    /// [agent]'s answer to [text] in [conversation] with [options], unless [run] is stopped first (which
    /// kills the agent's run).
    async fn ask(&self, agent: &dyn Assistant, conversation: &str, text: &str, options: &Options, on_event: EventHandler<'_>, run: &Run) -> Answer {
        let answer = tokio::select! {
            answer = agent.ask_with(conversation, text, options, on_event) => answer,
            () = run.stop.notified() => {
                log::info!("Stopped by the user");
                Answer::Saambha("Stopped.".into())
            }
        };
        log::info!("RESPONSE: {answer:?}");
        answer
    }

    /// The reply [answer] is. One that isn't valid goes back to the agent (in [conversation]) with what's
    /// wrong, up to reply_tries times.
    async fn checked(&self, agent: &dyn Assistant, conversation: &str, mut answer: Answer, options: &Options, on_event: EventHandler<'_>, run: &Run) -> Reply {
        let mut tries = self.reply_tries;
        loop {
            let text = match answer {
                Answer::Saambha(text) => return reply::plain(&text),
                Answer::Agent(text) => text,
            };
            let why = match reply::check(&text, &self.skills_dir.get(), &self.refs_dir) {
                Ok(reply) => return reply,
                Err(why) => why,
            };
            if tries == 0 {
                log::warn!("Rejecting invalid reply after all retries: {why}");
                return reply::plain("I couldn't display the agent's reply.");
            }
            tries -= 1;
            log::warn!("The reply isn't valid, asking again: {why}");
            let again = format!("[typed] [Saambha] Your last reply couldn't be shown: {why}. Send it again as only the JSON \
                                 document the system prompt describes, nothing before or after it.");
            answer = self.ask(agent, conversation, &again, options, on_event, run).await;
        }
    }

    /// Runs the on_done of [ticked]'s check, if it has one: [ticked] (a check, or the card holding it, as
    /// JSON with "done" as it is now) goes to the script on its input.
    pub async fn ticked(&self, ticked: reply::Component) {
        let Some(check) = ticked.checkbox() else { return };
        if check.on_done.is_empty() {
            return;
        }
        let command = match reply::hook(&check.on_done, &self.skills_dir.get()) {
            Ok(command) => command,
            Err(why) => return log::warn!("Not running an on_done: {why}"),
        };
        log::info!("Ticked: running {command:?}");
        let input = serde_json::to_vec(&ticked).expect("a component as JSON");
        let run = async {
            let mut child = tokio::process::Command::new(&command[0]).args(&command[1..]).current_dir(self.skills_dir.get())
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

    /// Erases [conversation] from Saambha's history without touching the underlying harness session,
    /// stopping any active run in it and closing it if open. Scheduled tasks' runs, and the agents' tasks
    /// they started, are refused.
    pub fn delete_conversation(&self, conversation: &str) -> bool {
        let runs: Vec<String> = self.tasks.list().into_iter().flat_map(|task| task.runs).collect();
        if runs.iter().any(|run| run == conversation) || crate::agents::team::started_from(&runs, &self.subtask_parents()).iter().any(|c| c == conversation) {
            return false;
        }
        self.stop_in(conversation);
        let removed = self.history.delete(conversation);
        if self.open.shown().as_deref() == Some(conversation) {
            self.new_conversation();
        }
        removed
    }

    /// What the shown conversation (or the one *New conversation* starts) runs with.
    pub fn shown_picks(&self) -> Picks {
        self.harnesses.picks(self.open.shown().as_deref())
    }

    /// Switches the harness for the shown conversation (or the new one about to start), leaving the
    /// default picks untouched.
    pub fn switch_harness(&self, name: &str) {
        self.harnesses.switch_harness(name, self.open.shown().as_deref());
    }

    /// Switches the current harness's model for the shown conversation (or the new one about to start),
    /// leaving the default picks untouched.
    pub async fn switch_model(&self, model: &str) {
        self.harnesses.switch_model(model, self.open.shown().as_deref()).await;
    }

    /// Switches the effort for the shown conversation (or the new one about to start), leaving the
    /// default picks untouched.
    pub fn switch_effort(&self, effort: &str) {
        self.harnesses.switch_effort(effort, self.open.shown().as_deref());
    }

    /// Starts [command] in the background in [cwd] for [conversation]: returns its watch id once
    /// started. When it finishes on its own, its exit status and output wake [conversation].
    pub fn watch(self: &Arc<Self>, conversation: &str, command: &str, cwd: Option<std::path::PathBuf>) -> Result<u64, String> {
        let (conversation, command) = (conversation.trim(), command.trim());
        if conversation.is_empty() {
            return Err("Missing conversation".into());
        }
        if command.is_empty() {
            return Err("Empty command".into());
        }
        let watch = self.watches.start(conversation, command);
        let id = watch.id;
        tokio::spawn(self.clone().run_watch(watch, conversation.to_string(), command.to_string(), cwd));
        Ok(id)
    }

    /// Stops only the watched command [id], killing its process group without waking its conversation.
    pub fn stop_watch(&self, id: u64) {
        self.watches.stop(id);
    }

    async fn run_watch(self: Arc<Self>, watch: Watch, conversation: String, command: String, cwd: Option<std::path::PathBuf>) {
        log::info!("WATCH {} in {conversation}: {command:?}", watch.id);
        let mut proc = tokio::process::Command::new("bash");
        proc.args(["-c", &command])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        if let Some(dir) = cwd {
            proc.current_dir(dir);
        }
        let mut child = match proc.spawn() {
            Ok(child) => child,
            Err(why) => {
                drop(watch);
                let message = format!("[Background command couldn't start: `{command}`]\n\n{why}");
                self.run_in(&conversation, &message, false, Source::Saambha, &How::desktop()).await;
                return;
            }
        };
        let tail = Arc::new(Mutex::new(OutputTail::default()));
        let stdout = child.stdout.take().map(|r| tokio::spawn(drain_output(r, tail.clone())));
        let stderr = child.stderr.take().map(|r| tokio::spawn(drain_output(r, tail.clone())));
        let status = tokio::select! {
            status = child.wait() => status,
            () = watch.stop.notified() => {
                log::info!("WATCH {} stopped by the user", watch.id);
                if let Some(pid) = child.id() {
                    kill_group(pid);
                }
                let _ = child.wait().await;
                drop(watch);
                return;
            }
        };
        if let Some(task) = stdout { let _ = task.await; }
        if let Some(task) = stderr { let _ = task.await; }
        let output = std::mem::take(&mut *tail.lock().unwrap()).finish();
        drop(watch);
        let ended = match status {
            Ok(s) => s.code().map(|c| format!("exited {c}")).unwrap_or_else(|| format!("ended ({s})")),
            Err(why) => format!("failed ({why})"),
        };
        let message = format!("[Background command {ended}: `{command}`]\n\n{output}");
        self.run_in(&conversation, &message, false, Source::Saambha, &How::desktop()).await;
    }

    /// Starts Saambha over with [args] once nothing runs, in any conversation (so the run that asked can
    /// finish its reply, and none is cut off), and a moment more for the reply to be shown.
    pub async fn restart_when_idle(&self, args: Vec<String>) {
        log::info!("Restarting with {args:?} once idle");
        while self.status.activity().running_count() > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        (self.restart)(args);
    }
}

/// The chat so far of [conversation] in [history], for a harness that carries it on from another.
fn handoff(history: &ChatHistory, conversation: &str) -> String {
    let mut exchanges = Vec::new();
    let mut length = 0;
    history.backwards(conversation, |entry| {
        let reply = [entry.reply.as_str(), entry.details.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n");
        let said = if entry.automatic { String::new() } else { format!("User: {}\n", entry.said) };
        let exchange = format!("{said}You: {reply}\n\n");
        length += exchange.len();
        if length > HANDOFF_CHARS {
            return false;
        }
        exchanges.push(exchange);
        true
    });
    let chat: String = exchanges.into_iter().rev().collect();
    format!("[Saambha] This conversation was had with another agent harness until now, and carries on with you. \
             Its chat so far, oldest first (only what was said: not what was run or read on the way):\n\n{chat}\
             [End of the chat so far. The new message follows.]\n\n")
}

mod output;
mod steps;

#[cfg(test)]
pub mod fakes;

#[cfg(test)]
mod tests {
    use super::output::WATCH_OUTPUT_BYTES;
    use crate::status::Step;
    use std::sync::atomic::Ordering;

    use serde_json::json;

    use super::*;
    use crate::agent::preferences::Preferences;
    use crate::services::fakes::{world, world_in};
    use crate::status::State;

    /// Keeps an exchange in [conversation]: [said] (by Saambha itself if [automatic]) and the reply [reply].
    fn exchange(w: &fakes::World, conversation: &str, said: &str, reply: &str, automatic: bool) {
        w.now.fetch_add(1, Ordering::SeqCst);
        let time = w.services.history.asked(said, automatic, conversation);
        w.services.history.answered(conversation, time, &reply::plain(reply), Vec::new(), None);
    }

    /// Waits for [done], a while.
    async fn soon(done: impl Fn() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("it never happened");
    }

    #[tokio::test]
    async fn the_auto_compact_picked_applies_from_the_next_command() {
        let w = world();
        *w.assistant.context.lock().unwrap() = Some(crate::agent::Context { used: 5000, window: 10000 });

        w.services.run_command("hi", false, Source::Typed).await;
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 0, "under the default 75%");

        w.services.auto_compact.set(0.4);
        w.services.run_command("hi again", false, Source::Typed).await;
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_agent_works_on_its_task_then_its_parent_is_told() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        *w.agent.reply.lock().unwrap() = Some("done: nothing needed changing".into());

        let task = w.services.delegate("saambha-code", "parent", "Turn strangers away").await.unwrap();

        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;
        assert_eq!(*w.agent.ran_in.lock().unwrap(), std::slice::from_ref(&task));
        assert_eq!(*w.assistant.ran_in.lock().unwrap(), ["parent"]);
        let told = w.assistant.asked.lock().unwrap()[0].clone();
        assert!(told.contains(&format!("[The agent saambha-code replied in its task's conversation {task}]")), "{told}");
        assert!(told.contains("done: nothing needed changing") && told.contains("It changed nothing."), "{told}");
        let exchange = w.services.history.entries().into_iter().find(|e| e.session == task).unwrap();
        assert_eq!((exchange.said.as_str(), exchange.reply.as_str()), ("Turn strangers away", "done: nothing needed changing"));
        assert_eq!(w.services.open.get(), None); // what's open in the chat is left as it was
    }

    // TASK-5
    #[tokio::test]
    async fn an_agents_task_started_by_a_task_run_cannot_be_deleted() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        w.services.run_task("job-search", "find jobs", Arc::default()).await.unwrap();
        let run = w.services.tasks.runs("job-search").remove(0);

        let task = w.services.delegate("saambha-code", &run, "Apply").await.unwrap();
        let own = w.services.delegate("saambha-code", "chat", "Apply").await.unwrap();

        let kept = |session: &str| w.services.history.has(session);
        soon(|| kept(&task) && kept(&own)).await;
        assert!(!w.services.delete_conversation(&task));
        assert!(kept(&task));
        assert!(w.services.delete_conversation(&own));
    }

    // TASK-4, TASK-5
    #[tokio::test]
    async fn an_agents_task_started_by_a_finished_task_run_runs_until_it_answers() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        w.services.run_task("job-search", "find jobs", Arc::default()).await.unwrap();
        let run = w.services.tasks.runs("job-search").remove(0);
        w.agent.holding.store(true, std::sync::atomic::Ordering::SeqCst);

        let task = w.services.delegate("saambha-code", &run, "Apply").await.unwrap();

        soon(|| !w.agent.asked.lock().unwrap().is_empty()).await;
        assert_eq!(w.services.status.activity().running, [task]);
    }

    #[tokio::test]
    async fn an_agents_task_shows_as_work_until_its_changes_are_handed_back() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        let mut activity = w.services.status.subscribe();
        let shown = tokio::spawn(async move {
            let mut shown = Vec::new();
            while activity.changed().await.is_ok() {
                let look = activity.borrow_and_update().look();
                shown.push(look.clone());
                if look.0 == State::Ready {
                    return shown;
                }
            }
            shown
        });

        w.services.delegate("saambha-code", "parent", "Turn strangers away").await.unwrap();

        let shown = shown.await.unwrap();
        let handing_back = shown.iter().position(|look| *look == (State::Working, "Handing back".into()));
        assert!(handing_back.is_some_and(|at| shown[at + 1].0 == State::Ready), "{shown:?}");
    }

    #[tokio::test]
    async fn a_scheduled_task_shows_as_work_while_it_runs() {
        let w = world();

        w.services.run_task("job-search", "find jobs", Arc::default()).await.unwrap();

        assert_eq!(w.assistant.tasks.lock().unwrap()[0].as_deref(), Some("Running task job-search"));
        assert!(w.services.status.activity().working.is_empty());
    }

    fn picks(harness: &str, model: &str, effort: &str) -> crate::agent::preferences::Picks {
        crate::agent::preferences::Picks { harness: harness.into(), model: model.into(), effort: effort.into() }
    }

    // TASK-1, TASK-2
    #[tokio::test]
    async fn each_task_run_starts_a_new_conversation_with_default_picks_and_leaves_the_chats_picks_be() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("preferences.json"), r#"{"harness":"claude","effort":"low","models":{"claude":"haiku"}}"#).unwrap();
        let w = world_in(dir);
        w.services.harnesses.ran_with("chat", &picks("builtin", "saambha-gemma4:e4b", "off"));
        w.services.resume("chat"); // the chat shows a conversation that runs elsewhere
        let chats = w.services.shown_picks();

        w.services.run_task("job-search", "find jobs", Arc::default()).await.unwrap();
        w.services.run_task("job-search", "find more", Arc::default()).await.unwrap();

        let runs = w.services.tasks.runs("job-search");
        assert_eq!(runs.len(), 2);
        assert_ne!(runs[0], runs[1]);
        assert_eq!(w.claude.asked.lock().unwrap().len(), 2);
        assert_eq!(w.services.shown_picks(), chats);
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        for run in &runs {
            assert_eq!(kept.conversation(run), Some(picks("claude", "haiku", "low")));
        }
        assert!(!w.services.delete_conversation(&runs[0]));
    }

    // TASK-1, TASK-2
    #[tokio::test]
    async fn switching_the_chats_harness_does_not_affect_scheduled_task_runs() {
        let w = world();
        w.services.run_task("job-search", "find jobs", Arc::default()).await.unwrap();
        w.services.switch_harness("claude");

        w.services.run_task("job-search", "find more", Arc::default()).await.unwrap();

        assert_eq!(w.services.tasks.runs("job-search").len(), 2);
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 2);
        assert!(w.claude.asked.lock().unwrap().is_empty());
        assert_eq!(w.services.shown_picks().harness, "claude");
    }

    #[tokio::test]
    async fn an_agents_steps_show_as_it_works_and_stay_with_its_reply() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));

        let task = w.services.delegate("saambha-code", "parent", "Turn strangers away").await.unwrap();

        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;
        assert_eq!(*w.agent.tasks.lock().unwrap(), [Some("Working".into()), Some("Running skill spotify".into())]);
        let running = Step { what: "skill spotify".into(), done: false };
        assert_eq!(*w.agent.steps.lock().unwrap(), [vec![running.clone()], vec![Step { done: true, ..running }]]);
        let exchange = w.services.history.entries().into_iter().find(|e| e.session == task).unwrap();
        assert_eq!(exchange.steps, ["skill spotify"]);
    }

    #[tokio::test]
    async fn an_agents_task_is_kept_by_the_time_its_conversation_is_handed_out() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));

        let task = w.services.delegate("saambha-code", "parent", "Turn strangers away").await.unwrap();

        assert_eq!(w.services.history.first_said(&task).as_deref(), Some("Turn strangers away"));
    }

    #[tokio::test]
    async fn a_task_is_carried_on_in_its_own_conversation() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        let task = w.services.delegate("saambha-code", "parent", "Turn strangers away").await.unwrap();
        soon(|| w.assistant.asked.lock().unwrap().len() == 1).await;

        w.services.continue_subtask(&task, "Log them too").unwrap();

        soon(|| w.assistant.asked.lock().unwrap().len() == 2).await;
        assert_eq!(*w.agent.ran_in.lock().unwrap(), [task.clone(), task]);
        assert!(w.services.continue_subtask("conv-99", "more").unwrap_err().contains("no subtask"));
    }

    // SUBTASK-1, SUBTASK-2, SUBTASK-5
    #[tokio::test]
    async fn a_plain_subtask_runs_as_saambha_with_its_own_picks_then_its_parent_is_told() {
        let w = world();
        w.services.harnesses.ran_with("parent", &picks("builtin", "saambha-gemma4:e4b", "low"));
        w.services.resume("parent");
        let chats = w.services.shown_picks();
        *w.claude.reply.lock().unwrap() = Some(json!({"say": "Found it."}).to_string());
        let overrides = Overrides { harness: Some("claude".into()), ..Overrides::default() };

        let subtask = w.services.subtask("parent", "Look it up", None, &overrides).await.unwrap();

        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;
        assert_eq!(*w.claude.ran_in.lock().unwrap(), std::slice::from_ref(&subtask));
        assert!(w.claude.asked.lock().unwrap()[0].ends_with("] Look it up"));
        assert_eq!(*w.assistant.ran_in.lock().unwrap(), ["parent"]);
        let told = w.assistant.asked.lock().unwrap()[0].clone();
        assert!(told.contains(&format!("[The subtask replied in its conversation {subtask}]")) && told.contains("Found it."), "{told}");
        let exchange = w.services.history.entries().into_iter().find(|e| e.session == subtask).unwrap();
        assert_eq!((exchange.said.as_str(), exchange.automatic), ("Look it up", false));
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.conversation(&subtask), Some(picks("claude", "haiku", "low")));
        assert_eq!(kept.conversation("parent"), Some(picks("builtin", "saambha-gemma4:e4b", "low")));
        assert_eq!(w.services.shown_picks(), chats);
        assert_eq!(w.services.open.shown().as_deref(), Some("parent"));
    }

    // SUBTASK-4
    #[tokio::test]
    async fn a_plain_subtask_is_carried_on_in_its_own_conversation() {
        let w = world();
        let subtask = w.services.subtask("parent", "Look it up", None, &Overrides::default()).await.unwrap();
        soon(|| w.assistant.asked.lock().unwrap().len() == 2).await;

        w.services.continue_subtask(&subtask, "And the next").unwrap();

        soon(|| w.assistant.asked.lock().unwrap().len() == 4).await;
        let ran_in = w.assistant.ran_in.lock().unwrap().clone();
        assert_eq!(ran_in, [subtask.clone(), "parent".into(), subtask, "parent".into()]);
    }

    // SUBTASK-3
    #[tokio::test]
    async fn an_agents_subtask_takes_no_picks() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        let overrides = Overrides { effort: Some("low".into()), ..Overrides::default() };

        assert!(w.services.subtask("parent", "Code", Some("saambha-code"), &overrides).await.is_err());
        assert!(w.services.team.tasks().is_empty());
    }

    // TASK-4
    #[tokio::test]
    async fn a_plain_subtask_started_by_a_task_run_cannot_be_deleted() {
        let w = world();
        w.services.run_task("job-search", "find jobs", Arc::default()).await.unwrap();
        let run = w.services.tasks.runs("job-search").remove(0);

        let subtask = w.services.subtask(&run, "Apply", None, &Overrides::default()).await.unwrap();

        let kept = |session: &str| w.services.history.has(session);
        soon(|| kept(&subtask)).await;
        assert!(!w.services.delete_conversation(&subtask));
    }

    #[tokio::test]
    async fn there_is_no_agent_by_another_name() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));

        assert!(w.services.delegate("coder", "parent", "Code").await.unwrap_err().contains("no agent \"coder\""));
    }

    #[test]
    fn the_handoff_is_the_chat_oldest_first_with_saambhas_own_commands_unmarked() {
        let w = world();
        exchange(&w, "c1", "play Starboy", "Playing.", false);
        exchange(&w, "c1", "check the jobs", "Two new.", true);
        exchange(&w, "other", "elsewhere", "Not this one.", false);

        let handoff = handoff(&w.services.history, "c1");

        let chat = handoff.split_once("\n\n").unwrap().1.rsplit_once("[End of the chat so far").unwrap().0;
        assert_eq!(chat, "User: play Starboy\nYou: Playing.\n\nYou: Two new.\n\n");
        assert!(handoff.ends_with("The new message follows.]\n\n"));
    }

    #[test]
    fn the_handoff_keeps_the_newest_of_a_long_chat_that_fit() {
        let w = world();
        let long = "word ".repeat(HANDOFF_CHARS / 5 / 3);
        for i in 0..5 {
            exchange(&w, "c1", &format!("ask {i}"), &long, false);
        }

        let handoff = handoff(&w.services.history, "c1");

        assert!(handoff.len() < HANDOFF_CHARS + 1000, "{}", handoff.len());
        assert!(!handoff.contains("User: ask 2\n") && handoff.contains("User: ask 3\n") && handoff.contains("User: ask 4\n"));
    }

    #[tokio::test]
    async fn ticking_a_card_runs_its_on_done_with_the_card() {
        let w = world();
        let skills = w.services.skills_dir.get();
        std::fs::create_dir_all(&skills).unwrap();
        let (script, out) = (skills.join("mark.sh"), skills.join("ticked.json"));
        std::fs::write(&script, format!("cat > {}\n", out.display())).unwrap();
        let check = crate::agent::reply::Check { done: true, on_done: vec!["sh".into(), script.display().to_string()], text: String::new() };
        let card = crate::agent::reply::Component::Card { title: "A".into(), check: Some(check),
            subtitle: String::new(), link: "https://a".into(), fields: Default::default(), tags: Vec::new(), body: String::new(), children: Vec::new() };

        w.services.ticked(card).await;

        let ticked: serde_json::Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
        assert_eq!((ticked["check"]["done"].clone(), ticked["link"].clone()), (json!(true), json!("https://a")));
    }

    /// Sets [w]'s clock past the hour the open conversation is kept for, unused.
    fn an_hour_later(w: &fakes::World) {
        let used = std::time::SystemTime::now() - std::time::Duration::from_secs(3601);
        std::fs::File::options().write(true).open(w.dir.path().join("conversation")).unwrap().set_modified(used).unwrap();
        w.now.store(used.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 3601, Ordering::SeqCst);
    }

    #[tokio::test]
    async fn what_is_typed_goes_to_the_conversation_shown_however_long_unused() {
        let w = world();
        w.services.run_in_shown(None, "play music", Source::Typed).await;
        an_hour_later(&w);

        w.services.run_in_shown(Some("conv-1"), "louder", Source::Typed).await;

        let sessions: Vec<_> = w.services.history.entries().into_iter().map(|e| e.session).collect();
        assert_eq!(sessions, ["conv-1", "conv-1"]);
        assert_eq!(w.services.open.get().as_deref(), Some("conv-1"));
    }

    // CHAT-1, CHAT-17
    #[tokio::test]
    async fn what_was_typed_in_a_conversation_the_chat_has_moved_on_from_leaves_it_where_it_is() {
        let w = world();
        w.services.run_in_shown(None, "play music", Source::Typed).await;
        w.services.new_conversation();

        w.services.run_in_shown(Some("conv-1"), "louder", Source::Typed).await;

        let sessions: Vec<_> = w.services.history.entries().into_iter().map(|e| e.session).collect();
        assert_eq!(sessions, ["conv-1", "conv-1"]);
        assert_eq!(w.services.open.shown(), None);
    }

    #[tokio::test]
    async fn what_is_typed_in_a_new_conversation_starts_one() {
        let w = world();
        w.services.run_in_shown(None, "play music", Source::Typed).await;

        w.services.run_in_shown(None, "what's the time", Source::Typed).await;

        let sessions: Vec<_> = w.services.history.entries().into_iter().map(|e| e.session).collect();
        assert_eq!(sessions, ["conv-1", "conv-2"]);
        assert_eq!(w.services.open.get().as_deref(), Some("conv-2"));
    }

    #[tokio::test]
    async fn the_chat_keeps_showing_its_conversation_however_long_unused_till_a_spoken_command_starts_one() {
        let w = world();
        w.services.run_in_shown(None, "play music", Source::Typed).await;
        an_hour_later(&w);

        assert_eq!(w.services.open.shown().as_deref(), Some("conv-1"));
        assert_eq!(w.services.open.shown().as_deref(), Some("conv-1"));

        w.services.run_command("louder", true, Source::Spoken).await;

        assert_eq!(w.services.open.shown().as_deref(), Some("conv-2"));
    }

    #[tokio::test]
    async fn a_command_after_an_hour_unused_starts_a_new_conversation_and_opens_it() {
        let w = world();
        w.services.run_command("play music", true, Source::Spoken).await;
        an_hour_later(&w);

        w.services.run_command("louder", true, Source::Spoken).await;

        let sessions: Vec<_> = w.services.history.entries().into_iter().map(|e| e.session).collect();
        assert_eq!(sessions, ["conv-1", "conv-2"]);
        assert_eq!(w.services.open.get().as_deref(), Some("conv-2"));
    }

    #[tokio::test]
    async fn what_saambha_sends_itself_is_answered_as_typed_and_kept_as_its_own() {
        let w = world();

        w.services.run_command("carry on", false, Source::Saambha).await;

        assert_eq!(*w.assistant.asked.lock().unwrap(), ["[typed] carry on"]);
        assert!(w.services.history.entries()[0].automatic);
    }

    #[tokio::test]
    async fn a_reply_that_branches_carries_on_in_a_copy_of_the_conversation() {
        let w = world();
        *w.assistant.reply.lock().unwrap() = Some(json!({"say": "Over there.", "branch": "Discuss options"}).to_string());
        w.services.run_command("let's discuss options elsewhere", false, Source::Typed).await;
        *w.assistant.reply.lock().unwrap() = None;

        while w.assistant.asked.lock().unwrap().len() < 2 || w.services.history.entries().len() < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        assert_eq!(w.assistant.asked.lock().unwrap()[1], "[typed] Discuss options");
        assert_eq!(*w.assistant.ran_in.lock().unwrap(), ["conv-1", "conv-2"]);
        assert_eq!(w.services.open.get().as_deref(), Some("conv-2"));
        let mut conversations: Vec<(String, Vec<String>)> = w.services.history.summaries().iter()
            .map(|c| (c.session.clone(), w.services.history.page(&c.session, None, 100).entries.iter().map(|e| e.said.clone()).collect())).collect();
        conversations.sort();
        assert_eq!(conversations, [
            ("conv-1".to_string(), vec!["let's discuss options elsewhere".to_string()]),
            ("conv-2".to_string(), vec!["let's discuss options elsewhere".to_string(), "Discuss options".to_string()]),
        ]);
    }

    // CHAT-14
    #[tokio::test]
    async fn a_failed_branch_reports_an_error_and_never_sends_the_follow_up() {
        let w = world();
        w.services.harnesses.switch_harness("claude", None);
        w.claude.fail_branch.store(true, Ordering::SeqCst);
        *w.claude.reply.lock().unwrap() = Some(json!({"say": "Over there.", "branch": "Discuss options"}).to_string());

        w.services.run_command("branch off", false, Source::Typed).await;
        soon(|| w.services.status.activity().branch_failures == 1).await;

        assert_eq!(*w.claude.asked.lock().unwrap(), ["[typed] branch off"]);
        assert_eq!(w.services.open.get().as_deref(), Some("conv-1"));
        assert_eq!(w.services.history.summaries().len(), 1);
    }

    // CHAT-14
    #[tokio::test]
    async fn a_conversation_without_a_harness_session_branches_with_history() {
        let w = world();
        w.services.run_command("first", false, Source::Typed).await;
        w.services.harnesses.switch_harness("claude", Some("conv-1"));
        w.claude.fail_branch.store(true, Ordering::SeqCst);

        w.services.branch_off("conv-1").await;

        assert_eq!(w.services.open.get().as_deref(), Some("conv-2"));
        assert_eq!(w.services.history.entries().len(), 2);
        assert_eq!(w.services.status.activity().branch_failures, 0);
    }

    /// The title each conversation has, once [n] have one.
    async fn titles(w: &fakes::World, n: usize) -> Vec<(String, String)> {
        let titled = || {
            let mut titled: Vec<(String, String)> = w.services.history.summaries().iter()
                .map(|c| (c.session.clone(), crate::ui::chat::title(&c.title, || w.services.history.first_said(&c.session)))).collect();
            titled.sort();
            titled
        };
        soon(|| w.services.history.summaries().iter().filter(|c| !c.title.is_empty()).count() >= n).await;
        titled()
    }

    fn title_with(w: &fakes::World, answer: Result<&str, &str>) {
        *w.titles.answer.lock().unwrap() = Some(answer.map(String::from).map_err(String::from));
    }

    #[tokio::test]
    async fn a_conversations_first_message_titles_it_with_the_builtin_model_whatever_the_harness() {
        let w = world();
        title_with(&w, Ok("Music playback"));
        w.services.harnesses.switch_harness("claude", None);
        let status = w.services.status.subscribe();

        w.services.run_command("play  some music", false, Source::Typed).await;
        assert_eq!(titles(&w, 1).await, [("conv-1".to_string(), "Music playback".to_string())]);
        w.services.run_command("louder", false, Source::Typed).await;

        let asked = w.titles.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].0, "saambha-gemma4:e4b");
        assert_eq!(asked[0].1[1]["content"], "play  some music");
        assert!(status.has_changed().unwrap());
        assert!(w.claude.asked.lock().unwrap().iter().all(|asked| !asked.contains("title")));
    }

    #[tokio::test]
    async fn without_a_title_a_conversation_is_named_by_its_first_message() {
        let w = world();
        title_with(&w, Err("down"));

        w.services.run_command("play  some music", false, Source::Typed).await;
        soon(|| !w.titles.asked.lock().unwrap().is_empty()).await;

        assert_eq!(titles(&w, 0).await, [("conv-1".to_string(), "play some music".to_string())]);
    }

    #[tokio::test]
    async fn a_branch_keeps_its_conversations_title_and_asks_for_none() {
        let w = world();
        title_with(&w, Ok("Weighing options"));
        *w.assistant.reply.lock().unwrap() = Some(json!({"say": "Over there.", "branch": "Discuss options"}).to_string());
        w.services.run_command("let's discuss options elsewhere", false, Source::Typed).await;
        *w.assistant.reply.lock().unwrap() = None;
        soon(|| w.services.history.entries().len() == 3).await;

        assert_eq!(titles(&w, 2).await, [("conv-1".to_string(), "Weighing options".to_string()), ("conv-2".to_string(), "Weighing options".to_string())]);
        assert_eq!(w.titles.asked.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_agents_task_is_titled_from_the_task_and_a_scheduled_tasks_conversation_is_not_asked_for_one() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        title_with(&w, Ok("Turning strangers away"));

        let task = w.services.delegate("saambha-code", "parent", "Turn strangers away").await.unwrap();
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;
        w.services.run_task("job-search", "Run the job-search skill", Arc::default()).await.unwrap();

        let asked: Vec<String> = w.titles.asked.lock().unwrap().iter().map(|(_, messages)| messages[1]["content"].as_str().unwrap().into()).collect();
        assert!(asked.contains(&"Turn strangers away".to_string()), "{asked:?}");
        assert!(!asked.iter().any(|a| a.contains("job-search")), "{asked:?}");
        assert!(titles(&w, 2).await.contains(&(task, "Turning strangers away".to_string())));
    }

    #[tokio::test]
    async fn the_first_command_opens_a_conversation_with_it_and_the_reply_follows() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let services = w.services.clone();
        let command = tokio::spawn(async move { services.run_command("play music", false, Source::Typed).await });
        while w.assistant.asked.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }

        assert_eq!(w.services.open.get().as_deref(), Some("conv-1"));
        assert_eq!(w.services.status.activity().work_in("conv-1").map(|work| work.task.as_str()), Some("Thinking"));
        let exchange = &w.services.history.entries()[0];
        assert_eq!((exchange.session.as_str(), exchange.said.as_str(), exchange.reply.as_str()), ("conv-1", "play music", ""));

        w.assistant.hold.notify_waiters();
        command.await.unwrap();
        assert_eq!(w.services.history.entries()[0].reply, "You said: [typed] play music");
        assert!(w.services.status.activity().working.is_empty());
    }

    #[tokio::test]
    async fn stop_stops_the_command_but_not_a_task_running_beside_it() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let services = w.services.clone();
        let task = tokio::spawn(async move { services.run_task("job-search", "find jobs", Arc::default()).await });
        let services = w.services.clone();
        let command = tokio::spawn(async move { services.run_command("play music", false, Source::Typed).await });
        while w.assistant.asked.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }

        w.services.stop_commands();
        assert_eq!(command.await.unwrap().summary, "Stopped.");
        w.assistant.hold.notify_waiters();

        assert_eq!(task.await.unwrap().unwrap().summary, "You said: [typed] [task job-search, run on its own: nobody is watching as it runs] find jobs");
    }

    #[tokio::test]
    async fn stopping_a_conversation_stops_only_what_runs_in_it() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let services = w.services.clone();
        let task = tokio::spawn(async move { services.run_task("job-search", "find jobs", Arc::default()).await });
        while w.services.status.activity().running.is_empty() {
            tokio::task::yield_now().await;
        }
        let running = w.services.status.activity().running[0].clone();

        w.services.stop_in("other-conversation");
        w.services.stop_in(&running);

        assert_eq!(task.await.unwrap().unwrap().summary, "Stopped.");
        assert!(w.services.status.activity().running.is_empty());
    }

    #[tokio::test]
    async fn the_models_to_switch_to_are_those_made_for_saambha() {
        assert_eq!(world().services.harnesses.models(None).await, ["saambha-gemma4:e4b", "saambha-gemma4:12b"]);
    }

    #[tokio::test]
    async fn switching_the_model_unloads_the_old_one_and_saves_only_the_open_conversation() {
        let w = world();
        w.services.resume("conv-1");

        w.services.switch_model("saambha-gemma4:12b").await;
        w.services.switch_model("saambha-gemma4:12b").await;

        assert_eq!(w.services.shown_picks().model, "saambha-gemma4:12b");
        assert_eq!(*w.ollama.unloaded.lock().unwrap(), ["saambha-gemma4:e4b"]);
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.model("builtin"), None);
        assert_eq!(kept.conversation("conv-1"), Some(picks("builtin", "saambha-gemma4:12b", "off")));
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_harness_on_an_existing_conversation_runs_typed_messages_there_and_leaves_defaults_be() {
        let w = world();
        w.services.run_in_shown(None, "first", Source::Typed).await;
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 1);

        // Switch the open conversation (conv-1) from builtin to claude and send a typed message.
        w.services.switch_harness("claude");
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.harness(), None);
        assert_eq!(kept.conversation("conv-1"), Some(picks("claude", "haiku", "low")));

        w.services.run_in_shown(Some("conv-1"), "second", Source::Typed).await;
        assert_eq!(w.claude.asked.lock().unwrap().len(), 1);
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 1);

        // Switching to a new conversation returns to the default (builtin); resuming conv-1 returns to claude.
        w.services.new_conversation();
        assert_eq!(w.services.shown_picks(), picks("builtin", "saambha-gemma4:e4b", "off"));
        w.services.resume("conv-1");
        assert_eq!(w.services.shown_picks(), picks("claude", "haiku", "low"));
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_harness_on_new_conversation_applies_to_it_without_changing_defaults() {
        let w = world();
        w.services.new_conversation();
        w.services.switch_harness("claude");

        w.services.run_in_shown(None, "hello", Source::Typed).await;

        assert_eq!(w.claude.asked.lock().unwrap().len(), 1);
        assert!(w.assistant.asked.lock().unwrap().is_empty());
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.harness(), None);
        assert_eq!(kept.conversation("conv-1"), Some(picks("claude", "haiku", "low")));

        w.services.new_conversation();
        assert_eq!(w.services.shown_picks(), picks("builtin", "saambha-gemma4:e4b", "off"));
    }

    // CHAT-16
    #[tokio::test]
    async fn a_conversation_woken_in_the_background_runs_with_its_own_picks_and_leaves_the_shown_ones_be() {
        let w = world();
        w.services.harnesses.ran_with("c1", &picks("claude", "haiku", "low"));
        w.services.resume("c2");

        w.services.watch("c1", "true", None).unwrap();
        soon(|| !w.claude.asked.lock().unwrap().is_empty()).await;

        assert!(w.assistant.asked.lock().unwrap().is_empty());
        assert_eq!(w.services.shown_picks(), picks("builtin", "saambha-gemma4:e4b", "off"));
        assert_eq!(w.services.harnesses.picks_for("c1"), picks("claude", "haiku", "low"));
    }

    // CHAT-16
    #[tokio::test]
    async fn switching_the_shown_conversation_leaves_another_running_with_its_own_picks() {
        let w = world();
        w.services.resume("c2");
        w.services.switch_harness("claude");

        w.services.watch("c1", "true", None).unwrap();
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;

        assert!(w.claude.asked.lock().unwrap().is_empty());
        assert_eq!(w.services.shown_picks(), picks("claude", "haiku", "low"));
        assert_eq!(w.services.harnesses.picks_for("c1"), picks("builtin", "saambha-gemma4:e4b", "off"));
    }

    #[tokio::test]
    async fn watched_command_runs_in_cwd_and_wakes_conversation_with_exit_and_output() {
        let w = world();
        let sub = w.dir.path().join("work");
        std::fs::create_dir(&sub).unwrap();

        let id = w.services.watch("c1", "pwd && echo err >&2 && exit 3", Some(sub.clone())).unwrap();
        assert!(id > 0);
        while w.assistant.asked.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let asked = w.assistant.asked.lock().unwrap().clone();
        assert_eq!(*w.assistant.ran_in.lock().unwrap(), ["c1"]);
        assert!(asked[0].contains("[Background command exited 3: `pwd && echo err >&2 && exit 3`]"), "{asked:?}");
        assert!(asked[0].contains(&sub.display().to_string()), "{asked:?}");
        assert!(asked[0].contains("err"), "{asked:?}");
        assert!(w.services.status.activity().watching.is_empty());
        assert!(w.services.history.entries()[0].automatic);
    }

    #[tokio::test]
    async fn watched_command_trims_large_output_to_the_tail() {
        let w = world();
        let cmd = format!("python3 -c 'print(\"A\" * {} + \"TAIL_MARKER\")'", WATCH_OUTPUT_BYTES + 2000);
        w.services.watch("c1", &cmd, None).unwrap();
        while w.assistant.asked.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let asked = w.assistant.asked.lock().unwrap().clone();
        assert!(asked[0].contains("trimmed to last"), "{asked:?}");
        assert!(asked[0].contains("TAIL_MARKER"), "{asked:?}");
        assert!(asked[0].len() < WATCH_OUTPUT_BYTES + 512, "len={}", asked[0].len());
    }

    #[tokio::test]
    async fn main_stop_leaves_watch_running_and_stop_watch_kills_it_without_waking() {
        let w = world();
        let pid_file = w.dir.path().join("child.pid");
        let cmd = format!("sleep 60 & echo $! > {}; wait", pid_file.display());
        let id = w.services.watch("c1", &cmd, None).unwrap();
        while !pid_file.exists() || std::fs::read_to_string(&pid_file).unwrap_or_default().trim().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let child_pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();

        // Main stop and /stop leave the watch running.
        w.services.stop_in("c1");
        w.services.stop_commands();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(w.services.status.activity().watching.len(), 1);
        assert_eq!(unsafe { libc::kill(child_pid, 0) }, 0);

        // Stopping the watch kills both the shell and its child without waking the conversation.
        w.services.stop_watch(id);
        while !w.services.status.activity().watching.is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_ne!(unsafe { libc::kill(child_pid, 0) }, 0);
        assert!(w.assistant.asked.lock().unwrap().is_empty());
    }
}
