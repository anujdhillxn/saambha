//! The artifacts, over the API (specs/artifacts.md, ART-2).

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as Id, RawQuery, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::request::{body, optional, value};
use super::{Refusal, Shared, blocking, error, failed, ok};
use crate::artifact_chats::Chats;
use crate::artifacts::{Artifact, Listed, Revision};

#[derive(Deserialize)]
pub(super) struct ArtifactRequest {
    title: String,
    subtitle: Option<String>,
    body: Value,
    data: Option<Value>,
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
    if blocking(s, move |s| s.refresh_artifact(&slug)).await? { Ok(ok()) } else { Err(unknown()) }
}

/// Deletes an artifact, unless it's been saved since ?version, if that's given.
pub(super) async fn delete(State(s): Shared, Id(slug): Id<String>, query: RawQuery) -> Result<Json<Value>, Refusal> {
    let version = value::<i64>(&query, "version")?;
    if version.is_some_and(|version| version < 1) {
        return Err(error(StatusCode::BAD_REQUEST, "version must be at least 1"));
    }
    blocking(s, move |s| {
        if s.delete_artifact(&slug, version).map_err(|why| failed(&why))? {
            return Ok(ok());
        }
        Err(s.artifacts.get(&slug).map_or_else(unknown, |latest| error(StatusCode::CONFLICT, &format!("It's changed since: it's at version {}", latest.version))))
    }).await?
}

pub(super) async fn restore(State(s): Shared, Id((slug, version)): Id<(String, String)>) -> Result<Json<Artifact>, Refusal> {
    let Ok(version) = version.parse() else { return Err(unknown()) };
    blocking(s, move |s| s.restore_artifact(&slug, version)).await?.map_err(|why| failed(&why))?.map(Json).ok_or_else(unknown)
}

pub(super) async fn chats(State(s): Shared, Id(slug): Id<String>) -> Result<Json<Value>, Refusal> {
    blocking(s, move |s| {
        s.artifacts.get(&slug).ok_or_else(unknown)?;
        let chats = s.chats_of_artifact(&slug);
        Ok(Json(json!({ "chats": s.overview().side_chats(&chats), "owned": chats.owned, "selected": chats.selected })))
    }).await?
}

#[derive(Deserialize)]
struct ChatRequest {
    conversation: Option<String>,
}

/// Selects a new conversation for an artifact or, given one of the user's own, moves that there.
pub(super) async fn add_chat(State(s): Shared, Id(slug): Id<String>, body: Bytes) -> Result<Json<Value>, Refusal> {
    let ChatRequest { conversation } = optional(&body)?;
    blocking(s, move |s| {
        s.artifacts.get(&slug).ok_or_else(unknown)?;
        let conversation = match conversation {
            None => s.new_artifact_conversation(&slug, &s.chats_of_artifact(&slug).selected),
            Some(conversation) => {
                if !s.knows(&conversation) {
                    return Err(unknown_chat());
                }
                if !s.overview().is_own(&conversation) || !s.move_to_artifact(&conversation, &slug) {
                    return Err(error(StatusCode::CONFLICT, "Only one of the user's own conversations can be moved to an artifact"));
                }
                conversation
            }
        };
        s.status.changed();
        let Chats { owned, selected } = s.chats_of_artifact(&slug);
        Ok(Json(json!({ "conversation": conversation, "owned": owned, "selected": selected })))
    }).await?
}

#[derive(Deserialize)]
pub(super) struct SelectRequest {
    conversation: String,
}

pub(super) async fn select_chat(State(s): Shared, Id(slug): Id<String>, request: Result<Json<SelectRequest>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    let SelectRequest { conversation } = body(request)?;
    blocking(s, move |s| {
        s.artifacts.get(&slug).ok_or_else(unknown)?;
        if !s.chats_of_artifact(&slug).owns(&conversation) {
            return Err(unknown_chat());
        }
        s.artifact_chats.select(&slug, &conversation);
        s.status.changed();
        Ok(ok())
    }).await?
}

fn unknown_chat() -> Refusal {
    error(StatusCode::NOT_FOUND, "No such conversation")
}

