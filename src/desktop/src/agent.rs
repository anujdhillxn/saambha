//! The agent harness that runs commands: Saambha's own (builtin), or an agent CLI (Claude Code, agy or Codex), in
//! the workspace, one command at a time in each conversation, each in a conversation of Saambha's, which it carries on in a
//! session of its own; the model it runs; and its reply, read into what's spoken and what's only shown.

pub mod agy;
pub mod builtin;
pub mod claude_code;
pub mod codex;
pub mod harnesses;
pub mod model;
pub mod preferences;
pub mod process;
pub mod readiness;
pub mod reply;
pub mod sandbox;
pub mod sessions;
pub mod steering;
mod transcript;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::BoxFuture;
use crate::agent::preferences::Picks;
use process::RunResult;
use sessions::Sessions;
use steering::Steering;

/// What the agent is doing as it works.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Delta { start: bool, text: String },
    /// Something it says, on the way or as its reply.
    Text(String),
    /// A step it takes, a tool it runs, as [step] tells it.
    ToolUse(ToolUse),
    /// Where its session is with its reply in it, which [Assistant::branch] can cut it at.
    Point(String),
    /// What the run took, once it's done, from harnesses that report it.
    Usage(Usage),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolUse {
    pub what: String,
    /// The whole of the command it runs, if it's one.
    pub command: Option<String>,
}

/// What a run took: its price, time and tokens.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)] // kept in the history, where nothing may be dropped (HIST-2)
pub struct Usage {
    pub cost_usd: f64,
    pub seconds: f64,
    /// Requests to the model.
    pub turns: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.cost_usd += other.cost_usd;
        self.seconds += other.seconds;
        self.turns += other.turns;
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cache_read_tokens += other.cache_read_tokens;
        self.cache_write_tokens += other.cache_write_tokens;
    }
}

pub type EventHandler<'a> = &'a (dyn Fn(Event) + Send + Sync);

/// How much of the model's context a conversation fills, in tokens.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Context {
    pub used: usize,
    pub window: usize,
}

/// What one run is given besides its command, for that run only (specs/command.md).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    /// What it runs with instead of its conversation's picks.
    pub picks: Option<Picks>,
    /// In place of Saambha's system prompt.
    pub system_prompt: Option<String>,
    /// Without Saambha's system prompt (unless [system_prompt] gives one) and skills.
    pub raw: bool,
    /// Neither reading nor keeping a session of the conversation.
    pub ephemeral: bool,
    /// The most requests to the model it makes.
    pub max_turns: Option<u32>,
    /// The only built-in tools it has.
    pub tools: Option<Vec<String>>,
    /// MCP servers it has besides, by name, their tools allowed without asking.
    pub mcp_servers: BTreeMap<String, McpServer>,
}

/// An MCP server a run attaches.
#[derive(Clone, Debug, PartialEq)]
pub enum McpServer {
    Http { url: String, headers: BTreeMap<String, String> },
    Stdio { command: String, args: Vec<String>, env: BTreeMap<String, String> },
}

/// A run with nothing but its conversation's picks.
pub static PLAIN: Options = Options {
    picks: None, system_prompt: None, raw: false, ephemeral: false, max_turns: None, tools: None, mcp_servers: BTreeMap::new(),
};

impl Options {
    /// Of the options a harness may not support, those set, as the API names them.
    pub fn set(&self) -> Vec<&'static str> {
        [
            ("system_prompt", self.system_prompt.is_some()),
            ("raw", self.raw),
            ("history", self.ephemeral),
            ("max_turns", self.max_turns.is_some()),
            ("tools", self.tools.is_some()),
            ("mcp_servers", !self.mcp_servers.is_empty()),
        ].into_iter().filter(|(_, set)| *set).map(|(name, _)| name).collect()
    }

    /// Refused, naming the first option set that isn't one of [supported].
    pub fn only(&self, supported: &[&str]) -> Result<(), String> {
        match self.set().into_iter().find(|option| !supported.contains(option)) {
            Some(option) => Err(format!("the harness doesn't support {option}")),
            None => Ok(()),
        }
    }
}

