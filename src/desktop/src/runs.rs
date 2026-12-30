//! The agent runs going on: the user's commands and tasks, each in its conversation, each stopped on its
//! own. One goes at a time in a conversation, and the rest wait in line behind it (CHAT-38), where a message
//! can be taken out again or given to the run going on (CHAT-39).

use std::sync::{Arc, Mutex};

use tokio::sync::{Notify, oneshot};

use crate::agent::reply::Reply;
use crate::agent::steering::Steering;
use crate::agents::team::HandedBack;
use crate::status::{Status, Waiting};

/// A message that starts a run, till it's in the history.
pub struct Message {
    /// As it was written.
    pub said: String,
    /// As the agent is told it.
    pub asked: String,
    pub speak: bool,
}

/// What a run came to.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub reply: Reply,
    /// What a named agent changed, if anything, or why that couldn't be handed back.
    pub handed: Result<Option<HandedBack>, String>,
}

impl Outcome {
    /// Why it failed, if it did.
    pub fn failure(&self) -> Option<String> {
        self.reply.error.clone().or_else(|| self.handed.as_ref().err().map(|why| format!("Its changes couldn't be handed back: {why}")))
    }
}

impl From<Reply> for Outcome {
    fn from(reply: Reply) -> Outcome {
        Outcome { reply, handed: Ok(None) }
    }
}

/// Why a message wasn't given to the run going on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unsteered {
    /// No such message waits.
    Unknown,
    /// The run can't be given one: why.
    Refused(&'static str),
}

/// What a run waiting in line comes to.
#[derive(Debug, PartialEq)]
pub enum Turn {
    Go,
    /// The run it was given to answered it.
    Answered(Box<Outcome>),
    /// It was taken out of the line.
    TakenOut,
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Going,
    /// Given to the run going on, whose agent doesn't have it yet.
    Given,
    /// The agent of the run going on has it, and answers it.
    Taken,
    Waiting,
}

struct Entry {
    id: u64,
    conversation: String,
    /// Whether it's the user's command on the desktop, which the hotkey's and API's stop cut off; tasks, subtasks
    /// and runs that aren't shown run on.
    command: bool,
    /// Whether the dot and the chat show it.
    shown: bool,
    stop: Arc<Notify>,
    place: Place,
    message: Option<Message>,
    turn: Option<oneshot::Sender<Turn>>,
    steering: Arc<Steering>,
    /// Why it can't be given messages as it goes, if it can't.
    unsteerable: Option<&'static str>,
}

/// Every entry, those of a conversation in the order they run.
#[derive(Default)]
struct Entries {
    last_id: u64,
    list: Vec<Entry>,
}

impl Entries {
    fn going(&mut self, conversation: &str) -> Option<&mut Entry> {
        self.list.iter_mut().find(|entry| entry.conversation == conversation && entry.place == Place::Going)
    }

    /// Starts the next run in [conversation], the one before it being over.
    fn advance(&mut self, conversation: &str) {
        self.list.retain(|entry| entry.conversation != conversation || entry.place != Place::Taken);
        let mut waiting = self.list.iter_mut().filter(|entry| entry.conversation == conversation);
        if let Some(next) = waiting.next() {
            next.place = Place::Going;
            next.turn.take().map(|turn| turn.send(Turn::Go));
        }
        waiting.for_each(|entry| entry.place = Place::Waiting);
    }
}

pub struct Runs {
    status: Arc<Status>,
    entries: Mutex<Entries>,
}

/// A run, for as long as it's held.
pub struct Run {
    runs: Arc<Runs>,
    id: u64,
    conversation: String,
    turn: oneshot::Receiver<Turn>,
    pub stop: Arc<Notify>,
    /// What it's given as it goes.
    pub steering: Arc<Steering>,
}

impl Runs {
    pub fn new(status: Arc<Status>) -> Arc<Runs> {
        Arc::new(Runs { status, entries: Mutex::default() })
    }

    /// Starts a run in [conversation], shown.
    pub fn start(self: &Arc<Self>, conversation: &str, command: bool) -> Run {
        self.start_with(conversation, command, true, Arc::default(), None)
    }

