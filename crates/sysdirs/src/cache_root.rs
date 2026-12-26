//! The one place that decides where the replaceable caches live (previews, offline copies, stored Sigma bases,
//! merges, face images, working copies from Apple Photos). Every other function that used to build such a path
//! (`library::cache_folder`, `develop::diskcache::dir`, `rawdev::merged::cache_dir`, …) forwards here; nothing else
//! forms a cache path itself (guarded by `tests/single_source.rs`).
//!
//! At the standard place the paths are exactly those the app has always used (an installed app: the app cache of the
//! system; a run with `GRAINEO_DATA_DIR`: previews, faces and copies directly in it, Sigma bases and merges in
//! `<DATA>/cache`; a cargo test program: its own temp folder). A chosen place ([`init`] with `Some`) replaces both
//! bases by that one folder. The development switches `GRAINEO_PREVIEW_DIR` (previews; faces and copies follow as
//! siblings) and `GRAINEO_CACHE_DIR` (Sigma bases) keep their precedence for their kind.
//!
//! The standard place is computed on every call (the environment is read each time, as before), only the chosen place
//! and the state are held here: one owner, [`generation`] counts every change so holders of a derived path can notice.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

use crate::{app_cache_dir, temp_dir, test_program_dir, APP};

/// Name of the preview folder: on macOS a package (the Finder shows it as a single file, the app declares the
/// type `graineopreviews` in its Info.plist), elsewhere a normal folder.
pub const PREVIEW_FOLDER: &str = if cfg!(target_os = "macos") { "graineo Previews.graineopreviews" } else { "previews" };

/// Folder of the previous preview cache next to the package (moved into the package once).
pub const LEGACY_PREVIEW_FOLDER: &str = "previews";

const BASES_FOLDER: &str = "spp";
const MERGES_FOLDER: &str = "merge";
const FACES_FOLDER: &str = "faces";
const APPLE_FOLDER: &str = "apple-photos-originals";

/// The kinds of cache. Each has exactly one folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CacheArea {
    /// preview package: store by image ID, developed grid, last views, fingerprints, import staging
    Previews,
    /// stored Sigma bases (`spp`)
    Bases,
    /// computed HDR/panorama merges (`merge`)
    Merges,
    /// face images
    Faces,
    /// working copies of originals from Apple Photos
    AppleOriginals,
}

/// Can the place be used?
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheState {
    Ready,
    /// the chosen place is not reachable (nothing may be created there)
    Missing,
    /// the final pass of a move: reading as before, writing refused (see [`usable`]); `from` is the old place
    Moving { from: PathBuf },
}

struct Root {
    /// the chosen folder (`None` = the standard place)
    chosen: Option<PathBuf>,
    state: CacheState,
}