pub trait Assistant: Send + Sync {
    /// Runs [text] as a command in [conversation] (one of Saambha's): the agent's reply. Tells [on_event]
    /// what it's doing as it works.
    fn ask<'a>(&'a self, conversation: &'a str, text: &'a str, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(async move { self.ask_with(conversation, text, &PLAIN, &Steering::default(), on_event).await })
    }
    /// As ask, with [options] for this run only, which [check] has accepted, and the messages [steering] gives
    /// it as it goes, if it's [steerable].
    fn ask_with<'a>(&'a self, conversation: &'a str, text: &'a str, options: &'a Options, steering: &'a Steering, on_event: EventHandler<'a>) -> BoxFuture<'a, Answer>;
    /// Whether the agent can be given messages while it runs.
    fn steerable(&self) -> bool {
        false
    }
    /// The model [picks] names, asked [text] on its own: told only [prompt], with no tools, and nothing kept of
    /// it. [id] names the run, as a conversation would.
    fn ask_alone<'a>(&'a self, id: &'a str, prompt: &'a str, text: &'a str, picks: Picks) -> BoxFuture<'a, Answer> {
        Box::pin(async move {
            let options = Options {
                picks: Some(picks), system_prompt: Some(prompt.into()), raw: true, ephemeral: true, tools: Some(Vec::new()), ..Options::default()
            };
            self.ask_with(id, text, &options, &Steering::default(), &|_| {}).await
        })
    }
    /// Whether it can run with [options]: if not, why, naming the option.
    fn check(&self, options: &Options) -> Result<(), String> {
        options.only(&[])
    }
    /// Has the model summarize [conversation] so far, to free its context.
    fn compact<'a>(&'a self, _conversation: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Err("this harness can't compact a conversation".to_string()) })
    }
    /// Whether it has a session of [conversation] to carry on; else it starts one, handed the chat so far.
    fn knows(&self, conversation: &str) -> bool;
    /// Copies its session of [from] for [to], a branch of it: up to the point [at], if it's given, which fails if
    /// the session doesn't have it.
    fn branch<'a>(&'a self, from: &'a str, to: &'a str, at: Option<&'a str>) -> BoxFuture<'a, Result<(), String>>;
    /// How much of the model's context [conversation] fills, where the harness knows.
    fn context(&self, _conversation: &str) -> Option<Context> {
        None
    }
    /// Whether a command is running right now, in any conversation.
    fn busy(&self) -> bool;
}

/// What a command came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// The agent's reply, as it wrote it.
    Agent(String),
    /// Saambha's word when the agent has none (stopped, silent, or turn cap).
    Saambha(String),
    /// The harness failed (non-zero exit, timeout, or unreachable model/MCP server): why.
    Error(String),
}

pub const TIMEOUT_REPLY: &str = "Sorry, that took too long. Please try again.";
/// When the model ran something, then finished without a word.
pub const DONE_REPLY: &str = "Done.";
/// When it did nothing at all.
pub const SILENT_REPLY: &str = "Sorry, I didn't get anywhere with that. Please try again.";

/// Tells the agent's commands which conversation they run in (e.g. for `saambha restart --open-conversation`):
/// the one open in the chat may have changed since.
pub const CONVERSATION_VAR: &str = "SAAMBHA_CONVERSATION";

/// What the harnesses share.
pub struct Harness {
    /// For logs, e.g. "agy".
    pub name: &'static str,
    pub workspace: PathBuf,
    pub system_prompt_file: PathBuf,
    /// The prompt when there's no such file: an agent has none, as Saambha's isn't its role.
    pub default_prompt: Option<&'static str>,
    /// The $names the system prompt can use, and their values; $skills_dir besides, when it has skills.
    pub prompt_vars: Vec<(String, String)>,
    /// The skills it's given: an agent's has none.
    pub skills_dir: Option<SkillsDirs>,
    /// The model and effort ("off", "low", "medium" or "high") each conversation runs with.
    pub picks: Picked,
    /// Its session of each conversation.
    pub sessions: Sessions,
    pub timeout: Duration,
    /// Where its CLI runs: the whole machine if none.
    pub sandbox: Option<Arc<sandbox::Sandbox>>,
    /// Each conversation's lock: one command at a time in it, as concurrent runs would write to the same
    /// session; other conversations run beside it.
    pub locks: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// Saambha's own prompt, for a workspace without one.
pub const BUILTIN_SYSTEM_PROMPT: &str = include_str!("../../../agent/system-prompt.md");

/// Saambha's own skills (agent/skills/), each file by its path in the folder, built into the app so it has
/// them wherever it runs.
const BUILTIN_SKILLS: &[(&str, &str)] = &[
    ("artifacts/SKILL.md", include_str!("../../../agent/skills/artifacts/SKILL.md")),
    ("background-work/SKILL.md", include_str!("../../../agent/skills/background-work/SKILL.md")),
    ("create-skill/SKILL.md", include_str!("../../../agent/skills/create-skill/SKILL.md")),
    ("memory/SKILL.md", include_str!("../../../agent/skills/memory/SKILL.md")),
    ("saambha-agents/SKILL.md", include_str!("../../../agent/skills/saambha-agents/SKILL.md")),
    ("saambha-agents/prs.py", include_str!("../../../agent/skills/saambha-agents/prs.py")),
    ("ui-components/SKILL.md", include_str!("../../../agent/skills/ui-components/SKILL.md")),
];

/// Writes the built-in skills into [dir] afresh, so one the app no longer has goes too.
pub fn write_builtin_skills(dir: &Path) -> std::io::Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    for (file, text) in BUILTIN_SKILLS {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().expect("a skill's folder"))?;
        std::fs::write(path, text)?;
    }
    Ok(())
}

