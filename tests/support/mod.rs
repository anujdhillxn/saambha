//! The app as its users and devices meet it: the release binary, on its own port and files, with the
//! fakes standing in for the agent CLIs, whisper and piper: the ones the binary was built with, in the
//! fakes/ folder beside SAAMBHA_BIN when it's set and holds them, src/desktop/tests/fakes otherwise. Its
//! settings are the documented SAAMBHA_<NAME> variables; what it shows on the desktop is read, and
//! clicked, through the accessibility tree (support/desktop.py).

#![allow(dead_code)] // each test program uses part of it

pub mod context;
pub mod git;
pub mod display;
pub mod mcp;
pub mod model;
pub mod pages;

use std::net::{IpAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};

pub const LAN: [u8; 4] = [127, 0, 0, 2];
pub const STRANGER: [u8; 4] = [127, 0, 0, 3];
/// This machine: the hotkey and the agent.
pub const HERE: [u8; 4] = [127, 0, 0, 1];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// The build under test: SAAMBHA_BIN, or the release build.
pub fn binary() -> PathBuf {
    let path = std::env::var_os("SAAMBHA_BIN").map(PathBuf::from).unwrap_or_else(|| repo().join("src/desktop/target/release/saambha"));
    assert!(path.is_file(), "no {}: `cargo build --release` in src/desktop/, or set SAAMBHA_BIN", path.display());
    path
}

pub fn fake(name: &str) -> String {
    let beside = std::env::var_os("SAAMBHA_BIN")
        .and_then(|bin| PathBuf::from(bin).parent().map(|dir| dir.join("fakes").join(name)))
        .filter(|path| path.is_file());
    beside.unwrap_or_else(|| repo().join("src/desktop/tests/fakes").join(name)).to_string_lossy().into_owned()
}

/// The tests' own fake Codex CLI (support/codex), for SAAMBHA_CODEX_BIN.
pub fn fake_codex() -> String {
    repo().join("tests/support/codex").to_string_lossy().into_owned()
}

/// The tests' own fake Claude CLI (support/claude), whose cost on a resumed session is its running total.
pub fn fake_claude() -> String {
    repo().join("tests/support/claude").to_string_lossy().into_owned()
}

pub fn has_desktop() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some()
}

pub struct App {
    process: Child,
    pub url: String,
    pub work: tempfile::TempDir,
    pub harness: &'static str,
    ca: reqwest::Certificate,
    lease: Option<display::DisplayLease>,
}

impl Drop for App {
    fn drop(&mut self) {
        display::unregister_pid(self.process.id());
        if let Ok(Some(status)) = self.process.try_wait() {
            eprintln!("Saambha {} exited before teardown: {status}", self.process.id());
            return;
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Generates the test CA and server certs once per test binary and returns their folder.
fn cached_certs() -> &'static Path {
    static CERTS: OnceLock<tempfile::TempDir> = OnceLock::new();
    CERTS
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            let made = Command::new(repo().join("scripts/gen_certs.sh")).arg(dir.path()).output().unwrap();
            assert!(made.status.success(), "{made:?}");
            dir
        })
        .path()
}

