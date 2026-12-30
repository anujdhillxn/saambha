//! The way to a Saambha on another machine (`saambha --ssh`): finding its server, starting it if it isn't running,
//! and an SSH tunnel to it, opened again whenever it's lost.

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::runtime::Handle;
use tokio::sync::watch::error::RecvError;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use super::client::Client;
use super::remote::{LATEST, SOONEST};
use crate::settings::Ssh;

/// Run there with the program and, if it's given, the port: prints the server's port and CA certificate, once it's
/// running. It goes through the user's login shell, whichever that is, in single quotes: so none in it, nor
/// backslashes or line ends. What the server says is kept by `tail` till it's known to run, as a file of all of it
/// would grow for as long as it does.
const FIND: &str = "\
PATH=$PATH:$HOME/.local/bin; bin=$1; \
case $bin in \"~/\"*) bin=$HOME/${bin#??};; esac; \
[ -z \"$2\" ] || export SAAMBHA_PORT=\"$2\"; \
settings=$(\"$bin\" settings) && eval \"$settings\" && ca=$(cat \"$(dirname \"$CERT_FILE\")/ca.pem\") || exit 1; \
up() { timeout 10 \"$bin\" status >/dev/null 2>&1; }; \
if ! up; then \
why=$(mktemp) || exit 1; \
setsid \"$bin\" server </dev/null 2>&1 >/dev/null | tail -c 4000 >\"$why\" 2>/dev/null & \
end=$(($(date +%s) + 30)); \
until up; do \
if ! kill -0 $! 2>/dev/null; then up && break; cat \"$why\" >&2; rm \"$why\"; exit 1; fi; \
if [ $(date +%s) -ge $end ]; then \"$bin\" status >/dev/null; rm \"$why\"; exit 1; fi; \
sleep 0.1; \
done; \
rm \"$why\"; \
fi; \
echo; echo \"saambha-port $PORT\"; echo \"$ca\"";

/// How long the server may take to answer through a tunnel just opened.
const ANSWER: Duration = Duration::from_secs(10);
/// How long the server may be out of reach, longer than a restart takes, before the way to it is made afresh.
const GRACE: Duration = Duration::from_secs(10);
/// How long ssh gets to end by itself.
const ENDING: Duration = Duration::from_secs(2);
/// How long to wait for the last of what an ended ssh said: one it left behind, sharing its connection, can hold it open.
const LAST_WORDS: Duration = Duration::from_millis(200);

/// What [FIND] printed, after whatever the login shell did: the port and the CA certificate.
fn found(printed: &str) -> Option<(u16, &str)> {
    let (port, ca) = printed.rsplit_once("\nsaambha-port ")?.1.split_once('\n')?;
    Some((port.parse().ok()?, ca))
}

/// What an ssh says is wrong, logged as it comes, and the last of it kept.
struct Complaints {
    last: Arc<Mutex<String>>,
    heard: JoinHandle<()>,
}

impl Complaints {
    fn of(ssh: &mut Child) -> Complaints {
        let last = Arc::<Mutex<String>>::default();
        let mut lines = BufReader::new(ssh.stderr.take().expect("it's piped")).split(b'\n');
        let heard = tokio::spawn({
            let last = last.clone();
            async move {
                while let Ok(Some(line)) = lines.next_segment().await {
                    let line = String::from_utf8_lossy(&line).trim().to_string();
                    if line.is_empty() { continue }
                    log::warn!("ssh: {line}");
                    *last.lock().unwrap() = line;
                }
            }
        });
        Complaints { last, heard }
    }

    /// [wrong], with what the ssh, which has ended, said last.
    async fn explain(self, wrong: String) -> String {
        let _ = timeout(LAST_WORDS, self.heard).await;
        let last = self.last.lock().unwrap();
        if last.is_empty() { wrong } else { format!("{wrong}: {last}") }
    }
}

struct Way {
    program: String,
    ssh: Ssh,
    /// The tunnel's end here.
    port: u16,
}

