//! Device names are stable across restarts. Device indices are not.
use std::path::Path;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use super::{Component, Page, Scope, Server, group, label, picker, switch};
use crate::ui::setup::{self, install};

pub(super) struct Voice {
    pub(super) server: Server,
    pub(super) section: std::rc::Weak<super::SettingsSection>,
}

impl Component for Voice {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, ()) {
        Page::Voice.build(|body| {
            let server = &self.server;
            let prefs = &server.services.preferences;
            let voice = prefs.voice();
            let enabled = group(body);
            enabled.append(&label("Desktop voice", "setting-name"));
            let toggle = switch("Voice", !voice.disabled);
            let services = server.services.clone();
            toggle.connect_active_notify(move |toggle| {
                services.preferences.update_voice(|v| v.disabled = !toggle.is_active());
                if !toggle.is_active() { services.speaker.stop(); }
            });
            enabled.append(&toggle);
            let input = group(body);
            let output = group(body);
            let model = group(body);
            let configured = &server.settings.piper_voice;
            let voices = voices(configured);
            let current = voice.model.as_ref().unwrap_or(configured);
            let name = |path: &Path| path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let pick = picker(&model, "Speaking voice", voices.iter().map(|p| name(p)).collect(), &name(current));
            let prefs = prefs.clone();
            pick.connect_selected_notify(glib::clone!(#[strong] prefs, move |pick| {
                let selected = super::value(pick);
                if let Some(path) = voices.iter().find(|p| name(p) == selected) {
                    prefs.update_voice(|v| v.model = Some(path.clone()));
                }
            }));
            if !install::speech_installed(&server.settings) {
                enabled.append(&label("To use the microphone and hear replies, install speech: it's built from source, so it needs a compiler. Run this in a terminal, then check again:", "setting-note"));
                enabled.append(&super::fitted(setup::speech_command(&server.settings)));
                let again = super::button("Check again");
                again.connect_clicked(move |_| {
                    if let Some(section) = self.section.upgrade() { section.show(); }
                });
                enabled.append(&again);
            }
            for (row, kind, title, current) in [(input, "sources", "Microphone", voice.microphone), (output, "sinks", "Speaker", voice.speaker)] {
                let list = server.runtime.spawn(async move {
                    tokio::process::Command::new("pactl").args(["--format=json", "list", kind]).output().await
                });
                let prefs = prefs.clone();
                scope.spawn(async move {
                    let mut choices = vec![(String::new(), "System default".to_string())];
                    if let Ok(Ok(out)) = list.await && out.status.success() {
                        choices.extend(devices(&out.stdout));
                    }
                    if !choices.iter().any(|(id, _)| *id == current) {
                        choices.push((current.clone(), format!("{current} (unavailable)")));
                    }
                    let selected = choices.iter().position(|(id, _)| *id == current).unwrap();
                    let pick = picker(&row, title, choices.iter().map(|(_, name)| name.clone()).collect(), &choices[selected].1);
                    pick.set_selected(selected as u32);
                    pick.connect_selected_notify(move |pick| {
                        if let Some((id, _)) = choices.get(pick.selected() as usize) {
                            prefs.update_voice(|v| if kind == "sources" { v.microphone.clone_from(id); } else { v.speaker.clone_from(id); });
                        }
                    });
                });
            }
        })
    }
}

fn devices(json: &[u8]) -> Vec<(String, String)> {
    let rows: Vec<serde_json::Value> = serde_json::from_slice(json).unwrap_or_default();
    rows.iter().filter_map(|row| {
        let name = row["name"].as_str()?;
        if name.ends_with(".monitor") { return None; }
        Some((name.into(), row["description"].as_str().unwrap_or(name).into()))
    }).collect()
}

fn voices(configured: &Path) -> Vec<std::path::PathBuf> {
    let mut voices = vec![configured.to_owned()];
    if let Some(dir) = configured.parent() && let Ok(files) = dir.read_dir() {
        for entry in files.flatten() {
            let model = entry.path();
            if model.extension().is_some_and(|ext| ext == "onnx") && model != configured && model.with_extension("onnx.json").is_file() {
                voices.push(model);
            }
        }
    }
    voices.sort();
    voices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_picker_skips_loopback_and_keeps_the_device_name() {
        let json = br#"[{"name":"sink.monitor"},{"name":"source.1","description":"Desk mic"}]"#;
        assert_eq!(devices(json), [("source.1".into(), "Desk mic".into())]);
    }
}
