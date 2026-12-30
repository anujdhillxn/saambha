//! The data providers a layout's sources can name: the host registers what each gives, apart from the actions.

use std::collections::BTreeMap;
use std::pin::Pin;

use serde_json::Value;

use crate::actions::check_registered;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// It gives its data and ends, and is run again for more.
    Once,
    /// It goes on giving its data anew for as long as that shows.
    Stream,
}

/// Given all of a provider's data each time it has it, or what's wrong with what it has, which doesn't end it.
pub type Give = Box<dyn FnMut(Result<Value, String>) + Send>;
/// A provider's run, for the host to run where it runs its work, till it ends, or is stopped by being dropped:
/// why it failed, if it does.
pub type Providing = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;
/// Provides data for what it's given, the source's "with".
pub type Provider = Box<dyn Fn(Value, Give) -> Providing + Send + Sync>;

#[derive(Default)]
pub struct ProviderRegistry(BTreeMap<String, (Mode, Provider)>);

impl ProviderRegistry {
    pub fn register(&mut self, name: String, mode: Mode, provider: Provider) {
        self.0.insert(name, (mode, provider));
    }

    /// How the data provider [name] gives its data, if there's one.
    pub fn mode(&self, name: &str) -> Option<Mode> {
        self.0.get(name).map(|(mode, _)| *mode)
    }

    /// Each data provider's name, in order, and how it gives its data.
    pub fn modes(&self) -> impl Iterator<Item = (&str, Mode)> {
        self.0.iter().map(|(name, (mode, _))| (name.as_str(), *mode))
    }

    pub fn provide(&self, name: &str, given: Value, give: Give) -> Option<Providing> {
        self.0.get(name).map(|(_, provider)| provider(given, give))
    }

    /// Whether there's a data provider [name], else what to say.
    pub fn check(&self, name: &str) -> Result<(), String> {
        check_registered("data provider", name, &self.0)
    }
}
