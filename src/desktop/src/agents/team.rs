//! The agents' tasks: each in a conversation of its own, started by another (its parent), in a
//! workspace of its own. Kept in <dir>/tasks.json, so a task can be continued after a restart. Once an
//! agent replies, what it changed is handed back as a commit on a branch of its repo.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::agent::Assistant;
use crate::agents::workspace::{Workspace, git};
use crate::agents::{Agent, find};

/// An agent's task.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub agent: String,
    /// The conversation that started it, told when it replies.
    pub parent: String,
    pub repo: PathBuf,
    /// The repo's commit it started from.
    pub rev: String,
    pub workspace: Workspace,
}

/// The conversations of the agents' tasks started from [roots], however deep (an agent's task started by
/// another's counts too), by [parents]: each task's conversation and the one that started it.
pub fn started_from(roots: &[String], parents: &HashMap<String, String>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut from: Vec<&str> = roots.iter().map(String::as_str).collect();
    while let Some(parent) = from.pop() {
        for (conversation, _) in parents.iter().filter(|(_, p)| p.as_str() == parent) {
            if !found.contains(conversation) {
                found.push(conversation.clone());
                from.push(conversation);
            }
        }
    }
    found.sort();
    found
}

/// What came back of a task: the branch its changes are on, and the files they touch.
#[derive(Debug, PartialEq)]
pub struct HandedBack {
    pub branch: String,
    pub files: Vec<String>,
}

/// Who works on a task: its agent, and the harness and model its AGENT.md gives it, unless that's gone.
#[derive(Clone, Debug, PartialEq)]
pub struct Worker {
    pub agent: String,
    pub runs: Option<(String, String)>,
}

/// Makes [agent]'s assistant for a task in [workspace], telling it [prompt], keeping its own state
/// (sessions, logins, caches) in [state].
pub type MakeAssistant = Box<dyn Fn(&Agent, &Path, &str, &Path) -> Result<Arc<dyn Assistant>, String> + Send + Sync>;

pub struct Team {
    /// Where agents are found: Saambha's repo, then any others.
    repos: Vec<PathBuf>,
    /// Each agent's state, workspaces and the tasks file.
    dir: PathBuf,
    make: MakeAssistant,
    /// Each harness's model, for agents that name none.
    models: HashMap<String, String>,
    tasks: Mutex<HashMap<String, Task>>,
    /// Held while handing back, so tasks replying at once don't race on their repo's worktrees.
    handing_back: Mutex<()>,
}

