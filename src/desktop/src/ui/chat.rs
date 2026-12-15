//! What the chat panel lists: the conversations by their first command, the current one as rows of
//! times, commands, the steps taken and replies, and how much of the model's context it fills.

use gtk::glib::DateTime;

use crate::agent::{Context, Usage};
use crate::agent::preferences::AutoCompact;
use crate::history::Entry;
use crate::ui::theme;

const RUN_GAP_S: f64 = 600.0; // exchanges this close together share one time

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    When(String),
    Said(String),
    /// The steps taken on the way to the reply, and what the run took.
    Steps(Vec<String>, Option<Usage>),
    Reply(String),
    /// A reply's details, and its exchange (to change them by).
    Details(String, i64),
}

/// When something was said, in [now]'s time zone: the time today, else the date too.
pub fn when(time: f64, now: &DateTime) -> String {
    let then = DateTime::from_unix_utc(time as i64)
        .and_then(|t| t.to_timezone(&now.timezone()))
        .expect("a time the server wrote");
    let format = if then.ymd() == now.ymd() { "%H:%M" } else { "%b %-d, %H:%M" };
    then.format(format).expect("a valid format").into()
}

/// A conversation's name in the list: the [title] the model gave it, else what the user started it
/// with, [first_said] (read only when there's no title).
pub fn title(title: &str, first_said: impl FnOnce() -> Option<String>) -> String {
    if !title.is_empty() {
        return title.to_string();
    }
    first_said().map(|said| said.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()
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
    let tip = format!("Context: {} of {} tokens ({:.0}%). Compacted past {:.0}% (drag the mark to change it), or click to compact now.",
                      tokens(context.used), tokens(context.window), share * 100.0, auto_compact * 100.0);
    Fill { share: share.min(1.0), level, tip }
}

/// A press on the context bar that took hold of its auto-compact mark: a click till it moves past the
/// drag threshold, then a drag of the mark.
#[derive(Debug, PartialEq)]
pub struct MarkPress {
    /// Where it was pressed, from the bar's left.
    start: f64,
    pub dragging: bool,
}

impl MarkPress {
    /// A press at [x] on a bar [width] wide with the mark at [mark] (a share of it), if it's on the mark.
    pub fn on(x: f64, width: f64, mark: f64) -> Option<MarkPress> {
        ((x - width * mark).abs() <= f64::from(theme::CONTEXT_MARK_REACH)).then_some(MarkPress { start: x, dragging: false })
    }

    /// Moved [dx] from where it was pressed ([past] the drag threshold or not): where the mark goes, once
    /// it's a drag.
    pub fn moved(&mut self, dx: f64, width: f64, past: bool) -> Option<f64> {
        self.dragging |= past;
        self.dragging.then(|| AutoCompact::clamp((self.start + dx) / width.max(1.0)))
    }
}

/// [n] tokens, in K (1024, as context windows are counted) from 1024 on.
fn tokens(n: usize) -> String {
    if n < 1024 {
        return n.to_string();
    }
    let k = format!("{:.1}", n as f64 / 1024.0);
    format!("{}K", k.strip_suffix(".0").unwrap_or(&k))
}

/// A run's price, to the cent, or below it to a tenth of one.
pub fn cost(usage: &Usage) -> String {
    match usage.cost_usd {
        c if c >= 0.01 => format!("${c:.2}"),
        c => format!("${c:.3}"),
    }
}

/// How long a run took: seconds to a tenth, or minutes and seconds.
pub fn duration(usage: &Usage) -> String {
    match usage.seconds {
        s if s < 60.0 => format!("{s:.1}s"),
        s => format!("{}m {}s", s as u64 / 60, s as u64 % 60),
    }
}

/// What a run took, line by line.
pub fn took(usage: &Usage) -> String {
    let count = |n: u64| tokens(n as usize);
    let turns = if usage.turns == 1 { "1 request".to_string() } else { format!("{} requests", usage.turns) };
    format!(
        "{} · {} · {turns}\nIn {} · out {}\nCache read {} · written {}",
        cost(usage), duration(usage), count(usage.input_tokens), count(usage.output_tokens),
        count(usage.cache_read_tokens), count(usage.cache_write_tokens),
    )
}

/// The rows of a conversation's exchanges, [entries], [earlier] the time of the one before them if
/// there's one: a time starts each run.
pub fn rows(entries: &[Entry], earlier: Option<f64>, now: &DateTime) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut last = earlier;
    for entry in entries {
        if last.is_none_or(|last| entry.time - last >= RUN_GAP_S) {
            rows.push(Row::When(when(entry.time, now)));
        }
        if !entry.automatic {
            rows.push(Row::Said(entry.said.clone()));
        }
        if !entry.steps.is_empty() || entry.usage.is_some() {
            rows.push(Row::Steps(entry.steps.clone(), entry.usage.clone()));
        }
        if !entry.reply.is_empty() { // a typed command's reply may only show, not say
            rows.push(Row::Reply(entry.reply.clone()));
        }
        if !entry.details.is_empty() {
            rows.push(Row::Details(entry.details.clone(), entry.id));
        }
        last = Some(entry.time);
    }
    rows
}

