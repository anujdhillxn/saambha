//! The conversations, their exchanges, and what each runs with, over the API (API-13).

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as Id, RawQuery, State};
use axum::http::StatusCode;
use json_blocks::{Slot, saved};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::request::{body, changes, given, optional, value};
use super::{Refusal, Shared, blocking, error, failed, ok};
use crate::agent::harnesses::Overrides;
use crate::agent::preferences::Picks;
use crate::history::{Entry, Summary};
use crate::refs;
use crate::listings::{Listing, NEW_CONVERSATION, Overview};
use crate::services::{Services, Undeletable};
use crate::settings::HISTORY_PAGE;

fn unknown() -> Refusal {
    error(StatusCode::NOT_FOUND, "No such conversation")
}

async fn known(s: &Arc<Services>, id: &str) -> Result<(), Refusal> {
    let id = id.to_string();
    if blocking(s.clone(), move |s| s.knows(&id)).await? { Ok(()) } else { Err(unknown()) }
}

/// [summary]'s conversation as the API lists it: one with no title yet is called what the chat calls it.
fn listed(overview: &Overview, summary: &Summary) -> Listing {
    named(overview.listing(summary))
}

fn named(mut listing: Listing) -> Listing {
    if listing.title.is_empty() {
        listing.title = NEW_CONVERSATION.into();
    }
    listing
}

pub(super) async fn list(State(s): Shared) -> Result<Json<Vec<Listing>>, Refusal> {
    blocking(s, |s| s.overview().listings().into_iter().map(named).collect()).await.map(Json)
}

pub(super) async fn get(State(s): Shared, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    blocking(s, move |s| {
        if !s.knows(&id) {
            return Err(unknown());
        }
        let overview = s.overview();
        let unsaid = Summary { session: id.clone(), title: String::new(), first_at: 0.0, last_at: 0.0, first_answered: false };
        let Listing { session, kind, title, first_at, last_at, first_answered, task, artifact, subtasks, .. } = listed(&overview, overview.summary(&id).unwrap_or(&unsaid));
        let worker = s.team.worker(&id).map(|worker| {
            let (harness, model) = worker.runs.unzip();
            json!({ "agent": worker.agent, "harness": harness, "model": model })
        });
        Ok(Json(json!({
            "session": session, "kind": kind, "title": title, "first_at": first_at, "last_at": last_at, "first_answered": first_answered,
            "branchable": overview.is_own(&id), "picks": s.picks_of(&id), "context": s.context(&id), "worker": worker,
            "run_task": task, "artifact": artifact, "subtasks": subtasks,
        })))
    }).await?
}

pub(super) async fn delete(State(s): Shared, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    blocking(s, move |s| match s.delete_conversation(&id) {
        Ok(()) => {
            s.status.changed();
            Ok(ok())
        }
        Err(Undeletable::Unknown) => Err(unknown()),
        Err(Undeletable::OfTask) => Err(error(StatusCode::CONFLICT, "A scheduled task's runs, and the subtasks they started, can't be deleted")),
    }).await?
}

pub(super) async fn stop(State(s): Shared, Id(id): Id<String>) -> Json<Value> {
    s.stop_in(&id);
    ok()
}

#[derive(Deserialize)]
struct BranchRequest {
    before: Option<i64>,
}

pub(super) async fn branch(State(s): Shared, Id(id): Id<String>, body: Bytes) -> Result<Json<Value>, Refusal> {
    let BranchRequest { before } = optional(&body)?;
    known(&s, &id).await?;
    // Apart from the request, so a client that gives up doesn't leave it half done.
    let branched = tokio::spawn(async move {
        let to = match before {
            Some(before) => s.branch_before(&id, before).await,
            None => Some(s.branch_off(&id).await.ok_or("The harness couldn't copy its session")?),
        };
        s.status.changed();
        Ok::<_, &str>(to)
    }).await.map_err(|e| failed(&e.to_string()))?;
    Ok(Json(json!({ "conversation": branched.map_err(failed)? })))
}

