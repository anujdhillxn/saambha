//! Tasks: prompts and shell commands run on a schedule (services/tasks.rs runs them), each run in a new
//! conversation of its own, listed in the chat's Tasks section.
//!
//! They're kept in Saambha's database (database/tasks.sql), with the conversations of their runs. A task that
//! only ran by hand (`saambha commands run --task <name>`) has runs but no schedule. Its runs have an agent of
//! their own, made for what they pick, so they don't wait for the conversation open in the chat.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::agent::Assistant;
use crate::agent::preferences::Picks;
use crate::database::Database;
use crate::server::api::request::given;
use schedule::Schedule;

mod schedule;

/// A task's description, schedule (e.g. "Every 10 minutes") and command, for people.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct About {
    pub description: String,
    pub schedule: String,
    pub command: String,
}

/// What a scheduled task runs and when: all None for one that isn't scheduled.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub schedule: Option<String>,
    pub prompt: Option<String>,
    pub exec: Option<String>,
    pub agent: Option<String>,
    pub cwd: Option<String>,
    pub catch_up: Option<bool>,
    pub next_run_at: Option<f64>,
}

/// A task, for the list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub name: String,
    /// Whether its schedule is on; None if it has none (it was only run by hand).
    pub on: Option<bool>,
    /// Its run conversations, oldest first.
    pub runs: Vec<String>,
    pub running: bool,
    pub about: About,
    #[serde(flatten)]
    pub plan: Plan,
}

/// A task to schedule.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub name: String,
    #[serde(default)]
    description: String,
    schedule: String,
    prompt: Option<String>,
    exec: Option<String>,
    pub agent: Option<String>,
    cwd: Option<String>,
    #[serde(default = "yes")]
    on: bool,
    #[serde(default = "yes")]
    catch_up: bool,
}

fn yes() -> bool {
    true
}

/// Changes to a scheduled task: what's None stays as it is.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Patch {
    #[serde(deserialize_with = "given")]
    pub description: Option<String>,
    #[serde(deserialize_with = "given")]
    pub schedule: Option<String>,
    #[serde(deserialize_with = "given")]
    pub prompt: Option<String>,
    #[serde(deserialize_with = "given")]
    pub exec: Option<String>,
    #[serde(deserialize_with = "given")]
    pub agent: Option<Option<String>>,
    #[serde(deserialize_with = "given")]
    pub cwd: Option<Option<String>>,
    #[serde(deserialize_with = "given")]
    pub on: Option<bool>,
    #[serde(deserialize_with = "given")]
    pub catch_up: Option<bool>,
}

/// Why something isn't done with a task.
#[derive(Debug, PartialEq)]
pub enum Refused {
    Invalid(String),
    /// Another scheduled task has the name.
    Taken,
    /// There's no such task, or it isn't scheduled.
    Unknown,
    Running,
    Failed(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Refused::Invalid(why) | Refused::Failed(why) => f.write_str(why),
            Refused::Taken => f.write_str("There's a scheduled task with that name already"),
            Refused::Unknown => f.write_str("No such scheduled task"),
            Refused::Running => f.write_str("The task is running already"),
        }
    }
}

/// A scheduled task, as it's kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Scheduled {
    pub name: String,
    pub description: String,
    pub schedule: String,
    pub prompt: Option<String>,
    pub exec: Option<String>,
    pub agent: Option<String>,
    pub cwd: Option<String>,
    pub on: bool,
    pub catch_up: bool,
    /// None while it's off.
    pub next_run_at: Option<f64>,
}

/// Its columns, as Scheduled::read has them.
const COLUMNS: &str = "name, description, schedule, prompt, exec, agent, cwd, enabled, catch_up, next_run_at";

impl Scheduled {
    fn read(row: &Row) -> rusqlite::Result<Scheduled> {
        Ok(Scheduled {
            name: row.get(0)?, description: row.get(1)?, schedule: row.get(2)?, prompt: row.get(3)?, exec: row.get(4)?,
            agent: row.get(5)?, cwd: row.get(6)?, on: row.get(7)?, catch_up: row.get(8)?, next_run_at: row.get(9)?,
        })
    }

    fn find(db: &Connection, name: &str) -> rusqlite::Result<Option<Scheduled>> {
        db.query_row(&format!("SELECT {COLUMNS} FROM tasks WHERE name = ?1"), [name], Scheduled::read).optional()
    }

