//! Subtasks: Saambha's own, and the tasks handed to the agents, each in a conversation of its own.

use std::sync::Arc;

use crate::agent::harnesses::Overrides;
use crate::agent::reply;
use crate::agent::{Answer, Options};
use crate::runs::{Message, Run, Turn};
use super::steps::StepTracker;
use super::{How, Services, Source, TAKEN_OUT, unsteerable};

impl Services {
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
        let run = self.runs.start(&conversation, false);
        tokio::spawn(self.clone().work_on(conversation.clone(), text.to_string(), run, Some(exchange)));
        Ok(conversation)
    }

    /// Carries the subtask in [conversation] on with [text] (an answer, or more to do), in the background.
    pub fn continue_subtask(self: &Arc<Self>, conversation: &str, text: &str) -> Result<(), String> {
        let (conversation, text) = (conversation.to_string(), text.to_string());
        if self.team.task(&conversation).is_some() {
            let message = Message { said: text.clone(), asked: text.clone(), speak: false };
            let run = self.runs.start_with(&conversation, false, true, Arc::default(), Some(message));
            tokio::spawn(self.clone().work_on(conversation, text, run, None));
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
        if self.erased(&conversation).await {
            return;
        }
        let said = [reply.summary, json_blocks::saved::as_text(&reply.details)].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
        let message = format!("[The subtask replied in its conversation {conversation}]\n\n{said}");
        self.run_in(&parent, &message, false, Source::Saambha, &How::desktop()).await;
    }

    /// Whether the subtask in [conversation] was deleted as it ran: then its parent, deleted with it or before
    /// it, is told nothing, which would start it again.
    async fn erased(self: &Arc<Self>, conversation: &str) -> bool {
        !self.started(conversation).await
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

    /// The agent works on [text], kept as [exchange] if it already is, in its task's [conversation] in the
    /// turn of [run], then hands back what it changed, and its parent is told both.
    async fn work_on(self: Arc<Self>, conversation: String, text: String, mut run: Run, exchange: Option<i64>) {
        let Some(task) = self.team.task(&conversation) else { return };
        let told = match run.turn().await {
            Turn::Go => {
                let (said, changes) = self.worked(&task.agent, &conversation, &text, run, exchange).await;
                format!("{said}\n\n{changes}")
            }
            Turn::Answered(reply) => reply.summary, // what it changed is told with the run that answered
            Turn::TakenOut => TAKEN_OUT.into(),
        };
        if self.erased(&conversation).await {
            return;
        }
        let message = format!("[The agent {} replied in its task's conversation {conversation}]\n\n{told}", task.agent);
        self.run_in(&task.parent, &message, false, Source::Saambha, &How::desktop()).await;
    }

    /// [run], the agent [name]'s of [text] in its task's [conversation]: its reply, and what became of its changes.
    async fn worked(self: &Arc<Self>, name: &str, conversation: &str, text: &str, run: Run, exchange: Option<i64>) -> (String, String) {
        log::info!("AGENT {name} in {conversation}: {text:?}");
        let exchange = match exchange {
            Some(exchange) => exchange,
            None => self.agent_asked(conversation, text).await,
        };
        run.kept();
        self.status.set_task(conversation, "Working");
        let steps = StepTracker::new(self.status.clone(), conversation);
        let (said, exchange) = match self.team.assistant(conversation) {
            Ok(agent) => {
                run.set_unsteerable(unsteerable(&*agent));
                self.steered(conversation, &run, Some(exchange), async {
                    match self.ask(&*agent, conversation, text, &Options::default(), &steps, &run).await {
                        Answer::Agent(text) | Answer::Saambha(text) => text,
                        Answer::Error(why) => reply::error(&why).summary,
                    }
                }).await
            }
            Err(why) => (format!("blocked: it couldn't start: {why}"), Some(exchange)),
        };
        let took = steps.taken(&self.team.worker(conversation).and_then(|worker| worker.runs).map(|(harness, _)| harness).unwrap_or_default());
        let reply = reply::plain(&said);
        self.answer_in(conversation, exchange, reply.clone(), took).await;
        if run.answer(&reply) {
            self.speaker.speak(&reply.summary);
        }
        self.status.set_steps(conversation, Vec::new());
        self.status.set_task(conversation, "Handing back");
        let summary: String = text.lines().next().unwrap_or_default().chars().take(72).collect();
        let (me, from, message) = (self.clone(), conversation.to_string(), format!("{name}: {summary}"));
        let changes = match tokio::task::spawn_blocking(move || me.team.hand_back(&from, &message)).await {
            Ok(Ok(Some(handed))) => format!("Its changes are on the branch {} ({}).", handed.branch, handed.files.join(", ")),
            Ok(Ok(None)) => "It changed nothing.".to_string(),
            Ok(Err(why)) => format!("Its changes couldn't be handed back: {why}"),
            Err(why) => format!("Its changes couldn't be handed back: {why}"),
        };
        drop(run);
        self.status.done(conversation);
        (said, changes)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::agent::preferences::Preferences;
    use crate::status::{State, Step};
    use crate::services::fakes::{picks, soon, title_with, titles, world};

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

    // CHAT-39
    #[tokio::test]
    async fn an_agents_task_can_be_steered() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        w.agent.holding.store(true, std::sync::atomic::Ordering::SeqCst);
        let task = w.services.delegate("saambha-code", "parent", "Turn strangers away").await.unwrap();
        soon(|| !w.agent.asked.lock().unwrap().is_empty()).await;
        let (services, conversation) = (w.services.clone(), task.clone());
        let typed = tokio::spawn(async move { services.run_in_shown(Some(&conversation), "but not friends", Source::Typed).await });
        soon(|| !w.services.status.activity().waiting.is_empty()).await;

        w.services.runs.steer(w.services.status.activity().waiting[0].id);
        w.agent.hold.notify_one();

        let reply = typed.await.unwrap().summary;
        assert!(reply.contains("Turn strangers away\\n\\n[typed] but not friends"), "{reply}");
        let entries = w.services.history.entries();
        let of_task: Vec<_> = entries.iter().filter(|e| e.session == task).map(|e| (e.said.as_str(), e.reply.as_str())).collect();
        assert_eq!(of_task, [("Turn strangers away", ""), ("but not friends", reply.as_str())]);
        assert_eq!(w.agent.asked.lock().unwrap().len(), 1);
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
                if look.0 == State::Ready && shown.is_empty() {
                    continue; // it hasn't started
                }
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
    async fn an_agents_steps_show_as_it_works_and_stay_with_its_reply() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));

        let task = w.services.delegate("saambha-code", "parent", "Turn strangers away").await.unwrap();

        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;
        assert_eq!(*w.agent.tasks.lock().unwrap(), [Some("Working".into()), Some("Running skill spotify".into())]);
        let running = Step { note: false, what: "skill spotify".into(), done: false };
        assert_eq!(*w.agent.steps.lock().unwrap(), [vec![running.clone()], vec![Step { done: true, ..running }, Step { note: true, what: "You said: Turn strangers away".into(), done: true }]]);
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
        w.services.harnesses.ran_with("parent", &picks("builtin", "gemma4:e4b", "low"));
        w.services.resume("parent");
        let chats = w.shown_picks();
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
        assert_eq!(kept.conversation("parent"), Some(picks("builtin", "gemma4:e4b", "low")));
        assert_eq!(w.shown_picks(), chats);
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
}