pub(super) async fn compact(State(s): Shared, Id(id): Id<String>) -> Result<Json<Value>, Refusal> {
    known(&s, &id).await?;
    tokio::spawn(async move { s.compact(&id).await }).await.map_err(|e| failed(&e.to_string()))?.map_err(|why| failed(&why))?;
    Ok(ok())
}

pub(super) async fn picks(State(s): Shared, Id(id): Id<String>) -> Result<Json<Picks>, Refusal> {
    known(&s, &id).await?;
    Ok(Json(s.picks_of(&id)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PicksPatch {
    #[serde(default, deserialize_with = "given")]
    harness: Option<String>,
    #[serde(default, deserialize_with = "given")]
    model: Option<String>,
    #[serde(default, deserialize_with = "given")]
    effort: Option<String>,
}

type Patch = Result<Json<Map<String, Value>>, JsonRejection>;

pub(super) async fn pick(State(s): Shared, Id(id): Id<String>, patch: Patch) -> Result<Json<Picks>, Refusal> {
    known(&s, &id).await?;
    if let Some(task) = s.team.task(&id) {
        return Err(error(StatusCode::BAD_REQUEST, &format!("{} runs as its AGENT.md says", task.agent)));
    }
    repick(&s, Some(&id), patch).await
}

pub(super) async fn pick_new(State(s): Shared, patch: Patch) -> Result<Json<Picks>, Refusal> {
    repick(&s, None, patch).await
}

async fn repick(s: &Services, id: Option<&str>, patch: Patch) -> Result<Json<Picks>, Refusal> {
    let PicksPatch { harness, model, effort } = changes(patch)?;
    let shown = s.open.shown().as_deref() == id;
    let picks = s.harnesses.repick(id, shown, &Overrides { harness, model, effort }).await.map_err(|why| error(StatusCode::BAD_REQUEST, &why))?;
    s.status.changed();
    Ok(Json(picks))
}

/// Which of a conversation's exchanges are asked for.
enum Cursor {
    Before(Option<i64>),
    From(i64, Option<i64>),
}

pub(super) async fn exchanges(State(s): Shared, Id(id): Id<String>, query: RawQuery) -> Result<Json<Value>, Refusal> {
    let refused = |why: &str| error(StatusCode::BAD_REQUEST, why);
    let at = |name| value::<i64>(&query, name);
    let limit = value::<u32>(&query, "limit")?.map_or(HISTORY_PAGE, |limit| limit as usize);
    if limit == 0 {
        return Err(refused("limit must be at least 1"));
    }
    let cursor = match (at("before")?, at("after")?, at("from")?, at("to")?) {
        (before, None, None, None) => Cursor::Before(before),
        (None, Some(after), None, None) => Cursor::From(after.saturating_add(1), None),
        (None, None, Some(from), to) if to.is_none_or(|to| to >= from) => Cursor::From(from, to),
        (None, None, Some(_), _) => return Err(refused("to is before from")),
        (_, _, None, Some(_)) => return Err(refused("to needs from")),
        _ => return Err(refused("Give only one of before, after and from")),
    };
    known(&s, &id).await?;
    let page = blocking(s, move |s| match cursor {
        Cursor::Before(before) => s.history.page(&id, before, limit),
        Cursor::From(from, to) => s.history.forwards(&id, from, to, limit),
    }).await?;
    let entries: Vec<Value> = page.entries.iter().map(exchange).collect();
    Ok(Json(json!({ "entries": entries, "earlier": page.earlier, "later": page.later })))
}

fn exchange(Entry { id, time, said, reply, details, session: _, automatic, next, steps, usage, origin }: &Entry) -> Value {
    let whats: Vec<&str> = steps.iter().map(|step| step.what.as_str()).collect();
    let mut exchange = json!({ "id": id, "time": time, "said": said, "reply": reply, "details": details, "ui": saved::from_json(details), "automatic": automatic,
            "next": next, "steps": whats, "usage": usage, "origin": origin });
    if steps.iter().any(|step| step.command.is_some()) {
        exchange["step_commands"] = steps.iter().map(|step| step.command.as_deref()).collect();
    }
    exchange
}

/// The exchange [exchange] of the conversation [id], if it's there.
fn find(s: &Services, id: &str, exchange: &str) -> Result<i64, Refusal> {
    if !s.knows(id) {
        return Err(unknown());
    }
    let there = |exchange: &i64| s.history.forwards(id, *exchange, Some(*exchange), 1).entries.iter().any(|entry| entry.id == *exchange);
    exchange.parse().ok().filter(there).ok_or_else(|| error(StatusCode::NOT_FOUND, "No such exchange"))
}

#[derive(Deserialize)]
pub(super) struct CheckRequest {
    path: Vec<usize>,
    done: bool,
}

pub(super) async fn check(State(s): Shared, Id((id, exchange)): Id<(String, String)>, request: Result<Json<CheckRequest>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    let CheckRequest { path, done } = body(request)?;
    blocking(s, move |s| {
        let exchange = find(s, &id, &exchange)?;
        let details = s.set_done(&id, exchange, &path, done).ok_or_else(|| error(StatusCode::UNPROCESSABLE_ENTITY, "There's no check at that path"))?;
        s.status.changed();
        Ok(Json(json!({ "ui": saved::from_json(&details), "details": details })))
    }).await?
}

#[derive(Deserialize)]
pub(super) struct ChooseRequest {
    path: Vec<usize>,
    chosen: Vec<String>,
}

pub(super) async fn choose(State(s): Shared, Id((id, exchange)): Id<(String, String)>, request: Result<Json<ChooseRequest>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    let ChooseRequest { path, chosen } = body(request)?;
    blocking(s, move |s| {
        let exchange = find(s, &id, &exchange)?;
        let (details, answer) = s.choose(&id, exchange, &path, &chosen)
            .ok_or_else(|| error(StatusCode::UNPROCESSABLE_ENTITY, "There are no choices at that path, or that can't be chosen of them"))?;
        s.status.changed();
        Ok(Json(json!({ "ui": saved::from_json(&details), "details": details, "answer": answer })))
    }).await?
}

#[derive(Deserialize)]
pub(super) struct RefillRequest {
    path: Vec<usize>,
    slot: Slot,
}

pub(super) async fn refill(State(s): Shared, Id((id, exchange)): Id<(String, String)>, request: Result<Json<RefillRequest>, JsonRejection>) -> Result<Json<Value>, Refusal> {
    let RefillRequest { path, slot } = body(request)?;
    let refused = |why: &str| error(StatusCode::UNPROCESSABLE_ENTITY, why);
    blocking(s, move |s| {
        let exchange = find(s, &id, &exchange)?;
        refs::check_slot(&slot, &s.reply_rules()).map_err(|why| refused(&why))?;
        let details = s.refill(&id, exchange, &path, slot).ok_or_else(|| refused("There's no slot at that path"))?;
        s.status.changed();
        Ok(Json(json!({ "ui": saved::from_json(&details), "details": details })))
    }).await?
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use axum::http::Method;

    use super::super::tests::{ask, read, send, soon};
    use super::*;
    use crate::agent::{Context, ToolUse};
    use crate::services::fakes::{World, run_task, start, subtask, world};

    const NOT_FOUND: StatusCode = StatusCode::NOT_FOUND;
    const BAD: StatusCode = StatusCode::BAD_REQUEST;

    fn ok() -> (StatusCode, Value) {
        (StatusCode::OK, json!({ "ok": true }))
    }

    /// Says [text] in the conversation open, answered with [reply] if it's given.
    async fn say(w: &World, text: &str, reply: Option<Value>) {
        *w.assistant.reply.lock().unwrap() = reply.map(|reply| reply.to_string());
        w.now.fetch_add(1, Ordering::SeqCst);
        assert_eq!(send(w, Method::POST, "/commands", json!({ "text": text, "speak": "none" })).await.0, StatusCode::OK);
    }

    fn ids(page: &Value) -> Vec<i64> {
        page["entries"].as_array().unwrap().iter().map(|entry| entry["id"].as_i64().unwrap()).collect()
    }

    // API-13
    #[tokio::test]
    async fn conversations_are_listed_newest_first_with_what_they_are() {
        let w = world();
        assert_eq!(read(&w, "/conversations").await, (StatusCode::OK, json!([])));
        say(&w, "hi", None).await;
        let child = subtask(&w, "conv-1", "Look into it", None).await;
        soon(|| w.assistant.ran_in.lock().unwrap().len() >= 2).await;
        w.now.fetch_add(1, Ordering::SeqCst);
        run_task(&w.services, "jobs", "check").await;

        let listed = read(&w, "/conversations").await.1;

        let kinds: Vec<_> = listed.as_array().unwrap().iter().map(|c| (c["kind"].as_str().unwrap(), c["task"].clone())).collect();
        assert_eq!(kinds, [("task_run", json!("jobs")), ("own", Value::Null)]);
        let own = &listed[1];
        assert_eq!((&own["session"], &own["first_answered"], &own["agent"], &own["artifact"]), (&json!("conv-1"), &json!(true), &Value::Null, &Value::Null));
        assert_eq!((&own["subtasks"][0]["session"], &own["subtasks"][0]["agent"]), (&json!(child), &Value::Null));
        assert!(!own["title"].as_str().unwrap().is_empty() && own["first_at"].is_number() && own["last_at"].is_number());
    }

    // API-13
    #[tokio::test]
    async fn a_conversation_is_read_with_what_it_runs_with() {
        let w = world();
        *w.assistant.context.lock().unwrap() = Some(Context { used: 10, window: 100 });
        say(&w, "hi", None).await;

        let (status, detail) = read(&w, "/conversations/conv-1").await;

        assert_eq!((status, &detail["kind"], &detail["branchable"]), (StatusCode::OK, &json!("own"), &json!(true)));
        assert_eq!(detail["picks"], json!({ "harness": "builtin", "model": "gemma4:e4b", "effort": "off" }));
        assert_eq!(detail["context"], json!({ "used": 10, "window": 100 }));
        for (field, value) in [("worker", Value::Null), ("run_task", Value::Null), ("artifact", Value::Null), ("subtasks", json!([]))] {
            assert_eq!(detail.get(field), Some(&value), "{field}");
        }
    }

    // API-13, AGENT-1
    #[tokio::test]
    async fn an_agents_conversation_says_who_works_in_it_and_keeps_its_picks() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        let id = send(&w, Method::POST, "/commands", json!({ "text": "Look", "agent": "saambha-code", "speak": "none" })).await.1["conversation"].as_str().unwrap().to_string();
        let path = format!("/conversations/{id}");

        let detail = read(&w, &path).await.1;
        assert_eq!((&detail["worker"]["agent"], &detail["worker"]["harness"]), (&json!("saambha-code"), &detail["picks"]["harness"]));
        assert_eq!(send(&w, Method::PATCH, &format!("{path}/picks"), json!({ "harness": "builtin" })).await.0, BAD);
        assert_eq!(ask(&w, Method::DELETE, &path).await, ok());
        assert_eq!(read(&w, &path).await.0, NOT_FOUND);
    }

    // CHAT-44
    #[test]
    fn an_exchange_gives_the_commands_its_steps_have() {
        let mut entry = Entry { steps: vec!["read: a".into(), ToolUse { what: "Bash: Build".into(), command: Some("make\nmake install".into()) }], ..Entry::exchange(1.0, "hi", "Hello", "", "s1") };
        let given = exchange(&entry);
        assert_eq!((&given["steps"], &given["step_commands"]), (&json!(["read: a", "Bash: Build"]), &json!([null, "make\nmake install"])));

        entry.steps.pop();
        let given = exchange(&entry);
        assert_eq!((&given["steps"], given.get("step_commands")), (&json!(["read: a"]), None));
    }

    // API-13
    #[tokio::test]
    async fn whats_unknown_isnt_found() {
        let w = world();
        say(&w, "hi", None).await;
        for (method, path, body) in [
            (Method::GET, "nope", None), (Method::DELETE, "nope", None), (Method::POST, "nope/branch", None), (Method::POST, "nope/compact", None),
            (Method::GET, "nope/picks", None), (Method::PATCH, "nope/picks", Some(json!({}))), (Method::GET, "nope/exchanges", None),
            (Method::POST, "nope/exchanges/1/check", Some(json!({ "path": [], "done": true }))), (Method::POST, "conv-1/exchanges/99/check", Some(json!({ "path": [], "done": true }))),
            (Method::POST, "conv-1/exchanges/99/refill", Some(json!({ "path": [], "slot": { "path": "/a", "live": true, "modified": 1, "snapshot": { "type": "text", "text": "x" } } }))),
            (Method::POST, "conv-1/exchanges/x/choose", Some(json!({ "path": [], "chosen": ["a"] }))),
        ] {
            let path = format!("/conversations/{path}");
            let status = match body {
                Some(body) => send(&w, method, &path, body).await.0,
                None => ask(&w, method, &path).await.0,
            };
            assert_eq!(status, NOT_FOUND, "{path}");
        }
    }

    // API-13
    #[tokio::test]
    async fn a_conversation_is_deleted_unless_its_a_tasks_run_or_from_one() {
        let w = world();
        say(&w, "hi", None).await;
        run_task(&w.services, "jobs", "check").await;
        let run = w.services.tasks.runs("jobs")[0].clone();
        let child = subtask(&w, &run, "Look", None).await;
        soon(|| w.services.history.has(&child)).await;

        assert_eq!(ask(&w, Method::DELETE, "/conversations/conv-1").await, ok());
        assert_eq!((read(&w, "/conversations/conv-1").await.0, read(&w, "/status").await.1["open"].clone()), (NOT_FOUND, Value::Null));
        for id in [run, child] {
            assert_eq!(ask(&w, Method::DELETE, &format!("/conversations/{id}")).await.0, StatusCode::CONFLICT);
            assert_eq!(read(&w, &format!("/conversations/{id}")).await.0, StatusCode::OK);
        }
    }

    // API-13, CMD-4
    #[tokio::test]
    async fn stopping_a_conversation_stops_only_its_runs_and_speech() {
        let w = world();
        w.assistant.holding.store(true, Ordering::SeqCst);
        start(&w, json!({ "text": "one", "interrupt_speech": false })).await;
        start(&w, json!({ "text": "other", "history": false, "ui": false, "interrupt_speech": false })).await;
        soon(|| w.assistant.asked.lock().unwrap().len() == 2).await;

        assert_eq!(ask(&w, Method::POST, "/conversations/conv-1/stop").await, ok());

        soon(|| w.assistant.dropped.load(Ordering::SeqCst) == 1).await;
        assert_eq!(w.speaker.stops.load(Ordering::SeqCst), 1);
    }

    // API-13
    #[tokio::test]
    async fn a_conversation_is_branched_whole_or_before_an_exchange_and_compacted() {
        let w = world();
        say(&w, "one", None).await;
        say(&w, "two", None).await;
        let said = ids(&read(&w, "/conversations/conv-1/exchanges").await.1);

        assert_eq!(ask(&w, Method::POST, "/conversations/conv-1/branch").await, (StatusCode::OK, json!({ "conversation": "conv-2" })));
        assert_eq!(read(&w, "/status").await.1["open"], "conv-2");
        assert_eq!(send(&w, Method::POST, "/conversations/conv-1/branch", json!({ "before": said[1] })).await.1, json!({ "conversation": "conv-3" }));
        assert_eq!(read(&w, "/conversations/conv-3/exchanges").await.1["entries"].as_array().unwrap().len(), 1);
        w.services.harnesses.ran_with("conv-1", &crate::services::fakes::picks("claude", "haiku", "low"));
        assert_eq!(send(&w, Method::POST, "/conversations/conv-1/branch", json!({ "before": said[0] })).await, (StatusCode::OK, json!({ "conversation": null })));
        let status = read(&w, "/status").await.1;
        assert_eq!((&status["open"], &status["new_picks"]["harness"]), (&Value::Null, &json!("claude")));
        assert_eq!(send(&w, Method::POST, "/conversations/conv-1/branch", json!({ "before": "x" })).await.0, StatusCode::UNPROCESSABLE_ENTITY);

        assert_eq!(ask(&w, Method::POST, "/conversations/conv-2/compact").await, ok());
        assert_eq!(w.assistant.compacted.load(Ordering::SeqCst), 1);
    }

    // API-13, CHAT-11, CHAT-16
    #[tokio::test]
    async fn picks_are_read_and_changed_for_a_conversation_and_for_a_new_one() {
        let w = world();
        say(&w, "hi", None).await;
        let claude = json!({ "harness": "claude", "model": "haiku", "effort": "low" });
        let builtin = json!({ "harness": "builtin", "model": "gemma4:12b", "effort": "low" });

        assert_eq!(send(&w, Method::PATCH, "/conversations/conv-1/picks", json!({ "harness": "claude" })).await, (StatusCode::OK, claude.clone()));
        assert_eq!(read(&w, "/conversations/conv-1/picks").await, (StatusCode::OK, claude));
        assert_eq!(send(&w, Method::PATCH, "/picks", json!({ "model": "gemma4:12b", "effort": "low" })).await, (StatusCode::OK, builtin.clone()));
        assert_eq!(read(&w, "/status").await.1["new_picks"], builtin);

        for path in ["/picks", "/conversations/conv-1/picks"] {
            for wrong in [json!({ "harness": "nope" }), json!({ "model": "nope" }), json!({ "effort": "nope" }), json!({ "effort": null }), json!({ "colour": "red" })] {
                assert_eq!(send(&w, Method::PATCH, path, wrong.clone()).await.0, BAD, "{path} {wrong}");
            }
        }
        assert_eq!(read(&w, "/status").await.1["new_picks"], builtin);
    }

    // API-13
    #[tokio::test]
    async fn exchanges_come_a_page_at_a_time_from_either_end() {
        let w = world();
        for text in ["one", "two", "three", "four"] {
            say(&w, text, Some(json!({ "say": text, "reply": { "type": "text", "text": text } }))).await;
        }
        let page = async |query: &str| read(&w, &format!("/conversations/conv-1/exchanges{query}")).await;

        let (status, all) = page("").await;
        let id = ids(&all);
        assert_eq!((status, id.len(), &all["earlier"], &all["later"]), (StatusCode::OK, 4, &Value::Null, &json!(false)));
        let first = &all["entries"][0];
        assert_eq!((&first["said"], &first["reply"], &first["ui"]["type"], &first["automatic"]), (&json!("one"), &json!("one"), &json!("text"), &json!(false)));

        let last = page("?limit=2").await.1;
        assert_eq!((ids(&last), last["earlier"].is_number(), &last["later"]), (id[2..].to_vec(), true, &json!(false)));
        for (query, expected, later) in [
            (format!("?before={}&limit=1", id[2]), &id[1..2], None), (format!("?after={}&limit=2", id[0]), &id[1..3], Some(true)),
            (format!("?from={}", id[1]), &id[1..], Some(false)), (format!("?from={}&to={}", id[1], id[2]), &id[1..3], None),
        ] {
            let page = page(&query).await.1;
            assert_eq!(ids(&page), expected, "{query}");
            assert!(later.is_none_or(|later| page["later"] == later), "{query}: {page}");
        }
        for wrong in ["?limit=0", "?limit=x", "?before=1&after=2", "?after=1&from=2", "?to=3", "?after=1&to=2", "?from=x", "?from=3&to=2", "?before=9&from=1&to=2"] {
            assert_eq!(page(wrong).await.0, BAD, "{wrong}");
        }
    }

    // API-13
    #[tokio::test]
    async fn a_reply_is_ticked_and_answered_and_keeps_it() {
        let w = world();
        let asked = json!({ "type": "stack", "children": [{ "type": "check", "text": "Milk", "done": false }, { "type": "choices", "options": ["Red", "Blue"] }] });
        say(&w, "What to buy?", Some(json!({ "say": "These.", "reply": asked }))).await;
        let exchange = ids(&read(&w, "/conversations/conv-1/exchanges").await.1)[0];
        let path = format!("/conversations/conv-1/exchanges/{exchange}");

        let (status, ticked) = send(&w, Method::POST, &format!("{path}/check"), json!({ "path": [0], "done": true })).await;
        assert_eq!((status, &ticked["ui"]["children"][0]["done"], ticked["details"].is_string()), (StatusCode::OK, &json!(true), true), "{ticked}");
        let (status, chosen) = send(&w, Method::POST, &format!("{path}/choose"), json!({ "path": [1], "chosen": ["Blue"] })).await;
        assert_eq!((status, chosen["answer"].as_str().unwrap().contains("Blue")), (StatusCode::OK, true), "{chosen}");
        let kept = read(&w, "/conversations/conv-1/exchanges").await.1["entries"][0].clone();
        assert_eq!((&kept["ui"], &kept["details"]), (&chosen["ui"], &chosen["details"]));
        assert_eq!(kept["ui"]["children"][0]["done"], true);

        for (what, wrong) in [("check", json!({ "path": [9], "done": true })), ("check", json!({ "path": [1], "done": true })), ("check", json!({ "path": [0] })),
                              ("choose", json!({ "path": [0], "chosen": ["Red"] })), ("choose", json!({ "path": [1], "chosen": ["Green"] })), ("choose", json!({ "path": [1] }))] {
            assert_eq!(send(&w, Method::POST, &format!("{path}/{what}"), wrong.clone()).await.0, StatusCode::UNPROCESSABLE_ENTITY, "{what} {wrong}");
        }
    }

    // API-13, API-17
    #[tokio::test]
    async fn a_live_refs_slot_is_refilled_and_keeps_it() {
        let w = world();
        let file = w.dir.path().join("refs/a.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let write = |text: &str| std::fs::write(&file, json!({ "type": "stack", "children": [{ "type": "text", "text": text }] }).to_string()).unwrap();
        write("one");
        let written = json!({ "type": "stack", "children": [{ "type": "ref", "path": file, "live": true }, { "type": "text", "text": "beside" }] });
        say(&w, "Follow it", Some(json!({ "say": "Here.", "reply": written }))).await;
        let kept = async || read(&w, "/conversations/conv-1/exchanges").await.1["entries"][0].clone();
        let path = format!("/conversations/conv-1/exchanges/{}/refill", kept().await["id"]);
        write("two");
        let slot = read(&w, &format!("/refs?path={}", file.display())).await.1;

        for _ in 0..2 {
            let (status, refilled) = send(&w, Method::POST, &path, json!({ "path": [0], "slot": slot })).await;
            assert_eq!((status, &refilled["ui"]["children"][0]["snapshot"]), (StatusCode::OK, &slot["snapshot"]), "{refilled}");
            assert_eq!(kept().await["details"], refilled["details"]);
        }

        let source = json!({ "path": file, "live": true, "modified": 1 });
        let with = |snapshot: Value| { let mut slot = source.clone(); slot["snapshot"] = snapshot; slot };
        for wrong in [json!({ "path": [1], "slot": slot }), json!({ "path": [9], "slot": slot }), json!({ "path": [0], "slot": {} }), json!({ "path": [0] }), json!({ "slot": slot }),
                      json!({ "path": [0], "slot": with(json!({ "type": "nope" })) }), json!({ "path": [0], "slot": with(json!({ "type": "button", "label": "" })) }),
                      json!({ "path": [0], "slot": with(json!({ "type": "ref", "path": "/a", "live": true, "modified": 1, "snapshot": slot["snapshot"] })) }),
                      json!({ "path": [0], "slot": { "snapshot": slot["snapshot"] } })] {
            assert_eq!(send(&w, Method::POST, &path, wrong.clone()).await.0, StatusCode::UNPROCESSABLE_ENTITY, "{wrong}");
        }
    }
}