    /// Its first slot after [now], an interval's counted from [from], if what it runs and its schedule are as they
    /// should be.
    fn check(&self, from: f64, now: f64) -> Result<f64, Refused> {
        let invalid = |why: &str| Err(Refused::Invalid(why.into()));
        let blank = |text: &Option<String>| text.as_ref().is_some_and(|text| text.trim().is_empty());
        match (&self.prompt, &self.exec) {
            (Some(_), Some(_)) | (None, None) => return invalid("A task has either a prompt or an exec command"),
            _ if blank(&self.prompt) || blank(&self.exec) => return invalid("What the task runs is empty"),
            (Some(_), None) if self.cwd.is_some() => return invalid("Only an exec task has a cwd"),
            (None, Some(_)) if self.agent.is_some() => return invalid("Only a prompt task has an agent"),
            _ if blank(&self.cwd) => return invalid("cwd is empty"),
            _ => {}
        }
        let schedule = Schedule::parse(&self.schedule).map_err(Refused::Invalid)?;
        schedule.next(from, now).ok_or_else(|| Refused::Invalid(format!("The schedule {:?} never comes", self.schedule)))
    }

    /// Makes the changes [patch] has, which a prompt or a command given in place of the other clears the rest of.
    fn change(&mut self, patch: Patch) {
        if patch.prompt.is_some() {
            (self.exec, self.cwd) = (None, None);
        }
        if patch.exec.is_some() {
            (self.prompt, self.agent) = (None, None);
        }
        self.prompt = patch.prompt.or(self.prompt.take());
        self.exec = patch.exec.or(self.exec.take());
        self.agent = patch.agent.unwrap_or(self.agent.take());
        self.cwd = patch.cwd.unwrap_or(self.cwd.take());
        self.description = patch.description.unwrap_or(std::mem::take(&mut self.description));
        self.schedule = patch.schedule.unwrap_or(std::mem::take(&mut self.schedule));
        self.on = patch.on.unwrap_or(self.on);
        self.catch_up = patch.catch_up.unwrap_or(self.catch_up);
    }

    fn task(self, runs: Vec<String>, running: bool) -> Task {
        let command = self.prompt.as_ref().or(self.exec.as_ref()).cloned().unwrap_or_default();
        Task {
            name: self.name, on: Some(self.on), runs, running,
            about: About { description: self.description, schedule: schedule::words(&self.schedule), command },
            plan: Plan {
                schedule: Some(self.schedule), prompt: self.prompt, exec: self.exec, agent: self.agent, cwd: self.cwd,
                catch_up: Some(self.catch_up), next_run_at: self.next_run_at,
            },
        }
    }
}

/// An agent that runs with these picks.
pub type MakeAssistant = Box<dyn Fn(&Picks) -> Result<Arc<dyn Assistant>, String> + Send + Sync>;

type Made = (Picks, Arc<dyn Assistant>);

/// How many runs of each task go on.
type Going = Arc<Mutex<HashMap<String, usize>>>;

/// A run of a task, for as long as it's held.
pub struct TaskGoing {
    going: Going,
    name: String,
}

impl Drop for TaskGoing {
    fn drop(&mut self) {
        let mut going = self.going.lock().unwrap();
        let left = going.remove(&self.name).unwrap_or_default().saturating_sub(1);
        if left > 0 {
            going.insert(self.name.clone(), left);
        }
    }
}

pub struct Tasks {
    db: Arc<Database>,
    make: MakeAssistant,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
    /// Each task's agent, and what it runs with.
    agents: Mutex<HashMap<String, Made>>,
    going: Going,
    /// Told when the next slot may have changed.
    rescheduled: Notify,
}

