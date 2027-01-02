//! When a scheduled task runs (TASK-8): a cron expression in local time, or an interval.

use std::str::FromStr;

/// The slots of a cron expression are looked for this far ahead: 29 February can be eight years away.
const FURTHEST_DAYS: i64 = 8 * 366;
const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

#[derive(Debug, PartialEq)]
pub enum Schedule {
    Cron(Cron),
    /// Every so many seconds.
    Every(u64),
}

/// The values each field allows, a bit for each.
#[derive(Debug, PartialEq)]
pub struct Cron {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    /// Whether a day need only be one of [days] or one of [weekdays], as cron has it when both are restricted.
    either_day: bool,
}

/// A moment on the wall clock.
struct Local {
    minute: i64,
    hour: i64,
    day: i64,
    /// From 1.
    month: i64,
    /// From 0, Sunday.
    weekday: i64,
}

impl Schedule {
    pub fn parse(text: &str) -> Result<Schedule, String> {
        let text = text.trim();
        if let Some(interval) = text.strip_prefix("@every ") {
            return every(interval.trim()).and_then(|(count, unit)| count.checked_mul(unit)).map(Schedule::Every)
                .ok_or_else(|| format!("{text:?} isn't an interval: use @every <N><s|m|h>, of at least 1s"));
        }
        let fields: Vec<&str> = expanded(text).split_whitespace().collect();
        let [minutes, hours, days, months, weekdays] = fields[..] else {
            return Err(format!("{text:?} isn't a schedule: use minute, hour, day of month, month and day of week, or @hourly, @daily, @weekly or @every <N><s|m|h>"));
        };
        let read = |what: &str, field: &str, from: u32, to: u32, names: &[&str]| {
            allowed(field, from, to, names).ok_or_else(|| format!("{field:?} isn't {what} in the schedule {text:?}"))
        };
        let weekday = read("a day of the week", weekdays, 0, 7, &WEEKDAYS)?;
        Ok(Schedule::Cron(Cron {
            minutes: read("a minute", minutes, 0, 59, &[])?,
            hours: read("an hour", hours, 0, 23, &[])?,
            days: read("a day of the month", days, 1, 31, &[])?,
            months: read("a month", months, 1, 12, &MONTHS)?,
            weekdays: weekday | weekday >> 7, // 7 is Sunday too
            either_day: !days.starts_with('*') && !weekdays.starts_with('*'),
        }))
    }

    /// The first slot after [now], in Unix seconds, if one ever comes (30 February doesn't): an interval's are
    /// counted from [from], no later than [now].
    pub fn next(&self, from: f64, now: f64) -> Option<f64> {
        match self {
            Schedule::Every(seconds) => {
                let seconds = *seconds as f64;
                Some(from + (((now - from) / seconds).floor() + 1.0) * seconds)
            }
            Schedule::Cron(cron) => cron.next(now as i64, local).map(|slot| slot as f64),
        }
    }
}

impl Cron {
    /// The first minute after [now] whose [local] time matches: a time the clocks skip doesn't come.
    fn next(&self, now: i64, local: impl Fn(i64) -> Local) -> Option<i64> {
        let has = |field: u64, value: i64| field >> value & 1 == 1;
        let mut at = now - now.rem_euclid(MINUTE) + MINUTE;
        while at < now + FURTHEST_DAYS * 24 * HOUR {
            let time = local(at);
            let (day, weekday) = (has(self.days, time.day), has(self.weekdays, time.weekday));
            let on_day = has(self.months, time.month) && if self.either_day { day || weekday } else { day && weekday };
            if !on_day || !has(self.hours, time.hour) {
                at += HOUR - time.minute * MINUTE;
            } else if has(self.minutes, time.minute) {
                return Some(at);
            } else {
                at += MINUTE;
            }
        }
        None
    }
}

fn local(at: i64) -> Local {
    // SAFETY: a tm is plain numbers and a pointer that may be null, and localtime_r only writes to the one it's given.
    let time = unsafe {
        let mut time: libc::tm = std::mem::zeroed();
        libc::localtime_r(&at, &mut time);
        time
    };
    Local { minute: time.tm_min.into(), hour: time.tm_hour.into(), day: time.tm_mday.into(), month: i64::from(time.tm_mon) + 1, weekday: time.tm_wday.into() }
}

/// The five fields a shorthand stands for.
fn expanded(text: &str) -> &str {
    match text {
        "@hourly" => "0 * * * *",
        "@daily" => "0 0 * * *",
        "@weekly" => "0 0 * * 0",
        fields => fields,
    }
}

/// The interval "10m": how many, and of how many seconds each.
fn every(interval: &str) -> Option<(u64, u64)> {
    let unit = match interval.chars().last()? {
        's' => 1,
        'm' => MINUTE as u64,
        'h' => HOUR as u64,
        _ => return None,
    };
    let count = number(&interval[..interval.len() - 1])?;
    (count > 0).then_some((count, unit))
}

