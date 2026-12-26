use super::*;

/// The tag values permitted for the top-level component, including alternatives and local definitions.
fn component_types<'a>(schema: &'a Value, node: &'a Value, tags: &mut Vec<&'a str>) {
    if let Some(path) = node["$ref"].as_str().and_then(|s| s.strip_prefix('#'))
        && let Some(target) = schema.pointer(path) {
        component_types(schema, target, tags);
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(options) = node[key].as_array() {
            for option in options { component_types(schema, option, tags); }
        }
    }
    let tag = &node["properties"]["type"];
    if let Some(value) = tag["const"].as_str() { tags.push(value); }
    if let Some(values) = tag["enum"].as_array() { tags.extend(values.iter().filter_map(Value::as_str)); }
}

pub(super) fn check_contract(call: &Value, prompt: &str, sent: &str) {
    assert!(call["instructions"].as_str().is_some_and(|s| s.contains(prompt)),
        "CHAT-18: {sent}; expected {prompt:?} as Codex's model instructions; got {}", call["instructions"]);
    let schema: Value = serde_json::from_str(call["output_schema"].as_str().unwrap_or_default())
        .unwrap_or_else(|e| panic!("CHAT-18: {sent}; expected a JSON output schema; got {} ({e})", call["output_schema"]));
    let props = &schema["properties"];
    assert!(schema["type"] == "object" && schema["additionalProperties"] == false
        && props.as_object().is_some_and(|p| p.len() == 4 && ["say", "reply", "next", "branch"].iter().all(|k| p.contains_key(*k))),
        "CHAT-18: {sent}; expected an object limited to say, reply, next and branch; got {schema}");
    let mut types = Vec::new();
    component_types(&schema, &props["reply"], &mut types);
    types.sort_unstable();
    types.dedup();
    assert_eq!(types, ["badge","button","card","chart","check","choices","fields","grid","image","input","list","ref","select","stack","table","text"],
        "CHAT-18, COMP-7, COMP-13, COMP-16: {sent}; expected exactly the reply component types; got {types:?} from {schema}");
}
