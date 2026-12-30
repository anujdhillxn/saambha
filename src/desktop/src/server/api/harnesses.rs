//! The harnesses with their models, the agents, the settings and the preferences, over the API (API-16).

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as Id, RawQuery, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::request::{changes, given, value};
use super::{Refusal, Shared, blocking, error, failed};
use crate::agent::harnesses::Role;
use crate::agent::preferences::{Pair, Properties, advanced_value};
use crate::agent::readiness;
use crate::services::Services;

type Patch = Result<Json<Map<String, Value>>, JsonRejection>;

fn refused(why: &str) -> Refusal {
    error(StatusCode::BAD_REQUEST, why)
}

fn unknown() -> Refusal {
    error(StatusCode::NOT_FOUND, "No such harness")
}

/// Every harness and, with ?probe=true, what each lacks to run a command.
pub(super) async fn list(State(s): Shared, query: RawQuery) -> Result<Json<Vec<Value>>, Refusal> {
    let probe = value(&query, "probe")?.unwrap_or(false);
    let (harnesses, offered) = (&s.harnesses, s.harnesses.names());
    let list = harnesses.all().into_iter().map(async |name| {
        let harness = harnesses.get(name).expect("one of the harnesses");
        let mut listed = json!({ "name": name, "installed": harness.installed(), "offered": offered.contains(&name),
                                 "default_model": harnesses.default_model(name), "efforts": harness.efforts });
        if probe {
            let unready = readiness::unready(&s.settings, name).await;
            listed["ready"] = json!(unready.is_none());
            listed["unready"] = json!(unready);
        }
        listed
    });
    // At once, as each sign-in check can take a while.
    Ok(Json(futures_util::future::join_all(list).await))
}

/// What's set for a model, with nothing left out.
fn shown(Properties { effort, auto_compact, hidden }: &Properties) -> Value {
    json!({ "effort": effort, "auto_compact": auto_compact, "hidden": hidden })
}

