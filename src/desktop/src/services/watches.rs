//! Background commands watched for a conversation, which they wake when they end.

use std::sync::{Arc, Mutex};

use crate::watches::Watch;
use super::output::{drain_output, kill_group, OutputTail};
use super::{How, Services, Source};

impl Services {
    /// Starts [command] in the background in [cwd] for [conversation]: returns its watch id once
    /// started. When it finishes on its own, its exit status and output wake [conversation].
    pub fn watch(self: &Arc<Self>, conversation: &str, command: &str, cwd: Option<std::path::PathBuf>) -> Result<u64, String> {
        let (conversation, command) = (conversation.trim(), command.trim());
        if conversation.is_empty() {
            return Err("Missing conversation".into());
        }
        if command.is_empty() {
            return Err("Empty command".into());
        }
        let watch = self.watches.start(conversation, command);
        let id = watch.id;
        tokio::spawn(self.clone().run_watch(watch, conversation.to_string(), command.to_string(), cwd));
        Ok(id)
    }

    /// Stops only the watched command [id], killing its process group without waking its conversation: whether
    /// there's one.
    pub fn stop_watch(&self, id: u64) -> bool {
        self.watches.stop(id)
    }

    async fn run_watch(self: Arc<Self>, watch: Watch, conversation: String, command: String, cwd: Option<std::path::PathBuf>) {
        log::info!("WATCH {} in {conversation}: {command:?}", watch.id);
        let mut proc = tokio::process::Command::new("bash");
        proc.args(["-c", &command])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        if let Some(dir) = cwd {
            proc.current_dir(dir);
        }
        let mut child = match proc.spawn() {
            Ok(child) => child,
            Err(why) => {
                drop(watch);
                let message = format!("[Background command couldn't start: `{command}`]\n\n{why}");
                self.run_in(&conversation, &message, &How::desktop(Source::Saambha)).await;
                return;
            }
        };
        let tail = Mutex::new(OutputTail::default());
        let (stdout, stderr) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
        let finished = async {
            tokio::join!(drain_output(stdout, &tail), drain_output(stderr, &tail));
            // Reaped only once the output ends: until then the shell's PID, which is its group's ID,
            // can't be reused, so Stop can still kill the children it left behind.
            child.wait().await
        };
        let status = tokio::select! {
            biased; // one stopped as it ends wakes nothing
            () = watch.stop.notified() => {
                log::info!("WATCH {} stopped by the user", watch.id);
                if let Some(pid) = child.id() {
                    kill_group(pid);
                }
                let _ = child.wait().await;
                return;
            }
            status = finished => status,
        };
        let output = tail.into_inner().unwrap().finish();
        drop(watch);
        let ended = match status {
            Ok(s) => s.code().map(|c| format!("exited {c}")).unwrap_or_else(|| format!("ended ({s})")),
            Err(why) => format!("failed ({why})"),
        };
        let message = format!("[Background command {ended}: `{command}`]\n\n{output}");
        self.run_in(&conversation, &message, &How::desktop(Source::Saambha)).await;
    }
}

#[cfg(test)]
mod tests {
    use crate::services::fakes::{picks, soon, world};
    use super::super::output::WATCH_OUTPUT_BYTES;

    // CHAT-16
    #[tokio::test]
    async fn a_conversation_woken_in_the_background_runs_with_its_own_picks_and_leaves_the_shown_ones_be() {
        let w = world();
        w.services.harnesses.ran_with("c1", &picks("claude", "haiku", "low"));
        w.services.resume("c2");

        w.services.watch("c1", "true", None).unwrap();
        soon(|| !w.claude.asked.lock().unwrap().is_empty()).await;

        assert!(w.assistant.asked.lock().unwrap().is_empty());
        assert_eq!(w.shown_picks(), picks("builtin", "gemma4:e4b", "off"));
        assert_eq!(w.services.harnesses.picks_for("c1"), picks("claude", "haiku", "low"));
    }

