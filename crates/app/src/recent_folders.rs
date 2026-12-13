//! "Zuletzt angesehen" (issue #37): the folders last opened with "Ordner ansehen" (⌘O, no import). One owner of the
//! list: entries are added by [`record`] (dialog, command line, a second start, the Dock), read by the File menu
//! (system menu bar `menu.rs`, flyout `menu_flyout.rs`) and the start screen (`library_ui.rs`), and stored in
//! `settings.json` under [`KEY`] (a list of paths, newest first, at most [`MAX`], no duplicates).
//!
//! Library folders are never added (they have the folder tree). A folder that cannot be reached (drive not connected)
//! stays in the list, shown greyed; opening it gives a clear note instead of an empty view. Reachability is checked on
//! a helper thread (a hanging network drive must not freeze the window), see [`reachable`].
//!
//! Not in the browser build: its folders come from the page's file picker and have no path that could be opened
//! again after a reload, so the list would only hold dead entries.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use serde_json::Value;

/// Key in `settings.json`.
pub const KEY: &str = "recentViewedFolders";
/// Entries kept (the menu shows all of them).
pub const MAX: usize = 10;
/// Entries shown on the start screen.
pub const START_SCREEN: usize = 5;

/// The list itself, without storage: newest first, no duplicates, at most [`MAX`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct List(Vec<PathBuf>);

impl List {
    /// Read from a stored value; anything that is not a list of strings counts as empty, empty strings are skipped.
    pub fn from_value(v: &Value) -> Self {
        let mut l = List::default();
        if let Some(a) = v.as_array() {
            for p in a.iter().rev().filter_map(Value::as_str).filter(|s| !s.is_empty()) {
                l.push(PathBuf::from(p));
            }
        }
        l
    }

    pub fn to_value(&self) -> Value {
        Value::Array(self.0.iter().map(|p| Value::String(p.to_string_lossy().into_owned())).collect())
    }

    /// `p` to the top (an existing entry moves up), the oldest beyond [`MAX`] dropped.
    pub fn push(&mut self, p: PathBuf) {
        let p = normalize(p);
        self.0.retain(|q| *q != p);
        self.0.insert(0, p);
        self.0.truncate(MAX);
    }

    pub fn entries(&self) -> &[PathBuf] {
        &self.0
    }
}

/// Without a trailing separator, so "/a/b/" and "/a/b" are one entry.
fn normalize(p: PathBuf) -> PathBuf {
    p.components().collect()
}

static LIST: Mutex<Option<List>> = Mutex::new(None);
/// Changes with every change of the list (the system menu rebuilds its submenu only then).
static VERSION: AtomicU64 = AtomicU64::new(1);

fn with<R>(f: impl FnOnce(&mut List) -> R) -> R {
    let mut g = LIST.lock().unwrap_or_else(|e| e.into_inner());
    // unit tests share one settings file: they start empty and never write
    let l = g.get_or_insert_with(|| if cfg!(test) { List::default() } else { List::from_value(&crate::ui_memory::value(KEY)) });
    f(l)
}

fn changed(l: &List) {
    VERSION.fetch_add(1, Ordering::Relaxed);
    if !cfg!(test) {
        crate::ui_memory::save(KEY, l.to_value());
    }
}

/// Whether this build keeps the list (not in the browser, see the module head).
pub fn enabled() -> bool {
    !crate::browser::ACTIVE
}

/// The folders, newest first.
pub fn entries() -> Vec<PathBuf> {
    if !enabled() {
        return Vec::new();
    }
    with(|l| l.0.clone())
}

pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

/// A folder was opened with "Ordner ansehen".
pub fn record(dir: &Path) {
    if !enabled() || dir.as_os_str().is_empty() {
        return;
    }
    with(|l| {
        let before = l.clone();
        l.push(dir.to_path_buf());
        if *l != before {
            changed(l);
        }
    });
    REACH.lock().unwrap_or_else(|e| e.into_inner()).known.insert(normalize(dir.to_path_buf()), true);
}

/// "Liste leeren".
pub fn clear() {
    with(|l| {
        if !l.0.is_empty() {
            l.0.clear();
            changed(l);
        }
    });
}

/// Name of the folder (the last part of the path; the whole path for a drive's root).
pub fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// The path for showing, "~" for the user's folder.
pub fn short_path(p: &Path) -> String {
    crate::lr::home_tilde(&p.to_string_lossy())
}

#[derive(Default)]
struct Reach {
    known: HashMap<PathBuf, bool>,
    checked: Option<Instant>,
}
static REACH: std::sync::LazyLock<Mutex<Reach>> = std::sync::LazyLock::new(Mutex::default);
static CHECKING: AtomicBool = AtomicBool::new(false);

