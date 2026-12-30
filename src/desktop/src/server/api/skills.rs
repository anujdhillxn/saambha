//! What the skills' scripts do and write, and the logs, over the API (API-17).

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as Id, RawQuery, State};
use axum::http::StatusCode;
use json_blocks::{Mode, Slot};
use serde_json::{Value, json};

use super::request::{optional, text, value};
use super::{Refusal, Shared, blocking, error, failed};

/// Runs an action to its end, even if its client gives up: it may be halfway through a change.
pub(super) async fn act(State(s): Shared, Id(name): Id<String>, body: Bytes) -> Result<Json<Value>, Refusal> {
    let run = s.actions().dispatch(&name, optional(&body)?).ok_or_else(|| error(StatusCode::NOT_FOUND, &format!("No skill has the action {name}")))?;
    let output = tokio::spawn(run).await.map_err(|e| failed(&e.to_string()))?.map_err(|why| failed(&why))?;
    Ok(Json(json!({ "output": output })))
}

/// Runs a data provider once, stopped if its client gives up.
pub(super) async fn provide(State(s): Shared, Id(name): Id<String>, body: Bytes) -> Result<Json<Value>, Refusal> {
    let (given, providers) = (optional(&body)?, s.providers());
    match providers.mode(&name) {
        None => return Err(error(StatusCode::NOT_FOUND, &format!("No skill has the data provider {name}"))),
        Some(Mode::Stream) => return Err(error(StatusCode::BAD_REQUEST, &format!("{name} streams its data, so it can't be run once"))),
        Some(Mode::Once) => {}
    }
    let gave: Arc<Mutex<Option<Result<Value, String>>>> = Arc::default();
    let give = Box::new({
        let gave = gave.clone();
        move |data| *gave.lock().unwrap() = Some(data)
    });
    providers.provide(&name, given, give).expect("it's registered").await.map_err(|why| failed(&why))?;
    let data = gave.lock().unwrap().take().unwrap_or_else(|| Err(format!("{name} gave no data")));
    data.map(|data| Json(json!({ "data": data }))).map_err(|why| failed(&why))
}

pub(super) async fn read_ref(State(s): Shared, query: RawQuery) -> Result<Json<Slot>, Refusal> {
    let path = text(&query, "path").filter(|path| !path.is_empty()).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Say which file, as path"))?;
    blocking(s, move |s| {
        s.find_ref(&path).map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
        s.read_ref(&path).map(Json).map_err(|why| error(StatusCode::UNPROCESSABLE_ENTITY, &why))
    }).await?
}

pub(super) async fn logs(State(s): Shared, query: RawQuery) -> Result<Json<Value>, Refusal> {
    let offset = value(&query, "offset")?;
    let (text, offset) = blocking(s, move |s| s.log.read(offset)).await?;
    Ok(Json(json!({ "text": text, "offset": offset })))
}

#[cfg(test)]
mod tests {
    use axum::http::Method;

    use super::super::tests::{ask, read, send};
    use super::*;
    use crate::services::fakes::{World, world};

    /// A world whose skill "jobs" has [scripts], each as its name, how SKILL.md declares it and what it runs.
    fn with_skill(frontmatter: &str, scripts: &[(&str, &str)]) -> World {
        let w = world();
        let skill = w.services.skills_dir.own().join("jobs");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), format!("---\n{frontmatter}\n---\n")).unwrap();
        for (name, script) in scripts {
            std::fs::write(skill.join(name), script).unwrap();
        }
        w
    }

    // API-17
    #[tokio::test]
    async fn a_skills_action_runs_with_the_body_and_its_output_comes_back() {
        let w = with_skill("actions:\n  mark: [sh, mark.sh]\n  fail: [sh, fail.sh]", &[("mark.sh", "cat"), ("fail.sh", "echo no >&2; exit 1")]);

        let (status, ran) = send(&w, Method::POST, "/actions/jobs.mark", json!({ "id": 7 })).await;
        assert_eq!((status, ran["output"].as_str().unwrap().contains("\"id\":7")), (StatusCode::OK, true), "{ran}");
        assert_eq!(ask(&w, Method::POST, "/actions/jobs.mark").await.0, StatusCode::OK);
        let (status, failed) = ask(&w, Method::POST, "/actions/jobs.fail").await;
        assert_eq!((status, failed["detail"].as_str().unwrap().contains("no")), (StatusCode::INTERNAL_SERVER_ERROR, true));
        assert_eq!(ask(&w, Method::POST, "/actions/jobs.nope").await.0, StatusCode::NOT_FOUND);
    }

    // API-17
    #[tokio::test]
    async fn a_data_provider_runs_once_unless_it_streams() {
        let w = with_skill("data:\n  list: [sh, list.sh]\n  bad: [sh, bad.sh]\n  live: {run: [sh, list.sh], stream: true}", &[("list.sh", "cat"), ("bad.sh", "echo no >&2; exit 1")]);

        assert_eq!(send(&w, Method::POST, "/providers/jobs.list", json!({ "state": "open" })).await, (StatusCode::OK, json!({ "data": { "state": "open" } })));
        assert_eq!(ask(&w, Method::POST, "/providers/jobs.list").await, (StatusCode::OK, json!({ "data": {} })));
        for (name, status) in [("live", StatusCode::BAD_REQUEST), ("bad", StatusCode::INTERNAL_SERVER_ERROR), ("nope", StatusCode::NOT_FOUND)] {
            assert_eq!(ask(&w, Method::POST, &format!("/providers/jobs.{name}")).await.0, status, "{name}");
        }
    }

    // API-17
    #[tokio::test]
    async fn a_ref_is_read_only_from_the_folders_theyre_kept_in() {
        let w = world();
        let refs = w.dir.path().join("refs");
        std::fs::create_dir_all(&refs).unwrap();
        for (file, text) in [("refs/a b.json", r#"{"type": "text", "text": "x"}"#), ("refs/bad.json", "{"), ("outside.json", r#"{"type": "text", "text": "x"}"#)] {
            std::fs::write(w.dir.path().join(file), text).unwrap();
        }
        let get = async |file: &str| read(&w, &format!("/refs?path={}/{file}", w.dir.path().display())).await;

        let (status, slot) = get("refs/a%20b.json").await;
        assert_eq!((status, slot.is_object()), (StatusCode::OK, true));
        assert!(slot.to_string().contains("\"x\""), "{slot}");
        assert_eq!(get("refs/bad.json").await.0, StatusCode::UNPROCESSABLE_ENTITY);
        for file in ["outside.json", "refs/../outside.json", "refs/none.json"] {
            assert_eq!(get(file).await.0, StatusCode::BAD_REQUEST, "{file}");
        }
        assert_eq!(read(&w, "/refs").await.0, StatusCode::BAD_REQUEST);
    }

    // API-17
    #[tokio::test]
    async fn logs_are_read_on_from_where_they_were() {
        let w = world();
        let log = w.dir.path().join("saambha.log");
        std::fs::write(&log, "one\n").unwrap();
        assert_eq!(read(&w, "/logs").await, (StatusCode::OK, json!({ "text": "one\n", "offset": 4 })));
        std::fs::write(&log, "one\ntwo\n").unwrap();
        assert_eq!(read(&w, "/logs?offset=4").await.1, json!({ "text": "two\n", "offset": 8 }));
        assert_eq!(read(&w, "/logs?offset=99").await.1["text"], "one\ntwo\n");
        assert_eq!(read(&w, "/logs?offset=-1").await.0, StatusCode::BAD_REQUEST);
    }
}
