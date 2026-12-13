//! Check whether a path exists without a hanging network drive freezing the UI.
//! The check runs in its own thread. A known result is answered at once (also an older one: it is checked again in
//! the background after a few seconds, the UI does not wait for that). Only a path never checked before makes
//! [`da`] / [`folder_exists`] wait briefly (one-off decisions such as the start or opening a dialog); if the drive does
//! not answer, it counts as unreachable for now. Code that runs in every frame uses [`folder_shown`] or [`peek`],
//! which never wait; the window is redrawn when the answer comes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::Duration;
use sysdirs::clock::Instant;

/// How long a determined result counts as fresh (an older one is answered and checked again).
const CACHE_FOR: Duration = Duration::from_secs(5);
/// How long the UI waits at most for the first answer about a path.
const WAIT: Duration = Duration::from_millis(300);

/// What is asked: exists at all, is a folder, is a file.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Any,
    Dir,
    File,
    /// the volume of the path is mounted (`library::relink::volume_present`: not an empty mount point left behind)
    Volume,
}

type Key = (PathBuf, Kind);

#[derive(Default)]
struct Snapshot {
    outcome: HashMap<Key, (Instant, bool)>,
    in_flight: HashSet<Key>,
}

fn snapshot() -> &'static Mutex<Snapshot> {
    static S: OnceLock<Mutex<Snapshot>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn probe(p: &Path, kind: Kind) -> bool {
    crate::test_delay::io(p);
    match kind {
        Kind::Any => p.exists(),
        Kind::Dir => p.is_dir(),
        Kind::File => p.is_file(),
        Kind::Volume => library::relink::volume_present(p),
    }
}

/// Known result (fresh or not) and, if it is missing or old, a check started in the background. `tx`: told the answer.
fn lookup(key: &Key, tx: Option<mpsc::Sender<bool>>) -> Option<bool> {
    let mut s = snapshot().lock().unwrap_or_else(|e| e.into_inner());
    let known = s.outcome.get(key).copied();
    if known.is_some_and(|(at, _)| at.elapsed() < CACHE_FOR) {
        return known.map(|(_, found)| found);
    }
    if s.in_flight.insert(key.clone()) {
        let k = key.clone();
        sysdirs::thread::background("path-check", move || {
            let found = probe(&k.0, k.1);
            let mut s = snapshot().lock().unwrap_or_else(|e| e.into_inner());
            s.in_flight.remove(&k);
            let changed = s.outcome.insert(k, (Instant::now(), found)).is_none_or(|(_, before)| before != found);
            drop(s);
            if let Some(tx) = tx {
                let _ = tx.send(found);
            }
            if changed {
                if let Some(c) = crate::ui_watchdog::ui_ctx() {
                    c.request_repaint();
                }
            }
        });
    }
    known.map(|(_, found)| found)
}

fn check(p: &Path, kind: Kind) -> bool {
    let key = (p.to_path_buf(), kind);
    let (tx, rx) = mpsc::channel();
    if let Some(found) = lookup(&key, Some(tx)) {
        return found;
    }
    // never checked: wait for the answer (only briefly); a check already running for it is waited for too
    let until = Instant::now() + WAIT;
    if let Ok(found) = rx.recv_timeout(WAIT) {
        return found;
    }
    while Instant::now() < until {
        if let Some((_, found)) = snapshot().lock().unwrap_or_else(|e| e.into_inner()).outcome.get(&key) {
            return *found;
        }
        sysdirs::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// Does this file or folder exist? (Waits briefly only for a path never checked before.)
pub fn da(p: &Path) -> bool {
    check(p, Kind::Any)
}

/// Is this an existing folder? (Waits briefly only for a path never checked before.)
pub fn folder_exists(p: &Path) -> bool {
    check(p, Kind::Dir)
}

/// The known answer without waiting (`None`: being checked, the window is redrawn when it is there).
pub fn peek(p: &Path, kind: Kind) -> Option<bool> {
    lookup(&(p.to_path_buf(), kind), None)
}

/// For drawing in every frame: is this folder there? Never waits; while unknown it counts as there (no flicker to
/// "offline" for a moment).
pub fn folder_shown(p: &Path) -> bool {
    peek(p, Kind::Dir).unwrap_or(true)
}

/// For drawing in every frame: is the volume of this path mounted? Never waits; while unknown it counts as mounted.
pub fn volume_shown(p: &Path) -> bool {
    peek(p, Kind::Volume).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_existing_and_missing_paths() {
        let d = sysdirs::temp_dir();
        assert!(folder_exists(&d));
        assert!(da(&d));
        assert!(!da(&d.join("graineo-gibt-es-nicht-4711")));
        assert!(!folder_exists(&d.join("graineo-gibt-es-nicht-4711")));
    }

    /// A hanging drive (simulated): the checks for drawing return at once, the first one-off check waits at most
    /// briefly, and the answer comes later.
    #[test]
    fn slow_drive_never_blocks_drawing() {
        let d = sysdirs::temp_dir().join(format!("{}path-check-{}", crate::test_delay::SLOW_MARK, sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&d).unwrap();
        let t = Instant::now();
        assert!(folder_shown(&d), "unknown counts as there");
        // the volume check of the folder tree (audit 03.12.2026: it ran on the UI thread) never waits either
        assert!(volume_shown(&d), "unknown volume counts as mounted");
        assert_eq!(peek(&d, Kind::File), None);
        assert!(t.elapsed() < Duration::from_millis(100), "drawing waited: {:?}", t.elapsed());
        let t = Instant::now();
        let _ = da(&d);
        assert!(t.elapsed() < WAIT + Duration::from_millis(200), "one-off check waited too long: {:?}", t.elapsed());
        let t = Instant::now();
        while peek(&d, Kind::Dir).is_none() {
            assert!(t.elapsed() < Duration::from_secs(10));
            sysdirs::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(peek(&d, Kind::Dir), Some(true));
        assert_eq!(peek(&d, Kind::File).unwrap_or(false), false);
        let _ = sysdirs::vfs::remove_dir_all(&d);
    }
}
