//! Codex's strict output schema requires every property and doesn't allow arbitrary object keys.

use serde_json::{Value, json};

use crate::agent::reply::Document;

pub(super) fn schema() -> Value {
    let mut schema = json!(schemars::schema_for!(Document));
    // Refs are resolved before deserializing a Document.
    schema["$defs"]["Component"]["oneOf"].as_array_mut().unwrap().push(json!({
        "type": "object",
        "properties": {"type": {"type": "string", "const": "ref"}, "path": {"type": "string"}}
    }));
    strict(&mut schema);
    schema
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
                pending.extend(object.values_mut());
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
        assert_eq!(kinds, ["text", "check", "card", "grid", "stack", "table", "list", "fields", "choices", "badge", "image", "ref"]);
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
