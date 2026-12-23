use std::path::Path;
use std::process::Command;

pub fn git(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git").current_dir(dir).args(args).output().unwrap()
}

pub fn git_ok(dir: &Path, args: &[&str]) -> String {
    let out = git(dir, args);
    assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn temp_repo() -> tempfile::TempDir {
    tempfile::Builder::new().prefix(&format!("repo-{}-", super::word())).tempdir().unwrap()
}

pub fn first_commit(dir: &Path) {
    git_ok(dir, &["init", "-q", "-b", "master"]);
    git_ok(dir, &["add", "-A"]);
    git_ok(dir, &["-c", "user.name=me", "-c", "user.email=me@x", "commit", "-q", "-m", "First"]);
}

pub fn has_branch(dir: &Path, branch: &str) -> bool {
    git(dir, &["rev-parse", "--verify", "-q", branch]).status.success()
}
