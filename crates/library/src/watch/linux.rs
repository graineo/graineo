//! Linux: inotify. The kernel watches single folders, so one background thread walks every root folder, adds a
//! watch per folder and keeps the set current (new and moved-in folders are added, moved-out ones dropped). The
//! thread blocks in `poll` on the inotify descriptor and on an eventfd that the dropped watcher writes to.
//!
//! - Lost events (`IN_Q_OVERFLOW`): every root folder is reported ("anything may have changed") and walked again.
//! - Out of watches (`fs.inotify.max_user_watches`, error ENOSPC): the watch of that root folder is given up with
//!   one line in the log; the app then syncs it at start and once a day as before.
//!
//! Plain `libc` calls (already a dependency) instead of a crate: four system calls and one record layout.

use super::{report, report_lost, Buffer, Reported};
use std::collections::HashMap;
use std::ffi::{CString, OsStr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Names created, removed and moved (files and folders) and files written and closed; only folders, links are not
/// followed, and nothing about files that were deleted while still open.
const CHANGES: u32 = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE | libc::IN_ONLYDIR | libc::IN_DONT_FOLLOW | libc::IN_EXCL_UNLINK;

/// Folders whose content never matters to the library (see `super::relevant`): they get no watch.
fn skipped(name: &OsStr) -> bool {
    let n = name.as_bytes();
    n.ends_with(b".lrdata") || n.ends_with(b".photoslibrary")
}

/// No watch left for this user.
struct Full;

/// The watched folders; only the watch thread touches it.
struct Tree {
    inotify: OwnedFd,
    roots: Vec<PathBuf>,
    /// root folders (by index) that ran out of watches
    given_up: Vec<bool>,
    /// watch descriptor → (index of its root, folder)
    dirs: HashMap<i32, (usize, PathBuf)>,
    buffer: Buffer,
    quit: Arc<AtomicBool>,
}

impl Tree {
    /// Watch `dir` and every folder below it (a folder watched already keeps its watch and gets the new path).
    fn add(&mut self, root: usize, dir: &Path) -> Result<(), Full> {
        let mut open = vec![dir.to_path_buf()];
        while let Some(dir) = open.pop() {
            if self.quit.load(Ordering::Relaxed) {
                return Ok(());
            }
            let Ok(name) = CString::new(dir.as_os_str().as_bytes()) else { continue };
            // SAFETY: open inotify descriptor, NUL-terminated path
            let wd = unsafe { libc::inotify_add_watch(self.inotify.as_raw_fd(), name.as_ptr(), CHANGES) };
            if wd < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOSPC) {
                    return Err(Full);
                }
                // gone again, no folder, not readable: nothing to watch
                continue;
            }
            self.dirs.insert(wd, (root, dir.clone()));
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for e in entries.flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) && !skipped(&e.file_name()) {
                    open.push(e.path());
                }
            }
        }
        Ok(())
    }

    fn add_or_give_up(&mut self, root: usize, dir: &Path) {
        if !self.given_up[root] && self.add(root, dir).is_err() {
            self.given_up[root] = true;
            self.forget(|r, _| r == root);
            eprintln!(
                "watch: out of inotify watches (fs.inotify.max_user_watches), {} is not watched; changes show up at the next start",
                self.roots[root].display()
            );
        }
    }

    /// Drop the watches of the folders `which` names.
    fn forget(&mut self, which: impl Fn(usize, &Path) -> bool) {
        let fd = self.inotify.as_raw_fd();
        self.dirs.retain(|wd, (root, dir)| {
            let go = which(*root, dir);
            if go {
                // SAFETY: open inotify descriptor; a watch that is gone already only fails
                unsafe { libc::inotify_rm_watch(fd, *wd) };
            }
            !go
        });
    }

    /// One inotify record: `name` is the entry in the watched folder (empty: the folder itself).
    fn event(&mut self, wd: i32, mask: u32, name: &OsStr) {
        if mask & libc::IN_Q_OVERFLOW != 0 {
            // changes were lost, also new folders: report every root and walk them again
            for root in 0..self.roots.len() {
                report_lost(&self.buffer, self.roots[root].clone());
                let dir = self.roots[root].clone();
                self.add_or_give_up(root, &dir);
            }
            return;
        }
        if mask & libc::IN_IGNORED != 0 {
            self.dirs.remove(&wd);
            return;
        }
        let Some((root, dir)) = self.dirs.get(&wd).cloned() else { return };
        let path = if name.is_empty() { dir } else { dir.join(name) };
        if mask & libc::IN_ISDIR != 0 {
            if mask & libc::IN_MOVED_FROM != 0 {
                // its watches would follow the folder to wherever it went
                self.forget(|_, d| d.starts_with(&path));
            }
            if mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0 && !skipped(name) {
                self.add_or_give_up(root, &path);
            }
        }
        report(&self.buffer, path);
    }

    /// Read all waiting records (the descriptor does not block).
    fn drain(&mut self, records: &mut [u8]) {
        loop {
            // SAFETY: open descriptor, buffer of the given length
            let n = unsafe { libc::read(self.inotify.as_raw_fd(), records.as_mut_ptr().cast(), records.len()) };
            if n <= 0 {
                return;
            }
            let data = &records[..n as usize];
            let word = |at: usize| data.get(at..at + 4).map(|b| [b[0], b[1], b[2], b[3]]);
            // record: watch descriptor (i32), mask (u32), cookie (u32), name length (u32), name padded with NUL
            let mut at = 0;
            while let (Some(wd), Some(mask), Some(len)) = (word(at), word(at + 4), word(at + 12)) {
                let len = u32::from_ne_bytes(len) as usize;
                let Some(name) = data.get(at + 16..at + 16 + len) else { break };
                let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
                self.event(i32::from_ne_bytes(wd), u32::from_ne_bytes(mask), OsStr::from_bytes(name));
                at += 16 + len;
            }
        }
    }
}

