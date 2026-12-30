//! Conversations' titles: a model, asked apart from any conversation, sums up the command one starts with.

use std::sync::Arc;

use serde_json::json;

use crate::agent::builtin::chat::Chat;
use crate::agent::preferences::{Pair, Picks};
use crate::agent::{Answer, Assistant};

const MAX_WORDS: usize = 6;

pub struct Titler {
    /// The builtin harness's models.
    pub chat: Arc<dyn Chat>,
}

impl Titler {
    /// A title for [conversation], which starts with [command]: the answer of [writer], which [harness] runs,
    /// trimmed.
    pub async fn title(&self, writer: Pair, harness: &dyn Assistant, conversation: &str, command: &str) -> Result<String, String> {
        let prompt = format!("Give a title of at most {MAX_WORDS} words summing up the user's request. Answer with the title alone: \
                              no quotes, no full stop, nothing else.");
        let answer = if writer.harness == "builtin" {
            let messages = [json!({"role": "system", "content": prompt}), json!({"role": "user", "content": command})];
            let message = self.chat.complete(&writer.model, "off", &messages, &[], &|_| {}).await.map_err(|e| e.message)?.message;
            message["content"].as_str().unwrap_or_default().to_string()
        } else {
            let picks = Picks { harness: writer.harness, model: writer.model, effort: "off".into() };
            match harness.ask_alone(&format!("{conversation}-title"), &prompt, command, picks).await {
                Answer::Agent(text) => text,
                Answer::Saambha(why) | Answer::Error(why) => return Err(why),
            }
        };
        let title = answer.trim();
        if title.is_empty() { Err("the model gave no title".into()) } else { Ok(title.into()) }
    }
}

/// A conversation's name in the list: the [title] the model gave it, else what the user started it
/// with, [first_said] (read only when there's no title).
#[cfg(any(feature = "ui", test))]
pub fn shown(title: &str, first_said: impl FnOnce() -> Option<String>) -> String {
    if !title.is_empty() {
        return title.to_string();
    }
    first_said().map(|said| said.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

#[cfg(test)]
pub mod tests {
    use std::sync::Mutex;

    use serde_json::Value;

    use super::*;
    use crate::BoxFuture;
    use crate::agent::builtin::chat::{ChatError, Completion};
    use crate::services::fakes::{FakeAssistant, picks};

    /// Answers each request with [answer], keeping the model and messages it was asked with.
    #[derive(Default)]
    pub struct FakeChat {
        pub answer: Mutex<Option<Result<String, String>>>,
        pub asked: Mutex<Vec<(String, Vec<Value>)>>,
    }

    impl Chat for FakeChat {
        fn complete<'a>(&'a self, model: &'a str, _: &'a str, messages: &'a [Value], _: &'a [Value], _: crate::agent::EventHandler<'a>) -> BoxFuture<'a, Result<Completion, ChatError>> {
            self.asked.lock().unwrap().push((model.into(), messages.to_vec()));
            let answer = self.answer.lock().unwrap().clone().unwrap_or(Err("no answer".into()));
            Box::pin(async move {
                answer.map(|content| Completion { message: json!({"role": "assistant", "content": content}), prompt_tokens: None })
                      .map_err(|message| ChatError { message, transient: false })
            })
        }
    }

    async fn title(answer: Result<&str, &str>) -> (Result<String, String>, Vec<(String, Vec<Value>)>) {
        let chat = Arc::new(FakeChat { answer: Mutex::new(Some(answer.map(String::from).map_err(String::from))), ..FakeChat::default() });
        let writer = Pair { harness: "builtin".into(), model: "gemma4:e4b".into() };
        let title = Titler { chat: chat.clone() }.title(writer, &FakeAssistant::default(), "c1", "play\n some music please").await;
        (title, chat.asked.lock().unwrap().clone())
    }

    #[tokio::test]
    async fn the_builtin_model_is_asked_for_the_title_on_its_own() {
        let (titled, asked) = title(Ok("Playing music")).await;

        assert_eq!(titled.as_deref(), Ok("Playing music"));
        let (model, messages) = &asked[0];
        assert_eq!(model, "gemma4:e4b");
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1], json!({"role": "user", "content": "play\n some music please"}));
    }

    #[tokio::test]
    async fn the_title_is_the_answer_trimmed() {
        assert_eq!(title(Ok("  Playing some very nice music right now\n")).await.0.as_deref(), Ok("Playing some very nice music right now"));
    }

    #[tokio::test]
    async fn no_title_if_the_model_fails_or_gives_none() {
        assert!(title(Err("down")).await.0.is_err());
        assert!(title(Ok(" \n ")).await.0.is_err());
    }

    // CHAT-13
    #[tokio::test]
    async fn another_harness_is_asked_on_its_own_with_no_tools_or_history() {
        let (chat, claude) = (Arc::new(FakeChat::default()), FakeAssistant::default());
        *claude.reply.lock().unwrap() = Some("  Playing music\n".into());
        let title = async || {
            let writer = Pair { harness: "claude".into(), model: "haiku".into() };
            Titler { chat: chat.clone() }.title(writer, &claude, "c1", "play music").await
        };

        assert_eq!(title().await.as_deref(), Ok("Playing music"));
        assert_eq!(*claude.asked.lock().unwrap(), ["play music"]);
        let options = claude.options.lock().unwrap()[0].clone();
        assert!(options.raw && options.ephemeral && options.tools == Some(Vec::new()));
        assert_eq!(options.picks, Some(picks("claude", "haiku", "off")));
        assert!(chat.asked.lock().unwrap().is_empty());
        *claude.error.lock().unwrap() = Some("rate limited".into());
        assert_eq!(title().await, Err("rate limited".into()));
    }

    #[test]
    fn a_conversation_is_named_by_what_it_started_with() {
        assert_eq!(shown("", || Some("play\n  some   music".into())), "play some music");
    }

    #[test]
    fn a_conversation_is_named_by_its_title_once_it_has_one() {
        assert_eq!(shown("Turning it up", || unreachable!("the first exchange isn't read")), "Turning it up");
    }
}
