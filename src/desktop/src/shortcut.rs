//! The voice shortcut: a key combination the desktop runs `saambha listen` on, which Saambha binds
//! itself (GNOME's custom keybindings, COSMIC's custom shortcuts), so no one has to set it up by hand.
//! Combinations are GTK accelerators, like `<Super>c`.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Bound on a fresh setup.
pub const DEFAULT: &str = "<Super>c";

const GNOME_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const GNOME_LIST: &str = "custom-keybindings";
const GNOME_BASE: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/";
const NAME: &str = "Saambha";

/// A desktop whose shortcuts Saambha knows how to set.
#[derive(Debug, Clone, PartialEq)]
pub enum Desktop {
    Gnome,
    /// COSMIC, with its custom shortcuts file.
    Cosmic(PathBuf),
}

impl Desktop {
    /// The desktop [current] names (XDG_CURRENT_DESKTOP), its config under [config].
    pub fn of(current: &str, config: &Path) -> Option<Desktop> {
        let names: Vec<String> = current.split(':').map(str::to_lowercase).collect();
        if names.iter().any(|n| n == "cosmic") {
            Some(Desktop::Cosmic(config.join("cosmic/com.system76.CosmicSettings.Shortcuts/v1/custom")))
        } else if names.iter().any(|n| n == "gnome" || n == "ubuntu" || n == "pop") {
            Some(Desktop::Gnome)
        } else {
            None
        }
    }

    /// This session's.
    pub fn here() -> Option<Desktop> {
        let current = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
        Desktop::of(&current, &config)
    }

    /// The combination Saambha is bound to now, if it is.
    pub fn current(&self) -> Option<String> {
        match self {
            Desktop::Gnome => {
                let mine = gnome_mine()?;
                let binding = gsettings(&["get", &gnome_schema(&mine), "binding"])?;
                Some(unquote(&binding)).filter(|b| !b.is_empty())
            }
            Desktop::Cosmic(file) => cosmic_current(&std::fs::read_to_string(file).ok()?),
        }
    }

    /// Binds [accel] to [command], in place of any binding Saambha had.
    pub fn bind(&self, accel: &str, command: &str) -> Result<(), String> {
        let failed = || format!("Couldn't set the shortcut {}.", label(accel));
        match self {
            Desktop::Gnome => {
                let paths = gnome_paths(&gsettings(&["get", GNOME_SCHEMA, GNOME_LIST]).unwrap_or_default());
                let mine = gnome_mine().unwrap_or_else(|| format!("{GNOME_BASE}saambha/"));
                let schema = gnome_schema(&mine);
                for (key, value) in [("name", NAME), ("command", command), ("binding", accel)] {
                    gsettings(&["set", &schema, key, value]).ok_or_else(failed)?;
                }
                if !paths.contains(&mine) {
                    let list = gnome_list(&paths.iter().cloned().chain([mine]).collect::<Vec<_>>());
                    gsettings(&["set", GNOME_SCHEMA, GNOME_LIST, &list]).ok_or_else(failed)?;
                }
                Ok(())
            }
            Desktop::Cosmic(file) => {
                let old = std::fs::read_to_string(file).unwrap_or_default();
                let new = cosmic_with(&old, accel, command).ok_or_else(failed)?;
                std::fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).map_err(|_| failed())?;
                std::fs::write(file, new).map_err(|_| failed())
            }
        }
    }
}

/// [accel] as people write it: `<Super>c` is Super+C.
pub fn label(accel: &str) -> String {
    let (mods, key) = split(accel);
    let mut chars = key.chars();
    let key: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
    mods.into_iter().chain([key]).collect::<Vec<_>>().join("+")
}

/// The modifiers (Super, Ctrl, Alt, Shift) and key of [accel].
fn split(accel: &str) -> (Vec<String>, String) {
    let mut mods = Vec::new();
    let mut rest = accel;
    while let Some(open) = rest.strip_prefix('<') {
        let Some((name, after)) = open.split_once('>') else { break };
        mods.push(match name.to_lowercase().as_str() {
            "control" | "ctrl" | "primary" => "Ctrl".to_string(),
            "super" | "meta" => "Super".into(),
            "alt" | "mod1" => "Alt".into(),
            "shift" => "Shift".into(),
            other => other.to_string(),
        });
        rest = after;
    }
    (mods, rest.to_string())
}

