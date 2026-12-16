//! Speaking replies on the desktop (piper | aplay).

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use crate::agent::preferences::Preferences;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

pub trait Speaker: Send + Sync {
    /// Speaks [text], replacing any narration already playing.
    fn speak(&self, text: &str);
    fn stop(&self);
    /// Pauses the narration playing, if [paused], else carries it on.
    fn pause(&self, paused: bool);
}

/// Speaks replies on the desktop, one at a time, and says through [on_speaking] when it starts and stops.
///
/// Each narration is a piper | aplay pipeline in its own process group, so stopping it stops both.
pub struct Narrator {
    preferences: Arc<Preferences>,
    piper: PathBuf,
    voice: PathBuf,
    aplay: String,
    on_speaking: Arc<dyn Fn(bool) + Send + Sync>,
    /// The process group speaking now, and which narration it is.
    speech: Arc<Mutex<Option<(i32, u64)>>>,
    narrations: Mutex<u64>,
}

fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

impl Narrator {
    pub fn new(preferences: Arc<Preferences>, piper: &Path, voice: &Path, aplay: &str, on_speaking: impl Fn(bool) + Send + Sync + 'static) -> Narrator {
        Narrator { preferences, piper: piper.into(), voice: voice.into(), aplay: aplay.into(), on_speaking: Arc::new(on_speaking), speech: Arc::default(), narrations: Mutex::new(0) }
    }

    fn stop_locked(&self, speech: &mut Option<(i32, u64)>) {
        if let Some((group, _)) = speech.take() {
            // SAFETY: a plain syscall; the group may have ended already, which is fine.
            if unsafe { libc::killpg(group, libc::SIGTERM) } == 0 {
                log::info!("Stopped narration");
            }
            // A paused narration only ends once it carries on.
            // SAFETY: as above.
            unsafe { libc::killpg(group, libc::SIGCONT) };
            (self.on_speaking)(false);
        }
    }
}

