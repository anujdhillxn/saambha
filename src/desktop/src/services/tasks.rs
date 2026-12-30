//! Scheduled tasks' runs, each in a conversation of its own.

use std::sync::Arc;

use crate::agent::Options;
use crate::agent::reply;
use crate::runs::Outcome;
use super::steps::StepTracker;
use super::{How, Services, unsteerable};

impl Services {
    /// Runs [text] as the task [name] in [conversation], new and its own, kept in the history: by the named
    /// agent it's of, or else by Saambha with the picks for tasks, leaving the chat's active picks be.
    pub(super) async fn run_task(self: &Arc<Self>, name: &str, conversation: &str, text: &str, how: &How) -> Outcome {
        self.tasks.record(name, conversation);
        if self.team.task(conversation).is_some() {
            return self.run_in(conversation, text, how).await;
        }
        let picks = self.harnesses.task_picks();
        let agent = match self.tasks.agent(name, &picks) {
            Ok(agent) => agent,
            Err(why) => return reply::error(&why).into(),
        };
        log::info!("TASK {name} in {conversation} with {picks:?}: {text:?}");
        let steps = if how.ui { StepTracker::new(self.status.clone(), conversation) } else { StepTracker::unshown(conversation) };
        let asked = format!("[typed] [task {name}, run on its own: nobody is watching as it runs] {text}");
        let exchange = self.ask_in(conversation, text, true).await;
        let run = self.runs.start_with(conversation, false, how.ui, how.stop.clone(), None);
        run.set_unsteerable(unsteerable(&*agent));
        if how.ui {
            self.status.set_task(conversation, &format!("Running task {name}"));
        }
        let (reply, exchange) = self.steered(conversation, &run, Some(exchange), async {
            let answer = self.ask(&*agent, conversation, &asked, &Options::default(), &steps, &run).await;
            self.checked(&*agent, conversation, answer, &Options::default(), &steps, &run).await
        }).await;
        let took = steps.taken(&picks.harness);
        let saved = self.answer_in(conversation, exchange, reply.clone(), took).await;
        self.harnesses.ran_with(conversation, &picks);
        let outcome = Outcome::from(reply);
        if run.answer(&outcome) {
            self.speaker.speak(&outcome.reply.summary);
        }
        drop(run);
        if how.ui {
            self.status.finish(conversation, saved);
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use crate::agent::harnesses::Role;
    use crate::agent::preferences::Preferences;
    use crate::services::fakes::{picks, run_task, world, world_in};

    #[tokio::test]
    async fn a_scheduled_task_shows_as_work_while_it_runs() {
        let w = world();

        run_task(&w.services, "job-search", "find jobs").await;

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

        run_task(&w.services, "job-search", "find jobs").await;
        run_task(&w.services, "job-search", "find more").await;

        let runs = w.services.tasks.runs("job-search");
        assert_eq!(runs.len(), 2);
        assert_ne!(runs[0], runs[1]);
        assert_eq!(w.claude.asked.lock().unwrap().len(), 2);
        assert_eq!(w.shown_picks(), chats);
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        for run in &runs {
            assert_eq!(kept.conversation(run), Some(picks("claude", "haiku", "low")));
        }
        assert_eq!(w.services.delete_conversation(&runs[0]), Err(crate::services::Undeletable::OfTask));
    }

    // TASK-2
    #[tokio::test]
    async fn a_task_runs_with_the_model_picked_for_tasks_at_its_own_effort() {
        let w = world();
        let own = picks("claude", "haiku", "low");
        w.services.harnesses.assign(Role::Tasks, &own.pair());

        run_task(&w.services, "job-search", "find jobs").await;

        assert_eq!(w.claude.asked.lock().unwrap().len(), 1);
        assert_eq!(w.services.harnesses.picks_for(&w.services.tasks.runs("job-search")[0]), own);
        assert_eq!(w.shown_picks().harness, "builtin");
    }

    // TASK-1, TASK-2
    #[tokio::test]
    async fn switching_the_chats_harness_does_not_affect_scheduled_task_runs() {
        let w = world();
        run_task(&w.services, "job-search", "find jobs").await;
        w.switch_harness("claude");

        run_task(&w.services, "job-search", "find more").await;

        assert_eq!(w.services.tasks.runs("job-search").len(), 2);
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 2);
        assert!(w.claude.asked.lock().unwrap().is_empty());
        assert_eq!(w.shown_picks().harness, "claude");
    }
}
