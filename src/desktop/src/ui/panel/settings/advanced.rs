use std::cell::RefCell;

use gtk::glib;
use gtk::prelude::*;
use serde_json::Value;

use super::{Server, group, label};
use crate::agent::preferences::advanced;

pub(super) fn show(server: &Server, body: &gtk::Box) {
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
        ("skills_dir", "Skills directory", settings.skills_dir.display().to_string()),
        ("agent_timeout", "Agent timeout (seconds)", settings.agent_timeout.to_string()),
        ("ollama_context", "Ollama context (tokens)", settings.ollama_context.to_string()),
        ("claude_models", "Claude models", settings.claude_models.clone()),
        ("codex_models", "Codex models", settings.codex_models.clone()),
    ] {
        let row = group(body);
        row.append(&label(title, "setting-name"));
        let text = saved.get(key).map(|value| match value {
            Value::String(s) => s.clone(),
            value => value.to_string(),
        }).unwrap_or(active);
        let entry = gtk::Entry::builder().text(&text).hexpand(true).build();
        entry.add_css_class(&key.replace('_', "-"));
        entry.update_property(&[gtk::accessible::Property::Label(title)]);
        row.append(&entry);
        if key.ends_with("_models") {
            row.append(&label("Separate model names with commas.", "setting-note"));
        }
        let status = label("", "setting-note");
        status.set_visible(false);
        row.append(&status);
        let last = RefCell::new(text);
        let preferences = server.services.preferences.clone();
        entry.connect_activate(glib::clone!(#[weak] status, move |entry| {
            let text = entry.text();
            let text = text.trim();
            if text == *last.borrow() {
                status.set_visible(false);
                return;
            }
            let result = parse(key, text).and_then(|value| {
                preferences.set_advanced(key, value).map_err(|e| format!("Couldn’t save changes. {e}"))
            });
            match result {
                Ok(()) => {
                    last.replace(text.into());
                    status.set_text("Saved. Restart to apply.");
                }
                Err(why) => status.set_text(&why),
            }
            status.set_visible(true);
        }));
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(glib::clone!(#[weak] entry, move |_| entry.emit_activate()));
        entry.add_controller(focus);
    }
}

fn parse(key: &str, text: &str) -> Result<Value, String> {
    match key {
        "agent_timeout" | "ollama_context" => text.parse::<u64>().ok().filter(|n| *n > 0)
            .map(Value::from).ok_or_else(|| "Enter a whole number greater than zero.".into()),
        "skills_dir" if !text.starts_with('/') && !text.starts_with("~/") =>
            Err("Enter an absolute path or a path starting with ~/.".into()),
        "claude_models" | "codex_models" if text.split(',').any(|name| name.trim().is_empty()) =>
            Err("Enter a model name between each comma.".into()),
        _ => Ok(Value::from(text)),
    }
}
