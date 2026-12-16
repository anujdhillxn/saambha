//! Device pairing: an app calls POST /pair, which asks on the desktop whether to allow it. Approved
//! devices get a long-lived token they send as `Authorization: Bearer <token>`. Requests from this
//! machine are always allowed.
//!
//! Approved devices live in devices.json; delete an entry to revoke it.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::IpAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Mutex;

use gtk::glib;
use serde::{Deserialize, Serialize};

use crate::BoxFuture;

/// This machine: 127.0.0.1 or ::1 (the rest of 127.0.0.0/8 stands in for other devices in the tests).
pub fn is_local(ip: IpAddr) -> bool {
    ip.to_canonical() == IpAddr::from([127, 0, 0, 1]) || ip.is_loopback() && ip.is_ipv6()
}

/// The token in an `Authorization: Bearer <token>` header.
pub fn bearer_token(authorization: Option<&str>) -> Option<&str> {
    let auth = authorization?;
    auth.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("bearer ")).map(|_| auth[7..].trim())
}

fn hash(token: &str) -> String {
    glib::compute_checksum_for_string(glib::ChecksumType::Sha256, token).expect("a SHA-256").into()
}

/// A random token, URL-safe: 32 bytes in unpadded base64url.
fn new_token() -> String {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).expect("random bytes");
    glib::base64_encode(&bytes).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    pub ip: String,
    pub approved_at: String,
}

/// Approved devices, keyed by a hash of their token (the token itself isn't stored).
pub struct DeviceRegistry {
    path: PathBuf,
    /// Held across each read and each read-modify-write of the file, so approvals don't overwrite
    /// each other.
    lock: Mutex<()>,
}

impl DeviceRegistry {
    pub fn new(path: PathBuf) -> DeviceRegistry {
        DeviceRegistry { path, lock: Mutex::default() }
    }

    /// Approves a device: its new token. A devices file that can't be read is left as it is.
    pub fn add(&self, name: &str, ip: &str) -> std::io::Result<String> {
        let _lock = self.lock.lock().unwrap();
        let token = new_token();
        let mut devices = self.load()?;
        let approved_at = glib::DateTime::now_local().and_then(|t| t.format("%Y-%m-%d %H:%M:%S")).map(String::from).unwrap_or_default();
        devices.insert(hash(&token), Device { name: name.into(), ip: ip.into(), approved_at });
        self.save(&devices)?;
        Ok(token)
    }

    pub fn is_valid(&self, token: Option<&str>) -> bool {
        let Some(token) = token.filter(|token| !token.is_empty()) else { return false };
        let _lock = self.lock.lock().unwrap();
        self.load().is_ok_and(|devices| devices.contains_key(&hash(token)))
    }

    /// The approved devices: none if there's no file.
    fn load(&self) -> std::io::Result<BTreeMap<String, Device>> {
        let text = match std::fs::read_to_string(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            text => text,
        };
        text.and_then(|text| serde_json::from_str(&text).map_err(std::io::Error::other)).inspect_err(|e| {
            log::error!("Can't read the devices file {}: {e}", self.path.display());
        })
    }

    /// Writes a whole new file and renames it over the old one, so a reader sees one or the other,
    /// and only its owner can read it from the start.
    fn save(&self, devices: &BTreeMap<String, Device>) -> std::io::Result<()> {
        let mut temp = self.path.clone().into_os_string();
        temp.push(".tmp");
        let temp = PathBuf::from(temp);
        match std::fs::remove_file(&temp) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
        file.write_all(serde_json::to_string_pretty(devices).expect("devices as JSON").as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, &self.path)
    }
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    /// Another device is being asked about.
    Busy,
    Denied,
    /// The approved device couldn't be saved.
    Unsaved,
}

/// Puts the question to the user: whether the device at that IP, by that name, was allowed.
pub type Ask = Box<dyn Fn(String, String) -> BoxFuture<'static, bool> + Send + Sync>;

/// Asks on the desktop (one device at a time) and registers the devices that are allowed. A denied IP
/// isn't asked again for [deny_cooldown] seconds, so a device can't keep asking.
pub struct Pairing {
    registry: std::sync::Arc<DeviceRegistry>,
    ask: Ask,
    deny_cooldown: f64,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
    asking: Mutex<bool>,
    denied_until: Mutex<HashMap<String, f64>>,
}

