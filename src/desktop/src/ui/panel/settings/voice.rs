//! Device names are stable across restarts. Device indices are not.
use std::path::Path;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use super::{Component, Page, Scope, Server, entry, group, label, picker, switch};
use crate::agent::preferences;
use crate::ui::setup::{self, install};

pub(super) struct Voice {
    pub(super) server: Server,
    pub(super) section: std::rc::Weak<super::SettingsSection>,
}

impl Component for Voice {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, ()) {
        Page::Voice.build(|body| {
            let server = &self.server;
            let voice = server.voice();
            let enabled = group(body);
            enabled.append(&label("Desktop voice", "setting-name"));
            let toggle = switch("Voice", !voice.disabled);
            toggle.connect_active_notify(glib::clone!(#[strong] server, move |toggle| {
                server.update_voice(|v| v.disabled = !toggle.is_active());
                if !toggle.is_active() { server.stop_speech(); }
            }));
            enabled.append(&toggle);
            if server.here().is_none() {
                return elsewhere(body, server, voice);
            }
            let input = group(body);
            let output = group(body);
            let model = group(body);
            let configured = &server.settings.piper_voice;
            let voices = voices(configured);
            let current = voice.model.as_ref().unwrap_or(configured);
            let name = |path: &Path| path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let pick = picker(&model, "Speaking voice", voices.iter().map(|p| name(p)).collect(), &name(current));
            pick.connect_selected_notify(glib::clone!(#[strong] server, move |pick| {
                let selected = super::value(pick);
                if let Some(path) = voices.iter().find(|p| name(p) == selected) {
                    server.update_voice(|v| v.model = Some(path.clone()));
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
                let server = server.clone();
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
                            server.update_voice(|v| if kind == "sources" { v.microphone.clone_from(id); } else { v.speaker.clone_from(id); });
                        }
                    });
                });
            }
        })
    }
}

/// The devices and voices of a machine Saambha runs on that isn't this one can only be named.
fn elsewhere(body: &gtk::Box, server: &Server, voice: preferences::Voice) {
    let named = |title: &str, now: &str, unset: &str, set: fn(&mut preferences::Voice, &str)| {
        let row = group(body);
        let entry = entry(&row, title, now, glib::clone!(#[strong] server, move |text| {
            server.update_voice(|voice| set(voice, text));
            Ok("")
        }));
        entry.set_placeholder_text(Some(unset));
    };
    named("Microphone", &voice.microphone, "System default", |voice, name| voice.microphone = name.into());
    named("Speaker", &voice.speaker, "System default", |voice, name| voice.speaker = name.into());
    let model = voice.model.as_ref().map(|path| path.display().to_string()).unwrap_or_default();
    named("Speaking voice", &model, server.setting("piper_voice").as_str().unwrap_or_default(), |voice, path| voice.model = (!path.is_empty()).then(|| path.into()));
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