fn gsettings(args: &[&str]) -> Option<String> {
    let out = Command::new("gsettings").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn gnome_schema(path: &str) -> String {
    format!("{GNOME_SCHEMA}.custom-keybinding:{path}")
}

/// The GNOME custom keybinding that's Saambha's: named so, or running it.
fn gnome_mine() -> Option<String> {
    let paths = gnome_paths(&gsettings(&["get", GNOME_SCHEMA, GNOME_LIST])?);
    paths.into_iter().find(|path| {
        let schema = gnome_schema(path);
        gsettings(&["get", &schema, "name"]).is_some_and(|n| unquote(&n) == NAME)
            || gsettings(&["get", &schema, "command"]).is_some_and(|c| unquote(&c).contains("saambha"))
    })
}

fn unquote(value: &str) -> String {
    value.trim().trim_matches('\'').to_string()
}

/// The paths in a gsettings list, like `['/a/', '/b/']` or `@as []`.
fn gnome_paths(list: &str) -> Vec<String> {
    list.trim_start_matches("@as").trim().trim_start_matches('[').trim_end_matches(']')
        .split(',').map(unquote).filter(|p| !p.is_empty()).collect()
}

fn gnome_list(paths: &[String]) -> String {
    format!("[{}]", paths.iter().map(|p| format!("'{p}'")).collect::<Vec<_>>().join(", "))
}

/// COSMIC's line for Saambha's shortcut, if there is one, as an accelerator.
fn cosmic_current(file: &str) -> Option<String> {
    let line = file.lines().find(|line| line.contains("Spawn(") && line.contains("saambha"))?;
    let mods = line.split_once("modifiers: [")?.1.split_once(']')?.0;
    let key = line.split_once("key: \"")?.1.split_once('"')?.0;
    let mods: String = mods.split(',').map(str::trim).filter(|m| !m.is_empty()).map(|m| format!("<{m}>")).collect();
    Some(format!("{mods}{key}"))
}

/// COSMIC's custom shortcuts [file] with Saambha's bound to [accel] running [command], and none other.
fn cosmic_with(file: &str, accel: &str, command: &str) -> Option<String> {
    let (mods, key) = split(accel);
    let line = format!("    (modifiers: [{}], key: \"{}\"): Spawn(\"{}\"),", mods.join(", "), key.to_lowercase(), command.replace('"', "\\\""));
    let kept: Vec<&str> = file.lines().filter(|l| !(l.contains("Spawn(") && l.contains("saambha"))).collect();
    let body = kept.join("\n");
    let body = body.trim();
    if body.is_empty() {
        return Some(format!("{{\n{line}\n}}\n"));
    }
    let close = body.rfind('}')?;
    Some(format!("{}\n{line}\n}}\n", body[..close].trim_end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_desktop_from_the_session() {
        let config = Path::new("/home/u/.config");
        assert_eq!(Desktop::of("ubuntu:GNOME", config), Some(Desktop::Gnome));
        assert_eq!(Desktop::of("COSMIC", config),
                   Some(Desktop::Cosmic(config.join("cosmic/com.system76.CosmicSettings.Shortcuts/v1/custom"))));
        assert_eq!(Desktop::of("KDE", config), None);
    }

    #[test]
    fn labels_accelerators_as_people_write_them() {
        assert_eq!(label("<Super>c"), "Super+C");
        assert_eq!(label("<Control><Alt>space"), "Ctrl+Alt+Space");
    }

    #[test]
    fn reads_and_writes_gnome_lists() {
        assert_eq!(gnome_paths("@as []"), Vec::<String>::new());
        let paths = gnome_paths("['/a/custom1/', '/a/lock/']");
        assert_eq!(paths, ["/a/custom1/", "/a/lock/"]);
        assert_eq!(gnome_list(&paths), "['/a/custom1/', '/a/lock/']");
    }

    #[test]
    fn replaces_saambhas_cosmic_shortcut_and_keeps_the_rest() {
        let file = "{\n    (modifiers: [Super], key: \"c\"): Spawn(\"/x/scripts/saambha-trigger.sh\"),\n    (modifiers: [Super], key: \"t\"): Spawn(\"cosmic-term\"),\n}\n";
        assert_eq!(cosmic_current(file).as_deref(), Some("<Super>c"));
        let new = cosmic_with(file, "<Control><Alt>v", "/bin/saambha listen").unwrap();
        assert_eq!(new, "{\n    (modifiers: [Super], key: \"t\"): Spawn(\"cosmic-term\"),\n    (modifiers: [Ctrl, Alt], key: \"v\"): Spawn(\"/bin/saambha listen\"),\n}\n");
        assert_eq!(cosmic_current(&new).as_deref(), Some("<Ctrl><Alt>v"));
    }

    #[test]
    fn starts_a_cosmic_shortcuts_file() {
        assert_eq!(cosmic_with("", "<Super>c", "saambha listen").unwrap(),
                   "{\n    (modifiers: [Super], key: \"c\"): Spawn(\"saambha listen\"),\n}\n");
    }
}