/// A fresh profile's files, [history] its chat history (see [seed_history]) at `history.sqlite3`, if any:
/// with none, no database, as on a fresh profile.
pub fn prepare_work(history: &[Value]) -> tempfile::TempDir {
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    let certs = cached_certs();
    for file in ["ca.pem", "cert.pem", "key.pem"] {
        std::fs::copy(certs.join(file), dir.join(file)).unwrap();
    }
    for folder in ["agent/.agy", "skills", "voice", "whisper", "state"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    std::fs::write(dir.join("agent/system-prompt.md"), "Reply to the user.").unwrap();
    std::fs::write(dir.join("agent/.agy/hooks.json"), "{}").unwrap();
    if !history.is_empty() {
        seed_history(&dir.join(HISTORY_DATABASE), history);
    }
    work
}

impl App {
    /// The app with [harness] and [extra] settings, [history] its chat history (see [seed_history]), on its own
    /// isolated virtual display, once it answers.
    pub async fn start(harness: &'static str, extra: &[(&str, &str)], history: &[Value]) -> App {
        let lease = tokio::task::spawn_blocking(display::acquire).await.unwrap();
        App::start_in(prepare_work(history), harness, extra, Some(lease)).await
    }

    /// Like [start], on [work] (from [prepare_work], changed as a test needs before the first start).
    pub async fn start_with_files(work: tempfile::TempDir, harness: &'static str, extra: &[(&str, &str)]) -> App {
        let lease = tokio::task::spawn_blocking(display::acquire).await.unwrap();
        App::start_in(work, harness, extra, Some(lease)).await
    }

    /// Like [start], with `support/wm.py` managing the virtual display before the app starts.
    pub async fn start_with_wm(harness: &'static str, extra: &[(&str, &str)], history: &[Value]) -> App {
        let lease = tokio::task::spawn_blocking(|| {
            let lease = display::acquire();
            lease.slot().ensure_wm();
            lease
        })
        .await
        .unwrap();
        App::start_in(prepare_work(history), harness, extra, Some(lease)).await
    }

    /// Like [start], but on the host's desktop session (for `cost.rs`, which measures real-session cost).
    pub async fn start_on_host(harness: &'static str, extra: &[(&str, &str)], history: &[Value]) -> App {
        assert!(has_desktop(), "a desktop session (or xvfb-run)");
        App::start_in(prepare_work(history), harness, extra, None).await
    }

    /// Whether [condition] comes true within 10 seconds, as [eventually]; if Saambha exits meanwhile, a
    /// panic saying so, with what it reported, after [did].
    pub async fn until(&self, did: &str, condition: impl AsyncFn() -> bool) -> bool {
        let pid = self.pid() as i32;
        let met = eventually(async || !running(pid) || condition().await).await;
        assert!(running(pid), "{did}; expected Saambha still running; it exited: {}", self.report());
        met && condition().await
    }

    /// Quits it as a session's end does (SIGTERM), and starts it again on the same files, home and display.
    pub async fn restart(self, extra: &[(&str, &str)]) -> App {
        self.restart_with(extra, |_| {}).await
    }

    /// Quits it as [restart] does, changes its files with [change] while it's down, and starts it again.
    pub async fn restart_with(mut self, extra: &[(&str, &str)], change: impl FnOnce(&Path)) -> App {
        let _ = Command::new("kill").arg(self.pid().to_string()).status();
        let pid = self.pid() as i32;
        eventually(async || !running(pid)).await; // saves what it keeps on the way out
        let (work, harness, lease) = (
            std::mem::replace(&mut self.work, tempfile::tempdir().unwrap()),
            self.harness,
            self.lease.take(),
        );
        drop(self);
        change(work.path());
        App::start_in(work, harness, extra, lease).await
    }

    /// Like [start_with_files], for a first launch (SETUP-9): the setup window comes up before the HTTPS API
    /// listens (it listens only once setup is finished, SETUP-1), so this waits for the app's windows on the
    /// accessibility bus instead of the API.
    pub async fn start_setup(work: tempfile::TempDir, harness: &'static str, extra: &[(&str, &str)]) -> App {
        let lease = tokio::task::spawn_blocking(display::acquire).await.unwrap();
        match App::launch(work, harness, extra, Some(lease), true, false, &[]).await {
            Ok(app) => app,
            Err(failed) => panic!("its setup window never came up on the accessibility bus: {:?}, {}", failed.exited, failed.report),
        }
    }

    /// Unlike the settings shorthand, pass extra through as environment even for OPEN_CONVERSATION.
    pub async fn start_with_args(work: tempfile::TempDir, harness: &'static str, extra: &[(&str, &str)], args: &[&str]) -> Result<App, StartFailure> {
        let lease = tokio::task::spawn_blocking(display::acquire).await.unwrap();
        App::launch(work, harness, extra, Some(lease), args.contains(&"--connect") || args.contains(&"--ssh"), false, args).await
    }

    async fn start_in(work: tempfile::TempDir, harness: &'static str, extra: &[(&str, &str)], lease: Option<display::DisplayLease>) -> App {
        match App::try_start_in(work, harness, extra, lease).await {
            Ok(app) => app,
            Err(failed) => panic!("it never answered: {:?}, {}", failed.exited, failed.report),
        }
    }

    /// Starts it on [work] (see [prepare_work]) on its own virtual display: the app once it answers, or,
    /// if it exits first or never answers, what it reported (its stderr and log) and how it ended.
    pub async fn try_start(work: tempfile::TempDir, harness: &'static str, extra: &[(&str, &str)]) -> Result<App, StartFailure> {
        let lease = tokio::task::spawn_blocking(display::acquire).await.unwrap();
        App::try_start_in(work, harness, extra, Some(lease)).await
    }

    async fn try_start_in(work: tempfile::TempDir, harness: &'static str, extra: &[(&str, &str)], lease: Option<display::DisplayLease>) -> Result<App, StartFailure> {
        let mut args = Vec::new();
        let mut env = Vec::new();
        for &(name, value) in extra {
            if name == "OPEN_CONVERSATION" {
                args.extend(["--open-conversation", value]);
            } else {
                env.push((name, value));
            }
        }
        App::launch(work, harness, &env, lease, false, false, &args).await
    }

    pub async fn server(history: &[Value], extra: &[(&str, &str)], args: &[&str]) -> App {
        Self::server_with_files(prepare_work(history), extra, args).await
    }

    pub async fn server_with_files(work: tempfile::TempDir, extra: &[(&str, &str)], args: &[&str]) -> App {
        App::launch(work, "claude", extra, None, false, true, args).await
            .unwrap_or_else(|e| panic!("SRV-1: {args:?} without display expected HTTPS /status 200; exit {:?}, {}", e.exited, e.report))
    }

    pub fn exit_status(&mut self) -> Option<std::process::ExitStatus> {
        self.process.try_wait().unwrap()
    }

    /// Starts it, then waits for its API to answer, or with [on_desktop], for something of it on the accessibility bus.
    async fn launch(work: tempfile::TempDir, harness: &'static str, extra: &[(&str, &str)], lease: Option<display::DisplayLease>, on_desktop: bool, headless: bool, args: &[&str]) -> Result<App, StartFailure> {
        let dir = work.path();
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let port = args.windows(2).find(|p| p[0]=="--port").and_then(|p| p[1].parse().ok()).unwrap_or_else(free_port);
        let settings = [
            ("PORT", port.to_string()),
            ("HARNESS", harness.into()),
            ("CERT_FILE", path("cert.pem")),
            ("KEY_FILE", path("key.pem")),
            ("HISTORY_DATABASE", path(HISTORY_DATABASE)),
            ("LOG_FILE", path("saambha.log")),
            ("WORKSPACE", path("agent")),
            ("SKILLS_DIR", path("skills")),
            ("CLAUDE_BIN", fake("claude")),
            ("AGY_BIN", fake("agy")),
            ("CODEX_BIN", path("no-codex")), // no Codex CLI unless a test gives one (a real one may be on PATH)
            ("AGY_WORKSPACE", path("agy")),
            ("AGY_SETTINGS", path("agy-settings.json")),
            ("PIPER_BIN", fake("piper")),
            ("PIPER_VOICE", path("voice/voice.onnx")),
            ("APLAY_BIN", fake("aplay")),
            ("WHISPER_BIN", fake("whisper-cli")),
            ("WHISPER_MODEL", path("whisper/model.bin")),
            ("OLLAMA_URL", "http://127.0.0.1:9".into()), // no builtin model (titles.rs gives its own), so no real one answers
            ("HEAVY_CPU_LOAD", "100".into()), // parallel test runs on 4-core CI runners shouldn't trip the CPU-busy pause
        ];
        let mut command = Command::new(binary());
        command.args(args);
        if headless {
            command.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY").env_remove("XDG_RUNTIME_DIR");
        }
        // A test's own stand-ins for system commands come first.
        if dir.join("test-bin").is_dir() { command.env("PATH", format!("{}:{}", path("test-bin"), std::env::var("PATH").unwrap())); }
        // Only these settings: none inherited from a Saambha this runs under.
        for (name, _) in std::env::vars().filter(|(name, _)| name.starts_with("SAAMBHA_")) {
            command.env_remove(name);
        }
        if let Some(ref lease) = lease {
            lease.slot().apply_env(&mut command);
        }
        command
            .envs(settings.iter().map(|(name, value)| (format!("SAAMBHA_{name}"), value.as_str())))
            .envs(extra.iter().map(|(name, value)| (format!("SAAMBHA_{name}"), *value)))
            .env("HOME", dir)
            .env_remove("CLAUDE_CONFIG_DIR") // Keep Claude sessions under the test HOME.
            .env("XDG_STATE_HOME", dir.join("state"));
        // A setting given empty is left unset, so the app uses its default.
        for (name, _) in extra.iter().filter(|(_, value)| value.is_empty()) {
            command.env_remove(format!("SAAMBHA_{name}"));
        }
        let stderr = std::fs::File::create(dir.join("stderr.txt")).unwrap();
        let log_from = std::fs::metadata(dir.join("saambha.log")).map_or(0, |m| m.len() as usize); // earlier starts' lines aren't this one's
        let process = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr).spawn().unwrap();
        if let Some(ref lease) = lease {
            display::register_pid(process.id(), lease.slot().clone());
        }
        let ca = reqwest::Certificate::from_pem(&std::fs::read(dir.join("ca.pem")).unwrap()).unwrap();
        let mut app = App { process, url: format!("https://127.0.0.1:{port}"), work, harness, ca, lease };
        let probe = app.device(HERE);
        let pid = app.pid();
        let answers = async || if on_desktop {
            let out = desktop_request(pid, &["names"]).await;
            out.status.success() && !out.stdout.is_empty()
        } else {
            probe.http.get(format!("{}/status", probe.url)).send().await.is_ok_and(|r| r.status() == StatusCode::OK)
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            if answers().await {
                return Ok(app);
            }
            if let Ok(Some(status)) = app.process.try_wait() {
                return Err(StartFailure { exited: Some(status), report: app.report_since(log_from), work: app.stop() });
            }
            if tokio::time::Instant::now() > deadline {
                return Err(StartFailure { exited: None, report: app.report_since(log_from), work: app.stop() });
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Quits it as a session's end does (SIGTERM), once it has, and hands back its files.
    pub fn stop(mut self) -> tempfile::TempDir {
        let _ = Command::new("kill").arg(self.pid().to_string()).status();
        let _ = self.process.wait();
        std::mem::replace(&mut self.work, tempfile::tempdir().unwrap())
    }

    /// What it has reported: its stderr and its log.
    /// What this start reported: its stderr and the log lines it added after byte [log_from].
    fn report_since(&self, log_from: usize) -> String {
        let log = std::fs::read(self.work.path().join("saambha.log")).unwrap_or_default();
        let fresh = String::from_utf8_lossy(log.get(log_from..).unwrap_or_default());
        format!("{}\n{}", self.file("stderr.txt").trim(), fresh.trim()).trim().to_string()
    }

    pub fn report(&self) -> String {
        format!("stderr: {:?}; log: {:?}", self.file("stderr.txt"), self.file("saambha.log"))
    }

    /// Its history now, read from its database (see [read_history]): its exchanges, in insertion order.
    pub fn history(&self) -> Vec<Value> {
        read_history(&self.work.path().join(HISTORY_DATABASE))
    }

    /// Applies this app's display environment (DISPLAY, AT_SPI_BUS_ADDRESS) to [cmd].
    pub fn apply_display_env(&self, cmd: &mut Command) {
        if let Some(ref lease) = self.lease {
            lease.slot().apply_env(cmd);
        }
    }

    /// Starts `support/wm.py` on this app's display (if not already running) and returns its log path.
    pub fn wm_log(&self) -> Option<PathBuf> {
        self.lease.as_ref().map(|lease| lease.slot().ensure_wm())
    }

    /// Takes keyboard focus away from the app's window, then gives it back (`support/focus.py`), as when the
    /// user switches to another window and back.
    pub async fn refocus(&self) {
        let mut cmd = Command::new("python3");
        cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("support").join("focus.py")).arg(self.pid().to_string());
        self.apply_display_env(&mut cmd);
        let out = tokio::task::spawn_blocking(move || cmd.output()).await.unwrap().expect("run focus.py");
        assert!(out.status.success(), "test setup: couldn't move focus away from the app's window and back: {}", String::from_utf8_lossy(&out.stderr));
    }

    pub fn pid(&self) -> u32 {
        self.process.id()
    }

    /// Runs the `saambha` binary against this instance's port and CA.
    pub fn cli(&self, args: &[&str], env: &[(&str, &str)], cwd: Option<&Path>) -> std::process::Output {
        self.cli_command(args, env, cwd).output().unwrap()
    }

    pub fn cli_command(&self, args: &[&str], env: &[(&str, &str)], cwd: Option<&Path>) -> Command {
        let port = self.url.rsplit_once(':').unwrap().1;
        let mut cmd = Command::new(binary());
        cmd.args(args)
            .env("SAAMBHA_PORT", port)
            .env("SAAMBHA_CERT_FILE", self.work.path().join("cert.pem"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("SAAMBHA_CONVERSATION");
        for (k, v) in env {
            cmd.env(k, v);
        }
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        cmd
    }

    /// A client connecting from [ip], trusting only the app's CA.
    pub fn device(&self, ip: [u8; 4]) -> Client {
        let http = reqwest::Client::builder().tls_certs_only([self.ca.clone()]).local_address(IpAddr::from(ip))
            .timeout(Duration::from_secs(30)).build().unwrap();
        Client { http, url: self.url.clone() }
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.work.path().join(path)
    }

    pub fn file(&self, path: &str) -> String {
        std::fs::read_to_string(self.work.path().join(path)).unwrap_or_default()
    }

    pub fn write(&self, path: &str, text: &str) {
        std::fs::write(self.work.path().join(path), text).unwrap();
    }

    /// What the fake piper was last given to say.
    pub fn spoken(&self) -> String {
        self.file("voice/spoken.txt")
    }

    /// The fake piper speaking it.
    pub fn piper(&self) -> i32 {
        self.file("voice/piper.pid").trim().parse().unwrap()
    }

    /// The fake agent's runs (their arguments), oldest first.
    pub fn agent_calls(&self) -> Vec<Vec<String>> {
        let folder = if self.harness == "agy" { "agy" } else { "agent" }; // agy runs in its own
        self.file(&format!("{folder}/{}_calls.jsonl", self.harness)).lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()["args"].as_array().unwrap()
                .iter().map(|a| a.as_str().unwrap().to_string()).collect())
            .collect()
    }

    /// Every name and description it shows on the desktop.
    pub async fn on_screen(&self) -> Vec<String> {
        let out = desktop(self.pid(), &["names"]).await;
        String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
    }

    /// Every accessible description it shows on the desktop.
    pub async fn descriptions(&self) -> Vec<String> {
        let out = desktop(self.pid(), &["descriptions"]).await;
        String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
    }

    /// Clicks the button named [name] on the desktop, once it's there.
    pub async fn click(&self, name: &str) {
        if !eventually(async || desktop(self.pid(), &["click", name]).await.status.success()).await {
            let tree = desktop(self.pid(), &["names"]).await;
            panic!("no {name} button; on screen: {:?}; {}", self.on_screen().await, String::from_utf8_lossy(&tree.stderr));
        }
    }

    /// Clicks, with the mouse, the list item holding [name] (a conversation in the list, say), once it's there.
    pub async fn pick(&self, name: &str) {
        if !eventually(async || desktop(self.pid(), &["pick", name]).await.status.success()).await {
            panic!("no list item holding {name:?} to pick; on screen: {:?}", self.on_screen().await);
        }
    }

    /// Puts the pointer over the list item holding [name] (`which`: "0" for the first such, "selected" for
    /// the selected one) and leaves it there: what the item shows while hovered ("state: …" lines, then
    /// its names and descriptions), or None if there's no such item.
    pub async fn hover(&self, name: &str, which: &str) -> Option<Vec<String>> {
        let out = desktop(self.pid(), &["hover", name, which]).await;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect())
    }

    /// Moves the pointer off every window.
    pub async fn pointer_away(&self) {
        let _ = desktop(self.pid(), &["away"]).await;
    }

    /// Hovers the conversation row holding [name] (`which` as for [hover]), clicks its *Conversation menu*
    /// button (CHAT-8) and picks [item] in the menu. Err with what was seen if the button or the item
    /// wasn't offered.
    pub async fn row_menu(&self, name: &str, which: &str, item: &str) -> Result<(), String> {
        let seen = std::cell::RefCell::new(String::new());
        let opened = eventually(async || {
            let out = desktop(self.pid(), &["rowclick", name, which]).await;
            *seen.borrow_mut() = format!("{}{}", String::from_utf8_lossy(&out.stdout).replace('\n', " | "), String::from_utf8_lossy(&out.stderr).trim());
            out.status.success()
        }).await;
        if !opened {
            let seen = seen.into_inner();
            return Err(format!("no Conversation menu button in the hovered row holding {name:?}; the row showed: [{seen}]; on screen: {:?}", self.on_screen().await));
        }
        let offered = eventually(async || self.on_screen().await.iter().any(|s| s == item)).await;
        if !offered {
            let shown = self.on_screen().await;
            let _ = desktop(self.pid(), &["rowclick", name, which]).await; // close it again
            self.pointer_away().await;
            return Err(format!("its menu offered no {item:?}; on screen with it open: {shown:?}"));
        }
        // Nothing more after the pick: what it brings (a toast, say) may not last long.
        let picked = eventually(async || desktop(self.pid(), &["press", item]).await.status.success()).await;
        if picked { Ok(()) } else { Err(format!("couldn't pick {item:?} in its menu")) }
    }

    /// Clicks the dot with the mouse (its window: the one holding its status line), once it's there.
    pub async fn click_dot(&self) {
        if !eventually(async || desktop(self.pid(), &["dot"]).await.status.success()).await {
            let tried = desktop(self.pid(), &["dot"]).await;
            panic!("couldn't click the dot (the window holding what's described \"Ready\" or \"… running\"); descriptions on screen: {:?}; {}", self.descriptions().await, String::from_utf8_lossy(&tried.stderr));
        }
    }

    /// Types [text] into the chat's text field on the desktop and clicks Send, once the field is there.
    pub async fn type_in_chat(&self, text: &str) {
        if !eventually(async || desktop(self.pid(), &["send", text]).await.status.success()).await {
            let tree = desktop(self.pid(), &["send", text]).await;
            panic!("no text field to type {text:?} into; on screen: {:?}; {}", self.on_screen().await, String::from_utf8_lossy(&tree.stderr));
        }
    }
}

/// Why the app didn't start: how it exited (None: it kept running without answering) and what it reported.
#[derive(Debug)]
pub struct StartFailure {
    pub exited: Option<std::process::ExitStatus>,
    /// This start's own stderr and new log lines (none from earlier starts).
    pub report: String,
    /// Its files, as it left them.
    pub work: tempfile::TempDir,
}

/// Where a profile's history database is, in its files (SAAMBHA_HISTORY_DATABASE).
pub const HISTORY_DATABASE: &str = "history.sqlite3";

/// The text of [v], a string as it is, anything else as JSON; empty for none.
fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Writes [history] to a new database at [path] in the schema of specs/saambha.sql (HIST-1). Each entry is
/// an exchange, in insertion order: session, time (Unix seconds), said, reply, details, next, steps, usage,
/// automatic, origin, and title (its conversation's, from the first entry that gives one).
pub fn seed_history(path: &Path, history: &[Value]) {
    let schema = std::fs::read_to_string(repo().join("specs/saambha.sql")).expect("specs/saambha.sql, the history database's schema (HIST-1)");
    let mut db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(&schema).unwrap();
    db.execute_batch("PRAGMA user_version = 4;").unwrap();
    let tx = db.transaction().unwrap();
    for e in history {
        let session = text(&e["session"]);
        let time = e["time"].as_f64().unwrap_or(0.0);
        tx.execute(
            "INSERT INTO conversations (session, first_at, last_at) VALUES (?1, ?2, ?2)
             ON CONFLICT(session) DO UPDATE SET first_at = min(first_at, ?2), last_at = max(last_at, ?2)",
            rusqlite::params![session, time],
        ).unwrap();
        let title = text(&e["title"]);
        if !title.is_empty() {
            tx.execute("UPDATE conversations SET title = ?2 WHERE session = ?1 AND title = ''", rusqlite::params![session, title]).unwrap();
        }
        let id: i64 = tx.query_row("SELECT id FROM conversations WHERE session = ?1", [&session], |r| r.get(0)).unwrap();
        if !text(&e["reply"]).is_empty() {
            tx.execute("UPDATE conversations SET first_answered = 1 WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM exchanges WHERE conversation_id = ?1)", [id]).unwrap();
        }
        let steps = match &e["steps"] { Value::Null => "[]".to_string(), v => v.to_string() };
        let usage = match &e["usage"] { Value::Null => None, v => Some(v.to_string()) };
        tx.execute(
            "INSERT INTO exchanges (conversation_id, asked_at, automatic, said, reply, details, next_command, steps_json, usage_json, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![id, time, e["automatic"].as_bool().unwrap_or(false) as i64, text(&e["said"]), text(&e["reply"]),
                text(&e["details"]), text(&e["next"]), steps, usage, text(&e["origin"])],
        ).unwrap();
    }
    tx.commit().unwrap();
}

/// The history in the database at [path] (none if there's none), each exchange in insertion order in the
/// fields [seed_history] takes, empty ones left out; a conversation's title is on its first exchange.
pub fn read_history(path: &Path) -> Vec<Value> {
    if !path.exists() {
        return Vec::new();
    }
    let db = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let mut rows = db.prepare(
        "SELECT c.session, c.title, e.asked_at, e.automatic, e.said, e.reply, e.details, e.next_command, e.steps_json, e.usage_json, e.origin,
                e.id = (SELECT min(id) FROM exchanges WHERE conversation_id = c.id)
         FROM exchanges e JOIN conversations c ON c.id = e.conversation_id ORDER BY e.id",
    ).unwrap_or_else(|e| panic!("HIST-1: reading the history database {} in the specs/saambha.sql schema failed: {e}", path.display()));
    rows.query_map([], |r| {
        let mut e = serde_json::Map::new();
        e.insert("session".into(), json!(r.get::<_, String>(0)?));
        e.insert("time".into(), json!(r.get::<_, f64>(2)?));
        let first: bool = r.get(11)?;
        let title: String = r.get(1)?;
        if first && !title.is_empty() { e.insert("title".into(), json!(title)); }
        if r.get::<_, i64>(3)? != 0 { e.insert("automatic".into(), json!(true)); }
        for (i, k) in [(4, "said"), (5, "reply"), (6, "details"), (7, "next"), (10, "origin")] {
            let v: String = r.get(i)?;
            if !v.is_empty() { e.insert(k.into(), json!(v)); }
        }
        let steps: String = r.get(8)?;
        let steps: Value = serde_json::from_str(&steps).unwrap_or(Value::String(steps));
        if steps.as_array().is_none_or(|a| !a.is_empty()) { e.insert("steps".into(), steps); }
        if let Some(usage) = r.get::<_, Option<String>>(9)? {
            e.insert("usage".into(), serde_json::from_str(&usage).unwrap_or(Value::String(usage)));
        }
        Ok(Value::Object(e))
    }).unwrap().map(Result::unwrap).collect()
}

pub async fn desktop(pid: u32, args: &[&str]) -> std::process::Output {
    let out = desktop_request(pid, args).await;
    // Linux stat field 52 is the wait status. Don't reap the child: App owns it.
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        && let Some((_, fields)) = stat.rsplit_once(") ")
        && fields.starts_with("Z ")
        && let Some(raw) = fields.split_whitespace().nth(49).and_then(|n| n.parse().ok())
    {
        use std::os::unix::process::ExitStatusExt;
        panic!("Saambha {pid} died during accessibility check {:?}: {}", args.first(), std::process::ExitStatus::from_raw(raw));
    }
    out
}

async fn desktop_request(pid: u32, args: &[&str]) -> std::process::Output {
    if let Some(slot) = display::slot_for_pid(pid) {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        return tokio::task::spawn_blocking(move || {
            let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            slot.desktop(pid, &refs)
        })
        .await
        .unwrap();
    }
    tokio::process::Command::new("python3").arg(repo().join("tests/support/desktop.py")).arg(pid.to_string()).args(args)
        .output().await.unwrap()
}

pub struct Client {
    pub http: reqwest::Client,
    pub url: String,
}

impl Client {
    pub async fn send(&self, request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = request.send().await.unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.send(self.http.get(format!("{}{path}", self.url))).await
    }

    pub async fn post(&self, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = self.http.post(format!("{}{path}", self.url));
        self.send(match body {
            Some(body) => request.json(&body),
            None => request,
        }).await
    }

    pub async fn delete(&self, path: &str) -> (StatusCode, Value) {
        self.send(self.http.delete(format!("{}{path}", self.url))).await
    }
}

/// Whether [condition] comes true within 10 seconds.
pub async fn eventually(condition: impl AsyncFn() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if condition().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    condition().await
}

pub fn running(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| stat.split_whitespace().nth(2) != Some("Z"))
}

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// A node of the accessibility tree as `desktop.py tree` shows it: its role, name and extents
/// (x, y, width, height, in its window's pixels).
#[derive(Debug, Clone)]
pub struct Node { pub role: String, pub name: String, pub at: [i64; 4] }

