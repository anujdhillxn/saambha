//! The scheduled tasks and the background watches, over the API (API-15).

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as Id, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::request::body;
use super::{Refusal, Shared, blocking, error, failed, ok};
use crate::listings::{Overview, TaskListing};
use crate::services::Services;
use crate::status::Watching;

fn unknown() -> Refusal {
    error(StatusCode::NOT_FOUND, "No such task")
}

/// Every task, running while any of its runs or their subtasks is (TASK-4).
fn listings(s: &Services, overview: &Overview) -> Vec<TaskListing> {
    let running = s.status.activity().running;
    let mut tasks = overview.task_listings();
    for listing in &mut tasks {
        listing.task.running |= listing.task.runs.iter().chain(&listing.subtasks).any(|session| running.contains(session));
    }
    tasks
}

pub(super) async fn list(State(s): Shared) -> Result<Json<Vec<TaskListing>>, Refusal> {
    blocking(s, |s| listings(s, &s.overview())).await.map(Json)
}

pub(super) async fn get(State(s): Shared, Id(name): Id<String>) -> Result<Json<Value>, Refusal> {
    blocking(s, move |s| {
        let overview = s.overview();
        let listing = listings(s, &overview).into_iter().find(|listing| listing.task.name == name).ok_or_else(unknown)?;
        let mut task = json!(listing);
        task["runs"] = json!(overview.runs(&listing.task));
        Ok(Json(task))
    }).await?
}

#[derive(Deserialize)]
pub(super) struct TaskPatch {
    on: bool,
}

pub(super) async fn set(State(s): Shared, Id(name): Id<String>, patch: Result<Json<TaskPatch>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    let TaskPatch { on } = body(patch)?;
    change(s, name, move |s, name| s.tasks.set_on(name, on)).await
}

pub(super) async fn run(State(s): Shared, Id(name): Id<String>) -> Result<Json<Value>, Refusal> {
    change(s, name, |s, name| s.tasks.run_now(name)).await
}

async fn change(s: std::sync::Arc<Services>, name: String, change: impl FnOnce(&Services, &str) -> Result<(), String> + Send + 'static) -> Result<Json<Value>, Refusal> {
    blocking(s, move |s| {
        if !s.tasks.list().iter().any(|task| task.name == name) {
            return Err(unknown());
        }
        change(s, &name).map_err(|why| failed(&why))?;
        s.status.changed();
        Ok(ok())
    }).await?
}

pub(super) async fn watches(State(s): Shared) -> Json<Vec<Watching>> {
    Json(s.status.activity().watching)
}

#[derive(Deserialize)]
pub(super) struct WatchRequest {
    command: String,
    conversation: String,
    cwd: Option<std::path::PathBuf>,
}