impl Team {
    pub fn new(repos: Vec<PathBuf>, dir: PathBuf, make: MakeAssistant, models: HashMap<String, String>) -> Team {
        let tasks = std::fs::read_to_string(dir.join("tasks.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        Team { repos, dir, make, models, tasks: Mutex::new(tasks), handing_back: Mutex::new(()) }
    }

    pub fn agents(&self) -> Result<Vec<Agent>, String> {
        find(&self.repos)
    }

    /// The model [agent] runs: the one it names, else its harness's.
    pub fn model(&self, agent: &Agent) -> String {
        agent.definition.model.clone().or_else(|| self.models.get(&agent.definition.harness).cloned()).unwrap_or_default()
    }

    /// Starts [name] on a task in [conversation], for [parent]: makes its workspace from its repo's
    /// current commit. Takes a few seconds.
    pub fn start(&self, name: &str, parent: &str, conversation: &str) -> Result<Task, String> {
        let agents = self.agents()?;
        let agent = agents.iter().find(|a| a.definition.name == name).ok_or_else(|| {
            format!("there's no agent {name:?}: there are {}", agents.iter().map(|a| a.definition.name.as_str()).collect::<Vec<_>>().join(", "))
        })?;
        let rev = git(&agent.repo, &["rev-parse", "HEAD"])?.trim().to_string();
        let definition = &agent.definition;
        let workspace = Workspace::create(&agent.repo, &rev, &self.dir.join(name).join("tasks").join(conversation), name,
                                          &definition.sees(), &definition.writes)?;
        let task = Task { agent: name.into(), parent: parent.into(), repo: agent.repo.clone(), rev, workspace };
        self.tasks.lock().unwrap().insert(conversation.into(), task.clone());
        self.save();
        Ok(task)
    }

    /// Every task, by its conversation.
    pub fn tasks(&self) -> HashMap<String, Task> {
        self.tasks.lock().unwrap().clone()
    }

    /// The task in [conversation], if it's an agent's.
    pub fn task(&self, conversation: &str) -> Option<Task> {
        self.tasks.lock().unwrap().get(conversation).cloned()
    }

    /// Who works on the task in [conversation], if it's an agent's, as its AGENT.md says.
    pub fn worker(&self, conversation: &str) -> Option<Worker> {
        let task = self.task(conversation)?;
        let file = crate::agents::folder(&task.repo).join(&task.agent).join("AGENT.md");
        let definition = std::fs::read_to_string(file).ok().and_then(|text| crate::agents::definition::parse(&text).ok());
        let runs = definition.map(|definition| {
            let model = definition.model.clone().or_else(|| self.models.get(&definition.harness).cloned()).unwrap_or_default();
            (definition.harness, model)
        });
        Some(Worker { agent: task.agent, runs })
    }

    /// The assistant that works on the task in [conversation].
    pub fn assistant(&self, conversation: &str) -> Result<Arc<dyn Assistant>, String> {
        let task = self.task(conversation).ok_or("it isn't an agent's task")?;
        let agent = self.agents()?.into_iter().find(|a| a.definition.name == task.agent).ok_or(format!("the agent {} is gone", task.agent))?;
        let state = self.dir.join(&task.agent);
        let inbox = state.join("inbox").join(conversation);
        std::fs::create_dir_all(&inbox).map_err(|e| format!("can't make {}'s inbox: {e}", task.agent))?;
        let prompt = crate::agents::prompt::system_prompt(&agent.definition, &task.workspace.dir, &state, &inbox);
        (self.make)(&agent, &task.workspace.dir, &prompt, &state)
    }

    /// Hands back what the task in [conversation] changed so far, as one commit saying [message] on
    /// agents/<agent>/<task>, made afresh from where it started: None if it changed nothing.
    pub fn hand_back(&self, conversation: &str, message: &str) -> Result<Option<HandedBack>, String> {
        let task = self.task(conversation).ok_or("it isn't an agent's task")?;
        let branch = format!("agents/{}/{}", task.agent, conversation.chars().take(8).collect::<String>());
        let tree = self.dir.join(&task.agent).join("hand-back").join(conversation);
        let repo = &task.repo;
        let _handing_back = self.handing_back.lock().unwrap();
        clear(repo, &tree)?;
        git(repo, &["worktree", "add", "-q", "-f", "-B", &branch, &tree.to_string_lossy(), &task.rev])?;
        let handed = task.workspace.carry_over(&tree).and_then(|files| {
            if files.is_empty() {
                return Ok(None);
            }
            let author = [format!("user.name={} agent", task.agent), format!("user.email={}@saambha.local", task.agent)];
            git(&tree, &["-c", &author[0], "-c", &author[1], "-c", "core.hooksPath=/dev/null", "commit", "-q", "--no-verify", "-m", message])?;
            Ok(Some(HandedBack { branch: branch.clone(), files }))
        });
        clear(repo, &tree)?;
        if matches!(handed, Ok(None)) {
            git(repo, &["branch", "-q", "-D", &branch])?;
        }
        handed
    }

    fn save(&self) {
        let text = serde_json::to_string_pretty(&*self.tasks.lock().unwrap()).expect("tasks as JSON");
        if let Err(e) = std::fs::create_dir_all(&self.dir).and_then(|_| std::fs::write(self.dir.join("tasks.json"), text)) {
            log::error!("Can't keep the agents' tasks in {}: {e}", self.dir.display());
        }
    }
}

/// Removes [tree] and whatever an earlier hand-back left of it, in the folder or in [repo]'s worktrees.
fn clear(repo: &Path, tree: &Path) -> Result<(), String> {
    if tree.exists() {
        std::fs::remove_dir_all(tree).map_err(|e| format!("can't remove {}: {e}", tree.display()))?;
    }
    git(repo, &["worktree", "prune"]).map(|_| ())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn the_tasks_started_from_conversations_include_those_their_agents_started() {
        let parents = [("a", "run"), ("b", "a"), ("c", "chat"), ("d", "c")]
            .map(|(task, parent)| (task.to_string(), parent.to_string())).into();

        assert_eq!(started_from(&["run".into()], &parents), ["a", "b"]);
        assert!(started_from(&["other".into()], &parents).is_empty());
    }

    pub const AGENT: &str = "---\nname: saambha-code\ndescription: Codes\nharness: claude\nwrites: src\nreads: specs\n---\nYou implement.\n";

    pub struct World {
        pub dir: tempfile::TempDir,
        pub repo: PathBuf,
        pub team: Team,
    }

    /// Saambha's repo with an agent that changes src/ and reads specs/, and its team.
    pub fn world(make: MakeAssistant) -> World {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("saambha");
        make_repo(&repo);
        let team = Team::new(vec![repo.clone()], dir.path().join("agents"), make, HashMap::from([("claude".into(), "sonnet".into())]));
        World { dir, repo, team }
    }

    /// At [repo], a repo with the agent saambha-code (it changes src/ and reads specs/) and one commit.
    pub fn make_repo(repo: &Path) {
        for (file, text) in [("src/main.rs", "fn main() {}\n"), ("specs/api.md", "API-1\n"), ("tests/e2e.rs", "// hidden\n"),
                             (".saambha/agents/saambha-code/AGENT.md", AGENT)] {
            std::fs::create_dir_all(repo.join(file).parent().unwrap()).unwrap();
            std::fs::write(repo.join(file), text).unwrap();
        }
        for args in [&["init", "-q", "-b", "master"][..], &["add", "-A"], &["-c", "user.name=me", "-c", "user.email=me@x", "commit", "-q", "-m", "First"]] {
            git(repo, args).unwrap();
        }
    }

    fn no_assistant() -> MakeAssistant {
        Box::new(|_, _, _, _| Err("none".into()))
    }

    #[test]
    fn a_tasks_worker_runs_what_its_agent_md_says_or_is_only_named_once_that_is_gone() {
        let w = world(no_assistant());
        w.team.start("saambha-code", "parent", "conv-1").unwrap();
        let file = w.repo.join(".saambha/agents/saambha-code/AGENT.md");

        assert_eq!(w.team.worker("parent"), None);
        assert_eq!(w.team.worker("conv-1"), Some(Worker { agent: "saambha-code".into(), runs: Some(("claude".into(), "sonnet".into())) }));
        std::fs::write(&file, AGENT.replace("harness: claude\n", "harness: claude\nmodel: opus\n")).unwrap();
        assert_eq!(w.team.worker("conv-1").unwrap().runs, Some(("claude".into(), "opus".into())));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(w.team.worker("conv-1"), Some(Worker { agent: "saambha-code".into(), runs: None }));
    }

    #[test]
    fn a_task_gets_a_workspace_of_what_its_agent_sees_and_is_kept() {
        let w = world(no_assistant());

        let task = w.team.start("saambha-code", "parent", "conv-1").unwrap();

        assert_eq!((task.agent.as_str(), task.parent.as_str(), &task.repo), ("saambha-code", "parent", &w.repo));
        assert!(task.workspace.dir.join("src/main.rs").exists() && !task.workspace.dir.join("tests").exists());
        let again = Team::new(vec![w.repo.clone()], w.dir.path().join("agents"), no_assistant(), HashMap::new());
        assert_eq!(again.task("conv-1"), Some(task));
        assert_eq!(again.task("conv-2"), None);
    }

    // AGENT-7
    #[test]
    fn an_agent_runs_the_model_it_names_else_its_harnesss() {
        let w = world(no_assistant());
        let mut agent = w.team.agents().unwrap().remove(0);
        assert_eq!(w.team.model(&agent), "sonnet");

        agent.definition.model = Some("opus".into());
        assert_eq!(w.team.model(&agent), "opus");
    }

    // AGENT-10
    #[test]
    fn each_task_gets_its_own_inbox_named_in_its_prompt_before_it_runs() {
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let seen = prompts.clone();
        let w = world(Box::new(move |_, _, prompt, state| {
            let inbox = state.join("inbox").join(if prompt.contains("inbox/conv-1.") { "conv-1" } else { "conv-2" });
            seen.lock().unwrap().push((prompt.to_string(), inbox.is_dir()));
            Err("none".into())
        }));
        w.team.start("saambha-code", "parent", "conv-1").unwrap();
        w.team.start("saambha-code", "parent", "conv-2").unwrap();

        let _ = w.team.assistant("conv-1");
        let _ = w.team.assistant("conv-2");

        let inboxes = w.dir.path().join("agents/saambha-code/inbox");
        let prompts = prompts.lock().unwrap();
        assert_eq!(prompts.len(), 2);
        for (conversation, (prompt, made)) in ["conv-1", "conv-2"].iter().zip(prompts.iter()) {
            assert!(prompt.contains(&format!("is in {}.", inboxes.join(conversation).display())));
            assert!(made);
        }
    }

    #[test]
    fn there_is_no_agent_by_another_name() {
        let w = world(no_assistant());

        assert_eq!(w.team.start("coder", "parent", "conv-1").unwrap_err(), "there's no agent \"coder\": there are saambha-code");
    }

    #[test]
    fn what_it_changed_comes_back_as_a_commit_on_a_branch_and_again_after_more() {
        let w = world(no_assistant());
        let task = w.team.start("saambha-code", "parent", "conv-123456789").unwrap();
        std::fs::write(task.workspace.dir.join("src/main.rs"), "fn main() { serve() }\n").unwrap();
        std::fs::write(task.workspace.dir.join("specs/api.md"), "API-1: changed\n").unwrap(); // it only reads specs

        let handed = w.team.hand_back("conv-123456789", "Serve").unwrap().unwrap();

        assert_eq!(handed, HandedBack { branch: "agents/saambha-code/conv-123".into(), files: vec!["src/main.rs".into()] });
        assert_eq!(git(&w.repo, &["show", "agents/saambha-code/conv-123:src/main.rs"]).unwrap(), "fn main() { serve() }\n");
        assert_eq!(git(&w.repo, &["log", "-1", "--format=%s %an", "agents/saambha-code/conv-123"]).unwrap().trim(), "Serve saambha-code agent");
        assert_eq!(git(&w.repo, &["status", "--porcelain"]).unwrap(), ""); // the checkout is left as it was

        std::fs::write(task.workspace.dir.join("src/new.rs"), "// more\n").unwrap();
        let again = w.team.hand_back("conv-123456789", "Serve, and more").unwrap().unwrap();
        assert_eq!(again.files, ["src/main.rs", "src/new.rs"]);
        assert_eq!(git(&w.repo, &["rev-list", "--count", "agents/saambha-code/conv-123"]).unwrap().trim(), "2"); // one commit on where it started
    }

    #[test]
    fn nothing_changed_hands_back_nothing() {
        let w = world(no_assistant());
        w.team.start("saambha-code", "parent", "conv-1").unwrap();

        assert_eq!(w.team.hand_back("conv-1", "Nothing").unwrap(), None);
        assert!(!git(&w.repo, &["branch", "--list"]).unwrap().contains("agents/"));
    }

    #[test]
    fn hand_back_gets_past_what_an_earlier_one_left_behind() {
        let w = world(no_assistant());
        let task = w.team.start("saambha-code", "parent", "conv-1").unwrap();
        std::fs::write(task.workspace.dir.join("src/main.rs"), "// changed\n").unwrap();
        let left = w.dir.path().join("agents/saambha-code/hand-back/conv-1");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join("stray"), "").unwrap(); // a folder, not a working tree

        assert_eq!(w.team.hand_back("conv-1", "Change").unwrap().unwrap().files, ["src/main.rs"]);
        assert!(!left.exists());
    }

    #[test]
    fn hand_back_skips_the_repos_commit_hooks() {
        let w = world(no_assistant());
        let hooks = w.repo.join(".githooks");
        std::fs::create_dir_all(&hooks).unwrap();
        for hook in ["pre-commit", "prepare-commit-msg", "commit-msg"] {
            std::fs::write(hooks.join(hook), "#!/bin/sh\nexit 1\n").unwrap();
            let mut perms = std::fs::metadata(hooks.join(hook)).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
            std::fs::set_permissions(hooks.join(hook), perms).unwrap();
        }
        git(&w.repo, &["config", "core.hooksPath", ".githooks"]).unwrap();
        let task = w.team.start("saambha-code", "parent", "conv-1").unwrap();
        std::fs::write(task.workspace.dir.join("src/main.rs"), "// changed\n").unwrap();

        assert!(w.team.hand_back("conv-1", "Change").unwrap().is_some());
    }

    #[test]
    fn tasks_of_one_agent_hand_back_at_the_same_moment() {
        let w = world(no_assistant());
        let conversations = ["conv-aaaaaaaa", "conv-bbbbbbbb", "conv-cccccccc"];
        for conversation in conversations {
            let task = w.team.start("saambha-code", "parent", conversation).unwrap();
            std::fs::write(task.workspace.dir.join("src/main.rs"), format!("// {conversation}\n")).unwrap();
        }

        std::thread::scope(|scope| {
            let handing: Vec<_> = conversations.iter().map(|c| scope.spawn(|| w.team.hand_back(c, "Change"))).collect();
            for handed in handing {
                assert_eq!(handed.join().unwrap().unwrap().unwrap().files, ["src/main.rs"]);
            }
        });
        for conversation in conversations {
            assert_eq!(git(&w.repo, &["show", &format!("agents/saambha-code/{}:src/main.rs", &conversation[..8])]).unwrap(),
                       format!("// {conversation}\n"));
        }
    }
}
