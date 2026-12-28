//! The session each harness carries each of Saambha's conversations on in.

use std::io::Read;
use std::path::PathBuf;

use super::{Context, Usage};

/// A random (version 4) UUID, for a new conversation or session.
pub fn uuid() -> String {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).expect("random bytes");
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex: String = b.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// A harness's sessions: a file in [dir] for each conversation, named by it and holding the session.
pub struct Sessions {
    dir: PathBuf,
}

impl Sessions {
    pub fn new(dir: PathBuf) -> Sessions {
        Sessions { dir }
    }

    /// The session [conversation] runs in, once it has run.
    pub fn get(&self, conversation: &str) -> Option<String> {
        let path = self.path(conversation)?;
        Some(std::fs::read_to_string(path).ok()?.trim().to_string()).filter(|session| !session.is_empty())
    }

    pub fn set(&self, conversation: &str, session: &str) {
        if let Err(why) = self.write(conversation, session) {
            log::error!("{why}");
        }
    }

    /// [conversation] runs in [session] from now on.
    pub fn write(&self, conversation: &str, session: &str) -> Result<(), String> {
        let path = self.path(conversation).ok_or_else(|| format!("Invalid conversation id: {conversation:?}"))?;
        std::fs::create_dir_all(&self.dir).and_then(|()| std::fs::write(&path, session))
            .map_err(|e| format!("Can't keep the session of {conversation} in {}: {e}", path.display()))
    }

    fn context_path(&self, conversation: &str) -> Option<PathBuf> {
        Some(self.path(conversation)?.with_extension("context"))
    }

    pub fn save_context(&self, conversation: &str, context: Context) {
        let Some(path) = self.context_path(conversation) else { return };
        let body = serde_json::json!({"used": context.used, "window": context.window}).to_string();
        if let Err(e) = path.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(&path, body)) {
            log::error!("Can't keep context for {conversation} in {}: {e}", path.display());
        }
    }

    pub fn context(&self, conversation: &str) -> Option<Context> {
        let text = std::fs::read_to_string(self.context_path(conversation)?).ok()?;
        let saved: serde_json::Value = serde_json::from_str(&text).ok()?;
        Some(Context { used: saved["used"].as_u64()? as usize, window: saved["window"].as_u64()? as usize })
    }

    /// The running totals last reported by this session. A replacement starts from zero.
    pub fn totals(&self, conversation: &str, session: &str) -> Option<Usage> {
        let bytes = std::fs::read(self.path(conversation)?.with_extension("usage")).ok()?;
        let (id, usage): (String, Usage) = serde_json::from_slice(&bytes).ok()?;
        (id == session).then_some(usage)
    }

    pub fn save_totals(&self, conversation: &str, session: &str, totals: &Usage) {
        let Some(path) = self.path(conversation) else { return };
        let path = path.with_extension("usage");
        let body = serde_json::to_vec(&(session, totals)).expect("usage is serializable");
        if let Err(e) = std::fs::write(&path, body) {
            log::error!("Can't keep usage for {conversation} in {}: {e}", path.display());
        }
    }

    pub fn fork(&self, from: &str, old: &str, to: &str, new: &str) -> Result<(), String> {
        self.write(to, new)?;
        if let Some(totals) = self.totals(from, old) {
            self.save_totals(to, new, &totals);
        }
        Ok(())
    }

    /// Where [conversation]'s session is kept, if it can name a file.
    fn path(&self, conversation: &str) -> Option<PathBuf> {
        let named = !conversation.is_empty() && conversation.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        named.then(|| self.dir.join(conversation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_uuids() {
        let id = uuid();

        assert_eq!((id.len(), &id[14..15]), (36, "4"));
        assert_ne!(id, uuid());
    }

    #[test]
    fn a_conversations_session_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = Sessions::new(dir.path().join("claude"));
        assert_eq!(sessions.get("c1"), None);

        sessions.set("c1", "s1");
        sessions.set("c2", "s2");
        sessions.set("c1", "s3");

        assert_eq!((sessions.get("c1").as_deref(), sessions.get("c2").as_deref()), (Some("s3"), Some("s2")));
    }

    #[test]
    fn only_a_conversation_id_names_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = Sessions::new(dir.path().join("claude"));

        sessions.set("../escape", "s1");

        assert_eq!(sessions.get("../escape"), None);
        assert!(!dir.path().join("escape").exists());
    }
}
