//! Saambha runs the agent and the local HTTPS API for the hotkey, CLI and agent.
//! A floating dot shows what Saambha is doing and opens the chat panel.
//!     saambha            runs it
//!     saambha settings   prints the settings as shell variables, for scripts/install.sh
//!     saambha listen     starts recording, or stops and sends it: what the voice shortcut runs
//!     saambha <command>  asks the running Saambha over the API (see cli.rs)

use std::cell::RefCell;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use tokio::signal::unix::SignalKind;
use gtk::{gdk, gio, glib};

use saambha::cli::{self, Caller, Client};
use saambha::logs::{self, Logger};
use saambha::settings::{self, Args, Settings};
use saambha::compose;
use saambha::services::Source;
use saambha::ui::desktop::Desktop;
use saambha::ui::saved::Saved;
use saambha::ui::server::Server;
use saambha::ui::{overlay, theme};

fn main() -> glib::ExitCode {
    let environment = saambha::ui::RENDERER_ENV.map(|(k, v)| (k.into(), v.into())).into();
    let root = settings::root();
    // Settings on the command line win over the environment.
    let Args { overrides, open_conversation, prompt, rest: args } = settings::from_args(&std::env::args().skip(1).collect::<Vec<_>>()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let own = settings::set_vars(overrides, environment, |name| std::env::var_os(name).is_some(), |name, value| {
        // SAFETY: no other threads yet.
        unsafe { std::env::set_var(name, value) };
    });
    let _ = settings::OWN_VARS.set(own);
    let settings = Settings::load(&root, &glib::home_dir(), |name| std::env::var(name).ok()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let ca = settings.cert_file.parent().unwrap_or(&root).join("ca.pem");
    match args.first().map(String::as_str) {
        None => {}
        Some("settings") => {
            let mut settings = settings;
            let saved = saambha::agent::preferences::Preferences::new(settings.preferences_file.clone());
            settings.harness = saved.harness().unwrap_or(settings.harness);
            settings.effort = saved.effort().unwrap_or(settings.effort);
            settings.builtin_model = saved.model("builtin").unwrap_or(settings.builtin_model);
            settings.claude_model = saved.model("claude").unwrap_or(settings.claude_model);
            settings.agy_model = saved.model("agy").unwrap_or(settings.agy_model);
            settings.codex_model = saved.model("codex").unwrap_or(settings.codex_model);
            print!("{}", settings.shell());
            return glib::ExitCode::SUCCESS;
        }
        Some("listen") => {
            let dir = glib::user_runtime_dir();
            let voice = saambha::agent::preferences::Preferences::new(settings.preferences_file.clone()).voice();
            if let Err(why) = saambha::listen::Recording::in_dir(&dir).toggle(&ca, settings.port, &voice) {
                eprintln!("{why}");
                std::process::exit(1);
            }
            return glib::ExitCode::SUCCESS;
        }
        Some(_) => {
            let caller = Caller { conversation: std::env::var(saambha::agent::CONVERSATION_VAR).ok(), cwd: std::env::current_dir().unwrap_or_default() };
            let request = cli::request(&args, &caller).unwrap_or_else(|why| {
                eprintln!("{why}");
                std::process::exit(2);
            });
            let reply = Client { ca, port: settings.port }.send(&request).unwrap_or_else(|why| {
                eprintln!("{why}");
                std::process::exit(1);
            });
            println!("{}", (request.shown)(&reply));
            return glib::ExitCode::SUCCESS;
        }
    }
    if overlay::needs_x11() {
        let error = std::process::Command::new(std::env::current_exe().expect("this program's path"))
            .env("GDK_BACKEND", "x11")
            .args(std::env::args_os().skip(1))
            .exec();
        eprintln!("Can't start over under X11: {error}");
        std::process::exit(1);
    }

    logs::configure(Logger::new(logs::level(&settings.log_level),
                                Some((settings.log_file.clone(), settings.log_max_bytes, settings.log_backups)), true));
    // The server runs here; one thread is plenty for the few things it does at a time.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("a runtime for the server");
    // Judged before the database is made.
    let first_run = !settings.preferences_file.exists() && !settings.database.exists()
        && std::env::var_os("SAAMBHA_HARNESS").is_none() && open_conversation.is_empty();
    let services = compose::services(&settings).unwrap_or_else(|e| {
        log::error!("{e}");
        std::process::exit(1);
    });
    if !open_conversation.is_empty() {
        services.resume(&open_conversation);
    }
    let server = Server::new(services.clone(), runtime.handle().clone(), &settings);
    if first_run {
        gtk::init().expect("a display");
        style();
        if !saambha::ui::setup::first_run(&server) {
            return glib::ExitCode::SUCCESS;
        }
        services.new_conversation();
    }
    runtime.block_on(compose::start(&settings, services)).unwrap_or_else(|e| {
        log::error!("{e}");
        std::process::exit(1);
    });
    let state_dir = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| glib::home_dir().join(".local/state"));
    let state_dir = state_dir.join("saambha");

    let app = gtk::Application::builder()
        .application_id("dev.saambha.desktop")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    if !first_run { app.connect_startup(|_| style()); }
    let desktop = Rc::new(RefCell::new(None)); // held while the app runs
    let dot_frame = std::time::Duration::from_millis(settings.dot_frame_ms);
    let signals = runtime.handle().clone();
    app.connect_activate(move |app| {
        let (dot, conversations, window) = (Saved::new(state_dir.join("dot.json")), Saved::new(state_dir.join("conversations.json")),
                                            Saved::new(state_dir.join("window.json")));
        let open = !open_conversation.is_empty();
        let started = Desktop::start(app, server.clone(), dot, conversations, window, open || first_run, dot_frame);
        if !prompt.is_empty() {
            let (server, prompt, conversation) = (server.clone(), prompt.clone(), open.then(|| open_conversation.clone()));
            glib::spawn_future_local(async move { server.send_command(None, conversation.as_deref(), &prompt, Source::Saambha).await });
        }
        desktop.replace(Some(started.clone()));
        // The end of a session sends SIGTERM: what's kept for next time is kept first.
        let _in = signals.enter(); // the signals are watched on the server's runtime
        for kind in [SignalKind::terminate(), SignalKind::interrupt()] {
            let mut signal = tokio::signal::unix::signal(kind).expect("signals can be watched");
            let (app, started) = (app.clone(), started.clone());
            glib::spawn_future_local(async move {
                signal.recv().await;
                started.quitting();
                app.quit();
            });
        }
    });
    app.run_with_args(&[std::env::args().next().unwrap_or_default()])
}

fn style() {
    theme::apply(&gdk::Display::default().expect("a display"));
}
