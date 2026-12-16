//! `saambha listen`, what the voice shortcut runs: the first press starts recording (the dot shows it
//! listening, and any reply being spoken stops), the next stops it and sends what was said.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where the recording in progress is, and its recorder's process id.
pub struct Recording {
    pub audio: PathBuf,
    pub pid_file: PathBuf,
}

impl Recording {
    /// In [dir], the user's runtime directory.
    pub fn in_dir(dir: &Path) -> Recording {
        Recording { audio: dir.join("saambha-listen.wav"), pid_file: dir.join("saambha-listen.pid") }
    }

    /// Starts recording, or stops it and sends it, to the Saambha at [port], trusting [ca].
    pub fn toggle(&self, ca: &Path, port: u16, voice: &crate::agent::preferences::Voice) -> Result<(), String> {
        let server = |method: &str, path: &str, form: Option<String>| {
            let mut curl = Command::new("curl");
            curl.args(["-sS", "-o", "/dev/null", "--max-time", if form.is_some() { "130" } else { "2" }, "--cacert"]).arg(ca)
                .args(["-X", method]);
            if let Some(form) = form { curl.args(["-F", &form]); }
            curl.arg(format!("https://127.0.0.1:{port}/{path}")).status().is_ok_and(|s| s.success())
        };
        let mute = |on: bool| { let _ = Command::new("wpctl").args(["set-mute", "@DEFAULT_AUDIO_SINK@", if on { "1" } else { "0" }]).status(); };
        if let Ok(pid) = std::fs::read_to_string(&self.pid_file) {
            let _ = std::fs::remove_file(&self.pid_file);
            let _ = Command::new("kill").args(["-INT", pid.trim()]).status();
            wait_gone(pid.trim());
            mute(false);
            let said = std::fs::metadata(&self.audio).is_ok_and(|m| m.len() > 44);
            let sent = if said && !voice.disabled {
                server("POST", "voice", Some(format!("audio=@{};type=audio/wav", self.audio.display())))
            } else {
                server("DELETE", "listen", None)
            };
            let _ = std::fs::remove_file(&self.audio);
            return if sent { Ok(()) } else { Err("Couldn't reach Saambha: is it running?".into()) };
        }
        if voice.disabled { return Err("Voice is off in Settings.".into()); }
        if !server("POST", "listen", None) {
            return Err("Couldn't reach Saambha: is it running?".into());
        }
        mute(true);
        let pipewire = which("pw-record");
        let recorder = recorder(pipewire);
        let mut command = Command::new(recorder[0]);
        command.args(&recorder[1..]);
        if !voice.microphone.is_empty() {
            if pipewire { command.args(["--target", &voice.microphone]); }
            else { command.env("PULSE_SOURCE", &voice.microphone); }
        }
        let child = command.arg(&self.audio)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        match child {
            Ok(child) => std::fs::write(&self.pid_file, child.id().to_string()).map_err(|e| e.to_string()),
            Err(why) => { mute(false); Err(format!("Couldn't record: {why}")) }
        }
    }
}

/// The recorder for 16 kHz mono speech: PipeWire's when there is one, else SoX.
fn recorder(pipewire: bool) -> Vec<&'static str> {
    if pipewire { vec!["pw-record", "--rate", "16000", "--channels", "1"] } else { vec!["sox", "-d", "-r", "16000", "-c", "1"] }
}

fn which(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// Waits up to a second for process [pid] to finish writing and exit.
fn wait_gone(pid: &str) {
    for _ in 0..20 {
        if !Path::new("/proc").join(pid).exists() { return; }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_speech_with_pipewire_when_it_can() {
        assert_eq!(recorder(true), ["pw-record", "--rate", "16000", "--channels", "1"]);
        assert_eq!(recorder(false), ["sox", "-d", "-r", "16000", "-c", "1"]);
    }

    #[test]
    fn keeps_the_recording_in_the_runtime_directory() {
        let r = Recording::in_dir(Path::new("/run/user/1000"));
        assert_eq!((r.audio.to_str(), r.pid_file.to_str()), (Some("/run/user/1000/saambha-listen.wav"), Some("/run/user/1000/saambha-listen.pid")));
    }
}