    // CHAT-16
    #[tokio::test]
    async fn switching_the_shown_conversation_leaves_another_running_with_its_own_picks() {
        let w = world();
        w.services.resume("c2");
        w.switch_harness("claude");

        w.services.watch("c1", "true", None).unwrap();
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;

        assert!(w.claude.asked.lock().unwrap().is_empty());
        assert_eq!(w.shown_picks(), picks("claude", "haiku", "low"));
        assert_eq!(w.services.harnesses.picks_for("c1"), picks("builtin", "gemma4:e4b", "off"));
    }

    #[tokio::test]
    async fn watched_command_runs_in_cwd_and_wakes_conversation_with_exit_and_output() {
        let w = world();
        let sub = w.dir.path().join("work");
        std::fs::create_dir(&sub).unwrap();

        let id = w.services.watch("c1", "pwd && echo err >&2 && exit 3", Some(sub.clone())).unwrap();
        assert!(id > 0);
        while w.assistant.asked.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let asked = w.assistant.asked.lock().unwrap().clone();
        assert_eq!(*w.assistant.ran_in.lock().unwrap(), ["c1"]);
        assert!(asked[0].contains("[Background command exited 3: `pwd && echo err >&2 && exit 3`]"), "{asked:?}");
        assert!(asked[0].contains(&sub.display().to_string()), "{asked:?}");
        assert!(asked[0].contains("err"), "{asked:?}");
        assert!(w.services.status.activity().watching.is_empty());
        assert!(w.services.history.entries()[0].automatic);
    }

    #[tokio::test]
    async fn watched_command_trims_large_output_to_the_tail() {
        let w = world();
        let cmd = format!("python3 -c 'print(\"A\" * {} + \"TAIL_MARKER\")'", WATCH_OUTPUT_BYTES + 2000);
        w.services.watch("c1", &cmd, None).unwrap();
        while w.assistant.asked.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let asked = w.assistant.asked.lock().unwrap().clone();
        assert!(asked[0].contains("trimmed to last"), "{asked:?}");
        assert!(asked[0].contains("TAIL_MARKER"), "{asked:?}");
        assert!(asked[0].len() < WATCH_OUTPUT_BYTES + 512, "len={}", asked[0].len());
    }

    #[tokio::test]
    async fn main_stop_leaves_watch_running_and_stop_watch_kills_it_without_waking() {
        let w = world();
        let pid_file = w.dir.path().join("child.pid");
        let cmd = format!("sleep 60 & echo $! > {}; wait", pid_file.display());
        let id = w.services.watch("c1", &cmd, None).unwrap();
        while !pid_file.exists() || std::fs::read_to_string(&pid_file).unwrap_or_default().trim().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let child_pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();

        // Main stop and /stop leave the watch running.
        w.services.stop_in("c1");
        w.services.stop_commands();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(w.services.status.activity().watching.len(), 1);
        assert_eq!(unsafe { libc::kill(child_pid, 0) }, 0);

        // Stopping the watch kills both the shell and its child without waking the conversation.
        assert!(w.services.stop_watch(id));
        while !w.services.status.activity().watching.is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_ne!(unsafe { libc::kill(child_pid, 0) }, 0);
        assert!(w.assistant.asked.lock().unwrap().is_empty());
    }

    // WATCH-4
    #[tokio::test]
    async fn stop_watch_kills_a_child_holding_the_output_after_the_shell_exited_without_waking() {
        let w = world();
        let pids_file = w.dir.path().join("pids");
        let id = w.services.watch("c1", &format!("sleep 60 & echo $$ $! > {}", pids_file.display()), None).unwrap();
        let pids = || std::fs::read_to_string(&pids_file).unwrap_or_default();
        soon(|| pids().ends_with('\n')).await;
        let pids: Vec<i32> = pids().split_whitespace().map(|pid| pid.parse().unwrap()).collect();
        let running = |pid: i32| std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| !stat.rsplit(')').next().unwrap().starts_with(" Z"));
        soon(|| !running(pids[0])).await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(running(pids[1]));
        assert_eq!(w.services.status.activity().watching.len(), 1);

        assert!(w.services.stop_watch(id));
        soon(|| w.services.status.activity().watching.is_empty()).await;
        soon(|| !running(pids[1])).await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(w.assistant.asked.lock().unwrap().is_empty());
    }
}
