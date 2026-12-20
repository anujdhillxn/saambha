//! The harness, model and effort the shown conversation runs with.

use crate::agent::preferences::Picks;
use super::Services;

impl Services {
    /// What the shown conversation (or the one *New conversation* starts) runs with.
    pub fn shown_picks(&self) -> Picks {
        self.harnesses.picks(self.open.shown().as_deref())
    }

    /// Switches the harness for the shown conversation (or the new one about to start), leaving the
    /// default picks untouched.
    pub fn switch_harness(&self, name: &str) {
        self.harnesses.switch_harness(name, self.open.shown().as_deref());
    }

    /// Switches the current harness's model for the shown conversation (or the new one about to start),
    /// leaving the default picks untouched.
    pub async fn switch_model(&self, model: &str) {
        self.harnesses.switch_model(model, self.open.shown().as_deref()).await;
    }

    /// Switches the effort for the shown conversation (or the new one about to start), leaving the
    /// default picks untouched.
    pub fn switch_effort(&self, effort: &str) {
        self.harnesses.switch_effort(effort, self.open.shown().as_deref());
    }
}

#[cfg(test)]
mod tests {
    use crate::agent::preferences::Preferences;
    use crate::services::Source;
    use crate::services::fakes::{picks, world};

    #[tokio::test]
    async fn the_models_to_switch_to_are_those_made_for_saambha() {
        assert_eq!(world().services.harnesses.models(None).await, ["saambha-gemma4:e4b", "saambha-gemma4:12b"]);
    }

    #[tokio::test]
    async fn switching_the_model_unloads_the_old_one_and_saves_only_the_open_conversation() {
        let w = world();
        w.services.resume("conv-1");

        w.services.switch_model("saambha-gemma4:12b").await;
        w.services.switch_model("saambha-gemma4:12b").await;

        assert_eq!(w.services.shown_picks().model, "saambha-gemma4:12b");
        assert_eq!(*w.ollama.unloaded.lock().unwrap(), ["saambha-gemma4:e4b"]);
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.model("builtin"), None);
        assert_eq!(kept.conversation("conv-1"), Some(picks("builtin", "saambha-gemma4:12b", "off")));
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_harness_on_an_existing_conversation_runs_typed_messages_there_and_leaves_defaults_be() {
        let w = world();
        w.services.run_in_shown(None, "first", Source::Typed).await;
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 1);

        // Switch the open conversation (conv-1) from builtin to claude and send a typed message.
        w.services.switch_harness("claude");
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.harness(), None);
        assert_eq!(kept.conversation("conv-1"), Some(picks("claude", "haiku", "low")));

        w.services.run_in_shown(Some("conv-1"), "second", Source::Typed).await;
        assert_eq!(w.claude.asked.lock().unwrap().len(), 1);
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 1);

        // Switching to a new conversation returns to the default (builtin); resuming conv-1 returns to claude.
        w.services.new_conversation();
        assert_eq!(w.services.shown_picks(), picks("builtin", "saambha-gemma4:e4b", "off"));
        w.services.resume("conv-1");
        assert_eq!(w.services.shown_picks(), picks("claude", "haiku", "low"));
    }

    // CHAT-11
    #[tokio::test]
    async fn switching_harness_on_new_conversation_applies_to_it_without_changing_defaults() {
        let w = world();
        w.services.new_conversation();
        w.services.switch_harness("claude");

        w.services.run_in_shown(None, "hello", Source::Typed).await;

        assert_eq!(w.claude.asked.lock().unwrap().len(), 1);
        assert!(w.assistant.asked.lock().unwrap().is_empty());
        let kept = Preferences::new(w.dir.path().join("preferences.json"));
        assert_eq!(kept.harness(), None);
        assert_eq!(kept.conversation("conv-1"), Some(picks("claude", "haiku", "low")));

        w.services.new_conversation();
        assert_eq!(w.services.shown_picks(), picks("builtin", "saambha-gemma4:e4b", "off"));
    }
}
