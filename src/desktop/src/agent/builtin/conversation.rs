//! A session's messages, kept in its file one JSON line each.

use std::io::Write;
use std::path::PathBuf;

use serde_json::Value;

pub struct Conversation {
    pub path: PathBuf,
}

impl Conversation {
    /// The messages saved, leaving out any line that can't be read.
    pub fn load(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }

    /// Saves [messages] after what's saved.
    pub fn append(&self, messages: &[Value]) {
        let written = self.path.parent().map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::OpenOptions::new().create(true).append(true).open(&self.path))
            .and_then(|mut file| file.write_all(lines(messages).as_bytes()));
        if let Err(e) = written {
            log::error!("Can't save the conversation to {}: {e}", self.path.display());
        }
    }

    /// The tokens of the model's context its last request in the conversation took, as the model reported
    /// them; none once compacted, till it's asked again.
    pub fn used(&self) -> Option<usize> {
        std::fs::read_to_string(self.used_path()).ok()?.trim().parse().ok()
    }

    pub fn set_used(&self, tokens: usize) {
        let written = self.path.parent().map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(self.used_path(), tokens.to_string()));
        if let Err(e) = written {
            log::error!("Can't save the context used beside {}: {e}", self.path.display());
        }
    }

    /// The tokens of context the model the conversation last ran with takes in, as Ollama told it then.
    pub fn window(&self) -> Option<usize> {
        std::fs::read_to_string(self.window_path()).ok()?.trim().parse().ok()
    }

    pub fn set_window(&self, tokens: usize) {
        let written = self.path.parent().map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(self.window_path(), tokens.to_string()));
        if let Err(e) = written {
            log::error!("Can't save the context window beside {}: {e}", self.path.display());
        }
    }

    fn window_path(&self) -> PathBuf {
        self.path.with_extension("window")
    }

    fn used_path(&self) -> PathBuf {
        self.path.with_extension("used")
    }

    /// Saves [messages] in place of what's saved, all at once: a failure leaves it as it was.
    pub fn replace(&self, messages: &[Value]) {
        let _ = std::fs::remove_file(self.used_path());
        let replacing = self.path.with_extension("jsonl.new");
        if let Err(e) = std::fs::write(&replacing, lines(messages)).and_then(|_| std::fs::rename(&replacing, &self.path)) {
            log::error!("Can't save the compacted conversation to {}: {e}", self.path.display());
        }
    }
}

fn lines(messages: &[Value]) -> String {
    messages.iter().map(|message| format!("{message}\n")).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn in_folder(dir: &tempfile::TempDir) -> Conversation {
        Conversation { path: dir.path().join("sessions/s1.jsonl") }
    }

    #[test]
    fn what_is_appended_is_loaded_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let conversation = in_folder(&dir);

        conversation.append(&[json!({"role": "user", "content": "hi"})]);
        conversation.append(&[json!({"role": "assistant", "content": "hello"}), json!({"role": "user", "content": "bye"})]);

        let said: Vec<Value> = conversation.load().into_iter().map(|m| m["content"].clone()).collect();
        assert_eq!(said, ["hi", "hello", "bye"]);
    }

    #[test]
    fn a_line_that_cant_be_read_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let conversation = in_folder(&dir);
        conversation.append(&[json!({"content": "one"})]);
        std::fs::OpenOptions::new().append(true).open(&conversation.path).unwrap().write_all(b"{cut off\n").unwrap();
        conversation.append(&[json!({"content": "two"})]);

        assert_eq!(conversation.load(), [json!({"content": "one"}), json!({"content": "two"})]);
    }

    #[test]
    fn replacing_leaves_only_the_new_messages() {
        let dir = tempfile::tempdir().unwrap();
        let conversation = in_folder(&dir);
        conversation.append(&[json!({"content": "old"}), json!({"content": "older"})]);

        conversation.replace(&[json!({"content": "summary"})]);

        assert_eq!(conversation.load(), [json!({"content": "summary"})]);
        assert_eq!(std::fs::read_dir(dir.path().join("sessions")).unwrap().count(), 1); // nothing left beside it
    }

    #[test]
    fn the_context_used_is_kept_till_compacted() {
        let dir = tempfile::tempdir().unwrap();
        let conversation = in_folder(&dir);
        assert_eq!(conversation.used(), None);

        conversation.set_used(9830);
        assert_eq!(in_folder(&dir).used(), Some(9830));

        conversation.replace(&[json!({"content": "summary"})]);
        assert_eq!(conversation.used(), None);
    }

    #[test]
    fn the_context_window_is_kept_through_compaction() {
        let dir = tempfile::tempdir().unwrap();
        let conversation = in_folder(&dir);
        assert_eq!(conversation.window(), None);

        conversation.set_window(40960);
        conversation.replace(&[json!({"content": "summary"})]);

        assert_eq!(in_folder(&dir).window(), Some(40960));
    }

    #[test]
    fn a_session_never_saved_has_no_messages() {
        let dir = tempfile::tempdir().unwrap();

        assert!(in_folder(&dir).load().is_empty());
    }
}
