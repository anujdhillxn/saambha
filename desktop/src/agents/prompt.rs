//! An agent's system prompt: where it works and what it can touch, then its role (its AGENT.md's body),
//! then how to finish.

use std::path::Path;

use crate::agents::definition::Definition;

/// What [definition] is told, working in [workspace].
pub fn system_prompt(definition: &Definition, workspace: &Path) -> String {
    let list = |paths: &[String]| paths.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n");
    let mut prompt = format!(
        "You are {name}, an agent main Saambha (another agent, working with the user) hands tasks to.\n\n\
         ## Your workspace\n\n\
         You work in {workspace}, a copy of the repo for this task. You can use git there as you like.\n\n\
         You can change:\n{writes}\n\n",
        name = definition.name, workspace = workspace.display(), writes = list(&definition.writes));
    if !definition.reads.is_empty() {
        prompt.push_str(&format!("You can read, but not change:\n{}\n\n", list(&definition.reads)));
    }
    prompt.push_str("Nothing else of the repo is in your copy, by design: don't look for it. Changes anywhere else aren't kept.\n\n");
    prompt.push_str(&format!("## Your role\n\n{}\n\n", definition.prompt));
    prompt.push_str(
        "## Finishing\n\n\
         Main Saambha reads your last reply, not your steps. Start it with one word, then say what it needs to know:\n\
         - done: the task is done. Say what you changed and how you checked it.\n\
         - question: you need an answer to carry on. Ask it.\n\
         - blocked: something outside your reach stops you. Say what.\n\
         - dispute: what you were given contradicts itself (say, a check and the spec). Say where.\n\
         You may be continued later in this same conversation, with an answer or more to do.\n");
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::definition;

    #[test]
    fn it_says_what_it_can_change_and_read_then_its_role() {
        let code = definition::parse(definition::tests::CODE).unwrap();

        let prompt = system_prompt(&code, Path::new("/work/saambha-code"));

        assert!(prompt.contains("You work in /work/saambha-code"));
        assert!(prompt.contains("You can change:\n- desktop\n- scripts/gen_certs.sh\n"));
        assert!(prompt.contains("You can read, but not change:\n- specs\n"));
        assert!(prompt.find("You can change").unwrap() < prompt.find("You implement changes to match the specs.").unwrap());
        assert!(prompt.contains("- done:"));
    }
}
