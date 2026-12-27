use std::rc::Rc;

use gtk::prelude::*;
use serde_json::Value;

use super::{Component, Page, Scope, Server, entry, group, label};
use crate::agent::preferences::advanced;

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
                    preferences.set_advanced(key, parse(key, text)?).map_err(|e| format!("Couldn’t save changes. {e}"))?;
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

fn parse(key: &str, text: &str) -> Result<Value, String> {
    match key {
        "agent_timeout" => text.parse::<u64>().ok().filter(|n| *n > 0)
            .map(Value::from).ok_or_else(|| "Enter a whole number greater than zero.".into()),
        "skills_dir" => {
            let paths: Vec<&str> = text.split(':').collect();
            if paths.iter().any(|path| !path.starts_with('/') && !path.starts_with("~/")) {
                return Err("Enter absolute paths or paths starting with ~/, separated by colons.".into());
            }
            Ok(match paths[..] {
                [path] => Value::from(path),
                _ => Value::from(paths),
            })
        }
        _ => Ok(Value::from(text)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // SKILL-1
    #[test]
    fn skills_folders_are_colon_separated_paths() {
        assert_eq!(parse("skills_dir", "~/skills"), Ok(Value::from("~/skills")));
        assert_eq!(parse("skills_dir", "~/skills:/opt/shared"), Ok(serde_json::json!(["~/skills", "/opt/shared"])));
        assert!(parse("skills_dir", "~/skills:relative").is_err());
        assert!(parse("skills_dir", "~/skills:").is_err());
    }
}