/// The rows of [entries], as rows() makes them, each with the exchange it's of.
pub fn tagged(entries: &[Entry], earlier: Option<f64>, now: &DateTime) -> Vec<(i64, Row)> {
    let mut last = earlier;
    entries.iter().flat_map(|entry| {
        let rows = rows(std::slice::from_ref(entry), last, now);
        last = Some(entry.time);
        rows.into_iter().map(|row| (entry.id, row))
    }).collect()
}

/// The part of the chat in view at the top: the row there (of [rows], each its top and height, down the
/// chat) and how far down it, as a share of its height, the view starts, scrolled to [value]. None
/// without rows.
pub fn anchor(rows: &[(f64, f64)], value: f64) -> Option<(usize, f64)> {
    let at = rows.iter().position(|&(top, height)| top + height > value).or(rows.len().checked_sub(1))?;
    let (top, height) = rows[at];
    Some((at, if height > 0.0 { ((value - top) / height).clamp(0.0, 1.0) } else { 0.0 }))
}

/// Where to scroll the chat, its rows now [rows], to have the [anchor] part of it at the top again.
pub fn anchored(rows: &[(f64, f64)], (at, share): (usize, f64)) -> f64 {
    rows.get(at).or(rows.last()).map_or(0.0, |&(top, height)| top + share * height)
}

#[cfg(test)]
mod tests {
    use gtk::glib::TimeZone;

    #[test]
    fn the_view_is_anchored_to_the_row_at_its_top() {
        let rows = [(0.0, 100.0), (100.0, 200.0), (300.0, 50.0)];
        assert_eq!(super::anchor(&rows, 150.0), Some((1, 0.25)));
        assert_eq!(super::anchor(&rows, 0.0), Some((0, 0.0)));
        assert_eq!(super::anchor(&[], 10.0), None);
    }

    #[test]
    fn rewrapped_rows_keep_the_same_part_in_view() {
        // narrower rows (a wider window): the second row now starts at 60 and is 120 tall
        let rewrapped = [(0.0, 60.0), (60.0, 120.0), (180.0, 30.0)];
        assert_eq!(super::anchored(&rewrapped, (1, 0.25)), 90.0);
    }

    use super::*;

    fn now() -> DateTime {
        DateTime::new(&TimeZone::utc(), 2026, 10, 10, 16, 5, 0.0).unwrap()
    }

    fn at(hour: i32, minute: i32, day: i32) -> f64 {
        DateTime::from_utc(2026, 10, day, hour, minute, 0.0).unwrap().to_unix() as f64
    }

    fn exchange(time: f64, said: &str, reply: &str) -> Entry {
        Entry { id: 7, ..Entry::exchange(time, said, reply, "", "s1") }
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

        assert_eq!(rows(&entries, None, &now()), [
            Row::When("15:05".into()), Row::Said("play music".into()), Row::Reply("Playing".into()),
            Row::Said("louder".into()), Row::Reply("Done".into()),
            Row::When("16:04".into()), Row::Said("what time is it".into()), Row::Reply("4:04".into()),
        ]);
    }

    #[test]
    fn details_follow_their_reply() {
        let details = r#"{"type":"text","text":"Merge adds a commit."}"#;
        let entries = [Entry { details: details.into(), ..exchange(at(15, 5, 10), "merge or rebase", "Merge keeps both.") }];

        assert_eq!(rows(&entries, None, &now()), [
            Row::When("15:05".into()), Row::Said("merge or rebase".into()), Row::Reply("Merge keeps both.".into()),
            Row::Details(details.into(), 7),
        ]);
    }

    #[test]
    fn the_steps_come_between_the_command_and_its_reply() {
        let entries = [Entry { steps: vec!["skill spotify".into()], ..exchange(at(15, 5, 10), "play music", "Playing") }];

        assert_eq!(rows(&entries, None, &now()), [
            Row::When("15:05".into()), Row::Said("play music".into()), Row::Steps(vec!["skill spotify".into()], None), Row::Reply("Playing".into()),
        ]);
    }

    #[test]
    fn a_run_costs_to_the_cent_or_a_tenth_of_one() {
        assert_eq!(cost(&Usage { cost_usd: 0.1234, ..Usage::default() }), "$0.12");
        assert_eq!(cost(&Usage { cost_usd: 0.0042, ..Usage::default() }), "$0.004");
    }

    #[test]
    fn a_run_lasts_seconds_or_minutes() {
        assert_eq!(duration(&Usage { seconds: 4.26, ..Usage::default() }), "4.3s");
        assert_eq!(duration(&Usage { seconds: 125.0, ..Usage::default() }), "2m 5s");
    }

