//! Scheduled tasks: starting them as their slots come, or when asked, and their runs, each in a conversation
//! of its own.

use std::sync::Arc;
use std::time::Duration;

use crate::agent::harnesses::Overrides;
use crate::agent::Options;
use crate::agent::reply;
use crate::runs::Outcome;
use crate::subtasks::started_from;
use crate::tasks::{Draft, Patch, Refused, Scheduled};
use super::steps::StepTracker;
use super::{Command, How, Services, Source, unsteerable};

/// The longest the scheduler sleeps: its clock stops while the computer does, or is set to another time.
const LONGEST_SLEEP: Duration = Duration::from_secs(60);
/// The shortest, so that a database that can't be written isn't tried without pause.
const SHORTEST_SLEEP: Duration = Duration::from_millis(20);

impl Services {
    pub fn create_task(&self, draft: Draft) -> Result<(), Refused> {
        self.check_agent(draft.agent.as_deref())?;
        self.tasks.create(draft)?;
        self.status.changed();
        Ok(())
    }

    pub fn update_task(&self, name: &str, patch: Patch) -> Result<(), Refused> {
        self.check_agent(patch.agent.as_ref().and_then(Option::as_deref))?;
        self.tasks.update(name, patch)?;
        self.status.changed();
        Ok(())
    }

    /// Deletes the task [name], leaving its runs' conversations in the history.
    pub fn delete_task(&self, name: &str) -> Result<(), Refused> {
        if !self.tasks.delete(name)? {
            return Err(Refused::Unknown);
        }
        self.status.changed();
        Ok(())
    }

    fn check_agent(&self, name: Option<&str>) -> Result<(), Refused> {
        name.map_or(Ok(()), |name| self.team.agent(name).map(|_| ()).map_err(Refused::Invalid))
    }

    pub fn run_task_now(self: &Arc<Self>, name: &str) -> Result<(), Refused> {
        self.start_task(self.tasks.scheduled(name).ok_or(Refused::Unknown)?)
    }

    pub async fn keep_schedule(self: Arc<Self>) {
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.tasks.skip_missed()).await.expect("the tasks don't panic");
        loop {
            let me = self.clone();
            let next = tokio::task::spawn_blocking(move || {
                me.start_due();
                me.tasks.until_next()
            }).await.expect("the tasks don't panic");
            let slot = async {
                match next {
                    Some(seconds) => tokio::time::sleep(Duration::from_secs_f64(seconds.clamp(SHORTEST_SLEEP.as_secs_f64(), LONGEST_SLEEP.as_secs_f64()))).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = slot => {}
                () = self.tasks.rescheduled() => {}
            }
        }
    }

    fn start_due(self: &Arc<Self>) {
        for task in self.tasks.due() {
            let name = task.name.clone();
            if let Err(why) = self.start_task(task) {
                log::warn!("Skipping a run of the task {name}: {why}");
            }
        }
    }

    fn start_task(self: &Arc<Self>, task: Scheduled) -> Result<(), Refused> {
        let going = self.tasks.start_alone(&task.name).filter(|_| !self.has_runs_going(&task.name)).ok_or(Refused::Running)?;
        let me = self.clone();
        tokio::spawn(async move {
            let name = task.name.clone();
            let ran = match (task.prompt, task.exec) {
                (Some(prompt), _) => me.run_prompt(&name, &prompt, task.agent).await,
                (None, Some(exec)) => {
                    log::info!("TASK {name}: {exec:?}");
                    me.shell.run(&exec, task.cwd.as_deref()).await
                }
                (None, None) => unreachable!("the database keeps one of them"),
            };
            if let Err(why) = ran {
                log::error!("The task {name} failed: {why}");
            }
            drop(going);
            me.status.changed();
        });
        self.status.changed();
        Ok(())
    }

    /// Whether a run of the task [name], or a subtask one started, is running (TASK-4).
    fn has_runs_going(&self, name: &str) -> bool {
        let (runs, running) = (self.tasks.runs(name), self.status.activity().running);
        runs.iter().chain(&started_from(&runs, &self.subtasks.parents())).any(|session| running.contains(session))
    }

    /// Runs [prompt] as `saambha commands run --task <name> [--agent <agent>]` does: why it couldn't, if it couldn't.
    async fn run_prompt(self: &Arc<Self>, name: &str, prompt: &str, agent: Option<String>) -> Result<(), String> {
        let command = self.prepare(Command {
            text: prompt.trim().into(), speak: false, source: Source::Task, interrupt_speech: false, ui: true, history: true, agent,
            conversation: None, parent: None, beside: None, task: Some(name.into()), raw: false, overridden: false,
            overrides: Overrides::default(), options: Options::default(),
        }).await?;
        let conversation = self.place(&command).await?;
        self.command(command, &conversation, Arc::default()).await.failure().map_or(Ok(()), Err)
    }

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
    use std::sync::atomic::Ordering;

    use serde_json::{Value, json};

    use crate::agent::harnesses::Role;
    use crate::agent::preferences::Preferences;
    use crate::services::fakes::{World, picks, run_task, soon, subtask, world, world_in};
    use crate::tasks::tests::draft;
    use crate::tasks::{Patch, Refused};

    fn schedule(w: &World, name: &str, runs: Value) {
        let mut task = json!({"name": name, "schedule": "@every 10m"});
        task.as_object_mut().unwrap().extend(runs.as_object().unwrap().clone());
        w.services.create_task(draft(task)).unwrap();
    }

    fn later(w: &World, seconds: u64) {
        w.now.fetch_add(seconds, Ordering::SeqCst);
        w.services.start_due();
    }

    fn idle(w: &World) -> bool {
        !w.services.tasks.any_going()
    }

