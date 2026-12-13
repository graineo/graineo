//! The metadata fields the library does not store (artist, copyright of the file, IPTC, XMP, serial numbers …), read
//! from the active photo's file on a helper thread (`library::meta_read`) and kept per path (its modification
//! time is not checked: a file changed by another program shows its new values after a restart). The UI only asks and never waits: a network drive that answers slowly delays the values, never the window.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use library::meta_read::FileMeta;

/// Most entries kept; beyond that the cache starts again.
const MAX_KNOWN: usize = 2_000;

type Key = PathBuf;

#[derive(Default)]
struct Inner {
    known: HashMap<Key, Arc<FileMeta>>,
    queue: VecDeque<Key>,
    queued: HashSet<Key>,
    worker: bool,
    generation: u64,
    ctx: Option<egui::Context>,
}

/// Cache of the file fields per file, filled in the background.
#[derive(Clone, Default)]
pub struct FileMetaCache {
    inner: Arc<Mutex<Inner>>,
}

impl FileMetaCache {
    /// The fields of the file when read; `None` while it is read. Asks for the read.
    pub fn get(&self, path: &Path, ctx: Option<&egui::Context>) -> Option<Arc<FileMeta>> {
        // the UI thread never touches the file (a network drive could hang a moment): the path is the key
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = g.known.get(path) {
            return Some(v.clone());
        }
        let key = path.to_path_buf();
        if g.ctx.is_none() {
            g.ctx = ctx.cloned();
        }
        if g.queued.insert(key.clone()) {
            // only the active photo matters: what was asked for before and not read yet waits behind it
            g.queue.push_front(key);
        }
        if !g.worker {
            g.worker = true;
            let inner = self.inner.clone();
            if sysdirs::thread::Builder::new().name("file-meta".into()).spawn(move || work(inner)).is_err() {
                g.worker = false;
            }
        }
        None
    }

    /// Read every file again when it is next asked for (a sidecar was written).
    pub fn forget_all(&self) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).known.clear();
    }

    /// Changes whenever a file was read.
    #[cfg(test)]
    pub fn generation(&self) -> u64 {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).generation
    }
}

fn work(inner: Arc<Mutex<Inner>>) {
    pools::platform::set_priority(pools::platform::Priority::Utility);
    loop {
        let next = {
            let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
            match g.queue.pop_front() {
                Some(k) => k,
                None => {
                    g.worker = false;
                    return;
                }
            }
        };
        let v = Arc::new(library::meta_read::read(&next));
        let ctx = {
            let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.known.len() >= MAX_KNOWN {
                g.known.clear();
            }
            g.queued.remove(&next);
            g.known.insert(next, v);
            g.generation += 1;
            g.ctx.clone()
        };
        if let Some(c) = ctx {
            c.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_read_once_in_the_background() {
        let c = FileMetaCache::default();
        let p = Path::new("/nonexistent/graineo-file-meta.jpg");
        assert!(c.get(p, None).is_none());
        for _ in 0..200 {
            if c.generation() > 0 {
                break;
            }
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(c.get(p, None).as_deref(), Some(&FileMeta::default()));
    }
}
