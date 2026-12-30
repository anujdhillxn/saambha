//! A component as the host keeps it, in JSON, and what using it changes there.

use serde::Deserialize;
use serde_json::Value;

use crate::component::{Component, Slot};
use crate::tree::TOO_DEEP;

/// The component [json] holds, if any.
pub fn from_json(json: &str) -> Option<Component> {
    serde_json::from_str(json).ok().or_else(|| from_older(json))
}

/// The component [json] holds, kept when a card's "action" and "inputs" were beside its "check".
fn from_older(json: &str) -> Option<Component> {
    Component::deserialize(updated(serde_json::from_str(json).ok()?)).ok()
}

/// A component's JSON [root], however long it's been kept, as it's written today.
pub fn updated(mut root: Value) -> Value {
    let mut pending = vec![&mut root];
    while let Some(value) = pending.pop() {
        match value {
            Value::Object(object) => {
                // Text under this name is a field's.
                if object.get("check").is_some_and(Value::is_object) {
                    for name in ["action", "inputs"] {
                        if let Some(its) = object.remove(name) { object["check"][name] = its; }
                    }
                }
                pending.extend(object.values_mut());
            }
            Value::Array(items) => pending.extend(items),
            _ => {}
        }
    }
    root
}

/// Plain text for clients that cannot draw the components in [json].
pub fn as_text(json: &str) -> String {
    from_json(json).map(|c| c.text()).unwrap_or_default()
}

/// [component] as the JSON to keep, unless it nests too deep to be read back.
pub fn to_json(component: &Component) -> Result<String, String> {
    let json = serde_json::to_string(component).expect("a component as JSON");
    if from_json(&json).is_none() { Err(TOO_DEEP.into()) } else { Ok(json) }
}

/// [json] with the check, or card with one, at [path] ticked [done], if there's one there. A path is the
/// index of each child on the way down: of a grid's, stack's or card's children, or a list's items.
pub fn set_done(json: &str, path: &[usize], done: bool) -> Option<String> {
    changed_at(json, path, |at| {
        at.shown().checkbox_mut()?.done = done;
        Some(())
    }).map(|(json, ())| json)
}

/// [json] with the choices at [path] answered [chosen], and the answer to send (see answer), if
/// they're there, not answered yet, and [chosen] is an answer to them.
pub fn choose(json: &str, path: &[usize], chosen: &[String]) -> Option<(String, String)> {
    changed_at(json, path, |at| match at.shown() {
        Component::Choices { text, multiple, options, chosen: was, .. } if was.is_empty() && !chosen.is_empty()
            && (*multiple || chosen.len() == 1) && chosen.iter().all(|c| options.contains(c)) => {
            *was = chosen.to_vec();
            Some(answer(text, chosen))
        }
        _ => None,
    })
}

/// What answering the choices asking [text] with [chosen] says, as the user's words: the option
/// itself, or, for more than one, the question and them.
pub(crate) fn answer(text: &str, chosen: &[String]) -> String {
    match chosen {
        [one] => one.clone(),
        _ if text.trim().is_empty() => chosen.join(", "),
        _ => format!("{} {}", text.trim(), chosen.join(", ")),
    }
}

/// [json] with the component at [path] changed by [change], and what [change] said, if it's there
/// and [change] did.
fn changed_at<T>(json: &str, path: &[usize], change: impl FnOnce(&mut Component) -> Option<T>) -> Option<(String, T)> {
    let mut root = from_json(json)?;
    let said = change(root.at(path)?)?;
    Some((serde_json::to_string(&root).expect("a component as JSON"), said))
}

/// [json] with the slot at [path] holding [slot], if there's one there that's another.
pub fn refill(json: &str, path: &[usize], slot: Slot) -> Option<String> {
    let (refilled, ()) = changed_at(json, path, |at| match at {
        Component::Slot(was) if *was != slot => {
            *was = slot;
            Some(())
        }
        _ => None,
    })?;
    from_json(&refilled).is_some().then_some(refilled)
}