impl Way {
    /// An ssh to there, that asks what it must on our terminal. It goes with us however we end.
    fn ssh(&self, options: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command.args(["-T", "-o", "ConnectTimeout=15", "-o", "ServerAliveInterval=15"]).args(options).arg(&self.ssh.dest)
            .stdin(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
        // SAFETY: prctl is a plain syscall, fine between fork and exec.
        unsafe {
            command.pre_exec(|| match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            });
        }
        command
    }

    fn cant_run(&self, why: std::io::Error) -> String {
        format!("Can't run {}: {why}", self.program)
    }

    /// The port and CA certificate of the server there, which is running from then on.
    async fn find(&self) -> Result<(u16, String), String> {
        let bin = shlex::try_quote(&self.ssh.bin).map_err(|e| e.to_string())?;
        let port = self.ssh.port.map(|port| port.to_string()).unwrap_or_default();
        let mut ssh = self.ssh(&[]).arg(format!("sh -c '{FIND}' sh {bin} {port}")).stdout(Stdio::piped()).spawn().map_err(|e| self.cant_run(e))?;
        let complaints = Complaints::of(&mut ssh);
        let output = ssh.wait_with_output().await.map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(complaints.explain(format!("Can't find or start Saambha on {} ({})", self.ssh.dest, output.status)).await);
        }
        let printed = String::from_utf8_lossy(&output.stdout);
        found(&printed).map(|(port, ca)| (port, ca.to_string())).ok_or_else(|| format!("{} on {} doesn't say its port", self.ssh.bin, self.ssh.dest))
    }

    /// A tunnel to the port [to] there, once it takes connections.
    async fn forward(&self, to: u16) -> Result<Child, String> {
        let forwarded = format!("127.0.0.1:{}:127.0.0.1:{to}", self.port);
        // Not over a connection the user's other sshs share: the tunnel would outlive this one there.
        let mut tunnel = self.ssh(&["-N", "-o", "ExitOnForwardFailure=yes", "-o", "ControlPath=none", "-L", &forwarded]).stdout(Stdio::null()).spawn()
            .map_err(|e| self.cant_run(e))?;
        let complaints = Complaints::of(&mut tunnel);
        loop {
            if let Some(ended) = tunnel.try_wait().map_err(|e| e.to_string())? {
                return Err(complaints.explain(format!("Can't open an SSH tunnel to {} ({ended})", self.ssh.dest)).await);
            }
            if TcpStream::connect(("127.0.0.1", self.port)).await.is_ok() {
                return Ok(tunnel);
            }
            sleep(Duration::from_millis(50)).await;
        }
    }
}

/// An open tunnel, and the way it was made.
pub struct Link {
    way: Way,
    tunnel: Child,
}

impl Link {
    /// The way to the Saambha [ssh] is to, with the ssh [program], and a client that goes through it.
    pub async fn open(program: &str, ssh: Ssh) -> Result<(Link, Client), String> {
        let free = TcpListener::bind(("127.0.0.1", 0)).await.and_then(|listener| listener.local_addr()).map_err(|e| format!("No port for the SSH tunnel: {e}"))?;
        let way = Way { program: program.into(), ssh, port: free.port() };
        let (port, ca) = way.find().await?;
        let client = Client::new(&format!("https://127.0.0.1:{}", way.port), ca.as_bytes())?;
        let tunnel = way.forward(port).await?;
        let answer = timeout(ANSWER, client.get::<Value>("status")).await.map_err(|_| "it doesn't answer".to_string()).and_then(|answer| answer.map_err(|e| e.to_string()));
        answer.map_err(|why| format!("Can't reach Saambha through the SSH tunnel to {}: {why}", way.ssh.dest))?;
        Ok((Link { way, tunnel }, client))
    }

