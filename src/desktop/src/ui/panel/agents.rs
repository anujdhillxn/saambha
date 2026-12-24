//! The sidebar's Agents section: the agents main Saambha can hand tasks to, with what their AGENT.md
//! gives them, read afresh each time it opens.

use std::rc::Rc;
use std::time::Duration;

use super::{Component, Scope};
use gtk::prelude::*;

use crate::agents::Agent;
use crate::ui::panel::widgets::fitted;
use crate::ui::server::Server;
use crate::ui::theme;

pub(super) struct Agents(pub Server);

impl Component for Agents {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, ()) {
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["agents-section"]).spacing(theme::SPACE_M).build();
        content.append(&wrapped("Agents", "agents-heading"));
        let entries = content.clone();
        scope.spawn(async move {
            match self.0.agents().await {
                Ok(agents) if agents.is_empty() => entries.append(&gtk::Label::builder().label("No agents").css_classes(["empty"]).build()),
                Ok(agents) => {
                    for (agent, model) in &agents {
                        entries.append(&entry(agent, model));
                    }
                }
                Err(why) => entries.append(&wrapped(&why, "empty")),
            }
        });
        (content.upcast(), ())
    }
}

fn wrapped(text: &str, class: &str) -> gtk::Label {
    fitted(gtk::Label::builder().label(text).css_classes([class]).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build())
}

/// [agent]'s entry: its name, description and repo, then its settings.
fn entry(agent: &Agent, model: &str) -> gtk::Box {
    let entry = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["agent"]).spacing(theme::SPACE_XXS).build();
    entry.update_property(&[gtk::accessible::Property::Label(&agent.definition.name)]);
    entry.append(&wrapped(&agent.definition.name, "agent-name"));
    entry.append(&wrapped(&agent.definition.description, "agent-about"));
    entry.append(&wrapped(&agent.repo.display().to_string(), "agent-repo"));
    for (key, value) in settings(agent, model) {
        entry.append(&wrapped(&format!("{key}: {value}"), "agent-setting"));
    }
    entry
}

/// What [agent]'s AGENT.md gives it, by name, [model] being the one it runs.
fn settings(agent: &Agent, model: &str) -> Vec<(&'static str, String)> {
    let definition = &agent.definition;
    let listed = |items: &[String]| if items.is_empty() { "none".to_string() } else { items.join(", ") };
    let limit = |limit: Option<String>| limit.unwrap_or_else(|| "no limit".into());
    vec![
        ("Harness", definition.harness.clone()),
        ("Model", model.to_string()),
        ("Network", if definition.network { "on" } else { "off" }.into()),
        ("CPUs", limit(definition.limits.cpus.map(|cpus| cpus.to_string()))),
        ("Memory", limit(definition.limits.memory_mb.map(memory))),
        ("Time", limit(definition.time.map(time))),
        ("Tools", listed(&definition.tools)),
        ("Credentials", listed(&definition.credentials)),
        ("Writes", listed(&definition.writes)),
        ("Reads", listed(&definition.reads)),
    ]
}

/// As AGENT.md would put it: "8G", "512M".
fn memory(mb: u64) -> String {
    if mb.is_multiple_of(1024) { format!("{}G", mb / 1024) } else { format!("{mb}M") }
}

/// As AGENT.md would put it: "2h", "30m", "90s".
fn time(time: Duration) -> String {
    let seconds = time.as_secs();
    match seconds {
        s if s.is_multiple_of(3600) => format!("{}h", s / 3600),
        s if s.is_multiple_of(60) => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::definition::{parse, tests::CODE};

    // AGENT-7
    #[test]
    fn an_agents_settings_are_shown_as_its_agent_md_gives_them() {
        let agent = Agent { repo: "/repos/saambha".into(), definition: parse(CODE).unwrap() };

        assert_eq!(settings(&agent, "opus"), [
            ("Harness", "claude".to_string()), ("Model", "opus".into()), ("Network", "on".into()), ("CPUs", "4".into()),
            ("Memory", "8G".into()), ("Time", "2h".into()), ("Tools", "Read, Edit, Bash".into()), ("Credentials", "claude".into()),
            ("Writes", "desktop, scripts/gen_certs.sh".into()), ("Reads", "specs".into()),
        ]);
    }

    // AGENT-7
    #[test]
    fn what_an_agent_isnt_given_reads_as_such() {
        let least = parse("---\nname: n\ndescription: d\nharness: claude\nwrites: src\nmemory: 512M\ntime: 90m\n---\n").unwrap();
        let agent = Agent { repo: "/repos/other".into(), definition: least };

        let shown = settings(&agent, "sonnet");

        assert_eq!(&shown[2..8], [("Network", "off".to_string()), ("CPUs", "no limit".into()), ("Memory", "512M".into()),
                                  ("Time", "90m".into()), ("Tools", "none".into()), ("Credentials", "none".into())]);
        assert_eq!(time(Duration::from_secs(45)), "45s");
    }
}
