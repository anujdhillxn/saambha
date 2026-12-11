//! An agent's workspace: a copy of its repo at a commit, whose history holds only the paths the agent
//! sees. What it doesn't see was never in any of its commits (lines of commit messages naming it taken
//! out too), so git can't show it. The agent works and commits there as it likes; what comes back to
//! the repo is only its changes to the paths it writes.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub dir: PathBuf,
    /// Where it started: its changes are what's different from this.
    base: String,
    /// The pathspecs of the paths it writes.
    writes: Vec<String>,
}

impl Workspace {
    /// A copy of [repo] at [rev] in [dir] (made here) for [agent], who sees [sees] and changes [writes].
    pub fn create(repo: &Path, rev: &str, dir: &Path, agent: &str, sees: &[String], writes: &[String]) -> Result<Workspace, String> {
        let top = |path: &String| format!(":(top){path}");
        let hidden: Vec<String> = std::iter::once(":/".to_string()).chain(sees.iter().map(|p| format!(":(top,exclude){p}"))).collect();
        std::fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
        git(dir, &["init", "-q", "-b", "work"])?;
        git(dir, &["fetch", "-q", "--no-tags", &repo.to_string_lossy(), rev])?;
        git(dir, &["reset", "-q", "--hard", "FETCH_HEAD"])?;
        for (key, value) in [("user.name", format!("{agent} agent")), ("user.email", format!("{agent}@saambha.local"))] {
            git(dir, &["config", key, &value])?;
        }
        // The repo's ignore rules apply here too, though it doesn't see the files that hold them.
        let ignores = git(dir, &["ls-files", "--", ":(top,glob)**/.gitignore"])?;
        let excluded: Vec<String> = ignores.lines().filter(|file| !sees.iter().any(|path| file == path || file.starts_with(&format!("{path}/")))).map(|file| {
            let text = std::fs::read_to_string(dir.join(file)).map_err(|e| format!("can't read {file}: {e}"))?;
            Ok(text.lines().filter_map(|rule| at_top(file.strip_suffix(".gitignore").unwrap_or_default(), rule)).collect::<Vec<_>>().join("\n"))
        }).collect::<Result<_, String>>()?;
        std::fs::write(dir.join(".git/info/exclude"), excluded.join("\n") + "\n").map_err(|e| e.to_string())?;
        // What's at the top of the repo and holds nothing it sees, for commit messages to keep quiet about.
        let unseen: Vec<String> = git(dir, &["ls-tree", "--name-only", "HEAD"])?.lines()
            .filter(|entry| !sees.iter().any(|path| path == entry || path.starts_with(&format!("{entry}/"))))
            .map(String::from).collect();
        let remove = format!("git rm -r -q --cached --ignore-unmatch -- {}", hidden.iter().map(|p| quote(p)).collect::<Vec<_>>().join(" "));
        let messages = if unseen.is_empty() { "cat".to_string() } else {
            format!("grep -v -E {} || true", unseen.iter().map(|p| format!("-e {}", quote(&mention(p)))).collect::<Vec<_>>().join(" "))
        };
        git_in(dir).env("FILTER_BRANCH_SQUELCH_WARNING", "1")
            .args(["filter-branch", "-f", "--prune-empty", "--index-filter", &remove, "--msg-filter", &messages, "--", "work"])
            .output().map_err(|e| format!("can't run git: {e}"))
            .and_then(|out| if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).into_owned()) })?;
        // What the rewrite leaves behind of the history before it.
        std::fs::remove_file(dir.join(".git/FETCH_HEAD")).map_err(|e| e.to_string())?;
        git(dir, &["update-ref", "-d", "refs/original/refs/heads/work"])?;
        git(dir, &["reflog", "expire", "--expire=now", "--all"])?;
        git(dir, &["gc", "-q", "--prune=now"])?;
        let base = git(dir, &["rev-parse", "HEAD"])?.trim().to_string();
        Ok(Workspace { dir: dir.to_path_buf(), base, writes: writes.iter().map(top).collect() })
    }

    /// Applies its changes to the paths it writes, committed or not, to the checkout [into] (at the
    /// commit it was made from), staged there: the files they touch.
    pub fn carry_over(&self, into: &Path) -> Result<Vec<String>, String> {
        if self.writes.is_empty() {
            return Ok(Vec::new()); // git's diff of no paths would be every path
        }
        git(&self.dir, &["add", "-A"])?;
        let diff = |extra: &[&str]| {
            let args: Vec<&str> = ["diff", "--cached"].iter().copied().chain(extra.iter().copied()).chain([self.base.as_str(), "--"])
                .chain(self.writes.iter().map(String::as_str)).collect();
            git(&self.dir, &args)
        };
        let changed: Vec<String> = diff(&["--name-only"])?.lines().map(String::from).collect();
        if !changed.is_empty() {
            git_with_input(into, &["apply", "--index", "--whitespace=nowarn", "-"], &diff(&["--binary"])?)?;
        }
        Ok(changed)
    }
}

