//! The skills, listed in the system prompt by name and when to use them; the model reads a skill's
//! SKILL.md when it needs it.

use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub location: PathBuf,
}

/// Each <dir>/<skill>/SKILL.md with a name and description in its frontmatter, by name.
pub fn find(dir: &Path) -> Vec<Skill> {
    let mut skills: Vec<Skill> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .map(|entry| entry.path().join("SKILL.md"))
        .filter_map(|location| {
            let text = std::fs::read_to_string(&location).ok()?;
            let (name, description) = frontmatter(&text)?;
            Some(Skill { name, description, location })
        })
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

/// The name and description between the --- lines that start [text].
fn frontmatter(text: &str) -> Option<(String, String)> {
    let mut lines = text.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let (mut name, mut description) = (None, None);
    for line in lines.take_while(|line| line.trim() != "---") {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value).to_string();
        match key.trim() {
            "name" => name = Some(value),
            "description" => description = Some(value),
            _ => {}
        }
    }
    Some((name.filter(|n| !n.is_empty())?, description.filter(|d| !d.is_empty())?))
}

/// The system prompt's list of [skills].
pub fn prompt(skills: &[Skill]) -> String {
    let listed: String = skills.iter().map(|skill| format!(
        "  <skill>\n    <name>{}</name>\n    <description>{}</description>\n    <location>{}</location>\n  </skill>\n",
        escape(&skill.name), escape(&skill.description), escape(&skill.location.to_string_lossy()),
    )).collect();
    format!("<skills>
The following skills provide specialized instructions for specific tasks.
Use the read tool to load a skill's file when the task matches its description.
When a skill file references a relative path, resolve it against the skill directory (the folder of its SKILL.md) and use that absolute path in tool commands.

<available_skills>
{listed}</available_skills>
</skills>")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> PathBuf {
        crate::server::settings::root().join("tests/fixtures/skills")
    }

    #[test]
    fn each_skill_by_name_with_when_to_use_it() {
        let skills = find(&fixtures());

        assert_eq!(skills, [
            Skill { name: "alarms".into(), description: "Set alarms and reminders. Use when the user asks to be reminded.".into(),
                    location: fixtures().join("alarms/SKILL.md") },
            Skill { name: "spotify".into(), description: "Play music on Spotify. Use whenever the user asks for music.".into(),
                    location: fixtures().join("spotify/SKILL.md") },
        ]);
    }

    #[test]
    fn a_folder_without_a_described_skill_isnt_one() {
        let dir = tempfile::tempdir().unwrap();
        for (folder, text) in [("notes", None), ("nameless", Some("---\ndescription: d\n---\n")), ("plain", Some("# Just text\n")),
                               ("quoted", Some("---\nname: \"quoted\"\ndescription: \"Says: hi\"\n---\nbody"))] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
            if let Some(text) = text {
                std::fs::write(dir.path().join(folder).join("SKILL.md"), text).unwrap();
            }
        }

        let skills = find(dir.path());

        assert_eq!(skills.iter().map(|s| (s.name.as_str(), s.description.as_str())).collect::<Vec<_>>(), [("quoted", "Says: hi")]);
    }

    #[test]
    fn no_skills_folder_is_no_skills() {
        assert_eq!(find(Path::new("/nowhere")), []);
    }

    #[test]
    fn the_prompt_lists_them_escaped() {
        let prompt = prompt(&[Skill { name: "music".into(), description: "Plays <songs> & \"albums\"".into(), location: "/s/music/SKILL.md".into() }]);

        assert!(prompt.starts_with("<skills>\n") && prompt.ends_with("</available_skills>\n</skills>"), "{prompt}");
        assert!(prompt.contains("    <name>music</name>\n    <description>Plays &lt;songs&gt; &amp; &quot;albums&quot;</description>\n    <location>/s/music/SKILL.md</location>"));
    }
}