/// Whether [name] can name a task: lowercase letters, digits and dashes.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl Tasks {
    pub fn new(db: Arc<Database>, make: MakeAssistant, clock: impl Fn() -> f64 + Send + Sync + 'static) -> Tasks {
        Tasks { db, make, clock: Box::new(clock), agents: Mutex::default(), going: Arc::default(), rescheduled: Notify::new() }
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
        self.db.read(|db| {
            let mut query = db.prepare_cached("SELECT session FROM task_runs WHERE task_name = ?1 ORDER BY created_at, id")?;
            query.query_map([name], |row| row.get(0))?.collect()
        }).unwrap_or_default()
    }

    /// Records [conversation] as a run of [name].
    pub fn record(&self, name: &str, conversation: &str) {
        let kept = self.db.write(|tx| tx.execute(
            "INSERT INTO task_runs(task_name, session, created_at) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING", params![name, conversation, (self.clock)()]));
        if let Err(e) = kept {
            log::error!("Can't keep task {name}'s run conversation: {e}");
        }
    }

    /// Notes that a run of [name] goes on, for as long as what's returned is held.
    pub fn start(&self, name: &str) -> TaskGoing {
        *self.going.lock().unwrap().entry(name.into()).or_default() += 1;
        TaskGoing { going: self.going.clone(), name: name.into() }
    }

    /// As start, but only if no run of [name] goes on.
    pub fn start_alone(&self, name: &str) -> Option<TaskGoing> {
        let mut going = self.going.lock().unwrap();
        if going.contains_key(name) {
            return None;
        }
        going.insert(name.into(), 1);
        Some(TaskGoing { going: self.going.clone(), name: name.into() })
    }

    /// Whether a run of any task goes on.
    pub fn any_going(&self) -> bool {
        !self.going.lock().unwrap().is_empty()
    }

    /// The tasks, by name: those scheduled and those that have run.
    pub fn list(&self) -> Vec<Task> {
        let (scheduled, runs) = self.db.read(|db| {
            let scheduled: Vec<Scheduled> = db.prepare_cached(&format!("SELECT {COLUMNS} FROM tasks"))?.query_map([], Scheduled::read)?.collect::<rusqlite::Result<_>>()?;
            let runs: Vec<(String, String)> = db.prepare_cached("SELECT task_name, session FROM task_runs ORDER BY created_at, id")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            Ok((scheduled, runs))
        }).unwrap_or_default();
        let mut tasks: BTreeMap<String, (Option<Scheduled>, Vec<String>)> = scheduled.into_iter().map(|task| (task.name.clone(), (Some(task), Vec::new()))).collect();
        for (name, session) in runs {
            tasks.entry(name).or_default().1.push(session);
        }
        let going = self.going.lock().unwrap();
        tasks.into_iter().map(|(name, (scheduled, runs))| {
            let running = going.contains_key(&name);
            match scheduled {
                Some(scheduled) => scheduled.task(runs, running),
                None => Task { name, on: None, runs, running, about: About::default(), plan: Plan::default() },
            }
        }).collect()
    }

    pub fn scheduled(&self, name: &str) -> Option<Scheduled> {
        self.db.read(|db| Scheduled::find(db, name)).flatten()
    }

    /// Schedules the task [draft] describes.
    pub fn create(&self, draft: Draft) -> Result<(), Refused> {
        let Draft { name, description, schedule, prompt, exec, agent, cwd, on, catch_up } = draft;
        Tasks::check(&name).map_err(Refused::Invalid)?;
        let mut task = Scheduled { name, description, schedule, prompt, exec, agent, cwd, on, catch_up, next_run_at: None };
        let now = (self.clock)();
        let next = task.check(now, now)?;
        task.next_run_at = on.then_some(next);
        let made = self.write(|tx| tx.execute(
            &format!("INSERT INTO tasks({COLUMNS}, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11) ON CONFLICT DO NOTHING"),
            params![task.name, task.description, task.schedule, task.prompt, task.exec, task.agent, task.cwd, task.on, task.catch_up, task.next_run_at, now]))?;
        if made > 0 { Ok(()) } else { Err(Refused::Taken) }
    }

    /// Changes the scheduled task [name] as [patch] says: its next slot counts from now if when it runs changes.
    pub fn update(&self, name: &str, patch: Patch) -> Result<(), Refused> {
        let now = (self.clock)();
        self.write(|tx| {
            let Some(before) = Scheduled::find(tx, name)? else { return Ok(Err(Refused::Unknown)) };
            let mut task = before.clone();
            task.change(patch);
            let next = match task.check(now, now) {
                Ok(next) => next,
                Err(why) => return Ok(Err(why)),
            };
            if (task.on, &task.schedule) != (before.on, &before.schedule) {
                task.next_run_at = task.on.then_some(next);
            }
            tx.execute("UPDATE tasks SET description = ?2, schedule = ?3, prompt = ?4, exec = ?5, agent = ?6, cwd = ?7, enabled = ?8, catch_up = ?9, \
                        next_run_at = ?10, updated_at = ?11 WHERE name = ?1",
                       params![task.name, task.description, task.schedule, task.prompt, task.exec, task.agent, task.cwd, task.on, task.catch_up, task.next_run_at, now])?;
            Ok(Ok(()))
        })?
    }

    /// Forgets the task [name], scheduled or not, and which conversations were its runs: whether there was one.
    pub fn delete(&self, name: &str) -> Result<bool, Refused> {
        self.write(|tx| Ok(tx.execute("DELETE FROM tasks WHERE name = ?1", [name])? + tx.execute("DELETE FROM task_runs WHERE task_name = ?1", [name])? > 0))
    }

    /// Makes [change], after which the next slot may be another.
    fn write<T>(&self, change: impl FnOnce(&Transaction) -> rusqlite::Result<T>) -> Result<T, Refused> {
        let changed = self.db.write(change).map_err(|e| Refused::Failed(format!("Can't change the tasks: {e}")))?;
        self.rescheduled.notify_one();
        Ok(changed)
    }

    /// Moves the tasks that aren't to catch up on past the slots missed while Saambha wasn't running.
    pub fn skip_missed(&self) {
        self.advance("(next_run_at <= ?1 AND catch_up = 0) OR next_run_at IS NULL");
    }

    /// The tasks whose slot has come, each moved on to its next.
    pub fn due(&self) -> Vec<Scheduled> {
        self.advance("next_run_at <= ?1")
    }

    /// Moves the tasks that are on, and [which] picks as of now (?1), on to their next slots: those tasks.
    fn advance(&self, which: &str) -> Vec<Scheduled> {
        let now = (self.clock)();
        self.db.write(|tx| {
            let tasks: Vec<Scheduled> = tx.prepare(&format!("SELECT {COLUMNS} FROM tasks WHERE enabled = 1 AND ({which}) ORDER BY next_run_at, name"))?
                .query_map([now], Scheduled::read)?.collect::<rusqlite::Result<_>>()?;
            for task in &tasks {
                let next = task.check(task.next_run_at.unwrap_or(now), now).inspect_err(|why| log::error!("Can't schedule the task {}: {why}", task.name)).ok();
                tx.execute("UPDATE tasks SET next_run_at = ?2 WHERE name = ?1", params![task.name, next])?;
            }
            Ok(tasks)
        }).inspect_err(|e| log::error!("Can't read which tasks are due: {e}")).unwrap_or_default()
    }

    /// Seconds till the next slot of any task, if there's one: below 0 if it has come.
    pub fn until_next(&self) -> Option<f64> {
        let next: Option<f64> = self.db.read(|db| db.query_row("SELECT min(next_run_at) FROM tasks WHERE enabled = 1", [], |row| row.get(0))).flatten();
        next.map(|next| next - (self.clock)())
    }

    /// Waits till the next slot may have changed.
    pub async fn rescheduled(&self) {
        self.rescheduled.notified().await;
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use serde_json::{Value, json};

    use super::*;
    use crate::database::tests::database;

    /// The task the JSON [fields] describe.
    pub fn draft(fields: Value) -> Draft {
        serde_json::from_value(fields).unwrap()
    }

    fn patch(fields: Value) -> Patch {
        serde_json::from_value(fields).unwrap()
    }

    /// The tasks kept in [dir], at the time [now].
    fn tasks(dir: &tempfile::TempDir, now: &Arc<AtomicU64>) -> Tasks {
        let now = now.clone();
        Tasks::new(database(dir.path()), Box::new(|_| Err("unused".into())), move || now.load(Ordering::SeqCst) as f64)
    }

    fn world() -> (tempfile::TempDir, Arc<AtomicU64>, Tasks) {
        let (dir, now) = (tempfile::tempdir().unwrap(), Arc::new(AtomicU64::new(1000)));
        let tasks = tasks(&dir, &now);
        (dir, now, tasks)
    }

    fn names(tasks: &[Scheduled]) -> Vec<&str> {
        tasks.iter().map(|task| task.name.as_str()).collect()
    }

    fn next(tasks: &Tasks, name: &str) -> Option<f64> {
        tasks.scheduled(name).unwrap().next_run_at
    }

    // TASK-7, HIST-4
    #[test]
    fn tasks_are_those_scheduled_and_those_that_ran_and_are_kept() {
        let (dir, now, kept) = world();
        kept.create(draft(json!({"name": "news", "schedule": "@every 10m", "prompt": "Read it", "agent": "scout", "description": "News"}))).unwrap();
        kept.create(draft(json!({"name": "clean", "schedule": "@daily", "exec": "rm x", "cwd": "/tmp", "on": false, "catch_up": false}))).unwrap();
        for (name, run) in [("news", "run-1"), ("by-hand", "run-2"), ("news", "run-3"), ("news", "run-1")] {
            kept.record(name, run);
        }

        let list = tasks(&dir, &now).list();

        let listed: Vec<_> = list.iter().map(|task| (task.name.as_str(), task.on, task.runs.iter().map(String::as_str).collect::<Vec<_>>())).collect();
        assert_eq!(listed, [("by-hand", None, vec!["run-2"]), ("clean", Some(false), vec![]), ("news", Some(true), vec!["run-1", "run-3"])]);
        assert_eq!(list[0].plan, Plan::default());
        assert_eq!(list[1].plan, Plan { schedule: Some("@daily".into()), exec: Some("rm x".into()), cwd: Some("/tmp".into()), catch_up: Some(false), ..Plan::default() });
        assert_eq!(list[2].about, About { description: "News".into(), schedule: "Every 10 minutes".into(), command: "Read it".into() });
        assert_eq!((list[2].plan.agent.as_deref(), list[2].plan.next_run_at), (Some("scout"), Some(1600.0)));
    }

    // TASK-8, TASK-10
    #[test]
    fn a_task_that_isnt_as_it_should_be_or_whose_name_is_taken_is_refused() {
        let (_dir, _, tasks) = world();
        for wrong in [
            json!({"name": "A b", "schedule": "@daily", "prompt": "x"}), json!({"name": "", "schedule": "@daily", "prompt": "x"}),
            json!({"name": "a", "schedule": "often", "prompt": "x"}), json!({"name": "a", "schedule": "0 0 30 2 *", "prompt": "x", "on": false}),
            json!({"name": "a", "schedule": "@daily"}), json!({"name": "a", "schedule": "@daily", "prompt": "x", "exec": "y"}),
            json!({"name": "a", "schedule": "@daily", "prompt": " "}), json!({"name": "a", "schedule": "@daily", "exec": ""}),
            json!({"name": "a", "schedule": "@daily", "prompt": "x", "cwd": "/"}), json!({"name": "a", "schedule": "@daily", "exec": "x", "agent": "scout"}),
            json!({"name": "a", "schedule": "@daily", "exec": "x", "cwd": ""}),
        ] {
            assert!(matches!(tasks.create(draft(wrong.clone())), Err(Refused::Invalid(_))), "{wrong}");
        }
        assert!(tasks.list().is_empty());

        tasks.record("a", "run-1"); // one only run by hand can still be scheduled
        assert_eq!(tasks.create(draft(json!({"name": "a", "schedule": "@daily", "prompt": "x"}))), Ok(()));
        assert_eq!(tasks.create(draft(json!({"name": "a", "schedule": "@hourly", "prompt": "y"}))), Err(Refused::Taken));
        assert_eq!(tasks.scheduled("a").unwrap().schedule, "@daily");
    }

    // TASK-9, TASK-10
    #[test]
    fn a_change_counts_the_next_slot_from_now_only_if_it_changes_when_the_task_runs() {
        let (_dir, now, tasks) = world();
        tasks.create(draft(json!({"name": "a", "schedule": "@every 10m", "prompt": "x"}))).unwrap();
        now.store(1100, Ordering::SeqCst);

        for (change, expected) in [
            (json!({"description": "New", "prompt": "y", "on": true, "schedule": "@every 10m"}), Some(1600.0)),
            (json!({"schedule": "@every 5m"}), Some(1400.0)),
            (json!({"on": false}), None), (json!({"schedule": "@every 1m"}), None), (json!({"on": true}), Some(1160.0)),
        ] {
            tasks.update("a", patch(change.clone())).unwrap();
            assert_eq!(next(&tasks, "a"), expected, "{change}");
        }
        assert_eq!(tasks.update("nope", Patch::default()), Err(Refused::Unknown));
    }

    // TASK-10
    #[test]
    fn a_change_from_a_prompt_to_a_command_or_back_clears_what_the_other_had() {
        let (_dir, _, tasks) = world();
        tasks.create(draft(json!({"name": "a", "schedule": "@daily", "prompt": "x", "agent": "scout"}))).unwrap();
        let runs = || tasks.scheduled("a").map(|task| [task.prompt, task.agent, task.exec, task.cwd].map(Option::unwrap_or_default)).unwrap();

        tasks.update("a", patch(json!({"exec": "ls", "cwd": "/tmp"}))).unwrap();
        assert_eq!(runs(), ["", "", "ls", "/tmp"]);
        for wrong in [json!({"agent": "scout"}), json!({"exec": " "}), json!({"prompt": "x", "exec": "y"}), json!({"prompt": "x", "cwd": "/"}), json!({"schedule": "x"})] {
            assert!(matches!(tasks.update("a", patch(wrong.clone())), Err(Refused::Invalid(_))), "{wrong}");
        }
        assert_eq!(runs(), ["", "", "ls", "/tmp"]);
        tasks.update("a", patch(json!({"cwd": null}))).unwrap();
        assert_eq!(runs(), ["", "", "ls", ""]);
        tasks.update("a", patch(json!({"prompt": "y", "agent": "scout"}))).unwrap();
        assert_eq!(runs(), ["y", "scout", "", ""]);
    }

    // TASK-9
    #[test]
    fn a_task_is_due_once_when_its_slot_comes_however_late() {
        let (_dir, now, tasks) = world();
        tasks.create(draft(json!({"name": "a", "schedule": "@every 10m", "prompt": "x"}))).unwrap();
        tasks.create(draft(json!({"name": "off", "schedule": "@every 1s", "prompt": "x", "on": false}))).unwrap();
        assert_eq!((names(&tasks.due()), tasks.until_next()), (vec![], Some(600.0)));

        for (at, next_at) in [(1600, 2200.0), (9000, 9400.0)] {
            now.store(at, Ordering::SeqCst);
            assert_eq!((names(&tasks.due()), next(&tasks, "a")), (vec!["a"], Some(next_at)));
            assert!(tasks.due().is_empty());
        }
    }

    // TASK-9
    #[test]
    fn slots_missed_while_saambha_wasnt_running_are_caught_up_on_once_or_skipped() {
        let (dir, now, before) = world();
        for (name, catch_up) in [("late", true), ("skips", false)] {
            before.create(draft(json!({"name": name, "schedule": "@every 10m", "prompt": "x", "catch_up": catch_up}))).unwrap();
        }
        now.store(5000, Ordering::SeqCst);

        let tasks = tasks(&dir, &now);
        tasks.skip_missed();

        assert_eq!(next(&tasks, "skips"), Some(5200.0));
        assert_eq!(names(&tasks.due()), ["late"]);
        assert_eq!(next(&tasks, "late"), Some(5200.0));
    }

    // TASK-10
    #[test]
    fn deleting_a_task_takes_its_runs_links_with_it() {
        let (_dir, _, tasks) = world();
        tasks.create(draft(json!({"name": "a", "schedule": "@daily", "prompt": "x"}))).unwrap();
        for name in ["a", "by-hand"] {
            tasks.record(name, "run-1");
            assert_eq!((tasks.delete(name), tasks.delete(name)), (Ok(true), Ok(false)));
        }
        assert!(tasks.list().is_empty());
    }

    #[test]
    fn a_task_goes_on_till_its_last_run_ends() {
        let (_dir, _, tasks) = world();
        let first = tasks.start_alone("a").unwrap();
        let second = tasks.start("a");

        drop(first);
        assert!(tasks.start_alone("a").is_none() && tasks.any_going());
        drop(second);
        assert!(!tasks.any_going() && tasks.start_alone("a").is_some());
    }

    #[test]
    fn task_names_are_checked() {
        assert!(valid_name("job-search-2"));
        assert!(!valid_name("../etc") && !valid_name("Jobs") && !valid_name(""));
    }
}
