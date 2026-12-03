//! Tasks: commands run on a schedule, each in a conversation of its own, listed in the chat's Tasks section.
//!
//! A task <name> is a systemd user timer, saambha-task-<name>.timer, whose service runs
//! `saambha task <name> <command>`. Its conversation's session is kept in <dir>/<name>.session, and it runs
//! with an agent of its own, so it neither joins nor waits for the conversation open in the chat.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::agent::Assistant;

/// The timers that run tasks.
pub trait Timers: Send + Sync {
    /// Each task with a timer, and whether the timer is on.
    fn list(&self) -> Vec<(String, bool)>;
    /// Turns [name]'s timer on or off.
    fn set(&self, name: &str, on: bool) -> Result<(), String>;
}

/// A task, for the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub name: String,
    /// Whether its timer is on; None if it has none (it was only run by hand).
    pub on: Option<bool>,
    /// Its conversation, once it has run.
    pub session: Option<String>,
    pub running: bool,
}

pub type MakeAssistant = Box<dyn Fn(&Path) -> Result<Arc<dyn Assistant>, String> + Send + Sync>;

pub struct Tasks {
    dir: PathBuf,
    /// An agent keeping its session in the given file.
    make: MakeAssistant,
    agents: Mutex<HashMap<String, Arc<dyn Assistant>>>,
    timers: Box<dyn Timers>,
}

/// Whether [name] can name a task: lowercase letters, digits and dashes.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl Tasks {
    pub fn new(dir: PathBuf, make: MakeAssistant, timers: Box<dyn Timers>) -> Tasks {
        Tasks { dir, make, agents: Mutex::default(), timers }
    }

    /// [name]'s agent, made the first time it's asked for.
    pub fn agent(&self, name: &str) -> Result<Arc<dyn Assistant>, String> {
        if !valid_name(name) {
            return Err(format!("{name:?} isn't a task name: use lowercase letters, digits and dashes"));
        }
        let mut agents = self.agents.lock().unwrap();
        if let Some(agent) = agents.get(name) {
            return Ok(agent.clone());
        }
        let agent = (self.make)(&self.dir.join(format!("{name}.session")))?;
        agents.insert(name.to_string(), agent.clone());
        Ok(agent)
    }

    /// [name]'s conversation, once it has run.
    pub fn session(&self, name: &str) -> Option<String> {
        let id = std::fs::read_to_string(self.dir.join(format!("{name}.session"))).ok()?;
        Some(id.trim().to_string()).filter(|id| !id.is_empty())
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
            session: self.session(&name),
            running: agents.get(&name).is_some_and(|agent| agent.busy()),
            name,
        }).collect()
    }

    pub fn set_on(&self, name: &str, on: bool) -> Result<(), String> {
        self.timers.set(name, on)
    }
}

/// The timers, as systemd user units.
pub struct Systemd;

impl Timers for Systemd {
    fn list(&self) -> Vec<(String, bool)> {
        let out = std::process::Command::new("systemctl")
            .args(["--user", "list-unit-files", "saambha-task-*.timer", "--no-legend"])
            .output();
        let Ok(out) = out else { return Vec::new() };
        String::from_utf8_lossy(&out.stdout).lines().filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?.strip_prefix("saambha-task-")?.strip_suffix(".timer")?;
            Some((name.to_string(), fields.next() == Some("enabled")))
        }).collect()
    }

    fn set(&self, name: &str, on: bool) -> Result<(), String> {
        let status = std::process::Command::new("systemctl")
            .args(["--user", if on { "enable" } else { "disable" }, "--now", &format!("saambha-task-{name}.timer")])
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
        std::fs::write(dir.path().join("job-search.session"), "sess-1\n").unwrap();
        std::fs::write(dir.path().join("by-hand.session"), "sess-2").unwrap();
        let tasks = Tasks::new(dir.path().into(), Box::new(|_| Err("unused".into())),
                               Box::new(FakeTimers(vec![("job-search".into(), true), ("paused".into(), false)])));

        let list = tasks.list();

        let names: Vec<_> = list.iter().map(|t| (t.name.as_str(), t.on, t.session.as_deref())).collect();
        assert_eq!(names, [("by-hand", None, Some("sess-2")), ("job-search", Some(true), Some("sess-1")), ("paused", Some(false), None)]);
    }

    #[test]
    fn task_names_are_checked() {
        assert!(valid_name("job-search-2"));
        assert!(!valid_name("../etc") && !valid_name("Jobs") && !valid_name(""));
    }
}
