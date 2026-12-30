//! Saambha runs the agent and the local HTTPS API for the hotkey, CLI and agent.
//! A floating dot shows what Saambha is doing and opens the chat panel.
//!     saambha            runs it
//!     saambha --connect <https-url> [--ca <path>]
//!                        shows the dot and chat panel of the Saambha server there, running none here
//!     saambha --ssh <dest> [--remote-port <port>] [--remote-bin <path>]
//!                        the same of the Saambha on another machine, reached, and started if needed, over SSH
//!     saambha server     runs it without the dot and chat panel, needing no display, as a build without
//!                        the ui feature always does
//!     saambha settings   prints the settings as shell variables, for scripts/install.sh (--json: the running
//!                        Saambha's, as JSON)
//!     saambha listen     starts recording, or stops and sends it: what the voice shortcut runs
//!     saambha <command>  asks the running Saambha over the API (see cli.rs)

use std::io::Write;
use std::ops::ControlFlow;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::Runtime;
use tokio::signal::unix::{SignalKind, signal};

use saambha::agent::preferences::Preferences;
use saambha::cli::{self, Caller, Client};
use saambha::compose;
use saambha::listen::Recording;
use saambha::logs::{self, Logger};
use saambha::services::{Services, Source};
use saambha::settings::{self, Args, Settings};

const STOP_TIMEOUT: Duration = Duration::from_secs(5);

struct Start {
    settings: Settings,
    /// "" for none, as is [prompt].
    open_conversation: String,
    prompt: String,
}

