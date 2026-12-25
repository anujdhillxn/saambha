//! Conversations' titles: the builtin harness's model, asked apart from any conversation, sums up the
//! command one starts with.

use std::sync::Arc;

use serde_json::json;

use crate::agent::builtin::chat::Chat;
use crate::agent::model::Choice;

const MAX_WORDS: usize = 6;

pub struct Titler {
    pub chat: Arc<dyn Chat>,
    /// The builtin harness's model, as it's switched.
    pub model: Arc<Choice>,
}

impl Titler {
    /// A title for a conversation that starts with [command]: the model's answer, trimmed.
    pub async fn title(&self, command: &str) -> Result<String, String> {
        let messages = [
            json!({"role": "system", "content": format!(
                "Give a title of at most {MAX_WORDS} words summing up the user's request. Answer with the title alone: \
                 no quotes, no full stop, nothing else.")}),
            json!({"role": "user", "content": command}),
        ];
        let message = self.chat.complete(&self.model.get(), "off", &messages, &[], &|_| {}).await.map_err(|e| e.message)?.message;
        let title = message["content"].as_str().unwrap_or_default().trim();
        if title.is_empty() { Err("the model gave no title".into()) } else { Ok(title.into()) }
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::Mutex;

    use serde_json::Value;

    use super::*;
    use crate::BoxFuture;
    use crate::agent::builtin::chat::{ChatError, Completion};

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
        let titler = Titler { chat: chat.clone(), model: Arc::new(Choice::new("gemma4:e4b")) };
        let title = titler.title("play\n some music please").await;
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
}