    /// Starts a run of [message] in [conversation], [shown] or not, that [stop] stops (as well as stopping it
    /// here): in line, if there's one going on there.
    pub fn start_with(self: &Arc<Self>, conversation: &str, command: bool, shown: bool, stop: Arc<Notify>, message: Option<Message>) -> Run {
        let (sender, turn) = oneshot::channel();
        let steering: Arc<Steering> = Arc::default();
        let id = self.change(|entries| {
            entries.last_id += 1;
            let first = !entries.list.iter().any(|entry| entry.conversation == conversation);
            entries.list.push(Entry {
                id: entries.last_id, conversation: conversation.to_string(), command, shown, stop: stop.clone(), place: Place::Waiting,
                // Kept in the history as it starts, the first shows from there.
                message: message.filter(|_| !first), turn: Some(sender), steering: steering.clone(), unsteerable: None,
            });
            if first {
                entries.advance(conversation);
            }
            entries.last_id
        });
        Run { runs: self.clone(), id, conversation: conversation.to_string(), turn, stop, steering }
    }

    /// Stops the run going on in [conversation]: those waiting there run next.
    pub fn stop_in(&self, conversation: &str) {
        self.stop_where(|entry| entry.conversation == conversation && entry.place == Place::Going);
    }

    /// Stops the run going on in [conversation], and those waiting there.
    pub fn stop_all_in(&self, conversation: &str) {
        self.stop_where(|entry| entry.conversation == conversation);
    }

    /// Stops the user's commands, those waiting too.
    pub fn stop_commands(&self) {
        self.stop_where(|entry| entry.command);
    }

    fn stop_where(&self, which: impl Fn(&Entry) -> bool) {
        // a permit, so a run between two asks (a reply sent back to fix) still stops, and one waiting does in its turn
        self.entries.lock().unwrap().list.iter().filter(|entry| which(entry)).for_each(|entry| entry.stop.notify_one());
    }

    /// Takes the message [id] out of the line, unless it no longer waits: what was said.
    pub fn take_out(&self, id: u64) -> Option<String> {
        self.change(|entries| {
            let at = entries.list.iter().position(|entry| entry.id == id && entry.place == Place::Waiting && entry.message.is_some())?;
            let mut entry = entries.list.remove(at);
            entry.turn.take().map(|turn| turn.send(Turn::TakenOut));
            entry.message.map(|message| message.said)
        })
    }

    /// Takes every message out of [conversation]'s line, as it's deleted.
    pub fn clear(&self, conversation: &str) {
        self.change(|entries| entries.list.retain_mut(|entry| {
            let waits = entry.conversation == conversation && matches!(entry.place, Place::Waiting | Place::Given);
            if waits {
                entry.turn.take().map(|turn| turn.send(Turn::TakenOut));
            }
            !waits
        }));
    }

    /// Gives the waiting message [id] to the run going on in its conversation, if that can be given one. It's
    /// first in line behind those given before it, for when the run is over before it takes it.
    pub fn steer(&self, id: u64) -> Result<(), Unsteered> {
        self.change(|entries| {
            let at = entries.list.iter().position(|entry| entry.id == id && matches!(entry.place, Place::Waiting | Place::Given)).ok_or(Unsteered::Unknown)?;
            let Entry { conversation, message, place, .. } = &entries.list[at];
            let (conversation, asked) = (conversation.clone(), message.as_ref().ok_or(Unsteered::Unknown)?.asked.clone());
            if *place == Place::Given {
                return Ok(());
            }
            let going = entries.going(&conversation).ok_or(Unsteered::Unknown)?;
            if let Some(why) = going.unsteerable {
                return Err(Unsteered::Refused(why));
            }
            going.steering.give(&asked);
            let mut entry = entries.list.remove(at);
            entry.place = Place::Given;
            let first = entries.list.iter().position(|entry| entry.conversation == conversation && entry.place == Place::Waiting);
            entries.list.insert(first.unwrap_or(entries.list.len()), entry);
            Ok(())
        })
    }

    /// Makes [change], and shows what's running and waiting from it.
    fn change<T>(&self, change: impl FnOnce(&mut Entries) -> T) -> T {
        let mut entries = self.entries.lock().unwrap();
        let changed = change(&mut entries);
        let mut running: Vec<String> = entries.list.iter().filter(|entry| entry.shown).map(|entry| entry.conversation.clone()).collect();
        running.sort();
        running.dedup();
        let waiting = entries.list.iter().filter(|entry| entry.shown && entry.place != Place::Taken)
            .filter_map(|entry| entry.message.as_ref().map(|message| Waiting {
                id: entry.id, conversation: entry.conversation.clone(), said: message.said.clone(), given: entry.place != Place::Waiting,
            })).collect();
        let unsteerable = entries.list.iter().filter_map(|entry| entry.unsteerable.map(|why| (entry.conversation.clone(), why.to_string()))).collect();
        self.status.set_runs(running, waiting, unsteerable);
        changed
    }
}