impl Speaker for Narrator {
    fn speak(&self, text: &str) {
        let mut speech = self.speech.lock().unwrap();
        self.stop_locked(&mut speech);
        let voice = self.preferences.voice();
        if voice.disabled { return; }
        let model = voice.model.as_deref().unwrap_or(&self.voice);
        let play = if voice.speaker.is_empty() {
            format!("{} -r 22050 -f S16_LE -q", quote(&self.aplay))
        } else {
            format!("pw-play --raw --rate 22050 --channels 1 --format s16 --target {} -", quote(&voice.speaker))
        };
        let pipeline = format!("{} -m {} --output-raw | {play}", quote(&self.piper.to_string_lossy()), quote(&model.to_string_lossy()));
        // The text goes in on stdin, so the shell never sees it.
        let child = Command::new("sh").arg("-c").arg(pipeline).stdin(Stdio::piped()).process_group(0).spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(e) => return log::error!("Can't speak: {e}"),
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes()); // a pipeline that's gone already has nothing to say
        }
        let narration = {
            let mut narrations = self.narrations.lock().unwrap();
            *narrations += 1;
            *narrations
        };
        *speech = Some((child.id() as i32, narration));
        (self.on_speaking)(true);
        let (current, on_speaking) = (self.speech.clone(), self.on_speaking.clone());
        std::thread::spawn(move || {
            let _ = child.wait();
            let mut speech = current.lock().unwrap();
            if speech.is_some_and(|(_, n)| n == narration) {
                // not already stopped or replaced
                *speech = None;
                on_speaking(false);
            }
        });
    }

    fn stop(&self) {
        self.stop_locked(&mut self.speech.lock().unwrap());
    }

    fn pause(&self, paused: bool) {
        if let Some((group, _)) = *self.speech.lock().unwrap() {
            // SAFETY: a plain syscall; the group may have ended already, which is fine.
            unsafe { libc::killpg(group, if paused { libc::SIGSTOP } else { libc::SIGCONT }) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::agent::tests::fake;

    struct Spoken {
        dir: tempfile::TempDir,
        narrator: Narrator,
        speaking: Arc<Mutex<Vec<bool>>>,
    }

    impl Spoken {
        fn new() -> Spoken {
            let dir = tempfile::tempdir().unwrap();
            let speaking = Arc::new(Mutex::new(Vec::new()));
            let said = speaking.clone();
            let narrator = Narrator::new(Arc::new(Preferences::new(dir.path().join("preferences.json"))), &PathBuf::from(fake("piper")), &dir.path().join("voice.onnx"), &fake("aplay"),
                                         move |on| said.lock().unwrap().push(on));
            Spoken { dir, narrator, speaking }
        }

        fn text(&self) -> String {
            std::fs::read_to_string(self.dir.path().join("spoken.txt")).unwrap_or_default()
        }

        fn piper(&self) -> i32 {
            std::fs::read_to_string(self.dir.path().join("piper.pid")).unwrap().trim().parse().unwrap()
        }

        fn speaking(&self) -> Vec<bool> {
            self.speaking.lock().unwrap().clone()
        }
    }

    impl Drop for Spoken {
        fn drop(&mut self) {
            self.narrator.stop();
        }
    }

    fn wait_until(condition: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn running(pid: i32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| stat.split_whitespace().nth(2) != Some("Z"))
    }

    #[test]
    fn a_reply_is_spoken_verbatim_without_running_shell_syntax() {
        let spoken = Spoken::new();
        let marker = spoken.dir.path().join("pwned");
        let text = format!("It costs $5 `touch {0}` $(touch {0}) \"quoted\" it's\nsecond line", marker.display());

        spoken.narrator.speak(&text);

        assert!(wait_until(|| spoken.text() == text));
        assert!(!marker.exists());
    }

    #[test]
    fn desktop_voice_changes_apply_to_the_next_reply() {
        let spoken = Spoken::new();
        let prefs = &spoken.narrator.preferences;
        prefs.update_voice(|v| v.disabled = true);
        spoken.narrator.speak("silent");
        assert!(spoken.speaking().is_empty());
        let dir = spoken.dir.path().join("other voice");
        std::fs::create_dir(&dir).unwrap();
        prefs.update_voice(|v| {
            v.disabled = false;
            v.model = Some(dir.join("selected.onnx"));
            v.microphone = "desk".into();
        });
        let reopened = Preferences::new(spoken.dir.path().join("preferences.json"));
        assert_eq!(reopened.voice(), prefs.voice());
        spoken.narrator.speak("spoken");
        assert!(wait_until(|| std::fs::read_to_string(dir.join("spoken.txt")).is_ok_and(|s| s == "spoken")));
    }

    #[test]
    fn it_says_when_it_starts_and_stops_speaking() {
        let spoken = Spoken::new();

        spoken.narrator.speak("short"); // the fake piper finishes straight away

        assert!(wait_until(|| spoken.speaking() == [true, false]));
    }

    #[test]
    fn a_new_reply_cuts_off_the_one_playing() {
        let spoken = Spoken::new();
        std::fs::write(spoken.dir.path().join("speech_seconds"), "30").unwrap();
        spoken.narrator.speak("first");
        assert!(wait_until(|| spoken.text() == "first"));
        let first = spoken.piper();

        spoken.narrator.speak("second");

        assert!(wait_until(|| !running(first)));
        assert!(wait_until(|| spoken.text() == "second"));
        assert_eq!(spoken.speaking(), [true, false, true]);
    }

    #[test]
    fn stop_ends_the_narration() {
        let spoken = Spoken::new();
        std::fs::write(spoken.dir.path().join("speech_seconds"), "30").unwrap();
        spoken.narrator.speak("hello");
        assert!(wait_until(|| spoken.text() == "hello"));

        spoken.narrator.stop();

        assert!(wait_until(|| !running(spoken.piper())));
        assert_eq!(spoken.speaking(), [true, false]);
    }

    fn state(pid: i32) -> Option<String> {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?.split_whitespace().nth(2).map(str::to_string)
    }

    #[test]
    fn a_paused_narration_carries_on_or_stops() {
        let spoken = Spoken::new();
        std::fs::write(spoken.dir.path().join("speech_seconds"), "30").unwrap();
        spoken.narrator.speak("hello");
        assert!(wait_until(|| spoken.text() == "hello"));
        let piper = spoken.piper();

        spoken.narrator.pause(true);
        assert!(wait_until(|| state(piper).as_deref() == Some("T")));
        spoken.narrator.pause(false);
        assert!(wait_until(|| state(piper).as_deref() == Some("S")));
        spoken.narrator.pause(true);
        spoken.narrator.stop();

        assert!(wait_until(|| !running(piper)));
        assert_eq!(spoken.speaking(), [true, false]);
    }

    #[test]
    fn stop_with_nothing_playing() {
        let spoken = Spoken::new();

        spoken.narrator.stop();

        assert!(spoken.speaking().is_empty());
    }
}
