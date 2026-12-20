use std::sync::Arc;

use super::steps::StepTracker;
use super::{How, Services, Source};
use crate::agent::reply;
use crate::agent::{Answer, Options};

impl Services {
    /// Hands [text] to the agent [name] as a task, for [parent]: the task's conversation, once its
    /// workspace is made. The agent works on it in the background; what it replies, and what it
    /// changed, come back to [parent].
    pub(super) async fn delegate(self: &Arc<Self>, name: &str, parent: &str, text: &str) -> Result<String, String> {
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
    pub(super) async fn run_subtask(self: Arc<Self>, conversation: String, text: String) {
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
}
