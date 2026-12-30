//! Conversations: opening, branching, titling, compacting and deleting them, and handing one to another harness.

use std::sync::Arc;

use crate::agent::Context;
use crate::agent::preferences::{Pair, Picks};
use crate::history::ChatHistory;
use crate::listings::{First, Overview, Subtasks};
use crate::runs::Turn;
use super::{COMPACTING, How, Services, Source};

/// Of a conversation carried on in another harness, the most of its chat the new one is given.
const HANDOFF_CHARS: usize = 24_000;

/// Why a conversation can't be deleted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Undeletable {
    /// It's a scheduled task's run, or a subtask of one.
    OfTask,
    Unknown,
}

impl Services {
    /// Asks for a title for [conversation] from [request], its first message, in the background, and
    /// keeps it once it comes.
    pub(super) fn title(self: &Arc<Self>, conversation: &str, request: &str) {
        let (me, conversation, request) = (self.clone(), conversation.to_string(), request.to_string());
        tokio::spawn(async move {
            let writer = me.harnesses.title_writer();
            let harness = me.harnesses.get(&writer.harness).expect("the writer's harness is one of them").assistant.clone();
            match me.titler.title(writer, &*harness, &conversation, &request).await {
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
    pub(super) fn carry_on_in_branch(self: Arc<Self>, conversation: String, text: String) -> crate::BoxFuture<'static, ()> {
        Box::pin(async move {
            if let Some(to) = self.branch_off(&conversation).await {
                self.run_in(&to, &text, &How::desktop(Source::Typed)).await;
            }
        })
    }

    /// Copy history alone when there's no session. A failed session copy must stop the follow-up.
    pub async fn branch_off(self: &Arc<Self>, from: &str) -> Option<String> {
        let to = (self.new_conversation_id)();
        let (picks, assistant) = self.harnesses.running(from);
        if assistant.knows(from) && let Err(why) = assistant.branch(from, &to, None).await {
            if matches!(picks.harness.as_str(), "claude" | "codex") {
                log::warn!("Can't branch the conversation {from}: {why}");
                self.status.branch_failed();
                return None;
            }
            log::info!("The harness can't copy the conversation ({why}): it's handed the chat instead");
        }
        self.open_branch(from, &to, None, &picks).await;
        Some(to)
    }

    /// Opens a new conversation with the exchanges of [from] before the exchange [before], which its harness knows
    /// from a cut copy of its session, or else is handed with the next message. With none before it, that's
    /// *New conversation* (None), to run with what [from] does.
    pub async fn branch_before(self: &Arc<Self>, from: &str, before: i64) -> Option<String> {
        let picks = self.harnesses.picks_for(from);
        let conversation = from.to_string();
        let Some(point) = self.in_history(move |history| history.point_before(&conversation, before)).await else {
            self.new_conversation();
            self.harnesses.pick(None, picks);
            return None;
        };
        let to = (self.new_conversation_id)();
        if let Some(point) = point.filter(|point| point.harness == picks.harness)
            && let Err(why) = self.harnesses.assistant(&picks).branch(from, &to, Some(&point.at)).await {
            log::info!("The harness can't cut the conversation {from} there ({why}): it's handed the chat instead");
        }
        self.open_branch(from, &to, Some(before), &picks).await;
        Some(to)
    }

    /// Opens [to], whose session is there if it has one, with the history of [from], up to [before] if it's given.
    async fn open_branch(self: &Arc<Self>, from: &str, to: &str, before: Option<i64>, picks: &Picks) {
        let (original, copy) = (from.to_string(), to.to_string());
        self.in_history(move |history| history.branch(&original, &copy, before)).await;
        self.harnesses.ran_with(to, picks);
        self.open.open(to);
        log::info!("Branched the conversation {from} as {to}");
    }

    /// Compacts [conversation], to free the model's context, once what runs there is done.
    pub async fn compact(&self, conversation: &str) -> Result<(), String> {
        let mut run = self.runs.start_with(conversation, false, false, Arc::default(), None);
        if run.turn().await != Turn::Go {
            return Err("the conversation was deleted".into());
        }
        run.set_unsteerable(Some(COMPACTING));
        self.status.set_task(conversation, "Compacting");
        let (_, assistant) = self.harnesses.running(conversation);
        let compacted = assistant.compact(conversation).await;
        drop(run);
        self.status.done(conversation);
        match &compacted {
            Ok(()) => log::info!("Compacted the conversation"),
            Err(why) => log::warn!("Can't compact the conversation: {why}"),
        }
        compacted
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
    /// stopping any active run in it and closing it if open. Scheduled tasks' runs, and the subtasks
    /// they started, are refused.
    pub fn delete_conversation(&self, conversation: &str) -> Result<(), Undeletable> {
        let runs: Vec<String> = self.tasks.list().into_iter().flat_map(|task| task.runs).collect();
        if runs.iter().any(|run| run == conversation) || crate::subtasks::started_from(&runs, &self.subtasks.parents()).iter().any(|c| c == conversation) {
            return Err(Undeletable::OfTask);
        }
        if !self.knows(conversation) {
            return Err(Undeletable::Unknown);
        }
        self.speaker.stop();
        self.artifact_chats.forget(conversation, &self.new_conversation_id);
        self.erase(conversation);
        Ok(())
    }

    /// Erases [conversation], whatever it's of, stopping what runs in it and closing it if it's open.
    pub(super) fn erase(&self, conversation: &str) {
        self.runs.clear(conversation);
        self.runs.stop_all_in(conversation);
        self.history.delete(conversation);
        self.team.forget(conversation);
        if self.open.shown().as_deref() == Some(conversation) {
            self.new_conversation();
        }
    }

    /// Whether there's a conversation [conversation]: in the history, or an agent's task or an artifact's
    /// that nothing was said in yet.
    pub fn knows(&self, conversation: &str) -> bool {
        self.history.has(conversation) || self.team.task(conversation).is_some() || self.artifact_chats.owner(conversation).is_some()
    }

    /// Every conversation and scheduled task, as they are now.
    pub fn overview(&self) -> Overview<'_> {
        let history = &self.history;
        Overview {
            conversations: history.summaries(),
            first: First { said: Box::new(|session| history.first_said(session)), reply: Box::new(|session| history.first_reply(session)) },
            tasks: self.tasks.list(),
            subtasks: Subtasks {
                parents: self.subtasks.parents(),
                agents: self.team.tasks().into_iter().map(|(conversation, task)| (conversation, task.agent)).collect(),
            },
            chats: self.artifact_chats.all(),
        }
    }

    /// How much of its model's context [conversation] fills, where its harness knows.
    pub fn context(&self, conversation: &str) -> Option<Context> {
        self.harnesses.assistant(&self.harnesses.picks_for(conversation)).context(conversation)
    }

    /// What [conversation] runs with: an agent's, what its AGENT.md says.
    pub fn picks_of(&self, conversation: &str) -> Picks {
        match self.team.worker(conversation).and_then(|worker| worker.runs) {
            Some((harness, model)) => self.harnesses.configured(Pair { harness, model }),
            None => self.harnesses.picks_for(conversation),
        }
    }
}

/// The chat so far of [conversation] in [history], for a harness that carries it on from another.
pub(super) fn handoff(history: &ChatHistory, conversation: &str) -> String {
    let mut exchanges = Vec::new();
    let mut length = 0;
    history.backwards(conversation, |entry| {
        let reply = [entry.reply.as_str(), entry.details.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n");
        let said = if entry.automatic { String::new() } else { format!("User: {}\n", entry.said) };
        // A message whose run was given another has no reply of its own.
        let reply = if reply.is_empty() { reply } else { format!("You: {reply}\n") };
        let exchange = format!("{said}{reply}\n");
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use serde_json::json;

    use super::*;
    use crate::agent::harnesses::Role;
    use crate::agent::preferences::Preferences;
    use crate::agent::reply;
    use crate::services::Source;
    use crate::services::fakes::{self, picks, soon, title_with, titles, world};

    /// Keeps an exchange in [conversation]: [said] (by Saambha itself if [automatic]) and the reply [reply].
    fn exchange(w: &fakes::World, conversation: &str, said: &str, reply: &str, automatic: bool) {
        w.now.fetch_add(1, Ordering::SeqCst);
        let time = w.services.history.asked(said, automatic, conversation);
        w.services.history.answered(conversation, time, &reply::plain(reply), crate::history::Took::default());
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

    /// [conversation]'s messages and replies.
    fn chat(w: &fakes::World, conversation: &str) -> Vec<(String, String)> {
        w.services.history.page(conversation, None, 100).entries.into_iter().map(|e| (e.said, e.reply)).collect()
    }

    /// Runs "one", "two" and "three" in conv-1 with claude: their exchanges.
    async fn three_said(w: &fakes::World) -> Vec<i64> {
        w.services.harnesses.switch_harness("claude", None);
        for text in ["one", "two", "three"] {
            w.services.run_command(text, false, Source::Typed).await;
        }
        w.services.history.entries().iter().map(|e| e.id).collect()
    }

    // CHAT-41, CHAT-42
    #[tokio::test]
    async fn a_branch_from_a_message_is_cut_from_the_session_there_and_so_is_a_branch_of_it() {
        let w = world();
        let said = three_said(&w).await;
        let before = (chat(&w, "conv-1"), w.shown_picks());

        w.services.branch_before("conv-1", said[1] + 1).await; // from the second reply
        assert_eq!((w.services.open.shown().as_deref(), w.shown_picks()), (Some("conv-2"), before.1.clone()));
        assert_eq!(chat(&w, "conv-2"), before.0[..2]);
        let copied = w.services.history.page("conv-2", None, 10).entries[1].id;
        w.services.branch_before("conv-2", copied).await; // from its second message
        assert_eq!(chat(&w, "conv-3"), before.0[..1]);
        w.services.run_command("over here", false, Source::Typed).await;

        assert_eq!(*w.claude.branched.lock().unwrap(), [("conv-1".into(), "conv-2".into(), Some("point-2".into())),
                                                       ("conv-2".into(), "conv-3".into(), Some("point-1".into()))]);
        assert_eq!(w.claude.asked.lock().unwrap().last().unwrap(), "[typed] over here");
        assert_eq!(chat(&w, "conv-1"), before.0);
    }

    // CHAT-42
    #[tokio::test]
    async fn a_branch_whose_session_cant_be_cut_there_is_handed_the_chat_up_to_there() {
        for why in ["the session can't be cut", "the point isn't known"] {
            let w = world();
            let said = three_said(&w).await;
            let (from, last) = if why == "the session can't be cut" {
                w.claude.fail_branch.store(true, Ordering::SeqCst);
                ("conv-1", said[1])
            } else {
                for text in ["one", "two", "three"] {
                    exchange(&w, "old", text, "ok", false);
                }
                w.services.harnesses.ran_with("old", &picks("claude", "haiku", "low"));
                ("old", w.services.history.entries()[4].id)
            };

            w.services.branch_before(from, last + 1).await;
            let to = w.services.open.shown().unwrap();
            assert_eq!(chat(&w, &to).len(), 2, "{why}");
            w.services.run_command("over here", false, Source::Typed).await;

            let asked = w.claude.asked.lock().unwrap().last().unwrap().clone();
            assert!(asked.starts_with("[Saambha] This conversation") && asked.ends_with("[typed] over here"), "{why}: {asked}");
            assert!(asked.contains("User: one\n") && asked.contains("User: two\n") && !asked.contains("three"), "{why}: {asked}");
            assert_eq!(w.services.status.activity().branch_failures, 0);
        }
    }

    // CHAT-42
    #[tokio::test]
    async fn a_reply_of_a_harness_switched_from_isnt_cut_in_the_one_switched_to() {
        let w = world();
        let said = three_said(&w).await;
        w.services.harnesses.switch_harness("builtin", Some("conv-1"));

        w.services.branch_before("conv-1", said[0] + 1).await;

        assert!(w.claude.branched.lock().unwrap().is_empty() && w.assistant.branched.lock().unwrap().is_empty());
        assert_eq!(w.shown_picks().harness, "builtin");
    }

    // CHAT-41
    #[tokio::test]
    async fn a_branch_from_the_first_message_is_a_new_conversation_with_the_same_picks() {
        let w = world();
        let said = three_said(&w).await;
        assert_eq!(w.services.harnesses.defaults().harness, "builtin");

        w.services.branch_before("conv-1", said[0]).await;

        assert_eq!((w.services.open.shown(), w.shown_picks()), (None, picks("claude", "haiku", "low")));
        assert_eq!(w.services.history.summaries().len(), 1);
        w.services.run_in_shown(None, "again", Source::Typed).await;
        assert_eq!(w.claude.asked.lock().unwrap().last().unwrap(), "[typed] again");
    }

    // CHAT-42
    #[tokio::test]
    async fn a_reply_stopped_or_failed_has_no_point_in_the_session() {
        let w = world();
        w.services.run_command("one", false, Source::Typed).await;
        *w.assistant.error.lock().unwrap() = Some("down".into());
        w.services.run_command("two", false, Source::Typed).await;

        let points = [1, 2].map(|n| w.services.history.point_before("conv-1", w.services.history.entries()[n - 1].id + 1).unwrap().map(|p| p.at));
        assert_eq!(points, [Some("point-1".into()), None]);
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
        assert_eq!(asked[0].0, "gemma4:e4b");
        assert_eq!(asked[0].1[1]["content"], "play  some music");
        assert!(status.has_changed().unwrap());
        assert!(w.claude.asked.lock().unwrap().iter().all(|asked| !asked.contains("title")));
    }

    // CHAT-12, CHAT-13
    #[tokio::test]
    async fn the_model_picked_to_write_titles_is_asked_on_its_own() {
        let w = world();
        *w.claude.reply.lock().unwrap() = Some("Music playback".into());
        w.services.harnesses.assign(Role::Titles, &picks("claude", "haiku", "").pair());

        w.services.run_command("play music", false, Source::Typed).await;

        assert_eq!(titles(&w, 1).await, [("conv-1".to_string(), "Music playback".to_string())]);
        assert_eq!(*w.claude.asked.lock().unwrap(), ["play music"]);
        assert!(w.titles.asked.lock().unwrap().is_empty());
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
    async fn the_models_to_switch_to_are_those_made_for_saambha() {
        assert_eq!(world().services.harnesses.models(None).await, ["gemma4:e4b", "gemma4:12b"]);
    }

    #[tokio::test]
    async fn switching_the_model_unloads_the_old_one_and_saves_only_the_open_conversation() {
        let w = world();
        w.services.resume("conv-1");

        w.services.harnesses.switch_model("gemma4:12b", Some("conv-1")).await;
        w.services.harnesses.switch_model("gemma4:12b", Some("conv-1")).await;

        assert_eq!(w.shown_picks().model, "gemma4:12b");
        assert_eq!(*w.ollama.unloaded.lock().unwrap(), ["gemma4:e4b"]);
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.model("builtin"), None);
        assert_eq!(kept.conversation("conv-1"), Some(picks("builtin", "gemma4:12b", "off")));
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_harness_on_an_existing_conversation_runs_typed_messages_there_and_leaves_defaults_be() {
        let w = world();
        w.services.run_in_shown(None, "first", Source::Typed).await;
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 1);

        w.switch_harness("claude");
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.harness(), None);
        assert_eq!(kept.conversation("conv-1"), Some(picks("claude", "haiku", "low")));

        w.services.run_in_shown(Some("conv-1"), "second", Source::Typed).await;
        assert_eq!(w.claude.asked.lock().unwrap().len(), 1);
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 1);

        w.services.new_conversation();
        assert_eq!(w.shown_picks(), picks("builtin", "gemma4:e4b", "off"));
        w.services.resume("conv-1");
        assert_eq!(w.shown_picks(), picks("claude", "haiku", "low"));
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_harness_on_new_conversation_applies_to_it_without_changing_defaults() {
        let w = world();
        w.services.new_conversation();
        w.switch_harness("claude");

        w.services.run_in_shown(None, "hello", Source::Typed).await;

        assert_eq!(w.claude.asked.lock().unwrap().len(), 1);
        assert!(w.assistant.asked.lock().unwrap().is_empty());
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.harness(), None);
        assert_eq!(kept.conversation("conv-1"), Some(picks("claude", "haiku", "low")));

        w.services.new_conversation();
        assert_eq!(w.shown_picks(), picks("builtin", "gemma4:e4b", "off"));
    }
}