/// Whether the folder is there (and its drive mounted). Answers from the last check (unknown counts as reachable)
/// and starts a new check on a helper thread at most every few seconds; `ctx` is woken when it is done.
pub fn reachable(p: &Path, ctx: &eframe::egui::Context) -> bool {
    let stale = {
        let r = REACH.lock().unwrap_or_else(|e| e.into_inner());
        r.checked.is_none_or(|t| t.elapsed() > Duration::from_secs(5))
    };
    if stale && !CHECKING.swap(true, Ordering::Relaxed) {
        let (ctx, list) = (ctx.clone(), entries());
        REACH.lock().unwrap_or_else(|e| e.into_inner()).checked = Some(Instant::now());
        let started = sysdirs::thread::Builder::new().name("recent-folders".into()).spawn(move || {
            let found: HashMap<PathBuf, bool> = list.into_iter().map(|p| {
                let ok = library::location::root_reachable(&p.to_string_lossy());
                (p, ok)
            }).collect();
            let mut r = REACH.lock().unwrap_or_else(|e| e.into_inner());
            let before = r.known.clone();
            r.known = found;
            let differ = r.known != before;
            drop(r);
            CHECKING.store(false, Ordering::Relaxed);
            if differ {
                VERSION.fetch_add(1, Ordering::Relaxed);
                ctx.request_repaint();
            }
        });
        if started.is_err() {
            CHECKING.store(false, Ordering::Relaxed);
        }
    }
    known_reachable(p)
}

/// [`reachable`] without starting a check (the system menu, which has no context at hand).
pub fn known_reachable(p: &Path) -> bool {
    REACH.lock().unwrap_or_else(|e| e.into_inner()).known.get(p).copied().unwrap_or(true)
}

/// Tooltip of a greyed entry.
pub fn offline_tip() -> &'static str {
    crate::tr("Laufwerk nicht angeschlossen")
}

/// Folder `i` of the list to open: `Ok(path)`, or `Err` with the note to show (not reachable, gone from the list).
pub fn target(i: usize) -> Result<PathBuf, (String, String)> {
    let Some(p) = entries().get(i).cloned() else { return Err((crate::tr("Ordner nicht mehr in der Liste").into(), String::new())) };
    if !library::location::root_reachable(&p.to_string_lossy()) {
        REACH.lock().unwrap_or_else(|e| e.into_inner()).known.insert(p.clone(), false);
        VERSION.fetch_add(1, Ordering::Relaxed);
        return Err((crate::tr("Ordner nicht erreichbar").into(), short_path(&p)));
    }
    Ok(p)
}

/// A link on the start screen asked to open folder `i` (taken by the app in the same frame as the menu commands).
static REQUEST: Mutex<Option<usize>> = Mutex::new(None);

pub fn request(i: usize) {
    *REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(i);
}

pub fn take_request() -> Option<usize> {
    REQUEST.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Test aid (screenshots, with `GRAINEO_DATA_DIR`): `GRAINEO_RECENT_FOLDERS="/a/b;/c/d"` fills the list once at start
/// (first = newest) as if these folders had been viewed; written to the test's own settings file like a real visit.
pub fn test_fill() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return;
        }
        if let Ok(v) = engine::env::var("GRAINEO_RECENT_FOLDERS") {
            for p in v.split(';').filter(|s| !s.is_empty()).collect::<Vec<_>>().into_iter().rev() {
                record(Path::new(p));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn newest_first_without_duplicates() {
        let mut l = List::default();
        l.push("/a".into());
        l.push("/b".into());
        l.push("/a/".into());
        assert_eq!(l.entries(), &[PathBuf::from("/a"), PathBuf::from("/b")]);
    }

    #[test]
    fn at_most_ten() {
        let mut l = List::default();
        for i in 0..15 {
            l.push(format!("/f{i}").into());
        }
        assert_eq!(l.entries().len(), MAX);
        assert_eq!(l.entries()[0], PathBuf::from("/f14"));
        assert_eq!(l.entries()[MAX - 1], PathBuf::from("/f5"));
    }

    #[test]
    fn stored_and_read_back() {
        let mut l = List::default();
        l.push("/x".into());
        l.push("/Volumes/NAS/y".into());
        let v = l.to_value();
        assert_eq!(v, json!(["/Volumes/NAS/y", "/x"]));
        assert_eq!(List::from_value(&v), l);
        assert_eq!(List::from_value(&json!("kaputt")), List::default());
        assert_eq!(List::from_value(&json!(["/a", 3, "", "/a"])).entries(), &[PathBuf::from("/a")]);
        let many: Vec<String> = (0..20).map(|i| format!("/g{i}")).collect();
        assert_eq!(List::from_value(&json!(many)).entries()[0], PathBuf::from("/g0"), "stored order kept, cut at the end");
    }

    #[test]
    fn unreachable_entries_stay_and_are_refused() {
        let dir = std::env::temp_dir().join(format!("graineo-recent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gone = PathBuf::from("/Volumes/graineo-not-connected-drive/Fotos");
        clear();
        record(&gone);
        record(&dir);
        assert_eq!(entries(), vec![normalize(dir.clone()), gone.clone()]);
        assert_eq!(target(0).ok(), Some(normalize(dir.clone())));
        let (title, subject) = target(1).unwrap_err();
        assert_eq!(title, "Ordner nicht erreichbar");
        assert!(subject.contains("graineo-not-connected-drive"));
        assert!(!known_reachable(&gone));
        assert_eq!(entries().len(), 2, "an unreachable folder stays in the list");
        assert!(target(5).is_err());
        clear();
        assert!(entries().is_empty());
        let _ = std::fs::remove_dir(&dir);
    }
}
