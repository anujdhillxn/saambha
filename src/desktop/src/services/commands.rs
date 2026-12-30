//! The API's commands (specs/command.md): whether each can run, where it runs, and running it.

use std::sync::Arc;

use crate::artifact_chats::Viewed;
use crate::runs::Outcome;
use crate::tasks::Tasks;
use super::{Command, How, Services, Source};

impl Services {
    /// [command] as it would run, with the options it runs with, or why it can't run.
    pub async fn prepare(self: &Arc<Self>, mut command: Command) -> Result<Command, String> {
        command.options.raw = command.raw;
        command.options.ephemeral = !command.history;
        if let Some(task) = &command.task {
            Tasks::check(task)?;
        }
        if let Some(agent) = &command.agent {
            self.team.agent(agent)?;
        }
        if let Some(Viewed { slug, version }) = command.beside.clone() {
            let me = self.clone();
            let kept = move || version.map_or_else(|| me.artifacts.get(&slug).is_some(), |version| me.artifacts.revision(&slug, version).is_some());
            if !tokio::task::spawn_blocking(kept).await.map_err(|e| e.to_string())? {
                return Err("there's no such artifact, or version of it".into());
            }
        }
        if command.task.is_some() || command.agent.is_some() {
            return Ok(command);
        }
        if let Some(conversation) = &command.conversation {
            if !self.has_conversation(conversation).await {
                return Err(format!("there's no conversation {conversation:?}"));
            }
            if command.parent.is_some() && self.subtasks.parent(conversation) != command.parent {
                return Err(format!("the conversation {conversation} isn't a subtask of that parent"));
            }
        }
        let own = command.conversation.clone().or_else(|| if command.history && command.parent.is_none() { self.open.get() } else { None });
        if let Some(task) = own.as_deref().and_then(|own| self.team.task(own)) {
            if command.raw || command.overridden {
                return Err(format!("{} runs as its AGENT.md says: its conversation takes no raw or per-run options", task.agent));
            }
            return Ok(command);
        }
        let from = own.or_else(|| command.parent.clone());
        if command.overrides.any() {
            command.options.picks = Some(self.harnesses.overridden(from.as_deref(), &command.overrides).await?);
        }
        let picks = command.options.picks.clone().unwrap_or_else(|| match from {
            Some(conversation) => self.harnesses.picks_for(&conversation),
            None if command.history => self.harnesses.picks(None),
            None => self.harnesses.defaults(),
        });
        self.harnesses.assistant(&picks).check(&command.options)?;
        Ok(command)
    }

    /// Whether [conversation] is one a command can carry on: one in the history, or handed out before its
    /// first command got there.
    async fn has_conversation(self: &Arc<Self>, conversation: &str) -> bool {
        let (me, id) = (self.clone(), conversation.to_string());
        self.subtasks.parent(conversation).is_some() || self.open.shown().as_deref() == Some(conversation)
            || tokio::task::spawn_blocking(move || me.knows(&id)).await.expect("the history doesn't panic")
    }

    /// The conversation [command] (as [prepare] made it) runs in: the one it carries on, the open one, or a
    /// new one, with a workspace if it's a named agent's.
    pub async fn place(self: &Arc<Self>, command: &Command) -> Result<String, String> {
        if let Some(conversation) = &command.conversation {
            return Ok(conversation.clone());
        }
        if command.history && command.agent.is_none() && command.parent.is_none() && command.task.is_none() {
            let conversation = self.open.get().unwrap_or_else(|| self.start_conversation());
            self.open.open(&conversation);
            return Ok(conversation);
        }
        let conversation = (self.new_conversation_id)();
        if let Some(agent) = command.agent.clone() {
            let (me, made) = (self.clone(), conversation.clone());
            tokio::task::spawn_blocking(move || me.team.start(&agent, &made)).await.map_err(|e| e.to_string())??;
        } else if let Some(parent) = &command.parent {
            self.harnesses.ran_with(&conversation, &command.options.picks.clone().unwrap_or_else(|| self.harnesses.picks_for(parent)));
        }
        if let Some(parent) = &command.parent {
            self.subtasks.start(&conversation, parent);
        }
        Ok(conversation)
    }

    /// Runs [command] in [conversation] (as [place] made it) until it's done or [stop] stops it.
    pub async fn command(self: &Arc<Self>, command: Command, conversation: &str, stop: Arc<tokio::sync::Notify>) -> Outcome {
        let mut how = How { source: command.source, speak: command.speak, ui: command.ui, options: command.options, stop, beside: command.beside };
        if let Some(task) = &command.task {
            // On its own, it neither speaks nor cuts speech off.
            let going = self.tasks.start(task);
            let outcome = self.run_task(task, conversation, &command.text, &How { source: Source::Task, speak: false, ..how }).await;
            drop(going);
            self.status.changed();
            return outcome;
        }
        if command.interrupt_speech {
            self.speaker.stop();
        }
        if command.parent.is_some() {
            how.source = Source::Subtask;
        }
        self.run_in(conversation, &command.text, &how).await
    }
}
