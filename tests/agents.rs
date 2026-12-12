//! Agents' tasks, from the outside (specs/agents.md): starting tasks over HTTPS, checking the
//! branches handed back to the repo.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use reqwest::StatusCode;
use serde_json::json;
use support::{App, HERE, eventually};

const WORKER: &str = "\
---
name: worker
description: Test worker
harness: claude
writes: claude_calls.jsonl, src
reads: specs
---
Work on the task.
";

fn git(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git").current_dir(dir).args(args).output().unwrap()
}

fn git_ok(dir: &Path, args: &[&str]) -> String {
    let out = git(dir, args);
    assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn make_repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path();
    for (file, text) in [
        ("src/main.rs", "fn main() {}\n"),
        ("specs/api.md", "API-1\n"),
        (".saambha/agents/worker/AGENT.md", WORKER),
    ] {
        std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        std::fs::write(dir.join(file), text).unwrap();
    }
    git_ok(dir, &["init", "-q", "-b", "master"]);
    git_ok(dir, &["add", "-A"]);
    git_ok(dir, &["-c", "user.name=me", "-c", "user.email=me@x", "commit", "-q", "-m", "First"]);
    repo
}

fn branch_file(repo: &Path, branch: &str, file: &str) -> Option<String> {
    let out = git(repo, &["show", &format!("{branch}:{file}")]);
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// AGENT-3
#[tokio::test]
async fn concurrent_tasks_of_one_agent_each_hand_back_their_branch() {
    let repo = make_repo();
    let repo_str = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repo_str)], &[]).await;
    let local = app.device(HERE, None);

    let (r1, r2, r3) = tokio::join!(
        local.post("/agents", Some(json!({"agent": "worker", "text": "task-one", "parent": "p1"}))),
        local.post("/agents", Some(json!({"agent": "worker", "text": "task-two", "parent": "p2"}))),
        local.post("/agents", Some(json!({"agent": "worker", "text": "task-three", "parent": "p3"}))),
    );
    let tasks: Vec<(String, &str)> = [(r1, "task-one"), (r2, "task-two"), (r3, "task-three")]
        .into_iter()
        .map(|((status, body), text)| {
            assert_eq!(status, StatusCode::OK, "AGENT-3: starting {text} failed: {body}");
            (body["conversation"].as_str().unwrap().to_string(), text)
        })
        .collect();

    for (conv, text) in &tasks {
        let branch = format!("agents/worker/{}", &conv[..8]);
        assert!(
            eventually(async || {
                branch_file(repo.path(), &branch, "claude_calls.jsonl")
                    .is_some_and(|log| log.contains(text))
            })
            .await,
            "AGENT-3: expected branch {branch} with {text:?}, log: {}",
            app.file("saambha.log")
        );
    }
}

/// AGENT-3
#[tokio::test]
async fn hand_back_ignores_failing_commit_hooks() {
    let repo = make_repo();
    let hooks = repo.path().join(".githooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for hook in ["pre-commit", "prepare-commit-msg", "commit-msg"] {
        let path = hooks.join(hook);
        std::fs::write(&path, "#!/bin/sh\nexit 1\n").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
    }
    git_ok(repo.path(), &["config", "core.hooksPath", ".githooks"]);

    let repo_str = repo.path().to_string_lossy().into_owned();
    let app = App::start("claude", &[("AGENT_REPOS", &repo_str)], &[]).await;
    let local = app.device(HERE, None);

    let (status, body) = local
        .post("/agents", Some(json!({"agent": "worker", "text": "with-hooks", "parent": "p1"})))
        .await;
    assert_eq!(status, StatusCode::OK, "AGENT-3: starting task failed: {body}");
    let conv = body["conversation"].as_str().unwrap();
    let branch = format!("agents/worker/{}", &conv[..8]);

    assert!(
        eventually(async || {
            branch_file(repo.path(), &branch, "claude_calls.jsonl")
                .is_some_and(|log| log.contains("with-hooks"))
        })
        .await,
        "AGENT-3: expected branch {branch} despite failing commit hooks, log: {}",
        app.file("saambha.log")
    );
}
