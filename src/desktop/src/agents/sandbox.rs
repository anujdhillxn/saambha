//! The sandbox an agent works in, from its definition: its workspace (the paths it only reads mounted
//! read-only on top), its own state (Claude Code's or Codex's files, Cargo's), the toolchains it runs, the logins
//! it's given, and nothing else of the home folder.

use std::path::{Path, PathBuf};

use crate::agent::sandbox::{Access, Sandbox};
use crate::agents::definition::Definition;

/// Where things are, outside the sandbox.
pub struct Places {
    pub home: PathBuf,
    pub runtime_dir: PathBuf,
}

/// [definition]'s sandbox for a task in [workspace], its state in [state].
pub fn sandbox(definition: &Definition, workspace: &Path, state: &Path, places: &Places) -> Result<Sandbox, String> {
    let home = &places.home;
    let mut paths = vec![(workspace.to_path_buf(), Access::Write)];
    paths.extend(definition.reads.iter().map(|path| (workspace.join(path), Access::Read)));
    paths.push((state.to_path_buf(), Access::Write));
    // The other agents' work it may read: their state, with their transcripts and workspaces.
    let agents_dir = state.parent().ok_or("an agent's state is in the agents' folder")?;
    paths.extend(definition.watches.iter().map(|other| (agents_dir.join(other), Access::Read)));
    // The programs it runs (Claude Code, the Rust toolchain) and the libraries they build with
    // (gtk4-layer-shell, see src/desktop/build.rs).
    for program in [".local/bin", ".local/share/claude", ".local/lib", ".cargo/bin", ".rustup"] {
        paths.push((home.join(program), Access::Read));
    }
    for login in &definition.credentials {
        paths.push((credentials(login, home)?, Access::Write)); // refreshed as it's used
    }
    let path = format!("{}:{}:/usr/local/bin:/usr/bin:/bin", home.join(".cargo/bin").display(), home.join(".local/bin").display());
    let env = [
        ("HOME", home.to_string_lossy().into_owned()),
        ("PATH", path),
        ("LANG", "C.UTF-8".into()),
        ("TERM", "dumb".into()),
        ("CLAUDE_CONFIG_DIR", claude_config(state).to_string_lossy().into_owned()),
        ("CODEX_HOME", codex_home(state).to_string_lossy().into_owned()),
        ("CARGO_HOME", state.join("cargo").to_string_lossy().into_owned()),
        ("RUSTUP_HOME", home.join(".rustup").to_string_lossy().into_owned()),
    ];
    Ok(Sandbox {
        paths,
        env: env.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
        network: definition.network,
        limits: definition.limits.clone(),
        home: home.clone(),
        runtime_dir: places.runtime_dir.clone(),
    })
}

/// Claude Code's files, in an agent's [state].
pub fn claude_config(state: &Path) -> PathBuf {
    state.join("claude")
}

/// Codex's home (its CODEX_HOME), in an agent's [state].
pub fn codex_home(state: &Path) -> PathBuf {
    state.join("codex")
}

/// The file that holds the login [name].
pub fn credentials(name: &str, home: &Path) -> Result<PathBuf, String> {
    match name {
        "claude" => Ok(home.join(".claude/.credentials.json")),
        "codex" => Ok(home.join(".codex/auth.json")),
        other => Err(format!("there's no login {other:?} to give: only \"claude\" or \"codex\"")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::definition;

    fn places() -> Places {
        Places { home: "/home/me".into(), runtime_dir: "/run/user/1000".into() }
    }

    #[test]
    fn its_workspace_with_what_it_only_reads_read_only_its_state_and_its_programs() {
        let code = definition::parse(definition::tests::CODE).unwrap();

        let sandbox = sandbox(&code, Path::new("/agents/code/tasks/c1"), Path::new("/agents/code"), &places()).unwrap();

        assert_eq!(sandbox.paths[..4], [
            ("/agents/code/tasks/c1".into(), Access::Write),
            ("/agents/code/tasks/c1/specs".into(), Access::Read),
            ("/agents/code".into(), Access::Write),
            ("/home/me/.local/bin".into(), Access::Read),
        ]);
        assert!(sandbox.paths.contains(&("/home/me/.claude/.credentials.json".into(), Access::Write)));
        assert!(!sandbox.paths.iter().any(|(p, _)| p == Path::new("/home/me") || p == Path::new("/home/me/.claude")));
        assert!(sandbox.env.contains(&("CLAUDE_CONFIG_DIR".into(), "/agents/code/claude".into())));
        assert_eq!((sandbox.network, &sandbox.limits, &sandbox.home), (true, &code.limits, &PathBuf::from("/home/me")));
    }

    #[test]
    fn it_reads_the_work_of_the_agents_it_watches() {
        let auditor = definition::parse("---\nname: saambha-audit\ndescription: d\nharness: claude\nreads: desktop\nwatches: saambha-code\n---\n").unwrap();

        let sandbox = sandbox(&auditor, Path::new("/agents/saambha-audit/tasks/c1"), Path::new("/agents/saambha-audit"), &places()).unwrap();

        assert!(sandbox.paths.contains(&("/agents/saambha-code".into(), Access::Read)));
    }

    #[test]
    fn without_logins_it_gets_none() {
        let code = definition::parse(&definition::tests::CODE.replace("credentials: claude\n", "")).unwrap();

        let sandbox = sandbox(&code, Path::new("/w"), Path::new("/s"), &places()).unwrap();

        assert!(!sandbox.paths.iter().any(|(p, _)| p.ends_with(".credentials.json")));
    }

    // AGENT-9
    #[test]
    fn a_codex_agent_has_its_codex_home_and_the_users_codex_login() {
        let code = definition::parse(&definition::tests::CODE.replace("harness: claude", "harness: codex").replace("credentials: claude", "credentials: codex")).unwrap();

        let sandbox = sandbox(&code, Path::new("/agents/code/tasks/c1"), Path::new("/agents/code"), &places()).unwrap();

        assert!(sandbox.paths.contains(&("/home/me/.codex/auth.json".into(), Access::Write))); // refreshed as it's used
        assert!(!sandbox.paths.iter().any(|(p, _)| p == Path::new("/home/me/.codex")));
        assert!(sandbox.env.contains(&("CODEX_HOME".into(), "/agents/code/codex".into())));
    }

    #[test]
    fn only_logins_it_knows_are_given() {
        let code = definition::parse(&definition::tests::CODE.replace("credentials: claude", "credentials: github")).unwrap();

        assert!(sandbox(&code, Path::new("/w"), Path::new("/s"), &places()).unwrap_err().contains("no login \"github\""));
    }
}
