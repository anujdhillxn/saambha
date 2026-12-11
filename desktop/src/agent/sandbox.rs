//! An agent's sandbox: bubblewrap around its whole process, so every tool it has (its own file tools as
//! much as the commands it runs) sees only what it's given. The system is there read-only, so programs
//! and toolchains work; the home folder, /tmp and the user's runtime folder (D-Bus, sound, the
//! display) are empty, and only the paths it's given are put back. Its environment is only what it's
//! given, it sees no other processes, and it has the network only if allowed.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Access {
    Read,
    Write,
}

/// How much of the machine it may use, enforced by systemd (a scope of its own).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limits {
    /// Cores' worth of CPU time.
    pub cpus: Option<f64>,
    pub memory_mb: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sandbox {
    /// What it can see, and whether it can change it: a path inside another takes its own access.
    pub paths: Vec<(PathBuf, Access)>,
    /// Its whole environment (besides what each run adds).
    pub env: Vec<(String, String)>,
    pub network: bool,
    pub limits: Limits,
    /// Hidden, but for its paths in them: the user's home folder and runtime folder ($XDG_RUNTIME_DIR).
    pub home: PathBuf,
    pub runtime_dir: PathBuf,
}

impl Sandbox {
    /// [cmd] run in [cwd] in the sandbox, with [env] added to its environment.
    pub fn wrap(&self, cmd: &[String], cwd: &Path, env: &[(&str, &str)]) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();
        let mut add = |parts: &[&str]| args.extend(parts.iter().map(|part| part.to_string()));
        if self.limits != Limits::default() {
            add(&["systemd-run", "--user", "--scope", "--quiet", "--collect"]);
            if let Some(cpus) = self.limits.cpus {
                add(&["-p", &format!("CPUQuota={}%", (cpus * 100.0).round())]);
            }
            if let Some(mb) = self.limits.memory_mb {
                add(&["-p", &format!("MemoryMax={mb}M")]);
            }
            add(&["--"]);
        }
        add(&["bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"]);
        for hidden in [&self.home, &self.runtime_dir] {
            add(&["--tmpfs", &text(hidden)]);
        }
        // Folders before what's in them: mounting a folder covers what was mounted in it before.
        let mut paths: Vec<&(PathBuf, Access)> = self.paths.iter().collect();
        paths.sort_by_key(|(path, _)| path.components().count());
        for (path, access) in paths {
            let bind = if *access == Access::Write { "--bind-try" } else { "--ro-bind-try" };
            add(&[bind, &text(path), &text(path)]);
        }
        add(&["--unshare-all"]);
        if self.network {
            add(&["--share-net"]);
        }
        add(&["--die-with-parent", "--new-session", "--clearenv"]);
        for (name, value) in self.env.iter().map(|(n, v)| (n.as_str(), v.as_str())).chain(env.iter().copied()) {
            add(&["--setenv", name, value]);
        }
        add(&["--chdir", &text(cwd), "--"]);
        args.extend(cmd.iter().cloned());
        args
    }

    /// Whether [path] is among what it can see (its file tools ask, as they run outside the sandbox).
    pub fn can_read(&self, path: &Path) -> bool {
        self.under(path, |_| true)
    }

    /// Whether [path] is among what it can change.
    pub fn can_write(&self, path: &Path) -> bool {
        self.under(path, |access| access == Access::Write)
    }

    /// Whether [path], links and ".." followed, is under one of its paths, the deepest of which has an
    /// access that's [allowed].
    fn under(&self, path: &Path, allowed: impl Fn(Access) -> bool) -> bool {
        let Some(real) = real_path(path) else { return false };
        self.paths.iter()
            .filter_map(|(root, access)| real_path(root).filter(|root| real.starts_with(root)).map(|root| (root.components().count(), *access)))
            .max_by_key(|(depth, _)| *depth)
            .is_some_and(|(_, access)| allowed(access))
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// [path] with links and ".." resolved, as far as it exists (a file about to be written needn't yet).
fn real_path(path: &Path) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut existing = path;
    loop {
        if let Ok(real) = existing.canonicalize() {
            return Some(missing.iter().rev().fold(real, |path, part| path.join(part)));
        }
        let name = existing.file_name()?;
        if name == ".." {
            return None;
        }
        missing.push(name.to_os_string());
        existing = existing.parent()?;
    }
}

#[cfg(test)]
pub mod tests {
    use std::process::Command;

    use super::*;

    pub struct World {
        pub dir: tempfile::TempDir,
        pub sandbox: Sandbox,
    }

    impl World {
        pub fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        /// [script] run by sh in the sandbox: its output, or why it failed.
        pub fn run(&self, script: &str) -> Result<String, String> {
            let cmd = self.sandbox.wrap(&["sh".into(), "-c".into(), script.into()], &self.path("rw"), &[("ADDED", "yes")]);
            let out = Command::new(&cmd[0]).args(&cmd[1..]).env("SECRET", "leaked").output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            if out.status.success() { Ok(text) } else { Err(format!("{text}{}", String::from_utf8_lossy(&out.stderr))) }
        }
    }