impl Pairing {
    pub fn new(registry: std::sync::Arc<DeviceRegistry>, ask: Ask, deny_cooldown: f64,
               clock: impl Fn() -> f64 + Send + Sync + 'static) -> Pairing {
        Pairing { registry, ask, deny_cooldown, clock: Box::new(clock), asking: Mutex::new(false), denied_until: Mutex::default() }
    }

    /// A new token for the device, once it's allowed.
    pub async fn request(&self, ip: &str, device_name: &str) -> Result<String, Refused> {
        let name: String = device_name.chars().take(100).collect();
        let name = if name.is_empty() { "unknown".to_string() } else { name };
        if self.denied_until.lock().unwrap().get(ip).is_some_and(|until| *until > (self.clock)()) {
            return Err(Refused::Denied);
        }
        let allowed = {
            let _asking = Asking::start(&self.asking)?;
            (self.ask)(ip.to_string(), name.clone()).await
        };

        log::info!("AUTH: {} {ip} ({})", if allowed { "approved" } else { "denied" }, name.chars().take(60).collect::<String>());
        if !allowed {
            self.denied_until.lock().unwrap().insert(ip.to_string(), (self.clock)() + self.deny_cooldown);
            return Err(Refused::Denied);
        }
        self.registry.add(&name, ip).map_err(|e| {
            log::error!("Can't save the approved device: {e}");
            Refused::Unsaved
        })
    }
}

/// The one device being asked about, released however the asking ends, even when the device goes
/// away mid-question (which doesn't count as denied).
struct Asking<'a>(&'a Mutex<bool>);

impl<'a> Asking<'a> {
    fn start(asking: &'a Mutex<bool>) -> Result<Asking<'a>, Refused> {
        let mut busy = asking.lock().unwrap();
        if *busy {
            return Err(Refused::Busy);
        }
        *busy = true;
        Ok(Asking(asking))
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = false;
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn registry(dir: &tempfile::TempDir) -> Arc<DeviceRegistry> {
        Arc::new(DeviceRegistry::new(dir.path().join("devices.json")))
    }

    /// The devices the desktop was asked about: (IP, name).
    type Asked = Arc<Mutex<Vec<(String, String)>>>;

    /// Pairing that answers every question with [allow], and the questions it was asked.
    fn pairing(registry: Arc<DeviceRegistry>, allow: bool, now: Arc<AtomicU64>) -> (Pairing, Asked) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let questions = asked.clone();
        let ask: Ask = Box::new(move |ip, name| {
            questions.lock().unwrap().push((ip, name));
            Box::pin(async move { allow })
        });
        (Pairing::new(registry, ask, 300.0, move || now.load(Ordering::SeqCst) as f64), asked)
    }

    #[test]
    fn this_machine_is_local() {
        for ip in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert!(is_local(ip.parse().unwrap()), "{ip}");
        }
        assert!(!is_local("192.168.0.12".parse().unwrap()) && !is_local("127.0.0.2".parse().unwrap()));
    }

    #[test]
    fn the_bearer_token_is_read_from_the_header() {
        assert_eq!(bearer_token(Some("Bearer abc ")), Some("abc"));
        assert_eq!(bearer_token(Some("bearer abc")), Some("abc"));
        assert_eq!(bearer_token(Some("Basic abc")), None);
        assert_eq!(bearer_token(None), None);
    }