impl Node {
    pub fn right(&self) -> i64 { self.at[0] + self.at[2] }
    pub fn bottom(&self) -> i64 { self.at[1] + self.at[3] }
    /// Whether it's something shown (a named node, or an icon or image) rather than an unnamed layout box.
    pub fn shown(&self) -> bool { self.at[2] > 0 && (!self.name.is_empty() || ["icon", "image"].contains(&self.role.as_str())) }
    /// Whether [other] shares any of this node's rows of pixels.
    pub fn level_with(&self, other: &Node) -> bool { self.at[1] < other.bottom() && other.at[1] < self.bottom() }
    /// Whether this node's box holds [other]'s whole box.
    pub fn holds(&self, other: &Node) -> bool {
        self.at[0] <= other.at[0] && self.at[1] <= other.at[1] && other.right() <= self.right() && other.bottom() <= self.bottom()
    }
}

/// Every node on screen with extents, from the accessibility tree, in tree order.
pub async fn nodes(app: &App) -> Vec<Node> {
    let out = desktop(app.pid(), &["tree"]).await;
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| {
        let c: Vec<&str> = l.split('\t').collect();
        let at: Vec<i64> = c.get(4)?.trim_matches(['(', ')']).split(',').filter_map(|n| n.trim().parse().ok()).collect();
        Some(Node { role: c[0].to_string(), name: c[1].trim_matches(['\'', '"']).to_string(), at: <[i64; 4]>::try_from(at).ok()? })
    }).collect()
}

