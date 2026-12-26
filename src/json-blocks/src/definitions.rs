//! The data kept beside a layout as it's written, {"<name>": {"value": <JSON>} or {"source": "<provider>",
//! "with": {...}}}: read, and checked with the layout.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::{Map, Value};

use crate::layout::{ITEM, Layout, is_name};
use crate::providers::ProviderRegistry;
use crate::rules::Rules;
use crate::state::Values;

/// The data beside a layout, by its names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Definitions(pub(crate) BTreeMap<String, Definition>);

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Definition {
    Value(Arc<Value>),
    Source(Source),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Source {
    pub provider: String,
    with: BTreeMap<String, With>,
}

/// What a source's provider is given.
#[derive(Clone, Debug, PartialEq)]
enum With {
    Json(Value),
    /// What the interactive component of this id holds.
    Held(String),
}

/// The layout [written], the "[field]" of something, by [rules], if it can show the [data] written beside it,
/// whose sources are among [providers]: else what's wrong with either.
pub fn read_with_data(written: Value, field: &str, data: &Value, rules: &Rules, providers: &ProviderRegistry) -> Result<Layout, String> {
    let names: BTreeSet<&str> = data.as_object().into_iter().flat_map(Map::keys).map(String::as_str).collect();
    if let Some(name) = names.iter().find(|name| !is_name(name) || **name == ITEM) {
        return Err(format!("the data's name {name:?} isn't lowercase letters, digits and underscores, starting with a letter, and not \"item\""));
    }
    let layout = Layout::read(written, field, &names, rules)?;
    Definitions::read(data, &layout)?.check(&layout, providers)?;
    Ok(layout)
}

impl Definitions {
    /// The [data] kept beside [layout], else what's wrong with its form.
    pub fn read(data: &Value, layout: &Layout) -> Result<Definitions, String> {
        let data = data.as_object().ok_or("the data isn't an object")?;
        data.iter().map(|(name, definition)| {
            let form = || format!("the data {name:?} is neither {{\"value\": <JSON>}} nor {{\"source\": \"<data provider>\", \"with\": {{...}}}}");
            let fields = definition.as_object().ok_or_else(form)?;
            let read = match (fields.len(), fields.get("value"), fields.get("source"), fields.get("with")) {
                (1, Some(value), ..) => Definition::Value(Arc::new(value.clone())),
                (1, _, Some(Value::String(provider)), _) => Definition::Source(Source { provider: provider.clone(), with: BTreeMap::new() }),
                (2, _, Some(Value::String(provider)), Some(Value::Object(with))) => {
                    let with = with.iter().map(|(key, value)| Ok((key.clone(), With::read(value, layout).map_err(|why| format!("the data {name:?} {why}"))?)));
                    Definition::Source(Source { provider: provider.clone(), with: with.collect::<Result<_, String>>()? })
                }
                _ => return Err(form()),
            };
            Ok((name.clone(), read))
        }).collect::<Result<_, _>>().map(Definitions)
    }

    /// Whether the sources can run beside [layout], with these [providers].
    fn check(&self, layout: &Layout, providers: &ProviderRegistry) -> Result<(), String> {
        if let Some(id) = layout.ids().find(|id| self.0.contains_key(*id)) {
            return Err(format!("{id:?} is both the name of data and a component's \"id\""));
        }
        let names: BTreeSet<&str> = self.0.keys().map(String::as_str).collect();
        self.sources().try_for_each(|(_, source)| providers.check(&source.provider))?;
        let needs: BTreeMap<&str, BTreeSet<&str>> = self.sources().map(|(name, source)| (name, source.held().flat_map(|id| layout.comes_from(id, &names)).collect())).collect();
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

    pub(crate) fn sources(&self) -> impl Iterator<Item = (&str, &Source)> {
        self.0.iter().filter_map(|(name, definition)| match definition {
            Definition::Source(source) => Some((name.as_str(), source)),
            Definition::Value(_) => None,
        })
    }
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

impl Source {
    /// The ids of the components whose values it's run with.
    pub fn held(&self) -> impl Iterator<Item = &str> {
        self.with.values().filter_map(|with| if let With::Held(id) = with { Some(id.as_str()) } else { None })
    }

    /// What it's given as they hold these [values], unless one waits for data itself.
    pub fn given(&self, values: &Values) -> Option<Map<String, Value>> {
        self.with.iter().map(|(key, with)| Some((key.clone(), match with {
            With::Json(value) => value.clone(),
            With::Held(id) => values.get(id)?.clone(),
        }))).collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::providers::Mode;
    use crate::testing::rules;

    fn checked(body: Value, data: &Value) -> Result<Layout, String> {
        let mut providers = ProviderRegistry::default();
        for (name, mode) in [("jobs.list", Mode::Once), ("jobs.watch", Mode::Stream)] {
            providers.register(name.into(), mode, Box::new(|_, _| Box::pin(async { Ok(()) })));
        }
        read_with_data(body, "body", data, &rules(), &providers)
    }

    // ART-7
    #[test]
    fn data_is_values_and_sources() {
        let body = |boards: &str| json!({"type": "stack", "children": [{"type": "select", "id": "board", "options": boards}, {"type": "input", "id": "q"},
            {"type": "list", "id": "found", "each": "jobs", "template": {"type": "text", "text": "$item"}}]});
        for data in [json!({"boards": {"value": null}, "jobs": {"value": {"b": 1}}, "a_1": {"value": 1}}), json!({"boards": {"value": []}, "jobs": {"source": "jobs.watch"}}),
                     json!({"boards": {"source": "jobs.list"}, "jobs": {"source": "jobs.list", "with": {"of": "$board", "search": "${q}", "n": 3, "cost": "$5", "text": "a $q"}}})] {
            assert!(checked(body("$boards"), &data).is_ok(), "{data}: {:?}", checked(body("$boards"), &data));
        }
        for (more, why) in [
            (json!({"a": 3}), "is neither"), (json!({"a": {}}), "is neither"), (json!({"a": {"value": 1, "source": "jobs.list"}}), "is neither"),
            (json!({"a": {"value": 1, "with": {}}}), "is neither"), (json!({"a": {"source": "jobs.list", "with": []}}), "is neither"), (json!({"a": {"source": 1}}), "is neither"),
            (json!({"a": {"source": "jobs.list", "of": {}}}), "is neither"), (json!({"a": {"stream": "jobs.watch"}}), "is neither"), (json!({"a": {"stream": "jobs.watch", "with": {}}}), "is neither"),
            (json!({"Jobs": {"value": 1}}), "name \"Jobs\""), (json!({"1a": {"value": 1}}), "name \"1a\""), (json!({"a-b": {"value": 1}}), "name"), (json!({"": {"value": 1}}), "name"),
            (json!({"item": {"value": 1}}), "name \"item\""), (json!({"q": {"value": 1}}), "\"q\" is both"), (json!({"found": {"value": 1}}), "\"found\" is both"),
            (json!({"a": {"source": "jobs.mark"}}), "\"jobs.mark\" isn't registered: there's jobs.list, jobs.watch"), (json!({"a": {"source": "jobs.list", "with": {"of": "$nobody"}}}), "$nobody"),
            (json!({"a": {"source": "jobs.list", "with": {"of": "$found"}}}), "$found"), (json!({"boards": {"source": "jobs.list", "with": {"of": "$board"}}}), "depends on itself"),
        ] {
            let mut data = json!({"boards": {"value": []}, "jobs": {"value": []}});
            data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            let refused = checked(body("$boards"), &data).expect_err(&data.to_string());
            assert!(refused.contains(why), "{data}: {refused}");
        }
        assert!(checked(json!({"type": "text", "text": "x"}), &json!([])).unwrap_err().contains("isn't an object"));
        assert!(checked(body("$other"), &json!({"jobs": {"value": []}})).unwrap_err().contains("other"));
    }

    // ART-7
    #[test]
    fn a_source_cant_depend_on_itself_through_others() {
        let check = |a: &str| checked(json!({"type": "stack", "children": [{"type": "select", "id": "x", "options": "$a"}, {"type": "select", "id": "y", "options": "$b"}]}),
            &json!({"a": {"source": "jobs.list", "with": {"of": a}}, "b": {"source": "jobs.list", "with": {"of": "$x"}}, "c": {"source": "jobs.list", "with": {"of": "$y"}}}));
        assert!(check("$y").unwrap_err().contains("depends on itself"));
        assert!(check("none").is_ok());
    }
}
