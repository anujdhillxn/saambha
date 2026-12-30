//! What Saambha does, for the HTTP API and the dot alike, with the services it does it with (see main.rs
//! for the real ones).

use std::sync::Arc;

use json_blocks::{ActionRegistry, ProviderRegistry};

use crate::agent::{Answer, Assistant, Options};
use crate::history::{ChatHistory, Took};
use crate::logs::LogFile;
use crate::open_conversation::OpenConversation;
use crate::agent::harnesses::{Harnesses, Overrides};
use crate::agent::preferences::Picks;
use crate::agent::reply::{self, Reply};
use crate::artifact_chats::Viewed;
use crate::refs;
use crate::runs::{Message, Outcome, Run, Runs, Turn};
use crate::skill_scripts;
use crate::status::Status;
use crate::voice_output::narrator::Speaker;
use crate::voice_input::whisper::Transcriber;
use crate::watches::Watches;
use conversations::handoff;
use steps::StepTracker;

/// Batch fast token bursts to avoid rebuilding chat widgets for every delta.
const DRAFT_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_millis(80);

pub struct Services {
    pub settings: Arc<crate::settings::Settings>,
    /// The named agents, and their tasks.
    pub team: crate::agents::team::Team,
    /// The subtasks, Saambha's own and the agents', by their conversations.
    pub subtasks: crate::subtasks::Subtasks,
    /// The harnesses that can run commands, and the one that runs them now.
    pub harnesses: Harnesses,
    pub preferences: Arc<crate::agent::preferences::Preferences>,
    pub speaker: Arc<dyn Speaker>,
    pub status: Arc<Status>,
    /// The conversation the next command carries on.
    pub open: OpenConversation,
    /// A new conversation's id.
    pub new_conversation_id: Box<dyn Fn() -> String + Send + Sync>,
    pub history: ChatHistory,
    pub replies: replies::Replies,
    pub artifacts: crate::artifacts::Artifacts,
    pub artifact_chats: crate::artifact_chats::ArtifactChats,
    /// Titles each conversation from its first message.
    pub titler: Arc<crate::titles::Titler>,
    pub log: LogFile,
    pub transcriber: Box<dyn Transcriber>,
    /// What runs on a schedule, each run in a conversation of its own.
    pub tasks: crate::tasks::Tasks,
    /// Runs the tasks that are shell commands.
    pub shell: Box<dyn shell::Shell>,
    /// Where the skills are: the only scripts an action may run.
    pub skills_dir: crate::agent::SkillsDirs,
    /// Where scripts write the components a reply's refs point to, besides the skills folder.
    pub refs_dir: std::path::PathBuf,
    /// How long a skill's action may run.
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

/// Why a run can't be steered (CHAT-39).
const UNSTEERABLE: &str = "agy can't be steered while it runs";
const COMPACTING: &str = "It can't be steered while the conversation is compacted";
/// The reply to a message that was taken out before it ran.
const TAKEN_OUT: &str = "The message was taken out before it ran.";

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
    /// A scheduled task's: its command isn't shown.
    Task,
}

impl Source {
    /// Whether the user didn't send it, so the chat doesn't show it.
    fn automatic(self) -> bool {
        matches!(self, Source::Saambha | Source::Task)
    }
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
    /// Whether it's kept in the history, rather than run on its own and forgotten.
    pub history: bool,
    /// The named agent it's for, in a new conversation.
    pub agent: Option<String>,
    /// The conversation it carries on: unless one of these says otherwise, the open one.
    pub conversation: Option<String>,
    /// The conversation it's a subtask of.
    pub parent: Option<String>,
    /// The artifact it's sent beside, if it is.
    pub beside: Option<Viewed>,
    /// The scheduled task it's a run of.
    pub task: Option<String>,
    /// Whether it's answered in the model's own words, without Saambha's prompt, skills or reply format.
    pub raw: bool,
    /// Whether it gives any per-run option, even an empty one: a named agent takes none.
    pub overridden: bool,
    /// What it runs with instead of the conversation's picks.
    pub overrides: Overrides,
    /// Its system_prompt, max_turns, tools and mcp_servers; the rest follow from the above.
    pub options: Options,
}