pub(super) async fn models(State(s): Shared, Id(name): Id<String>, query: RawQuery) -> Result<Json<Vec<Value>>, Refusal> {
    let all = value(&query, "all")?.unwrap_or(false);
    let harnesses = &s.harnesses;
    let harness = harnesses.get(&name).ok_or_else(unknown)?;
    let default = harnesses.default_model(&name);
    let holders = Role::ALL.map(|role| (role, harnesses.holder(role)));
    let models = harnesses.models_of(harness).await.into_iter().filter_map(|model| {
        let pair = Pair { harness: name.clone(), model };
        let properties = harnesses.properties(&pair);
        if properties.hidden && !all && pair.model != default {
            return None;
        }
        let roles: Vec<Role> = holders.iter().filter(|(_, holder)| holder.as_ref() == Some(&pair)).map(|(role, _)| *role).collect();
        Some(json!({ "name": pair.model, "properties": shown(&properties), "roles": roles }))
    });
    Ok(Json(models.collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelPatch {
    /// Null clears it, as it does [auto_compact].
    #[serde(default, deserialize_with = "given")]
    effort: Option<Option<String>>,
    #[serde(default, deserialize_with = "given")]
    auto_compact: Option<Option<f64>>,
    #[serde(default, deserialize_with = "given")]
    hidden: Option<bool>,
}

fn check_share(share: f64) -> Result<(), Refusal> {
    if share > 0. && share <= 1. { Ok(()) } else { Err(refused("auto_compact must be more than 0 and at most 1")) }
}

pub(super) async fn set_model(State(s): Shared, Id((name, model)): Id<(String, String)>, patch: Patch) -> Result<Json<Value>, Refusal> {
    let harness = s.harnesses.get(&name).ok_or_else(unknown)?;
    let ModelPatch { effort, auto_compact, hidden } = changes(patch)?;
    if let Some(Some(effort)) = &effort && !harness.efforts.contains(&effort.as_str()) {
        return Err(refused(&format!("{name} can't run at the effort {effort:?}: it runs at {}", harness.efforts.join(", "))));
    }
    if let Some(Some(share)) = auto_compact {
        check_share(share)?;
    }
    let pair = Pair { harness: name, model };
    s.harnesses.update_properties(&pair, |properties| {
        if let Some(effort) = effort { properties.effort = effort; }
        if let Some(share) = auto_compact { properties.auto_compact = share; }
        if let Some(hidden) = hidden { properties.hidden = hidden; }
    });
    s.status.changed();
    Ok(Json(shown(&s.harnesses.properties(&pair))))
}

/// The agents tasks can be handed to (`saambha agents`).
pub(super) async fn agents(State(s): Shared) -> Result<Json<Vec<Value>>, Refusal> {
    blocking(s, |s| {
        let agents = s.team.agents().map_err(|why| failed(&why))?;
        Ok(Json(agents.iter().map(|agent| {
            let d = &agent.definition;
            json!({
                "name": d.name, "description": d.description, "repo": agent.repo, "harness": d.harness, "model": s.team.model(agent),
                "network": d.network, "limits": { "cpus": d.limits.cpus, "memory_mb": d.limits.memory_mb }, "time_secs": d.time.map(|time| time.as_secs()),
                "tools": d.tools, "credentials": d.credentials, "writes": d.writes, "reads": d.reads,
            })
        }).collect()))
    }).await?
}

pub(super) async fn settings(State(s): Shared) -> Json<Value> {
    Json((*s.settings).clone().with_picks(&s.preferences).json())
}

pub(super) async fn preferences(State(s): Shared) -> Result<Json<Value>, Refusal> {
    kept(&s)
}

fn kept(s: &Services) -> Result<Json<Value>, Refusal> {
    let holder = |role| s.harnesses.holder(role);
    Ok(Json(json!({
        "auto_compact": s.auto_compact.global(),
        "roles": { "new_chats": holder(Role::NewChats), "titles": holder(Role::Titles), "tasks": holder(Role::Tasks) },
        "voice": s.preferences.voice(),
        "advanced": s.preferences.advanced().map_err(|why| failed(&why))?,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreferencesPatch {
    #[serde(default, deserialize_with = "given")]
    auto_compact: Option<f64>,
    #[serde(default)]
    roles: RolesPatch,
    #[serde(default)]
    voice: VoicePatch,
    #[serde(default)]
    advanced: Map<String, Value>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RolesPatch {
    #[serde(default, deserialize_with = "given")]
    new_chats: Option<Pair>,
    /// Null leaves it to its fallback, as it does [tasks].
    #[serde(default, deserialize_with = "given")]
    titles: Option<Option<Pair>>,
    #[serde(default, deserialize_with = "given")]
    tasks: Option<Option<Pair>>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoicePatch {
    #[serde(default, deserialize_with = "given")]
    disabled: Option<bool>,
    #[serde(default, deserialize_with = "given")]
    microphone: Option<String>,
    #[serde(default, deserialize_with = "given")]
    speaker: Option<String>,
    /// Null goes back to the voice the settings name.
    #[serde(default, deserialize_with = "given")]
    model: Option<Option<std::path::PathBuf>>,
}

/// Changes the preferences given, all of them or, if any can't be, none.
pub(super) async fn set_preferences(State(s): Shared, patch: Patch) -> Result<Json<Value>, Refusal> {
    let PreferencesPatch { auto_compact, roles, voice, advanced } = changes(patch)?;
    if let Some(share) = auto_compact {
        check_share(share)?;
    }
    let roles = [(Role::NewChats, roles.new_chats.map(Some)), (Role::Titles, roles.titles), (Role::Tasks, roles.tasks)];
    for (_, pair) in &roles {
        if let Some(Some(pair)) = pair {
            s.harnesses.check(pair).await.map_err(|why| refused(&why))?;
        }
    }
    let advanced: Vec<(String, Value)> = advanced.into_iter()
        .map(|(key, given)| advanced_value(&key, &given).map(|value| (key, value))).collect::<Result<_, _>>().map_err(|why| refused(&why))?;

    for (key, value) in advanced {
        s.preferences.set_advanced(&key, value).map_err(|e| failed(&format!("Can't keep the preferences: {e}")))?;
    }
    if let Some(share) = auto_compact {
        s.auto_compact.set_global(share);
    }
    for (role, pair) in roles {
        match pair {
            Some(Some(pair)) => s.harnesses.assign(role, &pair),
            Some(None) => s.harnesses.unassign(role),
            None => {}
        }
    }
    let VoicePatch { disabled, microphone, speaker, model } = voice;
    if disabled == Some(true) {
        s.speaker.stop();
    }
    if disabled.is_some() || microphone.is_some() || speaker.is_some() || model.is_some() {
        s.preferences.update_voice(|voice| {
            if let Some(disabled) = disabled { voice.disabled = disabled; }
            if let Some(microphone) = microphone { voice.microphone = microphone; }
            if let Some(speaker) = speaker { voice.speaker = speaker; }
            if let Some(model) = model { voice.model = model; }
        });
    }
    s.status.changed();
    kept(&s)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use axum::http::Method;

    use super::super::tests::{read, send};
    use super::*;
    use crate::services::fakes::{World, world};

    async fn patch(w: &World, path: &str, body: Value) -> (StatusCode, Value) {
        send(w, Method::PATCH, path, body).await
    }

    // API-16
    #[tokio::test]
    async fn harnesses_are_listed_and_say_whats_missing_only_when_probed() {
        let w = world();
        let (status, listed) = read(&w, "/harnesses").await;
        assert_eq!((status, &listed[1]), (StatusCode::OK, &json!({ "name": "claude", "installed": true, "offered": true, "default_model": "haiku", "efforts": ["low"] })));

        for harness in read(&w, "/harnesses?probe=true").await.1.as_array().unwrap() {
            assert_eq!(harness["ready"], harness["unready"].is_null(), "{harness}");
        }
        assert_eq!(read(&w, "/harnesses?probe=maybe").await.0, StatusCode::BAD_REQUEST);
    }

    // API-16, MODEL-2, MODEL-3, MODEL-4
    #[tokio::test]
    async fn a_models_properties_are_set_and_cleared_and_hidden_ones_left_out() {
        let w = world();
        let path = "/harnesses/builtin/models/gemma4:12b";
        let set = json!({ "effort": "low", "auto_compact": 0.5, "hidden": true });
        assert_eq!(patch(&w, path, set.clone()).await, (StatusCode::OK, set.clone()));

        let names = |models: &Value| models.as_array().unwrap().iter().map(|model| model["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let (status, shown) = read(&w, "/harnesses/builtin/models").await;
        assert_eq!((status, names(&shown), &shown[0]["roles"]), (StatusCode::OK, vec!["gemma4:e4b".to_string()], &json!(["new_chats"])));
        let all = read(&w, "/harnesses/builtin/models?all=true").await.1;
        assert_eq!(all[1], json!({ "name": "gemma4:12b", "properties": set, "roles": [] }));

        assert_eq!(patch(&w, path, json!({ "effort": null })).await.1, json!({ "effort": null, "auto_compact": 0.5, "hidden": true }));
        assert_eq!(patch(&w, path, json!({ "auto_compact": null, "hidden": false })).await.1, json!({ "effort": null, "auto_compact": null, "hidden": false }));
        for wrong in [json!({ "effort": "max" }), json!({ "auto_compact": 0 }), json!({ "auto_compact": 1.1 }), json!({ "auto_compact": "half" }), json!({ "hidden": null })] {
            assert_eq!(patch(&w, path, wrong.clone()).await.0, StatusCode::BAD_REQUEST, "{wrong}");
        }
        assert_eq!(patch(&w, "/harnesses/nope/models/x", json!({})).await.0, StatusCode::NOT_FOUND);
        assert_eq!(read(&w, "/harnesses/nope/models").await.0, StatusCode::NOT_FOUND);
    }

    // API-16
    #[tokio::test]
    async fn agents_are_listed_with_their_limits() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));

        let (status, listed) = read(&w, "/agents").await;

        assert_eq!((status, &listed[0]["name"], &listed[0]["description"]), (StatusCode::OK, &json!("saambha-code"), &json!("Codes")));
        for field in ["repo", "harness", "model", "network", "limits", "time_secs", "tools", "credentials", "writes", "reads"] {
            assert!(listed[0].get(field).is_some(), "{field}: {listed}");
        }
        assert!(listed[0]["limits"].get("cpus").is_some() && listed[0]["limits"].get("memory_mb").is_some());
    }

    // API-16
    #[tokio::test]
    async fn preferences_are_read_and_changed() {
        let w = world();
        let builtin = json!({ "harness": "builtin", "model": "gemma4:e4b" });
        let (status, kept) = read(&w, "/preferences").await;
        assert_eq!((status, &kept["auto_compact"], &kept["roles"]), (StatusCode::OK, &json!(0.75), &json!({ "new_chats": builtin, "titles": null, "tasks": null })));
        assert_eq!((&kept["voice"], &kept["advanced"]), (&json!({ "disabled": false, "microphone": "", "speaker": "", "model": null }), &json!({})));

        let claude = json!({ "harness": "claude", "model": "haiku" });
        let change = json!({ "auto_compact": 0.6, "roles": { "new_chats": claude, "titles": claude, "tasks": claude },
                             "voice": { "disabled": true, "microphone": "Mic" }, "advanced": { "agent_timeout": 60 } });
        let (status, changed) = patch(&w, "/preferences", change).await;
        assert_eq!((status, &changed["auto_compact"], &changed["roles"]), (StatusCode::OK, &json!(0.6), &json!({ "new_chats": claude, "titles": claude, "tasks": claude })));
        assert_eq!((&changed["voice"], &changed["advanced"]), (&json!({ "disabled": true, "microphone": "Mic", "speaker": "", "model": null }), &json!({ "agent_timeout": 60 })));
        assert_eq!(w.speaker.stops.load(Ordering::SeqCst), 1);

        assert_eq!(patch(&w, "/preferences", json!({ "roles": { "titles": null } })).await.1["roles"], json!({ "new_chats": claude, "titles": null, "tasks": claude }));
        assert_eq!(read(&w, "/settings").await.1["auto_compact"], json!(0.6));
    }

    // API-16
    #[tokio::test]
    async fn a_preference_that_cant_be_changes_none() {
        let w = world();
        let before = read(&w, "/preferences").await.1;
        for wrong in [
            json!({ "roles": { "new_chats": null } }), json!({ "roles": { "titles": { "harness": "nope", "model": "x" } } }),
            json!({ "roles": { "tasks": { "harness": "claude", "model": "nope" } } }), json!({ "roles": { "tasks": { "harness": "claude" } } }),
            json!({ "auto_compact": 0 }), json!({ "auto_compact": 1.5 }), json!({ "auto_compact": null }), json!({ "voice": { "disabled": "yes" } }),
            json!({ "advanced": { "agent_timeout": 0 } }), json!({ "advanced": { "agent_timeout": "60" } }), json!({ "advanced": { "skills_dir": 3 } }),
            json!({ "advanced": { "colour": "red" } }), json!({ "colour": "red" }),
        ] {
            let mut request = json!({ "voice": { "microphone": "Mic" } });
            for (key, value) in wrong.as_object().unwrap() {
                request[key] = value.clone();
            }
            assert_eq!(patch(&w, "/preferences", request).await.0, StatusCode::BAD_REQUEST, "{wrong}");
        }
        assert_eq!(read(&w, "/preferences").await.1, before);
    }
}
