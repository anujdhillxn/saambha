//! What Saambha is doing, for the dot and its chat panel to show. The dot is told of each change rather than asking.

use tokio::sync::watch;
use std::sync::{Arc, OnceLock};
use json_blocks::Component;
use serde::{Deserialize, Serialize};

/// All snapshots of one stream share its outcome, even if the watch receiver
/// skips the last update or an explicit clear before done.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub component: Arc<Component>,
    saved: Arc<OnceLock<()>>,
}

impl Draft {
    /// Of a stream that has begun.
    pub fn new(component: Component) -> Draft {
        Draft { component: component.into(), saved: Arc::default() }
    }

    /// The same stream's next.
    pub fn next(&self, component: Component) -> Draft {
        Draft { component: component.into(), saved: self.saved.clone() }
    }

    /// Its stream is over, and in the history.
    pub fn save(&self) {
        let _ = self.saved.set(());
    }

    pub fn saved(&self) -> bool {
        self.saved.get().is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    Cold,
    Listening,
    Working,
    Asking,
}

/// A step the agent takes, e.g. "bash: pactl list sinks"; done once it moves on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub note: bool,
    pub what: String,
    /// The whole of the command it runs, if it's one: [what] only describes it, or has its first line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub done: bool,
}

/// What the agent is doing on a command, in its conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Work {
    pub conversation: String,
    /// e.g. "Running skill spotify".
    pub task: String,
    /// The steps it has taken on the command.
    pub steps: Vec<Step>,
}

/// A background command being watched for a conversation (`saambha watches start <command>`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watching {
    pub id: u64,
    pub conversation: String,
    pub command: String,
}

/// A message sent in a conversation, until its run starts or takes it and the history has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    pub id: u64,
    pub conversation: String,
    pub said: String,
    /// Whether it waits no longer: its run starts, or it's been given to the one going on.
    pub given: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Activity {
    /// Why the local model isn't loaded, e.g. "Loading the model".
    pub model_cold: Option<String>,
    pub listening: bool,
    /// The commands the agent is working on, each in its conversation, oldest first.
    pub working: Vec<Work>,
    pub drafts: std::collections::HashMap<String, Draft>,
    pub speaking: bool,
    /// The conversations with a run going on, a command's or a task's.
    pub running: Vec<String>,
    /// The messages not in the history yet, those of a conversation in the order they'll run.
    pub waiting: Vec<Waiting>,
    /// The conversations whose run going on can't be given messages: why.
    pub unsteerable: std::collections::BTreeMap<String, String>,
    /// The background commands being watched, oldest first.
    pub watching: Vec<Watching>,
    /// How many titles conversations have been given, so the chat shows each as it comes.
    pub titled: u64,
    /// How many times the artifacts have changed, so the chat shows each change as it comes.
    pub artifacts: u64,
    /// How many times each artifact's sources have been asked for again, by its slug.
    pub refreshed: std::collections::HashMap<String, u64>,
    /// How many times the API has changed something else the chat shows (what's open, picked or deleted, say).
    pub changes: u64,
    /// A new failure should show one toast even if activity changes again before the panel draws.
    pub branch_failures: u64,
}

impl Activity {
    /// The state the dot shows (its colour) and the status line: the most pressing thing going on.
    pub fn look(&self) -> (State, String) {
        if self.listening {
            (State::Listening, "Listening".into())
        } else if let Some(work) = self.working.last() {
            (State::Working, work.task.clone())
        } else if let Some(watch) = self.watching.last() {
            (State::Working, format!("Watching {}", watch.command))
        } else if self.speaking {
            (State::Working, "Speaking".into())
        } else if let Some(reason) = &self.model_cold {
            (State::Cold, reason.clone())
        } else {
            (State::Ready, "Ready".into())
        }
    }

    /// Whether the dot shows Saambha speaking: only when it's doing nothing else.
    pub fn just_speaking(&self) -> bool {
        self.look().0 == State::Working && self.working.is_empty() && self.watching.is_empty()
    }

    /// Total running items for the dot and window header badge: active conversations plus watches.
    pub fn running_count(&self) -> usize {
        self.running.len() + self.watching.len()
    }

    /// What the agent is doing on the command in [conversation], if it's working on one.
    pub fn work_in(&self, conversation: &str) -> Option<&Work> {
        self.working.iter().find(|work| work.conversation == conversation)
    }

    pub fn waiting_in(&self, conversation: &str) -> Vec<Waiting> {
        self.waiting.iter().filter(|waiting| waiting.conversation == conversation).cloned().collect()
    }

    /// The background commands being watched for [conversation], oldest first.
    pub fn watching_in(&self, conversation: &str) -> Vec<&Watching> {
        self.watching.iter().filter(|watch| watch.conversation == conversation).collect()
    }
}

