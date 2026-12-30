//! The composition root for everything but the UI (main.rs wires that): the only place that wires the
//! real implementations together.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::net::TcpListener;

use crate::artifacts::Artifacts;
use crate::agent::SkillsDirs;
use crate::agent::agy::Agy;
use crate::agent::builtin::chat::OpenAiChat;
use crate::agent::builtin::mcp::Mcp;
use crate::agent::builtin::tools::Tools;
use crate::agent::builtin::Builtin;
use crate::agent::claude_code::ClaudeCode;
use crate::agent::codex::Codex;
use crate::agent::sessions::{self, Sessions};
use crate::agent::harnesses::{Agent, Harnesses, Models};
use crate::agent::preferences::{AutoCompact, Picks, Preferences};
use crate::agent::{Assistant, Harness, Picked, fixed};
use crate::server::{api, https};
use crate::titles::Titler;
use crate::database::Database;
use crate::history::ChatHistory;
use crate::logs::LogFile;
use crate::open_conversation::OpenConversation;
use crate::agent::model::activity::{self, HeavyTaskDetector};
use crate::agent::model::ollama::OllamaClient;
use crate::agent::model::warden::ModelWarden;
use crate::services::Services;
use crate::services::shell::Sh;
use crate::settings::Settings;
use crate::status::Status;
use crate::voice_output::narrator::Narrator;
use crate::voice_input::whisper::Whisper;

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("a time after 1970").as_secs_f64()
}

/// What the harness [name] runs with, as settings set it.
fn picks(settings: &Settings, name: &str) -> Picks {
    let model = match name {
        "builtin" => &settings.builtin_model,
        "agy" => &settings.agy_model,
        "codex" => &settings.codex_model,
        _ => &settings.claude_model,
    };
    Picks { harness: name.into(), model: model.clone(), effort: settings.effort.clone() }
}

/// The built-in skills, written out for the harnesses to read, then the user's.
fn skills_dirs(settings: &Settings) -> SkillsDirs {
    if let Err(e) = crate::agent::write_builtin_skills(&settings.builtin_skills_dir) {
        log::error!("Can't write the built-in skills to {}: {e}", settings.builtin_skills_dir.display());
    }
    SkillsDirs::new(settings.builtin_skills_dir.clone(), settings.skills_dir.clone())
}

/// The agent harness [name], each conversation running with what [picks] gives it, compacting conversations past
/// [auto_compact], its skills in [skills_dir].
pub fn harness(settings: &Settings, name: &str, picks: Picked, auto_compact: &Arc<AutoCompact>, skills_dir: &SkillsDirs) -> Result<Arc<dyn Assistant>, String> {
    let base = |name| Harness {
        name,
        workspace: settings.workspace.clone(),
        system_prompt_file: settings.system_prompt_file(),
        default_prompt: Some(crate::agent::BUILTIN_SYSTEM_PROMPT),
        // $names the system prompt can use
        prompt_vars: vec![
            ("workspace".into(), settings.workspace.to_string_lossy().into()),
            ("app".into(), crate::settings::root().to_string_lossy().into()),
            ("repo".into(), crate::settings::repo(&crate::settings::root()).to_string_lossy().into()),
        ],
        skills_dir: Some(skills_dir.clone()),
        picks: picks.clone(),
        sessions: Sessions::new(settings.harness_sessions_dir.join(name)),
        timeout: Duration::from_secs(settings.agent_timeout),
        sandbox: None,
        locks: Default::default(),
    };
    match name {
        "builtin" => Ok(Arc::new(Builtin {
            base: base("builtin"),
            chat: Arc::new(OpenAiChat::new(&settings.ollama_url)),
            tools: Tools::new(settings.workspace.clone(), crate::settings::home(), std::env::temp_dir(), None),
            mcp: Mcp { http: crate::http::client().build().expect("an HTTP client"), workspace: settings.workspace.clone() },
            session_dir: settings.builtin_session_dir.clone(),
            new_session_id: Box::new(sessions::uuid),
            new_point: Box::new(sessions::uuid),
            ollama: Arc::new(OllamaClient::new(&settings.ollama_url, Duration::from_secs(10))),
            auto_compact: auto_compact.clone(),
        })),
        "agy" => Ok(Arc::new(Agy {
            base: Harness { workspace: settings.agy_workspace.clone(), ..base("agy") },
            binary: settings.agy_bin.clone(),
            guard: settings.agy_guard(),
            settings: settings.agy_settings.clone(),
        })),
        "claude" => Ok(Arc::new(ClaudeCode::new(base("claude"), settings.claude_bin.clone(), Box::new(sessions::uuid)))),
        "codex" => Ok(Arc::new(Codex {
            base: base("codex"),
            structured_reply: true,
            tools: true,
            binary: settings.codex_bin.clone(),
            home: settings.codex_home.clone(),
            user_home: user_codex(),
            auth: Some(user_codex().join("auth.json")),
        })),
        other => Err(format!("Unknown harness {other:?}: use \"builtin\", \"agy\", \"claude\" or \"codex\"")),
    }
}

