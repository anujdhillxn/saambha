//! Isolated virtual displays (Xvfb + private AT-SPI bus + persistent desktop.py worker) pooled per test binary.
//!
//! One dedicated thread spawns every helper process with PR_SET_PDEATHSIG(SIGTERM), so helpers survive across
//! `#[tokio::test]` runtimes and are reaped by the kernel as soon as the test binary exits.

#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::io::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};

const PR_SET_PDEATHSIG: i32 = 1;
const SIGTERM: usize = 15;
const F_SETFD: i32 = 2;
const A11Y_CONFIG: &str = "/usr/share/defaults/at-spi2/accessibility.conf";
const REGISTRYD: &str = "/usr/libexec/at-spi2-registryd";

unsafe extern "C" {
    fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
    fn fcntl(fd: i32, cmd: i32, arg: i32) -> i32;
}

fn support(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("support").join(name)
}

fn set_pdeathsig(cmd: &mut Command) {
    // SAFETY: prctl(PR_SET_PDEATHSIG, SIGTERM) is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            prctl(PR_SET_PDEATHSIG, SIGTERM, 0, 0, 0);
            Ok(())
        });
    }
}

fn set_pdeathsig_and_keep_fd(cmd: &mut Command, fd: i32) {
    // SAFETY: prctl and fcntl(F_SETFD, 0) are async-signal-safe.
    unsafe {
        cmd.pre_exec(move || {
            prctl(PR_SET_PDEATHSIG, SIGTERM, 0, 0, 0);
            fcntl(fd, F_SETFD, 0);
            Ok(())
        });
    }
}

/// Persistent `support/desktop.py --serve` process for one display.
struct Worker {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Worker {
    fn call(&mut self, pid: u32, args: &[&str]) -> Output {
        let req = serde_json::json!({ "pid": pid, "args": args });
        writeln!(self.stdin, "{req}").expect("write to desktop.py worker");
        self.stdin.flush().expect("flush desktop.py worker");
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).expect("read from desktop.py worker");
        assert!(n > 0, "desktop.py worker exited unexpectedly");
        let reply: serde_json::Value = serde_json::from_str(&line).expect("desktop.py worker JSON");
        let code = reply["code"].as_i64().unwrap_or(1) as i32;
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: reply["stdout"].as_str().unwrap_or_default().as_bytes().to_vec(),
            stderr: reply["stderr"].as_str().unwrap_or_default().as_bytes().to_vec(),
        }
    }
}

/// One isolated Xvfb display + private AT-SPI bus + persistent desktop.py worker.
pub struct Slot {
    id: usize,
    pub display: String,
    pub at_spi: String,
    worker: Mutex<Worker>,
    wm_log: Mutex<Option<PathBuf>>,
}

impl Slot {
    pub fn apply_env(&self, cmd: &mut Command) {
        cmd.env("DISPLAY", &self.display)
            .env("AT_SPI_BUS_ADDRESS", &self.at_spi)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DBUS_SESSION_BUS_ADDRESS");
    }

    pub fn desktop(&self, pid: u32, args: &[&str]) -> Output {
        self.worker.lock().unwrap().call(pid, args)
    }

    /// Ensures `support/wm.py` manages this slot's display and returns its log path.
    pub fn ensure_wm(&self) -> PathBuf {
        let mut guard = self.wm_log.lock().unwrap();
        if let Some(log) = guard.as_ref() {
            return log.clone();
        }
        let log = pool().start_wm(self.id, &self.display);
        *guard = Some(log.clone());
        log
    }
}

enum Msg {
    CreateSlot(usize, mpsc::Sender<Arc<Slot>>),
    StartWm(usize, String, mpsc::Sender<PathBuf>),
}

struct Pool {
    tx: mpsc::Sender<Msg>,
    state: Mutex<PoolState>,
    available: Condvar,
    limit: usize,
}

struct PoolState {
    idle: Vec<Arc<Slot>>,
    created: usize,
}

fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| {
        let limit = std::env::var("SAAMBHA_TEST_DISPLAYS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| {
                std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 6)
            });
        let (tx, rx) = mpsc::channel::<Msg>();
        std::thread::Builder::new()
            .name("display-pool".into())
            .spawn(move || spawner_loop(rx))
            .expect("spawn display-pool thread");
        Pool {
            tx,
            state: Mutex::new(PoolState { idle: Vec::new(), created: 0 }),
            available: Condvar::new(),
            limit,
        }
    })
}

impl Pool {
    fn acquire(&self) -> DisplayLease {
        let create_id = {
            let mut state = self.state.lock().unwrap();
            loop {
                if let Some(slot) = state.idle.pop() {
                    return DisplayLease { slot: Some(slot) };
                }
                if state.created < self.limit {
                    let id = state.created;
                    state.created += 1;
                    break id;
                }
                state = self.available.wait(state).unwrap();
            }
        };
        let (tx, rx) = mpsc::channel();
        self.tx.send(Msg::CreateSlot(create_id, tx)).unwrap();
        let slot = rx.recv().unwrap();
        DisplayLease { slot: Some(slot) }
    }

    fn release(&self, slot: Arc<Slot>) {
        let mut state = self.state.lock().unwrap();
        state.idle.push(slot);
        self.available.notify_one();
    }

    fn start_wm(&self, slot_id: usize, display: &str) -> PathBuf {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Msg::StartWm(slot_id, display.to_string(), tx)).unwrap();
        rx.recv().unwrap()
    }
}

pub struct DisplayLease {
    slot: Option<Arc<Slot>>,
}

impl DisplayLease {
    pub fn slot(&self) -> &Arc<Slot> {
        self.slot.as_ref().unwrap()
    }
}

impl Drop for DisplayLease {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            pool().release(slot);
        }
    }
}

pub fn acquire() -> DisplayLease {
    pool().acquire()
}

fn pid_map() -> &'static Mutex<HashMap<u32, Arc<Slot>>> {
    static MAP: OnceLock<Mutex<HashMap<u32, Arc<Slot>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn register_pid(pid: u32, slot: Arc<Slot>) {
    pid_map().lock().unwrap().insert(pid, slot);
}

pub fn unregister_pid(pid: u32) {
    pid_map().lock().unwrap().remove(&pid);
}

pub fn slot_for_pid(pid: u32) -> Option<Arc<Slot>> {
    pid_map().lock().unwrap().get(&pid).cloned()
}

/// Runs on the dedicated pool thread so every child's PR_SET_PDEATHSIG tracks the process lifetime.
fn spawner_loop(rx: mpsc::Receiver<Msg>) {
    let mut children: Vec<Child> = Vec::new();
    let mut wm_logs: Vec<PathBuf> = Vec::new();
    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::CreateSlot(id, reply) => {
                let (slot, mut spawned) = create_slot(id);
                children.append(&mut spawned);
                let _ = reply.send(Arc::new(slot));
            }
            Msg::StartWm(slot_id, display, reply) => {
                let (log, child) = spawn_wm(slot_id, &display);
                children.push(child);
                wm_logs.push(log.clone());
                let _ = reply.send(log);
            }
        }
    }
}

fn read_line_from_pipe(mut reader: std::io::PipeReader) -> String {
    let mut buf = [0u8; 512];
    let mut out = Vec::new();
    loop {
        let n = reader.read(&mut buf).expect("read startup pipe");
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.contains(&b'\n') {
            break;
        }
    }
    String::from_utf8(out).expect("utf-8 from pipe").trim().to_string()
}

