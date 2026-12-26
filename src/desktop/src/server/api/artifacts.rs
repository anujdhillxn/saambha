//! The artifacts, over the API (specs/artifacts.md, ART-2).

use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as Id, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Refusal, Shared, body, error};
use crate::artifacts::{Artifact, Listed, Revision};
use crate::services::Services;

#[derive(Deserialize)]
pub(super) struct ArtifactRequest {
    title: String,
    subtitle: Option<String>,
    body: Value,
    data: Option<Value>,
}

/// What [work] comes to, off the runtime's one thread, as it reads and writes files.
async fn blocking<T: Send + 'static>(services: Arc<Services>, work: impl FnOnce(&Services) -> T + Send + 'static) -> Result<T, Refusal> {
    tokio::task::spawn_blocking(move || work(&services)).await.map_err(|e| failed(&e.to_string()))
}

fn failed(why: &str) -> Refusal {
    error(StatusCode::INTERNAL_SERVER_ERROR, why)
}

fn unknown() -> Refusal {
    error(StatusCode::NOT_FOUND, "No such artifact")
}

pub(super) async fn list(State(s): Shared) -> Result<Json<Vec<Listed>>, Refusal> {
    blocking(s, |s| s.artifacts.list()).await.map(Json)
}

pub(super) async fn get(State(s): Shared, Id(slug): Id<String>) -> Result<Json<Artifact>, Refusal> {
    blocking(s, move |s| s.artifacts.get(&slug)).await?.map(Json).ok_or_else(unknown)
}

pub(super) async fn revision(State(s): Shared, Id((slug, version)): Id<(String, String)>) -> Result<Json<Revision>, Refusal> {
    let Ok(version) = version.parse() else { return Err(unknown()) };
    blocking(s, move |s| s.artifacts.revision(&slug, version)).await?.map(Json).ok_or_else(unknown)
}

pub(super) async fn put(State(s): Shared, Id(slug): Id<String>, request: Result<Json<ArtifactRequest>, JsonRejection>) -> Result<Json<Artifact>, Refusal> {
    let ArtifactRequest { title, subtitle, body, data } = body(request)?;
    blocking(s, move |s| {
        let draft = s.draft_artifact(&slug, &title, &subtitle.unwrap_or_default(), body, data.unwrap_or_else(|| json!({}))).map_err(|why| error(StatusCode::UNPROCESSABLE_ENTITY, &why))?;
        s.save_artifact(&draft).map(Json).map_err(|why| failed(&why))
    }).await?
}

pub(super) async fn refresh(State(s): Shared, Id(slug): Id<String>) -> Result<Json<Value>, Refusal> {
    if blocking(s, move |s| s.refresh_artifact(&slug)).await? { Ok(Json(json!({ "ok": true }))) } else { Err(unknown()) }
}