/// The user's own Codex folder, with their login.
fn user_codex() -> PathBuf {
    crate::settings::home().join(".codex")
}

/// The agents of Saambha's repo and settings.agent_repos, working as settings say.
fn team(settings: &Settings) -> crate::agents::team::Team {
    let home = crate::settings::home();
    let mut repos = vec![crate::settings::repo(&crate::settings::root())];
    repos.extend(settings.agent_repos.split(',').map(str::trim).filter(|r| !r.is_empty())
        .map(|r| r.strip_prefix("~/").map_or_else(|| PathBuf::from(r), |rest| home.join(rest))));
    let models = ["builtin", "agy", "claude", "codex"].into_iter().map(|name| (name.to_string(), picks(settings, name).model)).collect();
    let settings = settings.clone();
    crate::agents::team::Team::new(repos, settings.agents_dir.clone(), Box::new(move |agent, workspace, prompt, state| {
        agent_assistant(&settings, agent, workspace, prompt, state)
    }), models)
}

/// [agent]'s assistant for a task in [workspace], told [prompt], in its sandbox, its state in [state].
fn agent_assistant(settings: &Settings, agent: &crate::agents::Agent, workspace: &Path, prompt: &str, state: &Path)
                   -> Result<Arc<dyn Assistant>, String> {
    use crate::agents::sandbox::{Places, claude_config, codex_home, credentials, sandbox};
    let definition = &agent.definition;
    let home = crate::settings::home();
    let runtime_dir = crate::settings::runtime_dir();
    let sandbox = sandbox(definition, workspace, state, &Places { home: home.clone(), runtime_dir })?;
    let task = workspace.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let prompt_file = state.join("prompts").join(format!("{task}.md"));
    let made = std::fs::create_dir_all(prompt_file.parent().expect("its folder")).and_then(|_| std::fs::write(&prompt_file, prompt));
    made.map_err(|e| format!("can't set {} up in {}: {e}", definition.name, state.display()))?;
    let harness = match definition.harness.as_str() {
        "claude" => "claude",
        "codex" => "codex",
        other => return Err(format!("{} runs in {other:?}: agents run in \"claude\" or \"codex\"", definition.name)),
    };
    let base = agent_base(settings, harness, definition, workspace, state, prompt_file, sandbox);
    if harness == "codex" {
        // Codex finds its login in its home: the user's own, shared, when it's given.
        let auth = definition.credentials.iter().any(|login| login == "codex").then(|| credentials("codex", &home)).transpose()?;
        return Ok(Arc::new(Codex { base, structured_reply: false, tools: true, binary: settings.codex_bin.clone(), home: codex_home(state), user_home: user_codex(), auth }));
    }
    let config = claude_config(state);
    std::fs::create_dir_all(&config).map_err(|e| format!("can't set {} up in {}: {e}", definition.name, state.display()))?;
    for login in definition.credentials.iter().filter(|login| *login == "claude") {
        // Claude Code finds its login in its config folder: the user's own, shared.
        let link = config.join(".credentials.json");
        if std::fs::symlink_metadata(&link).is_err() {
            std::os::unix::fs::symlink(credentials(login, &home)?, &link).map_err(|e| format!("can't give {} its login: {e}", definition.name))?;
        }
    }
    Ok(Arc::new(ClaudeCode::agent(base, settings.claude_bin.clone(), &definition.tools, &config, Box::new(sessions::uuid))))
}