/// The skills folders: the built-in one, then the user's, shared so that choosing others reaches
/// everything that uses them at once.
#[derive(Clone)]
pub struct SkillsDirs {
    builtin: PathBuf,
    user: Arc<std::sync::RwLock<Vec<PathBuf>>>,
}

impl SkillsDirs {
    pub fn new(builtin: PathBuf, user: Vec<PathBuf>) -> SkillsDirs {
        SkillsDirs { builtin, user: Arc::new(std::sync::RwLock::new(user)) }
    }

    /// Every folder, in the order their skills override each other's: later wins.
    pub fn all(&self) -> Vec<PathBuf> {
        std::iter::once(self.builtin.clone()).chain(self.user.read().unwrap().iter().cloned()).collect()
    }

    /// The folder new skills go in: the user's last, else the built-in one.
    pub fn own(&self) -> PathBuf {
        self.user.read().unwrap().last().cloned().unwrap_or_else(|| self.builtin.clone())
    }

    pub fn set(&self, user: Vec<PathBuf>) {
        *self.user.write().unwrap() = user;
    }

    /// Each skill's folder (one with a SKILL.md), by its folder's name: a later folder's wins.
    pub fn skills(&self) -> std::collections::BTreeMap<std::ffi::OsString, PathBuf> {
        self.all().iter().filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().flatten()
            .filter(|entry| entry.path().join("SKILL.md").is_file())
            .map(|entry| (entry.file_name(), entry.path()))
            .collect()
    }
}

/// What each conversation runs with.
pub type Picked = Arc<dyn Fn(&str) -> Picks + Send + Sync>;

/// [picks], whatever the conversation.
pub fn fixed(picks: Picks) -> Picked {
    Arc::new(move |_| picks.clone())
}

impl Harness {
    /// [run]'s answer in [session], else (e.g. it no longer exists) in a new one rather than fail.
    pub async fn resume_or_start<F, Fut>(&self, session: Option<String>, run: F) -> Answer
    where
        F: Fn(Option<String>) -> Fut,
        Fut: std::future::Future<Output = Result<Answer, String>>,
    {
        let resuming = session.is_some();
        let mut outcome = run(session).await;
        if outcome.is_err() && resuming {
            log::warn!("{}: resume failed, retrying in a new session", self.name);
            outcome = run(None).await;
        }
        outcome.unwrap_or_else(Answer::Error)
    }

    /// The prompt file (read each time, so edits apply at once), or the default if there's none, with $names filled in.
    pub fn system_prompt(&self) -> String {
        let template = std::fs::read_to_string(&self.system_prompt_file).unwrap_or_else(|e| match self.default_prompt {
            Some(default) if e.kind() == std::io::ErrorKind::NotFound => default.into(),
            _ => {
                log::error!("Can't read the system prompt {}: {e}", self.system_prompt_file.display());
                String::new()
            }
        });
        let mut vars = self.prompt_vars.clone();
        if let Some(skills) = &self.skills_dir {
            vars.push(("skills_dir".into(), skills.own().to_string_lossy().into()));
        }
        substitute(template.trim(), &vars)
    }

    /// What a run in [conversation] runs with: [options]' picks, else the conversation's.
    pub fn picks_for(&self, conversation: &str, options: &Options) -> Picks {
        options.picks.clone().unwrap_or_else(|| (self.picks)(conversation))
    }

    /// The system prompt a run with [options] has, if any.
    pub fn prompt_for(&self, options: &Options) -> Option<String> {
        match &options.system_prompt {
            Some(prompt) => Some(prompt.clone()),
            None if options.raw => None,
            None => Some(self.system_prompt()),
        }
    }

    /// Whether it has a session of [conversation].
    pub fn knows(&self, conversation: &str) -> bool {
        self.sessions.get(conversation).is_some()
    }

    /// Does [work] once no other command is running in [conversation].
    pub async fn one_at_a_time<T>(&self, conversation: &str, work: impl std::future::Future<Output = T>) -> T {
        let lock = self.locks.lock().unwrap().entry(conversation.to_string()).or_default().clone();
        let _locked = lock.lock().await;
        work.await
    }

    /// Whether a command is running in any conversation.
    pub fn busy(&self) -> bool {
        self.locks.lock().unwrap().values().any(|lock| lock.try_lock().is_err())
    }

