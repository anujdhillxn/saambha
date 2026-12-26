//! Codex's strict output schema requires every property and doesn't allow arbitrary object keys.

use serde_json::{Value, json};

use crate::agent::reply::Document;

pub(super) fn schema() -> Value {
    let mut schema = json!(schemars::schema_for!(Document));
    // Refs are resolved, and flat replies made nested, before deserializing a Document.
    let components = schema["$defs"]["Component"]["oneOf"].as_array_mut().unwrap();
    components.push(json!({
        "type": "object",
        "properties": {"type": {"type": "string", "const": "ref"}, "path": {"type": "string"}, "live": nullable(json!({"type": "boolean"}))}
    }));
    // A stub has some of its component's fields, and so has the entry that fills it.
    let mut stubs = components.clone();
    for stub in &mut stubs {
        let properties = stub["properties"].as_object_mut().unwrap();
        if let Some(children) = properties.get_mut("children") {
            children["items"] = json!({"anyOf": [{"$ref": "#/$defs/Component"}, {"$ref": "#/$defs/Stub"}]});
        }
        for (_, property) in properties.iter_mut().filter(|(name, _)| *name != "type") {
            *property = nullable(property.take());
        }
        properties.insert("id".into(), json!({"type": "string"}));
    }
    let mut entries = stubs.clone();
    for entry in &mut entries {
        for name in ["id", "type"] {
            entry["properties"][name] = nullable(entry["properties"][name].take());
        }
    }
    schema["$defs"]["Stub"] = json!({"anyOf": stubs});
    schema["$defs"]["Entry"] = json!({"anyOf": entries});
    schema["properties"]["reply"]["anyOf"].as_array_mut().unwrap().push(json!({"type": "array", "items": {"$ref": "#/$defs/Entry"}}));
    strict(&mut schema);
    schema
}

/// [property], or null where the agent leaves it out: a strict schema has no optional ones.
fn nullable(mut property: Value) -> Value {
    let nothing = json!({"type": "null"});
    match property.get_mut("anyOf").and_then(Value::as_array_mut) {
        Some(variants) if variants.contains(&nothing) => property,
        _ => json!({"anyOf": [property, nothing]}),
    }
}

fn strict(schema: &mut Value) {
    let mut pending = vec![schema];
    while let Some(schema) = pending.pop() {
        match schema {
            Value::Object(object) => {
                for key in ["$schema", "default", "format", "description"] {
                    object.remove(key);
                }
                if let Some(variants) = object.remove("oneOf") {
                    object.insert("anyOf".into(), variants);
                }
                if object.get("type").and_then(Value::as_str) == Some("object") {
                    if let Some(properties) = object.get("properties").and_then(Value::as_object) {
                        let keys = properties.keys().collect::<Vec<_>>();
                        object.insert("required".into(), json!(keys));
                        object.insert("additionalProperties".into(), json!(false));
                    } else {
                        // The only maps are card and fields components' string fields.
                        object.clear();
                        object.insert("type".into(), json!("array"));
                        object.insert("items".into(), json!({"type":"object", "properties": {
                            "name":{"type":"string"}, "value":{"type":"string"}
                        }}));
                    }
                }
                for (key, value) in object {
                    match (key.as_str(), value) {
                        ("properties" | "$defs", Value::Object(named)) => pending.extend(named.values_mut()),
                        (_, value) => pending.push(value),
                    }
                }
            }
            Value::Array(items) => pending.extend(items),
            _ => {}
        }
    }
}

