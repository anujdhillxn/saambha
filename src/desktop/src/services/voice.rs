//! What's said to Saambha through the hotkey.

use std::io::Write;
use std::sync::Arc;

use crate::agent::reply::Reply;
use super::{Services, Source};

#[derive(Debug, PartialEq)]
pub enum VoiceError {
    /// The recording can't be read.
    Unreadable,
    /// Nothing was said in it.
    Silent,
}

impl Services {
    /// The hotkey started recording (cutting off the narration) or stopped without anything to send.
    pub fn listen(&self, listening: bool) {
        if listening {
            self.speaker.stop();
        }
        self.status.set_listening(listening);
    }

    /// Runs what's said in the hotkey's recording ([audio], its file's [suffix] e.g. ".wav") as a command:
    /// what was said, and the reply.
    pub async fn voice(self: &Arc<Self>, audio: &[u8], suffix: &str) -> Result<(String, Reply), VoiceError> {
        self.status.set_listening(false);
        self.speaker.stop();
        log::info!("VOICE upload: {} bytes ({suffix})", audio.len());
        let file = tempfile::Builder::new().prefix("saambha-voice-").suffix(suffix).tempfile()
            .and_then(|mut file| file.write_all(audio).map(|_| file));
        let file = file.map_err(|e| {
            log::error!("Can't keep the recording: {e}");
            VoiceError::Unreadable
        })?;
        let text = self.transcriber.transcribe(file.path()).await.map_err(|e| {
            log::warn!("Could not decode audio ({} bytes): {e}", audio.len());
            VoiceError::Unreadable
        })?;
        if text.is_empty() {
            return Err(VoiceError::Silent);
        }
        let reply = self.run_command(&text, true, Source::Spoken).await;
        Ok((text, reply))
    }
}