/// Set from the agent's, the narrator's and the model warden's tasks.
pub struct Status {
    activity: watch::Sender<Activity>,
}

impl Default for Status {
    fn default() -> Self {
        Self::new()
    }
}

impl Status {
    pub fn new() -> Status {
        Status { activity: watch::Sender::new(Activity::default()) }
    }

    pub fn activity(&self) -> Activity {
        self.activity.borrow().clone()
    }

    /// Told of every change from now on.
    pub fn subscribe(&self) -> watch::Receiver<Activity> {
        self.activity.subscribe()
    }

    pub fn set_model_cold(&self, reason: Option<String>) {
        self.activity.send_modify(|a| a.model_cold = reason);
    }

    pub fn set_listening(&self, listening: bool) {
        self.activity.send_modify(|a| a.listening = listening);
    }

    /// The agent is doing [task] on the command in [conversation].
    pub fn set_task(&self, conversation: &str, task: &str) {
        self.activity.send_modify(|a| match a.working.iter_mut().find(|work| work.conversation == conversation) {
            Some(work) => work.task = task.to_string(),
            None => a.working.push(Work { conversation: conversation.to_string(), task: task.to_string(), steps: Vec::new() }),
        });
    }

    pub fn set_runs(&self, running: Vec<String>, waiting: Vec<Waiting>, unsteerable: std::collections::BTreeMap<String, String>) {
        self.activity.send_if_modified(|a| {
            let changed = (&a.running, &a.waiting, &a.unsteerable) != (&running, &waiting, &unsteerable);
            (a.running, a.waiting, a.unsteerable) = (running, waiting, unsteerable);
            changed
        });
    }

    pub fn set_watching(&self, watching: Vec<Watching>) {
        self.activity.send_if_modified(|a| {
            let changed = a.watching != watching;
            a.watching = watching;
            changed
        });
    }

    pub fn set_steps(&self, conversation: &str, steps: Vec<Step>) {
        self.activity.send_modify(|a| match a.working.iter_mut().find(|work| work.conversation == conversation) {
            Some(work) => work.steps = steps,
            None => a.working.push(Work { conversation: conversation.to_string(), task: "Thinking".into(), steps }),
        });
    }

    pub fn draft(&self, conversation: &str, draft: Option<Component>) {
        self.activity.send_if_modified(|a| {
            if a.work_in(conversation).is_none() || a.drafts.get(conversation).map(|d| d.component.as_ref()) == draft.as_ref() {
                return false;
            }
            if let Some(component) = draft {
                let draft = match a.drafts.get(conversation) {
                    Some(last) => last.next(component),
                    None => Draft::new(component),
                };
                a.drafts.insert(conversation.into(), draft);
            } else {
                a.drafts.remove(conversation);
            }
            true
        });
    }

    /// The agent is done with a command in [conversation]. If another run is still queued in
    /// [conversation], resets its work to Thinking rather than clearing it.
    pub fn done(&self, conversation: &str) {
        self.finish(conversation, false);
    }

    pub fn finish(&self, conversation: &str, saved: bool) {
        self.activity.send_modify(|a| {
            if let Some(draft) = a.drafts.remove(conversation) && saved {
                draft.save();
            }
            if a.running.iter().any(|c| c == conversation) {
                match a.working.iter_mut().find(|work| work.conversation == conversation) {
                    Some(work) => {
                        work.task = "Thinking".into();
                        work.steps.clear();
                    }
                    None => a.working.push(Work { conversation: conversation.to_string(), task: "Thinking".into(), steps: Vec::new() }),
                }
            } else {
                a.working.retain(|work| work.conversation != conversation);
            }
        });
    }

    /// A conversation has been given a title.
    pub fn titled(&self) {
        self.activity.send_modify(|a| a.titled += 1);
    }

    /// An artifact has been saved or deleted.
    pub fn artifacts_changed(&self) {
        self.activity.send_modify(|a| a.artifacts += 1);
    }

    /// The artifact [slug]'s sources are to run again, if it's open.
    pub fn refresh_artifact(&self, slug: &str) {
        self.activity.send_modify(|a| *a.refreshed.entry(slug.into()).or_default() += 1);
    }

    /// The API has changed something the chat shows that nothing else here tells of.
    pub fn changed(&self) {
        self.activity.send_modify(|a| a.changes += 1);
    }

    pub fn branch_failed(&self) {
        self.activity.send_modify(|a| a.branch_failures += 1);
    }