    /// A sandbox that can read ro/ and change rw/, in a folder that also has a home folder with a secret,
    /// a runtime folder and a folder it isn't given.
    pub fn world() -> World {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["ro", "rw", "home", "run", "other"] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        for (file, text) in [("ro/given", "given"), ("home/secret", "secret"), ("run/bus", "bus"), ("other/file", "other")] {
            std::fs::write(dir.path().join(file), text).unwrap();
        }
        let sandbox = Sandbox {
            paths: vec![(dir.path().join("ro"), Access::Read), (dir.path().join("rw"), Access::Write)],
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            network: false,
            limits: Limits::default(),
            home: dir.path().join("home"),
            runtime_dir: dir.path().join("run"),
        };
        World { dir, sandbox }
    }

    #[test]
    fn it_reads_and_writes_only_what_it_is_given() {
        let w = world();

        assert_eq!(w.run(&format!("cat {}", w.path("ro/given").display())), Ok("given".into()));
        assert!(w.run(&format!("echo x > {}", w.path("ro/new").display())).is_err());
        assert!(w.run(&format!("echo made > {}", w.path("rw/new").display())).is_ok());
        assert_eq!(std::fs::read_to_string(w.path("rw/new")).unwrap(), "made\n");
        assert!(w.run(&format!("cat {}", w.path("other/file").display())).is_err());
    }

    #[test]
    fn what_is_read_only_inside_what_it_writes_stays_read_only_whatever_the_order() {
        let mut w = world();
        std::fs::write(w.path("rw/fixed"), "fixed").unwrap();
        // The read-only file first, then the folder it's in: mounting that again mustn't undo it.
        w.sandbox.paths = vec![(w.path("rw/fixed"), Access::Read), (w.dir.path().to_path_buf(), Access::Write)];

        assert!(w.run(&format!("echo x >> {}", w.path("rw/fixed").display())).is_err());
        assert_eq!(std::fs::read_to_string(w.path("rw/fixed")).unwrap(), "fixed");
        assert!(w.run(&format!("echo made > {}", w.path("rw/other").display())).is_ok());
    }

    #[test]
    fn the_home_and_runtime_folders_are_empty() {
        let w = world();

        assert_eq!(w.run(&format!("ls -A {} {}", w.path("home").display(), w.path("run").display())).map(|out| out.lines().filter(|l| !l.is_empty() && !l.ends_with(':')).count()), Ok(0));
    }

    #[test]
    fn its_environment_is_only_what_it_is_given() {
        let w = world();

        let env = w.run("env").unwrap();
        let mut names: Vec<&str> = env.lines().filter_map(|line| line.split('=').next()).filter(|n| *n != "PWD").collect();
        names.sort();
        assert_eq!(names, ["ADDED", "PATH"]);
    }

    #[test]
    fn it_sees_no_other_processes_and_no_network_unless_allowed() {
        let w = world();

        let processes = w.run("ls /proc | grep -c '^[0-9]'").unwrap(); // its own: bwrap, sh, ls and grep
        assert!(processes.trim().parse::<u32>().unwrap() <= 4, "{processes}");
        let interfaces = w.run("tail -n +3 /proc/net/dev | cut -d: -f1 | tr -d ' '").unwrap();
        assert_eq!(interfaces.trim(), "lo");
    }

    #[test]
    fn it_runs_in_the_folder_given() {
        let w = world();

        assert_eq!(w.run("pwd").unwrap().trim(), w.path("rw").to_string_lossy());
    }

    #[test]
    fn limits_run_it_in_a_systemd_scope() {
        let mut w = world();
        w.sandbox.limits = Limits { cpus: Some(2.0), memory_mb: Some(8192) };

        let cmd = w.sandbox.wrap(&["true".into()], Path::new("/"), &[]);

        assert_eq!(cmd[..10], ["systemd-run", "--user", "--scope", "--quiet", "--collect", "-p", "CPUQuota=200%", "-p", "MemoryMax=8192M", "--"]);
        assert_eq!(cmd[10], "bwrap");
    }

    #[test]
    fn its_file_tools_are_held_to_the_same_paths() {
        let w = world();
        std::os::unix::fs::symlink(w.path("other"), w.path("rw/escape")).unwrap();

        assert!(w.sandbox.can_read(&w.path("ro/given")));
        assert!(!w.sandbox.can_write(&w.path("ro/given")));
        assert!(w.sandbox.can_write(&w.path("rw/not/yet/there.txt")));
        assert!(!w.sandbox.can_read(&w.path("other/file")));
        assert!(!w.sandbox.can_write(&w.path("rw/../other/file")));
        assert!(!w.sandbox.can_read(&w.path("rw/escape/file")), "a link out of its paths");
        assert!(!w.sandbox.can_read(&w.path("home/secret")));
        let mut nested = world();
        std::fs::write(nested.path("rw/fixed"), "fixed").unwrap();
        nested.sandbox.paths.push((nested.path("rw/fixed"), Access::Read));
        assert!(!nested.sandbox.can_write(&nested.path("rw/fixed")) && nested.sandbox.can_read(&nested.path("rw/fixed")));
        assert!(nested.sandbox.can_write(&nested.path("rw/other")));
    }
}