/// Running watch over root folders.
pub struct Watcher {
    /// eventfd: written once to end the thread
    stop: OwnedFd,
    quit: Arc<AtomicBool>,
    /// the first walk over the root folders is done
    #[cfg_attr(not(test), allow(dead_code))]
    armed: Arc<AtomicBool>,
    thread: Option<sysdirs::thread::JoinHandle<()>>,
    buffer: Buffer,
}

impl Watcher {
    /// Watch `local_items` (existing local folders, not empty). The kernel offers no batching: `_latency` is unused,
    /// the caller collects the changes itself. The folders are walked on the watch thread (a large library has
    /// thousands of them); what changes during that first walk is found by the sync at the start.
    pub fn start(local_items: &[PathBuf], _latency: f64) -> Option<Watcher> {
        // SAFETY: plain system calls; a valid descriptor is owned from here on
        let (inotify, stop) = unsafe {
            let i = libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK);
            if i < 0 {
                return None;
            }
            let i = OwnedFd::from_raw_fd(i);
            let s = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
            if s < 0 {
                return None;
            }
            (i, OwnedFd::from_raw_fd(s))
        };
        let buffer: Buffer = Arc::new(Mutex::new(Reported::default()));
        let (quit, armed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let tree = Tree { inotify, roots: local_items.to_vec(), given_up: vec![false; local_items.len()], dirs: HashMap::new(), buffer: buffer.clone(), quit: quit.clone() };
        // the thread only borrows the eventfd: the watcher joins it before the descriptor closes
        let stop_fd = stop.as_raw_fd();
        let thread = sysdirs::thread::spawn_named("watch", {
            let armed = armed.clone();
            move || run(tree, stop_fd, &armed)
        })
        .ok()?;
        Some(Watcher { stop, quit, armed, thread: Some(thread), buffer })
    }

    /// What was reported since the last fetch.
    pub fn fetch(&self) -> Reported {
        std::mem::take(&mut *self.buffer.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Tests: wait until the first walk is done.
    #[cfg(test)]
    pub fn wait_ready(&self) {
        while !self.armed.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::SeqCst);
        let one = 1u64.to_ne_bytes();
        // SAFETY: open eventfd, eight bytes as it asks for
        unsafe { libc::write(self.stop.as_raw_fd(), one.as_ptr().cast(), one.len()) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(mut tree: Tree, stop: i32, armed: &AtomicBool) {
    pools::platform::background_priority();
    for root in 0..tree.roots.len() {
        let dir = tree.roots[root].clone();
        tree.add_or_give_up(root, &dir);
    }
    armed.store(true, Ordering::SeqCst);
    let mut records = vec![0u8; 64 * 1024];
    while !tree.quit.load(Ordering::SeqCst) {
        let mut fds = [libc::pollfd { fd: tree.inotify.as_raw_fd(), events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: stop, events: libc::POLLIN, revents: 0 }];
        // SAFETY: two valid entries; blocks until one descriptor is readable
        let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            eprintln!("watch: ended ({})", std::io::Error::last_os_error());
            return;
        }
        if fds[1].revents != 0 {
            return;
        }
        if fds[0].revents & libc::POLLIN != 0 {
            tree.drain(&mut records);
        } else if fds[0].revents != 0 {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lost event queue reports every root and finds folders created meanwhile; a root out of watches is given
    /// up, its watches are dropped and the other root keeps working.
    #[test]
    fn overflow_and_missing_watches() {
        let base = std::env::temp_dir().join(format!("graineo-watch-linux-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(a.join("one")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        // SAFETY: as in `Watcher::start`
        let inotify = unsafe { OwnedFd::from_raw_fd(libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK)) };
        let buffer: Buffer = Arc::new(Mutex::new(Reported::default()));
        let mut tree = Tree { inotify, roots: vec![a.clone(), b.clone()], given_up: vec![false; 2], dirs: HashMap::new(), buffer: buffer.clone(), quit: Arc::new(AtomicBool::new(false)) };
        tree.add_or_give_up(0, &a);
        tree.add_or_give_up(1, &b);
        assert_eq!(tree.dirs.len(), 3);

        std::fs::create_dir_all(a.join("two")).unwrap();
        tree.event(-1, libc::IN_Q_OVERFLOW, OsStr::new(""));
        let lost = std::mem::take(&mut *buffer.lock().unwrap());
        assert_eq!((lost.paths, lost.incomplete), (vec![a.clone(), b.clone()], true));
        assert_eq!(tree.dirs.len(), 4);

        tree.given_up[0] = true;
        tree.forget(|r, _| r == 0);
        assert_eq!(tree.dirs.len(), 1);
        std::fs::write(b.join("x.jpg"), b"1").unwrap();
        tree.drain(&mut vec![0u8; 4096]);
        assert!(buffer.lock().unwrap().paths.contains(&b.join("x.jpg")));
        let _ = std::fs::remove_dir_all(&base);
    }
}
