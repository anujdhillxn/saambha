//! What the skills' scripts do and write, and the logs, over the API (API-17, API-19 to API-21).

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as Id, RawQuery, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use futures_util::stream::unfold;
use json_blocks::{Mode, Slot};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::events::{problem, sse};
use super::request::{optional, text, value};
use super::{Refusal, Shared, blocking, error, failed};
use crate::file_watch::FileWatch;
use crate::refs;

/// Runs an action to its end, even if its client gives up: it may be halfway through a change.
pub(super) async fn act(State(s): Shared, Id(name): Id<String>, body: Bytes) -> Result<Json<Value>, Refusal> {
    let run = s.actions().dispatch(&name, optional(&body)?).ok_or_else(|| error(StatusCode::NOT_FOUND, &format!("No skill has the action {name}")))?;
    let output = tokio::spawn(run).await.map_err(|e| failed(&e.to_string()))?.map_err(|why| failed(&why))?;
    Ok(Json(json!({ "output": output })))
}

pub(super) async fn providers(State(s): Shared) -> Result<Json<Value>, Refusal> {
    blocking(s, |s| {
        let mode = |mode| match mode {
            Mode::Once => "once",
            Mode::Stream => "stream",
        };
        Json(s.providers().modes().map(|(name, its)| json!({ "name": name, "mode": mode(its) })).collect())
    }).await
}

fn no_provider(name: &str) -> Refusal {
    error(StatusCode::NOT_FOUND, &format!("No skill has the data provider {name}"))
}

