//! Telling a subtask's parent, the conversation it was started from, what it replied.

use std::sync::Arc;

use crate::runs::Outcome;
use super::{How, Services, Source};

impl Services {
    /// Tells [parent] what its subtask in [conversation] came to, in a run shown if [ui].
    pub async fn tell_parent(self: &Arc<Self>, parent: &str, conversation: &str, outcome: &Outcome, ui: bool) {
        // Deleted as it ran: so was its parent, with it or before it, which being told would start again.
        if !self.started(conversation).await {
            return;
        }
        let said = [outcome.reply.summary.clone(), json_blocks::saved::as_text(&outcome.reply.details)]
            .into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
        let message = match self.team.task(conversation) {
            Some(task) => {
                let changes = match &outcome.handed {
                    Ok(Some(handed)) => format!("Its changes are on the branch {} ({}).", handed.branch, handed.files.join(", ")),
                    Ok(None) => "It changed nothing.".to_string(),
                    Err(why) => format!("Its changes couldn't be handed back: {why}"),
                };
                format!("[The agent {} replied in its task's conversation {conversation}]\n\n{said}\n\n{changes}", task.agent)
            }
            None => format!("[The subtask replied in its conversation {conversation}]\n\n{said}"),
        };
        self.run_in(parent, &message, &How { ui, ..How::desktop(Source::Saambha) }).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use serde_json::json;

    use crate::agent::preferences::Preferences;
    use crate::services::Undeletable;
    use crate::services::fakes::{picks, run_task, soon, start, subtask, world};

    #[tokio::test]
    async fn an_agent_works_on_its_task_then_its_parent_is_told() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        *w.agent.reply.lock().unwrap() = Some("done: nothing needed changing".into());

        let task = subtask(&w, "parent", "Turn strangers away", Some("saambha-code")).await;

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
        run_task(&w.services, "job-search", "find jobs").await;
        let run = w.services.tasks.runs("job-search").remove(0);

        let task = subtask(&w, &run, "Apply", Some("saambha-code")).await;
        let own = subtask(&w, "chat", "Apply", Some("saambha-code")).await;

        let kept = |session: &str| w.services.history.has(session);
        soon(|| kept(&task) && kept(&own)).await;
        assert_eq!(w.services.delete_conversation(&task), Err(Undeletable::OfTask));
        assert!(kept(&task));
        assert_eq!(w.services.delete_conversation(&own), Ok(()));
    }

    // TASK-4, TASK-5
    #[tokio::test]
    async fn an_agents_task_started_by_a_finished_task_run_runs_until_it_answers() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        run_task(&w.services, "job-search", "find jobs").await;
        let run = w.services.tasks.runs("job-search").remove(0);
        w.agent.holding.store(true, std::sync::atomic::Ordering::SeqCst);

        let task = subtask(&w, &run, "Apply", Some("saambha-code")).await;

        soon(|| !w.agent.asked.lock().unwrap().is_empty()).await;
        assert_eq!(w.services.status.activity().running, [task]);
    }

    // SUBTASK-1, SUBTASK-2, SUBTASK-5
    #[tokio::test]
    async fn a_plain_subtask_runs_as_saambha_with_its_own_picks_then_its_parent_is_told() {
        let w = world();
        w.services.harnesses.ran_with("parent", &picks("builtin", "gemma4:e4b", "low"));
        w.services.resume("parent");
        let chats = w.shown_picks();
        *w.claude.reply.lock().unwrap() = Some(json!({"say": "Found it."}).to_string());

        let started = start(&w, json!({"parent": "parent", "text": "Look it up", "harness": "claude", "speak": "none"})).await;
        let subtask = started["conversation"].as_str().unwrap().to_string();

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

    // TASK-4
    #[tokio::test]
    async fn a_plain_subtask_started_by_a_task_run_cannot_be_deleted() {
        let w = world();
        run_task(&w.services, "job-search", "find jobs").await;
        let run = w.services.tasks.runs("job-search").remove(0);

        let subtask = subtask(&w, &run, "Apply", None).await;

        let kept = |session: &str| w.services.history.has(session);
        soon(|| kept(&subtask)).await;
        assert_eq!(w.services.delete_conversation(&subtask), Err(Undeletable::OfTask));
    }

    // SUBTASK-4
    #[tokio::test]
    async fn a_subtask_is_carried_on_in_its_own_conversation_and_its_parent_told_again() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        for agent in [None, Some("saambha-code")] {
            let told = || w.assistant.ran_in.lock().unwrap().iter().filter(|ran| *ran == "parent").count();
            let before = told();
            let conversation = subtask(&w, "parent", "Look it up", agent).await;
            soon(|| told() == before + 1).await;

            let carried_on = start(&w, json!({"parent": "parent", "conversation": conversation, "text": "And the next"})).await;

            assert_eq!(carried_on["conversation"], json!(conversation));
            soon(|| told() == before + 2).await;
            assert_eq!(w.services.history.page(&conversation, None, 9).entries.len(), 2);
        }
    }

    // CMD-3, SUBTASK-5
    #[tokio::test]
    async fn a_subtask_cancelled_has_nothing_to_tell_its_parent() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        let started = start(&w, json!({"parent": "parent", "text": "Look it up"})).await;
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;

        assert!(w.services.commands.cancel(started["id"].as_str().unwrap()));

        soon(|| w.services.history.entries().first().is_some_and(|e| e.reply == "Stopped.")).await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 1);
    }
}
