//! What Saambha is doing, for the dot and its chat panel to show, and the question of whether to allow a
//! new device, which the desktop answers. The dot is told of each change rather than asking.

use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::{oneshot, watch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    Cold,
    Listening,
    Working,
    Asking,
}

/// A step the agent takes, e.g. "bash: pactl list sinks"; done once it moves on.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub what: String,
    pub done: bool,
}

/// What the agent is doing on a command, in its conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct Work {
    pub conversation: String,
    /// e.g. "Running skill spotify".
    pub task: String,
    /// The steps it has taken on the command.
    pub steps: Vec<Step>,
}

/// A background command being watched for a conversation (`saambha watch <command>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watching {
    pub id: u64,
    pub conversation: String,
    pub command: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Activity {
    /// Why the local model isn't loaded, e.g. "Loading the model".
    pub model_cold: Option<String>,
    pub listening: bool,
    /// The commands the agent is working on, each in its conversation, oldest first.
    pub working: Vec<Work>,
    pub speaking: bool,
    /// The conversations with a run going on, a command's or a task's.
    pub running: Vec<String>,
    /// The background commands being watched, oldest first.
    pub watching: Vec<Watching>,
    /// The device waiting to be allowed, e.g. "Pixel Watch 4 (192.168.0.12)".
    pub pairing: Option<String>,
    /// How many titles conversations have been given, so the chat shows each as it comes.
    pub titled: u64,
    /// A new failure should show one toast even if activity changes again before the panel draws.
    pub branch_failures: u64,
}

