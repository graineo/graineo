//! Disk space of the app, per kind: one list of the kinds (id, name, whether and how it may be emptied), counting
//! them and emptying the kinds that can be made again. Settings → Storage shows it (`prefs_storage.rs`).
//!
//! Never touched here: the library (`library.sqlite`, journal), edits, originals and backups. Emptying only removes
//! files inside the folder of its kind; every file is checked by [`crate::cache_limit::Roots::allows`] (canonical
//! path strictly inside the folder, regular file, no links).
//!
//! The folders of kinds owned by other crates (Sigma bases, computed merges, Apple Photos originals) are passed in by
//! the app ([`Places`]); those kinds are emptied by their owners, which the app calls.

use crate::cache_limit::Roots;
use crate::preview;
use std::path::{Path, PathBuf};

/// Kind of stored data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// previews of the grid and filmstrip, what the slideshow stored in the large level for photos on this Mac, and
    /// the older key folders and folders of developments that the migration ([`crate::preview::migrate`]) empties
    SmallPreviews,
    /// the large level of photos on other drives or not reachable: the offline copies
    OfflineCopies,
    /// computed intermediate results that can be made again (stored bases of the Sigma development, merges)
    Intermediates,
    /// originals from Apple Photos kept for editing
    ApplePhotos,
    /// state of the previews (fingerprints), faces: app data, never emptied here
    Other,
    /// downloaded modules and models
    Modules,
    /// log files
    Logs,
    /// daily backups of the library
    Backups,
    /// the library itself (`library.sqlite`, journal): shown, never emptied
    Library,
}

/// May a kind be emptied here?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clear {
    /// no (managed elsewhere, or must never be removed)
    No,
    /// yes, with one click (made again when needed)
    Yes,
    /// only after a confirmation
    Ask,
}

/// One kind as the settings show it.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub kind: Kind,
    /// short English id (test hooks, logs)
    pub id: &'static str,
    /// display name (German text = translation key)
    pub name: &'static str,
    pub clear: Clear,
    /// counts towards the cache limit (can be trimmed automatically)
    pub limited: bool,
}

impl Spec {
    /// A separately limited kind must not count towards the local-preview limit.
    pub fn is_limited(&self) -> bool {
        self.limited || (self.kind == Kind::OfflineCopies && preview::offline_limit_bytes().is_some())
    }
}

/// All kinds, in the order of the overview.
pub const KINDS: [Spec; 9] = [
    Spec { kind: Kind::SmallPreviews, id: "small", name: "Kleine Vorschauen", clear: Clear::Yes, limited: true },
    Spec { kind: Kind::OfflineCopies, id: "offline", name: "Offline-Kopien", clear: Clear::Ask, limited: false },
    Spec { kind: Kind::Intermediates, id: "cache", name: "Zwischenspeicher", clear: Clear::Yes, limited: true },
    Spec { kind: Kind::ApplePhotos, id: "apple", name: "Apple-Fotos-Originale", clear: Clear::Yes, limited: false },
    Spec { kind: Kind::Other, id: "other", name: "System-Daten", clear: Clear::No, limited: false },
    Spec { kind: Kind::Modules, id: "modules", name: "Module", clear: Clear::No, limited: false },
    Spec { kind: Kind::Logs, id: "logs", name: "Protokolle", clear: Clear::No, limited: false },
    Spec { kind: Kind::Backups, id: "backups", name: "Sicherungen der Bibliothek", clear: Clear::No, limited: false },
    Spec { kind: Kind::Library, id: "library", name: "Bibliothek", clear: Clear::No, limited: false },
];

const LIMITED_OFFLINE: Spec = Spec { limited: true, ..KINDS[1] };

impl Kind {
    pub fn spec(self) -> &'static Spec {
        if self == Kind::OfflineCopies && preview::offline_limit_bytes().is_some() { return &LIMITED_OFFLINE; }
        KINDS.iter().find(|s| s.kind == self).expect("every kind is listed")
    }

    pub fn from_id(id: &str) -> Option<Kind> {
        KINDS.iter().find(|s| s.id == id).map(|s| s.kind)
    }

    pub fn index(self) -> usize {
        KINDS.iter().position(|s| s.kind == self).expect("every kind is listed")
    }
}