    /// Opens the tunnel again each time it ends, or the server stays out of reach, as [connected] says, for as
    /// long as there's something to say it.
    async fn keep(&mut self, mut connected: watch::Receiver<bool>) {
        loop {
            tokio::select! {
                _ = self.tunnel.wait() => log::warn!("Lost the SSH tunnel"),
                lost = out_of_reach(&mut connected) => match lost {
                    Ok(()) => log::warn!("Can't reach the server through the SSH tunnel"),
                    Err(_) => return,
                },
            }
            end(&mut self.tunnel).await;
            let mut wait = SOONEST;
            self.tunnel = loop {
                sleep(wait).await;
                match self.reopen().await {
                    Ok(tunnel) => break tunnel,
                    Err(why) => log::warn!("{why}"),
                }
                wait = (2 * wait).min(LATEST);
            };
            log::info!("Opened the SSH tunnel again");
        }
    }

    async fn reopen(&self) -> Result<Child, String> {
        let (port, _) = self.way.find().await?;
        self.way.forward(port).await
    }
}

async fn out_of_reach(connected: &mut watch::Receiver<bool>) -> Result<(), RecvError> {
    loop {
        connected.wait_for(|connected| !connected).await?;
        match timeout(GRACE, connected.wait_for(|connected| *connected)).await {
            Ok(back) => back?,
            Err(_) => return Ok(()),
        };
    }
}

async fn end(ssh: &mut Child) {
    if let Some(pid) = ssh.id() {
        // SAFETY: a plain syscall, on a child not waited for yet, so its pid is still its own.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        if timeout(ENDING, ssh.wait()).await.is_err() {
            let _ = ssh.kill().await;
        }
    }
}

/// A tunnel kept up till it's closed or dropped.
pub struct Tunnel {
    close: oneshot::Sender<()>,
    kept: JoinHandle<()>,
}

impl Tunnel {
    pub fn keep(mut link: Link, connected: watch::Receiver<bool>, runtime: &Handle) -> Tunnel {
        let (close, closed) = oneshot::channel();
        let kept = runtime.spawn(async move {
            tokio::select! {
                () = link.keep(connected) => {}
                _ = closed => {}
            }
            end(&mut link.tunnel).await;
        });
        Tunnel { close, kept }
    }

    pub async fn close(self) {
        let _ = self.close.send(());
        let _ = self.kept.await;
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use super::super::{Address, Connection, Server};
    use super::super::remote::tests::{Host, ca, pem};
    use super::*;
    use crate::server::api::tests::soon;
    use crate::services::fakes::world;
    use crate::settings::Settings;

    /// Another machine: an ssh that runs what it's given here, and a saambha there whose server is up while the file
    /// "up" is.
    struct There {
        dir: tempfile::TempDir,
    }

    /// Forwards the port as `ssh -L <address>:<port>:<address>:<port>` does, noting its pid in "tunnels".
    const SSH: &str = r#"#!/bin/bash
echo "$*" >> "$DIR/asked"
[ ! -e "$DIR/refuses" ] || { echo "Permission denied" >&2; exit 255; }
while :; do case $1 in
    -N) tunnel=1; shift;;
    -T) shift;;
    -o) shift 2;;
    -L) IFS=: read -r _ from _ to <<< "$2"; shift 2;;
    *) break;;
esac; done
if [ -n "$tunnel" ]; then echo $$ >> "$DIR/tunnels"; exec python3 -I "$DIR/forward.py" "$from" "$to"; fi
shift
echo "Welcome!"
exec sh -c "$*"
"#;

    const FORWARD: &str = r#"
import socket, sys, threading
here = socket.create_server(("127.0.0.1", int(sys.argv[1])))
def pump(a, b):
    try:
        while data := a.recv(65536): b.sendall(data)
    except OSError: pass
    for end in (a, b):
        try: end.shutdown(socket.SHUT_RDWR)
        except OSError: pass
while True:
    near, _ = here.accept()
    try: far = socket.create_connection(("127.0.0.1", int(sys.argv[2])))
    except OSError: near.close(); continue
    for pair in ((near, far), (far, near)): threading.Thread(target=pump, args=pair, daemon=True).start()
