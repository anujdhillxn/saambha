//! The shell that scheduled tasks' commands run in.

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::BoxFuture;
use super::output::{OutputTail, drain_output};

/// How long the end of a command's output is waited for, as what it left running can hold that open.
const LAST_OUTPUT: Duration = Duration::from_millis(500);

pub trait Shell: Send + Sync {
    /// Runs [command] in [cwd], or Saambha's own folder, till it ends: how it failed, if it did.
    fn run<'a>(&'a self, command: &'a str, cwd: Option<&'a str>) -> BoxFuture<'a, Result<(), String>>;
}

/// A POSIX shell, its commands given Saambha's own environment.
pub struct Sh {
    pub binary: String,
}

impl Shell for Sh {
    fn run<'a>(&'a self, command: &'a str, cwd: Option<&'a str>) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let mut shell = tokio::process::Command::new(&self.binary);
            shell.args(["-c", command]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(true);
            if let Some(dir) = cwd {
                shell.current_dir(dir);
            }
            let mut child = shell.spawn().map_err(|e| format!("it couldn't start: {e}"))?;
            let tail = Arc::new(Mutex::new(OutputTail::default()));
            let (stdout, stderr, into) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"), tail.clone());
            // Read for as long as it's open, as what the command left running would die of writing to a closed one.
            let output = tokio::spawn(async move { tokio::join!(drain_output(stdout, &into), drain_output(stderr, &into)) });
            let status = child.wait().await.map_err(|e| e.to_string())?;
            if status.success() {
                return Ok(());
            }
            let _ = tokio::time::timeout(LAST_OUTPUT, output).await;
            let output = std::mem::take(&mut *tail.lock().unwrap()).finish();
            Err(format!("{status}\n{output}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // TASK-7
    #[tokio::test]
    async fn a_command_runs_where_its_told_and_one_that_fails_says_how_with_its_output() {
        let dir = tempfile::tempdir().unwrap();
        let (shell, cwd) = (Sh { binary: crate::agent::tests::fake("shell") }, dir.path().to_str());

        assert_eq!(shell.run("check --new 'jobs'", cwd).await, Ok(()));
        assert_eq!(std::fs::read_to_string(dir.path().join("shell_calls")).unwrap(), "-c\ncheck --new 'jobs'\n");

        std::fs::write(dir.path().join("shell_mode"), "fail").unwrap();
        assert_eq!(shell.run("check", cwd).await, Err("exit status: 3\nno jobs".into()));
        assert!(shell.run("check", Some("/no/such/folder")).await.unwrap_err().starts_with("it couldn't start"));
    }

    // TASK-7
    #[tokio::test]
    async fn what_a_command_leaves_running_isnt_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("shell_mode"), "leave").unwrap();
        let shell = Sh { binary: crate::agent::tests::fake("shell") };

        let ran = tokio::time::timeout(Duration::from_secs(4), shell.run("serve &", dir.path().to_str())).await;

        assert_eq!(ran, Ok(Ok(())));
    }
}