/// How a run goes, besides its command.
struct How {
    source: Source,
    /// Whether its reply is spoken here.
    speak: bool,
    /// Whether the dot and the chat show it.
    ui: bool,
    /// For the harness: ephemeral unless it's kept in the history.
    options: Options,
    /// Stops it, besides stopping it in [Runs].
    stop: Arc<tokio::sync::Notify>,
    /// The artifact it's sent beside, if it is.
    beside: Option<Viewed>,
}

impl How {
    /// A command on the desktop from [source], shown and kept, with its conversation's picks.
    fn desktop(source: Source) -> How {
        How { source, speak: false, ui: true, options: Options::default(), stop: Arc::default(), beside: None }
    }
}

impl Services {
    /// Runs [text], from [source], as a command in the conversation last used (a new one, from now, if none is
    /// used within the hour): the agent's reply, kept in the history and, if [speak], spoken here. A reply that branches the
    /// conversation does so once it's shown.
    pub async fn run_command(self: &Arc<Self>, text: &str, speak: bool, source: Source) -> Reply {
        let conversation = self.open.get().unwrap_or_else(|| self.start_conversation());
        self.open.open(&conversation); // and kept open a while longer
        self.run_in(&conversation, text, &How { speak, ..How::desktop(source) }).await.reply
    }

    /// Runs [text], from [source], as a command in [conversation], the one the chat shows (a new one if
    /// it shows none), however long it has gone unused: it's opened, so its reply shows there.
    pub async fn run_in_shown(self: &Arc<Self>, conversation: Option<&str>, text: &str, source: Source) -> Reply {
        self.run_beside(None, conversation, text, source).await
    }

    /// Runs [text] as run_in_shown does, sent beside the artifact [beside], if one is open, which the agent is
    /// told of.
    pub async fn run_beside(self: &Arc<Self>, beside: Option<Viewed>, conversation: Option<&str>, text: &str, source: Source) -> Reply {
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
        self.run_in(&conversation, text, &How { beside, ..How::desktop(source) }).await.reply
    }

    /// A new conversation, running with what *New conversation* picked.
    fn start_conversation(&self) -> String {
        let id = (self.new_conversation_id)();
        self.harnesses.start(&id);
        id
    }