"#;

    const SAAMBHA: &str = r#"#!/bin/sh
echo "$* ${SAAMBHA_PORT:-}" >> "$DIR/ran"
case $1 in
    settings) echo "PORT='${SAAMBHA_PORT:-$PORT}'"; echo "CERT_FILE='$CA_DIR/cert.pem'";;
    status) [ -e "$DIR/up" ] || { echo "Saambha isn't running" >&2; exit 1; };;
    server) [ ! -e "$DIR/broken" ] || { echo "No room" >&2; exit 1; }; touch "$DIR/up"; echo $$ > "$DIR/server"; exec sleep 60;;
esac
"#;

    impl There {
        fn new(port: u16) -> There {
            let there = There { dir: tempfile::tempdir().unwrap() };
            let dir = there.dir.path().to_str().unwrap();
            let own = format!("DIR='{dir}' PORT={port} CA_DIR='{}'", pem("").display());
            for (name, script) in [("ssh", SSH), ("it's saambha", SAAMBHA), ("forward.py", FORWARD)] {
                // Its own values go after the interpreter's line.
                let script = script.replacen("\n", &if name == "forward.py" { "\n".into() } else { format!("\n{own}\n") }, 1);
                std::fs::write(there.path(name), script).unwrap();
                std::fs::set_permissions(there.path(name), std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            there
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        fn has(&self, name: &str) {
            std::fs::write(self.path(name), "").unwrap();
        }

        fn lines(&self, name: &str) -> Vec<String> {
            std::fs::read_to_string(self.path(name)).unwrap_or_default().lines().map(|line| line.trim().to_string()).collect()
        }

        fn ssh(&self, port: Option<u16>) -> Ssh {
            Ssh { dest: "me@box".into(), port, bin: self.path("it's saambha").to_str().unwrap().into() }
        }

        fn way(&self, port: Option<u16>) -> Way {
            Way { program: self.path("ssh").to_str().unwrap().into(), ssh: self.ssh(port), port: 0 }
        }

        async fn open(&self) -> Result<Connection, String> {
            let ssh = self.path("ssh").to_str().unwrap().to_string();
            let settings = Settings::new(self.dir.path(), self.dir.path(), |name| (name == "SAAMBHA_SSH_BIN").then(|| ssh.clone())).unwrap();
            Server::reach(Address::Ssh(self.ssh(None)), Handle::current(), Arc::new(settings)).await
        }
    }

    impl Drop for There {
        fn drop(&mut self) {
            for server in self.lines("server") {
                // SAFETY: a plain syscall, on the server the fake started.
                unsafe { libc::kill(server.parse().unwrap(), libc::SIGKILL) };
            }
        }
    }

    fn running(pid: &str) -> bool {
        Path::new("/proc").join(pid).exists()
    }

    #[test]
    fn what_the_login_shell_prints_is_no_part_of_whats_found() {
        assert_eq!(found("Hi\nsaambha-port 1\n\nsaambha-port 8765\nA\nB\n"), Some((8765, "A\nB\n")));
        assert_eq!(found("Hi\nsaambha-port \nA"), None);
        assert_eq!(found("Hi"), None);
    }

    #[test]
    fn the_script_goes_through_any_login_shell() {
        assert!(!FIND.contains(['\'', '\\', '\n']));
    }

    // SRV-8
    #[tokio::test]
    async fn a_running_server_is_found_and_one_thats_not_is_started_on_the_port_asked_for() {
        let there = There::new(8765);
        there.has("up");
        assert_eq!(there.way(None).find().await, Ok((8765, String::from_utf8(ca()).unwrap())));
        assert_eq!(there.lines("ran"), ["settings", "status"]);

        std::fs::remove_file(there.path("up")).unwrap();
        assert_eq!(there.way(Some(9000)).find().await.unwrap().0, 9000);
        assert!(there.lines("ran").contains(&"server 9000".into()));
        assert!(running(&there.lines("server")[0]), "it goes on once ssh is done");
    }

    // SRV-8
    #[tokio::test]
    async fn what_cant_be_reached_or_started_is_an_error() {
        let there = There::new(8765);
        there.has("broken");
        let why = there.open().await.err().unwrap();
        assert!(why.contains("Can't find or start Saambha on me@box") && why.ends_with("No room"), "{why}");

        there.has("up"); // but nothing serves there
        assert!(there.open().await.err().unwrap().contains("Can't reach Saambha through the SSH tunnel"));
        let tunnel = there.lines("tunnels").pop().unwrap();
        soon(|| !running(&tunnel)).await;

        there.has("refuses");
        assert!(there.open().await.err().unwrap().ends_with("Permission denied"));
        assert!(there.way(None).forward(8765).await.err().unwrap().contains("Can't open an SSH tunnel to me@box"));
        let none = Way { program: "/no/ssh".into(), ..there.way(None) };
        assert!(none.find().await.unwrap_err().contains("Can't run /no/ssh"));
    }

    // SRV-8, SRV-9
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tunnel_lost_is_opened_again_and_ends_when_its_closed() {
        let w = world();
        let host = Host::new(&w, 0);
        let there = There::new(host.port);
        there.has("up");
        let connection = there.open().await.unwrap();
        let mut activity = connection.server.subscribe();
        assert!(activity.borrow().model_cold.is_none(), "it's reached once its events come");
        assert!(there.lines("asked").iter().all(|asked| asked.contains("me@box")));

        // SAFETY: a plain syscall, on the tunnel the fake started.
        unsafe { libc::kill(there.lines("tunnels")[0].parse().unwrap(), libc::SIGKILL) };
        std::fs::remove_file(there.path("up")).unwrap();
        let _ = timeout(ANSWER, activity.wait_for(|activity| activity.model_cold.is_some())).await.unwrap().unwrap();
        let _ = timeout(ANSWER, activity.wait_for(|activity| activity.model_cold.is_none())).await.unwrap().unwrap();
        let tunnels = there.lines("tunnels");
        assert_eq!(tunnels.len(), 2);
        assert_eq!(there.lines("server").len(), 1, "the server, down too, was started again");

        connection.close().await;
        assert!(!running(&tunnels[1]));
    }

    // SRV-11
    #[tokio::test(flavor = "multi_thread")]
    async fn a_connection_dropped_leaves_no_tunnel() {
        let w = world();
        let host = Host::new(&w, 0);
        let there = There::new(host.port);
        there.has("up");

        drop(there.open().await.unwrap());

        let tunnel = there.lines("tunnels").pop().unwrap();
        soon(|| !running(&tunnel)).await;
    }

    // SRV-9
    #[tokio::test(start_paused = true)]
    async fn a_server_restarting_is_waited_for_and_one_thats_gone_isnt() {
        let connected = Arc::new(watch::Sender::new(true));
        let waiting = tokio::spawn({ let mut connected = connected.subscribe(); async move { out_of_reach(&mut connected).await } });
        for back in [false, true, false] {
            connected.send_replace(back);
            sleep(GRACE / 2).await;
        }
        assert!(!waiting.is_finished());

        sleep(GRACE).await;
        assert!(waiting.is_finished());
        assert!(waiting.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn a_tunnel_nothing_uses_any_more_ends() {
        for connected in [true, false] {
            let there = There::new(8765);
            let tunnel = Command::new("sleep").arg("60").kill_on_drop(true).spawn().unwrap();
            let pid = tunnel.id().unwrap().to_string();
            let sender = watch::Sender::new(connected);
            let kept = Tunnel::keep(Link { way: there.way(None), tunnel }, sender.subscribe(), &Handle::current()).kept;

            drop(sender);

            timeout(GRACE / 2, kept).await.expect("it ends at once").unwrap();
            assert!(!running(&pid));
        }
    }
}