static ROOT: RwLock<Root> = RwLock::new(Root { chosen: None, state: CacheState::Ready });
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Sets the chosen place once at the start, before any cache is touched (`None` = standard place, which is what
/// holds without a call). Step 1 callers pass `None` only.
pub fn init(chosen: Option<PathBuf>) {
    let mut r = ROOT.write().unwrap_or_else(|e| e.into_inner());
    r.chosen = chosen;
    r.state = CacheState::Ready;
}

/// State of the place.
pub fn state() -> CacheState {
    ROOT.read().unwrap_or_else(|e| e.into_inner()).state.clone()
}

/// Counter that grows with every change of place or state; a holder of a derived path compares it to the value it
/// saw when it formed the path.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Switches to another chosen place (`None` = standard place) while the program runs: the state becomes `Ready` and
/// [`generation`] grows, so holders of a derived path form it again.
pub fn switch(chosen: Option<PathBuf>) {
    {
        let mut r = ROOT.write().unwrap_or_else(|e| e.into_inner());
        r.chosen = chosen;
        r.state = CacheState::Ready;
    }
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// Sets the state (the watcher of the chosen place, a move). A change of state grows [`generation`].
pub fn set_state(state: CacheState) {
    let changed = {
        let mut r = ROOT.write().unwrap_or_else(|e| e.into_inner());
        let changed = r.state != state;
        r.state = state;
        changed
    };
    if changed {
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

/// [`set_state`] for the watcher: does nothing while a move holds the state `Moving` (the watcher looked at the place
/// before the move set it; its answer must not overwrite it).
pub fn set_state_unless_moving(state: CacheState) {
    let changed = {
        let mut r = ROOT.write().unwrap_or_else(|e| e.into_inner());
        if matches!(r.state, CacheState::Moving { .. }) {
            return;
        }
        let changed = r.state != state;
        r.state = state;
        changed
    };
    if changed {
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

/// May anything be written below the root? Only in `Ready`: a missing place takes nothing, and during the short final
/// pass of a move (`Moving`) nothing may be written to the old place that the new one would lack.
pub fn usable() -> bool {
    matches!(ROOT.read().unwrap_or_else(|e| e.into_inner()).state, CacheState::Ready)
}

/// Can the program read the cache folders (not `Missing`)? While a move runs the old place is read as before.
pub fn readable() -> bool {
    !matches!(ROOT.read().unwrap_or_else(|e| e.into_inner()).state, CacheState::Missing)
}

/// Folder of a kind of cache at another place than the current one (`None` = the standard place): where a move copies
/// from and to. `None` for the Sigma bases without any cache folder at all.
pub fn dir_in(area: CacheArea, place: Option<&Path>) -> Option<PathBuf> {
    Env::process().dir(area, place)
}

/// All kinds, in the order a move copies them.
pub const AREAS: [CacheArea; 5] = [CacheArea::Previews, CacheArea::Bases, CacheArea::Merges, CacheArea::Faces, CacheArea::AppleOriginals];

/// The chosen place, `None` at the standard place.
pub fn chosen_place() -> Option<PathBuf> {
    chosen()
}

/// `create_dir_all` for a folder of the cache: refused while the chosen place is missing, so nothing is ever made
/// below a mount point that is not there (on the startup volume instead of the drive).
pub fn create_dir_all(p: impl AsRef<Path>) -> std::io::Result<()> {
    if !usable() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "cache place is not available"));
    }
    crate::vfs::create_dir_all(p)
}

/// Is a chosen (non-standard) place in use?
pub fn is_custom() -> bool {
    ROOT.read().unwrap_or_else(|e| e.into_inner()).chosen.is_some()
}

/// Root folder of the cache: where previews, faces and working copies live (the Sigma bases and merges only in a
/// chosen place; at the standard place they sit in the app cache, see [`dir`]).
pub fn root() -> PathBuf {
    let chosen = chosen();
    Env::process().root(chosen.as_deref())
}

/// Folder of a kind of cache.
pub fn dir(area: CacheArea) -> PathBuf {
    let chosen = chosen();
    let env = Env::process();
    env.dir(area, chosen.as_deref()).unwrap_or_else(|| env.temp.join(APP).join(BASES_FOLDER))
}

/// [`dir`], `None` where the system has no cache folder at all (only the Sigma bases, as before).
pub fn try_dir(area: CacheArea) -> Option<PathBuf> {
    let chosen = chosen();
    Env::process().dir(area, chosen.as_deref())
}

/// The previous place of the previews (`previews` next to the package) if it differs from the current one.
pub fn legacy_previews() -> Option<PathBuf> {
    let chosen = chosen();
    Env::process().legacy_previews(chosen.as_deref())
}

/// [`legacy_previews`] of another place than the current one (`None` = the standard place): what a move clears.
pub fn legacy_previews_at(place: Option<&Path>) -> Option<PathBuf> {
    Env::process().legacy_previews(place)
}

fn chosen() -> Option<PathBuf> {
    ROOT.read().unwrap_or_else(|e| e.into_inner()).chosen.clone()
}

/// What the places are computed from. The process reads it from the environment; the tests hand it in.
struct Env {
    /// `GRAINEO_DATA_DIR`, as the library read it (an empty value counts)
    data_dir: Option<PathBuf>,
    /// own temp folder of a cargo test program
    test_dir: Option<PathBuf>,
    /// app cache of the system (`<DATA>/cache` with `GRAINEO_DATA_DIR`)
    app_cache: Option<PathBuf>,
    /// `GRAINEO_PREVIEW_DIR`
    preview_dir: Option<PathBuf>,
    /// `GRAINEO_CACHE_DIR`
    cache_dir: Option<PathBuf>,
    temp: PathBuf,
}

impl Env {
    fn process() -> Env {
        Env {
            data_dir: std::env::var_os("GRAINEO_DATA_DIR").map(PathBuf::from),
            test_dir: test_program_dir(),
            // a cargo test program keeps the Sigma bases and merges in its own temp folder too (`<test>/cache`): they used
            // to land in the real cache of the user
            app_cache: match (std::env::var_os("GRAINEO_DATA_DIR"), test_program_dir()) {
                (None, Some(t)) => Some(t.join("cache")),
                _ => app_cache_dir(APP),
            },
            preview_dir: std::env::var_os("GRAINEO_PREVIEW_DIR").map(PathBuf::from),
            cache_dir: std::env::var_os("GRAINEO_CACHE_DIR").map(PathBuf::from),
            temp: temp_dir(),
        }
    }

    /// Previews, faces, working copies.
    fn root(&self, chosen: Option<&Path>) -> PathBuf {
        if let Some(c) = chosen {
            return c.to_path_buf();
        }
        self.data_dir.clone().or_else(|| self.test_dir.clone()).unwrap_or_else(|| self.app_cache.clone().unwrap_or_else(|| self.temp.join(APP)))
    }

    /// Sigma bases, merges.
    fn app_cache(&self, chosen: Option<&Path>) -> Option<PathBuf> {
        chosen.map(Path::to_path_buf).or_else(|| self.app_cache.clone())
    }

    fn previews(&self, chosen: Option<&Path>) -> PathBuf {
        self.preview_dir.clone().unwrap_or_else(|| self.root(chosen).join(PREVIEW_FOLDER))
    }

    fn dir(&self, area: CacheArea, chosen: Option<&Path>) -> Option<PathBuf> {
        Some(match area {
            CacheArea::Previews => self.previews(chosen),
            CacheArea::Bases => match &self.cache_dir {
                Some(d) => d.clone(),
                None => self.app_cache(chosen)?.join(BASES_FOLDER),
            },
            CacheArea::Merges => self.app_cache(chosen).unwrap_or_else(|| self.temp.clone()).join(MERGES_FOLDER),
            // siblings of the preview package
            CacheArea::Faces => self.previews(chosen).with_file_name(FACES_FOLDER),
            CacheArea::AppleOriginals => match self.previews(chosen).parent() {
                Some(p) => p.join(APPLE_FOLDER),
                None => self.temp.join("graineo-apple-photos-originals"),
            },
        })
    }

    fn legacy_previews(&self, chosen: Option<&Path>) -> Option<PathBuf> {
        if self.preview_dir.is_some() {
            return None;
        }
        let old = self.root(chosen).join(LEGACY_PREVIEW_FOLDER);
        (old != self.previews(chosen)).then_some(old)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The standard places of an installed app as literals: what the app has always created. A change here orphans
    /// the caches of every user.
    #[cfg(target_os = "macos")]
    const APP_CACHE: &str = "/Users/x/Library/Caches/graineo";
    #[cfg(windows)]
    const APP_CACHE: &str = "C:\\Users\\x\\AppData\\Local\\graineo\\Cache";
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    const APP_CACHE: &str = "/home/x/.cache/graineo";

    #[cfg(target_os = "macos")]
    const EXPECTED: [&str; 5] = [
        "/Users/x/Library/Caches/graineo/graineo Previews.graineopreviews",
        "/Users/x/Library/Caches/graineo/spp",
        "/Users/x/Library/Caches/graineo/merge",
        "/Users/x/Library/Caches/graineo/faces",
        "/Users/x/Library/Caches/graineo/apple-photos-originals",
    ];
    #[cfg(windows)]
    const EXPECTED: [&str; 5] = [
        "C:\\Users\\x\\AppData\\Local\\graineo\\Cache\\previews",
        "C:\\Users\\x\\AppData\\Local\\graineo\\Cache\\spp",
        "C:\\Users\\x\\AppData\\Local\\graineo\\Cache\\merge",
        "C:\\Users\\x\\AppData\\Local\\graineo\\Cache\\faces",
        "C:\\Users\\x\\AppData\\Local\\graineo\\Cache\\apple-photos-originals",
    ];
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    const EXPECTED: [&str; 5] = [
        "/home/x/.cache/graineo/previews",
        "/home/x/.cache/graineo/spp",
        "/home/x/.cache/graineo/merge",
        "/home/x/.cache/graineo/faces",
        "/home/x/.cache/graineo/apple-photos-originals",
    ];

    const AREAS: [CacheArea; 5] = [CacheArea::Previews, CacheArea::Bases, CacheArea::Merges, CacheArea::Faces, CacheArea::AppleOriginals];

    fn env() -> Env {
        Env { data_dir: None, test_dir: None, app_cache: Some(PathBuf::from(APP_CACHE)), preview_dir: None, cache_dir: None, temp: PathBuf::from(if cfg!(windows) { "C:\\Temp" } else { "/tmp" }) }
    }

    fn all(e: &Env, chosen: Option<&Path>) -> Vec<PathBuf> {
        AREAS.iter().map(|a| e.dir(*a, chosen).unwrap()).collect()
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn installed_app_uses_the_places_it_always_used() {
        let want: Vec<PathBuf> = EXPECTED.iter().map(|s| p(s)).collect();
        assert_eq!(all(&env(), None), want);
        assert_eq!(env().root(None), p(APP_CACHE));
        // the old preview folder `previews` next to the package (macOS only: elsewhere it is the package itself)
        assert_eq!(env().legacy_previews(None), cfg!(target_os = "macos").then(|| p(APP_CACHE).join("previews")));
    }

    #[test]
    fn own_data_folder_and_test_programs() {
        // `GRAINEO_DATA_DIR`: previews, faces and copies directly in it, the rest below `cache`
        let data = std::env::temp_dir().join("data");
        let e = Env { data_dir: Some(data.clone()), app_cache: Some(data.join("cache")), ..env() };
        assert_eq!(e.dir(CacheArea::Previews, None), Some(data.join(PREVIEW_FOLDER)));
        assert_eq!(e.dir(CacheArea::Faces, None), Some(data.join("faces")));
        assert_eq!(e.dir(CacheArea::AppleOriginals, None), Some(data.join("apple-photos-originals")));
        assert_eq!(e.dir(CacheArea::Bases, None), Some(data.join("cache").join("spp")));
        assert_eq!(e.dir(CacheArea::Merges, None), Some(data.join("cache").join("merge")));
        // a cargo test program: its own folder for previews, faces, copies; the system app cache for the rest
        let t = std::env::temp_dir().join("graineo-test-1");
        // (the process puts `<test>/cache` into `app_cache` for it, see `Env::process`)
        let e = Env { test_dir: Some(t.clone()), app_cache: Some(t.join("cache")), ..env() };
        assert_eq!(e.dir(CacheArea::Previews, None), Some(t.join(PREVIEW_FOLDER)));
        assert_eq!(e.dir(CacheArea::Faces, None), Some(t.join("faces")));
        assert_eq!(e.dir(CacheArea::Bases, None), Some(t.join("cache").join("spp")));
        // no cache folder at all: previews below the temp folder, bases unknown, merges in the temp folder
        let e = Env { app_cache: None, ..env() };
        assert_eq!(e.dir(CacheArea::Previews, None), Some(e.temp.join(APP).join(PREVIEW_FOLDER)));
        assert_eq!(e.dir(CacheArea::Bases, None), None);
        assert_eq!(e.dir(CacheArea::Merges, None), Some(e.temp.join("merge")));
    }

    #[test]
    fn development_switches_keep_their_precedence() {
        let pv = std::env::temp_dir().join("elsewhere").join("pv");
        let sp = std::env::temp_dir().join("elsewhere-spp");
        let e = Env { preview_dir: Some(pv.clone()), cache_dir: Some(sp.clone()), ..env() };
        assert_eq!(e.dir(CacheArea::Previews, None), Some(pv.clone()));
        assert_eq!(e.dir(CacheArea::Faces, None), Some(pv.with_file_name("faces")));
        assert_eq!(e.dir(CacheArea::AppleOriginals, None), Some(pv.parent().unwrap().join("apple-photos-originals")));
        assert_eq!(e.dir(CacheArea::Bases, None), Some(sp));
        assert_eq!(e.dir(CacheArea::Merges, None), Some(p(APP_CACHE).join("merge")));
        assert_eq!(e.legacy_previews(None), None);
    }

    #[test]
    fn a_chosen_place_replaces_both_bases() {
        let c = std::env::temp_dir().join("graineo Cache");
        let got = all(&env(), Some(&c));
        assert_eq!(got, vec![c.join(PREVIEW_FOLDER), c.join("spp"), c.join("merge"), c.join("faces"), c.join("apple-photos-originals")]);
        assert_eq!(env().root(Some(&c)), c);
    }

    #[test]
    fn state_and_generation_start_at_standard() {
        let _env = crate::tests::ENV.lock().unwrap_or_else(|e| e.into_inner());
        // only this test touches the holder in this crate's test binary
        assert_eq!(state(), CacheState::Ready);
        assert!(!is_custom());
        let g = generation();
        init(None);
        assert_eq!(generation(), g);
        assert_eq!(dir(CacheArea::Faces).file_name().unwrap(), "faces");
        // the test program's own folder, never the user's cache
        let own = std::env::var_os("GRAINEO_DATA_DIR").map(PathBuf::from).or_else(test_program_dir).unwrap();
        assert!(dir(CacheArea::Bases).starts_with(own));
        // a chosen place: switching and states grow the generation; nothing is made while it is missing
        let c = std::env::temp_dir().join(format!("graineo-cr-{}", std::process::id())).join("graineo Cache");
        switch(Some(c.clone()));
        assert!(is_custom() && generation() == g + 1);
        assert_eq!(root(), c);
        set_state(CacheState::Missing);
        assert!(!usable() && generation() == g + 2);
        assert!(create_dir_all(&c.join("x")).is_err() && !c.exists());
        set_state(CacheState::Missing);
        assert_eq!(generation(), g + 2, "same state, same generation");
        set_state(CacheState::Ready);
        assert!(create_dir_all(&c.join("x")).is_ok());
        set_state(CacheState::Moving { from: c.join("old") });
        assert!(!usable() && readable());
        set_state(CacheState::Ready);
        let _ = std::fs::remove_dir_all(c.parent().unwrap());
        switch(None);
        assert!(!is_custom());
    }
}