/// What [definition]'s harness [name] shares with the others: its prompt only ever its own, in [prompt_file].
fn agent_base(settings: &Settings, name: &'static str, definition: &crate::agents::definition::Definition, workspace: &Path, state: &Path,
              prompt_file: PathBuf, sandbox: crate::agent::sandbox::Sandbox) -> Harness {
    Harness {
        name,
        workspace: workspace.to_path_buf(),
        system_prompt_file: prompt_file,
        default_prompt: None,
        prompt_vars: Vec::new(),
        skills_dir: None,
        picks: fixed(Picks { model: definition.model.clone().unwrap_or_else(|| picks(settings, name).model), ..picks(settings, name) }),
        sessions: Sessions::new(state.join("sessions")),
        timeout: definition.time.unwrap_or(Duration::from_secs(settings.agent_timeout)),
        sandbox: Some(Arc::new(sandbox)),
        locks: Default::default(),
    }
}

/// The harness settings.harness names, as settings set it up.
pub fn configured_harness(settings: &Settings) -> Result<Arc<dyn Assistant>, String> {
    let auto_compact = Arc::new(AutoCompact::new(Arc::new(Preferences::new(settings.preferences_file.clone())), settings.auto_compact));
    harness(settings, &settings.harness, fixed(picks(settings, &settings.harness)), &auto_compact, &skills_dirs(settings))
}

/// Every harness, each knowing the program it runs, so the chat offers those installed and Settings all.
fn harnesses(settings: &Settings, preferences: Arc<Preferences>, auto_compact: &Arc<AutoCompact>, skills_dir: &SkillsDirs) -> Result<Harnesses, String> {
    let mut agents = Vec::new();
    for name in ["builtin", "agy", "claude", "codex"] {
        let binary = match name {
            "claude" => Some(&settings.claude_bin),
            "agy" => Some(&settings.agy_bin),
            "codex" => Some(&settings.codex_bin),
            _ => None,
        }.map(PathBuf::from);
        let (models, efforts): (Models, &'static [&'static str]) = match name {
            "builtin" => (Models::Local(Arc::new(OllamaClient::new(&settings.ollama_url, Duration::from_secs(10)))), &["off", "low", "medium", "high"]),
            "agy" => (Models::Agy(vec![settings.agy_bin.clone(), "models".into()]), &["low", "medium", "high"]),
            "codex" => (Models::Codex(settings.codex_bin.clone()), &["low", "medium", "high", "xhigh"]),
            _ => (Models::Claude(settings.claude_bin.clone()), &["low", "medium", "high"]),
        };
        let picks = picks(settings, name);
        agents.push(Agent { name, assistant: harness(settings, name, preferences.picked(picks.clone()), auto_compact, skills_dir)?, model: picks.model, models, efforts, binary });
    }
    Harnesses::new(agents, &settings.harness, &settings.effort, preferences)
}

/// For the builtin harness's local model: keeps it loaded except while something heavy runs, or another
/// harness is in use, following a switch of its model.
fn model_warden(settings: &Settings, services: &Arc<Services>) -> Option<Arc<ModelWarden>> {
    let builtin = services.harnesses.get("builtin")?;
    let (model, assistant) = (services.harnesses.local_model(), builtin.assistant.clone());
    let (in_use, status) = (services.clone(), services.status.clone());
    let (gpu_mb, ram_mb, load) = (settings.heavy_gpu_mb, settings.heavy_min_free_ram_mb, settings.heavy_cpu_load);
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let detector = HeavyTaskDetector::new(vec![
        activity::gpu_memory_hog(gpu_mb, activity::nvidia_gpu_memory),
        activity::low_memory(ram_mb, activity::available_memory_mb),
        activity::high_cpu_load(load, cores, activity::load_average),
    ]);
    let started = Instant::now();
    Some(Arc::new(ModelWarden::new(
        Arc::new(OllamaClient::new(&settings.ollama_url, Duration::from_secs(120))),
        model,
        Arc::new(move || detector.heavy_task()),
        move || assistant.busy(),
        move || in_use.harnesses.picks(in_use.open.shown().as_deref()).harness == "builtin",
        move |reason| status.set_model_cold(reason),
        settings.heavy_resume_after as f64,
        move || started.elapsed().as_secs_f64(),
    )))
}