/// [rule], from the .gitignore in the folder [folder] ("" at the top, else ending in /), as a rule for the
/// whole repo: none for a blank line or a comment.
fn at_top(folder: &str, rule: &str) -> Option<String> {
    let rule = rule.trim_end();
    if rule.is_empty() || rule.starts_with('#') {
        return None;
    }
    let (not, pattern) = rule.strip_prefix('!').map_or(("", rule), |pattern| ("!", pattern));
    // git matches a pattern with no / but at its end at any depth, else from its .gitignore's folder.
    let anchored = pattern.trim_end_matches('/').contains('/');
    Some(match (folder, anchored) {
        ("", _) => rule.to_string(),
        (_, true) => format!("{not}/{folder}{}", pattern.trim_start_matches('/')),
        (_, false) => format!("{not}/{folder}**/{pattern}"),
    })
}

/// A regex for a mention of [path] in a commit message: as a path (a folder followed by a /, or a file
/// by its name), not a word in a sentence ("tests/e2e.rs", not "the unit tests").
fn mention(path: &str) -> String {
    let escaped: String = path.chars().flat_map(|c| {
        let special = ".[]()*+?{}|^$\\".contains(c);
        special.then_some('\\').into_iter().chain([c])
    }).collect();
    let folder = !path.contains('/') && !path.contains('.');
    format!("(^|[^[:alnum:]_./-]){escaped}{}", if folder { "/" } else { "" })
}

/// [text] as one word to sh.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// git [args] run in [dir]: what it printed, or why it failed.
pub fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_with_input(dir, args, "")
}

/// git, run in [dir] and nowhere else: without the GIT_* variables a git hook (or any git that runs
/// Saambha) sets, which would point it at another repo.
fn git_in(dir: &Path) -> Command {
    let mut git = Command::new("git");
    git.current_dir(dir);
    for (name, _) in std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("GIT_")) {
        git.env_remove(name);
    }
    git
}

