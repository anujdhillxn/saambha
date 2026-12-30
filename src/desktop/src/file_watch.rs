//! Tells of changes to a file, by inotify: written, replaced by another renamed onto it, removed or made again.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::unix::AsyncFd;

/// How long changes are gathered to be told of as one, so a file written anew isn't read while it's empty.
const SETTLE: Duration = Duration::from_millis(20);
const CHANGES: u32 = libc::IN_MODIFY | libc::IN_CLOSE_WRITE | libc::IN_ATTRIB | libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;
const HEADER: usize = size_of::<libc::inotify_event>();

pub struct FileWatch {
    path: PathBuf,
    inotify: AsyncFd<OwnedFd>,
    /// By watch, the names in it that matter: a folder's, none for the file itself.
    watched: HashMap<i32, HashSet<OsString>>,
}

impl FileWatch {
    /// Watches the file at [path], there or not, from now on. It's to be made on a tokio runtime.
    pub fn new(path: &Path) -> io::Result<FileWatch> {
        // SAFETY: a plain syscall, whose descriptor is ours alone.
        let inotify = unsafe {
            match libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) {
                -1 => return Err(io::Error::last_os_error()),
                fd => OwnedFd::from_raw_fd(fd),
            }
        };
        let mut watch = FileWatch { path: std::path::absolute(path)?, inotify: AsyncFd::new(inotify)?, watched: HashMap::new() };
        watch.sync()?;
        Ok(watch)
    }

    /// Waits for the file to change after it was made, or last told of a change.
    pub async fn changed(&mut self) -> io::Result<()> {
        loop {
            self.inotify.readable().await?.clear_ready();
            if self.take_changes()? {
                break;
            }
        }
        tokio::time::sleep(SETTLE).await;
        self.take_changes()?;
        self.sync()
    }

    /// Watches what's now at the path and what it links to, and their folders: for one that's gone, the nearest there is.
    fn sync(&mut self) -> io::Result<()> {
        loop {
            let mut now: HashMap<i32, HashSet<OsString>> = HashMap::new();
            if let Some(file) = self.add(&self.path)? {
                now.entry(file).or_default();
            }
            for file in [Some(self.path.clone()), target(&self.path).ok()].into_iter().flatten() {
                for (child, folder) in file.ancestors().zip(file.ancestors().skip(1)) {
                    if let Some(watch) = self.add(folder)? {
                        now.entry(watch).or_default().extend(child.file_name().map(OsString::from));
                        break;
                    }
                }
            }
            for gone in self.watched.keys().filter(|watch| !now.contains_key(watch)) {
                // SAFETY: a plain syscall; the watch may have gone with its file, which is fine.
                unsafe { libc::inotify_rm_watch(self.inotify.as_raw_fd(), *gone) };
            }
            // Again if it's changed, as one can be made between looking for it and watching its folder.
            if now == self.watched {
                return Ok(());
            }
            self.watched = now;
        }
    }

    /// The watch on [path], the same one each time for the same file: none if it isn't there.
    fn add(&self, path: &Path) -> io::Result<Option<i32>> {
        let name = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: a plain syscall, given a string that outlives it.
        match unsafe { libc::inotify_add_watch(self.inotify.as_raw_fd(), name.as_ptr(), CHANGES) } {
            -1 => match io::Error::last_os_error() {
                e if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::PermissionDenied) => Ok(None),
                e => Err(e),
            },
            watch => Ok(Some(watch)),
        }
    }

    /// Reads all there is to be told of: whether any of it is of the file.
    fn take_changes(&self) -> io::Result<bool> {
        let (mut events, mut ours) = ([0u8; 4096], false);
        loop {
            // SAFETY: it writes at most the buffer's length into it.
            let read = unsafe { libc::read(self.inotify.as_raw_fd(), events.as_mut_ptr().cast(), events.len()) };
            if read < 0 {
                let e = io::Error::last_os_error();
                return if e.kind() == io::ErrorKind::WouldBlock { Ok(ours) } else { Err(e) };
            }
            let mut rest = &events[..read as usize];
            while rest.len() >= HEADER {
                // SAFETY: the kernel writes whole events, each a header with its name after it.
                let event: libc::inotify_event = unsafe { std::ptr::read_unaligned(rest.as_ptr().cast()) };
                let (name, after) = rest[HEADER..].split_at(event.len as usize);
                let name = OsStr::from_bytes(name.split(|byte| *byte == 0).next().unwrap_or_default());
                let overflowed = event.mask & libc::IN_Q_OVERFLOW != 0;
                ours |= overflowed || self.watched.get(&event.wd).is_some_and(|names| name.is_empty() || names.contains(name));
                rest = after;
            }
        }
    }
}

