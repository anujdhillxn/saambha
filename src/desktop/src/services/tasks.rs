//! Scheduled tasks' runs, each in a conversation of its own.

use std::sync::Arc;

use crate::agent::Options;
use crate::agent::reply::Reply;
use super::steps::StepTracker;
use super::{Services, unsteerable};

impl Services {
    /// Runs [text] as the task [name], in a new conversation of its own, with the picks for
    /// tasks, leaving the chat's active picks be: the reply, kept in the history.
    /// [stop] stops it.
    pub async fn run_task(self: &Arc<Self>, name: &str, text: &str, stop: Arc<tokio::sync::Notify>) -> Result<Reply, String> {
        crate::tasks::Tasks::check(name)?;
        let conversation = (self.new_conversation_id)();
        let picks = self.harnesses.task_picks();
        let agent = self.tasks.agent(name, &picks)?;
        log::info!("TASK {name} in {conversation} with {picks:?}: {text:?}");
        let steps = StepTracker::new(self.status.clone(), &conversation);
        let asked = format!("[typed] [task {name}, run on its own: nobody is watching as it runs] {text}");
        let exchange = self.ask_in(&conversation, text, true).await;
        self.tasks.record(name, &conversation);
        let run = self.runs.start_with(&conversation, false, true, stop, None);
        run.set_unsteerable(unsteerable(&*agent));
        self.status.set_task(&conversation, &format!("Running task {name}"));
        let (reply, exchange) = self.steered(&conversation, &run, Some(exchange), async {
            let answer = self.ask(&*agent, &conversation, &asked, &Options::default(), &steps, &run).await;
            self.checked(&*agent, &conversation, answer, &Options::default(), &steps, &run).await
        }).await;
        let (steps, usage) = steps.taken();
        let saved = self.answer_in(&conversation, exchange, reply.clone(), steps, usage).await;
        self.harnesses.ran_with(&conversation, &picks);
        if run.answer(&reply) {
            self.speaker.speak(&reply.summary);
        }
        drop(run);
        self.status.finish(&conversation, saved);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::agent::harnesses::Role;
    use crate::agent::preferences::Preferences;
    use crate::services::fakes::{picks, world, world_in};

    #[tokio::test]
    async fn a_scheduled_task_shows_as_work_while_it_runs() {
        let w = world();

        w.services.run_task("job-search", "find jobs", Arc::default()).await.unwrap();

        assert_eq!(w.assistant.tasks.lock().unwrap()[0].as_deref(), Some("Running task job-search"));
        assert!(w.services.status.activity().working.is_empty());
    }

    // TASK-1, TASK-2
    #[tokio::test]
    async fn each_task_run_starts_a_new_conversation_with_default_picks_and_leaves_the_chats_picks_be() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("preferences.json"), r#"{"harness":"claude","effort":"low","models":{"claude":"haiku"}}"#).unwrap();
        let w = world_in(dir);
        w.services.harnesses.ran_with("chat", &picks("builtin", "gemma4:e4b", "off"));
        w.services.resume("chat"); // the chat shows a conversation that runs elsewhere
        let chats = w.shown_picks();

        w.services.run_task("job-search", "find jobs", Arc::default()).await.unwrap();
        w.services.run_task("job-search", "find more", Arc::default()).await.unwrap();

        let runs = w.services.tasks.runs("job-search");
        assert_eq!(runs.len(), 2);
        assert_ne!(runs[0], runs[1]);
        assert_eq!(w.claude.asked.lock().unwrap().len(), 2);
        assert_eq!(w.shown_picks(), chats);
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        for run in &runs {
            assert_eq!(kept.conversation(run), Some(picks("claude", "haiku", "low")));
        }
        assert!(!w.services.delete_conversation(&runs[0]));
    }

    // TASK-2
    #[tokio::test]
    async fn a_task_runs_with_the_model_picked_for_tasks_at_its_own_effort() {
        let w = world();
        let own = picks("claude", "haiku", "low");
        w.services.harnesses.assign(Role::Tasks, &own.pair());

        w.services.run_task("job-search", "find jobs", Arc::default()).await.unwrap();

        assert_eq!(w.claude.asked.lock().unwrap().len(), 1);
        assert_eq!(w.services.harnesses.picks_for(&w.services.tasks.runs("job-search")[0]), own);
        assert_eq!(w.shown_picks().harness, "builtin");
    }

    // TASK-1, TASK-2
    #[tokio::test]
    async fn switching_the_chats_harness_does_not_affect_scheduled_task_runs() {
        let w = world();
        w.services.run_task("job-search", "find jobs", Arc::default()).await.unwrap();
        w.switch_harness("claude");

        w.services.run_task("job-search", "find more", Arc::default()).await.unwrap();

        assert_eq!(w.services.tasks.runs("job-search").len(), 2);
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 2);
        assert!(w.claude.asked.lock().unwrap().is_empty());
        assert_eq!(w.shown_picks().harness, "claude");
    }
}