/// Restore the fields maps before the usual validation, including in nested cards.
pub(super) fn reply(text: String) -> String {
    let Ok(mut doc) = serde_json::from_str::<Value>(&text) else { return text };
    let mut pending = vec![&mut doc];
    while let Some(value) = pending.pop() {
        match value {
            Value::Object(object) => {
                if let Some(Value::Array(fields)) = object.get("fields") {
                    let pairs = fields.iter().map(|field| Some((field["name"].as_str()?.to_owned(), field.get("value")?.clone())));
                    if let Some(map) = pairs.collect::<Option<serde_json::Map<_, _>>>() {
                        object.insert("fields".into(), Value::Object(map));
                    }
                }
                pending.extend(object.values_mut());
            }
            Value::Array(items) => pending.extend(items),
            _ => {}
        }
    }
    doc.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constrains_the_reply_and_its_nested_components() {
        let schema = schema();
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["required"], json!(["branch", "next", "reply", "say"]));
        assert_eq!(schema["properties"]["reply"]["anyOf"][0]["$ref"], "#/$defs/Component");
        let variants = schema["$defs"]["Component"]["anyOf"].as_array().unwrap();
        let mut kinds = Vec::new();
        for variant in variants {
            assert_eq!(variant["additionalProperties"], false);
            assert_eq!(variant["required"].as_array().unwrap().len(), variant["properties"].as_object().unwrap().len());
            kinds.push(variant["properties"]["type"]["const"].as_str().unwrap());
            if let Some(children) = variant["properties"].get("children") {
                assert_eq!(children["items"]["$ref"], "#/$defs/Component");
            }
        }
        assert_eq!(kinds, ["text", "check", "card", "grid", "stack", "table", "chart", "list", "fields", "choices", "input", "select", "button", "badge", "image", "ref"]);
        assert!(takes_null(&variants[15]["properties"]["live"]));
        assert!(!takes_null(&variants[15]["properties"]["path"]));
        // Empty, these would mean something else than left out.
        for (kind, optional) in [(1, &["id", "action", "inputs"][..]), (2, &["id"]), (9, &["id"]), (10, &["id", "value", "placeholder", "action", "inputs"]), (11, &["id", "value"]), (12, &["inputs", "tone"])] {
            for name in optional {
                assert!(takes_null(&variants[kind]["properties"][name]), "{} {name}", kinds[kind]);
            }
        }
        for name in ["id", "action", "inputs"] {
            assert!(takes_null(&schema["$defs"]["Check"]["properties"][name]), "a card's check's {name}");
        }
    }

    fn takes_null(property: &Value) -> bool {
        property["type"].as_array().is_some_and(|types| types.contains(&json!("null")))
            || property["anyOf"].as_array().is_some_and(|variants| variants.contains(&json!({"type": "null"})))
    }

    #[test]
    fn a_flat_replys_entries_and_stubs_can_leave_fields_out() {
        let schema = schema();
        assert_eq!(schema["properties"]["reply"]["anyOf"].as_array().unwrap().last().unwrap(), &json!({"type": "array", "items": {"$ref": "#/$defs/Entry"}}));
        for (kind, needed) in [("Entry", &[][..]), ("Stub", &["id", "type"])] {
            let variants = schema["$defs"][kind]["anyOf"].as_array().unwrap();
            assert_eq!(variants.len(), 16);
            for variant in variants {
                let properties = variant["properties"].as_object().unwrap();
                assert_eq!(variant["additionalProperties"], false);
                assert_eq!(variant["required"].as_array().unwrap().len(), properties.len());
                assert!(properties.contains_key("id"));
                for (name, property) in properties {
                    assert_eq!(takes_null(property), !needed.contains(&name.as_str()), "{kind} {name}");
                }
                if let Some(children) = properties.get("children") {
                    assert_eq!(children["anyOf"][0]["items"]["anyOf"], json!([{"$ref": "#/$defs/Component"}, {"$ref": "#/$defs/Stub"}]));
                }
            }
        }
    }

    #[test]
    fn what_a_flat_reply_leaves_out_as_null_is_left_out() {
        let refs = tempfile::tempdir().unwrap();
        let file = refs.path().join("note.json");
        std::fs::write(&file, r#"{"type": "text", "text": "Noted"}"#).unwrap();
        let text = json!({"say": "", "next": "", "branch": "", "reply": [
            {"id": null, "type": null, "direction": null, "children": [
                {"id": "c", "type": "card", "title": "Report", "subtitle": null, "link": null, "body": null, "check": null, "tags": null, "fields": null, "children": null},
                {"type": "ref", "path": file, "live": null}]},
            {"id": "c", "type": null, "title": null, "subtitle": null, "link": null, "body": null, "check": null, "tags": null,
             "fields": [{"name": "Total", "value": "12"}], "children": null},
        ]}).to_string();
        let rules = crate::agent::reply::rules(&[], refs.path(), std::sync::Arc::new(json_blocks::ActionRegistry::default));
        let details = crate::agent::reply::check(&reply(text.clone()), &rules).unwrap().details;
        assert_eq!(serde_json::from_str::<Value>(&details).unwrap(), json!({"type": "stack", "direction": "vertical", "children": [
            {"type": "card", "title": "Report", "fields": {"Total": "12"}}, {"type": "text", "text": "Noted"}]}));
        let draft = crate::agent::reply::draft(&text, &rules).unwrap();
        assert_eq!(json!(draft).to_string(), details.parse::<Value>().unwrap().to_string());
    }

    #[test]
    fn formatted_tables_keep_format_properties_and_accept_null_options() {
        let schema = schema();
        let defs = &schema["$defs"];
        for name in ["Column", "TableCell"] {
            let object = defs[name]["anyOf"].as_array().unwrap().iter().find(|v| v["type"] == "object").unwrap();
            assert!(object["required"].as_array().unwrap().contains(&json!("format")));
            assert_eq!(takes_null(&object["properties"]["format"]), name == "Column");
        }
        let mut format = json!({"decimals": null, "prefix": null, "suffix": null, "separator": null, "signed": null, "compact": null});
        for key in format.as_object().unwrap().keys() {
            assert!(takes_null(&defs["Format"]["properties"][key]), "{key}");
        }
        let mut price = format.clone();
        price["prefix"] = json!("$");
        format["decimals"] = json!(2);
        let text = reply(json!({"say": "", "next": "", "branch": "", "reply": {
            "type": "table", "columns": [{"name":"Item","format":null,"flash":false}, {"name":"Price","format":price,"flash":true}],
            "rows": [["Tea", {"value": 3, "format":format}]]
        }}).to_string());
        let doc: Document = serde_json::from_str(&text).unwrap();
        assert_eq!(json!(doc)["reply"]["columns"][1]["format"], json!({"prefix":"$"}));
        assert_eq!(json!(doc)["reply"]["rows"][0][1]["format"], json!({"decimals":2}));
    }

    #[test]
    fn restores_nested_fields_for_validation() {
        let text = reply(json!({"say": "", "next": "", "branch": "", "reply": {
            "type": "card", "title": "Report", "fields": [],
            "children": [{"type": "fields", "fields": [{"name": "Total", "value": "12"}]}]
        }}).to_string());
        let doc: Document = serde_json::from_str(&text).unwrap();
        assert_eq!(json!(doc)["reply"]["children"][0]["fields"], json!({"Total": "12"}));
        assert_eq!(reply("invalid".into()), "invalid");
    }
}