/// The services, [headless] or for the desktop: a restart keeps to which.
pub fn services(settings: &Settings, headless: bool) -> Result<Arc<Services>, String> {
    let status = Arc::new(Status::new());
    let speaking = status.clone();
    let preferences = Arc::new(Preferences::new(settings.preferences_file.clone()));
    let auto_compact = Arc::new(AutoCompact::new(preferences.clone(), settings.auto_compact));
    let skills_dir = skills_dirs(settings);
    let harnesses = harnesses(settings, preferences.clone(), &auto_compact, &skills_dir)?;
    let database = Arc::new(Database::open(&settings.database, &settings.database_tuning())?);
    let titler = Arc::new(Titler { chat: Arc::new(OpenAiChat::new(&settings.ollama_url)) });
    let subtasks = crate::subtasks::Subtasks::new(settings.subtasks_file.clone());
    subtasks.adopt(&settings.agents_dir.join("tasks.json"));
    Ok(Arc::new(Services {
        settings: Arc::new(settings.clone()),
        team: team(settings),
        subtasks,
        skills_dir: skills_dir.clone(),
        refs_dir: settings.refs_dir.clone(),
        on_done_timeout: Duration::from_secs(settings.on_done_timeout),
        reply_tries: settings.reply_tries,
        auto_compact: auto_compact.clone(),
        harnesses,
        tasks: crate::tasks::Tasks::new(database.clone(), {
            let (settings, auto_compact) = (settings.clone(), auto_compact.clone());
            Box::new(move |picks| harness(&settings, &picks.harness, fixed(picks.clone()), &auto_compact, &skills_dir))
        }, now),
        shell: Box::new(Sh { binary: "sh".into() }),
        runs: crate::runs::Runs::new(status.clone()),
        commands: Default::default(),
        watches: crate::watches::Watches::new(status.clone()),
        restart: Box::new(move |args| {
            use std::os::unix::process::CommandExt;
            // Once rebuilt, this program's file is a new one: /proc/self/exe names the old, " (deleted)".
            let exe = std::env::current_exe().expect("this program's path");
            let exe = exe.to_str().and_then(|p| p.strip_suffix(" (deleted)")).map_or(exe.clone(), std::path::PathBuf::from);
            let mut command = std::process::Command::new(exe);
            for var in crate::settings::OWN_VARS.get().into_iter().flatten() {
                command.env_remove(var);
            }
            log::error!("Can't restart: {}", command.args(crate::settings::restart_args(args, headless)).exec());
        }),
        preferences: preferences.clone(),
        speaker: Arc::new(Narrator::new(preferences, &settings.piper_bin, &settings.piper_voice, &settings.aplay_bin, move |on| speaking.set_speaking(on))),
        status,
        open: OpenConversation::new(settings.conversation_file.clone(), settings.conversation_ttl as f64, now),
        new_conversation_id: Box::new(sessions::uuid),
        replies: Default::default(),
        history: ChatHistory::new(database.clone(), now),
        artifacts: Artifacts::new(database, settings.artifact_max_versions, now),
        artifact_chats: crate::artifact_chats::ArtifactChats::new(settings.artifact_chats_file.clone()),
        titler,
        log: LogFile::new(settings.log_file.clone(), settings.log_view_bytes),
        transcriber: Box::new(Whisper { binary: settings.whisper_bin.clone(), model: settings.whisper_model.clone() }),
    }))
}