/// Where the kinds lie. Test runs (`GRAINEO_DATA_DIR`) get folders inside the data folder from their owners.
#[derive(Clone, Debug, Default)]
pub struct Places {
    /// preview store (small previews and offline copies; older key folders inside)
    pub previews: PathBuf,
    /// older folders of developments (`developed-grid`: its previews are counted and emptied with the small ones,
    /// the state files of other modules stay) and of last views, left over until the migration has emptied them
    pub developed: PathBuf,
    pub last_view: PathBuf,
    pub foveon: Option<PathBuf>,
    pub merges: PathBuf,
    /// the merges may be emptied by this process (not while another library is open)
    pub merges_clearable: bool,
    pub apple: PathBuf,
    /// fingerprints, faces
    pub other: Vec<PathBuf>,
    pub modules: PathBuf,
    pub logs: Option<PathBuf>,
    /// first and second backup target
    pub backups: Vec<PathBuf>,
    /// data folder (library, journal)
    pub data: PathBuf,
}

impl Places {
    /// The places of this installation; `foveon`, `merges`, `apple` and `backups` come from their owners.
    pub fn standard(foveon: Option<PathBuf>, merges: PathBuf, apple: PathBuf, backups: Vec<PathBuf>) -> Places {
        let previews = crate::cache_folder();
        let base = previews.parent().map(Path::to_path_buf).unwrap_or_else(|| previews.clone());
        Places {
            developed: preview::developed_folder(),
            last_view: preview::last_view_folder(),
            other: vec![previews.join("fingerprints"), base.join("faces")],
            previews,
            foveon,
            merges,
            merges_clearable: true,
            apple,
            modules: crate::data_dir().join("modules"),
            logs: sysdirs::app_logs_dir(crate::APP),
            backups,
            data: crate::data_dir(),
        }
    }

    /// The folder to show in the Finder for a kind (the first one if there are several).
    pub fn folder(&self, k: Kind) -> Option<PathBuf> {
        match k {
            Kind::SmallPreviews | Kind::OfflineCopies => Some(self.previews.clone()),
            Kind::Intermediates => self.foveon.clone().or_else(|| Some(self.merges.clone())),
            Kind::ApplePhotos => Some(self.apple.clone()),
            Kind::Other => self.other.first().cloned(),
            Kind::Modules => Some(self.modules.clone()),
            Kind::Logs => self.logs.clone(),
            Kind::Backups => self.backups.first().cloned(),
            Kind::Library => Some(self.data.join("library.sqlite")),
        }
    }
}

/// Result of [`count`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    /// bytes per kind (order of [`KINDS`])
    pub bytes: [u64; KINDS.len()],
    /// what emptying would free per kind (offline copies: without those of photos that are not reachable)
    pub clearable: [u64; KINDS.len()],
    /// free space and size of the volume of the preview store
    pub free: Option<u64>,
    pub volume: Option<u64>,
    /// Offline-copy bytes whose originals are currently unreachable.
    pub offline_unreachable: u64,
    /// Bytes of the small previews that emptying removes but the cache limit does not trim (older `developed-grid`
    /// previews).
    pub not_trimmed: u64,
}

impl Usage {
    pub fn of(&self, k: Kind) -> u64 {
        self.bytes[k.index()]
    }

    pub fn clearable_of(&self, k: Kind) -> u64 {
        self.clearable[k.index()]
    }

    /// Sum of all kinds.
    pub fn total(&self) -> u64 {
        self.bytes.iter().sum()
    }

    /// What counts towards the cache limit: previews of reachable photos (with development, also on connected external
    /// drives, minus what the limit cannot trim; the large files of photos on this Mac that the slideshow stored are
    /// among them) and the intermediate results. Not counted: the offline copies of photos on other drives (their own
    /// limit), and the previews of photos that are not reachable (never trimmed).
    pub fn limited(&self) -> u64 {
        KINDS.iter().filter(|s| s.kind != Kind::OfflineCopies && s.is_limited()).map(|s| if s.kind == Kind::SmallPreviews { self.clearable_of(s.kind).saturating_sub(self.not_trimmed) } else { self.of(s.kind) }).sum()
    }
}

