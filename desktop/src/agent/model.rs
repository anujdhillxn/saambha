//! The model the harness runs, and a local (Ollama) one kept loaded except while something heavy runs,
//! to free the GPU and RAM for it.

pub mod activity;
pub mod ollama;
pub mod warden;

use std::sync::RwLock;

/// A harness's model, or the effort it runs at, which the chat panel can switch: a command takes up the
/// switch at its next request to the model (a CLI's, at its next command).
pub struct Choice(RwLock<String>);

impl Choice {
    pub fn new(model: &str) -> Choice {
        Choice(RwLock::new(model.into()))
    }

    pub fn get(&self) -> String {
        self.0.read().unwrap().clone()
    }

    pub fn set(&self, model: &str) {
        *self.0.write().unwrap() = model.into();
    }
}
