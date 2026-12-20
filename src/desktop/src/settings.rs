//! Settings: every tunable value and external endpoint, in one place.
//!
//! Advanced preferences use these field names. Command-line and environment overrides are temporary.

use std::path::{Path, PathBuf};

/// The app's folder (src/desktop/): its certificates, approved devices and log live here.
pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The repo the app's folder [root] is in, two folders up.
pub fn repo(root: &Path) -> PathBuf {
    root.ancestors().nth(2).expect("the repo").to_path_buf()
}

/// Clear the variables set by this run before restarting with fresh flags.
pub static OWN_VARS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// SAAMBHA_<NAME>s and their values.
pub type Overrides = Vec<(String, String)>;

/// Flags win over inherited variables, which win over renderer defaults.
pub fn set_vars(overrides: Overrides, defaults: Overrides, is_set: impl Fn(&str) -> bool, mut set: impl FnMut(&str, &str)) -> Vec<String> {
    let mut own = Vec::new();
    for (name, value) in overrides {
        set(&name, &value);
        own.push(name);
    }
    for (name, value) in defaults {
        if !is_set(&name) && !own.contains(&name) {
            set(&name, &value);
            own.push(name);
        }
    }
    own
}

/// Settings given on the command line as --name value or --name=value (e.g. --claude-model opus), as
/// their SAAMBHA_<NAME> overrides, and the other arguments. Those after a command that takes flags of
/// its own (watch, subtask) are all its.
pub fn from_args(args: &[String]) -> Result<(Overrides, Vec<String>), String> {
    let (mut set, mut rest, mut args) = (Vec::new(), Vec::new(), args.iter());
    while let Some(arg) = args.next() {
        let Some(flag) = arg.strip_prefix("--") else {
            rest.push(arg.clone());
            if rest.len() == 1 && ["watch", "subtask"].contains(&arg.as_str()) {
                rest.extend(args.cloned());
                break;
            }
            continue;
        };
        let (name, value) = match flag.split_once('=') {
            Some((name, value)) => (name, value.to_string()),
            None => (flag, args.next().ok_or_else(|| format!("--{flag} needs a value"))?.clone()),
        };
        set.push((format!("SAAMBHA_{}", name.replace('-', "_").to_uppercase()), value));
    }
    Ok((set, rest))
}

/// A setting's value, read from its SAAMBHA_<NAME> override.
trait Value: Sized {
    fn parse(raw: &str, home: &Path) -> Option<Self>;
    fn show(&self) -> String;
}

impl Value for String {
    fn parse(raw: &str, _: &Path) -> Option<Self> {
        Some(raw.to_string())
    }

    fn show(&self) -> String {
        self.clone()
    }
}

impl Value for PathBuf {
    fn show(&self) -> String {
        self.to_string_lossy().into_owned()
    }

    fn parse(raw: &str, home: &Path) -> Option<Self> {
        Some(match raw.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None if raw == "~" => home.to_path_buf(),
            None => PathBuf::from(raw),
        })
    }
}

/// [paths], colon-separated.
pub fn show_paths(paths: &[PathBuf]) -> String {
    paths.iter().map(Value::show).collect::<Vec<_>>().join(":")
}

/// Paths, colon-separated.
impl Value for Vec<PathBuf> {
    fn show(&self) -> String {
        show_paths(self)
    }

    fn parse(raw: &str, home: &Path) -> Option<Self> {
        raw.split(':').filter(|path| !path.is_empty()).map(|path| PathBuf::parse(path, home)).collect()
    }
}

macro_rules! numbers {
    ($($kind:ty),*) => {$(
        impl Value for $kind {
            fn parse(raw: &str, _: &Path) -> Option<Self> {
                raw.parse().ok()
            }

            fn show(&self) -> String {
                self.to_string()
            }
        }
    )*};
}
numbers!(u16, u64, f64);