    /// Carries [from] on in [to], in a copy of its session as the session [new]: [file] is a session's
    /// file, and what's in it names its session. With [last], a field and its value, the copy ends at the record
    /// that has it.
    pub fn branch(&self, from: &str, to: &str, new: &str, last: Option<(&str, &str)>, file: impl Fn(&str) -> PathBuf) -> Result<(), String> {
        let old = self.sessions.get(from).ok_or("it has no session of the conversation")?;
        let (source, into) = (file(&old), file(new));
        transcript::copy(&source, &into, &old, new, last)
            .map_err(|e| format!("can't copy {} to {}: {e}", source.display(), into.display()))?;
        // The totals are the whole session's.
        let kept = if last.is_some() { self.sessions.write(to, new) } else { self.sessions.fork(from, &old, to, new) };
        kept.inspect_err(|_| {
            let _ = std::fs::remove_file(into);
        })
    }

    /// Runs the agent CLI [cmd] in the workspace, for [conversation], with [input] on its stdin and [env]
    /// added to its environment, passing each JSON event to [handle]. A CLI that can't be run fails as one
    /// that exits saying why.
    pub async fn run(&self, cmd: &[String], conversation: &str, input: UnboundedReceiver<String>, env: &[(&str, &str)], handle: &mut (dyn FnMut(&Value) + Send)) -> RunResult {
        self.run_in(&self.workspace, cmd, conversation, input, env, handle).await
    }

    /// As [run], but in [folder] instead of the workspace.
    pub async fn run_in(&self, folder: &Path, cmd: &[String], conversation: &str, input: UnboundedReceiver<String>, env: &[(&str, &str)],
                        handle: &mut (dyn FnMut(&Value) + Send)) -> RunResult {
        let env = with_conversation(conversation, env);
        let run = process::run_json_events(&self.in_sandbox(cmd, folder, &env), folder, &env, input, self.timeout, handle).await.unwrap_or_else(|e| RunResult {
            code: None,
            stderr: format!("can't run {}: {e}", cmd[0]),
            timed_out: false,
        });
        if run.timed_out {
            log::error!("{} timed out after {}s", self.name, self.timeout.as_secs());
        } else if run.code != Some(0) {
            log::error!("{} exited {:?}: {}", self.name, run.code, run.stderr);
        }
        run
    }

    /// Starts the agent CLI [cmd] in the workspace, for [conversation], with [env] added to its
    /// environment and its stdin and stdout piped, to talk with as it runs.
    pub fn spawn(&self, cmd: &[String], conversation: &str, env: &[(&str, &str)]) -> std::io::Result<tokio::process::Child> {
        let env = with_conversation(conversation, env);
        let cmd = self.in_sandbox(cmd, &self.workspace, &env);
        tokio::process::Command::new(&cmd[0]).args(&cmd[1..]).current_dir(&self.workspace).envs(env)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
            .kill_on_drop(true).spawn()
    }

    /// [cmd] as it runs: in its sandbox, if it has one.
    fn in_sandbox(&self, cmd: &[String], cwd: &Path, env: &[(&str, &str)]) -> Vec<String> {
        self.sandbox.as_ref().map_or_else(|| cmd.to_vec(), |sandbox| sandbox.wrap(cmd, cwd, env))
    }
}

fn with_conversation<'a>(conversation: &'a str, env: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    [(CONVERSATION_VAR, conversation)].into_iter().chain(env.iter().copied()).collect()
}

/// [template] with each $name or ${name} in [vars] filled in, and $$ as $; other $s are left as they are.
pub fn substitute(template: &str, vars: &[(String, String)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix('$') {
            out.push('$');
            rest = after;
            continue;
        }
        let braced = rest.starts_with('{');
        let name_start = usize::from(braced);
        let name_len = rest[name_start..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len() - name_start);
        let name = &rest[name_start..name_start + name_len];
        let end = name_start + name_len + usize::from(braced);
        match vars.iter().find(|(var, _)| var == name) {
            Some((_, value)) if !braced || rest[name_start + name_len..].starts_with('}') => {
                out.push_str(value);
                rest = &rest[end..];
            }
            _ => out.push('$'),
        }
    }
    out.push_str(rest);
    out
}

/// The skill whose SKILL.md is at [path], if it's one: reading it is using the skill.
fn skill_in(path: &str) -> Option<&str> {
    let mut parts = path.rsplit('/');
    (parts.next() == Some("SKILL.md")).then(|| parts.next()).flatten().filter(|name| !name.is_empty())
}

