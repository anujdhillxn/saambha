//! An artifact's data (specs/artifacts.md, ART-7 to ART-13): values, sources, skills' actions that print theirs, and
//! streams, those that go on printing it. Which of these are to be run when, and what they gave, but not the
//! running (see streams for theirs).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use json_blocks::{ActionRegistry, Data, Datum, Fed, Layout, Values};
use serde_json::{Map, Value};

use crate::streams::Told;

/// The data beside an artifact's body, by its names.
pub type Definitions = BTreeMap<String, Definition>;

#[derive(Clone, Debug, PartialEq)]
pub enum Definition {
    Value(Arc<Value>),
    Source(Source),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// Whether it's a stream.
    streams: bool,
    action: String,
    with: BTreeMap<String, With>,
}

/// What a source or stream is run with.
#[derive(Clone, Debug, PartialEq)]
enum With {
    Json(Value),
    /// What the interactive component of this id holds.
    Held(String),
}

/// The [data] kept beside [layout], else what's wrong with it.
pub fn read(data: &Value, layout: &Layout) -> Result<Definitions, String> {
    let data = data.as_object().ok_or("the data isn't an object")?;
    data.iter().map(|(name, definition)| {
        let form = || format!("the data {name:?} is neither {{\"value\": <JSON>}} nor {{\"source\": \"<skill>.<action>\", \"with\": {{...}}}} nor {{\"stream\": \"<skill>.<action>\", \"with\": {{...}}}}");
        let fields: BTreeMap<&str, &Value> = definition.as_object().ok_or_else(form)?.iter().map(|(field, value)| (field.as_str(), value)).collect();
        let read = match fields.into_iter().collect::<Vec<_>>()[..] {
            [("value", value)] => Definition::Value(Arc::new(value.clone())),
            [(how @ ("source" | "stream"), Value::String(action))] => Definition::Source(Source { streams: how == "stream", action: action.clone(), with: BTreeMap::new() }),
            [(how @ ("source" | "stream"), Value::String(action)), ("with", Value::Object(with))] => {
                let with = with.iter().map(|(key, value)| Ok((key.clone(), With::read(value, layout).map_err(|why| format!("the data {name:?} {why}"))?)));
                Definition::Source(Source { streams: how == "stream", action: action.clone(), with: with.collect::<Result<_, String>>()? })
            }
            _ => return Err(form()),
        };
        Ok((name.clone(), read))
    }).collect()
}

impl With {
    fn read(value: &Value, layout: &Layout) -> Result<With, String> {
        let Some(name) = value.as_str().and_then(|text| text.strip_prefix('$')) else { return Ok(With::Json(value.clone())) };
        let name = name.strip_prefix('{').and_then(|name| name.strip_suffix('}')).unwrap_or(name);
        if layout.is_interactive(name) {
            return Ok(With::Held(name.into()));
        }
        if name.starts_with(|c: char| c.is_alphabetic() || c == '_') && !name.contains(char::is_whitespace) {
            return Err(format!("is run with ${name}, but no component has that \"id\" and holds a value"));
        }
        Ok(With::Json(value.clone()))
    }
}

/// What was [printed] as data.
pub fn printed(printed: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(printed).map_err(|e| format!("what it printed isn't JSON: {e}"))
}

/// Whether data can have these [names] beside the components' ids in [layout].
pub fn check_names<'a>(names: impl Iterator<Item = &'a str>) -> Result<(), String> {
    for name in names {
        if !json_blocks::is_name(name) || name == "item" {
            return Err(format!("the data's name {name:?} isn't lowercase letters, digits and underscores, starting with a letter, and not \"item\""));
        }
    }
    Ok(())
}

