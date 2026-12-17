//! Single-turn checks never submit a command to the desktop or add to chat history.

use std::path::Path;
use std::time::Duration;

use serde_json::json;
use tokio::process::Command;

use crate::agent::builtin::chat::{Chat, OpenAiChat};
use crate::agent::preferences::Picks;
use crate::settings::Settings;

pub(super) const PROMPT: &str = "Reply with just the word Ready.";

fn binary<'a>(s: &'a Settings, name: &str) -> Option<&'a str> {
    match name {
        "codex" => Some(&s.codex_bin),
        "claude" => Some(&s.claude_bin),
        "agy" => Some(&s.agy_bin),
        _ => None,
    }
}

/// Runs [cmd] where [name] runs, once it has, as agy's login can depend on the folder.
fn in_its_folder<'a>(cmd: &'a mut Command, s: &Settings, name: &str) -> &'a mut Command {
    if name == "agy" && s.agy_workspace.is_dir() { cmd.current_dir(&s.agy_workspace) } else { cmd }
}

pub(in crate::ui) async fn signed_in(s: &Settings, name: &str) -> Option<bool> {
    let args: &[&str] = match name {
        "claude" => &["auth", "status"],
        "codex" => &["login", "status"],
        "agy" => &["login", "--status"],
        _ => return None,
    };
    let mut cmd = Command::new(binary(s, name)?);
    let job = in_its_folder(&mut cmd, s, name).args(args).kill_on_drop(true).output();
    let status = tokio::time::timeout(Duration::from_secs(s.agent_timeout), job).await.ok()?.ok()?.status;
    match status.code() { Some(0) => Some(true), Some(1) => Some(false), _ => None }
}

pub(in crate::ui) async fn sign_in(s: &Settings, name: &str) -> Result<(), String> {
    let args: &[&str] = match name {
        "claude" => &["auth", "login"],
        "codex" | "agy" => &["login"],
        _ => return Err("Local models do not require sign-in.".into()),
    };
    let mut cmd = Command::new(binary(s, name).expect("hosted harness"));
    let result = in_its_folder(&mut cmd, s, name).args(args).env("BROWSER", "google-chrome").kill_on_drop(true).output();
    match tokio::time::timeout(Duration::from_secs(s.agent_timeout), result).await {
        Ok(Ok(out)) if out.status.success() => Ok(()),
        _ => Err("Sign-in didn’t finish. Retry or test an existing login.".into()),
    }
}

pub(super) async fn check(s: &Settings, p: &Picks) -> Result<(), String> {
    let result = tokio::time::timeout(Duration::from_secs(s.agent_timeout), reply(s, p)).await
        .map_err(|_| "Timed out. Check your connection and retry.")??;
    if result.trim().trim_end_matches('.').eq_ignore_ascii_case("ready") {
        Ok(())
    } else {
        Err("Unexpected reply. Check the model and retry.".into())
    }
}

async fn reply(s: &Settings, p: &Picks) -> Result<String, String> {
    if p.harness == "builtin" {
        let chat = OpenAiChat::new(&s.ollama_url);
        let message = json!({"role":"user", "content":PROMPT});
        let result = chat.complete(&p.model, &p.effort, &[message], &[]).await
            .map_err(|_| "Check that Ollama is running and the model is installed.")?;
        return Ok(result.message["content"].as_str().unwrap_or_default().to_owned());
    }
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(binary(s, &p.harness).ok_or("Unknown harness")?);
    match p.harness.as_str() {
        "claude" => {
            cmd.args(["--no-session-persistence", "--strict-mcp-config", "--tools", "", "--model", &p.model,
                      "--effort", &p.effort, "-p", PROMPT]);
        }
        "codex" => {
            let home = dir.path().join("codex");
            std::fs::create_dir(&home).map_err(|e| e.to_string())?;
            let auth = gtk::glib::home_dir().join(".codex/auth.json");
            if auth.is_file() {
                std::os::unix::fs::symlink(auth, home.join("auth.json")).map_err(|e| e.to_string())?;
            }
            cmd.env("CODEX_HOME", home).args(["exec", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config",
                "--sandbox", "read-only", "-c", "features.shell_tool=false", "-c", "features.unified_exec=false", "-c", &format!("model_reasoning_effort={:?}", p.effort),
                "--model", &p.model, PROMPT]);
        }
        _ => {
            cmd.args(["--sandbox", "--mode", "plan", "--disable-slash-commands", "--model", &p.model, "--effort", &p.effort, "-p", PROMPT]);
        }
    }
    let output = cmd.current_dir(dir.path()).kill_on_drop(true).output().await.map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("Check your sign-in, quota and model access, then retry.".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(in crate::ui) fn installed(s: &Settings, name: &str) -> bool {
    binary(s, name).is_none_or(|bin| Path::new(bin).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hosted_checks_use_provider_login_and_a_fresh_restricted_turn() {
        let dir = tempfile::tempdir().unwrap();
        let bin = crate::agent::tests::fake("setup-cli");
        let s = Settings::new(dir.path(), dir.path(), |key| match key {
            "SAAMBHA_CODEX_BIN" | "SAAMBHA_CLAUDE_BIN" | "SAAMBHA_AGY_BIN" => Some(bin.clone()),
            _ => None,
        }).unwrap();
        for harness in ["codex", "claude", "agy"] {
            assert_eq!(signed_in(&s, harness).await, Some(true));
            sign_in(&s, harness).await.unwrap();
            let p = Picks { harness: harness.into(), model: "example".into(), effort: "low".into() };
            check(&s, &p).await.unwrap();
        }
        assert!(sign_in(&s, "builtin").await.is_err());
    }

    #[tokio::test]
    async fn agys_login_is_checked_where_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        let bin = crate::agent::tests::fake("agy");
        let s = Settings::new(dir.path(), dir.path(), |key| (key == "SAAMBHA_AGY_BIN").then(|| bin.clone())).unwrap();
        std::fs::create_dir_all(&s.agy_workspace).unwrap();
        std::fs::write(s.agy_workspace.join("agy_mode"), "no-auth").unwrap();
        assert_eq!(signed_in(&s, "agy").await, Some(false));
    }
}