    pub fn set_speaking(&self, speaking: bool) {
        self.activity.send_modify(|a| a.speaking = speaking);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_snapshots_of_the_saved_stream_wait_for_history() {
        let status = Status::new();
        let stream = |text: &str| {
            status.set_task("c", "Thinking");
            status.draft("c", Some(Component::Text { text: text.into() }));
            status.activity().drafts["c"].clone()
        };
        let rejected = stream("invalid");
        status.draft("c", None);
        let partial = stream("partial");
        let latest = stream("complete");
        status.finish("c", true);
        assert!(!rejected.saved());
        assert!(partial.saved() && latest.saved());

        let unsaved = stream("write failed");
        status.finish("c", false);
        assert!(!unsaved.saved());
    }

    #[test]
    fn idle_its_ready() {
        assert_eq!(Activity::default().look(), (State::Ready, "Ready".into()));
    }

    #[test]
    fn the_most_pressing_thing_shows() {
        let busy = Activity {
            drafts: Default::default(),
            model_cold: Some("Loading the model".into()),
            listening: false,
            working: vec![Work { conversation: "c1".into(), task: "Running skill spotify".into(), steps: Vec::new() }],
            speaking: true,
            running: Vec::new(),
            waiting: Vec::new(),
            unsteerable: Default::default(),
            watching: Vec::new(),
            titled: 0,
            artifacts: 0,
            refreshed: Default::default(),
            branch_failures: 0,
            changes: 0,
        };

        assert_eq!(busy.look(), (State::Working, "Running skill spotify".into()));
        assert_eq!(Activity { listening: true, ..busy.clone() }.look(), (State::Listening, "Listening".into()));
        assert_eq!(Activity { working: Vec::new(), speaking: false, ..busy }.look(), (State::Cold, "Loading the model".into()));
    }

    #[test]
    fn the_dot_shows_speaking_only_when_nothing_else_is_going_on() {
        let speaking = Activity { speaking: true, ..Activity::default() };

        assert!(speaking.just_speaking());
        let working = vec![Work { conversation: "c1".into(), task: "Running skill spotify".into(), steps: Vec::new() }];
        assert!(!Activity { working, ..speaking.clone() }.just_speaking());
        let watching = vec![Watching { id: 1, conversation: "c1".into(), command: "sleep 1".into() }];
        assert!(!Activity { watching: watching.clone(), ..speaking.clone() }.just_speaking());
        assert_eq!(Activity { watching, ..Activity::default() }.look(), (State::Working, "Watching sleep 1".into()));
        assert!(!Activity { listening: true, ..speaking }.just_speaking());
    }

    #[test]
    fn each_conversation_shows_its_own_command_and_the_latest_shows_on_the_dot() {
        let status = Status::new();
        status.set_task("c1", "Thinking");
        status.set_task("c2", "Thinking");
        let step = Step { note: false, command: None, what: "skill spotify".into(), done: false };

        status.set_task("c1", "Running skill spotify");
        status.set_steps("c1", vec![step.clone()]);

        let activity = status.activity();
        assert_eq!(activity.work_in("c1").map(|work| (work.task.as_str(), work.steps.clone())), Some(("Running skill spotify", vec![step])));
        assert_eq!(activity.work_in("c2").map(|work| work.steps.len()), Some(0));
        assert_eq!(activity.look().1, "Thinking");
        status.done("c2");
        assert_eq!(status.activity().look().1, "Running skill spotify");
        status.done("c1");
        assert_eq!(status.activity().look().0, State::Ready);
    }

    #[test]
    fn done_keeps_working_while_another_run_is_queued_in_the_conversation() {
        let status = Status::new();
        status.set_runs(vec!["c1".into()], vec![], Default::default());
        status.set_task("c1", "Running bash");
        status.set_steps("c1", vec![Step { note: false, command: None, what: "bash: ls".into(), done: false }]);

        status.done("c1");
        let work = status.activity().work_in("c1").cloned().expect("still working on queued run");
        assert_eq!(work.task, "Thinking");
        assert!(work.steps.is_empty());

        status.set_runs(vec![], vec![], Default::default());
        status.done("c1");
        assert!(status.activity().work_in("c1").is_none());
    }

    #[test]
    fn set_steps_creates_work_if_none_is_present() {
        let status = Status::new();
        let step = Step { note: false, command: None, what: "bash: pwd".into(), done: false };
        status.set_steps("c1", vec![step.clone()]);
        assert_eq!(status.activity().work_in("c1").map(|w| w.steps.clone()), Some(vec![step]));
    }

    #[tokio::test]
    async fn the_dot_is_told_of_each_change() {
        let status = Status::new();
        let mut changes = status.subscribe();

        status.set_listening(true);

        changes.changed().await.unwrap();
        assert!(changes.borrow_and_update().listening);
    }
}
