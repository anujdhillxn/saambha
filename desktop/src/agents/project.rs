//! A project's areas, from <root>/.saambha/project.toml: each a name and the paths (relative to the
//! root) it's made of, and at most one area that is "rest", everything no other area names. Agents
//! say which areas they see; what's in the others is kept from them.
//!
//! [areas]
//! specs = ["specs"]
//! tests = ["tests"]
//! fakes = ["desktop/tests/fakes"]
//! code = "rest"

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, PartialEq)]
pub struct Project {
    pub root: PathBuf,
    /// The named areas and their paths.
    areas: BTreeMap<String, Vec<String>>,
    /// The area that's everything else, if any.
    rest: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    areas: BTreeMap<String, Paths>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Paths {
    Listed(Vec<String>),
    Rest(String),
}

impl Project {
    pub fn load(root: &Path) -> Result<Project, String> {
        let file = root.join(".saambha/project.toml");
        let text = std::fs::read_to_string(&file).map_err(|e| format!("can't read {}: {e}", file.display()))?;
        Project::parse(root, &text).map_err(|why| format!("{}: {why}", file.display()))
    }

    pub fn parse(root: &Path, text: &str) -> Result<Project, String> {
        let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
        let (mut areas, mut rest) = (BTreeMap::new(), None);
        for (name, paths) in file.areas {
            match paths {
                Paths::Rest(word) if word == "rest" => {
                    if let Some(other) = rest.replace(name.clone()) {
                        return Err(format!("both {other} and {name} are \"rest\""));
                    }
                }
                Paths::Rest(word) => return Err(format!("{name} is {word:?}: an area is a list of paths, or \"rest\"")),
                Paths::Listed(paths) => {
                    if let Some(bad) = paths.iter().find(|p| p.is_empty() || p.starts_with('/') || p.split('/').any(|part| part == "..")) {
                        return Err(format!("{name}'s path {bad:?} isn't one in the project"));
                    }
                    areas.insert(name, paths.iter().map(|p| p.trim_end_matches('/').to_string()).collect());
                }
            }
        }
        Ok(Project { root: root.to_path_buf(), areas, rest })
    }

    /// Every area's name.
    pub fn areas(&self) -> Vec<String> {
        self.areas.keys().chain(&self.rest).cloned().collect()
    }

    /// The paths of the named areas among [names] (not "rest", which isn't a path).
    pub fn paths(&self, names: &[String]) -> Vec<String> {
        names.iter().filter_map(|name| self.areas.get(name)).flatten().cloned().collect()
    }

    /// The git pathspecs covering the areas [names] (each must be one of the project's), and nothing else.
    pub fn pathspecs(&self, names: &[String]) -> Result<Vec<String>, String> {
        if let Some(unknown) = names.iter().find(|n| !self.areas.contains_key(*n) && self.rest.as_ref() != Some(n)) {
            return Err(format!("the project has no area {unknown:?}"));
        }
        Ok(if self.rest.as_ref().is_some_and(|rest| names.contains(rest)) {
            // Everything but the named areas left out.
            let left_out = self.areas.keys().filter(|name| !names.contains(name)).flat_map(|name| &self.areas[name]);
            std::iter::once(":/".to_string()).chain(left_out.map(|path| format!(":(top,exclude){path}"))).collect()
        } else {
            self.paths(names).iter().map(|path| format!(":(top){path}")).collect()
        })
    }

    /// The pathspecs covering every area but [names]: what an agent that sees [names] is kept from.
    pub fn hidden(&self, names: &[String]) -> Result<Vec<String>, String> {
        self.pathspecs(names)?;
        let others: Vec<String> = self.areas().into_iter().filter(|name| !names.contains(name)).collect();
        self.pathspecs(&others)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const SAAMBHA: &str = "[areas]\nspecs = [\"specs\"]\ntests = [\"tests\"]\nfakes = [\"desktop/tests/fakes/\"]\ncode = \"rest\"\n";

    fn project() -> Project {
        Project::parse(Path::new("/repo"), SAAMBHA).unwrap()
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn named_areas_are_their_paths() {
        assert_eq!(project().pathspecs(&names(&["tests", "specs"])).unwrap(), [":(top)tests", ":(top)specs"]);
    }

    #[test]
    fn rest_is_everything_but_the_named_areas_left_out() {
        assert_eq!(project().pathspecs(&names(&["code", "fakes"])).unwrap(), [":/", ":(top,exclude)specs", ":(top,exclude)tests"]);
    }

    #[test]
    fn hidden_is_every_other_area() {
        let p = project();

        assert_eq!(p.hidden(&names(&["code", "fakes", "specs"])).unwrap(), [":(top)tests"]);
        assert_eq!(p.hidden(&names(&["tests", "fakes", "specs"])).unwrap(), [":/", ":(top,exclude)desktop/tests/fakes", ":(top,exclude)specs", ":(top,exclude)tests"]);
    }

    #[test]
    fn mistakes_say_what_is_wrong() {
        let root = Path::new("/repo");
        for (text, why) in [
            ("[areas]\na = \"rest\"\nb = \"rest\"\n", "both a and b are \"rest\""),
            ("[areas]\na = \"all\"\n", "a is \"all\""),
            ("[areas]\na = [\"../out\"]\n", "isn't one in the project"),
            ("[areas]\na = [\"/etc\"]\n", "isn't one in the project"),
            ("[zones]\na = [\"x\"]\n", "zones"),
        ] {
            assert!(Project::parse(root, text).unwrap_err().contains(why), "{text}: {:?}", Project::parse(root, text));
        }
        assert!(project().pathspecs(&names(&["docs"])).unwrap_err().contains("no area \"docs\""));
    }

    #[test]
    fn saambhas_own_project_file_is_valid() {
        let root = crate::settings::root().parent().unwrap().to_path_buf();

        let saambha = Project::load(&root).unwrap();

        assert_eq!(saambha.hidden(&names(&["code", "fakes", "specs"])).unwrap(), [":(top)tests"]);
    }
}