macro_rules! settings {
    ($($(#[doc = $doc:literal])* $name:ident: $kind:ty = $default:expr,)*) => {
        #[derive(Clone, Debug, PartialEq)]
        pub struct Settings {
            $($(#[doc = $doc])* pub $name: $kind,)*
        }

        impl Settings {
            /// The defaults, for files under [root] and [home], overridden by any SAAMBHA_<NAME> that
            /// [var] has. A value that doesn't parse is an error naming it.
            pub fn new(root: &Path, home: &Path, var: impl Fn(&str) -> Option<String>) -> Result<Settings, String> {
                $(
                    let $name: $kind = {
                        let key = concat!("SAAMBHA_", stringify!($name)).to_uppercase();
                        match var(&key) {
                            Some(raw) => Value::parse(&raw, home).ok_or_else(|| format!("{key}={raw:?} isn't valid"))?,
                            None => $default(root, home),
                        }
                    };
                )*
                Ok(Settings { $($name,)* })
            }

            /// Read the selected profile only after resolving its location from flags or the environment.
            pub fn load(root: &Path, home: &Path, var: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
                let path = var("SAAMBHA_PREFERENCES_FILE").map(|raw| Value::parse(&raw, home).unwrap())
                    .unwrap_or_else(|| preferences_path(home));
                let advanced = crate::agent::preferences::advanced(&path)?;
                for key in advanced.keys() {
                    if !matches!(key.as_str(), $(stringify!($name))|*)
                        || matches!(key.as_str(), "preferences_file" | "prompt" | "open_conversation" | "harness" | "effort"
                            | "auto_compact" | "claude_model" | "agy_model" | "codex_model" | "builtin_model") {
                        return Err(format!("{}: unknown advanced setting {key}", path.display()));
                    }
                }
                Self::new(root, home, |key| var(key).or_else(|| {
                    let name = key.strip_prefix("SAAMBHA_")?.to_ascii_lowercase();
                    advanced.get(&name).map(|value| match value {
                        serde_json::Value::String(text) => text.clone(),
                        serde_json::Value::Array(paths) => paths.iter().filter_map(serde_json::Value::as_str).collect::<Vec<_>>().join(":"),
                        other => other.to_string(),
                    })
                }))
            }

            /// Every setting as a shell variable (NAME='value'), for scripts/install.sh.
            pub fn shell(&self) -> String {
                let mut lines = String::new();
                $(
                    let value = Value::show(&self.$name).replace('\'', r"'\''");
                    lines.push_str(&format!("{}='{value}'\n", stringify!($name).to_uppercase()));
                )*
                lines
            }
        }
    };
}

fn which(name: &str, home: &Path) -> String {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| home.join(".local/bin").join(name))
        .to_string_lossy()
        .into_owned()
}

fn preferences_path(home: &Path) -> PathBuf {
    home.join(".local/share/saambha/preferences.json")
}

settings! {
    port: u16 = |_, _| 8765,
    cert_file: PathBuf = |root: &Path, _| root.join("cert.pem"),
    key_file: PathBuf = |root: &Path, _| root.join("key.pem"),
    devices_file: PathBuf = |root: &Path, _| root.join("devices.json"),
    /// The conversation open in the chat.
    conversation_file: PathBuf = |_, home: &Path| home.join(".config/saambha/conversation"),
    /// Each harness's session of each conversation: <harness_sessions_dir>/<harness>/<conversation>.
    harness_sessions_dir: PathBuf = |_, home: &Path| home.join(".local/share/saambha/harness-sessions"),
    /// Each task's conversation (see tasks.rs).
    tasks_dir: PathBuf = |_, home: &Path| home.join(".local/share/saambha/tasks"),
    /// The systemd user timers that run tasks: <task_timers><name>.timer.
    task_timers: String = |_, _| "saambha-task-".to_string(),
    /// Seconds without use before the next command starts a new conversation.
    conversation_ttl: u64 = |_, _| 3600,
    /// Every command and reply, shown in the chat panel: the chat history's SQLite database.
    history_database: PathBuf = |_, home: &Path| home.join(".local/share/saambha/history.sqlite3"),
    /// Of the chat history's database: how long a change waits for another, in milliseconds, and how
    /// much of it SQLite keeps in memory, in KiB.
    history_busy_ms: u64 = |_, _| 5000,
    history_cache_kib: u64 = |_, _| 2048,
    /// The harness, model and effort picked in the chat: what new conversations start with, and what each
    /// conversation last ran with.
    preferences_file: PathBuf = |_, home: &Path| preferences_path(home),
    /// Each plain subtask's conversation and the one that started it, told its replies.
    subtasks_file: PathBuf = |_, home: &Path| home.join(".local/share/saambha/subtasks.json"),
    /// The agent harness that runs commands until one is picked in the chat: "builtin" (Saambha's own, with a local model), "agy"
    /// (the Antigravity CLI), "claude" (Claude Code) or "codex" (the Codex CLI).
    harness: String = |_, _| "claude".to_string(),
    /// The agent's working folder: system-prompt.md, Claude Code's .claude/ and agy's guard (.agy/) live here.
    workspace: PathBuf = |root: &Path, _| repo(root).join("agent"),
    /// Where Saambha writes its own skills (agent/skills/, built into the app) at start, before the user's.
    builtin_skills_dir: PathBuf = |_, home: &Path| home.join(".local/share/saambha/skills"),
    /// The user's skills folders (each its own git repo), after the built-in ones (see skills_dirs): a
    /// skill in a later one overrides one of the same name before it.
    skills_dir: Vec<PathBuf> = |_, home: &Path| vec![home.join("saambha-skills")],
    /// Where scripts write components for the agent's replies to point to (a "ref"), besides the skills.
    refs_dir: PathBuf = |_, home: &Path| home.join(".local/share/saambha/out"),
    /// Repos, comma-separated, whose agents (in their .saambha/agents/) Saambha can hand tasks to,
    /// besides its own.
    agent_repos: String = |_, _| String::new(),
    /// Each agent's state and its tasks' workspaces.
    agents_dir: PathBuf = |_, home: &Path| home.join(".local/share/saambha/agents"),
    /// Seconds a command may take.
    agent_timeout: u64 = |_, _| 120,
    /// Times a reply that isn't valid goes back to the agent, told what's wrong, before it's shown as text.
    reply_tries: u64 = |_, _| 2,
    /// The share of the model's context a conversation may fill: past it, it's compacted before the next
    /// command (the builtin harness compacts mid-command too).
    auto_compact: f64 = |_, _| 0.75,
    /// Seconds a card's on_done (run when it's ticked) may take.
    on_done_timeout: u64 = |_, _| 30,
    /// The builtin harness's Ollama model, unloaded during heavy tasks; scripts/install.sh makes
    /// "saambha-<model>" from "<model>" with ollama_context.
    builtin_model: String = |_, _| "saambha-gemma4:e4b".to_string(),
    builtin_session_dir: PathBuf = |_, home: &Path| home.join(".local/share/saambha/sessions"),
    agy_bin: String = |_, home: &Path| which("agy", home),
    /// The command Settings shows and runs to install agy, in place of the provider's own; empty for that.
    agy_install: String = |_, _| String::new(),
    /// One of `agy models`, without its effort (see effort).
    agy_model: String = |_, _| "gemini-4-hydrogen".to_string(),
    /// agy's own working folder, outside this repo (see agent/agy.rs).
    agy_workspace: PathBuf = |_, home: &Path| home.join(".local/share/saambha/agy"),
    /// agy's settings, where it's told to trust agy_workspace.
    agy_settings: PathBuf = |_, home: &Path| home.join(".gemini/antigravity-cli/settings.json"),
    /// How hard the model thinks before it acts: "off", "low", "medium" or "high" (Claude Code's, agy's and Codex's least
    /// is "low"; Codex also runs "xhigh").
    effort: String = |_, _| "off".to_string(),
    claude_bin: String = |_, home: &Path| which("claude", home),
    /// The command Settings shows and runs to install Claude Code, in place of the provider's own; empty for that.
    claude_install: String = |_, _| String::new(),
    claude_model: String = |_, _| "claude-haiku-5-5".to_string(),
    /// A conversation to resume, with the chat panel open, at start: e.g.
    /// `saambha --open-conversation <id>`, or set in the service's environment across a restart.
    open_conversation: String = |_, _| String::new(),
    /// A command to run at start, typed (in the open conversation if there is one): e.g. after a restart,
    /// `saambha --open-conversation <id> --prompt "carry on"` lets the agent continue its work.
    prompt: String = |_, _| String::new(),
    /// The Claude models the chat panel can switch to, comma-separated (aliases like "sonnet" work too).
    claude_models: String = |_, _| "claude-haiku-5-5,sonnet,opus".to_string(),
    codex_bin: String = |_, home: &Path| which("codex", home),
    /// The command Settings shows and runs to install Codex, in place of the provider's own; empty for that.
    codex_install: String = |_, _| String::new(),
    codex_model: String = |_, _| "gpt-6-luna".to_string(),
    /// The Codex models the chat panel can switch to, comma-separated.
    codex_models: String = |_, _| "gpt-6-luna,gpt-5.6-luna".to_string(),
    /// Codex's own CODEX_HOME, apart from the user's ~/.codex (see agent/codex.rs).
    codex_home: PathBuf = |_, home: &Path| home.join(".local/share/saambha/codex"),
    /// Speech, and the voice it speaks in (scripts/speech.sh installs both).
    piper_bin: PathBuf = |_, home: &Path| home.join(".local/share/saambha/piper/piper"),
    piper_voice: PathBuf = |_, home: &Path| home.join(".local/share/piper-voices/en_US-lessac-medium.onnx"),
    aplay_bin: String = |_, _| "aplay".to_string(),
    /// Speech recognition, and its model (scripts/speech.sh installs both).
    whisper_bin: PathBuf = |_, home: &Path| home.join(".local/share/saambha/whisper/whisper-cli"),
    whisper_model: PathBuf = |_, home: &Path| home.join(".local/share/saambha/whisper/ggml-small-q8_0.bin"),
    /// The script the user runs to install speech: the one packaged beside the app (a development build points
    /// this at the repo's scripts/speech.sh).
    speech_script: PathBuf = |_, _| std::env::current_exe().unwrap_or_default().with_file_name("speech.sh"),
    /// Seconds a new device waits to be allowed on the desktop before it's denied.
    approval_timeout: u64 = |_, _| 60,
    /// Seconds before a denied device can ask again.
    deny_cooldown: u64 = |_, _| 300,
    /// Where the kernel makes virtual input devices: the apps' mouse is one.
    uinput_path: PathBuf = |_, _| PathBuf::from("/dev/uinput"),
    /// The touchpad's moves are held back by as much as the network bunches them (see mouse::Pacer):
    /// seconds of recent moves that tell how much that is, and the most they're held back.
    mouse_jitter_window: f64 = |_, _| 1.0,
    mouse_max_delay: f64 = |_, _| 0.15,
    /// Keeping a local (Ollama) model loaded, except while something heavy runs.
    ollama_url: String = |_, _| "http://127.0.0.1:11434".to_string(),
    /// scripts/install.sh sets this context window on a local model "saambha-<model>" (made from "<model>"),
    /// and the builtin harness compacts its conversation to fit it.
    ollama_context: u64 = |_, _| 16384,
    /// Seconds between looks at what the user is running.
    heavy_check_interval: u64 = |_, _| 10,
    /// Seconds of nothing heavy before the model is loaded again.
    heavy_resume_after: u64 = |_, _| 60,
    /// A process using this much GPU memory is heavy.
    heavy_gpu_mb: u64 = |_, _| 1500,
    /// Less free RAM than this is heavy.
    heavy_min_free_ram_mb: u64 = |_, _| 1500,
    /// A load average above this per core is heavy.
    heavy_cpu_load: f64 = |_, _| 0.75,
    /// Seconds a toast in the chat stays up before it dismisses itself.
    toast_seconds: u64 = |_, _| 5,
    /// Milliseconds between the dot's frames while it moves.
    dot_frame_ms: u64 = |_, _| 100,
    /// "error", "warn", "info" or "debug".
    log_level: String = |_, _| "info".to_string(),
    log_file: PathBuf = |root: &Path, _| root.join("saambha.log"),
    log_max_bytes: u64 = |_, _| 5_000_000,
    log_backups: u64 = |_, _| 3,
    /// Of the log's end, what the log window starts with.
    log_view_bytes: u64 = |_, _| 200_000,
}

/// The exchanges the chat reads at a time: the latest when a conversation opens, the ones before or
/// after as it's scrolled to.
pub const HISTORY_PAGE: usize = 30;
/// The most pages of a conversation the chat holds at a time: scrolled further, those furthest from
/// what's in view are let go, and read again if scrolled back to.
pub const HISTORY_KEPT_PAGES: usize = 3;

impl Settings {
    /// How the chat history's database is used.
    pub fn history_tuning(&self) -> crate::history::Tuning {
        crate::history::Tuning { busy: std::time::Duration::from_millis(self.history_busy_ms), cache_kib: self.history_cache_kib }
    }

    pub fn system_prompt_file(&self) -> PathBuf {
        self.workspace.join("system-prompt.md")
    }

    pub fn agy_guard(&self) -> PathBuf {
        self.workspace.join(".agy/hooks.json")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn settings(vars: &[(&str, &str)]) -> Result<Settings, String> {
        let vars: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Settings::new(Path::new("/repo/src/desktop"), Path::new("/home/me"), |key| vars.get(key).cloned())
    }

    fn pairs(vars: &[(&str, &str)]) -> Overrides {
        vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// set_vars on an environment of [outside]: what it ends up as, and the names it set.
    fn set_on(outside: &[(&str, &str)], flags: &[(&str, &str)], defaults: &[(&str, &str)]) -> (HashMap<String, String>, Vec<String>) {
        let env = std::cell::RefCell::new(pairs(outside).into_iter().collect::<HashMap<_, _>>());
        let own = set_vars(pairs(flags), pairs(defaults), |name| env.borrow().contains_key(name),
                           |name, value| { env.borrow_mut().insert(name.into(), value.into()); });
        (env.into_inner(), own)
    }

    #[test]
    fn flags_win_and_defaults_fill_in_what_the_environment_lacks() {
        let (env, own) = set_on(&[("SAAMBHA_PORT", "1"), ("SAAMBHA_HARNESS", "agy")], &[("SAAMBHA_PORT", "2")],
                                &[("SAAMBHA_PORT", "3"), ("SAAMBHA_HARNESS", "claude"), ("SAAMBHA_AGENT_TIMEOUT", "900")]);

        assert_eq!((env["SAAMBHA_PORT"].as_str(), env["SAAMBHA_HARNESS"].as_str(), env["SAAMBHA_AGENT_TIMEOUT"].as_str()), ("2", "agy", "900"));
        assert_eq!(own, ["SAAMBHA_PORT", "SAAMBHA_AGENT_TIMEOUT"]); // not the harness: that came from outside
    }

    #[test]
    fn a_restart_without_its_own_vars_reads_defaults_afresh() {
        let (mut env, own) = set_on(&[], &[], &[("SAAMBHA_AGENT_TIMEOUT", "900")]);
        env.retain(|name, _| !own.contains(name)); // as restarting leaves them out

        let outside: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let (env, _) = set_on(&outside, &[], &[("SAAMBHA_AGENT_TIMEOUT", "86400")]);

        assert_eq!(env["SAAMBHA_AGENT_TIMEOUT"], "86400");
    }

    #[test]
    fn defaults_live_with_the_app_and_in_the_home_folder() {
        let s = settings(&[]).unwrap();

        assert_eq!(s.port, 8765);
        assert_eq!(s.devices_file, PathBuf::from("/repo/src/desktop/devices.json"));
        assert_eq!(s.workspace, PathBuf::from("/repo/agent"));
        assert_eq!(s.skills_dir, [PathBuf::from("/home/me/saambha-skills")]);
        assert_eq!(s.builtin_skills_dir, PathBuf::from("/home/me/.local/share/saambha/skills"));
        assert_eq!(s.system_prompt_file(), PathBuf::from("/repo/agent/system-prompt.md"));
    }

    #[test]
    fn the_history_database_is_in_the_data_folder_unless_given() {
        assert_eq!(settings(&[]).unwrap().history_database, PathBuf::from("/home/me/.local/share/saambha/history.sqlite3"));
        assert_eq!(settings(&[("SAAMBHA_HISTORY_DATABASE", "/tmp/test/chats.sqlite3")]).unwrap().history_database, PathBuf::from("/tmp/test/chats.sqlite3"));
    }

    #[test]
    fn a_toast_stays_up_five_seconds_unless_told_otherwise() {
        assert_eq!(settings(&[]).unwrap().toast_seconds, 5);
        assert_eq!(settings(&[("SAAMBHA_TOAST_SECONDS", "8")]).unwrap().toast_seconds, 8);
    }

    #[test]
    fn an_override_is_read_as_the_settings_kind() {
        let s = settings(&[("SAAMBHA_HARNESS", "agy"), ("SAAMBHA_PORT", "9000"), ("SAAMBHA_HEAVY_CPU_LOAD", "1.5"),
                           ("SAAMBHA_SKILLS_DIR", "~/projects/skills:/opt/skills")]).unwrap();

        assert_eq!((s.harness.as_str(), s.port, s.heavy_cpu_load), ("agy", 9000, 1.5));
        assert_eq!(s.skills_dir, [PathBuf::from("/home/me/projects/skills"), PathBuf::from("/opt/skills")]);
    }

    #[test]
    fn an_override_that_doesnt_parse_is_named() {
        assert_eq!(settings(&[("SAAMBHA_PORT", "lots")]), Err("SAAMBHA_PORT=\"lots\" isn't valid".to_string()));
    }

    #[test]
    fn every_setting_is_shown_for_the_shell() {
        let shell = settings(&[("SAAMBHA_SKILLS_DIR", "/it's here")]).unwrap().shell();

        assert!(shell.contains("PORT='8765'\n") && shell.contains("HARNESS='claude'\n"), "{shell}");
        assert!(shell.contains(r"SKILLS_DIR='/it'\''s here'"), "{shell}");
    }

    // SKILL-1
    #[test]
    fn the_skills_folders_can_be_a_list_in_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        std::fs::write(&path, r#"{"advanced":{"skills_dir":["~/mine","/shared/skills"]}}"#).unwrap();

        let settings = Settings::load(dir.path(), dir.path(), |key| (key == "SAAMBHA_PREFERENCES_FILE").then(|| path.display().to_string())).unwrap();

        assert_eq!(settings.skills_dir, [dir.path().join("mine"), PathBuf::from("/shared/skills")]);
    }

    // CHAT-26
    #[test]
    fn advanced_preferences_follow_the_selected_profile_and_survive_picker_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.json");
        std::fs::write(&path, r#"{"advanced":{"agent_timeout":900,"skills_dir":"~/skills","port":1234}}"#).unwrap();
        let load = || Settings::load(dir.path(), dir.path(), |key| match key {
            "SAAMBHA_PREFERENCES_FILE" => Some("~/profile.json".into()),
            "SAAMBHA_PORT" => Some("5678".into()),
            _ => None,
        }).unwrap();
        let settings = load();
        assert_eq!(settings.port, 5678);
        assert_eq!(settings.agent_timeout, 900);
        assert_eq!(settings.skills_dir, [dir.path().join("skills")]);
        let prefs = crate::agent::preferences::Preferences::new(path.clone());
        prefs.set_effort("low");
        assert_eq!(load(), settings);
        std::fs::write(&path, r#"{"advanced":{"agent_timeout":600}}"#).unwrap();
        prefs.set_effort("high");
        assert_eq!(load().agent_timeout, 600);
    }

    #[test]
    fn invalid_advanced_preferences_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = preferences_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for invalid in [r#"{"advanced":{"port":-1}}"#, r#"{"advanced":{"prompt":"run"}}"#, r#"{"advanced":{"typo":1}}"#, "{"] {
            std::fs::write(&path, invalid).unwrap();
            assert!(Settings::load(dir.path(), dir.path(), |_| None).is_err());
        }
    }

    #[test]
    fn settings_on_the_command_line_are_overrides() {
        let args = ["--claude-model", "opus", "settings", "--harness=agy"].map(String::from);
        assert_eq!(from_args(&args), Ok((
            vec![("SAAMBHA_CLAUDE_MODEL".into(), "opus".into()), ("SAAMBHA_HARNESS".into(), "agy".into())],
            vec!["settings".into()],
        )));
        assert_eq!(from_args(&["--effort".into()]), Err("--effort needs a value".into()));
        let watch = ["--port", "8765", "watch", "gh", "pr", "checks", "--watch"].map(String::from);
        assert_eq!(from_args(&watch), Ok((
            vec![("SAAMBHA_PORT".into(), "8765".into())],
            vec!["watch".into(), "gh".into(), "pr".into(), "checks".into(), "--watch".into()],
        )));
        // SUBTASK-2, SUBTASK-3
        let subtask = ["--port", "8765", "subtask", "--agent", "saambha-code", "--harness", "agy", "Fix", "it"].map(String::from);
        let (overrides, rest) = from_args(&subtask).unwrap();
        assert_eq!(overrides, [("SAAMBHA_PORT".to_string(), "8765".to_string())]);
        assert_eq!(crate::subtasks::request(&rest[1..], "p").unwrap(),
                   serde_json::json!({"parent": "p", "agent": "saambha-code", "harness": "agy", "text": "Fix it"}));
    }
}