/// Runs a data provider once, stopped if its client gives up.
pub(super) async fn provide(State(s): Shared, Id(name): Id<String>, body: Bytes) -> Result<Json<Value>, Refusal> {
    let (given, providers) = (optional(&body)?, s.providers());
    match providers.mode(&name) {
        None => return Err(no_provider(&name)),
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

/// Runs a data provider, sending each value as it gives it, stopped if its client goes.
pub(super) async fn stream(State(s): Shared, Id(name): Id<String>, body: Bytes) -> Result<impl IntoResponse, Refusal> {
    let (given, (give, gave)) = (optional(&body)?, mpsc::unbounded_channel());
    let last = give.clone();
    let provide = s.providers().provide(&name, given, Box::new(move |data| {
        let _ = give.send(data);
    })).ok_or_else(|| no_provider(&name))?;
    let run = Box::pin(async move {
        if let Err(why) = provide.await {
            let _ = last.send(Err(why));
        }
    });
    // It runs only while its client waits for more, so one that reads slowly slows it instead of piling up its data.
    Ok(sse(unfold((run, false, gave), |(mut run, mut ended, mut gave)| async move {
        loop {
            tokio::select! {
                biased;
                data = gave.recv() => {
                    let event = data?.map_or_else(|why| problem(&why), |data| ("data", json!({ "data": data })));
                    return Some((event, (run, ended, gave)));
                }
                () = &mut run, if !ended => ended = true,
            }
        }
    })))
}

fn asked_path(query: &RawQuery) -> Result<String, Refusal> {
    text(query, "path").filter(|path| !path.is_empty()).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Say which file, as path"))
}

pub(super) async fn read_ref(State(s): Shared, query: RawQuery) -> Result<Json<Slot>, Refusal> {
    let path = asked_path(&query)?;
    blocking(s, move |s| {
        s.find_ref(&path).map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
        s.read_ref(&path).map(Json).map_err(|why| error(StatusCode::UNPROCESSABLE_ENTITY, &why))
    }).await?
}

/// A live ref's slot, now and each time its file changes.
pub(super) async fn follow_ref(State(s): Shared, query: RawQuery) -> Result<impl IntoResponse, Refusal> {
    let path = asked_path(&query)?;
    let (path, watch) = blocking(s.clone(), move |s| {
        s.check_ref(&path).map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
        let watch = FileWatch::new(path.as_ref()).map_err(|e| failed(&format!("Can't watch {path}: {e}")))?;
        Ok((path, watch))
    }).await??;
    Ok(sse(unfold((s, path, watch, None), |(s, path, mut watch, mut last)| async move {
        loop {
            if last.is_some() {
                watch.changed().await.inspect_err(|e| log::warn!("Can't go on watching {path}: {e}")).ok()?;
            }
            let read = path.clone();
            let now = blocking(s.clone(), move |s| (refs::modified(&read), s.read_ref(&read))).await.ok()?;
            // Writing a file tells of it more than once.
            if last.as_ref() != Some(&now) {
                let event = match &now.1 {
                    Ok(slot) => ("ref", json!(slot)),
                    Err(why) => problem(why),
                };
                last = Some(now);
                return Some((event, (s, path, watch, last)));
            }
        }
    })))
}

/// The log's text, from the offset asked for on, as it's written.
pub(super) async fn follow_logs(State(s): Shared, query: RawQuery) -> Result<impl IntoResponse, Refusal> {
    let offset = value(&query, "offset")?;
    let tail = blocking(s, move |s| s.log.follow(offset)).await?.map_err(|e| failed(&format!("Can't watch the log: {e}")))?;
    Ok(sse(unfold(tail, |mut tail| async move {
        let (text, offset) = tail.next().await.inspect_err(|e| log::warn!("Can't go on watching the log: {e}")).ok()?;
        Some((("log", json!({ "text": text, "offset": offset })), tail))
    })))
}

pub(super) async fn logs(State(s): Shared, query: RawQuery) -> Result<Json<Value>, Refusal> {
    let offset = value(&query, "offset")?;
    let (text, offset) = blocking(s, move |s| s.log.read(offset)).await?;
    Ok(Json(json!({ "text": text, "offset": offset })))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use axum::http::Method;
    use tokio::io::AsyncWriteExt;
    use tower::ServiceExt;

    use super::super::events::tests::Events;
    use super::super::router;
    use super::super::tests::{ask, local, read, send, serve_as, soon};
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
    async fn data_providers_are_listed_by_name() {
        assert_eq!(read(&world(), "/providers").await, (StatusCode::OK, json!([])));
        let w = with_skill("data:\n  watch: {run: [sh, list.sh], stream: true}\n  list: [sh, list.sh]", &[("list.sh", "cat")]);
        assert_eq!(read(&w, "/providers").await, (StatusCode::OK, json!([{ "name": "jobs.list", "mode": "once" }, { "name": "jobs.watch", "mode": "stream" }])));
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

    // API-19
    #[tokio::test]
    async fn a_data_provider_is_streamed_till_it_ends() {
        let w = with_skill("data:\n  list: [sh, list.sh]\n  bad: [sh, bad.sh]\n  live: {run: [sh, live.sh], stream: true}",
                           &[("list.sh", "cat"), ("bad.sh", "echo no >&2; exit 1"), ("live.sh", "cat; echo; echo oops; echo 2; echo offline >&2; exit 1")]);
        let streamed = async |name: &str| {
            let mut events = Events::open(&w, Method::POST, &format!("/providers/jobs.{name}/stream")).await;
            let mut all = Vec::new();
            while let Some(event) = events.next().await {
                all.push(event);
            }
            all
        };
        let gave = |data: Value| ("data".to_string(), json!({ "data": data }));
        let wrong = |why: &str| ("error".to_string(), json!({ "detail": why }));

        assert_eq!(streamed("list").await, [gave(json!({}))]);
        assert_eq!(streamed("bad").await, [wrong("no")]);
        let live = streamed("live").await;
        assert_eq!((live.len(), &live[0], &live[2], &live[3]), (4, &gave(json!({})), &gave(json!(2)), &wrong("offline")));
        assert!(live[1].0 == "error" && live[1].1["detail"].as_str().unwrap().contains("isn't JSON"), "{live:?}");

        assert_eq!(ask(&w, Method::POST, "/providers/jobs.nope/stream").await.0, StatusCode::NOT_FOUND);
        let mut request = axum::extract::Request::builder().method(Method::POST).uri("/providers/jobs.live/stream").body(axum::body::Body::from("{")).unwrap();
        request.extensions_mut().insert(axum::extract::ConnectInfo(std::net::SocketAddr::new(local(), 50000)));
        assert_eq!(router(w.services.clone()).oneshot(request).await.unwrap().status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    // API-19
    #[tokio::test]
    async fn a_data_provider_ends_with_all_it_started_as_its_client_goes() {
        let script = "sleep 300 & echo $! > next; mv next $0.pid; echo 1; wait";
        let w = with_skill("data:\n  once: [sh, once.sh]\n  live: {run: [sh, live.sh], stream: true}", &[("once.sh", script), ("live.sh", script)]);
        let address = serve_as(&w, local()).await;
        for name in ["once", "live"] {
            let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
            client.write_all(format!("POST /providers/jobs.{name}/stream HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n").as_bytes()).await.unwrap();
            let pid = w.services.skills_dir.own().join("jobs").join(format!("{name}.sh.pid"));
            soon(|| pid.exists()).await;
            let process = format!("/proc/{}/stat", std::fs::read_to_string(pid).unwrap().trim());
            let runs = || std::fs::read_to_string(&process).is_ok_and(|stat| !stat.contains(") Z "));
            assert!(runs(), "{name}");

            drop(client);

            soon(|| !runs()).await;
        }
    }

    // API-20
    #[tokio::test]
    async fn a_ref_is_followed_as_its_file_changes() {
        let w = world();
        let at = |file: &str| w.dir.path().join(file);
        std::fs::create_dir_all(at("refs")).unwrap();
        let path = |file: &str| format!("/refs/stream?path={}/{file}", w.dir.path().display());
        let text = |text: &str| format!(r#"{{"type": "text", "text": "{text}"}}"#);
        let mut events = Events::open(&w, Method::GET, &path("refs/a.json")).await;
        let mut next = async || events.next().await.unwrap();
        let slot = |(name, slot): (String, Value)| (name, slot["snapshot"]["text"].as_str().map(String::from));
        let shows = |text: &str| ("ref".to_string(), Some(text.to_string()));

        assert!(next().await.1["detail"].as_str().unwrap().contains("isn't a file"));
        std::fs::write(at("refs/a.json"), text("one")).unwrap();
        assert_eq!(slot(next().await), shows("one"));
        std::fs::write(at("refs/b.json"), text("two")).unwrap();
        std::fs::rename(at("refs/b.json"), at("refs/a.json")).unwrap();
        assert_eq!(slot(next().await), shows("two"));
        std::fs::write(at("refs/a.json"), "{").unwrap();
        assert!(next().await.1["detail"].as_str().unwrap().contains("isn't JSON"));
        std::fs::remove_file(at("refs/a.json")).unwrap();
        assert_eq!(next().await.0, "error");
        std::fs::write(at("refs/a.json"), text("three")).unwrap();
        assert_eq!(slot(next().await), shows("three"));
        assert!(events.quiet().await);
    }

    // API-20
    #[tokio::test]
    async fn a_ref_is_followed_only_in_the_folders_theyre_kept_in() {
        let w = world();
        std::fs::create_dir_all(w.dir.path().join("refs")).unwrap();
        for (link, to) in [("out.json", "../outside.json"), ("up.json", "../none.json")] {
            std::os::unix::fs::symlink(to, w.dir.path().join("refs").join(link)).unwrap();
        }
        std::fs::write(w.dir.path().join("outside.json"), r#"{"type": "text", "text": "x"}"#).unwrap();

        for file in ["outside.json", "none.json", "refs/../none.json", "refs/none/a.json", "refs/out.json", "refs/up.json"] {
            assert_eq!(read(&w, &format!("/refs/stream?path={}/{file}", w.dir.path().display())).await.0, StatusCode::BAD_REQUEST, "{file}");
        }
        assert_eq!(read(&w, "/refs/stream").await.0, StatusCode::BAD_REQUEST);
    }

    // API-21
    #[tokio::test]
    async fn the_log_is_streamed_from_the_offset_on() {
        let w = world();
        let log = w.dir.path().join("saambha.log");
        std::fs::write(&log, "one\ntwo\n").unwrap();
        let first = async |query: &str| Events::open(&w, Method::GET, &format!("/logs/stream{query}")).await.next().await.unwrap();
        let line = |text: &str, offset: u64| ("log".to_string(), json!({ "text": text, "offset": offset }));
        assert_eq!((first("").await, first("?offset=4").await, first("?offset=99").await), (line("one\ntwo\n", 8), line("two\n", 8), line("one\ntwo\n", 8)));

        let mut events = Events::open(&w, Method::GET, "/logs/stream?offset=8").await;
        assert!(events.quiet().await, "there's nothing yet");
        std::fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"three\n").unwrap();
        assert_eq!(events.next().await, Some(line("three\n", 14)));
        assert_eq!(read(&w, "/logs/stream?offset=x").await.0, StatusCode::BAD_REQUEST);
    }
}