    /// Runs [text] as a command in [conversation], open or not, with its own picks (unless [how] gives
    /// others), or by the agent whose task it's of. One that's ephemeral leaves the history be; one not
    /// shown, the dot and the chat.
    async fn run_in(self: &Arc<Self>, conversation: &str, text: &str, how: &How) -> Outcome {
        log::info!("INPUT: {text:?}");
        let conversation = conversation.to_string();
        let (source, options) = (how.source, &how.options);
        let agent = self.team.task(&conversation).map(|task| task.agent);
        let about = if options.raw { String::new() } else { self.about_artifact(&conversation, how.beside.as_ref()) };
        // Commands to read are marked, so the agent answers them in full instead of as speech.
        let mut asked = match source {
            _ if options.raw => text.to_string(),
            _ if agent.is_some() => format!("{about}{text}"), // the marks are for Saambha's own prompt
            Source::Spoken => format!("{about}{text}"),
            Source::Subtask => format!("[typed] {about}[subtask, run in the background: your reply goes back to the conversation that started it] {text}"),
            Source::Typed | Source::Saambha | Source::Task => format!("[typed] {about}{text}"),
        };
        let command = how.ui && matches!(source, Source::Spoken | Source::Typed);
        let message = (!source.automatic()).then(|| Message { said: text.into(), asked: asked.clone(), speak: how.speak });
        let mut run = self.runs.start_with(&conversation, command, how.ui, how.stop.clone(), message);
        match run.turn().await {
            Turn::Go => {}
            Turn::Answered(outcome) => return *outcome,
            Turn::TakenOut => return reply::plain(TAKEN_OUT).into(),
        }
        if let Some(agent) = agent {
            return self.run_agent(&agent, &conversation, text, &asked, how, run).await;
        }
        let steps = if how.ui { StepTracker::new(self.status.clone(), &conversation) } else { StepTracker::unshown(&conversation) };
        let (picks, assistant) = match &options.picks {
            Some(picks) => (picks.clone(), self.harnesses.assistant(picks)),
            None if options.ephemeral => {
                let picks = self.harnesses.defaults();
                (picks.clone(), self.harnesses.assistant(&picks))
            }
            None => self.harnesses.running(&conversation),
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
            let exchange = self.ask_in(&conversation, text, source.automatic()).await;
            run.kept();
            if !started {
                self.title(&conversation, text);
            }
            Some(exchange)
        };
        if how.ui {
            self.status.set_task(&conversation, "Thinking");
            self.harnesses.unload_stale(&picks.model).await;
        }
        if !options.ephemeral {
            self.compact_if_full(&*assistant, &picks, &conversation, how.ui, &run).await;
        }
        run.set_unsteerable(unsteerable(&*assistant));
        if how.ui {
            self.status.set_task(&conversation, "Thinking");
        }
        let (reply, exchange) = self.steered(&conversation, &run, exchange, async {
            match self.ask(&*assistant, &conversation, &asked, options, &steps, &run).await {
                Answer::Error(why) => reply::error(&why),
                Answer::Agent(text) | Answer::Saambha(text) if options.raw => reply::plain(&text),
                answer => self.checked(&*assistant, &conversation, answer, options, &steps, &run).await,
            }
        }).await;
        let took = steps.taken(&picks.harness);
        // Kept before the panel is told the command is done, so it shows the reply.
        let saved = self.answer_in(&conversation, exchange, reply.clone(), took).await;
        let outcome = Outcome::from(reply.clone());
        let speak = run.answer(&outcome) || how.speak;
        drop(run);
        if how.ui {
            self.status.finish(&conversation, saved && !options.raw);
        }
        if speak && !reply.summary.is_empty() {
            self.speaker.speak(&reply.summary);
        }
        if !reply.branch.is_empty() && !options.ephemeral {
            tokio::spawn(self.clone().carry_on_in_branch(conversation, reply.branch));
        }
        outcome
    }

