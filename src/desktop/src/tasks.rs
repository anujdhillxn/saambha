//! Tasks: commands run on a schedule, each run in a new conversation of its own, listed in the chat's
//! Tasks section.
//!
//! A task <name> is a systemd user timer, saambha-task-<name>.timer, whose service runs
//! `saambha command run --task <name> [--agent <agent>] <command>`. Its run conversations are kept in <dir>/<name>.session (one per line,
//! oldest first), and it runs with an agent of its own, made for what its run picks, so it doesn't wait
//! for the conversation open in the chat.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gtk::glib;

use crate::agent::Assistant;
use crate::agent::preferences::Picks;

/// The timers that run tasks.
pub trait Timers: Send + Sync {
    /// Each task with a timer, and whether the timer is on.
    fn list(&self) -> Vec<(String, bool)>;
    /// Turns [name]'s timer on or off.
    fn set(&self, name: &str, on: bool) -> Result<(), String>;
    /// Runs [name] now, off its schedule.
    fn run(&self, _name: &str) -> Result<(), String> {
        Err("no timer to run".into())
    }
    /// What [name] is for, when it runs, and what it runs.
    fn about(&self, _name: &str) -> About {
        About::default()
    }
}

/// A task's description, schedule (e.g. "Every 10 minutes") and command, as its timer has them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub description: String,
    pub schedule: String,
    pub command: String,
}

/// A task, for the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub name: String,
    /// Whether its timer is on; None if it has none (it was only run by hand).
    pub on: Option<bool>,
    /// Its run conversations, oldest first.
    pub runs: Vec<String>,
    pub running: bool,
    pub about: About,
}

/// An agent that runs with these picks.
pub type MakeAssistant = Box<dyn Fn(&Picks) -> Result<Arc<dyn Assistant>, String> + Send + Sync>;

type Made = (Picks, Arc<dyn Assistant>);

pub struct Tasks {
    dir: PathBuf,
    make: MakeAssistant,
    /// Each task's agent, and what it runs with.
    agents: Mutex<HashMap<String, Made>>,
    /// Serialises updates to `<name>.session` when runs overlap.
    writing: Mutex<()>,
    timers: Box<dyn Timers>,
}

/// Whether [name] can name a task: lowercase letters, digits and dashes.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl Tasks {
    pub fn new(dir: PathBuf, make: MakeAssistant, timers: Box<dyn Timers>) -> Tasks {
        Tasks { dir, make, agents: Mutex::default(), writing: Mutex::default(), timers }
    }

    /// [name]'s agent, running with [picks]: made anew when they change.
    pub fn agent(&self, name: &str, picks: &Picks) -> Result<Arc<dyn Assistant>, String> {
        let mut agents = self.agents.lock().unwrap();
        if let Some((made_with, agent)) = agents.get(name) && made_with == picks {
            return Ok(agent.clone());
        }
        let agent = (self.make)(picks)?;
        agents.insert(name.to_string(), (picks.clone(), agent.clone()));
        Ok(agent)
    }

    /// Checks [name] can name a task.
    pub fn check(name: &str) -> Result<(), String> {
        if valid_name(name) { Ok(()) } else { Err(format!("{name:?} isn't a task name: use lowercase letters, digits and dashes")) }
    }

    /// [name]'s run conversations, oldest first.
    pub fn runs(&self, name: &str) -> Vec<String> {
        let Ok(text) = std::fs::read_to_string(self.file(name)) else { return Vec::new() };
        let mut runs = Vec::new();
        for line in text.lines().map(str::trim).filter(|id| !id.is_empty()) {
            if !runs.iter().any(|existing| existing == line) {
                runs.push(line.to_string());
            }
        }
        runs
    }

    /// Records [conversation] as a run of [name].
    pub fn record(&self, name: &str, conversation: &str) {
        let _guard = self.writing.lock().unwrap();
        let mut runs = self.runs(name);
        if !runs.iter().any(|existing| existing == conversation) {
            runs.push(conversation.to_string());
        }
        let content = format!("{}\n", runs.join("\n"));
        if let Err(e) = std::fs::create_dir_all(&self.dir).and_then(|()| std::fs::write(self.file(name), content)) {
            log::error!("Can't keep task {name}'s run conversation: {e}");
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.session"))
    }

    /// The tasks, by name: those with timers and those that have run.
    pub fn list(&self) -> Vec<Task> {
        let mut on: HashMap<String, bool> = self.timers.list().into_iter().collect();
        let mut names: Vec<String> = std::fs::read_dir(&self.dir).into_iter().flatten().flatten()
            .filter_map(|file| file.file_name().to_str()?.strip_suffix(".session").map(String::from))
            .chain(on.keys().cloned())
            .collect();
        names.sort();
        names.dedup();
        let agents = self.agents.lock().unwrap();
        names.into_iter().map(|name| Task {
            on: on.remove(&name),
            runs: self.runs(&name),
            running: agents.get(&name).is_some_and(|(_, agent)| agent.busy()),
            about: self.timers.about(&name),
            name,
        }).collect()
    }

    pub fn set_on(&self, name: &str, on: bool) -> Result<(), String> {
        self.timers.set(name, on)
    }

    pub fn run_now(&self, name: &str) -> Result<(), String> {
        self.timers.run(name)
    }
}