/// The file [path] is once links are followed, there or not, as long as its folder is.
pub fn target(path: &Path) -> io::Result<PathBuf> {
    let gone = match std::fs::canonicalize(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => e,
        found => return found,
    };
    let absolute = std::path::absolute(path)?;
    let (Some(folder), Some(name)) = (absolute.parent(), absolute.file_name()) else { return Err(gone) };
    match std::fs::read_link(&absolute) {
        Ok(link) => target(&folder.join(link)),
        Err(_) => Ok(std::fs::canonicalize(folder)?.join(name)),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const SOON: Duration = Duration::from_secs(4);
    /// Long enough for a change to have been told of.
    const QUIET: Duration = Duration::from_millis(150);

    async fn told(watch: &mut FileWatch, what: &str) {
        tokio::time::timeout(SOON, watch.changed()).await.unwrap_or_else(|_| panic!("not told: {what}")).unwrap();
        while tokio::time::timeout(QUIET, watch.changed()).await.is_ok() {}
    }

    #[tokio::test]
    async fn its_told_however_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::create_dir(at("in")).unwrap();
        let mut watch = FileWatch::new(&at("in/a")).unwrap();

        for round in ["first", "again"] {
            fs::write(at("in/a"), "1").unwrap();
            told(&mut watch, &format!("made {round}")).await;
            fs::write(at("in/a"), "2").unwrap();
            told(&mut watch, &format!("written {round}")).await;
            fs::write(at("new"), "3").unwrap();
            fs::rename(at("new"), at("in/a")).unwrap();
            told(&mut watch, &format!("replaced {round}")).await;
            fs::remove_file(at("in/a")).unwrap();
            told(&mut watch, &format!("removed {round}")).await;
            fs::remove_dir(at("in")).unwrap();
            told(&mut watch, &format!("its folder removed {round}")).await;
            fs::create_dir(at("in")).unwrap();
            told(&mut watch, &format!("its folder made {round}")).await;
        }
    }

    #[tokio::test]
    async fn its_told_of_what_a_link_leads_to() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::create_dir(at("far")).unwrap();
        std::os::unix::fs::symlink("far/b", at("a")).unwrap();
        let mut watch = FileWatch::new(&at("a")).unwrap();

        fs::write(at("far/b"), "1").unwrap();
        told(&mut watch, "made").await;
        fs::write(at("far/c"), "2").unwrap();
        fs::rename(at("far/c"), at("far/b")).unwrap();
        told(&mut watch, "replaced").await;
        fs::write(at("far/b"), "3").unwrap();
        told(&mut watch, "written").await;
    }

    #[tokio::test]
    async fn its_not_told_of_the_files_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "1").unwrap();
        let mut watch = FileWatch::new(&dir.path().join("a")).unwrap();

        fs::write(dir.path().join("b"), "1").unwrap();
        fs::read(dir.path().join("a")).unwrap();

        assert!(tokio::time::timeout(QUIET, watch.changed()).await.is_err());
    }

    #[test]
    fn a_target_is_where_the_file_would_be() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        std::os::unix::fs::symlink("gone", root.join("link")).unwrap();
        std::os::unix::fs::symlink("loop", root.join("loop")).unwrap();

        assert_eq!(target(&root.join("a")).unwrap(), root.join("a"));
        assert_eq!(target(&root.join("link")).unwrap(), root.join("gone"));
        for lost in ["loop", "none/a"] {
            assert!(target(&root.join(lost)).is_err(), "{lost}");
        }
    }
}
