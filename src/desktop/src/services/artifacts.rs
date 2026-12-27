//! Saving and deleting artifacts, with the chat told of each change, and the conversation each has of its own.

use serde_json::{Value, json};

use super::Services;
use crate::agents::team::started_from;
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

    /// The conversation of the artifact [slug], from the first time it's asked for.
    pub fn artifact_conversation(&self, slug: &str) -> String {
        self.artifact_chats.conversation(slug, &self.new_conversation_id)
    }

    /// What a message in [conversation] tells the agent of the artifact whose conversation it is, as the chat
    /// shows it: nothing if it's no artifact's.
    pub(super) fn about_artifact(&self, conversation: &str) -> String {
        let artifact = self.artifact_chats.slug(conversation).and_then(|slug| {
            let older = self.artifact_chats.viewed(&slug).and_then(|version| self.artifacts.revision(&slug, version));
            let (title, version) = match older {
                Some(older) => (older.title, older.version),
                None => self.artifacts.get(&slug).map(|latest| (latest.title, latest.version))?,
            };
            Some(json!({ "slug": slug, "title": title, "version": version }))
        });
        artifact.map(|artifact| format!("[open artifact {artifact}] ")).unwrap_or_default()
    }

    /// Deletes the artifact [slug] with its conversation and the subtasks started from it, unless it's been saved
    /// since [version], if that's given: whether it did.
    pub fn delete_artifact(&self, slug: &str, version: Option<i64>) -> Result<bool, String> {
        let deleted = self.artifacts.delete(slug, version)?;
        if deleted {
            if let Some(conversation) = self.artifact_chats.remove(slug) {
                self.erase_with_subtasks(conversation);
            }
            self.status.artifacts_changed();
        }
        Ok(deleted)
    }

    fn erase_with_subtasks(&self, conversation: String) {
        let mut conversations = started_from(std::slice::from_ref(&conversation), &self.subtask_parents());
        conversations.push(conversation);
        for conversation in conversations {
            for watch in self.status.activity().watching_in(&conversation) {
                self.stop_watch(watch.id);
            }
            self.erase(&conversation);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::agent::harnesses::Overrides;
    use crate::services::Source;
    use crate::services::fakes::{World, soon, world};

    fn save(w: &World, slug: &str, title: &str) {
        w.services.save_artifact(&w.services.draft_artifact(slug, title, "", json!({"type": "text", "text": "x"}), json!({})).unwrap()).unwrap();
    }

    fn asked(w: &World) -> Vec<String> {
        w.assistant.asked.lock().unwrap().clone()
    }

    // ART-14, ART-16
    #[tokio::test]
    async fn a_message_in_an_artifacts_conversation_says_which_artifact_and_version_is_viewed() {
        let w = world();
        save(&w, "a", "One");
        save(&w, "a", "Two");
        let chat = w.services.artifact_conversation("a");
        assert_eq!(w.services.artifact_conversation("a"), chat);
        assert_ne!(w.services.artifact_conversation("b"), chat);
        let say = async |conversation: &str, text: &str| { w.services.run_in_shown(Some(conversation), text, Source::Typed).await; };

        say(&chat, "add a row").await;
        w.services.artifact_chats.view(Some(("a".into(), 1)));
        say(&chat, "what changed?").await;
        say("other", "hi").await;

        assert_eq!(asked(&w), [r#"[typed] [open artifact {"slug":"a","title":"Two","version":2}] add a row"#,
                               r#"[typed] [open artifact {"slug":"a","title":"One","version":1}] what changed?"#, "[typed] hi"]);
        assert_eq!(w.services.history.first_said(&chat).as_deref(), Some("add a row"), "the context shows in the chat");
        assert_eq!(w.services.open.shown(), None, "it took the chat's conversation's place");
    }

    // ART-14
    #[tokio::test]
    async fn deleting_an_artifact_erases_its_conversation_and_what_runs_from_it_for_good() {
        let w = world();
        save(&w, "a", "A");
        let chat = w.services.artifact_conversation("a");
        w.services.run_in_shown(Some(&chat), "hi", Source::Typed).await;
        w.services.run_in_shown(Some("other"), "hi", Source::Typed).await;
        w.assistant.holding.store(true, Ordering::SeqCst);
        let subtask = w.services.subtask(&chat, "Look it up", None, &Overrides::default()).await.unwrap();
        w.services.watch(&chat, "sleep 60", None).unwrap();
        let services: Arc<Services> = w.services.clone();
        let running = { let chat = chat.clone(); tokio::spawn(async move { services.run_in_shown(Some(&chat), "more", Source::Typed).await }) };
        soon(|| asked(&w).len() == 4 && w.services.history.has(&subtask)).await;

        assert_eq!(w.services.delete_artifact("a", Some(7)), Ok(false));
        assert!(w.services.history.has(&chat), "it went with an artifact that's still there");
        assert_eq!(w.services.delete_artifact("a", None), Ok(true));

        assert_eq!(running.await.unwrap().summary, "Stopped.");
        w.assistant.holding.store(false, Ordering::SeqCst);
        // Whatever runs in the background, the subtask telling its parent included, holds the services until it ends.
        soon(|| Arc::strong_count(&w.services) == 1).await;
        assert!(w.services.status.activity().watching.is_empty());
        assert_eq!(w.services.history.summaries().into_iter().map(|c| c.session).collect::<Vec<_>>(), ["other"]);
        assert_eq!(asked(&w).len(), 4, "the subtask's reply started it again");
        save(&w, "a", "A");
        assert_ne!(w.services.artifact_conversation("a"), chat);
    }
}
