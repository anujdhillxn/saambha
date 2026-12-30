//! Saving and deleting artifacts, with the chat told of each change, and the conversations each has.

use serde_json::{Value, json};

use super::Services;
use crate::artifact_chats::{Chats, Viewed};
use crate::artifacts::{Artifact, Draft};
use crate::subtasks::started_from;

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

    /// Saves an artifact's revision again as its latest: the artifact then, if the revision is kept.
    pub fn restore_artifact(&self, slug: &str, version: i64) -> Result<Option<Artifact>, String> {
        self.artifacts.restore(slug, version).inspect(|restored| if restored.is_some() { self.status.artifacts_changed() })
    }

    /// The conversations of the artifact [slug], one from the first time they're asked for.
    pub fn chats_of_artifact(&self, slug: &str) -> Chats {
        self.artifact_chats.of(slug, &self.new_conversation_id)
    }

    /// Selects a new conversation for the artifact [slug], unless [shown], the one its chat shows, is still
    /// empty: the one to show.
    pub fn new_artifact_conversation(&self, slug: &str, shown: &str) -> String {
        if !self.history.has(shown) {
            return shown.into();
        }
        let conversation = (self.new_conversation_id)();
        self.artifact_chats.add(slug, &conversation);
        conversation
    }

    /// Moves [conversation], one of the user's own, to the artifact [slug], which then has it selected; if it was
    /// open, the next command starts a new one. Whether there is such an artifact.
    pub fn move_to_artifact(&self, conversation: &str, slug: &str) -> bool {
        if self.artifacts.get(slug).is_none() {
            return false;
        }
        self.chats_of_artifact(slug);
        self.artifact_chats.add(slug, conversation);
        if self.open.shown().as_deref() == Some(conversation) {
            self.new_conversation();
        }
        true
    }

    /// What a message in [conversation] tells the agent of the artifact it's sent [beside], or else of the one
    /// whose conversation it is, at its latest version: nothing if there's neither.
    pub(super) fn about_artifact(&self, conversation: &str, beside: Option<&Viewed>) -> String {
        let viewed = beside.cloned().or_else(|| self.artifact_chats.owner(conversation).map(|slug| Viewed { slug, version: None }));
        let artifact = viewed.and_then(|Viewed { slug, version }| {
            let older = version.and_then(|version| self.artifacts.revision(&slug, version));
            let (title, version) = match older {
                Some(older) => (older.title, older.version),
                None => self.artifacts.get(&slug).map(|latest| (latest.title, latest.version))?,
            };
            Some(json!({ "slug": slug, "title": title, "version": version }))
        });
        artifact.map(|artifact| format!("[open artifact {artifact}] ")).unwrap_or_default()
    }

    /// Deletes the artifact [slug] with its conversations and the subtasks started from them, unless it's been saved
    /// since [version], if that's given: whether it did.
    pub fn delete_artifact(&self, slug: &str, version: Option<i64>) -> Result<bool, String> {
        let deleted = self.artifacts.delete(slug, version)?;
        if deleted {
            if let Some(chats) = self.artifact_chats.remove(slug) {
                self.erase_with_subtasks(chats.owned);
            }
            self.status.artifacts_changed();
        }
        Ok(deleted)
    }

    fn erase_with_subtasks(&self, mut conversations: Vec<String>) {
        conversations.extend(started_from(&conversations, &self.subtasks.parents()));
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
    use crate::services::Source;
    use crate::services::fakes::{World, soon, subtask, world};

    fn save(w: &World, slug: &str, title: &str) {
        w.services.save_artifact(&w.services.draft_artifact(slug, title, "", json!({"type": "text", "text": "x"}), json!({})).unwrap()).unwrap();
    }

    fn asked(w: &World) -> Vec<String> {
        w.assistant.asked.lock().unwrap().clone()
    }

    // ART-14, ART-16
    #[tokio::test]
    async fn a_message_beside_an_artifact_says_which_and_the_version_viewed() {
        let w = world();
        save(&w, "a", "One");
        save(&w, "a", "Two");
        let chat = w.services.chats_of_artifact("a").selected;
        assert_eq!(w.services.chats_of_artifact("a").selected, chat);
        assert_ne!(w.services.chats_of_artifact("b").selected, chat);
        let say = async |version: Option<Option<i64>>, conversation: &str, text: &str| {
            let beside = version.map(|version| Viewed { slug: "a".into(), version });
            w.services.run_beside(beside, Some(conversation), text, Source::Typed).await;
        };

        say(Some(None), &chat, "add a row").await;
        say(Some(Some(1)), &chat, "what changed?").await;
        say(None, &chat, "go on").await;
        say(None, "other", "hi").await;

        assert_eq!(asked(&w), [r#"[typed] [open artifact {"slug":"a","title":"Two","version":2}] add a row"#,
                               r#"[typed] [open artifact {"slug":"a","title":"One","version":1}] what changed?"#,
                               r#"[typed] [open artifact {"slug":"a","title":"Two","version":2}] go on"#, "[typed] hi"]);
        assert_eq!(w.services.history.first_said(&chat).as_deref(), Some("add a row"), "the context shows in the chat");
        assert_eq!(w.services.open.shown(), None, "it took the chat's conversation's place");
    }

    // ART-15
    #[tokio::test]
    async fn a_new_chat_is_another_of_the_artifacts_unless_the_one_shown_is_empty() {
        let w = world();
        let first = w.services.chats_of_artifact("a").selected;
        assert_eq!(w.services.new_artifact_conversation("a", &first), first);
        w.services.run_in_shown(Some(&first), "hi", Source::Typed).await;

        let second = w.services.new_artifact_conversation("a", &first);

        let chats = w.services.chats_of_artifact("a");
        assert_eq!((chats.owned, chats.selected), (vec![first, second.clone()], second));
    }

    // ART-14, ART-16, ART-17
    #[tokio::test]
    async fn a_conversation_moved_to_an_artifact_is_one_of_its_own() {
        let w = world();
        save(&w, "a", "A");
        w.services.run_in_shown(None, "hi", Source::Typed).await;
        let mine = w.services.open.shown().unwrap();

        assert!(!w.services.move_to_artifact(&mine, "gone"));
        assert_eq!((w.services.artifact_chats.owner(&mine), w.services.open.shown()), (None, Some(mine.clone())));

        assert!(w.services.move_to_artifact(&mine, "a"));
        let chats = w.services.chats_of_artifact("a");
        assert_eq!((chats.owned.len(), &chats.owned[1], &chats.selected), (2, &mine, &mine));
        assert_eq!(w.services.open.shown(), None, "the next command would go on in it");

        w.services.run_in_shown(Some(&mine), "go on", Source::Typed).await;
        assert_eq!(asked(&w)[1], r#"[typed] [open artifact {"slug":"a","title":"A","version":1}] go on"#);

        w.services.delete_artifact("a", None).unwrap();
        assert!(!w.services.history.has(&mine));
    }

    // ART-14
    #[tokio::test]
    async fn deleting_an_artifact_erases_its_conversations_and_what_runs_from_it_for_good() {
        let w = world();
        save(&w, "a", "A");
        let chat = w.services.chats_of_artifact("a").selected;
        w.services.run_in_shown(Some(&chat), "hi", Source::Typed).await;
        let second = w.services.new_artifact_conversation("a", &chat);
        w.services.run_in_shown(Some(&second), "hi", Source::Typed).await;
        w.services.run_in_shown(Some("other"), "hi", Source::Typed).await;
        w.assistant.holding.store(true, Ordering::SeqCst);
        let subtask = subtask(&w, &chat, "Look it up", None).await;
        w.services.watch(&chat, "sleep 60", None).unwrap();
        let services: Arc<Services> = w.services.clone();
        let running = { let chat = chat.clone(); tokio::spawn(async move { services.run_in_shown(Some(&chat), "more", Source::Typed).await }) };
        soon(|| asked(&w).len() == 5 && w.services.history.has(&subtask)).await;

        assert_eq!(w.services.delete_artifact("a", Some(7)), Ok(false));
        assert!(w.services.history.has(&chat), "it went with an artifact that's still there");
        assert_eq!(w.services.delete_artifact("a", None), Ok(true));

        assert_eq!(running.await.unwrap().summary, "Stopped.");
        w.assistant.holding.store(false, Ordering::SeqCst);
        // Whatever runs in the background, the subtask telling its parent included, holds the services until it ends.
        soon(|| Arc::strong_count(&w.services) == 1).await;
        assert!(w.services.status.activity().watching.is_empty());
        assert_eq!(w.services.history.summaries().into_iter().map(|c| c.session).collect::<Vec<_>>(), ["other"]);
        assert_eq!(asked(&w).len(), 5, "the subtask's reply started it again");
        save(&w, "a", "A");
        assert_ne!(w.services.chats_of_artifact("a").selected, chat);
    }
}