/// Whether [definitions] can be run beside [layout], with these [actions].
pub fn check(definitions: &Definitions, layout: &Layout, actions: &ActionRegistry) -> Result<(), String> {
    if let Some(id) = layout.ids().find(|id| definitions.contains_key(*id)) {
        return Err(format!("{id:?} is both the name of data and a component's \"id\""));
    }
    let names: BTreeSet<&str> = definitions.keys().map(String::as_str).collect();
    let sources = || definitions.iter().filter_map(|(name, definition)| match definition {
        Definition::Source(source) => Some((name.as_str(), source)),
        Definition::Value(_) => None,
    });
    sources().try_for_each(|(_, source)| actions.check(&source.action))?;
    let needs: BTreeMap<&str, BTreeSet<&str>> = sources().map(|(name, source)| (name, source.held().flat_map(|id| layout.comes_from(id, &names)).collect())).collect();
    for name in needs.keys() {
        let (mut seen, mut pending) = (BTreeSet::new(), vec![*name]);
        while let Some(needed) = pending.pop().and_then(|at| needs.get(at)) {
            if needed.contains(name) {
                return Err(format!("the data {name:?} depends on itself, through the options or the value of what it's run with"));
            }
            pending.extend(needed.iter().filter(|next| seen.insert(**next)));
            pending.retain(|next| needs.contains_key(next));
        }
    }
    Ok(())
}

impl Source {
    /// The ids of the components whose values it's run with.
    fn held(&self) -> impl Iterator<Item = &str> {
        self.with.values().filter_map(|with| if let With::Held(id) = with { Some(id.as_str()) } else { None })
    }

    /// What it's given as they hold these [values], unless one waits for data itself.
    fn given(&self, values: &Values) -> Option<Map<String, Value>> {
        self.with.iter().map(|(key, with)| Some((key.clone(), match with {
            With::Json(value) => value.clone(),
            With::Held(id) => values.get(id)?.clone(),
        }))).collect()
    }
}

/// A run of a source or stream to start.
#[derive(Debug, PartialEq)]
pub struct Run {
    pub name: String,
    /// Which run it is, to tell Sources::ran or Sources::told of.
    pub number: u64,
    pub streams: bool,
    pub action: String,
    pub given: Value,
}

