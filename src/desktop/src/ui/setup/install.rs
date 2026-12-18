//! Installs a hosted harness for this account only: each provider's own installer, into the home folder.
//! The wizard and Settings share its *Install* flow: the command it will run, with *Run* and *Cancel*,
//! then its latest output line while it runs, and on failure its last error with *Install* again.
//! Speech needs a compiler, so the user runs its command in a terminal.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use tokio::runtime::Handle;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::settings::Settings;
use crate::ui::theme;

/// The shell command that installs [name], shown before it runs: its install setting if set, else the built-in one.
pub(in crate::ui) fn command(s: &Settings, name: &str) -> Option<String> {
    let codex = format!("codex-{}-unknown-linux-musl", std::env::consts::ARCH);
    let (set, built_in) = match name {
        "claude" => (&s.claude_install, "curl -fsSL https://claude.ai/install.sh | bash".to_string()),
        "agy" => (&s.agy_install, "curl -fsSL https://antigravity.google/cli/install.sh | bash".to_string()),
        "codex" => (&s.codex_install, format!("mkdir -p ~/.local/bin && curl -fsSL https://github.com/openai/codex/releases/latest/download/{codex}.tar.gz \
            | tar -xz -C ~/.local/bin && mv ~/.local/bin/{codex} ~/.local/bin/codex")),
        _ => return None,
    };
    Some(if set.is_empty() { built_in } else { set.clone() })
}

