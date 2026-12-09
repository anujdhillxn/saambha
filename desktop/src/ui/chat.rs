//! What the chat panel lists: the conversations by their first command, the current one as rows of
//! times, commands, the steps taken and replies, and how much of the model's context it fills.

use gtk::glib::DateTime;

use crate::agent::Context;
use crate::history::{Conversation, Entry};

const RUN_GAP_S: f64 = 600.0; // exchanges this close together share one time

#[derive(Debug, PartialEq)]
pub enum Row {
    When(String),
    Said(String),
    /// The steps taken on the way to the reply.
    Steps(Vec<String>),
    Reply(String),
    /// A reply's details, and when it was (to change them by).
    Details(String, f64),
}

/// When something was said, in [now]'s time zone: the time today, else the date too.
pub fn when(time: f64, now: &DateTime) -> String {
    let then = DateTime::from_unix_utc(time as i64)
        .and_then(|t| t.to_timezone(&now.timezone()))
        .expect("a time the server wrote");
    let format = if then.ymd() == now.ymd() { "%H:%M" } else { "%b %-d, %H:%M" };
    then.format(format).expect("a valid format").into()
}

/// A conversation's name in the list: what it started with.
pub fn title(conversation: &Conversation) -> String {
    conversation.entries.first().map(|entry| entry.said.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

/// How full the model's context is, as the bar under the command field shows it.
#[derive(Debug, PartialEq)]
pub struct Fill {
    /// The share of the window used, at most 1.
    pub share: f64,
    /// "roomy" under half of [auto_compact], "filling" up to it, "full" past it.
    pub level: &'static str,
    /// What it is in tokens, for hovering over the bar.
    pub tip: String,
}

/// [context] as the bar shows it, with the conversation compacted past [auto_compact] of the window.
pub fn fill(context: Context, auto_compact: f64) -> Fill {
    let share = context.used as f64 / context.window.max(1) as f64;
    let level = if share < auto_compact / 2.0 { "roomy" } else if share < auto_compact { "filling" } else { "full" };
    let tip = format!("Context: {} of {} tokens ({:.0}%). Compacted past {:.0}%, or click to compact now.",
                      tokens(context.used), tokens(context.window), share * 100.0, auto_compact * 100.0);
    Fill { share: share.min(1.0), level, tip }
}

/// [n] tokens, in K (1024, as context windows are counted) from 1024 on.
fn tokens(n: usize) -> String {
    if n < 1024 {
        return n.to_string();
    }
    let k = format!("{:.1}", n as f64 / 1024.0);
    format!("{}K", k.strip_suffix(".0").unwrap_or(&k))
}

/// The rows of a conversation's exchanges: a time starts each run.
pub fn rows(entries: &[Entry], now: &DateTime) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut last: Option<f64> = None;
    for entry in entries {
        if last.is_none_or(|last| entry.time - last >= RUN_GAP_S) {
            rows.push(Row::When(when(entry.time, now)));
        }
        if !entry.automatic {
            rows.push(Row::Said(entry.said.clone()));
        }
        if !entry.steps.is_empty() {
            rows.push(Row::Steps(entry.steps.clone()));
        }
        if !entry.reply.is_empty() { // a typed command's reply may only show, not say
            rows.push(Row::Reply(entry.reply.clone()));
        }
        if !entry.details.is_empty() {
            rows.push(Row::Details(entry.details.clone(), entry.time));
        }
        last = Some(entry.time);
    }
    rows
}

#[cfg(test)]
mod tests {
    use gtk::glib::TimeZone;

    use super::*;

    fn now() -> DateTime {
        DateTime::new(&TimeZone::utc(), 2026, 10, 10, 16, 5, 0.0).unwrap()
    }

    fn at(hour: i32, minute: i32, day: i32) -> f64 {
        DateTime::from_utc(2026, 10, day, hour, minute, 0.0).unwrap().to_unix() as f64
    }

    fn exchange(time: f64, said: &str, reply: &str) -> Entry {
        Entry::exchange(time, said, reply, "", "s1")
    }

    #[test]
    fn today_shows_the_time() {
        assert_eq!(when(at(15, 5, 10), &now()), "15:05");
    }

    #[test]
    fn earlier_days_show_the_date_too() {
        assert_eq!(when(at(16, 5, 9), &now()), "Oct 9, 16:05");
    }

    #[test]
    fn a_time_starts_each_run_of_exchanges() {
        let entries = [
            exchange(at(15, 5, 10), "play music", "Playing"),
            exchange(at(15, 6, 10), "louder", "Done"),
            exchange(at(16, 4, 10), "what time is it", "4:04"),
        ];

        assert_eq!(rows(&entries, &now()), [
            Row::When("15:05".into()), Row::Said("play music".into()), Row::Reply("Playing".into()),
            Row::Said("louder".into()), Row::Reply("Done".into()),
            Row::When("16:04".into()), Row::Said("what time is it".into()), Row::Reply("4:04".into()),
        ]);
    }

    #[test]
    fn details_follow_their_reply() {
        let entries = [Entry { details: "Merge adds a commit.".into(), ..exchange(at(15, 5, 10), "merge or rebase", "Merge keeps both.") }];

        assert_eq!(rows(&entries, &now()), [
            Row::When("15:05".into()), Row::Said("merge or rebase".into()), Row::Reply("Merge keeps both.".into()),
            Row::Details("Merge adds a commit.".into(), at(15, 5, 10)),
        ]);
    }

    #[test]
    fn the_steps_come_between_the_command_and_its_reply() {
        let entries = [Entry { steps: vec!["skill spotify".into()], ..exchange(at(15, 5, 10), "play music", "Playing") }];

        assert_eq!(rows(&entries, &now()), [
            Row::When("15:05".into()), Row::Said("play music".into()), Row::Steps(vec!["skill spotify".into()]), Row::Reply("Playing".into()),
        ]);
    }

    #[test]
    fn a_conversation_is_named_by_what_it_started_with() {
        let conversation = Conversation { session: "s1".into(), entries: vec![exchange(at(15, 1, 10), "play\n  some   music", "Playing"), exchange(at(15, 2, 10), "louder", "Done")] };

        assert_eq!(title(&conversation), "play some music");
    }

    #[test]
    fn the_context_used_of_the_window() {
        let level = |used| fill(Context { used, window: 16384 }, 0.75).level;
        assert_eq!([level(800), level(6000), level(8192), level(12288), level(20000)], ["roomy", "roomy", "filling", "full", "full"]);
        assert_eq!(fill(Context { used: 2268, window: 16384 }, 0.75).tip,
                   "Context: 2.2K of 16K tokens (14%). Compacted past 75%, or click to compact now.");
        assert_eq!(fill(Context { used: 20000, window: 16384 }, 0.75).share, 1.0);
    }

    #[test]
    fn what_saambha_sent_itself_shows_only_its_reply() {
        let entries = [
            Entry { automatic: true, ..exchange(at(15, 5, 10), "Run the job-search skill", "Two picks") },
            exchange(at(15, 6, 10), "tell me more", "DRW is a trading firm"),
        ];

        assert_eq!(rows(&entries, &now()), [
            Row::When("15:05".into()), Row::Reply("Two picks".into()),
            Row::Said("tell me more".into()), Row::Reply("DRW is a trading firm".into()),
        ]);
    }

    #[test]
    fn no_rows_yet() {
        assert_eq!(rows(&[], &now()), []);
    }
}