/// The slot at [path] in [json], if there's one there.
pub fn slot(json: &str, path: &[usize]) -> Option<Slot> {
    match from_json(json)?.at(path)? {
        Component::Slot(slot) => Some(slot.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::testing;

    // COMP-9
    #[test]
    fn a_message_kept_with_a_cards_action_beside_its_check_has_it_in_it() {
        let card = |rest: &str| format!(r#"{{"type":"card","title":"A","fields":{{"action":"x","check":"y"}},{rest}}}"#);
        let within = |card: &str| format!(r#"{{"type":"stack","direction":"vertical","children":[{{"type":"list","items":["x",{card}]}},{{"type":"ref","to":"x","snapshot":{card}}}]}}"#);
        let now = within(&card(r#""id":"a","check":{"done":false,"action":"jobs.mark","inputs":["a"]}"#));

        let older = from_json(&within(&card(r#""id":"a","check":{"done":false},"action":"jobs.mark","inputs":["a"]"#)));

        assert!(older.is_some());
        assert_eq!(older, from_json(&now));
        let ticked = set_done(r#"{"type":"card","title":"A","check":{"done":false},"action":"jobs.mark"}"#, &[], true);
        assert_eq!(ticked.as_deref(), Some(r#"{"type":"card","title":"A","check":{"done":true,"action":"jobs.mark"}}"#));
    }

    #[test]
    fn a_slot_is_refilled_in_place() {
        let details = testing::kept(r#"{"type": "stack", "children": [{"type": "ref", "to": "one"}, {"type": "text", "text": "beside"}]}"#).unwrap();

        let refilled = refill(&details, &[0], testing::slot("two")).unwrap();

        assert_eq!(as_text(&refilled), "two\nbeside");
        assert_eq!((slot(&refilled, &[0]), slot(&refilled, &[1])), (Some(testing::slot("two")), None));
        assert_eq!(refill(&refilled, &[0], testing::slot("two")), None, "it holds that already");
        for elsewhere in [&[][..], &[1], &[2]] {
            assert_eq!(refill(&details, elsewhere, testing::slot("two")), None, "not a slot");
        }
    }

    #[test]
    fn what_a_slot_holds_is_ticked_at_the_slots_path() {
        let slot = Slot { snapshot: Box::new(from_json(r#"{"type":"stack","children":[{"type":"check","done":false,"text":"one"}]}"#).unwrap()), ..testing::slot("") };
        let details = to_json(&Component::Stack { direction: Default::default(), children: vec![Component::Slot(slot)] }).unwrap();

        let ticked = set_done(&details, &[0, 0], true).unwrap();

        assert_eq!(as_text(&ticked), "[x] one");
    }

    #[test]
    fn choices_are_answered_once_with_their_options() {
        let details = r#"{"type": "stack", "children": [{"type": "text", "text": "Hi"}, {"type": "choices", "text": "Which boards?", "multiple": true, "options": ["Google", "Meta", "Citadel"]}]}"#;
        let picks = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        let (answered, said) = choose(details, &[1], &picks(&["Google", "Meta"])).unwrap();

        assert_eq!(said, "Which boards? Google, Meta");
        assert!(matches!(tickable(&answered, 1), Component::Choices { chosen, .. } if chosen == picks(&["Google", "Meta"])));
        assert_eq!(choose(&answered, &[1], &picks(&["Citadel"])), None); // already answered
        assert_eq!(choose(details, &[1], &picks(&["Amazon"])), None);
        assert_eq!(choose(details, &[1], &[]), None);
        assert_eq!(choose(details, &[0], &picks(&["Google"])), None);
        let single = r#"{"type": "choices", "options": ["IMAP", "OAuth"]}"#;
        assert_eq!(choose(single, &[], &picks(&["IMAP", "OAuth"])), None);
        assert!(choose(single, &[], &picks(&["IMAP"])).is_some());
    }

    fn tickable(details: &str, i: usize) -> Component {
        match from_json(details).unwrap() {
            Component::Stack { mut children, .. } => children.swap_remove(i),
            other => other,
        }
    }

    #[test]
    fn an_answer_is_the_option_or_the_question_and_the_options() {
        assert_eq!(answer("Which way?", &["IMAP with an app password".into()]), "IMAP with an app password");
        assert_eq!(answer("Which boards should I add?", &["Google".into(), "Meta".into()]), "Which boards should I add? Google, Meta");
        assert_eq!(answer("", &["Google".into(), "Meta".into()]), "Google, Meta");
    }

    #[test]
    fn a_component_is_kept_as_its_json() {
        let json = testing::kept(r#"{"type": "grid", "children": [{"type": "card", "title": "DRW", "tags": ["quant"]}]}"#).unwrap();
        assert_eq!(from_json(&json), Some(Component::Grid { columns: 2, children: vec![Component::Card {
            title: "DRW".into(), check: None, subtitle: String::new(), link: String::new(), fields: BTreeMap::new(), tags: vec!["quant".into()],
            body: String::new(), id: None, children: Vec::new() }] }));
    }

    #[test]
    fn a_flat_list_that_couldnt_be_read_back_is_refused() {
        let chain = |n: usize| {
            let entries: String = (1..n).map(|i| format!(r#", {{"id": "{i}", "children": [{{"id": "{}", "type": "stack"}}]}}"#, i + 1)).collect();
            testing::kept(&format!(r#"[{{"children": [{{"id": "1", "type": "stack"}}]}}{entries}, {{"id": "{n}", "children": []}}]"#))
        };
        assert!(from_json(&chain(40).unwrap()).is_some());
        assert_eq!(chain(63).unwrap_err(), TOO_DEEP);
    }

    #[test]
    fn a_check_is_ticked_in_the_json_itself() {
        let details = r#"{"type":"grid","children":[{"type":"card","title":"A"},{"type":"card","title":"B","check":{"done":false}},{"type":"check","done":false}]}"#;

        assert_eq!(set_done(details, &[1], true).as_deref(), Some(concat!(r#"{"type":"grid","columns":2,"children":[{"type":"card","title":"A"},"#,
                   r#"{"type":"card","title":"B","check":{"done":true}},{"type":"check","done":false}]}"#)));
        assert!(set_done(details, &[2], true).unwrap().ends_with(r#"{"type":"check","done":true}]}"#));
        assert_eq!(set_done(details, &[0], true), None); // not tickable
        assert_eq!(set_done(details, &[5], true), None);
    }

    #[test]
    fn as_text_joins_stacked_text_and_table_rows() {
        let details = r#"{"type": "stack", "children": [{"type": "text", "text": "Picks:"}, {"type": "table", "columns": ["Role", "Where"], "rows": [["SWE", "London"]]}]}"#;

        assert_eq!(as_text(details), "Picks:\nRole | Where\nSWE | London");
    }
}