/// The timers, as systemd user units named <prefix><name>.timer, their files in [units].
pub struct Systemd {
    pub prefix: String,
    pub units: PathBuf,
}

/// The value of [key]= in a unit file's [text].
fn unit_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| line.trim().strip_prefix(key)?.trim_start().strip_prefix('=')).map(str::trim)
}

/// What the command line [runs] asks Saambha as the task [name], if that's what it does.
fn asked(runs: &str, name: &str) -> Option<String> {
    let words: Vec<String> = glib::shell_parse_argv(runs).ok()?.iter().map(|word| word.to_string_lossy().into_owned()).collect();
    let after = words.windows(2).position(|pair| pair == ["command", "run"])? + 2;
    let run = crate::cli::run(&words[after..]).ok()?;
    (run.body["task"] == name).then(|| run.body["text"].as_str().map(String::from)).flatten()
}

/// A timer's OnCalendar= for people: "*:0/10" is "Every 10 minutes", "*-*-* 13:00" "Daily at 13:00".
pub fn schedule(calendar: &str) -> String {
    if let Some(minutes) = calendar.strip_prefix("*:0/").or_else(|| calendar.strip_prefix("*:*/")) {
        return format!("Every {minutes} minutes");
    }
    if calendar == "hourly" || calendar == "*:00" || calendar == "*:0" {
        return "Hourly".into();
    }
    if let Some(time) = calendar.strip_prefix("*-*-* ") {
        return format!("Daily at {time}");
    }
    calendar.to_string()
}

