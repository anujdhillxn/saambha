//! Agents that main Saambha hands tasks to. Each repo keeps its own in .saambha/agents/<name>/AGENT.md
//! (Saambha's repo has Saambha's), and each works on the repo it's in: for each task, in a workspace
//! of its own, a copy of that repo holding only the paths it sees.

pub mod definition;
pub mod prompt;
pub mod sandbox;
pub mod team;
pub mod workspace;

use std::path::{Path, PathBuf};

use definition::Definition;

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    /// The repo it's in, and works on.
    pub repo: PathBuf,
    pub definition: Definition,
}

/// Where [repo] keeps its agents.
pub fn folder(repo: &Path) -> PathBuf {
    repo.join(".saambha/agents")
}

/// The agents of [repos], by name; an agent named the same as one before it is a mistake, as is a
/// definition that's wrong.
pub fn find(repos: &[PathBuf]) -> Result<Vec<Agent>, String> {
    let mut agents: Vec<Agent> = Vec::new();
    for repo in repos {
        for entry in std::fs::read_dir(folder(repo)).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let file = entry.path().join("AGENT.md");
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let definition = definition::parse(&text).map_err(|why| format!("{}: {why}", file.display()))?;
            if definition.name != name {
                return Err(format!("{}: its name is {:?}, not its folder's", file.display(), definition.name));
            }
            if let Some(other) = agents.iter().find(|a| a.definition.name == name) {
                return Err(format!("two agents are named {name}: in {} and {}", other.repo.display(), repo.display()));
            }
            agents.push(Agent { repo: repo.clone(), definition });
        }
    }
    agents.sort_by(|a, b| a.definition.name.cmp(&b.definition.name));
    Ok(agents)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(repo: &Path, name: &str, text: &str) {
        std::fs::create_dir_all(folder(repo).join(name)).unwrap();
        std::fs::write(folder(repo).join(name).join("AGENT.md"), text).unwrap();
    }

    fn agent(name: &str) -> String {
        definition::tests::CODE.replace("saambha-code", name)
    }

    #[test]
    fn each_repo_brings_its_own_agents_to_work_on_it() {
        let dir = tempfile::tempdir().unwrap();
        let (saambha, other) = (dir.path().join("saambha"), dir.path().join("other"));
        add(&saambha, "saambha-code", &agent("saambha-code"));
        add(&other, "other-code", &agent("other-code"));
        std::fs::create_dir_all(folder(&other).join("notes")).unwrap(); // no AGENT.md: not an agent

        let found = find(&[saambha.clone(), other.clone(), dir.path().join("none")]).unwrap();

        assert_eq!(found.iter().map(|a| (a.definition.name.as_str(), a.repo.clone())).collect::<Vec<_>>(),
                   [("other-code", other), ("saambha-code", saambha)]);
    }

    #[test]
    fn mistakes_say_where() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        add(&a, "code", &agent("code"));
        add(&b, "code", &agent("code"));
        assert!(find(&[a.clone(), b]).unwrap_err().starts_with("two agents are named code"));

        add(&a, "misnamed", &agent("other"));
        assert!(find(std::slice::from_ref(&a)).unwrap_err().contains("its name is \"other\""));
    }
}