/// Starts serving on the current runtime: the services, which the dot shows and asks things of too, and the
/// scheduled tasks, whose commands can ask things of them once it does.
pub async fn start(settings: &Settings, services: Arc<Services>) -> Result<(), String> {
    let tls = https::tls(&settings.cert_file, &settings.key_file)?;
    let address = SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, settings.port));
    let listener = TcpListener::bind(address).await.map_err(|e| format!("Can't serve on port {}: {e}", settings.port))?;
    log::info!("Starting on https://127.0.0.1:{} with the {} harness", settings.port, settings.harness);
    tokio::spawn(https::serve(listener, tls, api::router(services.clone())));
    tokio::spawn(services.clone().keep_schedule());
    if let Some(warden) = model_warden(settings, &services) {
        warden.start(Duration::from_secs(settings.heavy_check_interval));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use super::*;

    /// Default settings with [overrides] (SAAMBHA_ left off), and the workspace and skills in [dir].
    fn settings(dir: &tempfile::TempDir, overrides: &[(&str, &str)]) -> Settings {
        std::fs::write(dir.path().join("system-prompt.md"), "Work in $workspace, skills in $skills_dir.").unwrap();
        let mut vars: HashMap<String, String> = overrides.iter().map(|(k, v)| (format!("SAAMBHA_{k}"), v.to_string())).collect();
        vars.insert("SAAMBHA_WORKSPACE".into(), dir.path().to_string_lossy().into());
        vars.insert("SAAMBHA_AGY_WORKSPACE".into(), dir.path().join("agy").to_string_lossy().into());
        vars.insert("SAAMBHA_AGY_SETTINGS".into(), dir.path().join("agy-settings.json").to_string_lossy().into());
        vars.insert("SAAMBHA_CODEX_HOME".into(), dir.path().join("codex").to_string_lossy().into());
        vars.entry("SAAMBHA_SKILLS_DIR".into()).or_insert(dir.path().join("skills").to_string_lossy().into());
        Settings::new(dir.path(), dir.path(), |name| vars.get(name).cloned()).unwrap()
    }

    fn auto_compact(settings: &Settings) -> Arc<AutoCompact> {
        Arc::new(AutoCompact::new(Arc::new(Preferences::new(settings.preferences_file.clone())), settings.auto_compact))
    }

    #[test]
    fn the_four_harnesses_are_there_and_no_others() {
        let dir = tempfile::tempdir().unwrap();

        let settings = settings(&dir, &[]);

        for name in ["builtin", "agy", "claude", "codex"] {
            assert!(harness(&settings, name, fixed(picks(&settings, name)), &auto_compact(&settings), &skills_dirs(&settings)).is_ok(), "{name}");
        }
        assert_eq!(harness(&settings, "pi", fixed(picks(&settings, "pi")), &auto_compact(&settings), &skills_dirs(&settings)).err(),
                   Some("Unknown harness \"pi\": use \"builtin\", \"agy\", \"claude\" or \"codex\"".into()));
    }

    // AGENT-9
    #[test]
    fn agents_run_in_claude_or_codex_their_prompt_kept_in_their_state() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings(&dir, &[]);
        let agent = |harness: &str| crate::agents::Agent {
            repo: dir.path().into(),
            definition: crate::agents::definition::parse(&crate::agents::definition::tests::CODE.replace("harness: claude", &format!("harness: {harness}"))
                .replace("credentials: claude\n", "")).unwrap(),
        };
        let (workspace, state) = (dir.path().join("state/tasks/t1"), dir.path().join("state"));

        for harness in ["claude", "codex"] {
            assert!(agent_assistant(&settings, &agent(harness), &workspace, "You code.", &state).is_ok(), "{harness}");
        }
        assert_eq!(std::fs::read_to_string(state.join("prompts/t1.md")).unwrap(), "You code.");
        assert!(agent_assistant(&settings, &agent("agy"), &workspace, "You code.", &state).err().unwrap().contains("agents run in \"claude\" or \"codex\""));
    }

    // SKILL-8
    #[test]
    fn an_agent_whose_prompt_is_missing_isnt_given_saambhas() {
        let dir = tempfile::tempdir().unwrap();
        let definition = crate::agents::definition::parse(crate::agents::definition::tests::CODE).unwrap();
        let sandbox = crate::agent::sandbox::tests::world().sandbox.clone();

        let base = agent_base(&settings(&dir, &[]), "claude", &definition, dir.path(), dir.path(), dir.path().join("gone.md"), sandbox);

        assert_eq!(base.system_prompt(), "");
    }

    // SKILL-1, SKILL-3, SKILL-4
    #[tokio::test]
    async fn codex_has_the_built_in_skills_with_no_skills_folder_of_the_users() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings(&dir, &[("HARNESS", "codex"), ("SKILLS_DIR", ""), ("CODEX_BIN", &crate::agent::tests::fake("codex"))]);

        harness(&settings, "codex", fixed(picks(&settings, "codex")), &auto_compact(&settings), &skills_dirs(&settings)).unwrap().ask("c1", "hi", &|_| {}).await;

        assert!(dir.path().join("codex/skills/saambha-agents/SKILL.md").is_file());
    }

    #[tokio::test]
    // SKILL-2, SKILL-3, SKILL-4
    async fn claude_code_finds_the_built_in_skills_and_the_users_once_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        let skills = dir.path().join("my-skills");
        std::fs::create_dir_all(skills.join("music")).unwrap();
        std::fs::write(skills.join("music/SKILL.md"), "").unwrap();
        let claude = crate::agent::tests::fake("claude");

        let settings = settings(&dir, &[("HARNESS", "claude"), ("SKILLS_DIR", skills.to_str().unwrap()), ("CLAUDE_BIN", &claude)]);
        let assistant = harness(&settings, "claude", fixed(picks(&settings, "claude")), &auto_compact(&settings), &skills_dirs(&settings)).unwrap();
        assert!(std::fs::symlink_metadata(dir.path().join(".claude/skills")).is_err());
        assistant.ask("c1", "hi", &|_| {}).await;

        let link = |name: &str| std::fs::read_link(dir.path().join(".claude/skills").join(name)).unwrap();
        assert_eq!((link("saambha-agents"), link("music")),
                   (PathBuf::from("../../.local/share/saambha/skills/saambha-agents"), PathBuf::from("../../my-skills/music")));
    }

    #[test]
    fn the_chat_offers_harnesses_installed_or_set_and_the_defaults_all() {
        let dir = tempfile::tempdir().unwrap();
        let (missing, agy, codex) = (dir.path().join("missing").to_string_lossy().into_owned(), crate::agent::tests::fake("agy"), crate::agent::tests::fake("codex"));
        let names = |overrides: &[(&str, &str)]| {
            let settings = settings(&dir, &[[("CLAUDE_BIN", missing.as_str())].as_slice(), overrides].concat());
            services(&settings, true).unwrap().harnesses.names()
        };

        assert_eq!(names(&[("HARNESS", "builtin"), ("AGY_BIN", &missing), ("CODEX_BIN", &missing)]), ["builtin"]);
        assert_eq!(names(&[("HARNESS", "claude"), ("AGY_BIN", &agy), ("CODEX_BIN", &missing)]), ["builtin", "agy", "claude"]);
        // CHAT-18
        assert_eq!(names(&[("HARNESS", "builtin"), ("AGY_BIN", &missing), ("CODEX_BIN", &codex)]), ["builtin", "codex"]);
        assert_eq!(names(&[("HARNESS", "codex"), ("AGY_BIN", &missing), ("CODEX_BIN", &missing)]), ["builtin", "codex"]);
        let settings = settings(&dir, &[("HARNESS", "builtin"), ("CLAUDE_BIN", &missing), ("AGY_BIN", &missing), ("CODEX_BIN", &missing)]);
        assert_eq!(services(&settings, true).unwrap().harnesses.all(), ["builtin", "agy", "claude", "codex"]);
    }

    #[test]
    fn offering_every_harness_sets_none_of_them_up() {
        let dir = tempfile::tempdir().unwrap();
        services(&settings(&dir, &[("HARNESS", "builtin")]), true).unwrap();

        for path in ["agy", "agy-settings.json", ".claude"] {
            assert!(std::fs::symlink_metadata(dir.path().join(path)).is_err(), "{path}");
        }
    }

    #[test]
    fn startup_conversation_is_ready_for_the_first_command_before_serving() {
        let dir = tempfile::tempdir().unwrap();
        let services = services(&settings(&dir, &[]), true).unwrap();
        services.resume("c1");

        assert_eq!(services.open.get().as_deref(), Some("c1"));
        assert_eq!(services.open.shown().as_deref(), Some("c1"));
    }

    #[test]
    fn the_model_warden_is_for_the_builtin_harness() {
        let dir = tempfile::tempdir().unwrap();
        let services = services(&settings(&dir, &[("HARNESS", "claude")]), true).unwrap();

        assert!(model_warden(&settings(&dir, &[]), &services).is_some());
    }

    #[tokio::test]
    async fn the_prompt_names_the_real_workspace_and_skills() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".agy")).unwrap();
        std::fs::copy(crate::agent::tests::real_workspace().join(".agy/hooks.json"), dir.path().join(".agy/hooks.json")).unwrap();
        let settings = settings(&dir, &[("HARNESS", "agy"), ("AGY_BIN", &crate::agent::tests::fake("agy"))]);

        harness(&settings, "agy", fixed(picks(&settings, "agy")), &auto_compact(&settings), &skills_dirs(&settings)).unwrap().ask("c1", "hi", &|_| {}).await;

        let prompt = std::fs::read_to_string(dir.path().join("agy/AGENTS.md")).unwrap();
        assert_eq!(prompt, format!("Work in {}, skills in {}.", dir.path().display(), dir.path().join("skills").display()));
    }
}
