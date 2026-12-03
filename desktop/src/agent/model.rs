//! The model the harness runs, and a local (Ollama) one kept loaded except while something heavy runs,
//! to free the GPU and RAM for it.

pub mod activity;
pub mod ollama;
pub mod warden;

use std::sync::RwLock;

/// The model in use. The chat panel can switch the builtin harness's to another local one; a command
/// takes up the switch at its next request to the model.
pub struct ModelChoice(RwLock<String>);

impl ModelChoice {
    pub fn new(model: &str) -> ModelChoice {
        ModelChoice(RwLock::new(model.into()))
    }

    pub fn get(&self) -> String {
        self.0.read().unwrap().clone()
    }

    pub fn set(&self, model: &str) {
        *self.0.write().unwrap() = model.into();
    }
}
