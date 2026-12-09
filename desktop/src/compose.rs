//! The composition root for everything but the UI (main.rs wires that): the only place that wires the
//! real implementations together.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gtk::glib;
use tokio::net::TcpListener;

use crate::agent::builtin::chat::OpenAiChat;
use crate::agent::builtin::tools::Tools;
use crate::agent::builtin::Builtin;
use crate::agent::claude_code::ClaudeCode;
use crate::agent::pi::{self, Pi};
use crate::agent::sessions::{self, SessionStore};
use crate::agent::{Assistant, Harness};
use crate::server::{api, https};
use crate::server::auth::{Ask, DeviceRegistry, Pairing};
use crate::history::ChatHistory;
use crate::logs::LogFile;
use crate::agent::model::activity::{self, HeavyTaskDetector};
use crate::agent::model::ModelChoice;
use crate::agent::model::ollama::OllamaClient;
use crate::agent::model::warden::ModelWarden;
use crate::server::mouse::{Mouse, Pacer, VirtualMouse};
use crate::services::{ClaudeModels, LocalModels, Services};
use crate::settings::Settings;
use crate::status::Status;
use crate::voice_output::narrator::Narrator;
use crate::voice_input::whisper::Whisper;

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("a time after 1970").as_secs_f64()
}

/// The model the harness named by settings.harness starts with.
pub fn model(settings: &Settings) -> Arc<ModelChoice> {
    Arc::new(ModelChoice::new(match settings.harness.as_str() {
        "builtin" => &settings.builtin_model,
        "pi" => &settings.pi_model,
        _ => &settings.claude_model,
    }))
}

/// The agent harness named by settings.harness, running [model].
pub fn harness(settings: &Settings, model: &Arc<ModelChoice>) -> Result<Arc<dyn Assistant>, String> {
    let base = |name| Harness {
        name,
        workspace: settings.workspace.clone(),
        system_prompt_file: settings.system_prompt_file(),
        // $names the system prompt can use
        prompt_vars: vec![
            ("workspace".into(), settings.workspace.to_string_lossy().into()),
            ("skills_dir".into(), settings.skills_dir.to_string_lossy().into()),
            ("app".into(), crate::settings::root().to_string_lossy().into()),
        ],
        model: model.clone(),
        effort: settings.effort.clone(),
        sessions: SessionStore::new(settings.session_file.clone(), settings.session_ttl as f64, now),
        timeout: Duration::from_secs(settings.agent_timeout),
        lock: tokio::sync::Mutex::new(()),
    };
    match settings.harness.as_str() {
        "builtin" => Ok(Arc::new(Builtin {
            base: base("builtin"),
            chat: Arc::new(OpenAiChat::new(&settings.ollama_url)),
            tools: Tools::new(settings.workspace.clone(), glib::home_dir(), std::env::temp_dir()),
            skills_dir: settings.skills_dir.clone(),
            session_dir: settings.builtin_session_dir.clone(),
            new_session_id: Box::new(sessions::uuid),
            context_window: settings.ollama_context as usize,
            auto_compact: settings.auto_compact,
        })),
        "pi" => Ok(Arc::new(Pi {
            base: base("pi"),
            binary: settings.pi_bin.clone(),
            skills_dir: settings.skills_dir.clone(),
            extensions: settings.pi_extensions(),
            session_dir: settings.pi_session_dir.clone(),
            new_session_id: Box::new(sessions::uuid),
        })),
        "claude" => Ok(Arc::new(ClaudeCode::new(base("claude"), settings.claude_bin.clone(), &settings.skills_dir, Box::new(sessions::uuid))?)),
        other => Err(format!("Unknown harness {other:?}: use \"builtin\", \"pi\" or \"claude\"")),
    }
}

/// The local Ollama model the harness uses, if it does: the builtin harness's, or pi's "ollama/<model>".
fn ollama_model(settings: &Settings) -> Option<&str> {
    match settings.harness.as_str() {
        "builtin" => Some(&settings.builtin_model),
        "pi" => settings.pi_model.strip_prefix("ollama/"),
        _ => None,
    }
}