/// Which sources and streams to run.
#[derive(Clone, Copy)]
pub enum Due<'a> {
    /// All, as the artifact comes to show.
    Opened,
    /// The sources, and the streams that have [finished], on a refresh.
    Refreshed { finished: &'a BTreeSet<String> },
    /// The sources, once an action has succeeded.
    Acted,
    /// Those run with what the component of this id holds, if it's changed since.
    With(&'a str),
    /// Those that haven't been run, or were with something else.
    New,
}

/// The open artifact's data as it comes.
#[derive(Default)]
pub struct Sources {
    definitions: Definitions,
    /// The latest run of each source and stream that's been run.
    latest: BTreeMap<String, Latest>,
    data: Data,
    runs: u64,
}

struct Latest {
    number: u64,
    given: Map<String, Value>,
}

impl Sources {
    /// Starts over with [definitions], another artifact's.
    pub fn open(&mut self, definitions: Definitions) {
        self.definitions.clear();
        self.define(definitions);
    }

    /// Has [definitions] in place of those there: the sources and streams in both keep what they gave.
    pub fn define(&mut self, definitions: Definitions) {
        let was = std::mem::replace(&mut self.definitions, definitions);
        let mut data = std::mem::take(&mut self.data);
        self.data = self.definitions.iter().map(|(name, definition)| (name.clone(), match definition {
            Definition::Value(value) => Datum::Value(value.clone()),
            Definition::Source(_) => data.remove(name).filter(|_| was.get(name) == Some(definition)).unwrap_or_else(|| Datum::Source(Fed::default())),
        })).collect();
        self.latest.retain(|name, _| was.get(name).is_some_and(|was| self.definitions.get(name) == Some(was)));
    }

    pub fn data(&self) -> Data {
        self.data.clone()
    }

    /// The runs [due] while the components hold these [values], counted as started. One run with what
    /// waits for data itself is due once that holds something.
    pub fn start(&mut self, due: Due, values: &Values) -> Vec<Run> {
        let mut started = Vec::new();
        for (name, definition) in &self.definitions {
            let Definition::Source(source) = definition else { continue };
            let Some(given) = source.given(values) else { continue };
            let changed = self.latest.get(name).is_none_or(|latest| latest.given != given);
            let is_due = match due {
                Due::Opened => true,
                Due::Refreshed { finished } => !source.streams || finished.contains(name),
                Due::Acted => !source.streams,
                Due::With(id) => changed && source.held().any(|held| held == id),
                Due::New => changed,
            };
            if !is_due {
                continue;
            }
            self.runs += 1;
            if let Some(Datum::Source(fed)) = self.data.get_mut(name) {
                // A stream's data goes on being the latest there is, unless it's of another value.
                fed.running |= !source.streams || changed && self.latest.contains_key(name);
            }
            started.push(Run { name: name.clone(), number: self.runs, streams: source.streams, action: source.action.clone(), given: given.clone().into() });
            self.latest.insert(name.clone(), Latest { number: self.runs, given });
        }
        started
    }

    /// The run [number] of the source [name] [gave] its data, or why it failed: whether it's its latest,
    /// the only one that counts.
    pub fn ran(&mut self, name: &str, number: u64, gave: Result<Value, String>) -> bool {
        if !self.is_latest(name, number) {
            return false;
        }
        let Some(Datum::Source(fed)) = self.data.get_mut(name) else { return false };
        fed.running = false;
        match gave {
            Ok(value) => {
                fed.gave = Some(value.into());
                fed.failed = None;
            }
            Err(why) => fed.failed = Some(why),
        }
        true
    }

    /// Whether [number] is the latest run of [name].
    pub fn is_latest(&self, name: &str, number: u64) -> bool {
        self.latest.get(name).is_some_and(|latest| latest.number == number)
    }

    /// The run [number] of the stream [name] has come to [told]: whether that's new data. None if it isn't its
    /// latest, the only one that counts.
    pub fn told(&mut self, name: &str, number: u64, told: Told) -> Option<bool> {
        if !self.is_latest(name, number) {
            return None;
        }
        let Some(Datum::Source(fed)) = self.data.get_mut(name) else { return None };
        fed.failed = told.failed;
        let gave = told.gave.filter(|gave| !fed.gave.as_ref().is_some_and(|last| Arc::ptr_eq(last, gave)));
        let is_new = gave.is_some();
        if is_new {
            fed.gave = gave;
            fed.running = false;
        }
        Some(is_new)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn layout() -> Layout {
        Layout::new(json!({"type": "stack", "children": [{"type": "select", "id": "board", "options": "$boards"}, {"type": "input", "id": "q"},
            {"type": "list", "id": "found", "each": "jobs", "template": {"type": "text", "text": "$item"}}]}))
    }

    fn checked(data: Value) -> Result<Definitions, String> {
        let mut actions = ActionRegistry::default();
        actions.register("jobs.list".into(), Box::new(|_| Box::pin(async { Ok(String::new()) })));
        check_names(data.as_object().into_iter().flat_map(|data| data.keys()).map(String::as_str))?;
        let definitions = read(&data, &layout())?;
        check(&definitions, &layout(), &actions)?;
        Ok(definitions)
    }

    // ART-7
    #[test]
    fn data_is_values_and_sources() {
        for data in [json!({}), json!({"boards": {"value": null}, "a_1": {"value": {"b": 1}}}), json!({"jobs": {"source": "jobs.list"}}),
                     json!({"boards": {"source": "jobs.list"}, "jobs": {"source": "jobs.list", "with": {"of": "$board", "search": "${q}", "n": 3, "cost": "$5", "text": "a $q"}}}),
                     json!({"jobs": {"stream": "jobs.list"}, "more": {"stream": "jobs.list", "with": {"of": "$board"}}})] {
            assert!(checked(data.clone()).is_ok(), "{data}: {:?}", checked(data.clone()));
        }
        for (data, why) in [
            (json!([]), "isn't an object"), (json!({"jobs": 3}), "is neither"), (json!({"jobs": {}}), "is neither"), (json!({"jobs": {"value": 1, "source": "jobs.list"}}), "is neither"),
            (json!({"jobs": {"value": 1, "with": {}}}), "is neither"), (json!({"jobs": {"source": "jobs.list", "with": []}}), "is neither"), (json!({"jobs": {"source": 1}}), "is neither"),
            (json!({"Jobs": {"value": 1}}), "name \"Jobs\""), (json!({"1a": {"value": 1}}), "name \"1a\""), (json!({"a-b": {"value": 1}}), "name"), (json!({"": {"value": 1}}), "name"),
            (json!({"item": {"value": 1}}), "name \"item\""), (json!({"q": {"value": 1}}), "\"q\" is both"), (json!({"found": {"value": 1}}), "\"found\" is both"),
            (json!({"jobs": {"stream": 1}}), "is neither"), (json!({"jobs": {"stream": "jobs.list", "source": "jobs.list"}}), "is neither"), (json!({"jobs": {"stream": "jobs.sweep"}}), "isn't registered"),
            (json!({"jobs": {"stream": "jobs.list", "with": {"of": "$nobody"}}}), "$nobody"), (json!({"boards": {"stream": "jobs.list", "with": {"of": "$board"}}}), "depends on itself"),
            (json!({"jobs": {"source": "jobs.sweep"}}), "isn't registered"), (json!({"jobs": {"source": "jobs.list", "with": {"of": "$nobody"}}}), "$nobody"),
            (json!({"jobs": {"source": "jobs.list", "with": {"of": "$found"}}}), "$found"), (json!({"boards": {"source": "jobs.list", "with": {"of": "$board"}}}), "depends on itself"),
        ] {
            let refused = checked(data.clone()).expect_err(&data.to_string());
            assert!(refused.contains(why), "{data}: {refused}");
        }
    }

    // ART-7
    #[test]
    fn a_source_cant_depend_on_itself_through_others() {
        let layout = Layout::new(json!({"type": "stack", "children": [{"type": "select", "id": "x", "options": "$a"}, {"type": "select", "id": "y", "options": "$b"}]}));
        let mut actions = ActionRegistry::default();
        actions.register("jobs.list".into(), Box::new(|_| Box::pin(async { Ok(String::new()) })));
        let check = |a: &str| {
            let definitions = read(&json!({"a": {"source": "jobs.list", "with": {"of": a}}, "b": {"source": "jobs.list", "with": {"of": "$x"}}, "c": {"source": "jobs.list", "with": {"of": "$y"}}}), &layout).unwrap();
            check(&definitions, &layout, &actions)
        };
        assert!(check("$y").unwrap_err().contains("depends on itself"));
        assert_eq!(check("none"), Ok(()));
    }

    fn values(values: Value) -> Values {
        values.as_object().unwrap().clone().into_iter().collect()
    }

    fn sources() -> Sources {
        let mut sources = Sources::default();
        sources.open(checked(json!({"boards": {"source": "jobs.list"}, "jobs": {"source": "jobs.list", "with": {"of": "$board", "n": 1}}, "found_too": {"source": "jobs.list", "with": {"q": "$q"}}, "v": {"value": 1}})).unwrap());
        sources
    }

    fn started(runs: &[Run]) -> Vec<(&str, &Value)> {
        runs.iter().map(|run| (run.name.as_str(), &run.given)).collect()
    }

    // ART-8
    #[test]
    fn sources_run_with_what_components_hold_as_that_changes() {
        let mut sources = sources();
        assert_eq!(started(&sources.start(Due::Opened, &values(json!({"q": ""})))), [("boards", &json!({})), ("found_too", &json!({"q": ""}))], "the select has nothing yet");
        let picked = values(json!({"q": "x", "board": "A"}));
        assert_eq!(started(&sources.start(Due::With("board"), &picked)), [("jobs", &json!({"of": "A", "n": 1}))]);
        assert!(sources.start(Due::With("board"), &picked).is_empty(), "it hasn't changed");
        assert_eq!(started(&sources.start(Due::With("q"), &picked)), [("found_too", &json!({"q": "x"}))]);
        assert_eq!(sources.start(Due::Opened, &picked).len(), 3);
    }

    // ART-8, ART-9
    #[test]
    fn only_a_sources_latest_run_counts() {
        let mut sources = sources();
        let fed = |sources: &Sources| match &sources.data()["boards"] {
            Datum::Source(fed) => (fed.gave.as_deref().cloned(), fed.running, fed.failed.clone()),
            Datum::Value(_) => panic!(),
        };
        let [first, second, third] = [(); 3].map(|()| sources.start(Due::Opened, &Values::new())[0].number);
        assert!(sources.ran("boards", third, Ok(json!([3]))));
        assert!(!sources.ran("boards", first, Ok(json!([1]))) && !sources.ran("boards", second, Err("late".into())));
        assert_eq!(fed(&sources), (Some(json!([3])), false, None));
        let again = sources.start(Due::Opened, &Values::new())[0].number;
        assert_eq!(fed(&sources), (Some(json!([3])), true, None));
        sources.ran("boards", again, Err("offline".into()));
        assert_eq!(fed(&sources), (Some(json!([3])), false, Some("offline".into())));
    }

    fn streams() -> Sources {
        let mut sources = Sources::default();
        sources.open(checked(json!({"boards": {"source": "jobs.list"}, "live": {"stream": "jobs.list", "with": {"q": "$q"}}})).unwrap());
        sources
    }

    // ART-11, ART-13
    #[test]
    fn a_stream_starts_as_it_shows_as_its_value_changes_and_once_finished_on_a_refresh() {
        let mut sources = streams();
        let (one, two) = (values(json!({"q": "1"})), values(json!({"q": "2"})));
        let (none, live) = (BTreeSet::new(), ["live".to_string()].into());
        let names = |runs: Vec<Run>| runs.into_iter().map(|run| (run.name, run.streams)).collect::<Vec<_>>();
        let (both, source, stream) = ([("boards".into(), false), ("live".into(), true)], [("boards".into(), false)], [("live".into(), true)]);
        assert_eq!(names(sources.start(Due::Opened, &one)), both);
        assert_eq!(names(sources.start(Due::Acted, &one)), source);
        assert_eq!(names(sources.start(Due::Refreshed { finished: &none }, &one)), source);
        assert_eq!(names(sources.start(Due::Refreshed { finished: &live }, &one)), both);
        assert_eq!(names(sources.start(Due::With("q"), &one)), []);
        assert_eq!(names(sources.start(Due::With("q"), &two)), stream);
        assert_eq!(names(sources.start(Due::Opened, &two)), both);
    }

    // ART-11, ART-12, ART-13
    #[test]
    fn a_streams_data_is_dimmed_only_from_another_value_till_its_next_data() {
        let mut sources = streams();
        let start = |sources: &mut Sources, due: Due, q: &str| sources.start(due, &values(json!({"q": q}))).into_iter().find(|run| run.streams).unwrap().number;
        let told = |gave: Option<&Arc<Value>>, failed: Option<&str>| Told { gave: gave.cloned(), failed: failed.map(String::from) };
        let fed = |sources: &Sources| match &sources.data()["live"] {
            Datum::Source(fed) => (fed.gave.as_deref().cloned(), fed.running, fed.failed.clone()),
            Datum::Value(_) => panic!(),
        };
        let (one, two) = (Arc::new(json!(1)), Arc::new(json!(2)));
        let offline = Some("offline".to_string());

        let first = start(&mut sources, Due::Opened, "a");
        assert_eq!(fed(&sources), (None, false, None));
        assert_eq!(sources.told("live", first, told(Some(&one), None)), Some(true));
        assert_eq!(sources.told("live", first, told(Some(&one), Some("offline"))), Some(false));
        assert_eq!(fed(&sources), (Some(json!(1)), false, offline.clone()));
        let again = start(&mut sources, Due::Opened, "a");
        assert_eq!(fed(&sources), (Some(json!(1)), false, offline.clone()), "it's the same value");

        let other = start(&mut sources, Due::With("q"), "b");
        assert_eq!(fed(&sources), (Some(json!(1)), true, offline.clone()));
        assert_eq!((sources.told("live", again, told(Some(&two), None)), sources.is_latest("live", again)), (None, false), "it was stopped");
        sources.told("live", other, told(None, Some("offline")));
        assert_eq!(fed(&sources), (Some(json!(1)), true, offline));
        sources.told("live", other, told(Some(&two), None));
        assert_eq!(fed(&sources), (Some(json!(2)), false, None));
    }

    // ART-5, ART-9
    #[test]
    fn a_source_saved_as_it_was_keeps_what_it_gave() {
        let mut sources = sources();
        let run = sources.start(Due::Opened, &Values::new()).remove(0);
        sources.ran("boards", run.number, Ok(json!(["A"])));
        let gave = |sources: &Sources| matches!(&sources.data()["boards"], Datum::Source(Fed { gave: Some(_), .. }));

        sources.define(checked(json!({"boards": {"source": "jobs.list"}, "more": {"source": "jobs.list"}})).unwrap());
        assert!(gave(&sources));
        assert_eq!(started(&sources.start(Due::New, &Values::new())), [("more", &json!({}))]);
        sources.define(checked(json!({"boards": {"source": "jobs.list", "with": {"n": 2}}})).unwrap());
        assert!(!gave(&sources));

        let run = sources.start(Due::New, &Values::new()).remove(0);
        sources.open(sources.definitions.clone());
        assert!(!sources.ran("boards", run.number, Ok(json!([]))), "it's another artifact's");
    }
}
