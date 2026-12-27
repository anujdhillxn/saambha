//! Saambha runs the agent and the local HTTPS API for the hotkey, CLI and agent.
//! A floating dot shows what Saambha is doing and opens the chat panel.
//!     saambha            runs it
//!     saambha settings   prints the settings as shell variables, for scripts/install.sh

use std::cell::RefCell;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::rc::Rc;

use gtk::prelude::*;
use tokio::signal::unix::SignalKind;
use gtk::{gdk, gio, glib};

use saambha::artifacts::Asked;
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
        Some("restart") => {
            // The running Saambha starts over with the flags given after "restart", once it's idle.
            let flags: Vec<String> = std::env::args().skip(1).skip_while(|arg| arg != "restart").skip(1).collect();
            let body = serde_json::json!({ "args": flags }).to_string();
            let sent = std::process::Command::new("curl")
                .args(["-sSf", "-o", "/dev/null", "--cacert"]).arg(&ca)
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
        Some("listen") => {
            // What the voice shortcut runs: starts recording, or stops and sends it.
            let dir = glib::user_runtime_dir();
            let voice = saambha::agent::preferences::Preferences::new(settings.preferences_file.clone()).voice();
            if let Err(why) = saambha::listen::Recording::in_dir(&dir).toggle(&ca, settings.port, &voice) {
                eprintln!("{why}");
                std::process::exit(1);
            }
            return glib::ExitCode::SUCCESS;
        }
        Some("ask") if args.len() > 1 => {
            // A typed command to the running Saambha, its answer printed here.
            let body = serde_json::json!({ "text": args[1..].join(" "), "speak": "none", "typed": true });
            return command(&ca, settings.port, body);
        }
        Some("task") if args.len() > 2 => {
            // A command run as the task args[1], in its own conversation (see tasks.rs).
            let body = serde_json::json!({ "text": args[2..].join(" "), "speak": "none", "typed": true, "task": args[1] });
            return command(&ca, settings.port, body);
        }
        Some("agents") => {
            let agents = call(&ca, settings.port, "agents", None);
            for agent in agents.as_array().into_iter().flatten() {
                println!("{}: {}", agent["name"].as_str().unwrap_or_default(), agent["description"].as_str().unwrap_or_default());
            }
            return glib::ExitCode::SUCCESS;
        }
        Some("artifact") => {
            let asked = Asked::new(&args[1..]).unwrap_or_else(|why| {
                eprintln!("{why}");
                std::process::exit(2);
            });
            println!("{:#}", artifact(&ca, settings.port, asked));
            return glib::ExitCode::SUCCESS;
        }
        Some("subtask") => {
            // A subtask started from the conversation this runs in, told what it replies.
            let Ok(parent) = std::env::var(saambha::agent::CONVERSATION_VAR) else {
                eprintln!("Run it in a conversation: its subtask's reply comes back there.");
                std::process::exit(2);
            };
            let body = saambha::subtasks::request(&args[1..], &parent).unwrap_or_else(|why| {
                eprintln!("{why}");
                std::process::exit(2);
            });
            let started = call(&ca, settings.port, "subtasks", Some(body));
            println!("The subtask runs in the conversation {}: its reply comes back to this conversation.",
                     started["conversation"].as_str().unwrap_or_default());
            return glib::ExitCode::SUCCESS;
        }
        Some("continue") if args.len() > 2 => {
            // More for the subtask in the conversation args[1]: an answer, or more to do.
            let body = serde_json::json!({ "conversation": args[1], "text": args[2..].join(" ") });
            call(&ca, settings.port, "subtasks/continue", Some(body));
            println!("The subtask carries on: its reply comes back as before.");
            return glib::ExitCode::SUCCESS;
        }
        Some("watch") if args.len() > 1 => {
            // A shell command run in the background for this conversation, waking it when done.
            let Ok(conversation) = std::env::var(saambha::agent::CONVERSATION_VAR) else {
                eprintln!("Run it in a conversation: its output comes back there.");
                std::process::exit(2);
            };
            let cwd = std::env::current_dir().ok();
            let body = serde_json::json!({ "command": args[1..].join(" "), "conversation": conversation, "cwd": cwd });
            let started = call(&ca, settings.port, "watch", Some(body));
            println!("Watching in the background (id {}): its exit status and output will come back to this conversation.",
                     started["id"].as_u64().unwrap_or_default());
            return glib::ExitCode::SUCCESS;
        }
        Some(_) => {
            eprintln!("Usage: saambha [--setting-name value ...] [settings | listen | ask <command> | task <name> <command> | agents | \
                       subtask [--agent <name>] [--harness <h>] [--model <m>] [--effort <e>] <task> | continue <subtask's conversation> <text> | watch <command> | \
                       artifact <set | list | get | refresh | delete> ... | restart [--setting-name value ...]]");
            std::process::exit(2);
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
    if settings.database == settings::default_database(&glib::home_dir()) {
        saambha::database::move_legacy(&settings.database).unwrap_or_else(|e| {
            log::error!("{e}");
            std::process::exit(1);
        });
    }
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

/// Sends [body] to the running Saambha's /command, printing the answer.
fn command(ca: &std::path::Path, port: u16, body: serde_json::Value) -> glib::ExitCode {
    let reply = call(ca, port, "command", Some(body));
    let field = |name| reply[name].as_str().unwrap_or_default().to_string();
    println!("{}", [field("text"), field("details")].join("\n\n").trim());
    glib::ExitCode::SUCCESS
}

/// The running Saambha's answer to what's [asked] of its artifacts.
fn artifact(ca: &std::path::Path, port: u16, asked: Asked) -> serde_json::Value {
    let at = |slug: &str| format!("artifacts/{slug}");
    match asked {
        Asked::List => send(ca, port, "GET", "artifacts", None),
        Asked::Get { slug, version: None } => send(ca, port, "GET", &at(&slug), None),
        Asked::Get { slug, version: Some(version) } => send(ca, port, "GET", &format!("{}/versions/{version}", at(&slug)), None),
        Asked::Refresh { slug } => send(ca, port, "POST", &format!("{}/refresh", at(&slug)), None),
        Asked::Delete { slug } => send(ca, port, "DELETE", &at(&slug), None),
        Asked::Set { slug, title, subtitle, data, file } => {
            let read = |what: &str, file: Option<String>| -> serde_json::Value {
                let text = file.as_ref().map_or_else(|| std::io::read_to_string(std::io::stdin()), std::fs::read_to_string);
                let json = text.map_err(|e| e.to_string()).and_then(|text| serde_json::from_str(&text).map_err(|e| format!("it isn't JSON: {e}")));
                json.unwrap_or_else(|why| {
                    eprintln!("Can't read the artifact's {what} from {}: {why}", file.as_deref().unwrap_or("the input"));
                    std::process::exit(1);
                })
            };
            let data = data.map_or_else(|| serde_json::json!({}), |file| read("data", Some(file)));
            send(ca, port, "PUT", &at(&slug), Some(serde_json::json!({ "title": title, "subtitle": subtitle, "body": read("body", file), "data": data })))
        }
    }
}

/// The running Saambha's answer to /[path] (a POST of [body], if any): it exits saying why if there's none.
fn call(ca: &std::path::Path, port: u16, path: &str, body: Option<serde_json::Value>) -> serde_json::Value {
    send(ca, port, if body.is_some() { "POST" } else { "GET" }, path, body)
}

/// As [call], by [method].
fn send(ca: &std::path::Path, port: u16, method: &str, path: &str, body: Option<serde_json::Value>) -> serde_json::Value {
    let mut curl = std::process::Command::new("curl");
    curl.args(["-sS", "--max-time", "900", "-X", method, "--cacert"]).arg(ca);
    if body.is_some() {
        // On its input, as one argument can't be as long as a body.
        curl.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
    }
    curl.arg(format!("https://127.0.0.1:{port}/{path}")).stdin(Stdio::piped()).stdout(Stdio::piped());
    let out = curl.spawn().and_then(|mut curl| {
        // A curl that can't connect may not read it: its exit status says so.
        let _ = curl.stdin.take().expect("piped").write_all(body.map(|body| body.to_string()).unwrap_or_default().as_bytes());
        curl.wait_with_output()
    });
    let reply = out.ok().filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok());
    let Some(reply) = reply else {
        eprintln!("Couldn't reach Saambha: is it running?");
        std::process::exit(1);
    };
    if let Some(why) = reply.get("detail").and_then(|d| d.as_str()) {
        eprintln!("{why}");
        std::process::exit(1);
    }
    reply
}

fn style() {
    theme::apply(&gdk::Display::default().expect("a display"));
}
