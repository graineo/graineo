//! Notice changes on disk without rereading everything:
//! - local drives: the change notifications of the system; the app then syncs only the affected root folder, and
//!   looks at the reported photos themselves ([`crate::overwritten`]).
//!   One building block per system behind the same [`Watcher`]:
//!   - macOS (`watch/macos.rs`): FSEvents, per-file events batched by the system (latency ~1 s)
//!   - Windows (`watch/windows.rs`): `ReadDirectoryChangesW` on every root folder, recursive, one thread on a
//!     completion port
//!   - Linux (`watch/linux.rs`): inotify, one watch per folder of the tree, one thread
//!   - elsewhere (browser build, `watch/none.rs`): none; the app syncs at start and once a day
//!
//!   A watcher reports paths, never what happened to them: a lost event queue is reported as "the root folder
//!   changed". All threads block in a system call (no polling) and run at background priority.
//! - network drives (SMB/AFP/NFS, where the system does not reliably report changes made by other computers):
//!   a regular cheap sync (only `stat`/`read_dir`) and immediately when the volume
//!   is (re)mounted.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg_attr(target_os = "macos", path = "watch/macos.rs")]
#[cfg_attr(windows, path = "watch/windows.rs")]
#[cfg_attr(target_os = "linux", path = "watch/linux.rs")]
#[cfg_attr(not(any(target_os = "macos", windows, target_os = "linux")), path = "watch/none.rs")]
mod system;

/// Is the path on a local drive?
pub fn local(p: &Path) -> bool {
    crate::platform::local(p)
}

/// What the system reported since the last fetch.
#[derive(Default)]
pub struct Reported {
    pub paths: Vec<PathBuf>,
    /// too much at once: single files went unreported, the paths name only folders above them
    pub incomplete: bool,
}

/// What a building block has collected since the last [`Watcher::fetch`].
type Buffer = Arc<Mutex<Reported>>;

/// Add a changed path (a path repeated right away, e.g. a file written in several steps, is kept once).
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn report(buffer: &Buffer, p: PathBuf) {
    let mut v = buffer.lock().unwrap_or_else(|e| e.into_inner());
    if v.paths.last() != Some(&p) {
        v.paths.push(p);
    }
}

/// Changes below `root` were lost: the folder stands for everything in it.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn report_lost(buffer: &Buffer, root: PathBuf) {
    report(buffer, root);
    buffer.lock().unwrap_or_else(|e| e.into_inner()).incomplete = true;
}

/// Running watch over root folders; ends when dropped.
pub struct Watcher {
    system: system::Watcher,
    /// folders given through a link: where they really are (macOS reports that path), and as given
    links: Vec<(PathBuf, PathBuf)>,
}

impl Watcher {
    /// Watch folders (local only) with everything below them. `latency` in seconds (batching by the system, where
    /// it offers one). `None`: nothing to watch, or this system has no watcher.
    pub fn start_scan(folder: &[PathBuf], latency: f64) -> Option<Watcher> {
        let local_items: Vec<PathBuf> = folder.iter().filter(|p| p.is_dir() && local(p)).cloned().collect();
        if local_items.is_empty() {
            return None;
        }
        let links = local_items.iter().filter_map(|p| Some((p.canonicalize().ok()?, p.clone()))).filter(|(real, given)| real != given).collect();
        Some(Watcher { system: system::Watcher::start(&local_items, latency)?, links })
    }

    /// Changes since the last fetch, below the folders as they were given.
    pub fn fetch(&self) -> Reported {
        let mut r = self.system.fetch();
        for p in r.paths.iter_mut().filter(|_| !self.links.is_empty()) {
            if let Some(given) = self.links.iter().find_map(|(real, given)| Some(given.join(p.strip_prefix(real).ok()?))) {
                *p = given;
            }
        }
        r
    }
}

/// Does a change matter to the library? (image, XMP, own sidecar, folder)
pub fn relevant(p: &Path) -> bool {
    // the patterns below are written with `/`
    #[cfg(windows)]
    let s = p.to_string_lossy().replace('\\', "/");
    #[cfg(not(windows))]
    let s = p.to_string_lossy();
    if s.contains(".lrdata/") || s.contains(".photoslibrary/") || s.contains("/Lightroom/") || s.ends_with(".tmp") || s.contains(&format!("/{}/.", crate::SIDECAR_DIR)) {
        return false;
    }
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    crate::format_from_extension(&name).is_some() || name.ends_with(".xmp") || p.extension().is_none()
}