    #[test]
    fn what_a_run_took() {
        let usage = Usage { cost_usd: 0.05, seconds: 4.26, turns: 3, input_tokens: 12, output_tokens: 900, cache_read_tokens: 30_720, cache_write_tokens: 2048 };
        assert_eq!(took(&usage), "$0.05 · 4.3s · 3 requests\nIn 12 · out 900\nCache read 30K · written 2K");
    }

    #[test]
    fn a_run_with_only_its_usage_still_shows_it() {
        let usage = Usage { cost_usd: 0.01, ..Usage::default() };
        let entries = [Entry { usage: Some(usage.clone()), ..exchange(at(15, 5, 10), "hi", "Hi") }];
        assert_eq!(rows(&entries, None, &now())[2], Row::Steps(Vec::new(), Some(usage)));
    }

    #[test]
    fn a_conversation_is_named_by_what_it_started_with() {
        assert_eq!(title("", || Some("play\n  some   music".into())), "play some music");
    }

    #[test]
    fn a_conversation_is_named_by_its_title_once_it_has_one() {
        assert_eq!(title("Turning it up", || unreachable!("the first exchange isn't read")), "Turning it up");
    }

    #[test]
    fn a_page_starts_with_a_time_only_past_the_gap_from_the_exchange_before() {
        let entries = [exchange(at(15, 5, 10), "louder", "Done")];

        assert_eq!(rows(&entries, Some(at(15, 0, 10)), &now())[0], Row::Said("louder".into()));
        assert_eq!(rows(&entries, Some(at(14, 0, 10)), &now())[0], Row::When("15:05".into()));
    }

    #[test]
    fn the_context_used_of_the_window() {
        let level = |used| fill(Context { used, window: 16384 }, 0.75).level;
        assert_eq!([level(800), level(6000), level(8192), level(12288), level(20000)], ["roomy", "roomy", "filling", "full", "full"]);
        assert_eq!(fill(Context { used: 2268, window: 16384 }, 0.75).tip,
                   "Context: 2.2K of 16K tokens (14%). Compacted past 75% (drag the mark to change it), or click to compact now.");
        assert_eq!(fill(Context { used: 20000, window: 16384 }, 0.75).share, 1.0);
    }

    #[test]
    fn the_level_and_tip_follow_the_auto_compact_mark() {
        let context = Context { used: 6000, window: 16384 };
        assert_eq!((fill(context, 0.75).level, fill(context, 0.5).level, fill(context, 0.3).level), ("roomy", "filling", "full"));
        assert!(fill(context, 0.3).tip.contains("Compacted past 30%"), "{}", fill(context, 0.3).tip);
    }

    #[test]
    fn only_a_press_on_the_mark_takes_hold_of_it() {
        assert!(MarkPress::on(75.0, 100.0, 0.75).is_some());
        assert!(MarkPress::on(75.0 + f64::from(theme::CONTEXT_MARK_REACH), 100.0, 0.75).is_some());
        assert_eq!(MarkPress::on(40.0, 100.0, 0.75), None);
    }

    #[test]
    fn a_press_on_the_mark_is_a_click_till_it_moves_past_the_threshold() {
        let mut press = MarkPress::on(75.0, 100.0, 0.75).unwrap();
        assert_eq!(press.moved(2.0, 100.0, false), None);
        assert!(!press.dragging, "a click compacts");

        assert_eq!(press.moved(-25.0, 100.0, true), Some(0.5));
        assert_eq!(press.moved(-1.0, 100.0, false), Some(0.74), "once a drag, always a drag");
        assert!(press.dragging);
    }

    #[test]
    fn the_mark_is_dragged_no_further_than_10_and_95_percent() {
        let mut press = MarkPress::on(75.0, 100.0, 0.75).unwrap();
        assert_eq!(press.moved(-100.0, 100.0, true), Some(0.10));
        assert_eq!(press.moved(100.0, 100.0, true), Some(0.95));
    }

    #[test]
    fn what_saambha_sent_itself_shows_only_its_reply() {
        let entries = [
            Entry { automatic: true, ..exchange(at(15, 5, 10), "Run the job-search skill", "Two picks") },
            exchange(at(15, 6, 10), "tell me more", "DRW is a trading firm"),
        ];

        assert_eq!(rows(&entries, None, &now()), [
            Row::When("15:05".into()), Row::Reply("Two picks".into()),
            Row::Said("tell me more".into()), Row::Reply("DRW is a trading firm".into()),
        ]);
    }

    #[test]
    fn tagged_rows_are_the_rows_each_with_its_exchange() {
        let entries = [Entry { id: 1, ..exchange(at(15, 5, 10), "a", "A") }, Entry { id: 2, ..exchange(at(15, 6, 10), "b", "B") }];

        let tagged = tagged(&entries, None, &now());

        assert_eq!(tagged.iter().map(|(_, row)| row.clone()).collect::<Vec<_>>(), rows(&entries, None, &now()));
        assert_eq!(tagged.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [1, 1, 1, 2, 2]);
    }

    #[test]
    fn no_rows_yet() {
        assert_eq!(rows(&[], None, &now()), []);
    }
}
