//! Saambha: the server the phone, watch and hotkey talk to, running the agent that does what they
//! ask, and the dot floating above the other windows that shows what it's doing, with the chat panel
//! that grows out of it.
//!     saambha            runs it
//!     saambha settings   prints the settings as shell variables, for scripts/install.sh

use std::cell::RefCell;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use saambha::logs::{self, Logger};
use saambha::settings::{self, Settings};
use saambha::compose;
use saambha::services::Source;
use saambha::ui::desktop::Desktop;
use saambha::ui::saved::Saved;
use saambha::ui::server::Server;
use saambha::ui::{overlay, theme};

fn main() -> glib::ExitCode {
    // Drawn on the CPU: its few small changes cost about the same as on the GPU. GDK would still
    // set up GL, loading drivers that take two thirds of its memory, unless told not to (by
    // GDK_DEBUG before GTK 4.16, GDK_DISABLE after).
    let mut environment: Vec<(String, String)> =
        [("GSK_RENDERER", "cairo"), ("GDK_DEBUG", "gl-disable"), ("GDK_DISABLE", "gl")].map(|(k, v)| (k.into(), v.into())).into();
    // Settings and secrets, in the environment for the agent's tools (e.g. the Spotify skill) too.
    let root = settings::root();
    // Settings on the command line win over the environment and .env.
    let (overrides, args) = settings::from_args(&std::env::args().skip(1).collect::<Vec<_>>()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let _ = settings::FLAG_VARS.set(overrides.iter().map(|(name, _)| name.clone()).collect());
    for (name, value) in overrides {
        // SAFETY: no other threads yet.
        unsafe { std::env::set_var(name, value) };
    }
    environment.extend(settings::env_file(&root.join(".env"), |_| false));
    for (name, value) in environment {
        if std::env::var_os(&name).is_none() {
            // SAFETY: no other threads yet.
            unsafe { std::env::set_var(name, value) };
        }
    }
    let settings = Settings::new(&root, &glib::home_dir(), |name| std::env::var(name).ok()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    match args.first().map(String::as_str) {
        None => {}
        Some("settings") => {
            print!("{}", settings.shell());
            return glib::ExitCode::SUCCESS;
        }
        Some("restart") => {
            // The running Saambha starts over with the flags given after "restart", once it's idle.
            let flags: Vec<String> = std::env::args().skip(1).skip_while(|arg| arg != "restart").skip(1).collect();
            let body = serde_json::json!({ "args": flags }).to_string();
            let sent = std::process::Command::new("curl")
                .args(["-sSf", "-o", "/dev/null", "--cacert"]).arg(root.join("ca.pem"))
                .args(["-H", "Content-Type: application/json", "-d", &body])
                .arg(format!("https://127.0.0.1:{}/restart", settings.port))
                .status();
            if !sent.is_ok_and(|s| s.success()) {
                eprintln!("Couldn't reach Saambha: is it running?");
                std::process::exit(1);
            }
            println!("Saambha restarts once it's idle.");
            return glib::ExitCode::SUCCESS;
        }
        Some("ask") if args.len() > 1 => {
            // A typed command to the running Saambha, its answer printed here.
            let body = serde_json::json!({ "text": args[1..].join(" "), "speak": "none", "typed": true });
            return command(&root, settings.port, body);
        }
        Some("task") if args.len() > 2 => {
            // A command run as the task args[1], in its own conversation (see tasks.rs).
            let body = serde_json::json!({ "text": args[2..].join(" "), "speak": "none", "typed": true, "task": args[1] });
            return command(&root, settings.port, body);
        }
        Some(_) => {
            eprintln!("Usage: saambha [--setting-name value ...] [settings | ask <command> | task <name> <command> | restart [--setting-name value ...]]");
            std::process::exit(2);
        }
    }
    if overlay::needs_x11() {
        let error = std::process::Command::new(std::env::current_exe().expect("this program's path"))
            .env("GDK_BACKEND", "x11")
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
    let services = runtime.block_on(compose::start(&settings)).unwrap_or_else(|e| {
        log::error!("{e}");
        std::process::exit(1);
    });
    let server = Server::new(services, runtime.handle().clone());
    let state_dir = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| glib::home_dir().join(".local/state"));
    let state_dir = state_dir.join("saambha");

    let app = gtk::Application::builder()
        .application_id("dev.saambha.desktop")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_startup(|_| style());
    let desktop = Rc::new(RefCell::new(None)); // held while the app runs
    let (open_conversation, prompt) = (settings.open_conversation.clone(), settings.prompt.clone());
    app.connect_activate(move |app| {
        let (dot, conversations) = (Saved::new(state_dir.join("dot.json")), Saved::new(state_dir.join("conversations.json")));
        // Started on a conversation (e.g. a restart in the middle of one): resume it, with the chat open.
        let open = !open_conversation.is_empty();
        if open {
            server.resume(&open_conversation);
        }
        let started = Desktop::start(app, server.clone(), dot, conversations, open);
        if !prompt.is_empty() {
            let (server, prompt) = (server.clone(), prompt.clone());
            glib::spawn_future_local(async move { server.send_command(&prompt, Source::Saambha).await });
        }
        desktop.replace(Some(started));
    });
    app.run_with_args(&[std::env::args().next().unwrap_or_default()])
}

/// Sends [body] to the running Saambha's /command, printing the answer.
fn command(root: &std::path::Path, port: u16, body: serde_json::Value) -> glib::ExitCode {
    let out = std::process::Command::new("curl")
        .args(["-sS", "--max-time", "900", "--cacert"]).arg(root.join("ca.pem"))
        .args(["-H", "Content-Type: application/json", "-d", &body.to_string()])
        .arg(format!("https://127.0.0.1:{port}/command"))
        .output();
    let reply = out.ok().filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok());
    let Some(reply) = reply else {
        eprintln!("Couldn't reach Saambha: is it running?");
        std::process::exit(1);
    };
    let field = |name| reply[name].as_str().unwrap_or_default().to_string();
    if reply.get("text").is_none() {
        eprintln!("{}", field("detail"));
        std::process::exit(1);
    }
    println!("{}", [field("text"), field("details")].join("\n\n").trim());
    glib::ExitCode::SUCCESS
}

fn style() {
    theme::apply(&gdk::Display::default().expect("a display"));
}
