use std::path::{Path, PathBuf};
use std::process::Command;

pub fn worker(home: &Path, user: &Path, harness: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.current_dir(home).env_clear().env("HOME", home);
    let keys: &[&str] = match harness {
        "claude" => &["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"],
        "codex" => &["OPENAI_API_KEY", "CODEX_API_KEY"],
        "agy" => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        _ => &[],
    };
    let common = ["PATH", "LANG", "LC_ALL", "TZ", "USER", "XDG_RUNTIME_DIR", "PULSE_SERVER"];
    for key in common.iter().chain(keys) {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    for (name, dir) in [("DATA", ".local/share"), ("CONFIG", ".config"), ("STATE", ".local/state"), ("CACHE", ".cache")] {
        let path = home.join(dir);
        std::fs::create_dir_all(&path).unwrap();
        command.env(format!("XDG_{name}_HOME"), path);
    }
    let login = match harness {
        "claude" => ".claude/.credentials.json",
        "agy" => ".gemini/antigravity-cli/antigravity-oauth-token",
        "codex" => ".codex/auth.json",
        _ => return command,
    };
    let source = user.join(login);
    if source.is_file() {
        let target = home.join(login);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        // A refresh can invalidate the old token, so it must reach the user's login.
        std::os::unix::fs::symlink(source, target).unwrap();
    }
    command
}

pub fn changes(data: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![data.to_owned()];
    while let Some(dir) = folders.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.file_type().unwrap().is_dir() {
                folders.push(entry.path());
            } else {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    #[test]
    fn trials_link_only_the_requested_login_and_report_only_their_own_data() {
        let user = tempfile::tempdir().unwrap();
        let login = ".codex/auth.json";
        std::fs::create_dir(user.path().join(".codex")).unwrap();
        std::fs::write(user.path().join(login), "login").unwrap();
        std::fs::write(user.path().join(".codex/config.toml"), "private").unwrap();

        for harness in ["codex", "builtin"] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let worker = super::worker(home, user.path(), harness);
            let vars: std::collections::HashMap<_, _> = worker.get_envs().collect();
            for key in ["HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME"] {
                let path = std::path::Path::new(vars[std::ffi::OsStr::new(key)].unwrap());
                assert!(path.starts_with(home) && path.is_dir());
            }
            assert!(!home.join(".codex/config.toml").exists());
            assert_eq!(home.join(login).exists(), harness == "codex");
            if harness == "codex" {
                assert_eq!(std::fs::read_link(home.join(login)).unwrap(), user.path().join(login));
                std::fs::write(home.join(login), "refresh").unwrap();
                assert_eq!(std::fs::read_to_string(user.path().join(login)).unwrap(), "refresh");
            }
            let data = home.join(".local/share/saambha");
            assert!(super::changes(&data).is_empty());
            std::fs::create_dir(&data).unwrap();
            let notes = data.join("notes");
            std::fs::write(&notes, "note").unwrap();
            assert_eq!(super::changes(&data), [notes]);
        }
    }
}