/// A tool use as the chat lists it: "skill spotify" for a skill (read or called), else the tool and
/// what it's given, e.g. "bash: pactl list sinks", or the description Claude Code gives its commands.
pub fn step(tool: &str, args: &Value) -> ToolUse {
    let path = args["path"].as_str().or(args["file_path"].as_str()).unwrap_or_default();
    let skill = match tool {
        "Skill" => args["skill"].as_str(),
        _ if tool.eq_ignore_ascii_case("read") => skill_in(path),
        _ => None,
    };
    if let Some(skill) = skill {
        return ToolUse { what: format!("skill {skill}"), command: None };
    }
    let given = ["description", "command", "path", "file_path", "pattern", "query", "url"].into_iter()
        .find_map(|key| args[key].as_str()).map(str::trim).filter(|given| !given.is_empty());
    let what = match given {
        Some(given) => match given.split_once('\n') {
            Some((first, _)) => format!("{tool}: {} …", first.trim_end()),
            None => format!("{tool}: {given}"),
        },
        None => tool.to_string(),
    };
    ToolUse { what, command: args["command"].as_str().map(str::to_string) }
}

/// The first line of [stderr] that says something, else that [name] exited with [code].
pub fn why_it_failed(name: &str, run: &RunResult) -> String {
    run.stderr.lines().find(|line| !line.trim().is_empty()).map(str::to_string)
        .unwrap_or_else(|| format!("{name} exited with code {}", run.code.map_or("none".to_string(), |c| c.to_string())))
}

