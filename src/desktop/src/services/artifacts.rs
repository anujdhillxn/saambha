//! Saving and deleting artifacts, with the chat told of each change.

use serde_json::Value;

use super::Services;
use crate::artifacts::{Artifact, Draft};

impl Services {
    /// Saves [draft] as its artifact's latest revision.
    pub fn save_artifact(&self, draft: &Draft) -> Result<Artifact, String> {
        self.artifacts.save(draft).inspect(|_| self.status.artifacts_changed())
    }

    /// The draft of an artifact, in what its components can do and its data can come from as the skills are now.
    pub fn draft_artifact(&self, slug: &str, title: &str, subtitle: &str, body: Value, data: Value) -> Result<Draft, String> {
        Draft::new(slug, title, subtitle, body, data, &self.reply_rules(), &self.providers())
    }

    /// Has the sources of the artifact [slug] run again if it's open: whether there is one.
    pub fn refresh_artifact(&self, slug: &str) -> bool {
        let known = self.artifacts.get(slug).is_some();
        if known {
            self.status.refresh_artifact(slug);
        }
        known
    }

    /// Saves an artifact's revision again as its latest.
    pub fn restore_artifact(&self, slug: &str, version: i64) {
        if self.artifacts.restore(slug, version) {
            self.status.artifacts_changed();
        }
    }

    /// Deletes the artifact [slug], unless it's been saved since [version], if that's given: whether it did.
    pub fn delete_artifact(&self, slug: &str, version: Option<i64>) -> Result<bool, String> {
        let deleted = self.artifacts.delete(slug, version)?;
        if deleted {
            self.status.artifacts_changed();
        }
        Ok(deleted)
    }
}