impl Timers for Systemd {
    /// From the unit files rather than systemctl, as the chat lists the tasks each time it changes: a
    /// timer is on when enabled, a link to it in a target's .wants folder.
    fn list(&self) -> Vec<(String, bool)> {
        let wants: Vec<PathBuf> = std::fs::read_dir(&self.units).into_iter().flatten().flatten().map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "wants")).collect();
        let mut timers: Vec<(String, bool)> = std::fs::read_dir(&self.units).into_iter().flatten().flatten().filter_map(|entry| {
            let unit = entry.file_name().to_str()?.to_string();
            let name = unit.strip_prefix(self.prefix.as_str())?.strip_suffix(".timer")?.to_string();
            Some((name, wants.iter().any(|dir| dir.join(&unit).exists())))
        }).collect();
        timers.sort();
        timers
    }

    fn run(&self, name: &str) -> Result<(), String> {
        // --no-block: it runs as long as it takes, not while we wait
        let status = std::process::Command::new("systemctl")
            .args(["--user", "start", "--no-block", &format!("{}{name}.service", self.prefix)])
            .status().map_err(|e| e.to_string())?;
        status.success().then_some(()).ok_or_else(|| format!("systemctl failed: {status}"))
    }

    fn about(&self, name: &str) -> About {
        let read = |kind| std::fs::read_to_string(self.units.join(format!("{}{name}.{kind}", self.prefix))).unwrap_or_default();
        let (timer, service) = (read("timer"), read("service"));
        let runs = unit_value(&service, "ExecStart").unwrap_or_default();
        About {
            description: unit_value(&service, "Description").unwrap_or_default().to_string(),
            schedule: unit_value(&timer, "OnCalendar").map(schedule).unwrap_or_default(),
            // what it asks Saambha, else the whole command (e.g. a script that runs it)
            command: asked(runs, name).unwrap_or_else(|| runs.to_string()),
        }
    }

    fn set(&self, name: &str, on: bool) -> Result<(), String> {
        let status = std::process::Command::new("systemctl")
            .args(["--user", if on { "enable" } else { "disable" }, "--now", &format!("{}{name}.timer", self.prefix)])
            .status().map_err(|e| e.to_string())?;
        status.success().then_some(()).ok_or_else(|| format!("systemctl failed: {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeTimers(Vec<(String, bool)>);

    impl Timers for FakeTimers {
        fn list(&self) -> Vec<(String, bool)> {
            self.0.clone()
        }

        fn set(&self, _: &str, _: bool) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn tasks_are_those_with_timers_and_those_that_ran() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("job-search.session"), "sess-1\nsess-3\n").unwrap();
        std::fs::write(dir.path().join("by-hand.session"), "sess-2").unwrap();
        let tasks = Tasks::new(dir.path().into(), Box::new(|_| Err("unused".into())),
                               Box::new(FakeTimers(vec![("job-search".into(), true), ("paused".into(), false)])));

        let list = tasks.list();

        let names: Vec<_> = list.iter().map(|t| (t.name.as_str(), t.on, t.runs.clone())).collect();
        assert_eq!(names, [
            ("by-hand", None, vec!["sess-2".to_string()]),
            ("job-search", Some(true), vec!["sess-1".to_string(), "sess-3".to_string()]),
            ("paused", Some(false), Vec::new()),
        ]);
    }

    #[test]
    fn recording_runs_appends_in_order_without_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let tasks = Tasks::new(dir.path().into(), Box::new(|_| Err("unused".into())), Box::new(FakeTimers(Vec::new())));

        tasks.record("job-search", "run-1");
        tasks.record("job-search", "run-2");
        tasks.record("job-search", "run-1");

        assert_eq!(tasks.runs("job-search"), ["run-1", "run-2"]);
    }

    #[test]
    fn schedules_read_as_words() {
        assert_eq!(schedule("*:0/10"), "Every 10 minutes");
        assert_eq!(schedule("*-*-* 13:00"), "Daily at 13:00");
        assert_eq!(schedule("Mon *-*-* 09:00"), "Mon *-*-* 09:00");
    }

    #[test]
    fn a_task_is_described_by_its_units() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t-jobs.timer"), "[Timer]\nOnCalendar=*:0/10\n").unwrap();
        for (runs, command) in [
            ("/bin/saambha command run --task jobs Look for jobs", "Look for jobs"),
            ("/bin/saambha --port 9 command run --agent=scout --task jobs -- \"Look for\" jobs", "Look for jobs"),
            ("/bin/saambha command run --task other Look", "/bin/saambha command run --task other Look"),
            ("/home/me/check.sh --new", "/home/me/check.sh --new"),
        ] {
            std::fs::write(dir.path().join("t-jobs.service"), format!("[Unit]\nDescription=Find jobs\n[Service]\nExecStart={runs}\n")).unwrap();

            let about = Systemd { prefix: "t-".into(), units: dir.path().into() }.about("jobs");

            assert_eq!(about, About { description: "Find jobs".into(), schedule: "Every 10 minutes".into(), command: command.into() });
        }
    }

    #[test]
    fn a_timer_is_on_while_a_target_wants_it() {
        let dir = tempfile::tempdir().unwrap();
        for unit in ["t-jobs.timer", "t-jobs.service", "t-paused.timer", "other.timer"] {
            std::fs::write(dir.path().join(unit), "").unwrap();
        }
        std::fs::create_dir(dir.path().join("timers.target.wants")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("t-jobs.timer"), dir.path().join("timers.target.wants/t-jobs.timer")).unwrap();

        let timers = Systemd { prefix: "t-".into(), units: dir.path().into() }.list();

        assert_eq!(timers, [("jobs".to_string(), true), ("paused".to_string(), false)]);
    }

    #[test]
    fn task_names_are_checked() {
        assert!(valid_name("job-search-2"));
        assert!(!valid_name("../etc") && !valid_name("Jobs") && !valid_name(""));
    }
}