fn git_with_input(dir: &Path, args: &[&str], input: &str) -> Result<String, String> {
    let mut child = git_in(dir).args(args)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| format!("can't run git: {e}"))?;
    child.stdin.take().expect("its stdin").write_all(input.as_bytes()).map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct World {
        _dir: tempfile::TempDir,
        repo: PathBuf,
        copies: PathBuf,
    }

    /// A repo with two commits: the second's message names a hidden test.
    fn world() -> World {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| { git(&repo, args).unwrap(); };
        let write = |file: &str, text: &str| {
            let path = repo.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        run(&["init", "-q", "-b", "master"]);
        run(&["config", "user.name", "me"]);
        run(&["config", "user.email", "me@example.com"]);
        write("specs/pairing.md", "PAIR-1: strangers are turned away\n");
        write("tests/e2e.rs", "// the hidden test: expects 401 for token SECRET-TOKEN\n");
        write("src/main.rs", "fn main() {}\n");
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "First"]);
        write("tests/e2e.rs", "// the hidden test: expects 401 for token SECRET-TOKEN, twice\n");
        write("src/main.rs", "fn main() { serve() }\n");
        run(&["commit", "-q", "-am", "Turn strangers away\n\ntests/e2e.rs: expects 401 for token SECRET-TOKEN\nThe server checks tokens, and the unit tests pass."]);
        World { repo, copies: dir.path().join("copies"), _dir: dir }
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| n.to_string()).collect()
    }

    /// Everything git has in [dir]: every object, every commit message.
    fn everything(dir: &Path) -> String {
        git(dir, &["cat-file", "--batch-all-objects", "--batch"]).unwrap() + &git(dir, &["log", "--all", "--format=%B"]).unwrap()
    }

    #[test]
    fn what_it_doesnt_see_is_nowhere_in_its_copy() {
        let w = world();

        let code = Workspace::create(&w.repo, "master", &w.copies.join("code"), "code", &names(&["src", "specs"]), &names(&["src"])).unwrap();

        assert!(!code.dir.join("tests").exists());
        assert!(code.dir.join("src/main.rs").exists() && code.dir.join("specs/pairing.md").exists());
        assert!(!everything(&code.dir).contains("SECRET-TOKEN"), "{}", everything(&code.dir));
        assert_eq!(git(&code.dir, &["log", "--format=%s"]).unwrap(), "Turn strangers away\nFirst\n"); // its history is still there
        assert_eq!(git(&code.dir, &["log", "-1", "--format=%b"]).unwrap().trim(), "The server checks tokens, and the unit tests pass.");
    }

    #[test]
    fn it_sees_only_what_it_is_given() {
        let w = world();

        let test = Workspace::create(&w.repo, "master", &w.copies.join("test"), "test", &names(&["tests", "specs"]), &names(&["tests"])).unwrap();

        assert!(!test.dir.join("src").exists());
        assert!(!everything(&test.dir).contains("serve()"));
        assert!(test.dir.join("tests/e2e.rs").exists());
    }

    #[test]
    fn only_changes_to_the_paths_it_writes_come_back() {
        let w = world();
        let code = Workspace::create(&w.repo, "master", &w.copies.join("code"), "code", &names(&["src", "specs"]), &names(&["src"])).unwrap();
        std::fs::write(code.dir.join("src/main.rs"), "fn main() { serve_safely() }\n").unwrap();
        git(&code.dir, &["commit", "-q", "-am", "Safer"]).unwrap(); // committed
        std::fs::write(code.dir.join("src/new.rs"), "// new\n").unwrap(); // and not
        std::fs::write(code.dir.join("specs/pairing.md"), "PAIR-1: anything goes\n").unwrap(); // it only reads specs
        std::fs::create_dir_all(code.dir.join("tests")).unwrap();
        std::fs::write(code.dir.join("tests/e2e.rs"), "// overwritten\n").unwrap(); // nor tests

        let changed = code.carry_over(&w.repo).unwrap();

        assert_eq!(changed, ["src/main.rs", "src/new.rs"]);
        assert_eq!(std::fs::read_to_string(w.repo.join("src/main.rs")).unwrap(), "fn main() { serve_safely() }\n");
        assert_eq!(std::fs::read_to_string(w.repo.join("specs/pairing.md")).unwrap(), "PAIR-1: strangers are turned away\n");
        assert!(std::fs::read_to_string(w.repo.join("tests/e2e.rs")).unwrap().contains("SECRET-TOKEN"));
        assert_eq!(git(&w.repo, &["diff", "--cached", "--name-only"]).unwrap(), "src/main.rs\nsrc/new.rs\n"); // staged for Saambha to commit
    }

    #[test]
    fn the_repos_ignore_rules_hold_though_it_cant_see_them() {
        let w = world();
        std::fs::write(w.repo.join(".gitignore"), "target/\n__pycache__\n").unwrap();
        git(&w.repo, &["add", "-A"]).unwrap();
        git(&w.repo, &["commit", "-q", "-m", "Ignore builds"]).unwrap();
        let code = Workspace::create(&w.repo, "master", &w.copies.join("code"), "code", &names(&["src", "specs"]), &names(&["src"])).unwrap();
        for file in ["src/target/debug/saambha", "src/support/__pycache__/desktop.pyc", "src/new.rs"] {
            std::fs::create_dir_all(code.dir.join(file).parent().unwrap()).unwrap();
            std::fs::write(code.dir.join(file), "made\n").unwrap();
        }

        assert_eq!(code.carry_over(&w.repo).unwrap(), ["src/new.rs"]);
        assert!(!code.dir.join(".gitignore").exists() && !everything(&code.dir).contains("__pycache__"));
    }

    #[test]
    fn a_folders_ignore_rules_hold_within_it() {
        assert_eq!(at_top("", "target/"), Some("target/".into()));
        assert_eq!(at_top("tests/", "target/"), Some("/tests/**/target/".into()));
        assert_eq!(at_top("tests/", "/out"), Some("/tests/out".into()));
        assert_eq!(at_top("tests/", "support/*.pyc"), Some("/tests/support/*.pyc".into()));
        assert_eq!(at_top("tests/", "!keep.log"), Some("!/tests/**/keep.log".into()));
        assert_eq!(at_top("tests/", "# a comment"), None);
        assert_eq!(at_top("tests/", ""), None);
    }

    #[test]
    fn mentions_are_paths_not_words() {
        let mentioned = |path: &str, line: &str| {
            Command::new("grep").args(["-q", "-E", &mention(path)]).stdin(Stdio::piped()).spawn().map(|mut grep| {
                grep.stdin.take().unwrap().write_all(line.as_bytes()).unwrap();
                grep.wait().unwrap().success()
            }).unwrap()
        };

        assert!(mentioned("tests", "tests/e2e.rs: expects 401"));
        assert!(mentioned("tests", "Moves `tests/cost.rs`"));
        assert!(!mentioned("tests", "the unit tests pass"));
        assert!(!mentioned("tests", "src/desktop/tests/ui.rs lays it out"));
        assert!(mentioned("scripts/gen_certs.sh", "uses scripts/gen_certs.sh now"));
    }

    #[test]
    fn nothing_changed_is_nothing_to_carry_over() {
        let w = world();
        let code = Workspace::create(&w.repo, "master", &w.copies.join("code"), "code", &names(&["src", "specs"]), &names(&["src"])).unwrap();

        assert_eq!(code.carry_over(&w.repo).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn an_agent_that_writes_nothing_hands_back_nothing() {
        let w = world();
        let auditor = Workspace::create(&w.repo, "master", &w.copies.join("audit"), "audit", &names(&["src", "specs", "tests"]), &[]).unwrap();
        std::fs::write(auditor.dir.join("src/main.rs"), "// changed\n").unwrap();

        assert_eq!(auditor.carry_over(&w.repo).unwrap(), Vec::<String>::new());
        assert_eq!(std::fs::read_to_string(w.repo.join("src/main.rs")).unwrap(), "fn main() { serve() }\n");
    }
}
