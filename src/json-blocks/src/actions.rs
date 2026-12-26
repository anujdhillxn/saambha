//! The actions components can trigger by name (their "action"): the host registers what each does.

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;

/// What an action does, for the host to run where it runs its work: what it printed, or why it failed.
pub type Run = Pin<Box<dyn Future<Output = Result<String, String>> + Send>>;
/// What an action does with what it's given: {"action": its name, "inputs": {id: value}, "source": the
/// component that triggered it}.
pub type Handler = Box<dyn Fn(Value) -> Run + Send + Sync>;
/// The actions registered, as they are each time it's asked.
pub type Registered = Arc<dyn Fn() -> ActionRegistry + Send + Sync>;

#[derive(Default)]
pub struct ActionRegistry(BTreeMap<String, Handler>);

impl ActionRegistry {
    pub fn register(&mut self, name: String, handler: Handler) {
        self.0.insert(name, handler);
    }

    pub fn dispatch(&self, name: &str, given: Value) -> Option<Run> {
        self.0.get(name).map(|handler| handler(given))
    }

    /// Whether there's an action [name], else what to say.
    pub fn check(&self, name: &str) -> Result<(), String> {
        check_registered("action", name, &self.0)
    }
}

/// Whether [name] is among those [registered], each a [kind], else what to say.
pub(crate) fn check_registered<T>(kind: &str, name: &str, registered: &BTreeMap<String, T>) -> Result<(), String> {
    if registered.contains_key(name) {
        return Ok(());
    }
    let known = registered.keys().map(String::as_str).collect::<Vec<_>>().join(", ");
    Err(format!("the {kind} {name:?} isn't registered: there's {}", if known.is_empty() { "none" } else { &known }))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;

    #[test]
    fn an_action_is_dispatched_by_its_name() {
        let given: Arc<Mutex<Vec<Value>>> = Arc::default();
        let mut registry = ActionRegistry::default();
        registry.register("jobs.mark".into(), {
            let given = given.clone();
            Box::new(move |value| { given.lock().unwrap().push(value); Box::pin(async { Ok(String::new()) }) })
        });

        assert!(registry.dispatch("jobs.mark", json!({"inputs": {}})).is_some());
        assert!(registry.dispatch("jobs", json!({})).is_none());

        assert_eq!(*given.lock().unwrap(), [json!({"inputs": {}})]);
        assert_eq!(registry.check("jobs"), Err("the action \"jobs\" isn't registered: there's jobs.mark".into()));
        assert!(ActionRegistry::default().check("jobs").unwrap_err().ends_with("there's none"));
    }
}