pub(super) async fn delete(State(s): Shared, Id(slug): Id<String>) -> Result<Json<Value>, Refusal> {
    match blocking(s, move |s| s.delete_artifact(&slug, None)).await? {
        Ok(true) => Ok(Json(json!({ "ok": true }))),
        Ok(false) => Err(unknown()),
        Err(why) => Err(failed(&why)),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::Method;

    use super::super::tests::{call, local};
    use super::*;
    use crate::services::fakes::{World, world};

    async fn save(w: &World, slug: &str, request: Value) -> (StatusCode, Value) {
        call(w, Method::PUT, &format!("/artifacts/{slug}"), Some(request), local()).await
    }

    async fn read(w: &World, path: &str) -> (StatusCode, Value) {
        call(w, Method::GET, path, None, local()).await
    }

    // ART-2
    #[tokio::test]
    async fn an_artifact_is_saved_read_and_deleted() {
        let w = world();
        assert_eq!(read(&w, "/artifacts").await, (StatusCode::OK, json!([])));
        let text = |text: &str| json!({"type": "text", "text": text});

        let (status, saved) = save(&w, "jobs", json!({"title": "Jobs", "subtitle": "Open", "body": text("one")})).await;
        let first = json!({"slug": "jobs", "title": "Jobs", "subtitle": "Open", "body": text("one"), "data": {}, "version": 1, "updated_at": 1_000_000.0, "versions": [1]});
        assert_eq!((status, &saved), (StatusCode::OK, &first));
        assert_eq!(read(&w, "/artifacts/jobs").await, (StatusCode::OK, first));
        assert_eq!(save(&w, "jobs", json!({"title": "Jobs 2", "body": text("two")})).await.1["versions"], json!([2, 1]));

        assert_eq!(read(&w, "/artifacts").await.1, json!([{"slug": "jobs", "title": "Jobs 2", "subtitle": "", "version": 2, "updated_at": 1_000_000.0}]));
        assert_eq!(read(&w, "/artifacts/jobs/versions/1").await, (StatusCode::OK,
            json!({"slug": "jobs", "title": "Jobs", "subtitle": "Open", "body": text("one"), "data": {}, "version": 1, "created_at": 1_000_000.0})));
        assert_eq!(w.services.status.activity().artifacts, 2);

        let delete = || call(&w, Method::DELETE, "/artifacts/jobs", None, local());
        assert_eq!(delete().await, (StatusCode::OK, json!({"ok": true})));
        assert_eq!(delete().await.0, StatusCode::NOT_FOUND);
        assert_eq!(w.services.status.activity().artifacts, 3);
    }

    // ART-2, ART-7
    #[tokio::test]
    async fn an_artifact_has_its_data_and_is_refreshed() {
        let w = world();
        let data = json!({"a": {"value": {"b": 1}}});
        let saved = save(&w, "jobs", json!({"title": "Jobs", "body": {"type": "text", "text": "$a.b"}, "data": data})).await.1;
        assert_eq!((&saved["data"], &read(&w, "/artifacts/jobs/versions/1").await.1["data"]), (&data, &data));

        let refresh = async |slug: &str| call(&w, Method::POST, &format!("/artifacts/{slug}/refresh"), None, local()).await;
        assert_eq!(refresh("jobs").await, (StatusCode::OK, json!({"ok": true})));
        assert_eq!(refresh("other").await.0, StatusCode::NOT_FOUND);
        assert_eq!(w.services.status.activity().refreshed, [("jobs".to_string(), 1)].into());
    }

    // ART-2
    #[tokio::test]
    async fn whats_unknown_isnt_found() {
        let w = world();
        save(&w, "jobs", json!({"title": "Jobs", "body": {"type": "text", "text": "x"}})).await;
        for path in ["/artifacts/other", "/artifacts/other/versions/1", "/artifacts/jobs/versions/2", "/artifacts/jobs/versions/0", "/artifacts/jobs/versions/x"] {
            assert_eq!(read(&w, path).await.0, StatusCode::NOT_FOUND, "{path}");
        }
    }

    // ART-1, ART-2
    #[tokio::test]
    async fn what_isnt_valid_is_refused_and_not_saved() {
        let w = world();
        let body = json!({"type": "text", "text": "x"});
        for (slug, request) in [
            ("Jobs", json!({"title": "Jobs", "body": body})), ("jobs", json!({"title": "", "body": body})), ("jobs", json!({"body": body})),
            ("jobs", json!({"title": "Jobs"})), ("jobs", json!({"title": "Jobs", "body": {"type": "ref", "path": "/a.json"}})),
            ("jobs", json!({"title": "Jobs", "body": {"type": "button", "label": "Go", "action": "jobs.mark"}})),
            ("jobs", json!({"title": "Jobs", "body": body, "data": []})), ("jobs", json!({"title": "Jobs", "body": body, "data": {"a": {"source": "jobs.list"}}})),
            ("jobs", json!({"title": "Jobs", "body": {"type": "text", "text": "$a"}, "data": {"b": {"value": 1}}})),
        ] {
            let (status, refused) = save(&w, slug, request.clone()).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{slug} {request}");
            assert!(refused["detail"].is_string(), "{refused}");
        }
        assert_eq!((w.services.artifacts.list().len(), w.services.status.activity().artifacts), (0, 0));
    }

    // ART-1, ART-7, SKILL-7
    #[tokio::test]
    async fn an_artifact_can_trigger_a_skills_actions_and_show_its_data() {
        let w = world();
        let skill = w.services.skills_dir.own().join("jobs");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "---\nactions:\n  mark: [sh, mark.sh]\ndata:\n  list: [sh, mark.sh]\n---\n").unwrap();
        std::fs::write(skill.join("mark.sh"), "").unwrap();

        for (action, source, expected) in [("jobs.mark", "jobs.list", StatusCode::OK), ("jobs.list", "jobs.list", StatusCode::UNPROCESSABLE_ENTITY), ("jobs.mark", "jobs.mark", StatusCode::UNPROCESSABLE_ENTITY)] {
            let request = json!({"title": "Jobs", "body": {"type": "button", "label": "Go", "action": action}, "data": {"jobs": {"source": source}}});
            assert_eq!(save(&w, "jobs", request).await.0, expected, "{action} {source}");
        }
    }
}