/// Which entries of the older key folders belong to a kind (`protected`: original on another drive or not reachable).
/// Large entries of photos on this Mac are leftovers that count as small previews.
fn store_kind(level: u32, protected: bool) -> Kind {
    if preview::is_heavy(level) && protected { Kind::OfflineCopies } else { Kind::SmallPreviews }
}

/// May this entry of the older key folders be removed by emptying its kind? Small previews of protected photos stay
/// (without them the photo would have no view in the grid while its drive is gone); the offline copies of photos that
/// are not reachable only with `with_unreachable`; nothing before the protection is known.
fn store_clearable(level: u32, protected: bool, unreachable: bool, protection_known: bool, with_unreachable: bool) -> bool {
    protection_known && match (preview::is_heavy(level), protected) {
        (true, true) => with_unreachable || !unreachable,
        (true, false) => true,
        (false, p) => !p,
    }
}

/// The kind of an entry of the store by image ID. The large file of a photo on this Mac (what the slideshow stored) is
/// ordinary cache and counts under the small previews; only the large files of photos on other drives are offline copies.
fn store_entry_kind(c: &preview::Cache, id: i64, kind: preview::store::Kind) -> Kind {
    match kind {
        preview::store::Kind::Small => Kind::SmallPreviews,
        preview::store::Kind::Offline if c.store().is_local_offline(id) => Kind::SmallPreviews,
        preview::store::Kind::Offline => Kind::OfflineCopies,
    }
}

/// The developed previews of the older folder (`<id>-<level>.jpg`): other files there belong to other modules.
fn developed_files(dir: &Path) -> Vec<(PathBuf, i64, u32, u64)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten().filter_map(|e| {
        let name = e.file_name();
        let (f, l) = name.to_str()?.strip_suffix(".jpg")?.split_once('-')?;
        let (f, l) = (f.parse::<i64>().ok()?, l.parse::<u32>().ok()?);
        Some((e.path(), f, l, e.metadata().map_or(0, |m| m.len())))
    }).collect()
}

/// CPU time of the calling thread in ms (0 where unknown): tells counting work from waiting for a busy machine in the
/// trace of the test hook.
pub fn thread_cpu_ms() -> u64 {
    #[cfg(unix)]
    {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: plain query into a local struct.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) } == 0 {
            return t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000;
        }
    }
    0
}

/// Count everything (runs in the calling thread; the app calls it from a background thread). `store`: the open
/// preview store (its inventory is in memory; without it the store folder is counted as small previews).
pub fn count(places: &Places, store: Option<&preview::Cache>) -> Usage {
    count_progress(places, store, |_, _| {})
}