impl Activity {
    /// The state the dot shows (its colour) and the status line: the most pressing thing going on.
    pub fn look(&self) -> (State, String) {
        if let Some(device) = &self.pairing {
            (State::Asking, format!("{device} wants to connect"))
        } else if self.listening {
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

    /// The background commands being watched for [conversation], oldest first.
    pub fn watching_in(&self, conversation: &str) -> Vec<&Watching> {
        self.watching.iter().filter(|watch| watch.conversation == conversation).collect()
    }
}

/// Set from the agent's, the narrator's and the model warden's tasks.
pub struct Status {
    activity: watch::Sender<Activity>,
    answer: Mutex<Option<oneshot::Sender<bool>>>,
    approval_timeout: Duration,
}

impl Status {
    pub fn new(approval_timeout: Duration) -> Status {
        Status { activity: watch::Sender::new(Activity::default()), answer: Mutex::new(None), approval_timeout }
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

    pub fn set_running(&self, running: Vec<String>) {
        self.activity.send_if_modified(|a| {
            let changed = a.running != running;
            a.running = running;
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

    /// The agent is done with a command in [conversation]. If another run is still queued in
    /// [conversation], resets its work to Thinking rather than clearing it.
    pub fn done(&self, conversation: &str) {
        self.activity.send_modify(|a| {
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

    pub fn branch_failed(&self) {
        self.activity.send_modify(|a| a.branch_failures += 1);
    }

    pub fn set_speaking(&self, speaking: bool) {
        self.activity.send_modify(|a| a.speaking = speaking);
    }

    /// Asks the desktop whether to allow a new device: whether it was allowed in time.
    pub async fn ask(&self, ip: &str, device_name: &str) -> bool {
        let (answer, answered) = oneshot::channel();
        *self.answer.lock().unwrap() = Some(answer);
        self.activity.send_modify(|a| a.pairing = Some(format!("{device_name} ({ip})")));
        let _prompt = Prompt(self);
        matches!(tokio::time::timeout(self.approval_timeout, answered).await, Ok(Ok(true)))
    }

    /// Answers the device waiting to be allowed; false if none is.
    pub fn answer(&self, allowed: bool) -> bool {
        match self.answer.lock().unwrap().take() {
            Some(answer) => {
                let _ = answer.send(allowed); // it may have timed out just now
                true
            }
            None => false,
        }
    }
}

/// The question on the desktop, closed however the asking ends, even when the device goes away.
struct Prompt<'a>(&'a Status);

impl Drop for Prompt<'_> {
    fn drop(&mut self) {
        self.0.answer.lock().unwrap().take();
        self.0.activity.send_modify(|a| a.pairing = None);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn idle_its_ready() {
        assert_eq!(Activity::default().look(), (State::Ready, "Ready".into()));
    }

    #[test]
    fn the_most_pressing_thing_shows() {
        let busy = Activity {
            model_cold: Some("Loading the model".into()),
            listening: false,
            working: vec![Work { conversation: "c1".into(), task: "Running skill spotify".into(), steps: Vec::new() }],
            speaking: true,
            running: Vec::new(),
            watching: Vec::new(),
            pairing: None,
            titled: 0,
            branch_failures: 0,
        };

        assert_eq!(busy.look(), (State::Working, "Running skill spotify".into()));
        assert_eq!(Activity { listening: true, ..busy.clone() }.look(), (State::Listening, "Listening".into()));
        assert_eq!(Activity { pairing: Some("Pixel (1.2.3.4)".into()), ..busy.clone() }.look(),
                   (State::Asking, "Pixel (1.2.3.4) wants to connect".into()));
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
        let status = Status::new(Duration::from_secs(60));
        status.set_task("c1", "Thinking");
        status.set_task("c2", "Thinking");
        let step = Step { what: "skill spotify".into(), done: false };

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
        let status = Status::new(Duration::from_secs(60));
        status.set_running(vec!["c1".into()]);
        status.set_task("c1", "Running bash");
        status.set_steps("c1", vec![Step { what: "bash: ls".into(), done: false }]);

        status.done("c1");
        let work = status.activity().work_in("c1").cloned().expect("still working on queued run");
        assert_eq!(work.task, "Thinking");
        assert!(work.steps.is_empty());

        status.set_running(Vec::new());
        status.done("c1");
        assert!(status.activity().work_in("c1").is_none());
    }

    #[test]
    fn set_steps_creates_work_if_none_is_present() {
        let status = Status::new(Duration::from_secs(60));
        let step = Step { what: "bash: pwd".into(), done: false };
        status.set_steps("c1", vec![step.clone()]);
        assert_eq!(status.activity().work_in("c1").map(|w| w.steps.clone()), Some(vec![step]));
    }

    #[tokio::test]
    async fn the_dot_is_told_of_each_change() {
        let status = Status::new(Duration::from_secs(60));
        let mut changes = status.subscribe();

        status.set_listening(true);

        changes.changed().await.unwrap();
        assert!(changes.borrow_and_update().listening);
    }

    #[tokio::test]
    async fn a_device_waits_for_the_answer_on_the_desktop() {
        let status = Arc::new(Status::new(Duration::from_secs(60)));
        let mut changes = status.subscribe();
        let asking = tokio::spawn({
            let status = status.clone();
            async move { status.ask("192.168.0.12", "Pixel Watch").await }
        });
        changes.wait_for(|a| a.pairing.is_some()).await.unwrap();

        assert_eq!(status.activity().look().1, "Pixel Watch (192.168.0.12) wants to connect");
        assert!(status.answer(true));
        assert!(asking.await.unwrap());
        assert_eq!(status.activity().pairing, None);
    }

    #[tokio::test(start_paused = true)]
    async fn unanswered_its_denied() {
        let status = Status::new(Duration::from_secs(60));

        assert!(!status.ask("192.168.0.12", "Pixel Watch").await);
        assert!(!status.answer(true)); // too late: nobody is waiting
    }

    #[tokio::test]
    async fn the_question_closes_when_the_device_goes_away() {
        let status = Status::new(Duration::from_secs(60));
        let mut asking = Box::pin(status.ask("192.168.0.12", "Pixel Watch"));
        assert!(futures_poll(asking.as_mut()).is_none());
        assert!(status.activity().pairing.is_some());

        drop(asking);

        assert_eq!(status.activity().pairing, None);
        assert!(!status.answer(true));
    }

    fn futures_poll<F: std::future::Future>(future: std::pin::Pin<&mut F>) -> Option<F::Output> {
        let waker = std::task::Waker::noop();
        match future.poll(&mut std::task::Context::from_waker(waker)) {
            std::task::Poll::Ready(output) => Some(output),
            std::task::Poll::Pending => None,
        }
    }
}
