//! What a run is given as it goes (CHAT-39): messages its harness passes on to the agent after the tools it's
//! running, before its next step.

use tokio::sync::watch;

#[derive(Default)]
struct State {
    given: Vec<String>,
    /// How many of them, from the first, the agent has.
    taken: usize,
    /// The run is over: it takes no more.
    closed: bool,
}

/// The messages given to one run, from when it starts till it has its reply.
#[derive(Default)]
pub struct Steering {
    state: watch::Sender<State>,
}

impl Steering {
    /// Gives the run [text], which it takes if it gets to it before it's done.
    pub fn give(&self, text: &str) {
        self.state.send_modify(|state| state.given.push(text.into()));
    }

    /// The [n]th message given, once there is one.
    pub async fn given(&self, n: usize) -> String {
        let mut state = self.state.subscribe();
        let state = state.wait_for(|state| state.given.len() > n).await.expect("it holds the sender");
        state.given[n].clone()
    }

    /// The first message given that the agent doesn't have yet, if there's one: it has it from here.
    pub fn take(&self) -> Option<String> {
        let mut text = None;
        self.state.send_if_modified(|state| {
            text = state.given.get(state.taken).cloned();
            state.taken += usize::from(text.is_some());
            text.is_some()
        });
        text
    }

    pub fn taken(&self) -> usize {
        self.state.borrow().taken
    }

    /// Whether the agent has the [n]th message, once that's certain: it has, or the run is over.
    pub async fn took(&self, n: usize) -> bool {
        let mut state = self.state.subscribe();
        let state = state.wait_for(|state| state.taken > n || state.closed).await.expect("it holds the sender");
        state.taken > n
    }

    /// [text] with the messages the agent has been given since it had [from], for a run that starts over.
    pub fn with_taken(&self, text: &str, from: usize) -> String {
        let state = self.state.borrow();
        std::iter::once(text).chain(state.given[from..state.taken].iter().map(String::as_str)).collect::<Vec<_>>().join("\n\n")
    }

    pub fn close(&self) {
        self.state.send_modify(|state| state.closed = true);
    }
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt;

    use super::*;

    // CHAT-39
    #[tokio::test]
    async fn messages_are_taken_once_each_in_the_order_given() {
        let steering = Steering::default();
        assert_eq!(steering.take(), None);
        assert!(steering.given(0).now_or_never().is_none());

        steering.give("a");
        steering.give("b");

        assert_eq!(steering.given(1).await, "b");
        assert_eq!((steering.take(), steering.taken()), (Some("a".into()), 1));
        assert_eq!(steering.with_taken("first", 0), "first\n\na");
        assert_eq!(steering.with_taken("again", 1), "again");
        assert!(steering.took(0).await);
        assert!(steering.took(1).now_or_never().is_none()); // it may yet

        steering.close();
        assert!(!steering.took(1).await);
    }
}