/// Count each kind in turn, publishing completed values without waiting for slower folders.
pub fn count_progress(places: &Places, store: Option<&preview::Cache>, mut ready: impl FnMut(Kind, &Usage)) -> Usage {
    let mut u = Usage::default();
    let mut add = |k: Kind, b: u64, clearable: bool| {
        u.bytes[k.index()] += b;
        if clearable { u.clearable[k.index()] += b; }
    };
    match store {
        Some(c) => {
            let known = c.protection_known();
            // the files of the older folders are only emptied once the migration has taken them over
            let legacy = known && preview::migrate::done(c);
            for (key, level, b, _) in c.inventory() {
                let p = c.is_protected(key);
                add(store_kind(level, p), b, store_clearable(level, p, c.is_unreachable(key), legacy, false));
            }
            // the store by image ID: small previews and offline copies; those of photos whose original is not
            // reachable are the only view they have and stay
            for (id, kind, b, unreachable) in c.store().inventory() {
                match store_entry_kind(c, id, kind) {
                    Kind::SmallPreviews => add(Kind::SmallPreviews, b, known && !unreachable),
                    _ => add(Kind::OfflineCopies, b, known && !unreachable),
                }
            }
        }
        None => add(Kind::SmallPreviews, shard_bytes(&places.previews), false),
    }
    // the older folders of developments and last views: what the migration has not emptied yet counts as small previews
    {
        let grid: u64 = developed_files(&places.developed).iter().map(|f| f.3).sum();
        let b = grid + crate::cache_limit::folder_bytes(&places.last_view);
        u.bytes[Kind::SmallPreviews.index()] += b;
        // only once the migration is complete (before that the files may still be taken over, and are not emptied)
        if store.is_some_and(|c| c.protection_known() && preview::migrate::done(c)) {
            u.clearable[Kind::SmallPreviews.index()] += b;
            u.not_trimmed += grid;
        }
    }
    ready(Kind::SmallPreviews, &u);
    u.offline_unreachable = store.map_or(0, |c| c.offline_unreachable_bytes() + c.store().offline_unreachable_bytes());
    ready(Kind::OfflineCopies, &u);
    let folder = |p: &Path| crate::cache_limit::folder_bytes(p);
    macro_rules! count_one { ($kind:expr, $bytes:expr, $clear:expr) => {{
        let kind = $kind;
        let b: u64 = $bytes;
        u.bytes[kind.index()] += b;
        if $clear { u.clearable[kind.index()] += b; }
        ready(kind, &u);
    }}; }
    {
        let (bases, merges) = (places.foveon.as_deref().map_or(0, folder), folder(&places.merges));
        u.bytes[Kind::Intermediates.index()] += bases + merges;
        u.clearable[Kind::Intermediates.index()] += bases + if places.merges_clearable { merges } else { 0 };
        ready(Kind::Intermediates, &u);
    }
    count_one!(Kind::ApplePhotos, folder(&places.apple), true);
    count_one!(Kind::Other, places.other.iter().map(|p| folder(p)).sum(), false);
    count_one!(Kind::Modules, folder(&places.modules), false);
    count_one!(Kind::Logs, places.logs.as_deref().map_or(0, folder), false);
    count_one!(Kind::Backups, places.backups.iter().map(|p| crate::backup::list(p).iter().map(|f| std::fs::metadata(f).map_or(0, |m| m.len())).sum::<u64>()).sum(), false);
    count_one!(Kind::Library, std::fs::metadata(places.data.join("library.sqlite")).map_or(0, |m| m.len()) + folder(&places.data.join("journal")), false);
    u.free = crate::free(&places.previews);
    u.volume = crate::volume_size(&places.previews);
    u
}

/// Bytes of the key folders of a preview store (without `developed-grid` and other folders).
fn shard_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().filter(|e| e.file_name().to_str().is_some_and(|n| n.len() == 2 && n.bytes().all(|b| b.is_ascii_hexdigit()))).map(|e| crate::cache_limit::folder_bytes(&e.path())).sum())
        .unwrap_or(0)
}

/// Empty a kind of the preview store (small previews, offline copies): removes the entries [`store_clearable`] allows,
/// through the store (file and inventory). Small previews also take the leftovers of the older folders of developments
/// and last views. Offline copies of photos that are not reachable go only with `with_unreachable`. Returns the bytes
/// freed. Other kinds: 0 (their owners empty them).
pub fn clear_previews(store: &preview::Cache, places: &Places, k: Kind, with_unreachable: bool) -> u64 {
    if !matches!(k, Kind::SmallPreviews | Kind::OfflineCopies) || !preview::store_cleanup_allowed() {
        return 0;
    }
    let known = store.protection_known();
    // the older folders: only when the migration has taken over what it wants (as [`preview::Cache::clear_unprotected`])
    let legacy = known && preview::migrate::done(store);
    let roots = Roots::new(&[store.folder()]);
    let mut freed = 0;
    for (key, level, b, _) in store.inventory() {
        let p = store.is_protected(key);
        if store_kind(level, p) == k && store_clearable(level, p, store.is_unreachable(key), legacy, with_unreachable) && roots.allows(&store.path(key, level)) {
            store.remove(key, level);
            freed += b;
        }
    }
    for (id, kind, b, unreachable) in store.store().inventory() {
        let kind_of = store_entry_kind(store, id, kind);
        if kind_of != k || !known || !roots.allows(&store.store().path(id, kind)) { continue; }
        if with_unreachable && k == Kind::OfflineCopies {
            store.store().remove(id, kind);
            freed += b;
        } else if !unreachable && store.store().remove_if_reachable(id, kind) {
            freed += b;
        }
    }
    if k == Kind::SmallPreviews && legacy {
        freed += clear_old_preview_folders(places);
    }
    freed
}