/// For a local model: keeps it loaded except while something heavy runs, following a switch of
/// [model] (the builtin harness's).
fn model_warden(settings: &Settings, model: &Arc<ModelChoice>, assistant: Arc<dyn Assistant>, status: Arc<Status>) -> Option<Arc<ModelWarden>> {
    let local = ollama_model(settings)?;
    let model = if settings.harness == "builtin" { model.clone() } else { Arc::new(ModelChoice::new(local)) };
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
        move |reason| status.set_model_cold(reason),
        settings.heavy_resume_after as f64,
        move || started.elapsed().as_secs_f64(),
    )))
}

pub fn services(settings: &Settings) -> Result<Arc<Services>, String> {
    let status = Arc::new(Status::new(Duration::from_secs(settings.approval_timeout)));
    let devices = Arc::new(DeviceRegistry::new(settings.devices_file.clone()));
    let ask: Ask = {
        let status = status.clone();
        Box::new(move |ip, name| {
            let status = status.clone();
            Box::pin(async move { status.ask(&ip, &name).await })
        })
    };
    let speaking = status.clone();
    let (uinput, jitter, max_delay) = (settings.uinput_path.clone(), settings.mouse_jitter_window, settings.mouse_max_delay);
    let model = model(settings);
    let task_model = model.clone();
    let local_models = (settings.harness == "builtin").then(|| LocalModels {
        ollama: Arc::new(OllamaClient::new(&settings.ollama_url, Duration::from_secs(10))),
        keep: Box::new(|model| crate::settings::keep_in_env_file(&crate::settings::root().join(".env"), "SAAMBHA_BUILTIN_MODEL", model)),
    });
    let claude_models = (settings.harness == "claude").then(|| ClaudeModels {
        models: settings.claude_models.split(',').map(str::trim).filter(|m| !m.is_empty()).map(String::from).collect(),
        keep: Box::new(|model| crate::settings::keep_in_env_file(&crate::settings::root().join(".env"), "SAAMBHA_CLAUDE_MODEL", model)),
    });
    Ok(Arc::new(Services {
        skills_dir: settings.skills_dir.clone(),
        refs_dir: settings.refs_dir.clone(),
        on_done_timeout: Duration::from_secs(settings.on_done_timeout),
        reply_tries: settings.reply_tries,
        auto_compact: settings.auto_compact,
        assistant: harness(settings, &model)?,
        model,
        local_models,
        claude_models,
        tasks: crate::tasks::Tasks::new(settings.tasks_dir.clone(), {
            let (settings, model) = (settings.clone(), task_model);
            Box::new(move |session_file| {
                // Its own session, kept as long as the task is
                let settings = Settings { session_file: session_file.into(), session_ttl: u64::MAX / 2, ..settings.clone() };
                harness(&settings, &model)
            })
        }, Box::new(crate::tasks::Systemd { prefix: settings.task_timers.clone(), units: glib::home_dir().join(".config/systemd/user") })),
        runs: crate::runs::Runs::new(status.clone()),
        restart: Box::new(|args| {
            use std::os::unix::process::CommandExt;
            // Once rebuilt, this program's file is a new one: /proc/self/exe names the old, " (deleted)".
            let exe = std::env::current_exe().expect("this program's path");
            let exe = exe.to_str().and_then(|p| p.strip_suffix(" (deleted)")).map_or(exe.clone(), std::path::PathBuf::from);
            let mut command = std::process::Command::new(exe);
            for var in crate::settings::FLAG_VARS.get().into_iter().flatten() {
                command.env_remove(var);
            }
            log::error!("Can't restart: {}", command.args(&args).exec());
        }),
        pairing: Pairing::new(devices.clone(), ask, settings.deny_cooldown as f64, now),
        devices,
        speaker: Arc::new(Narrator::new(&settings.piper_bin, &settings.piper_voice, &settings.aplay_bin, move |on| speaking.set_speaking(on))),
        status,
        history: ChatHistory::new(settings.history_file.clone(), now),
        log: LogFile::new(settings.log_file.clone(), settings.log_view_bytes),
        transcriber: Box::new(Whisper { binary: settings.whisper_bin.clone(), model: settings.whisper_model.clone() }),
        mouse: Box::new(move || VirtualMouse::open(&uinput, "Saambha mouse").map(|mouse| Box::new(mouse) as Box<dyn Mouse>)),
        pacer: Box::new(move || Pacer::new(jitter, max_delay)),
        hostname: glib::host_name().into(),
    }))
}

