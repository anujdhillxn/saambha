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

/// What a message says before the files of the pictures pasted into it, which the agent reads, and after them.
const PICTURES: (&str, &str) = ("[Pasted pictures, read them to see them: ", "]");

impl Draft {
    /// It as the message sent.
    pub fn message(&self) -> String {
        if self.pictures.is_empty() {
            return self.text.clone();
        }
        let files: Vec<String> = self.pictures.iter().map(|path| path.display().to_string()).collect();
        format!("{}\n\n{}{}{}", self.text, PICTURES.0, files.join(", "), PICTURES.1).trim().to_string()
    }

    /// The draft that was sent as [message].
    pub fn of(message: &str) -> Draft {
        let pasted = message.strip_suffix(PICTURES.1).and_then(|rest| rest.rsplit_once(PICTURES.0))
            .filter(|(text, _)| text.is_empty() || text.ends_with("\n\n"));
        match pasted {
            Some((text, files)) => Draft { text: text.trim_end().into(), pictures: files.split(", ").map(PathBuf::from).collect() },
            None => Draft { text: message.into(), pictures: Vec::new() },
        }
    }

    /// It with [after] after it, on a line of its own.
    pub fn then(self, after: Draft) -> Draft {
        let text = [self.text, after.text].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n");
        Draft { text, pictures: self.pictures.into_iter().chain(after.pictures).collect() }
    }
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

    // CHAT-38, CHAT-40
    #[test]
    fn a_message_is_its_draft_again() {
        for draft in [draft("Look", &["/a b/1.png", "/2.png"]), draft("", &["/1.png"]), draft("Two\n\nlines [x]", &[])] {
            assert_eq!(Draft::of(&draft.message()), draft);
        }
    }

    // CHAT-37, CHAT-38
    #[test]
    fn what_is_added_goes_on_a_line_of_its_own() {
        assert_eq!(draft("a", &["1"]).then(draft("b", &["2"])), draft("a\nb", &["1", "2"]));
        assert_eq!(draft("", &[]).then(draft("b", &[])), draft("b", &[]));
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
