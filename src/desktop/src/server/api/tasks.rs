//! The scheduled tasks and the background watches, over the API (API-15).

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as Id, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::request::{body, changes};
use super::{Refusal, Shared, blocking, error, ok};
use crate::listings::{Overview, TaskListing};
use crate::services::Services;
use crate::status::Watching;
use crate::tasks::{Draft, Patch, Refused};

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

/// The task [name] with its runs, their previews and their subtasks.
fn detail(s: &Services, name: &str) -> Result<Json<Value>, Refusal> {
    let overview = s.overview();
    let listing = listings(s, &overview).into_iter().find(|listing| listing.task.name == name).ok_or_else(|| error(StatusCode::NOT_FOUND, "No such task"))?;
    let mut task = json!(listing);
    task["runs"] = json!(overview.runs(&listing.task));
    Ok(Json(task))
}

fn refusal(why: Refused) -> Refusal {
    let status = match why {
        Refused::Invalid(_) => StatusCode::BAD_REQUEST,
        Refused::Unknown => StatusCode::NOT_FOUND,
        Refused::Taken | Refused::Running => StatusCode::CONFLICT,
        Refused::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    error(status, &why.to_string())
}

pub(super) async fn get(State(s): Shared, Id(name): Id<String>) -> Result<Json<Value>, Refusal> {
    blocking(s, move |s| detail(s, &name)).await?
}

pub(super) async fn create(State(s): Shared, draft: Result<Json<Map<String, Value>>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    let draft: Draft = changes(draft)?;
    blocking(s, move |s| {
        let name = draft.name.clone();
        s.create_task(draft).map_err(refusal)?;
        detail(s, &name)
    }).await?
}

pub(super) async fn update(State(s): Shared, Id(name): Id<String>, patch: Result<Json<Map<String, Value>>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    let patch: Patch = changes(patch)?;
    blocking(s, move |s| {
        s.update_task(&name, patch).map_err(refusal)?;
        detail(s, &name)
    }).await?
}

pub(super) async fn delete(State(s): Shared, Id(name): Id<String>) -> Result<Json<Value>, Refusal> {
    blocking(s, move |s| s.delete_task(&name)).await?.map_err(refusal)?;
    Ok(ok())
}

pub(super) async fn run(State(s): Shared, Id(name): Id<String>) -> Result<Json<Value>, Refusal> {
    let runner = s.clone();
    blocking(s, move |_| runner.run_task_now(&name)).await?.map_err(refusal)?;
    Ok(ok())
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
    use axum::http::Method;

    use super::super::tests::{ask, read, send, soon};
    use super::*;
    use crate::services::fakes::{World, run_task, subtask, world};

    /// A world with the task "jobs".
    async fn scheduled() -> (World, Value) {
        let w = world();
        let (status, made) = send(&w, Method::POST, "/tasks", json!({ "name": "jobs", "description": "Finds jobs", "schedule": "@every 10m", "prompt": "Look for jobs" })).await;
        assert_eq!(status, StatusCode::OK, "{made}");
        (w, made)
    }

    // API-15, TASK-4, TASK-7
    #[tokio::test]
    async fn tasks_are_listed_and_read_with_their_runs() {
        let (w, made) = scheduled().await;
        let about = json!({ "description": "Finds jobs", "schedule": "Every 10 minutes", "command": "Look for jobs" });
        assert_eq!(made, json!({ "name": "jobs", "on": true, "running": false, "about": about, "schedule": "@every 10m", "prompt": "Look for jobs", "exec": null,
                                 "agent": null, "cwd": null, "catch_up": true, "next_run_at": 1_000_600.0, "runs": [], "last": null, "subtasks": [] }));
        assert_eq!(read(&w, "/tasks").await.1, json!([made]));

        run_task(&w.services, "jobs", "Look for jobs").await;
        let run = w.services.tasks.runs("jobs")[0].clone();
        let child = subtask(&w, &run, "Look closer", None).await;
        soon(|| w.services.status.activity().running.is_empty()).await;

        let listed = read(&w, "/tasks").await.1[0].clone();
        assert_eq!((&listed["runs"], &listed["subtasks"], listed["last"].is_number()), (&json!([run]), &json!([child]), true));
        let (status, task) = read(&w, "/tasks/jobs").await;
        let ran = &task["runs"][0];
        assert_eq!((status, &task["about"], &ran["session"], &ran["finished"]), (StatusCode::OK, &about, &json!(run), &json!(true)));
        assert!(ran["preview"].as_str().unwrap().ends_with("Look for jobs"), "{ran}");
        assert_eq!((&ran["subtasks"][0]["session"], ran["time"].is_number()), (&json!(child), true));
        assert_eq!(read(&w, "/tasks/nope").await.0, StatusCode::NOT_FOUND);
    }

    // API-15, TASK-9, TASK-10
    #[tokio::test]
    async fn a_task_is_changed_run_off_its_schedule_and_deleted() {
        let (w, _) = scheduled().await;
        let ok = (StatusCode::OK, json!({ "ok": true }));

        let (status, off) = send(&w, Method::PATCH, "/tasks/jobs", json!({ "on": false })).await;
        assert_eq!((status, &off["on"], &off["next_run_at"]), (StatusCode::OK, &json!(false), &Value::Null));
        w.assistant.holding.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(ask(&w, Method::POST, "/tasks/jobs/run").await, ok);
        assert_eq!(read(&w, "/tasks/jobs").await.1["running"], true);
        assert_eq!(ask(&w, Method::POST, "/tasks/jobs/run").await.0, StatusCode::CONFLICT);
        soon(|| w.assistant.asked.lock().unwrap().len() == 1).await;
        w.assistant.hold.notify_one();
        soon(|| !w.services.tasks.any_going()).await;
        let (_, exec) = send(&w, Method::PATCH, "/tasks/jobs", json!({ "exec": "ls", "cwd": "/tmp", "on": true })).await;
        assert_eq!((&exec["prompt"], &exec["about"]["command"], &exec["cwd"], &exec["next_run_at"]), (&Value::Null, &json!("ls"), &json!("/tmp"), &json!(1_000_600.0)));

        assert_eq!(ask(&w, Method::DELETE, "/tasks/jobs").await, ok);
        assert_eq!(read(&w, "/tasks").await.1, json!([]));
        assert_eq!(w.services.history.summaries().len(), 1);
    }

    // API-15, TASK-10
    #[tokio::test]
    async fn requests_that_arent_as_they_should_be_or_for_no_scheduled_task_are_refused() {
        let (w, _) = scheduled().await;
        for (body, status) in [
            (json!({ "name": "jobs", "schedule": "@daily", "prompt": "x" }), StatusCode::CONFLICT),
            (json!({ "name": "a", "schedule": "@daily" }), StatusCode::BAD_REQUEST),
            (json!({ "name": "a", "prompt": "x" }), StatusCode::BAD_REQUEST),
            (json!({ "name": "a", "schedule": "@daily", "prompt": "x", "agent": "nobody" }), StatusCode::BAD_REQUEST),
            (json!({ "name": "a", "schedule": "@daily", "prompt": "x", "colour": "red" }), StatusCode::BAD_REQUEST),
        ] {
            assert_eq!(send(&w, Method::POST, "/tasks", body.clone()).await.0, status, "{body}");
        }
        for body in [json!({ "schedule": "x" }), json!({ "on": "yes" }), json!({ "prompt": null }), json!({ "cwd": "/" })] {
            assert_eq!(send(&w, Method::PATCH, "/tasks/jobs", body.clone()).await.0, StatusCode::BAD_REQUEST, "{body}");
        }

        run_task(&w.services, "by-hand", "Look").await;
        for name in ["nope", "by-hand"] {
            assert_eq!(send(&w, Method::PATCH, &format!("/tasks/{name}"), json!({ "on": true })).await.0, StatusCode::NOT_FOUND);
            assert_eq!(ask(&w, Method::POST, &format!("/tasks/{name}/run")).await.0, StatusCode::NOT_FOUND);
        }
        let deleted = [ask(&w, Method::DELETE, "/tasks/nope").await.0, ask(&w, Method::DELETE, "/tasks/by-hand").await.0];
        assert_eq!(deleted, [StatusCode::NOT_FOUND, StatusCode::OK]);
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
