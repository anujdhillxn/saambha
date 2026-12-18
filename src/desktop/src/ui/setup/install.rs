//! Installs a hosted harness for this account only: each provider's own installer, into the home folder.
//! Speech needs a compiler, so the user runs its command in a terminal.

use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::settings::Settings;

/// The shell command that installs [name], shown before it runs: its install setting if set, else the built-in one.
pub(in crate::ui) fn command(s: &Settings, name: &str) -> Option<String> {
    let codex = format!("codex-{}-unknown-linux-musl", std::env::consts::ARCH);
    let (set, built_in) = match name {
        "claude" => (&s.claude_install, "curl -fsSL https://claude.ai/install.sh | bash".to_string()),
        "agy" => (&s.agy_install, "curl -fsSL https://antigravity.google/cli/install.sh | bash".to_string()),
        "codex" => (&s.codex_install, format!("mkdir -p ~/.local/bin && curl -fsSL https://github.com/openai/codex/releases/latest/download/{codex}.tar.gz \
            | tar -xz -C ~/.local/bin && mv ~/.local/bin/{codex} ~/.local/bin/codex")),
        _ => return None,
    };
    Some(if set.is_empty() { built_in } else { set.clone() })
}

/// The command the user runs in a terminal to install speech: whisper.cpp (built from source) and its model,
/// piper and its voice.
pub(in crate::ui) const SPEECH_COMMAND: &str = "sudo apt install -y cmake g++ && \
    curl -fsSL https://raw.githubusercontent.com/anujdhillxn/saambha/master/scripts/speech.sh | bash";

/// Whether speech in and out can run: whisper and its model, piper and its voice.
pub(in crate::ui) fn speech_installed(s: &Settings) -> bool {
    [&s.whisper_bin, &s.whisper_model, &s.piper_bin, &s.piper_voice].iter().all(|p| p.is_file())
}

/// Runs [command] in bash, failing if any part of a pipe does, sending each line it prints to [lines]; on failure, says its last error line.
pub(in crate::ui) async fn run(command: &str, lines: mpsc::UnboundedSender<String>) -> Result<(), String> {
    let mut child = Command::new("bash").args(["-o", "pipefail", "-c", command])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true)
        .spawn().map_err(|e| e.to_string())?;
    let (out, err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let (_, last_error, status) = tokio::join!(relay(out, lines.clone()), relay(err, lines), child.wait());
    match status {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(last_error.unwrap_or_else(|| format!("It ended with {status}."))),
        Err(e) => Err(e.to_string()),
    }
}

/// Sends on each non-empty line from [from], a progress bar's latest redraw for one drawn with `\r`,
/// and returns the last.
async fn relay(from: impl AsyncRead + Unpin, to: mpsc::UnboundedSender<String>) -> Option<String> {
    let mut lines = BufReader::new(from).lines();
    let mut last = None;
    while let Ok(Some(line)) = lines.next_line().await {
        let Some(line) = line.rsplit('\r').map(str::trim).find(|l| !l.is_empty()) else { continue };
        let _ = to.send(line.to_string());
        last = Some(line.to_string());
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn lines_of(command: &str) -> (Result<(), String>, Vec<String>) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let result = run(command, tx).await;
        let mut lines = Vec::new();
        while let Ok(line) = rx.try_recv() { lines.push(line); }
        (result, lines)
    }

    #[tokio::test]
    async fn a_run_passes_on_each_line_and_succeeds_with_its_command() {
        let (result, lines) = lines_of("echo one; printf '10%%\\r50%%\\r\\n'; echo two >&2").await;
        assert_eq!(result, Ok(()));
        assert_eq!(lines.len(), 3);
        assert!(lines.contains(&"50%".to_string()) && lines.contains(&"two".to_string()));
    }

    #[tokio::test]
    async fn a_failed_run_says_its_last_error_line() {
        let (result, _) = lines_of("echo fine; echo first >&2; echo 'no network' >&2; exit 3").await;
        assert_eq!(result, Err("no network".into()));
        assert!(lines_of("false | cat").await.0.is_err(), "a failing download into a pipe fails the run");
    }

    fn settings(var: impl Fn(&str) -> Option<String>) -> Settings {
        let dir = tempfile::tempdir().unwrap();
        Settings::new(dir.path(), dir.path(), var).unwrap()
    }

    // HARN-1
    #[test]
    fn an_install_setting_replaces_the_built_in_command() {
        let s = settings(|key| (key == "SAAMBHA_AGY_INSTALL").then(|| "echo mine".to_string()));
        assert_eq!(command(&s, "agy").as_deref(), Some("echo mine"));
        assert!(command(&s, "claude").unwrap().contains("claude.ai/install.sh"));
        assert_eq!(command(&s, "builtin"), None);
    }

    // SETUP-6
    #[test]
    fn speech_is_found_where_its_script_installs_it() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::new(dir.path(), dir.path(), |_| None).unwrap();
        assert!(!speech_installed(&s));
        let script = include_str!("../../../../../scripts/speech.sh");
        for file in [&s.whisper_bin, &s.whisper_model, &s.piper_bin, &s.piper_voice] {
            let name = file.file_name().unwrap().to_str().unwrap();
            assert!(script.contains(name), "{name} is what speech.sh installs");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        assert!(speech_installed(&s));
        assert!(SPEECH_COMMAND.contains("scripts/speech.sh | bash"));
    }
}
