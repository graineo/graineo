//! Which folders a batch rename changed, and when: a sync that listed such a folder meanwhile must not write what it
//! saw (the new names would come in as new photos, the old ones count as missing).
//!
//! A rename notes its folders before the first file changes and again after the library follows ([`Renaming`]). A sync
//! takes [`now`] before it reads anything and asks [`changed_since`] before it writes. A folder listed before the rename
//! began holds only the old names, which the library knows.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock, RwLockReadGuard};

struct Entry {
    dir: String,
    /// `None`: still running
    ended: Option<u64>,
}

#[derive(Default)]
struct Log {
    clock: u64,
    entries: Vec<Entry>,
}

static LOG: Mutex<Log> = Mutex::new(Log { clock: 1, entries: Vec::new() });

fn log() -> std::sync::MutexGuard<'static, Log> {
    LOG.lock().unwrap_or_else(|e| e.into_inner())
}

fn dir_key(dir: &Path) -> String {
    crate::path_key(&dir.to_string_lossy()).trim_end_matches('/').to_string()
}

/// Held (shared) by whoever writes a file beside a photo by its name; a rename begins only when nobody does.
static NAMES: RwLock<()> = RwLock::new(());

/// For a writer of sidecars or of metadata into files: keeps names as they are until the result is dropped. `None`: a
/// rename is running in `dir`, write later.
pub fn steady_names(dir: &Path) -> Option<RwLockReadGuard<'static, ()>> {
    let g = NAMES.read().unwrap_or_else(|e| e.into_inner());
    let k = dir_key(dir);
    (!log().entries.iter().any(|e| e.dir == k && e.ended.is_none())).then_some(g)
}

/// The moment a sync starts at.
pub fn now() -> u64 {
    log().clock
}

/// Did a rename change the files of `dir` (not of folders below) at or after `since`, or is one running there?
pub fn changed_since(dir: &Path, since: u64) -> bool {
    let k = dir_key(dir);
    log().entries.iter().any(|e| e.dir == k && e.ended.is_none_or(|t| t >= since))
}

/// Marks folders as being renamed in for as long as it lives ([`crate::batch_rename`] keeps it for a rename that stopped
/// half way, until its drive is back).
pub struct Renaming(Vec<String>);

impl Renaming {
    pub fn new<'a>(dirs: impl IntoIterator<Item = &'a PathBuf>) -> Renaming {
        let mut keys: Vec<String> = dirs.into_iter().map(|d| dir_key(d)).collect();
        keys.sort();
        keys.dedup();
        let _nobody_writes = NAMES.write().unwrap_or_else(|e| e.into_inner());
        log().entries.extend(keys.iter().map(|k| Entry { dir: k.clone(), ended: None }));
        Renaming(keys)
    }
}

impl Drop for Renaming {
    fn drop(&mut self) {
        let mut l = log();
        let t = l.clock;
        l.clock += 1;
        for k in &self.0 {
            // one entry per folder is enough once it ended: the latest end counts
            if let Some(e) = l.entries.iter_mut().find(|e| e.dir == *k && e.ended.is_none()) {
                e.ended = Some(t);
            }
            let latest = l.entries.iter().rposition(|e| e.dir == *k && e.ended == Some(t));
            let mut i = 0;
            l.entries.retain(|e| {
                let keep = e.dir != *k || e.ended.is_none() || Some(i) == latest;
                i += 1;
                keep
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sync_sees_renames_that_ran_beside_it() {
        let d = PathBuf::from("/graineo-test/rename-watch/a");
        let before = now();
        assert!(!changed_since(&d, before));
        let r = Renaming::new([&d]);
        assert!(steady_names(&d).is_none() && steady_names(Path::new("/graineo-test/rename-watch/b")).is_some());
        assert!(changed_since(Path::new("/graineo-test/rename-watch/a/"), before) && changed_since(&d, now()));
        assert!(!changed_since(Path::new("/graineo-test/rename-watch"), before));
        drop(r);
        assert!(changed_since(&d, before), "the sync started before it");
        assert!(!changed_since(&d, now()), "a later sync reads the new names");
        drop(Renaming::new([&d]));
        assert_eq!(log().entries.iter().filter(|e| e.dir.ends_with("rename-watch/a")).count(), 1);
    }
}
