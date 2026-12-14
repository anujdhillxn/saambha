//! Agents' tasks, from the outside (specs/agents.md): starting tasks over HTTPS, checking the
//! branches handed back to the repo.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use reqwest::StatusCode;
use serde_json::json;
use support::{App, HERE, eventually, fake};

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
        local.post("/subtasks", Some(json!({"agent": "worker", "text": "task-one", "parent": "p1"}))),
        local.post("/subtasks", Some(json!({"agent": "worker", "text": "task-two", "parent": "p2"}))),
        local.post("/subtasks", Some(json!({"agent": "worker", "text": "task-three", "parent": "p3"}))),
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
        .post("/subtasks", Some(json!({"agent": "worker", "text": "with-hooks", "parent": "p1"})))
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

/// Wraps the fake claude: before handing over, notes in the task's src/inbox_seen.txt every
/// `.../inbox/<name>` path its arguments, any file they name, or its stdin mention, and whether
/// that directory exists at that moment.
fn inbox_spy(dir: &Path) -> String {
    let path = dir.join("claude-spy");
    let script = format!(
        r#"#!/usr/bin/env bash
input=$(mktemp)
cat > "$input"
{{
  printf '%s\n' "$@"
  for a in "$@"; do [ -f "$a" ] && cat "$a"; done
  cat "$input"
}} | grep -oE '/[^[:space:]"'"'"'`<>()]*/inbox/[A-Za-z0-9_-]+([.][A-Za-z0-9_-]+)*' | sort -u | while read -r p; do
  if [ -d "$p" ]; then echo "exists $p"; else echo "missing $p"; fi
done > "$input.seen" || true
[ -d src ] && cat "$input.seen" >> src/inbox_seen.txt
rm -f "$input.seen"
exec {} "$@" < "$input"
"#,
        fake("claude")
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

/// The inbox paths a task's run saw named in its prompt, with whether each existed then.
async fn inboxes_seen(app: &App, repo: &Path, conv: &str) -> Vec<(bool, String)> {
    let branch = format!("agents/worker/{}", &conv[..8]);
    let read = || branch_file(repo, &branch, "src/inbox_seen.txt").filter(|s| !s.is_empty());
    eventually(async || read().is_some()).await;
    let seen = read().unwrap_or_else(|| {
        panic!(
            "AGENT-10: started task {conv} of agent worker; expected its run to be given a system prompt naming \
             a directory <agent_state>/inbox/{conv}, but no inbox path was found in what the agent was given \
             (branches: {}; what the agent was given, from {branch}'s claude_calls.jsonl: {:?}), log: {}",
            git_ok(repo, &["branch", "--list"]).trim(),
            branch_file(repo, &branch, "claude_calls.jsonl"),
            app.file("saambha.log")
        )
    });
    seen.lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(state, p)| (state == "exists", p.to_string()))
        .collect()
}

fn task_inbox(app: &App, seen: &[(bool, String)], conv: &str) -> String {
    let (existed, path) = seen
        .iter()
        .find(|(_, p)| p.ends_with(&format!("/inbox/{conv}")))
        .unwrap_or_else(|| {
            panic!("AGENT-10: task {conv}'s system prompt should name <agent_state>/inbox/{conv}; the inbox paths it named were {seen:?}")
        });
    assert!(*existed, "AGENT-10: task {conv}'s inbox {path} should exist before the agent runs; it did not when the agent started");
    let work = app.work.path().canonicalize().unwrap();
    let canon = Path::new(path).canonicalize().unwrap_or_else(|_| Path::new(path).to_path_buf());
    assert!(
        canon.starts_with(&work),
        "AGENT-10: task {conv}'s inbox {path} should be under the agent's state folder, in the app's own state (HOME/XDG_STATE_HOME {}), not elsewhere",
        work.display()
    );
    assert!(Path::new(path).is_dir(), "AGENT-10: task {conv}'s inbox {path} is gone after its run");
    path.clone()
}

/// AGENT-10
#[tokio::test]
async fn each_task_gets_its_own_inbox_named_in_its_prompt() {
    let repo = make_repo();
    let repo_str = repo.path().to_string_lossy().into_owned();
    // Not under /tmp: the agent sandbox has its own /tmp, so a program there is out of its reach.
    let spy_dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let spy = inbox_spy(spy_dir.path());
    let app = App::start("claude", &[("AGENT_REPOS", &repo_str), ("CLAUDE_BIN", &spy)], &[]).await;
    let local = app.device(HERE, None);

    let nonce = format!("{:x}", std::process::id() ^ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos());
    let (t1, t2) = (format!("inbox-one-{nonce}"), format!("inbox-two-{nonce}"));
    let (r1, r2) = tokio::join!(
        local.post("/subtasks", Some(json!({"agent": "worker", "text": t1, "parent": "p1"}))),
        local.post("/subtasks", Some(json!({"agent": "worker", "text": t2, "parent": "p2"}))),
    );
    let mut convs = Vec::new();
    for ((status, body), text) in [(r1, &t1), (r2, &t2)] {
        assert_eq!(status, StatusCode::OK, "AGENT-10: POST /subtasks for worker with {text:?} failed: {body}");
        convs.push(body["conversation"].as_str().unwrap().to_string());
    }

    let mut inboxes = Vec::new();
    for conv in &convs {
        let seen = inboxes_seen(&app, repo.path(), conv).await;
        inboxes.push(task_inbox(&app, &seen, conv));
    }
    assert_ne!(
        inboxes[0], inboxes[1],
        "AGENT-10: two tasks of agent worker ({} and {}) should have separate inbox directories; both were given {}",
        convs[0], convs[1], inboxes[0]
    );
    let parents: Vec<_> = inboxes.iter().map(|p| Path::new(p).parent().unwrap().to_path_buf()).collect();
    assert_eq!(
        parents[0], parents[1],
        "AGENT-10: both tasks of agent worker should have their inboxes in the same <agent_state>/inbox; got {inboxes:?}"
    );
}