#[cfg(test)]
mod tests {
    use axum::http::Method;

    use super::super::tests::{ask, call, local, read, send};
    use super::*;
    use crate::services::fakes::{World, world};

    async fn save(w: &World, slug: &str, request: Value) -> (StatusCode, Value) {
        call(w, Method::PUT, &format!("/artifacts/{slug}"), Some(request), local()).await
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

    fn text(text: &str) -> Value {
        json!({ "title": text, "body": { "type": "text", "text": text } })
    }

    // API-14, ART-2
    #[tokio::test]
    async fn an_artifact_is_deleted_only_at_the_version_expected_and_an_earlier_one_restored() {
        let w = world();
        save(&w, "jobs", text("one")).await;
        save(&w, "jobs", text("two")).await;

        let (status, restored) = ask(&w, Method::POST, "/artifacts/jobs/versions/1/restore").await;
        assert_eq!((status, &restored["title"], &restored["version"], &restored["versions"]), (StatusCode::OK, &json!("one"), &json!(3), &json!([3, 2, 1])));
        for path in ["/artifacts/jobs/versions/9/restore", "/artifacts/other/versions/1/restore", "/artifacts/jobs/versions/x/restore"] {
            assert_eq!(ask(&w, Method::POST, path).await.0, StatusCode::NOT_FOUND, "{path}");
        }

        for (query, status) in [("jobs?version=2", StatusCode::CONFLICT), ("jobs?version=0", StatusCode::BAD_REQUEST), ("other?version=1", StatusCode::NOT_FOUND)] {
            assert_eq!(ask(&w, Method::DELETE, &format!("/artifacts/{query}")).await.0, status, "{query}");
        }
        assert_eq!(read(&w, "/artifacts/jobs").await.0, StatusCode::OK);
        assert_eq!(ask(&w, Method::DELETE, "/artifacts/jobs?version=3").await, (StatusCode::OK, json!({ "ok": true })));
        assert_eq!(read(&w, "/artifacts/jobs").await.0, StatusCode::NOT_FOUND);
    }

    // API-14, ART-14, ART-17
    #[tokio::test]
    async fn an_artifacts_chats_are_added_moved_there_and_selected() {
        let w = world();
        save(&w, "jobs", text("one")).await;
        send(&w, Method::POST, "/commands", json!({ "text": "mine", "speak": "none" })).await;
        let mine = w.services.open.shown().unwrap();
        let path = "/artifacts/jobs/chats";

        let (status, first) = read(&w, path).await;
        let empty = first["selected"].clone();
        assert_eq!((status, &first["owned"], &first["chats"][0]["session"]), (StatusCode::OK, &json!([empty]), &empty));
        assert_eq!(ask(&w, Method::POST, path).await, (StatusCode::OK, json!({ "conversation": empty, "owned": [empty], "selected": empty })));

        let move_there = || send(&w, Method::POST, path, json!({ "conversation": mine }));
        assert_eq!(move_there().await, (StatusCode::OK, json!({ "conversation": mine, "owned": [empty, mine], "selected": mine })));
        assert_eq!(move_there().await.0, StatusCode::CONFLICT);
        assert_eq!(send(&w, Method::POST, path, json!({ "conversation": "nope" })).await.0, StatusCode::NOT_FOUND);
        assert_eq!(send(&w, Method::POST, path, json!({})).await.1["owned"].as_array().unwrap().len(), 3);

        let select = async |slug: &str, conversation: &str| send(&w, Method::PUT, &format!("/artifacts/{slug}/chats/selected"), json!({ "conversation": conversation })).await;
        assert_eq!(select("jobs", &mine).await, (StatusCode::OK, json!({ "ok": true })));
        assert_eq!(read(&w, path).await.1["selected"], json!(mine));
        assert_eq!((select("jobs", "nope").await.0, select("other", &mine).await.0), (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND));
        assert_eq!((read(&w, "/artifacts/other/chats").await.0, ask(&w, Method::POST, "/artifacts/other/chats").await.0), (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND));
    }
}