fn number<T: FromStr>(text: &str) -> Option<T> {
    text.chars().all(|c| c.is_ascii_digit()).then(|| text.parse().ok())?
}

/// The values from [from] to [to] that [field] allows, a bit for each: the [names] are those from the first on.
fn allowed(field: &str, from: u32, to: u32, names: &[&str]) -> Option<u64> {
    let value = |text: &str| {
        let named = names.iter().position(|name| name.eq_ignore_ascii_case(text)).map(|at| at as u32 + from);
        named.or_else(|| number(text)).filter(|value| (from..=to).contains(value))
    };
    field.split(',').try_fold(0, |allowed, item| {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => (range, Some(number(step).filter(|step| *step > 0)?)),
            None => (item, None),
        };
        let (first, last) = match range.split_once('-') {
            Some((first, last)) => (value(first)?, value(last)?),
            None if range == "*" => (from, to),
            None if step.is_none() => (value(range)?, value(range)?),
            None => return None,
        };
        (first <= last).then(|| (first..=last).step_by(step.unwrap_or(1) as usize).fold(allowed, |allowed, value| allowed | 1 << value))
    })
}

/// [schedule] for people, where it's a common one: "*/10 * * * *" is "Every 10 minutes".
pub fn words(schedule: &str) -> String {
    let schedule = schedule.trim();
    let each = |count: u64, unit: &str| if count == 1 { format!("Every {unit}") } else { format!("Every {count} {unit}s") };
    if let Some((count, unit)) = schedule.strip_prefix("@every ").and_then(|interval| every(interval.trim())) {
        return each(count, match unit { 1 => "second", 60 => "minute", _ => "hour" });
    }
    // A step that doesn't divide the hour, or the day, starts over in the middle of one.
    let step = |field: &str, of: u32| field.strip_prefix("*/").and_then(number).filter(|step| of.is_multiple_of(*step)).map(u64::from);
    let common = match expanded(schedule).split_whitespace().collect::<Vec<_>>()[..] {
        ["*", "*", "*", "*", "*"] => Some(each(1, "minute")),
        ["0", "*", "*", "*", "*"] => Some("Hourly".into()),
        [minutes, "*", "*", "*", "*"] => step(minutes, 60).map(|step| each(step, "minute")),
        ["0", hours, "*", "*", "*"] if hours.starts_with('*') => step(hours, 24).map(|step| each(step, "hour")),
        [minute, hour, "*", "*", "*"] => number::<u32>(minute).zip(number::<u32>(hour)).map(|(minute, hour)| format!("Daily at {hour:02}:{minute:02}")),
        _ => None,
    };
    common.unwrap_or_else(|| schedule.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 24 * HOUR;
    /// Midnight of Thursday 1 January 2026.
    const NEW_YEAR: i64 = 1_767_225_600;

    /// The time where clocks are [offset] seconds ahead of UTC at a moment.
    fn zone(offset: impl Fn(i64) -> i64) -> impl Fn(i64) -> Local {
        move |at| {
            let at = at + offset(at);
            let days = at.div_euclid(DAY);
            // Howard Hinnant's civil_from_days, for years from 1970.
            let shifted = days + 719_468;
            let of_era = shifted % 146_097;
            let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
            let of_year = of_era - (365 * year + year / 4 - year / 100);
            let month = (5 * of_year + 2) / 153;
            Local {
                minute: at.rem_euclid(HOUR) / MINUTE, hour: at.rem_euclid(DAY) / HOUR,
                day: of_year - (153 * month + 2) / 5 + 1, month: if month < 10 { month + 3 } else { month - 9 }, weekday: (days + 4) % 7,
            }
        }
    }

    fn cron(text: &str) -> Cron {
        match Schedule::parse(text) {
            Ok(Schedule::Cron(cron)) => cron,
            other => panic!("{text}: {other:?}"),
        }
    }

    /// The first [n] slots of [text] from the new year, as days since and the time.
    fn slots(text: &str, n: usize) -> Vec<(i64, i64, i64)> {
        let (cron, mut at) = (cron(text), NEW_YEAR - 1);
        (0..n).map(|_| {
            at = cron.next(at, zone(|_| 0)).unwrap();
            ((at - NEW_YEAR) / DAY, (at - NEW_YEAR) % DAY / HOUR, (at - NEW_YEAR) % HOUR / MINUTE)
        }).collect()
    }

    // TASK-8
    #[test]
    fn cron_expressions_give_their_slots() {
        for (text, expected) in [
            ("30 9 * * *", vec![(0, 9, 30), (1, 9, 30)]),
            ("*/25 * * * *", vec![(0, 0, 0), (0, 0, 25), (0, 0, 50), (0, 1, 0)]),
            ("0 8-18/5 * * *", vec![(0, 8, 0), (0, 13, 0), (0, 18, 0), (1, 8, 0)]),
            ("5,10 0 * * mon-WED", vec![(4, 0, 5), (4, 0, 10), (5, 0, 5)]),
            ("0 0 * * 0", vec![(3, 0, 0), (10, 0, 0)]),
            ("0 0 * * 7", vec![(3, 0, 0), (10, 0, 0)]),
            ("0 0 * * 5-7", vec![(1, 0, 0), (2, 0, 0), (3, 0, 0), (8, 0, 0)]),
            ("0 0 1 feb,mar *", vec![(31, 0, 0), (59, 0, 0)]),
            ("0 0 10 * sat", vec![(2, 0, 0), (9, 0, 0), (16, 0, 0)]), // the 10th is a Saturday, and either will do
            ("0 0 29 2 *", vec![(789, 0, 0)]),
            ("@hourly", vec![(0, 0, 0), (0, 1, 0)]),
            ("@daily", vec![(0, 0, 0), (1, 0, 0)]),
            ("@weekly", vec![(3, 0, 0), (10, 0, 0)]),
        ] {
            assert_eq!(slots(text, expected.len()), expected, "{text}");
        }
    }

    // TASK-8
    #[test]
    fn slots_follow_the_wall_clock_as_it_changes() {
        let change = NEW_YEAR + 2 * HOUR; // when the clocks change
        let forward = || zone(move |at| if at < change { 0 } else { HOUR });
        let back = || zone(move |at| if at < change { 0 } else { -HOUR });

        assert_eq!(cron("0 9 * * *").next(NEW_YEAR, forward()), Some(NEW_YEAR + 8 * HOUR));
        assert_eq!(cron("0 9 * * *").next(NEW_YEAR, back()), Some(NEW_YEAR + 10 * HOUR));
        assert_eq!(cron("*/30 * * * *").next(change - MINUTE, back()), Some(change), "it goes on through the hour that's repeated");
    }

    // TASK-8
    #[test]
    fn intervals_keep_their_pace_and_slots_are_in_local_time() {
        for (text, seconds) in [("@every 1s", 1.0), ("@every 10m", 600.0), ("@every 2h", 7200.0)] {
            assert_eq!(Schedule::parse(text).unwrap().next(1000.5, 1000.5), Some(1000.5 + seconds), "{text}");
        }
        for (now, next) in [(1599.0, 1600.0), (1600.0, 2200.0), (5000.0, 5200.0)] {
            assert_eq!(Schedule::parse("@every 10m").unwrap().next(1000.0, now), Some(next), "{now}");
        }
        let slot = Schedule::parse("15 13 * * *").unwrap().next(NEW_YEAR as f64, NEW_YEAR as f64).unwrap();
        let time = local(slot as i64);
        assert_eq!((time.hour, time.minute), (13, 15));
    }

    // TASK-8
    #[test]
    fn intervals_go_up_to_what_64_bits_of_seconds_hold() {
        for (text, seconds) in [("@every 4294967296s", 1 << 32), ("@every 4294967296m", 60 << 32), ("@every 18446744073709551615s", u64::MAX),
                                ("@every 307445734561825860m", u64::MAX - 15), ("@every 5124095576030431h", u64::MAX - 15)] {
            assert_eq!(Schedule::parse(text), Ok(Schedule::Every(seconds)), "{text}");
        }
        for text in ["@every 18446744073709551616s", "@every 307445734561825861m", "@every 5124095576030432h"] {
            assert!(Schedule::parse(text).is_err(), "{text:?} is taken");
        }
        assert_eq!(words("@every 4294967296s"), "Every 4294967296 seconds");
    }

    // TASK-8
    #[test]
    fn wrong_schedules_are_refused() {
        for text in ["", "* * * *", "* * * * * *", "60 * * * *", "4294967296 * * * *", "*/4294967296 * * * *", "* 24 * * *", "* * 0 * *", "* * 32 * *", "* * * 13 *", "* * * * 8", "*/0 * * * *", "5/10 * * * *",
                     "9-5 * * * *", "1, * * * *", "+5 * * * *", "-5 * * * *", "a * * * *", "* * * mon *", "@yearly", "@every", "@every 5", "@every 0s", "@every -1s", "@every 5d", "@every é",
                     "@every 1.5h"] {
            assert!(Schedule::parse(text).is_err(), "{text:?} is taken");
        }
        assert_eq!(cron("0 0 30 2 *").next(NEW_YEAR, zone(|_| 0)), None);
    }

    // TASK-8
    #[test]
    fn common_schedules_read_as_words() {
        for (text, expected) in [
            ("*/10 * * * *", "Every 10 minutes"), ("* * * * *", "Every minute"), ("0 */2 * * *", "Every 2 hours"), ("0 * * * *", "Hourly"), ("@hourly", "Hourly"),
            ("5 13 * * *", "Daily at 13:05"), ("@daily", "Daily at 00:00"), ("@every 30s", "Every 30 seconds"), ("@every 5m", "Every 5 minutes"), ("@every 3h", "Every 3 hours"),
            ("@every 1h", "Every hour"), ("*/7 * * * *", "*/7 * * * *"), ("0 9 * * mon", "0 9 * * mon"), ("@weekly", "@weekly"),
        ] {
            assert_eq!(words(text), expected, "{text}");
        }
    }
}
