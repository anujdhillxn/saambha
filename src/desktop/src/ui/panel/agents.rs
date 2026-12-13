//! The sidebar's Agents section: the harness, model and effort new conversations start from, which
//! picking saves at once, and the agents main Saambha can hand tasks to, with what their AGENT.md gives
//! them, read afresh each time it opens.

use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use crate::agents::Agent;
use crate::ui::panel::widgets::{clear, fitted};
use crate::ui::server::Server;
use crate::ui::theme;

pub(super) struct AgentsSection {
    server: Server,
    /// Scrolled in the sidebar under its header.
    pub(super) root: gtk::ScrolledWindow,
    defaults: gtk::Box,
    agents: gtk::Box,
}

impl AgentsSection {
    pub(super) fn new(server: Server) -> Rc<Self> {
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["agents-section"]).spacing(theme::SPACE_M).build();
        let defaults = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_S).build();
        let agents = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_M).build();
        content.append(&heading("Defaults for new conversations"));
        content.append(&defaults);
        content.append(&heading("Agents"));
        content.append(&agents);
        // External: what it holds never widens the sidebar, whatever the agents' files say.
        let root = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::External).vexpand(true).child(&content).build();
        Rc::new(AgentsSection { server, root, defaults, agents })
    }

    /// Shows the defaults and the agents as they are now.
    pub(super) fn show(self: &Rc<Self>) {
        self.show_defaults();
        let section = self.clone();
        glib::spawn_future_local(async move {
            let agents = section.server.agents().await;
            clear(&section.agents);
            match agents {
                Ok(agents) if agents.is_empty() => section.agents.append(&gtk::Label::builder().label("No agents").css_classes(["empty"]).build()),
                Ok(agents) => {
                    for (agent, model) in &agents {
                        section.agents.append(&entry(agent, model));
                    }
                }
                Err(why) => section.agents.append(&wrapped(&why, "empty")),
            }
        });
    }

    /// A picker each for the default harness, its model and its effort.
    fn show_defaults(self: &Rc<Self>) {
        let section = self.clone();
        glib::spawn_future_local(async move {
            let (defaults, models, efforts) = section.server.defaults().await;
            let harnesses: Vec<String> = section.server.harness().1.into_iter().map(String::from).collect();
            // A harness whose models can't be listed offers only the one it has.
            let models = if models.is_empty() { vec![defaults.model.clone()] } else { models };
            let efforts: Vec<String> = efforts.iter().map(|e| e.to_string()).collect();
            clear(&section.defaults);
            type Pick = fn(&Rc<AgentsSection>, String);
            let pickers: [(&str, Vec<String>, String, Pick); 3] = [
                ("Harness", harnesses, defaults.harness, |section, harness| {
                    section.server.set_default_harness(&harness);
                    section.show_defaults(); // its model and efforts
                }),
                ("Model", models, defaults.model, |section, model| {
                    let section = section.clone();
                    glib::spawn_future_local(async move { section.server.set_default_model(&model).await });
                }),
                ("Effort", efforts, defaults.effort, |section, effort| section.server.set_default_effort(&effort)),
            ];
            for (name, options, current, pick) in pickers {
                let strings: Vec<&str> = options.iter().map(String::as_str).collect();
                let picker = gtk::DropDown::from_strings(&strings);
                picker.set_factory(Some(&shortened()));
                picker.set_selected(options.iter().position(|o| *o == current).unwrap_or(0) as u32);
                picker.set_sensitive(options.len() > 1);
                picker.set_hexpand(true);
                picker.update_property(&[gtk::accessible::Property::Label(name)]);
                picker.connect_selected_notify(glib::clone!(#[weak] section, move |picker| {
                    if let Some(option) = options.get(picker.selected() as usize) {
                        pick(&section, option.clone());
                    }
                }));
                let row = gtk::Box::builder().spacing(theme::GAP).build();
                row.append(&gtk::Label::builder().label(name).css_classes(["agent-key"]).xalign(0.0).build());
                row.append(&picker);
                section.defaults.append(&row);
            }
        });
    }
}

fn heading(text: &str) -> gtk::Label {
    wrapped(text, "agents-heading")
}

/// Shows a picker's choices cut short to its width, so a long model name doesn't widen it.
fn shortened() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let label = fitted(gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
        item.downcast_ref::<gtk::ListItem>().expect("a list item").set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
        let text = item.item().and_downcast::<gtk::StringObject>().map(|s| s.string()).unwrap_or_default();
        item.child().and_downcast::<gtk::Label>().expect("its label").set_label(&text);
    });
    factory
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
