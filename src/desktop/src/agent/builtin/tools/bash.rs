//! The bash tool, as pi's runs commands: in a process group of their own, so one that has to be stopped
//! is stopped with everything it started; its output cleaned of what a terminal would interpret, and
//! cut to its end, with the whole saved for the model to read.

use std::io::{Read, Seek, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use super::{MAX_BYTES, MAX_LINES};
use crate::agent::sandbox::Sandbox;

/// Kills a process group when dropped (a command stopped part way: timed out, or its run given up on),
/// unless released (it finished, and what it left running, such as an app it opened, stays).
struct ProcessGroup(Option<u32>);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(id) = self.0 {
            // SAFETY: kill only sends a signal.
            unsafe { libc::kill(-(id as i32), libc::SIGKILL) };
        }
    }
}

/// Runs [command] in [cwd] (in [sandbox], if any), for [conversation], stopping it after [timeout] seconds if given: its
/// output and how it ended, for the model. Output too long to give whole is saved in [output_dir].
pub async fn run(command: &str, timeout: Option<f64>, cwd: &Path, conversation: &str, output_dir: &Path, sandbox: Option<&Sandbox>) -> Result<String, String> {
    // Into a file rather than a pipe: what the command starts and leaves running keeps the output
    // open, and the reply shouldn't wait for that.
    let mut output = tempfile::tempfile().map_err(|e| e.to_string())?;
    let stdout = output.try_clone().map_err(|e| e.to_string())?;
    let stderr = output.try_clone().map_err(|e| e.to_string())?;
    let env = [(crate::agent::CONVERSATION_VAR, conversation)];
    let mut cmd = vec!["bash".to_string(), "-c".into(), command.into()];
    if let Some(sandbox) = sandbox {
        cmd = sandbox.wrap(&cmd, cwd, &env);
    }
    let mut child = Command::new(&cmd[0]).args(&cmd[1..]).current_dir(cwd).envs(env)
        .stdin(Stdio::null()).stdout(stdout).stderr(stderr).process_group(0)
        .spawn().map_err(|e| format!("can't run bash: {e}"))?;
    let mut group = ProcessGroup(child.id());
    let timeout = timeout.filter(|seconds| *seconds > 0.0);
    let finished = match timeout {
        Some(seconds) => tokio::time::timeout(Duration::from_secs_f64(seconds), child.wait()).await.ok(),
        None => Some(child.wait().await),
    };
    let status = match finished {
        Some(status) => {
            group.0 = None;
            Some(status.map_err(|e| e.to_string())?)
        }
        None => {
            drop(group);
            let _ = child.wait().await;
            None
        }
    };

    let mut bytes = Vec::new();
    output.rewind().and_then(|_| output.read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    let all = clean(&String::from_utf8_lossy(&bytes));
    let (mut out, shown) = tail(&all);
    if let Some((first, last, total)) = shown {
        let saved = save(&all, output_dir).map(|path| format!(" Full output: {}", path.display())).unwrap_or_else(|e| {
            log::warn!("Can't save a command's output: {e}");
            String::new()
        });
        out.push_str(&format!("\n\n[Showing lines {first}-{last} of {total}.{saved}]"));
    }
    let ended = match status {
        None => Some(format!("Command timed out after {} seconds", timeout.unwrap_or_default())),
        // killed by a signal: the shell's convention, so it isn't taken for success
        Some(status) if !status.success() => Some(format!("Command exited with code {}", status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))),
        Some(_) => None,
    };
    Ok(match ended {
        Some(ended) if out.is_empty() => ended,
        Some(ended) => format!("{out}\n\n{ended}"),
        None if out.is_empty() => "(no output)".into(),
        None => out,
    })
}

/// [text] without what a terminal would interpret: colours and cursor moves (ANSI escapes), carriage
/// returns and other control characters.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // parameters, then a final character from @ to ~
                Some('[') => for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                },
                // a title or link, ended by BEL or ESC \
                Some(']') => while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        chars.next();
                        break;
                    }
                },
                _ => {}
            },
            '\t' | '\n' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// The end of [text]: its last MAX_LINES lines within MAX_BYTES (of a longer last line, its end), and if