/// Starts serving on the current runtime: the services, which the dot shows and asks things of too.
pub async fn start(settings: &Settings) -> Result<Arc<Services>, String> {
    if let Some(model) = ollama_model(settings).filter(|_| settings.harness == "pi") {
        let models = glib::home_dir().join(".pi/agent/models.json");
        pi::ensure_ollama_model(&models, &settings.ollama_url, model, settings.ollama_context)
            .map_err(|e| format!("Can't tell pi about {model}: {e}"))?;
    }
    let services = services(settings)?;
    let tls = https::tls(&settings.cert_file, &settings.key_file)?;
    let address = SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, settings.port));
    let listener = TcpListener::bind(address).await.map_err(|e| format!("Can't serve on port {}: {e}", settings.port))?;
    log::info!("Starting on https://[::]:{} with the {} harness", settings.port, settings.harness);
    tokio::spawn(https::serve(listener, tls, api::router(services.clone())));
    if let Some(warden) = model_warden(settings, &services.model, services.assistant.clone(), services.status.clone()) {
        warden.start(Duration::from_secs(settings.heavy_check_interval));
    }
    Ok(services)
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
        vars.entry("SAAMBHA_SKILLS_DIR".into()).or_insert(dir.path().join("skills").to_string_lossy().into());
        Settings::new(dir.path(), dir.path(), |name| vars.get(name).cloned()).unwrap()
    }

    #[test]
    fn the_three_harnesses_are_there_and_no_others() {
        let dir = tempfile::tempdir().unwrap();

        for name in ["builtin", "pi", "claude"] {
            let settings = settings(&dir, &[("HARNESS", name)]);
            assert!(harness(&settings, &model(&settings)).is_ok(), "{name}");
        }
        let codex = settings(&dir, &[("HARNESS", "codex")]);
        assert_eq!(harness(&codex, &model(&codex)).err(), Some("Unknown harness \"codex\": use \"builtin\", \"pi\" or \"claude\"".into()));
    }

    #[test]
    fn claude_code_finds_the_skills_setting() {
        let dir = tempfile::tempdir().unwrap();
        let skills = dir.path().join("my-skills");

        let settings = settings(&dir, &[("HARNESS", "claude"), ("SKILLS_DIR", skills.to_str().unwrap())]);
        harness(&settings, &model(&settings)).unwrap();

        assert_eq!(std::fs::read_link(dir.path().join(".claude/skills")).unwrap(), PathBuf::from("../my-skills"));
    }

    #[test]
    fn the_model_warden_is_only_for_a_local_model() {
        let dir = tempfile::tempdir().unwrap();
        for (harness, model, local) in [("builtin", "gemma4:e4b", Some("gemma4:e4b")), ("pi", "ollama/gemma4:e4b", Some("gemma4:e4b")),
                                        ("pi", "anthropic/claude-haiku-5-5", None), ("claude", "ollama/gemma4:e4b", None)] {
            let settings = settings(&dir, &[("HARNESS", harness), ("BUILTIN_MODEL", model), ("PI_MODEL", model)]);
            let services = services(&settings).unwrap();

            let built = model_warden(&settings, &services.model, services.assistant.clone(), services.status.clone());

            assert_eq!(built.is_some(), local.is_some(), "{harness} {model}");
            assert_eq!(ollama_model(&settings), local);
        }
    }

    #[tokio::test]
    async fn the_prompt_names_the_real_workspace_and_skills() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings(&dir, &[("HARNESS", "pi"), ("PI_BIN", &crate::agent::tests::fake("pi"))]);

        harness(&settings, &model(&settings)).unwrap().ask("hi", &|_| {}).await;

        let calls = std::fs::read_to_string(dir.path().join("pi_calls.jsonl")).unwrap();
        let expected = format!("Work in {}, skills in {}.", dir.path().display(), dir.path().join("skills").display());
        assert!(calls.contains(&serde_json::to_string(&expected).unwrap()), "{calls}");
    }
}