impl Run {
    /// What it comes to, once no run goes on before it.
    pub async fn turn(&mut self) -> Turn {
        (&mut self.turn).await.unwrap_or(Turn::TakenOut) // one whose sender is gone was left by the run it was given to
    }

    /// Its message is in the history.
    pub fn kept(&self) {
        self.runs.change(|entries| {
            if let Some(going) = entries.going(&self.conversation) {
                going.message = None;
            }
        });
    }

    /// Whether it can be given messages as it goes: why not, if it can't.
    pub fn set_unsteerable(&self, why: Option<&'static str>) {
        self.runs.change(|entries| {
            if let Some(going) = entries.going(&self.conversation) {
                going.unsteerable = why;
            }
        });
    }

    /// What was said in the first message given to it that its agent has only just got.
    pub fn given(&self) -> Option<String> {
        let entries = self.runs.entries.lock().unwrap();
        let entry = entries.list.iter().find(|entry| entry.conversation == self.conversation && entry.place == Place::Given)?;
        entry.message.as_ref().map(|message| message.said.clone())
    }

    /// The first message given to it is in the history: it's the run's to answer.
    pub fn took(&self) {
        self.runs.change(|entries| {
            if let Some(entry) = entries.list.iter_mut().find(|entry| entry.conversation == self.conversation && entry.place == Place::Given) {
                entry.place = Place::Taken;
            }
        });
    }