/// that isn't all of it, the first and last line shown and how many there are.
fn tail(text: &str) -> (String, Option<(usize, usize, usize)>) {
    let lines: Vec<&str> = text.lines().collect();
    let (mut kept, mut bytes) = (Vec::new(), 0);
    for line in lines.iter().rev().take(MAX_LINES) {
        bytes += line.len() + 1;
        if bytes > MAX_BYTES {
            if kept.is_empty() {
                let from = (line.len() - MAX_BYTES..line.len()).find(|&at| line.is_char_boundary(at)).unwrap_or(line.len());
                kept.push(&line[from..]);
            }
            break;
        }
        kept.push(*line);
    }
    kept.reverse();
    let whole = kept.len() == lines.len() && bytes <= MAX_BYTES;
    let shown = (!whole).then(|| (lines.len() - kept.len() + 1, lines.len(), lines.len()));
    (kept.join("\n"), shown)
}

/// Saves [text] in [dir]: where.
fn save(text: &str, dir: &Path) -> std::io::Result<PathBuf> {
    let mut file = tempfile::Builder::new().prefix("saambha-bash-").suffix(".log").tempfile_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.keep().map(|(_, path)| path).map_err(|e| e.error)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    async fn bash(command: &str, timeout: Option<f64>) -> (String, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let out = run(command, timeout, dir.path(), "c", dir.path(), None).await.unwrap();
        (out, dir)
    }

    #[tokio::test]
    async fn its_output_and_how_it_ended() {
        assert_eq!(bash("echo hi; echo oops >&2; exit 3", None).await.0, "hi\noops\n\nCommand exited with code 3");
        assert_eq!(bash("true", None).await.0, "(no output)");
        assert_eq!(bash("kill -9 $$", None).await.0, "Command exited with code 137");
    }

    #[tokio::test]
    async fn it_knows_its_conversation() {
        assert_eq!(bash("echo $SAAMBHA_CONVERSATION", None).await.0, "c");
    }

    #[tokio::test]
    async fn it_doesnt_wait_for_what_it_leaves_running() {
        let start = Instant::now();

        let (out, _dir) = bash("sleep 30 & echo started", None).await;

        assert_eq!(out, "started");
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn at_its_timeout_it_stops_with_all_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived");
        let start = Instant::now();

        let command = format!("(sleep 1; touch {}) & echo waiting; sleep 30", marker.display());
        let out = run(&command, Some(0.3), dir.path(), "c", dir.path(), None).await.unwrap();

        assert_eq!(out, "waiting\n\nCommand timed out after 0.3 seconds");
        assert!(start.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!marker.exists());
    }

    #[tokio::test]
    async fn given_up_on_it_stops_with_all_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived");

        let command = format!("(sleep 1; touch {}) & sleep 30", marker.display());
        let gave_up = tokio::time::timeout(Duration::from_millis(300), run(&command, None, dir.path(), "c", dir.path(), None)).await;

        assert!(gave_up.is_err());
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!marker.exists());
    }

    #[test]
    fn what_a_terminal_would_interpret_is_cleaned_out() {
        let raw = "\x1b[1;31mred\x1b[0m\r\nok\x07\x1b]0;title\x07 done\x1b]8;;http://x\x1b\\link\ttab\x1bc";

        assert_eq!(clean(raw), "red\nok donelink\ttab");
    }

    #[tokio::test]
    async fn long_output_keeps_its_end_and_saves_the_whole() {
        let (out, dir) = bash(&format!("seq {}", MAX_LINES + 5), None).await;

        assert!(out.starts_with("6\n7\n"), "{out}");
        let note = format!("[Showing lines 6-{0} of {0}. Full output: ", MAX_LINES + 5);
        let saved = out.split(&note).nth(1).unwrap().trim_end_matches(']');
        assert!(saved.starts_with(dir.path().to_str().unwrap()));
        assert_eq!(std::fs::read_to_string(saved).unwrap().lines().count(), MAX_LINES + 5);
    }

    #[test]
    fn output_is_cut_to_its_size_too() {
        let line = "x".repeat(100);
        let total = MAX_BYTES / 100 + 50;
        let text = vec![line.as_str(); total].join("\n");

        let (kept, shown) = tail(&text);

        assert!(kept.len() <= MAX_BYTES);
        assert_eq!(shown, Some((total - kept.lines().count() + 1, total, total)));
    }

    #[test]
    fn of_one_huge_line_its_end() {
        let text = format!("{}end", "x".repeat(MAX_BYTES));

        let (kept, shown) = tail(&text);

        assert!(kept.len() == MAX_BYTES && kept.ends_with("end"));
        assert_eq!(shown, Some((1, 1, 1)));
    }
}