/// Runs a shell command in the background and wakes its conversation when it finishes (`saambha watches start`).
pub(super) async fn watch(State(s): Shared, request: Result<Json<WatchRequest>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    let WatchRequest { command, conversation, cwd } = body(request)?;
    let id = s.watch(&conversation, &command, cwd).map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

pub(super) async fn unwatch(State(s): Shared, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    if id.parse().is_ok_and(|id| s.stop_watch(id)) { Ok(ok()) } else { Err(error(StatusCode::NOT_FOUND, "No such watch")) }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::http::Method;

    use super::super::tests::{ask, read, send, soon};
    use super::*;
    use crate::services::fakes::{World, run_task, subtask, world};
    use crate::tasks::{About, Tasks, Timers};

    /// A timer for "jobs", and one for "broken" that can't be changed or run.
    #[derive(Default)]
    struct OneTimer {
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl OneTimer {
        fn asked(&self, name: &str, what: &str) -> Result<(), String> {
            if name == "broken" {
                return Err("systemctl failed".into());
            }
            self.asked.lock().unwrap().push(format!("{name} {what}"));
            Ok(())
        }
    }

    impl Timers for OneTimer {
        fn list(&self) -> Vec<(String, bool)> {
            vec![("jobs".into(), true), ("broken".into(), false)]
        }

        fn set(&self, name: &str, on: bool) -> Result<(), String> {
            self.asked(name, if on { "on" } else { "off" })
        }

        fn run(&self, name: &str) -> Result<(), String> {
            self.asked(name, "run")
        }

        fn about(&self, _: &str) -> About {
            About { description: "Finds jobs".into(), schedule: "Daily at 13:00".into(), command: "Look for jobs".into() }
        }
    }

    fn scheduled() -> (World, Arc<Mutex<Vec<String>>>) {
        let (mut w, timer) = (world(), OneTimer::default());
        let asked = timer.asked.clone();
        let assistant = w.assistant.clone();
        Arc::get_mut(&mut w.services).unwrap().tasks = Tasks::new(w.dir.path().join("tasks"), Box::new(move |_| Ok(assistant.clone())), Box::new(timer));
        (w, asked)
    }

    // API-15, TASK-4
    #[tokio::test]
    async fn tasks_are_listed_and_read_with_their_runs() {
        let (w, _) = scheduled();
        let about = json!({ "description": "Finds jobs", "schedule": "Daily at 13:00", "command": "Look for jobs" });
        assert_eq!(read(&w, "/tasks").await.1[1], json!({ "name": "jobs", "on": true, "running": false, "about": about, "runs": [], "last": null, "subtasks": [] }));

        run_task(&w.services, "jobs", "Look for jobs").await;
        let run = w.services.tasks.runs("jobs")[0].clone();
        let child = subtask(&w, &run, "Look closer", None).await;
        soon(|| w.services.status.activity().running.is_empty()).await;

        let listed = read(&w, "/tasks").await.1[1].clone();
        assert_eq!((&listed["runs"], &listed["subtasks"], listed["last"].is_number()), (&json!([run]), &json!([child]), true));
        let (status, task) = read(&w, "/tasks/jobs").await;
        let ran = &task["runs"][0];
        assert_eq!((status, &task["about"], &ran["session"], &ran["finished"]), (StatusCode::OK, &about, &json!(run), &json!(true)));
        assert!(ran["preview"].as_str().unwrap().ends_with("Look for jobs"), "{ran}");
        assert_eq!((&ran["subtasks"][0]["session"], ran["time"].is_number()), (&json!(child), true));
        assert_eq!(read(&w, "/tasks/nope").await.0, StatusCode::NOT_FOUND);
    }

    // API-15
    #[tokio::test]
    async fn a_task_is_switched_and_run_off_its_schedule() {
        let (w, asked) = scheduled();
        let ok = (StatusCode::OK, json!({ "ok": true }));

        assert_eq!(send(&w, Method::PATCH, "/tasks/jobs", json!({ "on": false })).await, ok);
        assert_eq!(send(&w, Method::PATCH, "/tasks/jobs", json!({ "on": true })).await, ok);
        assert_eq!(ask(&w, Method::POST, "/tasks/jobs/run").await, ok);

        assert_eq!(*asked.lock().unwrap(), ["jobs off", "jobs on", "jobs run"]);
        assert_eq!(send(&w, Method::PATCH, "/tasks/jobs", json!({})).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        for (name, status) in [("nope", StatusCode::NOT_FOUND), ("broken", StatusCode::INTERNAL_SERVER_ERROR)] {
            assert_eq!(send(&w, Method::PATCH, &format!("/tasks/{name}"), json!({ "on": true })).await.0, status);
            assert_eq!(ask(&w, Method::POST, &format!("/tasks/{name}/run")).await.0, status);
        }
    }

    // API-15, WATCH-4, WATCH-5
    #[tokio::test]
    async fn a_watch_is_listed_and_stopped_without_waking_its_conversation() {
        let w = world();
        let id = send(&w, Method::POST, "/watches", json!({ "command": "sleep 300", "conversation": "c1" })).await.1["id"].clone();
        assert_eq!(read(&w, "/watches").await, (StatusCode::OK, json!([{ "id": id, "conversation": "c1", "command": "sleep 300" }])));

        assert_eq!(ask(&w, Method::POST, "/stop").await.0, StatusCode::OK);
        assert_eq!(read(&w, "/watches").await.1.as_array().unwrap().len(), 1);
        let path = format!("/watches/{id}");
        assert_eq!(ask(&w, Method::DELETE, &path).await, (StatusCode::OK, json!({ "ok": true })));

        assert_eq!(read(&w, "/watches").await.1, json!([]));
        for path in [path.as_str(), "/watches/x"] {
            assert_eq!(ask(&w, Method::DELETE, path).await.0, StatusCode::NOT_FOUND);
        }
        assert!(w.assistant.asked.lock().unwrap().is_empty());
    }
}