/// The first of [nodes] named [name] whose role is one of [roles] (any role if empty).
pub fn named<'a>(nodes: &'a [Node], name: &str, roles: &[&str]) -> Option<&'a Node> {
    nodes.iter().find(|n| n.name == name && (roles.is_empty() || roles.contains(&n.role.as_str())))
}

/// CHAT-27 checks the same turn in saved history and the reply tooltip.
pub async fn check_usage(app: &App, message: &str, sent: &str, expected: Value) {
    let history = app.history();
    let item = history.iter().find(|e| e["said"] == message)
        .unwrap_or_else(|| panic!("CHAT-27: {sent}; expected the exchange in history; got {history:?}"));
    let usage = &item["usage"];
    let shown = app.descriptions().await;
    // Match the numeric fields in display order, independent of labels, punctuation and decimal precision.
    let fields = ["cost_usd", "seconds", "turns", "input_tokens", "output_tokens", "cache_read_tokens", "cache_write_tokens"];
    let matches = |description: &String| {
        let numbers: Vec<f64> = description.split(|c: char| !c.is_ascii_digit() && c != '.')
            .filter_map(|part| part.parse().ok()).collect();
        numbers.len() == fields.len() && fields.iter().zip(numbers).all(|(key, shown)| {
            expected[key].as_f64().is_none_or(|value| (value - shown).abs() < 1e-8)
        })
    };
    assert!(expected.as_object().unwrap().iter().all(|(key, value)| same_number(value, &usage[key]))
        && shown.iter().any(matches),
        "CHAT-27: {sent}; expected {expected} in history and under the reply; got {usage} and {shown:?}");
}

fn same_number(expected: &Value, got: &Value) -> bool {
    expected.as_f64().zip(got.as_f64()).is_some_and(|(a,b)| (a-b).abs() < 1e-8)
}

/// A fresh lower-case word for names and messages.
pub fn word() -> String {
    use std::hash::{BuildHasher, RandomState};
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

pub async fn check_switch(app: &App, name: &str, expected: &str) {
    let state = async || String::from_utf8_lossy(&desktop(app.pid(), &["switch", name]).await.stdout).trim().to_owned();
    assert!(eventually(async || state().await == expected).await,
        "MODEL-1, MODEL-4: expected {name:?} {expected:?}, got {:?}; screen {:?}", state().await, app.on_screen().await);
}

pub async fn flip(app: &App, name: &str, expected: &str) {
    assert!(eventually(async || desktop(app.pid(), &["switch", name, "click"]).await.status.success()).await,
        "MODEL-1, MODEL-4: expected to toggle {name:?}; screen {:?}", app.on_screen().await);
    check_switch(app, name, expected).await;
}
