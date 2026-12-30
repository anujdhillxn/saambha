use std::rc::Rc;

use gtk::prelude::*;
use serde_json::Value;

use super::{Component, Page, Scope, Server, entry, group, label};
use crate::agent::preferences::{advanced, advanced_value};

pub(super) struct Advanced {
    pub(super) server: Server,
}

impl Component for Advanced {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, ()) {
        Page::Advanced.build(|body| {
            let server = &self.server;
            let settings = &server.settings;
            let intro = group(body);
            intro.append(&label("Press Enter or leave a field to save. Restart Saambha to apply changes.", "setting-note"));
            let saved = match advanced(&settings.preferences_file) {
                Ok(values) => values,
                Err(why) => {
                    intro.append(&label(&why, "setting-note"));
                    return;
                }
            };
            for (key, title, active) in [
                ("skills_dir", "Skills directory", crate::settings::show_paths(&settings.skills_dir)),
                ("agent_timeout", "Agent timeout (seconds)", settings.agent_timeout.to_string()),
            ] {
                let text = saved.get(key).map(|value| match value {
                    Value::String(s) => s.clone(),
                    Value::Array(paths) => paths.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(":"),
                    value => value.to_string(),
                }).unwrap_or(active);
                let preferences = server.services.preferences.clone();
                let row = group(body);
                let entry = entry(&row, title, &text, move |text| {
                    let given = if key == "agent_timeout" { text.parse::<u64>().map_or(Value::Null, Value::from) } else { text.into() };
                    preferences.set_advanced(key, advanced_value(key, &given)?).map_err(|e| format!("Couldn’t save changes. {e}"))?;
                    Ok("Saved. Restart to apply.")
                });
                entry.add_css_class(&key.replace('_', "-"));
                if key == "skills_dir" {
                    row.insert_child_after(&label("Separate folders with colons: a skill in a later folder overrides one of the same name.", "setting-note"), Some(&entry));
                }
                scope.defer(move || entry.emit_activate());
            }
        })
    }
}