    /// Answers the messages it took with [outcome]: whether one of them is to be answered aloud.
    pub fn answer(&self, outcome: &Outcome) -> bool {
        let mut entries = self.runs.entries.lock().unwrap();
        let taken = entries.list.iter_mut().filter(|entry| entry.conversation == self.conversation && entry.place == Place::Taken);
        taken.fold(false, |speak, entry| {
            entry.turn.take().map(|turn| turn.send(Turn::Answered(Box::new(outcome.clone()))));
            speak || entry.message.as_ref().is_some_and(|message| message.speak)
        })
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.runs.change(|entries| {
            let Some(at) = entries.list.iter().position(|entry| entry.id == self.id) else { return };
            if entries.list.remove(at).place == Place::Going {
                entries.advance(&self.conversation);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs() -> (Arc<Status>, Arc<Runs>) {
        let status = Arc::new(Status::new());
        (status.clone(), Runs::new(status))
    }

    #[test]
    fn lists_the_conversations_running_until_each_run_ends() {
        let (status, runs) = runs();
        let task = runs.start("t1", false);
        let command = runs.start("c1", true);
        assert_eq!(status.activity().running, ["c1", "t1"]);

        drop(task);
        assert_eq!(status.activity().running, ["c1"]);
        drop(command);
        assert!(status.activity().running.is_empty());
    }

    #[tokio::test]
    async fn a_run_not_shown_is_left_off_the_list_and_stops_by_its_own_stop() {
        let (status, runs) = runs();
        let stop = Arc::new(Notify::new());
        let hidden = runs.start_with("h1", false, false, stop.clone(), None);
        assert!(status.activity().running.is_empty());

        stop.notify_one();
        assert!(futures_util::FutureExt::now_or_never(hidden.stop.notified()).is_some());
    }

    #[tokio::test]
    async fn stops_only_the_runs_asked() {
        let (_, runs) = runs();
        let (task, command) = (runs.start("t1", false), runs.start("c1", true));
        let stopped = |run: &Run| futures_util::FutureExt::now_or_never(run.stop.notified()).is_some();

        runs.stop_commands();
        assert!(stopped(&command) && !stopped(&task));

        runs.stop_in("t1");
        assert!(stopped(&task));
    }

    fn say(runs: &Arc<Runs>, said: &str) -> Run {
        runs.start_with("c1", true, true, Arc::default(), Some(Message { said: said.into(), asked: format!("[typed] {said}"), speak: false }))
    }

    fn waiting(status: &Status) -> Vec<(String, bool)> {
        status.activity().waiting.into_iter().map(|waiting| (waiting.said, waiting.given)).collect()
    }

    fn turn(run: &mut Run) -> Option<Turn> {
        futures_util::FutureExt::now_or_never(run.turn())
    }

    // CHAT-38
    #[tokio::test]
    async fn runs_in_a_conversation_go_one_after_another_and_a_message_can_be_taken_out() {
        let (status, runs) = runs();
        let (mut a, mut b, mut c) = (say(&runs, "a"), say(&runs, "b"), say(&runs, "c"));
        let mut other = runs.start("c2", true);
        assert_eq!((turn(&mut a), turn(&mut b), turn(&mut other)), (Some(Turn::Go), None, Some(Turn::Go)));
        assert_eq!(waiting(&status), [("b".into(), false), ("c".into(), false)]);

        let id = status.activity().waiting[0].id;
        assert_eq!((runs.take_out(id), runs.take_out(id)), (Some("b".into()), None));
        assert_eq!((turn(&mut b), turn(&mut c)), (Some(Turn::TakenOut), None));

        drop((a, b));
        assert_eq!(turn(&mut c), Some(Turn::Go));
        assert_eq!(waiting(&status), [("c".into(), true)]); // shown till the history has it
        c.kept();
        assert_eq!((waiting(&status), status.activity().running), (vec![], vec!["c1".to_string(), "c2".into()]));
    }

    // CHAT-39
    #[tokio::test]
    async fn a_message_taken_by_the_run_is_answered_by_it_and_one_that_isnt_runs_next() {
        let (status, runs) = runs();
        let (mut a, mut b, mut c, mut d) = (say(&runs, "a"), say(&runs, "b"), say(&runs, "c"), say(&runs, "d"));
        turn(&mut a);
        let ids: Vec<u64> = status.activity().waiting.iter().map(|waiting| waiting.id).collect();

        assert_eq!((runs.steer(ids[2]), runs.steer(ids[1])), (Ok(()), Ok(())));
        assert_eq!((runs.steer(ids[1]), runs.steer(99)), (Ok(()), Err(Unsteered::Unknown)), "given already, and never there");
        assert_eq!(waiting(&status), [("d".into(), true), ("c".into(), true), ("b".into(), false)]);
        assert_eq!(runs.take_out(ids[2]), None); // it no longer waits
        assert_eq!(a.steering.take().as_deref(), Some("[typed] d"));
        assert_eq!(a.given().as_deref(), Some("d"));
        a.took();
        let outcome = Outcome::from(crate::agent::reply::plain("both"));
        a.answer(&outcome);
        drop(a);

        assert_eq!((turn(&mut d), turn(&mut c), turn(&mut b)), (Some(Turn::Answered(outcome.into())), Some(Turn::Go), None));
        drop(d);
        assert_eq!(waiting(&status), [("c".into(), true), ("b".into(), false)]);
    }

    // CHAT-39
    #[tokio::test]
    async fn a_run_that_cant_be_steered_is_given_nothing() {
        let (status, runs) = runs();
        let (a, _b) = (say(&runs, "a"), say(&runs, "b"));
        a.set_unsteerable(Some("no"));
        assert_eq!(status.activity().unsteerable["c1"], "no");

        assert!(matches!(runs.steer(status.activity().waiting[0].id), Err(Unsteered::Refused("no"))));

        assert_eq!(waiting(&status), [("b".into(), false)]);
        a.set_unsteerable(None);
        assert!(status.activity().unsteerable.is_empty());
    }

    // CHAT-38, CMD-4
    #[tokio::test]
    async fn stopping_in_a_conversation_leaves_those_waiting_which_stopping_commands_doesnt() {
        let (_, runs) = runs();
        let (a, b) = (say(&runs, "a"), say(&runs, "b"));
        let stopped = |run: &Run| futures_util::FutureExt::now_or_never(run.stop.notified()).is_some();

        runs.stop_in("c1");
        assert!(stopped(&a) && !stopped(&b));
        runs.stop_commands();
        assert!(stopped(&a) && stopped(&b));
    }

    #[tokio::test]
    async fn deleting_a_conversation_clears_its_line() {
        let (status, runs) = runs();
        let (_a, mut b) = (say(&runs, "a"), say(&runs, "b"));

        runs.clear("c1");

        assert_eq!((turn(&mut b), waiting(&status)), (Some(Turn::TakenOut), vec![]));
    }
}