/// The command the user runs in a terminal to install speech (whisper.cpp, built from source, and its model,
/// piper and its voice), with the script shipped beside [exe], or the repo's for a development build.
pub(in crate::ui) fn speech_command(exe: &Path) -> String {
    let shipped = exe.with_file_name("speech.sh");
    let script = if shipped.is_file() { shipped }
        else { PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/speech.sh")) };
    format!("sudo apt install -y cmake g++ && bash {}", script.display())
}

/// Whether speech can run, read from disk each time: (in) whisper and its model, (out) piper and its voice.
pub(in crate::ui) fn speech_tools(s: &Settings) -> (bool, bool) {
    (s.whisper_bin.is_file() && s.whisper_model.is_file(), s.piper_bin.is_file() && s.piper_voice.is_file())
}

pub(in crate::ui) fn speech_installed(s: &Settings) -> bool {
    speech_tools(s) == (true, true)
}

/// Runs [command] in bash, failing if any part of a pipe does, sending each line it prints to [lines]; on failure, says its last error line.
pub(in crate::ui) async fn run(command: &str, lines: mpsc::UnboundedSender<String>) -> Result<(), String> {
    let mut child = Command::new("bash").args(["-o", "pipefail", "-c", command])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true)
        .spawn().map_err(|e| e.to_string())?;
    let (out, err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let (_, last_error, status) = tokio::join!(relay(out, lines.clone()), relay(err, lines), child.wait());
    match status {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(last_error.unwrap_or_else(|| format!("It ended with {status}."))),
        Err(e) => Err(e.to_string()),
    }
}

/// Sends on each non-empty line from [from], a progress bar's latest redraw for one drawn with `\r`,
/// and returns the last.
async fn relay(from: impl AsyncRead + Unpin, to: mpsc::UnboundedSender<String>) -> Option<String> {
    let mut lines = BufReader::new(from).lines();
    let mut last = None;
    while let Ok(Some(line)) = lines.next_line().await {
        let Some(line) = line.rsplit('\r').map(str::trim).find(|l| !l.is_empty()) else { continue };
        let _ = to.send(line.to_string());
        last = Some(line.to_string());
    }
    last
}

#[derive(Clone, PartialEq, Debug)]
enum State { Offered, Confirming, Running(String), Failed(String) }

impl State {
    fn note(&self) -> Option<String> {
        match self {
            Self::Offered | Self::Confirming => None,
            Self::Running(said) if said.is_empty() => Some("Installing…".into()),
            Self::Running(said) => Some(said.clone()),
            Self::Failed(why) => Some(format!("Install failed: {why}")),
        }
    }
}

/// An *Install* button that runs [command] once confirmed, writing its notes with [note], and calls
/// [done] when it succeeds. The widget keeps its state, so its holder may move it between parents.
pub(in crate::ui) fn installer(runtime: Handle, command: String, note: fn(&str) -> gtk::Label, done: impl Fn() + 'static) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, theme::SPACE_M);
    let flow = Rc::new(Flow { root: root.downgrade(), runtime, command, note, done: Box::new(done), state: RefCell::new(State::Offered) });
    flow.show();
    root
}

struct Flow {
    root: glib::WeakRef<gtk::Box>,
    runtime: Handle,
    command: String,
    note: fn(&str) -> gtk::Label,
    done: Box<dyn Fn()>,
    state: RefCell<State>,
}

/// What a button does to the flow when clicked.
type Step = Box<dyn Fn(&Rc<Flow>)>;

impl Flow {
    fn set(self: &Rc<Self>, state: State) {
        self.state.replace(state);
        self.show();
    }

    fn show(self: &Rc<Self>) {
        let Some(root) = self.root.upgrade() else { return };
        while let Some(child) = root.first_child() { root.remove(&child); }
        let state = self.state.borrow().clone();
        if let Some(note) = state.note() { root.append(&(self.note)(&note)); }
        let button = |text: &str, next: Step| {
            let button = gtk::Button::builder().label(text).halign(gtk::Align::Start).build();
            // The buttons own the flow, and its running install while it runs: it holds its widget weakly.
            let flow = self.clone();
            button.connect_clicked(move |_| next(&flow));
            button
        };
        match state {
            State::Offered | State::Failed(_) => root.append(&button("Install", Box::new(|f: &Rc<Self>| f.set(State::Confirming)))),
            State::Confirming => {
                let shown = (self.note)(&self.command);
                shown.add_css_class("monospace");
                shown.set_selectable(true);
                root.append(&shown);
                let choices = gtk::Box::new(gtk::Orientation::Horizontal, theme::SPACE_M);
                choices.append(&button("Run", Box::new(|f: &Rc<Self>| f.run())));
                choices.append(&button("Cancel", Box::new(|f: &Rc<Self>| f.set(State::Offered))));
                root.append(&choices);
            }
            State::Running(_) => {}
        }
    }

    fn run(self: &Rc<Self>) {
        self.set(State::Running(String::new()));
        let (lines, mut said) = tokio::sync::mpsc::unbounded_channel();
        let command = self.command.clone();
        let job = self.runtime.spawn(async move { run(&command, lines).await });
        // Leaving the wizard's page, or closing it, stops the install with its widget.
        if let Some(root) = self.root.upgrade() {
            let job = job.abort_handle();
            root.connect_destroy(move |_| job.abort());
        }
        let flow = self.clone();
        glib::spawn_future_local(async move {
            while let Some(line) = said.recv().await { flow.set(State::Running(line)); }
            match job.await.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(()) => { flow.set(State::Offered); (flow.done)(); }
                Err(why) => flow.set(State::Failed(why)),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn lines_of(command: &str) -> (Result<(), String>, Vec<String>) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let result = run(command, tx).await;
        let mut lines = Vec::new();
        while let Ok(line) = rx.try_recv() { lines.push(line); }
        (result, lines)
    }

    #[tokio::test]
    async fn a_run_passes_on_each_line_and_succeeds_with_its_command() {
        let (result, lines) = lines_of("echo one; printf '10%%\\r50%%\\r\\n'; echo two >&2").await;
        assert_eq!(result, Ok(()));
        assert_eq!(lines.len(), 3);
        assert!(lines.contains(&"50%".to_string()) && lines.contains(&"two".to_string()));
    }

    #[tokio::test]
    async fn a_failed_run_says_its_last_error_line() {
        let (result, _) = lines_of("echo fine; echo first >&2; echo 'no network' >&2; exit 3").await;
        assert_eq!(result, Err("no network".into()));
        assert!(lines_of("false | cat").await.0.is_err(), "a failing download into a pipe fails the run");
    }

    fn settings(var: impl Fn(&str) -> Option<String>) -> Settings {
        let dir = tempfile::tempdir().unwrap();
        Settings::new(dir.path(), dir.path(), var).unwrap()
    }

    // HARN-1
    #[test]
    fn an_install_setting_replaces_the_built_in_command() {
        let s = settings(|key| (key == "SAAMBHA_AGY_INSTALL").then(|| "echo mine".to_string()));
        assert_eq!(command(&s, "agy").as_deref(), Some("echo mine"));
        assert!(command(&s, "claude").unwrap().contains("claude.ai/install.sh"));
        assert_eq!(command(&s, "builtin"), None);
    }

    // SETUP-6
    #[test]
    fn checking_again_finds_speech_once_its_script_has_installed_it() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::new(dir.path(), dir.path(), |_| None).unwrap();
        assert_eq!(speech_tools(&s), (false, false));
        let script = include_str!("../../../../../scripts/speech.sh");
        for (file, then) in [(&s.whisper_bin, (false, false)), (&s.whisper_model, (true, false)),
                             (&s.piper_bin, (true, false)), (&s.piper_voice, (true, true))] {
            let name = file.file_name().unwrap().to_str().unwrap();
            assert!(script.contains(name), "{name} is what speech.sh installs");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
            assert_eq!(speech_tools(&s), then);
        }
        assert!(speech_installed(&s));
    }

    #[test]
    fn speech_installs_with_the_script_shipped_beside_the_app_else_the_repos() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("saambha");
        let repo = speech_command(&exe);
        assert!(repo.starts_with("sudo apt install -y cmake g++ && bash /"));
        assert!(std::path::Path::new(repo.rsplit(' ').next().unwrap()).is_file(), "a development build runs the repo's script");
        std::fs::write(dir.path().join("speech.sh"), "").unwrap();
        assert_eq!(speech_command(&exe), format!("sudo apt install -y cmake g++ && bash {}", dir.path().join("speech.sh").display()));
    }

    // SETUP-4, HARN-1
    #[test]
    fn an_install_says_its_latest_line_while_it_runs_and_its_last_error_when_it_fails() {
        assert_eq!(State::Offered.note(), None);
        assert_eq!(State::Confirming.note(), None);
        assert_eq!(State::Running(String::new()).note().as_deref(), Some("Installing…"));
        assert_eq!(State::Running("50%".into()).note().as_deref(), Some("50%"));
        assert_eq!(State::Failed("no network".into()).note().as_deref(), Some("Install failed: no network"));
    }
}