/// Remove what the older folders of developments and last views still hold (the migration empties them; this takes
/// what it has not): the developed previews (not the state files of other modules) and the last views.
fn clear_old_preview_folders(places: &Places) -> u64 {
    let roots = Roots::new(&[places.developed.as_path()]);
    let mut freed = 0;
    for (path, file, level, bytes) in developed_files(&places.developed) {
        if roots.allows(&path) && std::fs::remove_file(&path).is_ok() {
            preview::forget_developed(file, level);
            freed += bytes;
        }
    }
    freed + clear_folder(&places.last_view)
}

/// Empty a folder kind: every regular file inside `dir` (also in subfolders) goes; links are never followed or
/// removed, nothing outside `dir`, the folder itself stays. Returns the bytes freed.
pub fn clear_folder(dir: &Path) -> u64 {
    if !preview::store_cleanup_allowed() {
        return 0;
    }
    let roots = Roots::new(&[dir]);
    if roots.is_empty() {
        return 0;
    }
    let mut freed = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() && roots.allows(&p) {
                let b = e.metadata().map_or(0, |m| m.len());
                if std::fs::remove_file(&p).is_ok() {
                    freed += b;
                }
            }
        }
    }
    freed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    fn tmp(name: &str) -> PathBuf {
        let d = PathBuf::from("/private/tmp").join(format!("graineo-storage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(&d).unwrap()
    }

    fn file(p: &Path, bytes: usize) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![7u8; bytes]).unwrap();
    }

    /// A test installation: preview store with small and offline previews, leftovers of the older folders, every
    /// folder kind, a library, a backup and an original next to it.
    fn setup(name: &str) -> (PathBuf, Places, preview::Cache) {
        let root = tmp(name);
        let previews = root.join("cache/previews");
        // keys 1, 2 on this Mac; 3 on another drive (protected)
        file(&preview::file_in(&previews, 1, 512), 100);
        file(&preview::file_in(&previews, 2, 512), 100);
        file(&preview::file_in(&previews, 2, 2560), 1000);
        file(&preview::file_in(&previews, 3, 512), 100);
        file(&preview::file_in(&previews, 3, 2560), 2000);
        let store = preview::Cache::open(&previews);
        store.set_protection(HashSet::from([3]), HashSet::new());
        // the migration of the older folders is complete
        file(&previews.join("previews-by-image-id"), 0);
        assert!(preview::migrate::done(&store));
        let places = Places {
            developed: previews.join("developed-grid"),
            last_view: previews.join("developed"),
            foveon: Some(root.join("cache/spp")),
            merges: root.join("cache/merged"),
            merges_clearable: true,
            apple: root.join("cache/apple-photos-originals"),
            other: vec![previews.join("fingerprints"), root.join("cache/faces")],
            modules: root.join("data/modules"),
            logs: Some(root.join("data/logs")),
            backups: vec![root.join("data/backups")],
            data: root.join("data"),
            previews,
        };
        file(&places.developed.join("5-512.jpg"), 30);
        file(&places.developed.join("check-1.txt"), 8);
        file(&places.foveon.as_ref().unwrap().join("a.sppc"), 300);
        file(&places.merges.join("m/x.bin"), 400);
        file(&places.apple.join("IMG_1.HEIC"), 500);
        file(&places.other[0].join("f.bin"), 10);
        file(&places.modules.join("clip/model.onnx"), 600);
        file(&places.logs.as_ref().unwrap().join("trace.log"), 20);
        file(&root.join("data/library.sqlite"), 50);
        file(&root.join("photos/DSC_0001.RAF"), 70);
        (root, places, store)
    }

    #[test]
    fn last_views_move_count_and_trim_safely() {
        let (root, places, store) = setup("last-views");
        let old = root.join("data/previews/developed");
        file(&old.join("1.jpg"), 100);
        file(&old.join("2.jpg"), 200);
        file(&old.join("3.jpg"), 300);
        file(&places.last_view.join("3.jpg"), 20);
        assert_eq!(preview::move_last_views(&old, &places.last_view).unwrap(), 2);
        assert_eq!(std::fs::metadata(old.join("3.jpg")).unwrap().len(), 300, "a collision must not lose the old file");
        // the last views count as small previews (320 bytes more than the 1330 of the setup: the moved ones and the one already there)
        let usage = count(&places, Some(&store));
        assert_eq!(usage.of(Kind::SmallPreviews), 1330 + 320);
        assert_eq!(usage.clearable_of(Kind::SmallPreviews), 1230 + 320);
        for (name, age) in [("1.jpg", 1), ("2.jpg", 2), ("3.jpg", 3)] {
            let f = std::fs::OpenOptions::new().write(true).open(places.last_view.join(name)).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(age)).unwrap();
        }
        let candidates = crate::cache_limit::scan_bases(&places.last_view, "jpg", std::time::SystemTime::now());
        let plan = crate::cache_limit::plan(candidates, 320, 300, 100);
        assert_eq!(plan.items.first().unwrap().path, places.last_view.join("1.jpg"));
        let roots = Roots::new(&[&places.last_view]);
        assert!(!roots.allows(&root.join("photos/DSC_0001.RAF")));
        let result = crate::cache_limit::execute(&roots, &plan, &|i| std::fs::remove_file(&i.path).is_ok(), &|| true, &|_| {});
        assert_eq!(result.removed, 1);
        assert!(places.last_view.join("2.jpg").exists());
        assert_eq!(clear_folder(&places.last_view), 220);
        assert!(places.developed.join("5-512.jpg").exists(), "clearing a plain folder leaves the others");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn counts_every_kind() {
        let (root, places, store) = setup("count");
        let u = count(&places, Some(&store));
        // small: 3 key previews, the large one of the photo on this Mac (a leftover) and the developed grid preview
        assert_eq!(u.of(Kind::SmallPreviews), 300 + 1000 + 30);
        assert_eq!(u.clearable_of(Kind::SmallPreviews), 200 + 1000 + 30, "the small preview of the photo on another drive stays");
        assert_eq!(u.of(Kind::OfflineCopies), 2000);
        assert_eq!(u.clearable_of(Kind::OfflineCopies), 2000);
        assert_eq!(u.of(Kind::Intermediates), 300 + 400);
        assert_eq!(u.of(Kind::ApplePhotos), 500);
        assert_eq!(u.of(Kind::Other), 10);
        assert_eq!(u.of(Kind::Modules), 600);
        assert_eq!(u.of(Kind::Logs), 20);
        assert_eq!(u.of(Kind::Library), 50);
        assert_eq!(u.total(), 1330 + 2000 + 700 + 500 + 10 + 600 + 20 + 50, "the sum counts every file of the kinds once");
        // the limit counts what it can trim: previews of photos on this Mac (not the older developed grid previews, it
        // cannot remove those), bases, merges
        assert_eq!(u.not_trimmed, 30);
        assert_eq!(u.limited(), 1230 - 30 + 300 + 400);
        assert!(u.free.is_some() && u.volume.is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What the slideshow stored for photos on this Mac is ordinary cache: it counts under the small previews and
    /// towards the cache limit, and goes with "Leeren" of the small previews. Only the large files of photos on other
    /// drives are offline copies.
    #[test]
    fn slideshow_renders_count_as_small_previews_not_as_offline_copies() {
        let (root, places, store) = setup("local-offline");
        let tiny = image::RgbImage::from_pixel(8, 8, image::Rgb([1, 2, 3]));
        let by_id = store.store();
        let mark = preview::store::Mark::camera(None);
        by_id.write(7, preview::store::Kind::Offline, &tiny, &mark, preview::store::Space::Keep); // photo on this Mac
        by_id.write(8, preview::store::Kind::Offline, &tiny, &mark, preview::store::Space::Keep); // photo on a NAS
        by_id.set_protection(HashSet::new(), HashMap::new());
        by_id.set_local_images([7].into_iter().collect());
        let size = by_id.path(7, preview::store::Kind::Offline).metadata().unwrap().len();
        let u = count(&places, Some(&store));
        assert_eq!(u.of(Kind::SmallPreviews), 1330 + size, "the render of photo 7 is under the small previews");
        assert_eq!(u.of(Kind::OfflineCopies), 2000 + size, "photo 8 stays an offline copy");
        assert_eq!(u.limited(), 1230 - 30 + size + 700, "and counts towards the cache limit");
        assert_eq!(u.total(), 1330 + 2000 + 2 * size + 700 + 500 + 10 + 600 + 20 + 50, "nothing is counted twice or not at all");
        // emptying the offline copies leaves the render of the photo on this Mac; emptying the small previews takes it
        assert_eq!(clear_previews(&store, &places, Kind::OfflineCopies, false), 2000 + size);
        assert!(by_id.path(7, preview::store::Kind::Offline).exists() && !by_id.path(8, preview::store::Kind::Offline).exists());
        assert_eq!(clear_previews(&store, &places, Kind::SmallPreviews, false), 200 + 1000 + 30 + size);
        assert!(!by_id.path(7, preview::store::Kind::Offline).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The older folders are emptied only once the migration has taken over what it wants.
    #[test]
    fn older_folders_stay_while_the_migration_is_running() {
        let (root, places, store) = setup("migrating");
        std::fs::remove_file(places.previews.join("previews-by-image-id")).unwrap();
        assert!(!preview::migrate::done(&store));
        let u = count(&places, Some(&store));
        assert_eq!(u.of(Kind::SmallPreviews), 300 + 1000 + 30, "still counted");
        assert_eq!((u.clearable_of(Kind::SmallPreviews), u.not_trimmed), (0, 0), "but not offered for emptying");
        assert_eq!(clear_previews(&store, &places, Kind::SmallPreviews, false), 0);
        assert!(places.developed.join("5-512.jpg").exists() && preview::file_in(&places.previews, 2, 2560).exists());
        // complete: emptied
        file(&places.previews.join("previews-by-image-id"), 0);
        assert_eq!(clear_previews(&store, &places, Kind::SmallPreviews, false), 200 + 1000 + 30);
        assert!(!places.developed.join("5-512.jpg").exists() && !preview::file_in(&places.previews, 2, 2560).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn merges_of_another_library_do_not_count_as_clearable() {
        let (root, mut places, store) = setup("merges-other");
        places.merges_clearable = false;
        let u = count(&places, Some(&store));
        assert_eq!((u.of(Kind::Intermediates), u.clearable_of(Kind::Intermediates)), (700, 300));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn emptying_touches_only_its_kind_never_library_backups_or_originals() {
        let (root, places, store) = setup("clear");
        let keep = [root.join("data/library.sqlite"), root.join("photos/DSC_0001.RAF"), places.modules.join("clip/model.onnx"), places.developed.join("check-1.txt")];
        // the leftovers of the older folders go with the small previews; the state files of other modules stay
        assert_eq!(clear_previews(&store, &places, Kind::SmallPreviews, false), 200 + 1000 + 30);
        assert!(!preview::file_in(&places.previews, 2, 2560).exists());
        assert!(!places.developed.join("5-512.jpg").exists());
        assert!(preview::file_in(&places.previews, 3, 2560).exists(), "offline copy stays");
        assert!(preview::file_in(&places.previews, 3, 512).exists(), "small preview of the photo on another drive stays");
        assert_eq!(clear_previews(&store, &places, Kind::OfflineCopies, false), 2000);
        assert!(!preview::file_in(&places.previews, 3, 2560).exists());
        // other kinds are not emptied by the store
        assert_eq!(clear_previews(&store, &places, Kind::Backups, false), 0);
        assert_eq!(clear_folder(&places.apple), 500);
        assert!(places.apple.is_dir());
        let u = count(&places, Some(&store));
        assert_eq!((u.of(Kind::SmallPreviews), u.of(Kind::OfflineCopies), u.of(Kind::ApplePhotos)), (100, 0, 0));
        for p in keep {
            assert!(p.exists(), "{} must stay", p.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Offline copies of photos that are not reachable go only when the confirmation says so.
    #[test]
    fn offline_copies_of_unreachable_photos_go_only_with_the_checkbox() {
        let (root, places, store) = setup("unreachable");
        // photo 3 (legacy key folder) and image 7 (store by image ID) are on a drive that is away
        store.set_protection(HashSet::from([3]), HashSet::from([3]));
        let tiny = image::RgbImage::from_pixel(8, 8, image::Rgb([1, 2, 3]));
        let by_id = store.store();
        by_id.write(7, preview::store::Kind::Small, &tiny, &preview::store::Mark::camera(None), preview::store::Space::Keep);
        by_id.write(7, preview::store::Kind::Offline, &tiny, &preview::store::Mark::camera(None), preview::store::Space::Keep);
        by_id.write(8, preview::store::Kind::Offline, &tiny, &preview::store::Mark::camera(None), preview::store::Space::Keep);
        by_id.set_protection([7].into_iter().collect(), HashMap::new());
        let size = by_id.path(8, preview::store::Kind::Offline).metadata().unwrap().len();
        let u = count(&places, Some(&store));
        assert_eq!((u.of(Kind::OfflineCopies), u.clearable_of(Kind::OfflineCopies)), (2000 + 2 * size, size), "only photo 8 is clearable");
        // without the checkbox: the copies of unreachable photos stay, the reachable one (8) goes
        assert_eq!(clear_previews(&store, &places, Kind::OfflineCopies, false), size);
        assert!(preview::file_in(&places.previews, 3, 2560).exists());
        assert!(by_id.path(7, preview::store::Kind::Offline).exists() && !by_id.path(8, preview::store::Kind::Offline).exists());
        assert!(by_id.path(7, preview::store::Kind::Small).exists(), "the small preview of an unreachable photo stays in any case");
        // with the checkbox: those too, but never their small previews
        assert!(clear_previews(&store, &places, Kind::OfflineCopies, true) > 2000);
        assert!(!preview::file_in(&places.previews, 3, 2560).exists());
        assert!(!by_id.path(7, preview::store::Kind::Offline).exists());
        assert!(preview::file_in(&places.previews, 3, 512).exists() && by_id.path(7, preview::store::Kind::Small).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_of_the_store_goes_before_the_protection_is_known() {
        let root = tmp("unknown");
        let previews = root.join("previews");
        file(&preview::file_in(&previews, 9, 2560), 100);
        let store = preview::Cache::open(&previews);
        let places = Places { previews: previews.clone(), ..Places::default() };
        assert_eq!(clear_previews(&store, &places, Kind::SmallPreviews, false), 0);
        assert_eq!(clear_previews(&store, &places, Kind::OfflineCopies, true), 0);
        assert!(preview::file_in(&previews, 9, 2560).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn emptying_a_folder_never_follows_links_or_leaves_it() {
        let root = tmp("links");
        let dir = root.join("apple");
        let outside = root.join("outside/original.HEIC");
        file(&dir.join("a.HEIC"), 10);
        file(&outside, 10);
        std::os::unix::fs::symlink(&outside, dir.join("link.HEIC")).unwrap();
        std::os::unix::fs::symlink(outside.parent().unwrap(), dir.join("folder")).unwrap();
        assert_eq!(clear_folder(&dir), 10);
        assert!(outside.exists());
        assert!(std::fs::symlink_metadata(dir.join("link.HEIC")).is_ok());
        // a shallow folder is refused as a whole
        assert_eq!(clear_folder(Path::new("/private")), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn every_kind_is_listed_once() {
        let mut seen = HashSet::new();
        for s in KINDS {
            assert!(seen.insert(s.kind));
            assert_eq!(s.kind.spec().name, s.name);
        }
        // never emptied here
        assert_eq!(Kind::from_id("offline"), Some(Kind::OfflineCopies));
        for k in [Kind::Backups, Kind::Modules, Kind::Library, Kind::Other] {
            assert_eq!(k.spec().clear, Clear::No);
        }
        assert_eq!(Kind::OfflineCopies.spec().clear, Clear::Ask);
        // the rows that no longer exist have no id
        for id in ["large", "developed", "foveon", "merges"] {
            assert_eq!(Kind::from_id(id), None, "{id}");
        }
    }
}
