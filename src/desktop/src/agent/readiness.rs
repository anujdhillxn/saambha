//! Whether each harness can run a command: installed, and signed in.

use std::path::Path;
use std::time::Duration;

use tokio::process::Command;

use crate::settings::Settings;

/// The program the harness [name] runs, if it runs one.
pub fn binary<'a>(s: &'a Settings, name: &str) -> Option<&'a str> {
    match name {
        "codex" => Some(&s.codex_bin),
        "claude" => Some(&s.claude_bin),
        "agy" => Some(&s.agy_bin),
        _ => None,
    }
}

async fn login(s: &Settings, name: &str, interactive: bool) -> Option<i32> {
    let mut cmd = Command::new(binary(s, name)?);
    // agy's login can depend on the folder.
    if name == "agy" && s.agy_workspace.is_dir() { cmd.current_dir(&s.agy_workspace); }
    let args: &[&str] = match (name, interactive) {
        ("claude", true) => &["auth", "login"],
        ("claude", false) => &["auth", "status"],
        (_, true) => &["login"],
        ("agy", false) => &["login", "--status"],
        (_, false) => &["login", "status"],
    };
    if interactive { cmd.env("BROWSER", "google-chrome"); }
    let job = cmd.args(args).kill_on_drop(true).output();
    tokio::time::timeout(Duration::from_secs(s.agent_timeout), job).await.ok()?.ok()?.status.code()
}

/// Whether the harness [name] is signed in, if it can tell.
pub async fn signed_in(s: &Settings, name: &str) -> Option<bool> {
    match login(s, name, false).await { Some(0) => Some(true), Some(1) => Some(false), _ => None }
}

/// Signs in to the harness [name], in the browser.
pub async fn sign_in(s: &Settings, name: &str) -> Result<(), String> {
    if binary(s, name).is_none() { return Err("Local models do not require sign-in.".into()); }
    match login(s, name, true).await {
        Some(0) => Ok(()),
        _ => Err("Sign-in didn’t finish. Retry or test an existing login.".into()),
    }
}

pub fn installed(s: &Settings, name: &str) -> bool {
    binary(s, name).is_none_or(|bin| Path::new(bin).is_file())
}

/// What the harness [name] lacks to run a command, if it isn't installed or signed in.
pub async fn unready(s: &Settings, name: &str) -> Option<String> {
    if !installed(s, name) {
        return Some(format!("{name} isn’t installed."));
    }
    (signed_in(s, name).await == Some(false)).then(|| format!("{name} isn’t signed in."))
}

#[cfg(test)]
mod tests {
    use super::*;

    // SETUP-9
    #[tokio::test]
    async fn a_harness_missing_or_signed_out_is_told_apart_from_one_ready() {
        let dir = tempfile::tempdir().unwrap();
        let agy = crate::agent::tests::fake("agy");
        let s = Settings::new(dir.path(), dir.path(), |key| match key {
            "SAAMBHA_CLAUDE_BIN" => Some("/no/such/claude".into()),
            "SAAMBHA_CODEX_BIN" => Some(crate::agent::tests::fake("setup-cli")),
            "SAAMBHA_AGY_BIN" => Some(agy.clone()),
            _ => None,
        }).unwrap();
        std::fs::create_dir_all(&s.agy_workspace).unwrap();
        std::fs::write(s.agy_workspace.join("agy_mode"), "no-auth").unwrap();

        assert_eq!(unready(&s, "claude").await.as_deref(), Some("claude isn’t installed."));
        assert_eq!(unready(&s, "agy").await.as_deref(), Some("agy isn’t signed in."));
        assert_eq!(unready(&s, "codex").await, None);
        assert_eq!(unready(&s, "builtin").await, None);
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
