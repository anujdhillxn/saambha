//! Settings: every tunable value and external endpoint, in one place.
//!
//! Advanced preferences use these field names. Command-line and environment overrides are temporary.

use std::path::{Path, PathBuf};

use serde_json::Value as Json;

use crate::agent::preferences::Preferences;

/// The app's folder (src/desktop/): its certificates, approved devices and log live here.
pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The repo the app's folder [root] is in, two folders up.
pub fn repo(root: &Path) -> PathBuf {
    root.ancestors().nth(2).expect("the repo").to_path_buf()
}

pub fn home() -> PathBuf {
    std::env::home_dir().expect("a home folder")
}

pub fn runtime_dir() -> PathBuf {
    let dir = |name| std::env::var_os(name).filter(|dir| !dir.is_empty()).map(PathBuf::from);
    dir("XDG_RUNTIME_DIR").or_else(|| dir("XDG_CACHE_HOME")).unwrap_or_else(|| home().join(".cache"))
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

pub const SERVER: &str = "server";

/// The commands that settings can follow, as well as go before.
const SETTINGS_AFTER: [&str; 3] = [SERVER, "settings", "listen"];

/// The commands' own flag (`saambha settings --json`), which takes no value.
const JSON: &str = "json";

/// The Saambha elsewhere to show over SSH.
#[derive(Clone, Debug, PartialEq)]
pub struct Ssh {
    /// --ssh: where it is, as ssh takes it.
    pub dest: String,
    /// --remote-port: the port of its server, if not the one its settings say.
    pub port: Option<u16>,
    /// --remote-bin: its program there.
    pub bin: String,
}

#[derive(Debug, Default, PartialEq)]
pub struct Args {
    /// Settings given as --name value or --name=value (e.g. --claude-model opus).
    pub overrides: Overrides,
    /// --open-conversation: the conversation to resume, with the chat panel open, at start.
    pub open_conversation: String,
    /// --prompt: a command to run at start, typed (in the open conversation if there is one), e.g. for
    /// the agent to continue its work after a restart.
    pub prompt: String,
    /// --connect: the URL of the server elsewhere to show, instead of running one.
    pub connect: Option<String>,
    /// --ca: the file of the CA certificate that server is trusted by, if not the configured one.
    pub ca: Option<PathBuf>,
    pub ssh: Option<Ssh>,
    /// The other arguments: a command, and those after it. All but SETTINGS_AFTER have flags of their own.
    pub rest: Vec<String>,
}

pub fn from_args(args: &[String]) -> Result<Args, String> {
    let (mut read, mut args) = (Args::default(), args.iter());
    let (mut ssh, mut remote_port, mut remote_bin) = (None, None, None);
    while let Some(arg) = args.next() {
        let Some(flag) = arg.strip_prefix("--") else {
            read.rest.push(arg.clone());
            if !SETTINGS_AFTER.contains(&arg.as_str()) {
                read.rest.extend(args.cloned());
                break;
            }
            continue;
        };
        if flag == JSON && !read.rest.is_empty() {
            read.rest.push(arg.clone());
            continue;
        }
        let (name, value) = match flag.split_once('=') {
            Some((name, value)) => (name, value.to_string()),
            None => (flag, args.next().ok_or_else(|| format!("--{flag} needs a value"))?.clone()),
        };
        match name {
            "open-conversation" => read.open_conversation = value,
            "prompt" => read.prompt = value,
            "connect" => read.connect = Some(value),
            "ca" => read.ca = Some(value.into()),
            "ssh" if value.is_empty() || value.starts_with('-') => return Err(format!("--ssh takes where to connect, as ssh does ([user@]host): {value:?} isn't that")),
            "ssh" => ssh = Some(value),
            "remote-port" => match value.parse() {
                Ok(port) if port != 0 => remote_port = Some(port),
                _ => return Err(format!("--remote-port takes a port from 1 to 65535: {value:?} isn't one")),
            },
            "remote-bin" => remote_bin = Some(value),
            _ => read.overrides.push((format!("SAAMBHA_{}", name.replace('-', "_").to_uppercase()), value)),
        }
    }
    if ssh.is_none() && (remote_port.is_some() || remote_bin.is_some()) {
        return Err("--remote-port and --remote-bin are of the Saambha to show over --ssh: give that too".into());
    }
    read.ssh = ssh.map(|dest| Ssh { dest, port: remote_port, bin: remote_bin.unwrap_or_else(|| "saambha".into()) });
    if read.ssh.is_some() && (read.connect.is_some() || read.ca.is_some()) {
        return Err("--ssh finds the server and its CA certificate itself: it can't go with --connect or --ca".into());
    }
    match (&read.connect, read.rest.first()) {
        (_, Some(command)) if read.ssh.is_some() => Err(format!("--ssh only shows the Saambha elsewhere: it can't go with {command:?}")),
        (Some(_), Some(command)) => Err(format!("--connect only shows the server elsewhere: it can't go with {command:?}")),
        (None, _) if read.ca.is_some() => Err("--ca is the CA certificate of the server to --connect to: give that too".into()),
        _ => Ok(read),
    }
}

pub(crate) fn restart_args(mut args: Vec<String>, headless: bool) -> Vec<String> {
    let says_so = from_args(&args).is_ok_and(|read| read.rest.first().is_some_and(|command| command == SERVER));
    if headless && !says_so {
        args.insert(0, SERVER.into());
    }
    args
}

/// A setting's value, read from its SAAMBHA_<NAME> override.
trait Value: Sized {
    fn parse(raw: &str, home: &Path) -> Option<Self>;
    fn show(&self) -> String;
    fn json(&self) -> Json {
        self.show().into()
    }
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
    fn json(&self) -> Json {
        self.iter().map(Value::show).collect()
    }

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

            fn json(&self) -> Json {
                (*self).into()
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
                let var = |key: &str| var(key).or_else(|| if key == "SAAMBHA_DATABASE" { var("SAAMBHA_HISTORY_DATABASE") } else { None });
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
                        || matches!(key.as_str(), "preferences_file" | "harness" | "effort"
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

            /// Whether [var] is a setting's SAAMBHA_<NAME>.
            fn has(var: &str) -> bool {
                [$(concat!("SAAMBHA_", stringify!($name)),)* "SAAMBHA_HISTORY_DATABASE"].iter().any(|name| name.eq_ignore_ascii_case(var))
            }

            /// Every setting, by its name.
            pub fn json(&self) -> Json {
                Json::Object([$((stringify!($name).to_string(), Value::json(&self.$name)),)*].into_iter().collect())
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
    /// Every command and reply, shown in the chat panel, and the artifacts: Saambha's SQLite database.
    /// SAAMBHA_HISTORY_DATABASE gives it too, where SAAMBHA_DATABASE doesn't.
    database: PathBuf = |_, home: &Path| home.join(".local/share/saambha/saambha.sqlite3"),
    /// The most recent revisions kept of each artifact, at least 1.
    artifact_max_versions: u64 = |_, _| 50,
    /// Of Saambha's database: how long a change waits for another, in milliseconds, and how
    /// much of it SQLite keeps in memory, in KiB.
    history_busy_ms: u64 = |_, _| 5000,
    history_cache_kib: u64 = |_, _| 2048,
    /// The harness, model and effort picked in the chat: what new conversations start with, and what each
    /// conversation last ran with.
    preferences_file: PathBuf = |_, home: &Path| preferences_path(home),
    /// Each subtask's conversation and the one that started it, told its replies.
    subtasks_file: PathBuf = |_, home: &Path| home.join(".local/share/saambha/subtasks.json"),
    /// Each artifact's conversations, by its slug.
    artifact_chats_file: PathBuf = |_, home: &Path| home.join(".local/share/saambha/artifact_chats.json"),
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
    /// Seconds a skill's action may take.
    on_done_timeout: u64 = |_, _| 30,
    /// The builtin harness's Ollama model, unloaded during heavy tasks.
    builtin_model: String = |_, _| "gemma4:e4b".to_string(),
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
    codex_bin: String = |_, home: &Path| which("codex", home),
    /// The command Settings shows and runs to install Codex, in place of the provider's own; empty for that.
    codex_install: String = |_, _| String::new(),
    codex_model: String = |_, _| "gpt-6-luna".to_string(),
    /// Codex's own CODEX_HOME, apart from the user's ~/.codex (see agent/codex.rs).
    codex_home: PathBuf = |_, home: &Path| home.join(".local/share/saambha/codex"),
    /// Speech, and the voice it speaks in (scripts/speech.sh installs both).
    piper_bin: PathBuf = |_, home: &Path| home.join(".local/share/saambha/piper/piper"),
    piper_voice: PathBuf = |_, home: &Path| home.join(".local/share/piper-voices/en_US-lessac-medium.onnx"),
    aplay_bin: String = |_, _| "aplay".to_string(),
    /// What --ssh reaches the other machine with.
    ssh_bin: String = |_, _| "ssh".to_string(),
    /// Speech recognition, and its model (scripts/speech.sh installs both).
    whisper_bin: PathBuf = |_, home: &Path| home.join(".local/share/saambha/whisper/whisper-cli"),
    whisper_model: PathBuf = |_, home: &Path| home.join(".local/share/saambha/whisper/ggml-small-q8_0.bin"),
    /// The script the user runs to install speech: the one packaged beside the app (a development build points
    /// this at the repo's scripts/speech.sh).
    speech_script: PathBuf = |_, _| std::env::current_exe().unwrap_or_default().with_file_name("speech.sh"),
    /// Keeping a local (Ollama) model loaded, except while something heavy runs.
    ollama_url: String = |_, _| "http://127.0.0.1:11434".to_string(),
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

/// That each of [overrides] is a setting's.
pub fn check(overrides: &Overrides) -> Result<(), String> {
    match overrides.iter().find(|(name, _)| !Settings::has(name)) {
        Some((name, _)) => Err(format!("There's no setting --{}", name.trim_start_matches("SAAMBHA_").to_lowercase().replace('_', "-"))),
        None => Ok(()),
    }
}

impl Settings {
    /// These, with what's picked in the chat and kept in [preferences] in place of what it's picked instead of.
    pub fn with_picks(mut self, preferences: &Preferences) -> Settings {
        let pick = |setting: &mut String, picked: Option<String>| if let Some(picked) = picked { *setting = picked };
        pick(&mut self.harness, preferences.harness());
        pick(&mut self.effort, preferences.effort());
        pick(&mut self.builtin_model, preferences.model("builtin"));
        pick(&mut self.claude_model, preferences.model("claude"));
        pick(&mut self.agy_model, preferences.model("agy"));
        pick(&mut self.codex_model, preferences.model("codex"));
        self.auto_compact = preferences.auto_compact().unwrap_or(self.auto_compact);
        self
    }

    /// How Saambha's database is used.
    pub fn database_tuning(&self) -> crate::database::Tuning {
        crate::database::Tuning { busy: std::time::Duration::from_millis(self.history_busy_ms), cache_kib: self.history_cache_kib }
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
        assert_eq!(s.workspace, PathBuf::from("/repo/agent"));
        assert_eq!(s.skills_dir, [PathBuf::from("/home/me/saambha-skills")]);
        assert_eq!(s.builtin_skills_dir, PathBuf::from("/home/me/.local/share/saambha/skills"));
        assert_eq!(s.system_prompt_file(), PathBuf::from("/repo/agent/system-prompt.md"));
    }

    // HIST-1
    #[test]
    fn the_database_is_in_the_data_folder_unless_given_by_either_name() {
        let database = |vars: &[(&str, &str)]| settings(vars).unwrap().database;
        let (named, legacy) = (("SAAMBHA_DATABASE", "/tmp/test/saambha.sqlite3"), ("SAAMBHA_HISTORY_DATABASE", "/tmp/test/chats.sqlite3"));
        assert_eq!(database(&[]), PathBuf::from("/home/me/.local/share/saambha/saambha.sqlite3"));
        assert_eq!(database(&[legacy]), PathBuf::from(legacy.1));
        assert_eq!(database(&[legacy, named]), PathBuf::from(named.1));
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
        prefs.update_voice(|voice| voice.speaker = "one".into());
        assert_eq!(load(), settings);
        std::fs::write(&path, r#"{"advanced":{"agent_timeout":600}}"#).unwrap();
        prefs.update_voice(|voice| voice.speaker = "two".into());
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
        let read = |args: &[&str]| from_args(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        let args = |overrides: &[(&str, &str)], rest: &[&str]| {
            Ok(Args { overrides: pairs(overrides), rest: rest.iter().map(|arg| arg.to_string()).collect(), ..Args::default() })
        };
        assert_eq!(read(&["--claude-model", "opus", "settings", "--harness=agy"]),
                   args(&[("SAAMBHA_CLAUDE_MODEL", "opus"), ("SAAMBHA_HARNESS", "agy")], &["settings"]));
        assert_eq!(read(&["--effort"]), Err("--effort needs a value".into()));
        assert_eq!(read(&["--port", "8765", "watch", "gh", "pr", "checks", "--watch"]),
                   args(&[("SAAMBHA_PORT", "8765")], &["watch", "gh", "pr", "checks", "--watch"]));
        for own in [&["artifacts", "set", "a", "--title", "A"][..], &["command", "run", "--harness", "agy", "Fix", "it"],
                    &["restart", "--port", "9000"], &["status", "--port"]] {
            assert_eq!(read(own), args(&[], own));
        }
    }

    // SRV-1
    #[test]
    fn a_server_takes_settings_a_conversation_and_a_prompt_on_either_side() {
        let read = |args: &[&str]| from_args(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()).unwrap();
        let expected = Args {
            overrides: pairs(&[("SAAMBHA_PORT", "1")]), open_conversation: "c1".into(), prompt: "carry on".into(), rest: vec!["server".into()], ..Args::default()
        };

        assert_eq!(read(&["--port", "1", "--open-conversation=c1", "--prompt", "carry on", "server"]), expected);
        assert_eq!(read(&["server", "--port", "1", "--open-conversation", "c1", "--prompt=carry on"]), expected);
        assert_eq!(read(&["--port", "1", "server", "--open-conversation", "c1", "--prompt", "carry on"]), expected);
    }

    // SRV-4
    #[test]
    fn a_server_to_connect_to_goes_with_what_to_open_there_but_no_command() {
        let read = |args: &[&str]| from_args(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());

        assert_eq!(read(&["--connect", "https://a:1", "--ca=/ca.pem", "--open-conversation", "c1", "--prompt", "hi"]), Ok(Args {
            connect: Some("https://a:1".into()), ca: Some("/ca.pem".into()), open_conversation: "c1".into(), prompt: "hi".into(), ..Args::default()
        }));
        for wrong in [&["--connect", "https://a:1", "server"][..], &["server", "--connect", "https://a:1"], &["settings", "--connect=https://a:1"],
                      &["--connect", "https://a:1", "status"], &["--ca", "/ca.pem"], &["--connect"]] {
            assert!(read(wrong).is_err(), "{wrong:?}");
        }
    }

    // SRV-7
    #[test]
    fn a_saambha_to_show_over_ssh_goes_with_what_to_open_there_but_no_other_server_or_command() {
        let read = |args: &[&str]| from_args(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        let ssh = |port, bin: &str| Some(Ssh { dest: "me@box".into(), port, bin: bin.into() });

        assert_eq!(read(&["--ssh", "me@box", "--ssh-bin", "/opt/ssh", "--prompt", "hi"]), Ok(Args {
            overrides: pairs(&[("SAAMBHA_SSH_BIN", "/opt/ssh")]), ssh: ssh(None, "saambha"), prompt: "hi".into(), ..Args::default()
        }));
        assert_eq!(read(&["--remote-port=9000", "--remote-bin", "~/saambha", "--ssh=me@box"]).unwrap().ssh, ssh(Some(9000), "~/saambha"));
        for wrong in [&["--ssh"][..], &["--ssh", ""], &["--ssh", "-oProxyCommand=x"], &["--ssh", "box", "--remote-port", "0"], &["--ssh", "box", "--remote-port", "ssh"],
                      &["--ssh", "box", "--remote-port", "65536"], &["--ssh", "box", "--connect", "https://a:1"], &["--ssh", "box", "--ca", "/ca.pem"],
                      &["--ssh", "box", "server"], &["server", "--ssh", "box"], &["--ssh", "box", "status"], &["--remote-port", "1"], &["--remote-bin", "a"]] {
            assert!(read(wrong).is_err(), "{wrong:?}");
        }
        assert_eq!((settings(&[]).unwrap().ssh_bin, settings(&[("SAAMBHA_SSH_BIN", "/opt/ssh")]).unwrap().ssh_bin), ("ssh".into(), "/opt/ssh".into()));
    }

    // SRV-2
    #[test]
    fn a_headless_restart_stays_headless_and_a_desktops_is_left_as_asked() {
        let restart = |args: &[&str], headless| restart_args(args.iter().map(|arg| arg.to_string()).collect(), headless);

        assert_eq!(restart(&[], true), ["server"]);
        assert_eq!(restart(&["--prompt", "server"], true), ["server", "--prompt", "server"]);
        assert_eq!(restart(&["--port", "9000", "server"], true), ["--port", "9000", "server"]);
        assert_eq!(restart(&["--port", "9000"], false), ["--port", "9000"]);
    }

    // CMD-7
    #[test]
    fn the_conversation_to_open_and_the_prompt_never_become_variables() {
        let read = |args: &[&str]| from_args(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()).unwrap();

        assert_eq!(read(&["--open-conversation", "c1", "--port", "1", "--prompt=carry on"]), Args {
            overrides: pairs(&[("SAAMBHA_PORT", "1")]), open_conversation: "c1".into(), prompt: "carry on".into(), ..Args::default()
        });
        assert_eq!(read(&["--prompt", "hi"]), Args { prompt: "hi".into(), ..Args::default() });
        assert_eq!(read(&["--open-conversation", "c1"]), Args { open_conversation: "c1".into(), ..Args::default() });
    }

    // CMD-9
    #[test]
    fn a_command_that_settings_can_follow_still_takes_its_own_flag() {
        let read = |args: &[&str]| from_args(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        assert_eq!(read(&["settings", "--json", "--port", "1"]).map(|read| (read.rest, read.overrides)), Ok((vec!["settings".into(), "--json".into()], pairs(&[("SAAMBHA_PORT", "1")]))));
        assert_eq!(check(&pairs(&[("SAAMBHA_PORT", "1"), ("SAAMBHA_HISTORY_DATABASE", "/a")])), Ok(()));
        assert_eq!(check(&pairs(&[("SAAMBHA_NO_SUCH", "1")])), Err("There's no setting --no-such".into()));
    }

    // API-16
    #[test]
    fn the_settings_as_json_keep_their_kinds_with_what_was_picked_since() {
        let dir = tempfile::tempdir().unwrap();
        let preferences = std::sync::Arc::new(Preferences::new(dir.path().join("preferences.json")));
        preferences.set_default(&crate::agent::preferences::Pair { harness: "agy".into(), model: "gemini".into() });
        crate::agent::preferences::AutoCompact::new(preferences.clone(), 0.75).set_global(0.5);

        let json = settings(&[("SAAMBHA_SKILLS_DIR", "/a:/b")]).unwrap().with_picks(&preferences).json();

        assert_eq!((&json["port"], &json["skills_dir"], &json["refs_dir"]), (&serde_json::json!(8765), &serde_json::json!(["/a", "/b"]), &serde_json::json!("/home/me/.local/share/saambha/out")));
        assert_eq!((&json["harness"], &json["agy_model"], &json["auto_compact"]), (&serde_json::json!("agy"), &serde_json::json!("gemini"), &serde_json::json!(0.5)));
    }
}