#[cfg(all(test, any(target_os = "macos", windows, target_os = "linux")))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Collects what the watcher reports until `wanted` is among it (20 s at most).
    fn wait_for(w: &Watcher, seen: &mut Vec<PathBuf>, wanted: &Path) {
        let start = Instant::now();
        loop {
            seen.extend(w.fetch().paths);
            if seen.iter().any(|p| p == wanted) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no change reported for {}; reported: {seen:?}", wanted.display());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("graineo-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("old")).unwrap();
        // the system reports real paths (macOS: /private/var/…)
        dir.canonicalize().map(|p| sysdirs::simplify(&p)).unwrap()
    }

    /// The building block of this system reports a new file, its renaming and deletion, a file in a folder that
    /// existed at the start and a file in a folder created afterwards; every path lies below the watched root.
    #[test]
    fn reports_files_and_new_folders() {
        let root = scratch("events");
        let w = Watcher::start_scan(std::slice::from_ref(&root), 0.1).expect("watcher");
        w.system.wait_ready();
        let mut seen = Vec::new();

        let a = root.join("a.jpg");
        std::fs::write(&a, b"1").unwrap();
        wait_for(&w, &mut seen, &a);

        let b = root.join("b.jpg");
        std::fs::rename(&a, &b).unwrap();
        wait_for(&w, &mut seen, &b);

        seen.clear();
        std::fs::remove_file(&b).unwrap();
        wait_for(&w, &mut seen, &b);

        let deep = root.join("old").join("c.jpg");
        std::fs::write(&deep, b"1").unwrap();
        wait_for(&w, &mut seen, &deep);

        // a new folder is reported itself (a file created in it right away may come before its watch exists:
        // the sync of the root folder finds it), files created in it later are reported as well
        let sub = root.join("new");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("early.jpg"), b"1").unwrap();
        wait_for(&w, &mut seen, &sub);
        std::thread::sleep(Duration::from_millis(500));
        let late = sub.join("late.jpg");
        std::fs::write(&late, b"1").unwrap();
        wait_for(&w, &mut seen, &late);

        // a folder moved inside the tree keeps being watched under its new name
        let moved = root.join("moved");
        std::fs::rename(&sub, &moved).unwrap();
        wait_for(&w, &mut seen, &moved);
        std::thread::sleep(Duration::from_millis(500));
        let in_moved = moved.join("d.jpg");
        std::fs::write(&in_moved, b"1").unwrap();
        wait_for(&w, &mut seen, &in_moved);

        assert!(seen.iter().all(|p| p.starts_with(&root)), "path outside the root: {seen:?}");
        assert!(seen.iter().filter(|p| relevant(p)).count() >= 5);
        drop(w);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Dropping ends the watch at once, also right after the start and with nothing reported; a folder that is no
    /// folder starts none.
    #[test]
    fn stops_cleanly() {
        let root = scratch("stop");
        for _ in 0..20 {
            let w = Watcher::start_scan(std::slice::from_ref(&root), 0.1).expect("watcher");
            std::fs::write(root.join("x.jpg"), b"1").unwrap();
            drop(w);
        }
        assert!(Watcher::start_scan(&[root.join("missing")], 0.1).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn own_files_do_not_matter() {
        let root = Path::new("/photos/2026");
        assert!(relevant(&root.join("a.X3F")) && relevant(&root.join("a.xmp")) && relevant(&root.join("sub")));
        assert!(!relevant(&root.join("a.jpg.tmp")) && !relevant(&root.join(crate::SIDECAR_DIR).join(".lock")));
        assert!(!relevant(&root.join("cat.lrdata").join("x.jpg")) && !relevant(&root.join("notes.txt")));
        #[cfg(windows)]
        assert!(!relevant(Path::new(r"C:\photos\cat.lrdata\x.jpg")) && relevant(Path::new(r"C:\photos\a.jpg")));
    }
}