    // TASK-1, TASK-7, TASK-9
    #[tokio::test]
    async fn a_prompt_task_runs_in_a_new_conversation_at_each_slot_but_those_it_runs_through() {
        let w = world();
        schedule(&w, "news", json!({"prompt": " Read the news "}));
        later(&w, 599);
        assert!(idle(&w));

        w.assistant.holding.store(true, Ordering::SeqCst);
        later(&w, 1);
        soon(|| w.assistant.asked.lock().unwrap().len() == 1).await;
        later(&w, 600);
        assert_eq!(w.services.run_task_now("news"), Err(Refused::Running));
        w.assistant.hold.notify_one();
        soon(|| idle(&w)).await;
        w.assistant.holding.store(false, Ordering::SeqCst);
        later(&w, 600);
        soon(|| idle(&w)).await;

        assert_eq!(w.services.tasks.runs("news").len(), 2);
        let asked = w.assistant.asked.lock().unwrap().clone();
        assert!(asked.len() == 2 && asked[0].ends_with("nobody is watching as it runs] Read the news"), "{asked:?}");
        assert!(w.speaker.spoken.lock().unwrap().is_empty());
    }

    // TASK-6, TASK-7
    #[tokio::test]
    async fn a_prompt_task_is_run_by_its_agent_which_must_be_one_there_is() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        schedule(&w, "review", json!({"prompt": "Look", "agent": "saambha-code"}));
        let unknown = || Some(Some("nobody".to_string()));
        assert!(matches!(w.services.create_task(draft(json!({"name": "a", "schedule": "@daily", "prompt": "x", "agent": "nobody"}))), Err(Refused::Invalid(_))));
        assert!(matches!(w.services.update_task("review", Patch { agent: unknown(), ..Patch::default() }), Err(Refused::Invalid(_))));

        w.services.run_task_now("review").unwrap();
        soon(|| idle(&w)).await;

        assert_eq!(*w.agent.ran_in.lock().unwrap(), w.services.tasks.runs("review"));
        assert_eq!(w.agent.asked.lock().unwrap().len(), 1);
    }

    // TASK-7, TASK-9
    #[tokio::test]
    async fn an_exec_task_runs_its_command_where_it_says_and_one_that_fails_leaves_the_others_be() {
        let w = world();
        *w.shell.failing.lock().unwrap() = Some("fail");
        w.shell.holding.store(true, Ordering::SeqCst);
        schedule(&w, "fails", json!({"exec": "fail"}));
        schedule(&w, "works", json!({"exec": "check --new", "cwd": "/work"}));
        let checked = || w.shell.ran.lock().unwrap().iter().filter(|ran| **ran == ("check --new".into(), Some("/work".into()))).count();

        later(&w, 600);
        soon(|| w.shell.ran.lock().unwrap().len() == 2).await;
        later(&w, 600);
        assert_eq!(w.services.run_task_now("works"), Err(Refused::Running));
        w.services.update_task("works", Patch { on: Some(false), ..Patch::default() }).unwrap();
        assert!(!idle(&w), "switching it off leaves its run be");
        w.shell.holding.store(false, Ordering::SeqCst);
        w.shell.hold.notify_waiters();
        soon(|| idle(&w)).await;
        later(&w, 600);
        soon(|| idle(&w)).await;
        assert_eq!(checked(), 1);
        w.services.run_task_now("works").unwrap();
        soon(|| idle(&w)).await;

        assert_eq!((checked(), w.shell.ran.lock().unwrap().len()), (2, 5));
        assert_eq!(w.services.tasks.scheduled("works").unwrap().next_run_at, None);
        assert!(w.services.tasks.runs("works").is_empty());
    }

    // TASK-4, TASK-9
    #[tokio::test]
    async fn a_task_runs_while_a_subtask_of_its_run_does() {
        let w = world();
        schedule(&w, "news", json!({"prompt": "Read"}));
        run_task(&w.services, "news", "Read").await;
        w.assistant.holding.store(true, Ordering::SeqCst);
        subtask(&w, &w.services.tasks.runs("news")[0], "Look", None).await;
        soon(|| w.assistant.asked.lock().unwrap().len() == 2).await;

        assert_eq!(w.services.run_task_now("news"), Err(Refused::Running));
    }

    // TASK-9
    #[tokio::test]
    async fn the_schedule_is_kept_as_tasks_change() {
        let w = world();
        schedule(&w, "late", json!({"prompt": "Late"}));
        schedule(&w, "skips", json!({"prompt": "Skips", "catch_up": false}));
        w.now.fetch_add(6000, Ordering::SeqCst);
        let kept = tokio::spawn(w.services.clone().keep_schedule());

        soon(|| w.services.tasks.runs("late").len() == 1 && idle(&w)).await;
        assert!(w.services.tasks.runs("skips").is_empty());
        w.now.fetch_add(600, Ordering::SeqCst);
        // It sleeps till it's told of the change.
        w.services.update_task("late", Patch { on: Some(false), ..Patch::default() }).unwrap();
        soon(|| w.services.tasks.runs("skips").len() == 1).await;
        assert_eq!(w.services.tasks.runs("late").len(), 1);
        kept.abort();
    }

    // TASK-10
    #[tokio::test]
    async fn a_deleted_tasks_conversations_stay_as_the_users_own() {
        let w = world();
        run_task(&w.services, "news", "Read").await;
        let run = w.services.tasks.runs("news").remove(0);

        assert_eq!((w.services.delete_task("news"), w.services.delete_task("news")), (Ok(()), Err(Refused::Unknown)));

        assert!(w.services.overview().tasks.is_empty() && w.services.overview().is_own(&run));
        assert_eq!(w.services.delete_conversation(&run), Ok(()));
    }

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