    #[test]
    fn an_approved_device_is_known_by_its_token_which_isnt_stored() {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(&dir);

        let token = registry.add("Phone", "192.168.0.12").unwrap();

        assert!(registry.is_valid(Some(&token)));
        assert!(!registry.is_valid(Some("guessed")) && !registry.is_valid(None) && !registry.is_valid(Some("")));
        let saved = std::fs::read_to_string(dir.path().join("devices.json")).unwrap();
        assert!(!saved.contains(&token) && saved.contains("Phone"));
        let mode = std::fs::metadata(dir.path().join("devices.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn approvals_close_together_all_stay_and_a_corrupt_file_is_never_replaced() {
        const CHECKS: usize = 500;
        const PAIRING_THREADS: usize = 16;
        const PAIRINGS_PER_THREAD: usize = 10;
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(&dir);
        let early = registry.add("Watch", "192.168.0.11").unwrap();

        let tokens: Vec<String> = std::thread::scope(|s| {
            let checker = s.spawn(|| (0..CHECKS).all(|_| registry.is_valid(Some(&early))));
            let adders: Vec<_> = (0..PAIRING_THREADS).map(|i| {
                let registry = &registry;
                s.spawn(move || (0..PAIRINGS_PER_THREAD).map(|_| registry.add("Phone", &format!("192.168.0.{i}")).unwrap()).collect::<Vec<_>>())
            }).collect();
            assert!(checker.join().unwrap(), "the early token read invalid");
            adders.into_iter().flat_map(|a| a.join().unwrap()).collect()
        });

        assert_eq!(tokens.len(), PAIRING_THREADS * PAIRINGS_PER_THREAD);
        assert!(tokens.iter().chain([&early]).all(|t| registry.is_valid(Some(t))));
        let path = dir.path().join("devices.json");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::write(&path, "{ not devices").unwrap();
        assert!(!registry.is_valid(Some(&early)));
        assert!(registry.add("Tablet", "192.168.0.13").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not devices");
    }

    #[test]
    fn tokens_are_url_safe_and_different_each_time() {
        let (a, b) = (new_token(), new_token());

        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'), "{a}");
    }

    #[tokio::test]
    async fn an_allowed_device_gets_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let (pairing, asked) = pairing(registry(&dir), true, Arc::new(AtomicU64::new(0)));

        let token = pairing.request("192.168.0.12", "Pixel Watch").await.unwrap();

        assert!(registry(&dir).is_valid(Some(&token)));
        assert_eq!(*asked.lock().unwrap(), [("192.168.0.12".to_string(), "Pixel Watch".to_string())]);
    }

    #[tokio::test]
    async fn a_denied_device_isnt_asked_about_again_for_a_while() {
        let dir = tempfile::tempdir().unwrap();
        let now = Arc::new(AtomicU64::new(1000));
        let (pairing, asked) = pairing(registry(&dir), false, now.clone());

        assert_eq!(pairing.request("192.168.0.12", "Phone").await, Err(Refused::Denied));
        assert_eq!(pairing.request("192.168.0.12", "Phone").await, Err(Refused::Denied));
        now.store(1301, Ordering::SeqCst);
        assert_eq!(pairing.request("192.168.0.12", "Phone").await, Err(Refused::Denied));

        assert_eq!(asked.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn one_device_is_asked_about_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let (answer, answered) = tokio::sync::oneshot::channel::<bool>();
        let answered = Arc::new(Mutex::new(Some(answered)));
        let ask: Ask = Box::new(move |_, _| {
            let answered = answered.lock().unwrap().take().unwrap();
            Box::pin(async move { answered.await.unwrap() })
        });
        let pairing = Arc::new(Pairing::new(registry(&dir), ask, 300.0, || 0.0));
        let first = tokio::spawn({
            let pairing = pairing.clone();
            async move { pairing.request("192.168.0.12", "Phone").await }
        });
        tokio::task::yield_now().await;

        assert_eq!(pairing.request("192.168.0.11", "Watch").await, Err(Refused::Busy));
        answer.send(true).unwrap();
        assert!(first.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn a_device_that_goes_away_while_asked_about_isnt_denied_nor_blocks_others() {
        let dir = tempfile::tempdir().unwrap();
        let asked: Asked = Arc::default();
        let questions = asked.clone();
        let ask: Ask = Box::new(move |ip, name| {
            let first = questions.lock().unwrap().is_empty();
            questions.lock().unwrap().push((ip, name));
            Box::pin(async move { if first { std::future::pending().await } else { true } })
        });
        let pairing = Pairing::new(registry(&dir), ask, 300.0, || 0.0);

        let gone = tokio::time::timeout(std::time::Duration::from_millis(10), pairing.request("192.168.0.12", "Phone")).await;

        assert!(gone.is_err());
        assert!(pairing.request("192.168.0.12", "Phone").await.is_ok());
        assert_eq!(asked.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_long_name_is_cut_short_and_no_name_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let (pairing, asked) = pairing(registry(&dir), true, Arc::new(AtomicU64::new(0)));

        pairing.request("1.2.3.4", &"x".repeat(150)).await.unwrap();
        pairing.request("1.2.3.5", "").await.unwrap();

        let names: Vec<usize> = asked.lock().unwrap().iter().map(|(_, n)| n.len()).collect();
        assert_eq!(names, [100, 7]);
    }
}
