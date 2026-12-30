//! A kept reply as it's used in the chat or over the API: what's ticked and chosen in it, kept in the history.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use json_blocks::{Slot, saved};

use super::Services;
use crate::refs::Reply;

/// The replies drawn or being kept, by their exchanges.
#[derive(Default)]
pub struct Replies(Mutex<HashMap<i64, Weak<Reply>>>);

impl Replies {
    /// The reply [exchange], the same for as long as anything holds it, however often it's drawn.
    pub fn get(&self, exchange: i64) -> Arc<Reply> {
        let mut replies = self.0.lock().unwrap();
        if let Some(reply) = replies.get(&exchange).and_then(Weak::upgrade) {
            return reply;
        }
        replies.retain(|_, reply| reply.strong_count() > 0);
        let reply = Arc::default();
        replies.insert(exchange, Arc::downgrade(&reply));
        reply
    }
}

impl Services {
    /// Ticks the check (or card with one) at [path] in the reply [exchange] in [session] [done], in the history: the
    /// reply's details now.
    pub fn set_done(&self, session: &str, exchange: i64, path: &[usize], done: bool) -> Option<String> {
        self.change_reply(session, exchange, |details| Some((saved::set_done(details, path, done)?, ()))).map(|(now, ())| now)
    }

    /// Answers the choices at [path] in the reply [exchange] in [session] with [chosen], in the history:
    /// the reply's details now, and the answer to send as the user's command.
    pub fn choose(&self, session: &str, exchange: i64, path: &[usize], chosen: &[String]) -> Option<(String, String)> {
        self.change_reply(session, exchange, |details| saved::choose(details, path, chosen))
    }

    /// Has the slot at [path] in the reply [exchange] in [session] hold [slot], in the history: the reply's details
    /// now, or None if there's no slot there.
    pub fn refill(&self, session: &str, exchange: i64, path: &[usize], slot: Slot) -> Option<String> {
        self.change_reply(session, exchange, |details| {
            let held = saved::slot(details, path)?;
            Some((if held == slot { details.to_string() } else { saved::refill(details, path, slot)? }, ()))
        }).map(|(now, ())| now)
    }

    /// Keeps what's unsaved of the reply [exchange] in [session] in the history.
    pub fn keep_unsaved(&self, session: &str, exchange: i64) {
        self.change_reply(session, exchange, |_| None::<(String, ())>);
    }

    /// Changes the details of the reply [exchange] in [session], in the history, with what's unsaved of it put in
    /// first, which is kept even if [change] changes nothing: what [change] gives.
    fn change_reply<T>(&self, session: &str, exchange: i64, change: impl FnOnce(&str) -> Option<(String, T)>) -> Option<(String, T)> {
        let reply = self.replies.get(exchange);
        let (mut changed, mut written) = (None, None);
        let kept = self.history.change_details(session, exchange, |details| {
            let (write, refilled) = reply.write(details);
            changed = change(refilled.as_deref().unwrap_or(details));
            let now = changed.as_ref().map(|(details, _)| details.clone()).or(refilled);
            written = now.clone().map(|now| (write, now));
            now
        });
        if kept && let Some((write, details)) = written {
            reply.kept(write, details);
        }
        changed
    }
}
