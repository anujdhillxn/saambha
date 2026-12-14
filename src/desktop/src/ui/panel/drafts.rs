//! What's typed and pasted in the chat's input and not yet sent, kept for each conversation (and one for
//! *New conversation*) while Saambha runs.

use std::collections::HashMap;
use std::path::PathBuf;

/// Unsent text and the files of unsent pictures.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub text: String,
    pub pictures: Vec<PathBuf>,
}

/// The drafts of the conversations not shown, and which one the input holds now.
#[derive(Default)]
pub struct Drafts {
    kept: HashMap<Option<String>, Draft>,
    shown: Option<String>,
}

impl Drafts {
    /// The input, holding [draft] for the conversation shown until now, comes to show [conversation]
    /// (None: *New conversation*): that one's draft, or None if it already shows it.
    pub fn switch(&mut self, conversation: Option<&str>, draft: Draft) -> Option<Draft> {
        if self.shown.as_deref() == conversation {
            return None;
        }
        let left = std::mem::replace(&mut self.shown, conversation.map(String::from));
        if draft != Draft::default() {
            self.kept.insert(left, draft);
        }
        Some(self.kept.remove(&self.shown).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str, pictures: &[&str]) -> Draft {
        Draft { text: text.into(), pictures: pictures.iter().map(PathBuf::from).collect() }
    }

    // CHAT-17
    #[test]
    fn each_conversation_gets_back_its_own_draft() {
        let mut drafts = Drafts::default();
        assert_eq!(drafts.switch(Some("a"), draft("new one", &["n.png"])), Some(Draft::default()));
        assert_eq!(drafts.switch(Some("b"), draft("for a", &["a.png"])), Some(Draft::default()));
        assert_eq!(drafts.switch(Some("a"), draft("for b", &[])), Some(draft("for a", &["a.png"])));
        assert_eq!(drafts.switch(None, Draft::default()), Some(draft("new one", &["n.png"])));
        assert_eq!(drafts.switch(Some("b"), Draft::default()), Some(draft("for b", &[])));
    }

    // CHAT-17
    #[test]
    fn showing_the_same_conversation_leaves_the_input_be_and_a_sent_draft_is_gone() {
        let mut drafts = Drafts::default();
        drafts.switch(Some("a"), Draft::default());
        assert_eq!(drafts.switch(Some("a"), draft("typing", &[])), None);
        drafts.switch(None, Draft::default()); // sent, which emptied a's input
        assert_eq!(drafts.switch(Some("a"), Draft::default()), Some(Draft::default()));
    }
}