#[cfg(test)]
pub mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::*;

    impl From<&str> for ToolUse {
        fn from(what: &str) -> ToolUse {
            ToolUse { what: what.into(), command: None }
        }
    }

    /// The step of a bash [command] of one line.
    pub fn bash(command: &str) -> Event {
        Event::ToolUse(ToolUse { what: format!("bash: {command}"), command: Some(command.into()) })
    }

    // CHAT-5
    #[test]
    fn a_step_keeps_the_whole_command_it_runs() {
        let command = "cat <<EOF > a\nhi\nEOF\n";
        assert_eq!(step("Bash", &json!({"command": command, "description": "Write a"})).command.as_deref(), Some(command));
        assert_eq!(step("read", &json!({"path": "/notes.md"})).command, None);
    }

    #[test]
    fn a_step_is_the_tool_and_what_its_given() {
        assert_eq!(step("bash", &json!({"command": "pactl list sinks", "timeout": 5})).what, "bash: pactl list sinks");
        assert_eq!(step("edit", &json!({"path": "notes.md", "edits": []})).what, "edit: notes.md");
        assert_eq!(step("Bash", &json!({"command": "pactl list sinks", "description": "List the sinks"})).what, "Bash: List the sinks");
        assert_eq!(step("bash", &json!({"command": "cat <<EOF > a\nhi\nEOF"})).what, "bash: cat <<EOF > a …");
        assert_eq!(step("TodoWrite", &json!({"todos": []})).what, "TodoWrite");
    }

    #[test]
    fn a_step_into_a_skill_is_the_skill() {
        assert_eq!(step("read", &json!({"path": "/skills/spotify/SKILL.md"})).what, "skill spotify");
        assert_eq!(step("Read", &json!({"file_path": "/skills/spotify/SKILL.md"})).what, "skill spotify");
        assert_eq!(step("Skill", &json!({"skill": "spotify"})).what, "skill spotify");
        assert_eq!(step("read", &json!({"path": "/notes.md"})).what, "read: /notes.md");
    }

    /// The real agent workspace, in the repo.
    pub fn real_workspace() -> PathBuf {
        crate::settings::repo(&crate::settings::root()).join("agent")
    }

    /// A fake agent CLI from tests/fakes (see each one's header).
    pub fn fake(name: &str) -> String {
        crate::settings::root().join("tests/fakes").join(name).to_string_lossy().into_owned()
    }

    /// A throwaway workspace, with the sample skills in workspace/skills, where the fake CLIs log their
    /// calls and read what to do.
    pub struct Fakes {
        pub dir: tempfile::TempDir,
        pub workspace: PathBuf,
    }

    #[derive(Debug, serde::Deserialize)]
    pub struct Call {
        pub args: Vec<String>,
        pub cwd: PathBuf,
        /// The SAAMBHA_CONVERSATION it ran with.
        pub conversation: String,
        /// What it read on its stdin.
        pub input: String,
        /// The CODEX_HOME it ran with (the fake codex logs it).
        #[serde(default)]
        pub codex_home: String,
        /// What the fake agy saw where it ran: its prompt (AGENTS.md), skills, MCP servers, and whether
        /// its hooks denied it run_command.
        #[serde(default)]
        pub prompt: Option<String>,
        #[serde(default)]
        pub skills: Vec<String>,
        #[serde(default)]
        pub mcp_servers: serde_json::Value,
        #[serde(default)]
        pub run_command_denied: bool,
    }

    impl Call {
        /// The argument after [flag].
        pub fn after(&self, flag: &str) -> &str {
            let at = self.args.iter().position(|a| a == flag).unwrap_or_else(|| panic!("no {flag} in {:?}", self.args));
            &self.args[at + 1]
        }
    }

    impl Default for Fakes {
        fn default() -> Fakes {
            let dir = tempfile::tempdir().unwrap();
            let workspace = dir.path().join("workspace");
            copy_dir(&crate::settings::root().join("tests/fixtures/skills"), &workspace.join("skills"));
            std::fs::create_dir(workspace.join("claude_config")).unwrap(); // the fake CLI's isolated home
            std::fs::write(dir.path().join("system-prompt.md"), "Be Saambha in $workspace.\n").unwrap();
            Fakes { dir, workspace }
        }
    }

    impl Fakes {

        /// What the fake [cli] does from now on.
        pub fn set_mode(&self, cli: &str, mode: &str) {
            std::fs::write(self.workspace.join(format!("{cli}_mode")), mode).unwrap();
        }

        /// Ends the tool that [file] keeps a fake CLI at once [text] has reached it, as its [log] says.
        pub async fn end_tool_once_given(&self, file: &str, log: &str, text: &str) {
            let log = self.workspace.join(log);
            crate::services::fakes::soon(|| std::fs::read_to_string(&log).is_ok_and(|log| log.contains(text))).await;
            std::fs::remove_file(self.workspace.join(file)).unwrap();
        }

        pub fn calls(&self, cli: &str) -> Vec<Call> {
            let log = std::fs::read_to_string(self.workspace.join(format!("{cli}_calls.jsonl"))).unwrap_or_default();
            log.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
        }
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &to.join(entry.file_name()));
            } else {
                std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
            }
        }
    }

    /// A harness named [name], with its sessions in the throwaway folder.
    pub fn harness(fakes: &Fakes, name: &'static str, model: &str, effort: &str) -> Harness {
        Harness {
            name,
            workspace: fakes.workspace.clone(),
            system_prompt_file: fakes.dir.path().join("system-prompt.md"),
            default_prompt: Some(BUILTIN_SYSTEM_PROMPT),
            prompt_vars: vec![("workspace".into(), "/workspace".into())],
            skills_dir: Some(SkillsDirs::new(fakes.dir.path().join("builtin-skills"), vec![fakes.workspace.join("skills")])),
            picks: fixed(Picks { harness: name.into(), model: model.into(), effort: effort.into() }),
            sessions: Sessions::new(fakes.dir.path().join("harness-sessions").join(name)),
            timeout: Duration::from_secs(5),
            sandbox: None,
            locks: Default::default(),
        }
    }

    #[test]
    fn a_new_skills_folder_reaches_the_prompt_at_once() {
        let fakes = Fakes::default();
        let base = harness(&fakes, "claude", "opus", "low");
        std::fs::write(&base.system_prompt_file, "skills in $skills_dir").unwrap();
        base.skills_dir.as_ref().unwrap().set(vec!["/home/me/first".into(), "/home/me/chosen".into()]);
        assert_eq!(base.system_prompt(), "skills in /home/me/chosen");
    }

    // SKILL-8
    #[test]
    fn a_workspace_without_a_prompt_gets_the_built_in_one_filled_in() {
        let fakes = Fakes::default();
        let base = harness(&fakes, "agy", "gemini", "low");
        assert_eq!(base.system_prompt(), "Be Saambha in /workspace.");

        std::fs::remove_file(&base.system_prompt_file).unwrap();

        let prompt = base.system_prompt();
        assert!(prompt.starts_with("You are Saambha"), "{prompt}");
        assert!(prompt.contains("You work in /workspace;"), "{prompt}");
    }

    // SKILL-8
    #[test]
    fn a_prompt_that_cant_be_read_isnt_replaced_by_the_built_in_one() {
        let fakes = Fakes::default();
        let base = harness(&fakes, "agy", "gemini", "low");
        std::fs::write(&base.system_prompt_file, [0xff]).unwrap(); // not UTF-8

        assert_eq!(base.system_prompt(), "");
    }

    // SKILL-4, SKILL-6
    #[test]
    fn the_built_in_skills_are_written_afresh_match_the_repos_and_say_when_to_use_them() {
        let dir = tempfile::tempdir().unwrap();
        let builtin = dir.path().join("skills");
        std::fs::create_dir_all(builtin.join("dropped")).unwrap();

        write_builtin_skills(&builtin).unwrap();

        assert!(!builtin.join("dropped").exists());
        let repo = crate::settings::repo(&crate::settings::root()).join("agent/skills");
        let folders = |dir: &Path| std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(folders(&builtin), folders(&repo));
        let skills = builtin::skills::find(SkillsDirs::new(builtin.clone(), Vec::new()).skills().into_values());
        assert_eq!(skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
                   ["artifacts", "background-work", "create-skill", "memory", "saambha-agents", "ui-components"]);
        for skill in skills {
            assert_eq!(skill.location, builtin.join(&skill.name).join("SKILL.md"));
            assert!(skill.description.contains("Use "), "{}", skill.name);
        }
        let mut files = 0;
        for skill in std::fs::read_dir(&repo).unwrap() {
            for file in std::fs::read_dir(skill.unwrap().path()).unwrap() {
                let file = file.unwrap().path();
                let shipped = builtin.join(file.strip_prefix(&repo).unwrap());
                assert_eq!(std::fs::read(&shipped).ok(), Some(std::fs::read(&file).unwrap()), "{}", file.display());
                files += 1;
            }
        }
        assert_eq!(files, BUILTIN_SKILLS.len());
    }

    // SKILL-1, SKILL-2
    #[test]
    fn a_later_skills_folder_overrides_a_skill_of_the_same_name_and_a_missing_one_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let skill = |folder: &str, name: &str| {
            std::fs::create_dir_all(dir.path().join(folder).join(name)).unwrap();
            std::fs::write(dir.path().join(folder).join(name).join("SKILL.md"), "").unwrap();
        };
        skill("builtin", "agents");
        skill("builtin", "music");
        skill("mine", "music");
        skill("shared", "alarms");
        std::fs::create_dir_all(dir.path().join("mine/notes")).unwrap(); // no SKILL.md: not a skill
        let dirs = SkillsDirs::new(dir.path().join("builtin"), ["mine", "gone", "shared"].map(|d| dir.path().join(d)).to_vec());

        let skills: Vec<_> = dirs.skills().into_iter().map(|(name, path)| (name.into_string().unwrap(), path)).collect();

        assert_eq!(skills, [("agents".into(), dir.path().join("builtin/agents")), ("alarms".into(), dir.path().join("shared/alarms")),
                            ("music".into(), dir.path().join("mine/music"))]);
    }

    fn vars() -> Vec<(String, String)> {
        vec![("workspace".into(), "/repo/agent".into()), ("skills_dir".into(), "/home/me/skills".into())]
    }

    #[test]
    fn the_prompts_names_are_filled_in() {
        assert_eq!(substitute("in $workspace/src, skills in ${skills_dir}/x", &vars()), "in /repo/agent/src, skills in /home/me/skills/x");
    }

    // SKILL-8
    #[test]
    fn the_system_prompt_fits_its_budget_and_points_to_every_built_in_skill() {
        // None holds another, so each is found only where its own $name was.
        let vars = ["workspace", "app", "repo", "skills_dir"].map(|name| (name.to_string(), format!("/{name}/{}", "p".repeat(160))));

        let prompt = substitute(BUILTIN_SYSTEM_PROMPT, &vars);

        assert!(BUILTIN_SYSTEM_PROMPT.len() <= 3072, "{} bytes before its paths", BUILTIN_SYSTEM_PROMPT.len());
        assert!(prompt.len() <= 4096, "{} bytes", prompt.len());
        for (name, path) in &vars {
            assert!(prompt.contains(path) && !prompt.contains(&format!("${name}")), "{name}");
        }
        assert!(prompt.contains(&format!("; `saambha` in the skills is `{}/target/release/saambha`.\n", vars[1].1)));
        let (_, agents) = BUILTIN_SKILLS.iter().find(|(file, _)| *file == "saambha-agents/SKILL.md").unwrap();
        assert!(agents.contains(&format!("\nsaambha restart --open-conversation ${CONVERSATION_VAR} --prompt \"")));
        for (file, _) in BUILTIN_SKILLS.iter().filter(|(file, _)| file.ends_with("/SKILL.md")) {
            let skill = skill_in(file).unwrap();
            assert!(prompt.contains(&format!("\n- {skill}: ")), "{skill}");
        }
        let pointed = prompt.lines().find_map(|line| line.strip_prefix("- ")?.strip_suffix(": read ui-components before using any.")).unwrap();
        let mut named: Vec<_> = pointed.split(", ").chain(["text", "choices"]).collect();
        let schema = serde_json::json!(schemars::schema_for!(reply::Document));
        let mut kinds: Vec<_> = schema["$defs"]["Component"]["oneOf"].as_array().unwrap().iter()
            .map(|kind| kind["properties"]["type"]["const"].as_str().unwrap()).chain(["ref"]).collect();
        named.sort_unstable();
        kinds.sort_unstable();
        assert_eq!(named, kinds);
    }

    // SKILL-9
    #[test]
    fn the_memory_skill_says_where_memories_are_kept() {
        let (_, memory) = BUILTIN_SKILLS.iter().find(|(file, _)| *file == "memory/SKILL.md").unwrap();
        assert!(memory.contains("`~/.local/share/saambha/memories.md`"));
    }

    #[test]
    fn other_dollars_are_left_alone() {
        assert_eq!(substitute("costs $5, $HOME, $$workspace, ${nope}, end $", &vars()), "costs $5, $HOME, $workspace, ${nope}, end $");
    }

    #[test]
    fn a_skill_is_named_by_its_folder() {
        assert_eq!(skill_in("/home/me/skills/spotify/SKILL.md"), Some("spotify"));
        assert_eq!(skill_in("spotify/SKILL.md"), Some("spotify"));
        assert_eq!(skill_in("/home/me/notes.md"), None);
    }

    #[test]
    fn a_branch_carries_on_in_a_copy_of_the_session_named_anew() {
        let fakes = Fakes::default();
        let base = harness(&fakes, "claude", "haiku", "low");
        let file = |session: &str| fakes.dir.path().join(format!("{session}.jsonl"));
        std::fs::write(file("a1"), r#"{"sessionId":"a1","text":"hi"}
{"sessionId":"a1","message":{"type":"tool_result","content":"a1","sessionId":"a1"}}
"#).unwrap();
        base.sessions.set("c1", "a1");

        base.branch("c1", "c2", "b2", None, file).unwrap();

        let copy = std::fs::read_to_string(file("b2")).unwrap();
        let records: Vec<Value> = copy.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(records, [
            serde_json::json!({"sessionId":"b2","text":"hi"}),
            serde_json::json!({"sessionId":"b2","message":{"type":"tool_result","content":"a1","sessionId":"a1"}}),
        ]);
        assert_eq!(base.sessions.get("c2").as_deref(), Some("b2"));
        assert!(base.branch("c3", "c4", "d4", None, file).is_err()); // no session to copy
        base.sessions.set("c5", "gone");
        assert!(base.branch("c5", "c6", "f6", None, file).is_err()); // its file is missing
        assert_eq!(base.sessions.get("c6"), None);
    }

    #[test]
    fn branching_preserves_other_lines_and_discards_partial_copies() {
        let fakes = Fakes::default();
        let base = harness(&fakes, "claude", "haiku", "low");
        let file = |id: &str| fakes.dir.path().join(format!("{id}.jsonl"));
        base.sessions.set("c1", "old");
        let mut bytes = "not json\r\n".repeat(2000).into_bytes();
        bytes.push(0xff);
        std::fs::write(file("old"), &bytes).unwrap();
        assert!(base.branch("c1", "c2", "new", None, file).is_err());
        assert!(!file("new").exists());
        assert!(!base.knows("c2"));

        bytes.pop();
        bytes.extend_from_slice(br#"{ "sessionId": "other" }"#);
        std::fs::write(file("old"), &bytes).unwrap();
        base.branch("c1", "c2", "new", None, file).unwrap();
        assert_eq!(std::fs::read(file("new")).unwrap(), bytes);
    }

    #[tokio::test]
    async fn a_sandboxed_cli_runs_in_its_sandbox_and_knows_its_conversation() {
        let fakes = Fakes::default();
        let w = sandbox::tests::world();
        let mut base = harness(&fakes, "claude", "haiku", "low");
        base.workspace = w.path("rw");
        base.sandbox = Some(Arc::new(w.sandbox.clone()));
        let script = format!(r#"printf '{{"secret": "%s", "conversation": "%s"}}\n' "$(cat {} 2>/dev/null)" "${CONVERSATION_VAR}""#, w.path("home/secret").display());

        let mut events = Vec::new();
        let run = base.run(&["sh".into(), "-c".into(), script], "c1", process::only(""), &[], &mut |e| events.push(e.clone())).await;

        assert_eq!(run.code, Some(0), "{}", run.stderr);
        assert_eq!(events, [serde_json::json!({"secret": "", "conversation": "c1"})]);
    }

    #[tokio::test]
    async fn commands_wait_only_for_those_in_their_own_conversation() {
        let fakes = Fakes::default();
        let base = harness(&fakes, "claude", "haiku", "low");
        let (release, released) = tokio::sync::oneshot::channel::<()>();
        let first = base.one_at_a_time("c1", async { released.await.unwrap() });
        tokio::pin!(first);
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(base.busy());

        let beside = base.one_at_a_time("c2", async { "ran" });
        assert_eq!(futures_util::FutureExt::now_or_never(beside), Some("ran"));
        let after = base.one_at_a_time("c1", async { "ran" });
        tokio::pin!(after);
        assert!(futures_util::poll!(&mut after).is_pending());

        release.send(()).unwrap();
        first.await;
        assert_eq!(after.await, "ran");
        assert!(!base.busy());
    }

    #[test]
    fn why_it_failed_is_its_first_words_on_stderr() {
        let run = RunResult { code: Some(1), stderr: "\nNot logged in\nmore".into(), timed_out: false };

        assert_eq!(why_it_failed("claude", &run), "Not logged in");
        assert_eq!(why_it_failed("claude", &RunResult { stderr: String::new(), ..run }), "claude exited with code 1");
    }
}