fn main() -> ExitCode {
    let root = settings::root();
    // Settings on the command line win over the environment.
    let Args { overrides, open_conversation, prompt, connect, ca: given_ca, ssh, rest: args } = settings::from_args(&std::env::args().skip(1).collect::<Vec<_>>()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    #[cfg(feature = "ui")]
    let environment = if args.is_empty() { saambha::ui::RENDERER_ENV.map(|(k, v)| (k.into(), v.into())).into() } else { Vec::new() };
    #[cfg(not(feature = "ui"))]
    let environment = Vec::new();
    let given = overrides.clone();
    let own = settings::set_vars(overrides, environment, |name| std::env::var_os(name).is_some(), |name, value| {
        // SAFETY: no other threads yet.
        unsafe { std::env::set_var(name, value) };
    });
    let _ = settings::OWN_VARS.set(own);
    let settings = Settings::load(&root, &settings::home(), |name| std::env::var(name).ok()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let ca = settings.cert_file.parent().unwrap_or(&root).join("ca.pem");
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    // A command's settings are checked, as a flag of its own mistyped would pass for one.
    if words.first().is_some_and(|command| ["settings", "listen"].contains(command)) && let Err(why) = settings::check(&given) {
        eprintln!("{why}");
        std::process::exit(2);
    }
    let client = Client { ca, port: settings.port };
    #[cfg(feature = "ui")]
    if let Some(ssh) = ssh {
        return desktop::connect_over_ssh(Start { settings, open_conversation, prompt }, ssh);
    } else if let Some(url) = connect {
        return desktop::connect(Start { settings, open_conversation, prompt }, &url, &given_ca.unwrap_or(client.ca));
    }
    #[cfg(not(feature = "ui"))]
    {
        let _ = given_ca;
        if let Some(elsewhere) = ssh.map(|ssh| ssh.dest).or(connect) {
            eprintln!("Can't show {elsewhere}: this Saambha was built without the dot and chat panel");
            return ExitCode::from(2);
        }
    }
    match words[..] {
        #[cfg(feature = "ui")]
        [] => desktop::run(Start { settings, open_conversation, prompt }),
        #[cfg(not(feature = "ui"))]
        [] => serve(Start { settings, open_conversation, prompt }),
        [settings::SERVER] => serve(Start { settings, open_conversation, prompt }),
        ["settings"] => {
            let saved = Preferences::new(settings.preferences_file.clone());
            print!("{}", settings.with_picks(&saved).shell());
            ExitCode::SUCCESS
        }
        ["listen"] | ["listen", "--json"] => {
            let voice = Preferences::new(settings.preferences_file.clone()).voice();
            let answer = Recording::in_dir(&settings::runtime_dir()).toggle(&client, &voice).unwrap_or_else(|why| {
                eprintln!("{why}");
                std::process::exit(1);
            });
            if words.len() > 1 {
                println!("{}", cli::raw(&answer));
            }
            ExitCode::SUCCESS
        }
        _ => {
            let caller = Caller { conversation: std::env::var(saambha::agent::CONVERSATION_VAR).ok(), cwd: std::env::current_dir().unwrap_or_default() };
            let request = cli::request(&args, &caller).unwrap_or_else(|why| {
                eprintln!("{why}");
                std::process::exit(2);
            });
            if request.streams {
                let mut out = std::io::stdout();
                // Till the stream is over, or what reads it has had enough.
                let print = |data: &_| match write!(out, "{}", (request.shown)(data)).and_then(|()| out.flush()) {
                    Ok(()) => ControlFlow::Continue(()),
                    Err(_) => ControlFlow::Break(()),
                };
                client.stream(&request, print).unwrap_or_else(|why| {
                    eprintln!("{why}");
                    std::process::exit(1);
                });
                return ExitCode::SUCCESS;
            }
            let reply = client.send(&request).unwrap_or_else(|why| {
                eprintln!("{why}");
                std::process::exit(1);
            });
            println!("{}", (request.shown)(&reply));
            ExitCode::SUCCESS
        }
    }
}

fn serve(start: Start) -> ExitCode {
    let (runtime, services) = set_up(&start, true);
    runtime.block_on(async {
        // Watched before serving, so a signal from then on ends it cleanly.
        let [mut terminate, mut interrupt] = [SignalKind::terminate(), SignalKind::interrupt()].map(|kind| signal(kind).expect("signals can be watched"));
        listen(&start.settings, services.clone()).await;
        if !start.prompt.is_empty() {
            let conversation = (!start.open_conversation.is_empty()).then_some(start.open_conversation);
            tokio::spawn(async move { services.run_in_shown(conversation.as_deref(), &start.prompt, Source::Saambha).await });
        }
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    });
    runtime.shutdown_timeout(STOP_TIMEOUT);
    ExitCode::SUCCESS
}

fn set_up(start: &Start, headless: bool) -> (Runtime, Arc<Services>) {
    let settings = &start.settings;
    logs::configure(Logger::new(logs::level(&settings.log_level),
                                Some((settings.log_file.clone(), settings.log_max_bytes, settings.log_backups)), true));
    let runtime = runtime();
    let services = compose::services(settings, headless).unwrap_or_else(|e| fail(&e));
    if !start.open_conversation.is_empty() {
        services.resume(&start.open_conversation);
    }
    (runtime, services)
}

fn runtime() -> Runtime {
    // One thread is plenty for the few things the server does at a time.
    tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().expect("a runtime for the server")
}

async fn listen(settings: &Settings, services: Arc<Services>) {
    compose::start(settings, services).await.unwrap_or_else(|e| fail(&e));
}

fn fail(why: &str) -> ! {
    log::error!("{why}");
    std::process::exit(1);
}

#[cfg(feature = "ui")]
mod desktop {
    use std::cell::RefCell;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use gtk::prelude::*;
    use gtk::{gdk, gio, glib};

    use saambha::ui::desktop::Desktop;
    use saambha::ui::hosts::{Host, Hosts};
    use saambha::ui::saved::Saved;
    use saambha::ui::server::{Address, Connection, Server};
    use saambha::ui::{overlay, theme};

    use super::*;

    pub fn run(start: Start) -> ExitCode {
        start_over_if_needed();
        // Judged before the database is made.
        let first_run = !start.settings.preferences_file.exists() && !start.settings.database.exists()
            && std::env::var_os("SAAMBHA_HARNESS").is_none() && start.open_conversation.is_empty();
        let (runtime, services) = set_up(&start, false);
        let Start { settings, open_conversation, prompt } = start;
        let server = Server::new(services.clone(), runtime.handle().clone(), &settings);
        if first_run {
            gtk::init().expect("a display");
            style();
            if !saambha::ui::setup::first_run(&server) {
                return ExitCode::SUCCESS;
            }
            services.new_conversation();
        }
        runtime.block_on(listen(&settings, services));
        show(server.into(), Host::Here, &runtime, Start { settings, open_conversation, prompt }, first_run)
    }

    /// Shows the server at [url], trusted by the CA certificate in the file [ca].
    pub fn connect(start: Start, url: &str, ca: &Path) -> ExitCode {
        let runtime = runtime();
        let (connection, ca) = std::fs::read(ca).map_err(|e| format!("Can't read the CA certificate {}: {e}", ca.display()))
            .and_then(|ca| {
                let connection = Server::connect(url, &ca, runtime.handle().clone(), Arc::new(start.settings.clone()));
                connection.map(|connection| (connection, ca)).map_err(|why| format!("Can't connect: {why}"))
            })
            .unwrap_or_else(|why| {
                eprintln!("{why}");
                std::process::exit(2);
            });
        start_over_if_needed();
        log_to_stderr(&start.settings);
        show_elsewhere(connection, Address::Url { url: url.into(), ca }, &runtime, start)
    }

    /// Shows the Saambha [ssh] is to, through a tunnel that ends with this.
    pub fn connect_over_ssh(start: Start, ssh: settings::Ssh) -> ExitCode {
        start_over_if_needed();
        log_to_stderr(&start.settings);
        let runtime = runtime();
        let address = Address::Ssh(ssh);
        let reached = Server::reach(address.clone(), runtime.handle().clone(), Arc::new(start.settings.clone()));
        let connection = runtime.block_on(reached).unwrap_or_else(|why| {
            eprintln!("{why}");
            std::process::exit(1);
        });
        show_elsewhere(connection, address, &runtime, start)
    }

    /// The log file is the server's own, which may run here too.
    fn log_to_stderr(settings: &Settings) {
        logs::configure(Logger::new(logs::level(&settings.log_level), None, true));
    }

    fn show_elsewhere(connection: Connection, address: Address, runtime: &Runtime, start: Start) -> ExitCode {
        if !start.open_conversation.is_empty() {
            connection.server.resume(&start.open_conversation);
        }
        show(connection, Host::There(address), runtime, start, false)
    }

    /// Starts over under X11 where the dot can't float under Wayland.
    fn start_over_if_needed() {
        if overlay::needs_x11() {
            let error = std::process::Command::new(std::env::current_exe().expect("this program's path"))
                .env("GDK_BACKEND", "x11")
                .args(std::env::args_os().skip(1))
                .exec();
            eprintln!("Can't start over under X11: {error}");
            std::process::exit(1);
        }
    }

    /// Runs the dot and chat panel, of [host] at first, which [connection] is to, till they're quit, the panel [set_up]
    /// just now opening with them.
    fn show(connection: Connection, host: Host, runtime: &Runtime, Start { open_conversation, prompt, .. }: Start, set_up: bool) -> ExitCode {
        let state_dir = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| settings::home().join(".local/state"));
        let state_dir = state_dir.join("saambha");

        let app = gtk::Application::builder()
            .application_id("dev.saambha.desktop")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        if !set_up { app.connect_startup(|_| style()); }
        let desktop = Rc::new(RefCell::new(None)); // held while the app runs
        let (signals, connection, shown) = (runtime.handle().clone(), RefCell::new(Some(connection)), desktop.clone());
        app.connect_activate(move |app| {
            let Some(connection) = connection.take() else { return };
            let server = connection.server.clone();
            let hosts = Rc::new(Hosts::new(glib::host_name().to_string(), host.clone(), Saved::new(state_dir.join("hosts.json"))));
            let (dot, conversations, window) = (Saved::new(state_dir.join("dot.json")), Saved::new(state_dir.join("conversations.json")),
                                                Saved::new(state_dir.join("window.json")));
            let open = !open_conversation.is_empty();
            let started = Desktop::start(app, connection, hosts, dot, conversations, window, open || set_up);
            if !prompt.is_empty() {
                let (server, prompt, conversation) = (server.clone(), prompt.clone(), open.then(|| open_conversation.clone()));
                glib::spawn_future_local(async move { server.send_command(None, conversation.as_deref(), &prompt, Source::Saambha).await });
            }
            shown.replace(Some(started.clone()));
            // The end of a session sends SIGTERM: what's kept for next time is kept first.
            let _in = signals.enter(); // the signals are watched on the server's runtime
            for kind in [SignalKind::terminate(), SignalKind::interrupt()] {
                let mut signal = signal(kind).expect("signals can be watched");
                let (app, started) = (app.clone(), started.clone());
                glib::spawn_future_local(async move {
                    signal.recv().await;
                    started.quitting();
                    app.quit();
                });
            }
        });
        let ended = app.run_with_args(&[std::env::args().next().unwrap_or_default()]);
        if let Some(connection) = desktop.take().and_then(|desktop| desktop.disconnect()) {
            runtime.block_on(connection.close());
        }
        ended.into()
    }

    fn style() {
        theme::apply(&gdk::Display::default().expect("a display"));
    }
}