fn create_slot(id: usize) -> (Slot, Vec<Child>) {
    let screen = if env!("CARGO_CRATE_NAME") == "cost" { "1920x1080x24" } else { "1280x1024x24" };
    // 1. Xvfb with -displayfd for an atomic free display number.
    let (disp_r, disp_w) = std::io::pipe().expect("pipe for Xvfb");
    let fd = disp_w.as_raw_fd();
    let mut xvfb_cmd = Command::new("Xvfb");
    // NVIDIA EGL can crash Xvfb in a sandbox without GPU access.
    let mesa = Path::new("/usr/share/glvnd/egl_vendor.d/50_mesa.json");
    if mesa.is_file() {
        xvfb_cmd.env("__EGL_VENDOR_LIBRARY_FILENAMES", mesa);
    }
    xvfb_cmd
        .args(["-displayfd", &fd.to_string(), "-screen", "0", screen, "-nolisten", "tcp"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    set_pdeathsig_and_keep_fd(&mut xvfb_cmd, fd);
    let xvfb = xvfb_cmd.spawn().expect("spawn Xvfb");
    drop(disp_w);
    let display = format!(":{}", read_line_from_pipe(disp_r));

    // 2. Private AT-SPI dbus-daemon (no session portal).
    let (bus_r, bus_w) = std::io::pipe().expect("pipe for dbus-daemon");
    let bus_fd = bus_w.as_raw_fd();
    let mut dbus_cmd = Command::new("dbus-daemon");
    dbus_cmd
        .args([
            &format!("--config-file={A11Y_CONFIG}"),
            &format!("--print-address={bus_fd}"),
            "--nofork",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    set_pdeathsig_and_keep_fd(&mut dbus_cmd, bus_fd);
    let dbus = dbus_cmd.spawn().expect("spawn AT-SPI dbus-daemon");
    drop(bus_w);
    let at_spi = read_line_from_pipe(bus_r);

    // 3. at-spi2-registryd on that display and AT-SPI bus.
    let mut reg_cmd = Command::new(REGISTRYD);
    reg_cmd
        .arg("--use-gnome-session=no")
        .env("DISPLAY", &display)
        .env("AT_SPI_BUS_ADDRESS", &at_spi)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    set_pdeathsig(&mut reg_cmd);
    let registryd = reg_cmd.spawn().expect("spawn at-spi2-registryd");

    // 4. Persistent desktop.py --serve worker (also waits for AT-SPI registry to answer).
    let mut worker_cmd = Command::new("python3");
    worker_cmd
        .arg(support("desktop.py"))
        .arg("--serve")
        .env("DISPLAY", &display)
        .env("AT_SPI_BUS_ADDRESS", &at_spi)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    set_pdeathsig(&mut worker_cmd);
    let mut worker_child = worker_cmd.spawn().expect("spawn desktop.py --serve");
    let stdin = worker_child.stdin.take().unwrap();
    let mut stdout = BufReader::new(worker_child.stdout.take().unwrap());
    let mut ready = String::new();
    stdout.read_line(&mut ready).expect("read ready from desktop.py");
    assert_eq!(ready.trim(), "ready", "desktop.py --serve failed to start");

    let slot = Slot {
        id,
        display,
        at_spi,
        worker: Mutex::new(Worker { stdin, stdout }),
        wm_log: Mutex::new(None),
    };
    (slot, vec![xvfb, dbus, registryd, worker_child])
}

fn spawn_wm(slot_id: usize, display: &str) -> (PathBuf, Child) {
    let log = std::env::temp_dir().join(format!("saambha-wm-{}-{slot_id}.jsonl", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let mut wm_cmd = Command::new("python3");
    wm_cmd
        .arg(support("wm.py"))
        .arg(&log)
        .env("DISPLAY", display)
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    set_pdeathsig(&mut wm_cmd);
    let mut wm = wm_cmd.spawn().expect("spawn support/wm.py");
    let mut line = String::new();
    BufReader::new(wm.stdout.take().unwrap()).read_line(&mut line).expect("read ready from wm.py");
    assert_eq!(line.trim(), "ready", "support/wm.py failed to start on {display}");
    (log, wm)
}