    /// [work], which comes to the reply of [run] in [conversation], and the exchange it answers: [exchange], or
    /// that of the last message the run was given, each kept in the history as its agent gets it.
    async fn steered<T>(self: &Arc<Self>, conversation: &str, run: &Run, mut exchange: Option<i64>, work: impl Future<Output = T>) -> (T, Option<i64>) {
        let work = async {
            let done = work.await;
            run.steering.close();
            done
        };
        let keep = async {
            let mut taken = 0;
            while run.steering.took(taken).await {
                if let Some(said) = run.given() { // none if the conversation was deleted
                    exchange = Some(self.ask_in(conversation, &said, false).await);
                    run.took();
                }
                taken += 1;
            }
        };
        let (done, ()) = tokio::join!(work, keep);
        (done, exchange)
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

    /// Keeps [reply] to the [exchange] in [conversation], if it's kept in the history, and what it [took].
    async fn answer_in(self: &Arc<Self>, conversation: &str, exchange: Option<i64>, reply: Reply, took: Took) -> bool {
        let Some(exchange) = exchange else { return false };
        let conversation = conversation.to_string();
        self.in_history(move |history| history.answered(&conversation, exchange, &reply, took)).await
    }

    /// Compacts [conversation], which [agent] runs with [picks], if it fills more than auto_compact of its
    /// model's context, before [run], showing it if [shown].
    async fn compact_if_full(&self, agent: &dyn Assistant, picks: &Picks, conversation: &str, shown: bool, run: &Run) {
        let Some(context) = agent.context(conversation) else { return };
        if (context.used as f64) < context.window as f64 * self.auto_compact.get(&picks.pair()) {
            return;
        }
        log::info!("The conversation fills {} of {} tokens: compacting it first", context.used, context.window);
        run.set_unsteerable(Some(COMPACTING));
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
    async fn ask(&self, agent: &dyn Assistant, conversation: &str, text: &str, options: &Options, steps: &StepTracker, run: &Run) -> Answer {
        steps.asked();
        let on_event = |event| steps.on_event(event);
        let mut stream = steps.stream.subscribe();
        let render = async {
            while stream.changed().await.is_ok() {
                let text = stream.borrow_and_update().clone();
                let draft = reply::draft(&text, &self.reply_rules());
                self.status.draft(conversation, draft);
                tokio::time::sleep(DRAFT_REFRESH_INTERVAL).await;
            }
        };
        let answer = tokio::select! {
            biased; // one stopped as it waited never starts
            () = run.stop.notified() => {
                log::info!("Stopped by the user");
                Answer::Saambha("Stopped.".into())
            }
            answer = agent.ask_with(conversation, text, options, &run.steering, &on_event) => answer,
            () = render => unreachable!("the tracker holds the sender"),
        };
        if !matches!(answer, Answer::Agent(_)) {
            self.status.draft(conversation, None);
        }
        log::info!("RESPONSE: {answer:?}");
        answer
    }

    /// What a reply's components can point to, with the skills folders as they are now.
    pub fn reply_rules(&self) -> json_blocks::Rules {
        let (skills, timeout) = (self.skills_dir.clone(), self.on_done_timeout);
        reply::rules(&self.skills_dir.all(), &self.refs_dir, Arc::new(move || skill_scripts::actions(&skills.skills(), timeout)))
    }

    /// What the file at [path], a live ref's, holds now.
    pub fn read_ref(&self, path: &str) -> Result<json_blocks::Slot, String> {
        refs::read(path, &self.ref_folders(), &self.reply_rules())
    }

    /// The file at [path], if it's one a live ref can point to.
    pub fn find_ref(&self, path: &str) -> Result<std::path::PathBuf, String> {
        refs::find(path, &self.ref_folders())
    }

    /// Whether a live ref can point to [path], once there's a file there: why not, if it can't.
    pub fn check_ref(&self, path: &str) -> Result<(), String> {
        refs::check(path, &self.ref_folders())
    }

    fn ref_folders(&self) -> Vec<std::path::PathBuf> {
        refs::folders(&self.skills_dir.all(), &self.refs_dir)
    }

    /// The actions of the skills as they are now.
    pub fn actions(&self) -> ActionRegistry {
        skill_scripts::actions(&self.skills_dir.skills(), self.on_done_timeout)
    }

    /// The data providers of the skills as they are now.
    pub fn providers(&self) -> ProviderRegistry {
        skill_scripts::providers(&self.skills_dir.skills(), self.on_done_timeout)
    }

    /// The reply [answer] is. One that isn't valid goes back to the agent (in [conversation]) with what's
    /// wrong, up to reply_tries times.
    async fn checked(&self, agent: &dyn Assistant, conversation: &str, mut answer: Answer, options: &Options, steps: &StepTracker, run: &Run) -> Reply {
        let mut tries = self.reply_tries;
        loop {
            let text = match answer {
                Answer::Error(why) => return reply::error(&why),
                Answer::Saambha(text) => return reply::plain(&text),
                Answer::Agent(text) => text,
            };
            let why = match reply::check(&text, &self.reply_rules()) {
                Ok(reply) => return reply,
                Err(why) => why,
            };
            self.status.draft(conversation, None);
            if tries == 0 {
                log::warn!("Rejecting invalid reply after all retries: {why}");
                return reply::plain("I couldn't display the agent's reply.");
            }
            tries -= 1;
            log::warn!("The reply isn't valid, asking again: {why}");
            let again = format!("[typed] [Saambha] Your last reply couldn't be shown: {why}. Send it again as only the JSON \
                                 document the system prompt describes, nothing before or after it.");
            answer = self.ask(agent, conversation, &again, options, steps, run).await;
        }
    }

    /// Stops the user's commands running, and any speech.
    pub fn stop_commands(&self) {
        self.runs.stop_commands();
        self.speaker.stop();
    }

    /// Stops what's running in [conversation], a command or a task, and any speech. Messages waiting there run next.
    pub fn stop_in(&self, conversation: &str) {
        self.runs.stop_in(conversation);
        self.speaker.stop();
    }

    /// Starts Saambha over with [args] once nothing runs, in any conversation (so the run that asked can
    /// finish its reply, and none is cut off), and a moment more for the reply to be shown.
    pub async fn restart_when_idle(&self, args: Vec<String>) {
        log::info!("Restarting with {args:?} once idle");
        while self.status.activity().running_count() > 0 || self.tasks.any_going() {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        (self.restart)(args);
    }
}

fn unsteerable(agent: &dyn Assistant) -> Option<&'static str> {
    (!agent.steerable()).then_some(UNSTEERABLE)
}

mod agents;
mod artifacts;
mod commands;
mod conversations;
mod output;
pub mod replies;
pub mod shell;
mod steps;
mod subtasks;
mod tasks;
mod voice;
mod watches;

pub use conversations::Undeletable;
pub use voice::VoiceError;

#[cfg(test)]
pub mod fakes;

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use serde_json::json;

    use super::*;
    use crate::services::fakes::{self, world};

    #[tokio::test]
    async fn the_auto_compact_picked_applies_from_the_next_command() {
        let w = world();
        *w.assistant.context.lock().unwrap() = Some(crate::agent::Context { used: 5000, window: 10000 });

        w.services.run_command("hi", false, Source::Typed).await;
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 0, "under the default 75%");

        w.services.auto_compact.set(&w.shown_picks().pair(), 0.4);
        w.services.run_command("hi again", false, Source::Typed).await;
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 1);
    }

    // MODEL-3
    #[tokio::test]
    async fn a_models_own_threshold_decides_when_its_conversations_are_compacted() {
        let w = world();
        *w.assistant.context.lock().unwrap() = Some(crate::agent::Context { used: 5000, window: 10000 });
        let pair = w.shown_picks().pair();
        w.services.auto_compact.set(&pair, 0.4);
        w.services.harnesses.update_properties(&pair, |properties| properties.auto_compact = Some(0.6));

        w.services.run_command("hi", false, Source::Typed).await;
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 0, "50% is under its own 60%");

        w.services.harnesses.update_properties(&pair, |properties| properties.auto_compact = None);
        w.services.run_command("hi again", false, Source::Typed).await;
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 1, "and past the global 40%");
    }

    // COMP-9, SKILL-5
    #[tokio::test]
    async fn a_reply_can_trigger_only_the_actions_of_the_skills_as_they_are_now() {
        let w = world();
        let skill = w.services.skills_dir.own().join("jobs");
        let button = r#"{"reply": {"type": "button", "label": "Go", "action": "jobs.mark"}}"#;
        assert!(reply::check(button, &w.services.reply_rules()).unwrap_err().contains("\"jobs.mark\" isn't registered"));
        assert!(reply::draft(button, &w.services.reply_rules()).is_some());

        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "---\nactions:\n  mark: [sh, mark.sh]\n---\n").unwrap();
        std::fs::write(skill.join("mark.sh"), "cat > given").unwrap();

        assert!(reply::check(button, &w.services.reply_rules()).is_ok());
        w.services.actions().dispatch("jobs.mark", json!({"inputs": {}})).unwrap().await.unwrap();
        assert_eq!(std::fs::read_to_string(skill.join("given")).unwrap(), r#"{"inputs":{}}"#);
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
    async fn a_rejected_draft_clears_before_the_retry_and_never_reaches_history() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        *w.assistant.deltas.lock().unwrap() = vec![r#"{"say":"par"#.into(), "tial".into()];
        *w.assistant.reply.lock().unwrap() = Some("invalid".into());
        let services = w.services.clone();
        let command = tokio::spawn(async move { services.run_command("hi", false, Source::Typed).await });
        fakes::soon(|| w.services.status.activity().drafts.contains_key("conv-1")).await;
        assert_eq!(w.services.status.activity().drafts["conv-1"].component.text(), "partial");
        assert!(w.services.history.entries()[0].reply.is_empty());
        w.assistant.hold.notify_one();
        fakes::soon(|| w.assistant.asked.lock().unwrap().len() == 2).await;
        assert!(w.services.status.activity().drafts.is_empty());
        *w.assistant.reply.lock().unwrap() = Some(r#"{"say":"final"}"#.into());
        w.assistant.hold.notify_one();
        assert_eq!(command.await.unwrap().summary, "final");
        assert_eq!(w.services.history.entries()[0].reply, "final");
    }

    #[tokio::test]
    async fn stop_stops_the_command_but_not_a_task_running_beside_it() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let services = w.services.clone();
        let task = tokio::spawn(async move { fakes::run_task(&services, "job-search", "find jobs").await });
        let services = w.services.clone();
        let command = tokio::spawn(async move { services.run_command("play music", false, Source::Typed).await });
        while w.assistant.asked.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }

        w.services.stop_commands();
        assert_eq!(command.await.unwrap().summary, "Stopped.");
        w.assistant.hold.notify_waiters();

        assert_eq!(task.await.unwrap().summary, "You said: [typed] [task job-search, run on its own: nobody is watching as it runs] find jobs");
    }

    #[tokio::test]
    async fn stopping_a_conversation_stops_only_what_runs_in_it() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let services = w.services.clone();
        let task = tokio::spawn(async move { fakes::run_task(&services, "job-search", "find jobs").await });
        while w.services.status.activity().running.is_empty() {
            tokio::task::yield_now().await;
        }
        let running = w.services.status.activity().running[0].clone();

        w.services.stop_in("other-conversation");
        w.services.stop_in(&running);

        assert_eq!(task.await.unwrap().summary, "Stopped.");
        assert!(w.services.status.activity().running.is_empty());
    }

    /// Sends [text], typed, in [conversation], once those before it are in: its reply, when it comes.
    async fn send(w: &fakes::World, conversation: &str, text: &str) -> tokio::task::JoinHandle<Reply> {
        let (services, conversation, sent) = (w.services.clone(), conversation.to_string(), text.to_string());
        let reply = tokio::spawn(async move { services.run_in_shown(Some(&conversation), &sent, Source::Typed).await });
        let known = || w.services.status.activity().waiting.iter().any(|waiting| waiting.said == text)
            || w.services.history.entries().iter().any(|entry| entry.said == text);
        fakes::soon(known).await;
        reply
    }

    fn said(w: &fakes::World) -> Vec<(String, String)> {
        w.services.history.entries().into_iter().map(|entry| (entry.said, entry.reply)).collect()
    }

    /// The assistant is at work on its [n]th command.
    async fn at_work(w: &fakes::World, n: usize) {
        fakes::soon(|| w.assistant.asked.lock().unwrap().len() == n).await;
    }

    fn waiting(w: &fakes::World, text: &str) -> u64 {
        w.services.status.activity().waiting.iter().find(|waiting| waiting.said == text).unwrap().id
    }

    // CHAT-38
    #[tokio::test]
    async fn messages_wait_for_those_before_them_and_one_taken_out_leaves_nothing() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let first = send(&w, "c1", "a").await;
        at_work(&w, 1).await;
        let (second, third) = (send(&w, "c1", "b").await, send(&w, "c1", "c").await);
        assert_eq!(said(&w), [("a".into(), String::new())]);

        assert_eq!(w.services.runs.take_out(waiting(&w, "b")).as_deref(), Some("b"));
        assert_eq!(second.await.unwrap().summary, TAKEN_OUT);
        w.services.stop_in("c1"); // the one waiting runs next
        assert_eq!(first.await.unwrap().summary, "Stopped.");
        at_work(&w, 2).await;
        w.assistant.hold.notify_one();
        third.await.unwrap();

        assert_eq!(said(&w), [("a".into(), "Stopped.".into()), ("c".into(), "You said: [typed] c".into())]);
        assert_eq!(*w.assistant.asked.lock().unwrap(), ["[typed] a", "[typed] c"]);
        assert_eq!(w.services.status.activity(), crate::status::Activity { titled: w.services.status.activity().titled, ..Default::default() });
    }

    // CHAT-39
    #[tokio::test]
    async fn one_reply_answers_a_run_and_what_its_steered_with_under_the_last() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let first = send(&w, "c1", "a").await;
        at_work(&w, 1).await;
        let (second, third) = (send(&w, "c1", "b").await, send(&w, "c1", "c").await);

        w.services.runs.steer(waiting(&w, "c")).unwrap();
        w.assistant.hold.notify_one();

        let reply = first.await.unwrap();
        assert_eq!(reply.summary, "You said: [typed] a\n\n[typed] c");
        assert_eq!(third.await.unwrap(), reply);
        at_work(&w, 2).await;
        w.assistant.hold.notify_one();
        second.await.unwrap();
        let entries = w.services.history.entries();
        assert_eq!(said(&w), [("a".into(), String::new()), ("c".into(), reply.summary), ("b".into(), "You said: [typed] b".into())]);
        assert!(entries[0].steps.is_empty() && !entries[1].steps.is_empty());
        assert!(w.services.history.summaries()[0].first_answered);
        assert_eq!(w.services.history.first_reply("c1").unwrap().0, entries[1].reply);
    }

    // CHAT-39
    #[tokio::test]
    async fn a_message_the_run_doesnt_take_runs_next() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        w.assistant.busy_replying.store(true, Ordering::SeqCst);
        let first = send(&w, "c1", "a").await;
        at_work(&w, 1).await;
        let (second, third) = (send(&w, "c1", "b").await, send(&w, "c1", "c").await);

        w.services.runs.steer(waiting(&w, "c")).unwrap();
        for n in 1..=3 {
            at_work(&w, n).await;
            w.assistant.hold.notify_one();
        }

        for reply in [first, second, third] {
            reply.await.unwrap();
        }
        assert_eq!(*w.assistant.asked.lock().unwrap(), ["[typed] a", "[typed] c", "[typed] b"]);
    }

    // CHAT-39
    #[tokio::test]
    async fn a_run_says_when_it_cant_be_steered() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        w.assistant.unsteerable.store(true, Ordering::SeqCst);
        let first = send(&w, "c1", "a").await;
        at_work(&w, 1).await;

        assert_eq!(w.services.status.activity().unsteerable["c1"], UNSTEERABLE);
        let second = send(&w, "c1", "b").await;
        assert_eq!(w.services.runs.steer(waiting(&w, "b")), Err(crate::runs::Unsteered::Refused(UNSTEERABLE)));
        w.services.runs.take_out(waiting(&w, "b"));
        second.await.unwrap();
        w.assistant.hold.notify_one();
        first.await.unwrap();
        assert!(w.services.status.activity().unsteerable.is_empty());
    }

    // CHAT-12, CHAT-38
    #[tokio::test]
    async fn deleting_a_conversation_takes_out_what_waits_in_it() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let first = send(&w, "c1", "a").await;
        at_work(&w, 1).await;
        let second = send(&w, "c1", "b").await;

        assert_eq!(w.services.delete_conversation("c1"), Ok(()));

        first.await.unwrap();
        assert_eq!(second.await.unwrap().summary, TAKEN_OUT);
        assert!(!w.services.history.has("c1"));
    }
}
