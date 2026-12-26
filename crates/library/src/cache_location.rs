//! The chosen place of the cache (previews, offline copies, stored Sigma bases, merges, faces, working copies): the
//! folder `graineo Cache` with its identity file, checking a place before it is taken, switching to it, and the
//! watcher that notices when the place is not there. The one owner of the path is `sysdirs::cache_root`; this module
//! decides what may become that place and keeps its state (`Ready`/`Missing`) up to date without ever blocking the
//! interface (the probe of a hanging network drive runs in a helper thread with a deadline).
//!
//! The setting `cacheLocation` in `settings.json` holds the folder the user picked (the parent); the cache lives in
//! `<parent>/graineo Cache`. Without it the standard place applies. Existing data are not moved (step 3).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysdirs::cache_root::{self, CacheState};

/// Name of the folder inside the picked one.
pub const FOLDER: &str = "graineo Cache";
/// Identity file in it; the app uses, empties and deletes only a folder that has one.
pub const ID_FILE: &str = "graineo-cache.json";
/// Settings key: the picked parent folder.
pub const SETTING: &str = "cacheLocation";
/// Settings key: the place used before, while it may still hold data.
pub const SETTING_PREVIOUS: &str = "cacheLocationPrevious";
/// By-ID parts of a cache: they show the pictures of one library only.
pub const ID_PARTS: [&str; 4] = ["images", "developed-grid", "developed", "fingerprints"];

/// The identity file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub format: u32,
    pub app: String,
    #[serde(rename = "libraryId")]
    pub library_id: String,
    pub created: String,
}

impl Marker {
    fn new(library_id: &str) -> Marker {
        Marker { format: 1, app: sysdirs::APP.to_string(), library_id: library_id.to_string(), created: rfc3339(now_secs()) }
    }
}

/// What kind of drive a place is on (only the warning line depends on it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeKind {
    Internal,
    Removable,
    Network,
}

/// Why a picked folder cannot become the place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetError {
    /// does not exist or is not a folder
    Missing,
    /// a probe file could not be written
    NotWritable,
    /// file system FAT32: files over 4 GB (bases, panoramas) do not fit
    Fat32,
    /// `graineo Cache` exists there without an identity file: not ours
    Foreign,
    /// the folder is the cache in use, lies inside it or contains it (also under another path)
    Inside,
    /// the folder lies inside a folder of the library: the previews would be taken in as photos
    InLibrary,
}

/// A picked folder that can become the place.
#[derive(Clone, Debug)]
pub struct TargetInfo {
    /// the cache folder to be used (`<parent>/graineo Cache`)
    pub folder: PathBuf,
    /// free space on its drive (bytes)
    pub free: Option<u64>,
    pub kind: VolumeKind,
    /// an own cache folder exists already (picked again, or copied by hand)
    pub existing: bool,
    /// it carries the identity of another library: the by-ID parts do not fit this one
    pub other_library: bool,
}

/// File system name of the drive holding `p` (`None`: unknown).
pub type FsName = dyn Fn(&Path) -> Option<String>;

/// The cache folder inside a picked parent.
pub fn folder_in(parent: &Path) -> PathBuf {
    parent.join(FOLDER)
}

/// The marker of a cache folder, if it has a valid one.
pub fn read_marker(folder: &Path) -> Option<Marker> {
    let text = std::fs::read_to_string(folder.join(ID_FILE)).ok()?;
    let m: Marker = serde_json::from_str(&text).ok()?;
    (m.app == sysdirs::APP && m.format >= 1).then_some(m)
}


// ───────────────────────────────────────────── same folder under another path

/// Identity of a folder on its drive (device and inode, on Windows volume serial and file index): the same folder
/// reached by another path (link, case, mapped drive) has the same one.
#[cfg(unix)]
fn dir_id(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

#[cfg(windows)]
fn dir_id(p: &Path) -> Option<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    // FILE_FLAG_BACKUP_SEMANTICS: lets a folder be opened
    let f = std::fs::OpenOptions::new().read(true).custom_flags(0x0200_0000).open(p).ok()?;
    // SAFETY: a valid handle and a zeroed output structure
    let mut i: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut i) } == 0 {
        return None;
    }
    Some((i.dwVolumeSerialNumber as u64, ((i.nFileIndexHigh as u64) << 32) | i.nFileIndexLow as u64))
}

#[cfg(target_family = "wasm")]
fn dir_id(_p: &Path) -> Option<(u64, u64)> {
    None
}

/// The path with links resolved as far as it exists (the rest appended as it is), on Windows lower case.
fn resolved(p: &Path) -> PathBuf {
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = p.to_path_buf();
    let base = loop {
        if let Ok(c) = std::fs::canonicalize(&cur) {
            break c;
        }
        match (cur.file_name().map(|n| n.to_os_string()), cur.parent().map(Path::to_path_buf)) {
            (Some(n), Some(par)) if !par.as_os_str().is_empty() => {
                rest.push(n);
                cur = par;
            }
            _ => break p.to_path_buf(),
        }
    };
    let mut out = base;
    for n in rest.into_iter().rev() {
        out.push(n);
    }
    if cfg!(windows) { PathBuf::from(out.to_string_lossy().to_lowercase()) } else { out }
}

/// Does `outer` contain `inner` (or are they the same folder), also when they are reached by different paths?
pub fn contains(outer: &Path, inner: &Path) -> bool {
    let (o, i) = (resolved(outer), resolved(inner));
    if i.starts_with(&o) {
        return true;
    }
    match dir_id(&o) {
        Some(id) => i.ancestors().any(|a| dir_id(a) == Some(id)),
        None => false,
    }
}

/// The same folder, one inside the other, or the other way round.
pub fn overlaps(a: &Path, b: &Path) -> bool {
    contains(a, b) || contains(b, a)
}

/// Is this folder the cache in use now, does it contain it, or lie inside it (the chosen place or one of the folders
/// of the kinds)? Such a folder is never deleted and never taken as a target.
pub fn in_use(p: &Path) -> bool {
    if let Some(c) = cache_root::chosen_place() {
        if overlaps(p, &c) {
            return true;
        }
    }
    cache_root::AREAS.iter().filter_map(|a| cache_root::try_dir(*a)).any(|d| overlaps(p, &d))
}

/// A picked parent must not be the cache in use, inside it, or contain its folders; and it must not lie in a folder
/// of the library (`roots`): its previews would be read in as photos.
pub fn check_position(parent: &Path, roots: &[PathBuf]) -> Result<(), TargetError> {
    if in_use(&folder_in(parent)) || in_use(parent) {
        return Err(TargetError::Inside);
    }
    if roots.iter().any(|r| contains(r, parent)) {
        return Err(TargetError::InLibrary);
    }
    Ok(())
}

/// Is this a FAT32 (or FAT16) file system name?
pub fn is_fat32(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "msdos" | "vfat" | "fat" | "fat32" | "fat16")
}

/// Checks a picked folder (call from a background thread: it touches the drive). `library_id` is this library's
/// identity ([`crate::library_uid`]), `roots` the folders of the library.
pub fn check_target(parent: &Path, library_id: &str, roots: &[PathBuf]) -> Result<TargetInfo, TargetError> {
    check_target_with(parent, library_id, roots, &fs_name)
}

/// [`check_target`] with the file system name given (tests).
pub fn check_target_with(parent: &Path, library_id: &str, roots: &[PathBuf], fs: &FsName) -> Result<TargetInfo, TargetError> {
    if !parent.is_dir() {
        return Err(TargetError::Missing);
    }
    check_position(parent, roots)?;
    let folder = folder_in(parent);
    let probe = parent.join(format!(".graineo-probe-{}", std::process::id()));
    if std::fs::write(&probe, b"x").and_then(|_| std::fs::remove_file(&probe)).is_err() {
        let _ = std::fs::remove_file(&probe);
        return Err(TargetError::NotWritable);
    }
    if fs(parent).is_some_and(|n| is_fat32(&n)) {
        return Err(TargetError::Fat32);
    }
    let existing = folder.exists();
    let marker = read_marker(&folder);
    if existing && marker.is_none() {
        return Err(TargetError::Foreign);
    }
    Ok(TargetInfo {
        free: crate::free(parent),
        kind: volume_kind(parent),
        existing,
        other_library: marker.as_ref().is_some_and(|m| m.library_id != library_id),
        folder,
    })
}

/// Makes the cache folder with its identity file (and takes the place of another library: its by-ID parts are
/// deleted – the app's own cache, after the user's confirmation – and the identity is rewritten). Returns the folder.
pub fn adopt(parent: &Path, library_id: &str, take_over: bool) -> Result<PathBuf, String> {
    let folder = folder_in(parent);
    let marker = read_marker(&folder);
    if folder.exists() && marker.is_none() {
        return Err("Ordner wird schon benutzt".into());
    }
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let other = marker.as_ref().is_some_and(|m| m.library_id != library_id);
    if other {
        if !take_over {
            return Err("Enthält Vorschauen einer anderen Bibliothek".into());
        }
        for part in ID_PARTS {
            for base in [folder.clone(), folder.join(crate::PREVIEW_FOLDER)] {
                let p = base.join(part);
                if p.exists() {
                    std::fs::remove_dir_all(&p).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    if marker.is_none() || other {
        let m = Marker::new(library_id);
        let text = serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?;
        // atomic: a crash must not leave a folder with a half identity (it would never be usable again)
        crate::files::write_atomic(&folder.join(ID_FILE), text.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(folder)
}

/// The picked parent from `settings.json` (raw read, before the library is open).
pub fn chosen_parent() -> Option<PathBuf> {
    let text = std::fs::read_to_string(crate::settings::path()).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get(SETTING)?.as_str().filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// Is a picked place acceptable in this run? A run with its own data folder (tests) takes only places below it, or
/// below a drive named in `GRAINEO_CACHE_LOCATION_ALLOW` (comma separated names under `/Volumes`), so a test never
/// touches a real drive. The name `*` allows every parent (a test app with its own data folder, where a chosen place
/// only ever gets the sub folder "graineo Cache").
pub fn allowed_in_run(parent: &Path) -> bool {
    let Some(data) = std::env::var_os("GRAINEO_DATA_DIR").map(PathBuf::from) else { return true };
    if parent.starts_with(&data) {
        return true;
    }
    let allow = std::env::var("GRAINEO_CACHE_LOCATION_ALLOW").unwrap_or_default();
    allow.split(',').map(str::trim).filter(|n| !n.is_empty()).any(|n| n == "*" || parent.starts_with(Path::new("/Volumes").join(n)))
}

/// At the start, before the library opens: reads `cacheLocation`, probes the place and hands it to `cache_root`. A
/// missing place starts as `Missing`: the program runs without cache and writes nothing there. The browser build
/// never has a chosen place.
pub fn init_from_settings() {
    if cfg!(target_family = "wasm") {
        return;
    }
    let Some(parent) = chosen_parent() else { return };
    if !allowed_in_run(&parent) {
        eprintln!("cache-location: ignored in test run");
        return;
    }
    let folder = folder_in(&parent);
    cache_root::init(Some(folder.clone()));
    if !probe_with_deadline(&folder) {
        cache_root::set_state(CacheState::Missing);
    }
}

/// Switches to a place picked by the user without moving anything (new previews are made there): identity file,
/// setting, `cache_root`. The old place is remembered while it may hold data.
pub fn switch_without_move(parent: &Path, library_id: &str, take_over: bool) -> Result<(), String> {
    if crate::cache_move::active() {
        return Err("Es läuft ein Umzug".into());
    }
    if in_use(&folder_in(parent)) || in_use(parent) {
        return Err("Ordner liegt im Zwischenspeicher".into());
    }
    let folder = adopt(parent, library_id, take_over)?;
    remember_previous();
    crate::settings::set_checked(SETTING, serde_json::Value::String(parent.to_string_lossy().to_string()))?;
    cache_root::switch(Some(folder));
    poke();
    Ok(())
}

/// Back to the standard place (also without moving).
pub fn switch_to_standard() -> Result<(), String> {
    if crate::cache_move::active() {
        return Err("Es läuft ein Umzug".into());
    }
    remember_previous();
    crate::settings::set_checked(SETTING, serde_json::Value::Null)?;
    cache_root::switch(None);
    poke();
    Ok(())
}

fn remember_previous() {
    let old = cache_root::root();
    let had = cache_root::is_custom() || old.exists();
    if had {
        crate::settings::set(SETTING_PREVIOUS, serde_json::Value::String(old.to_string_lossy().to_string()));
    }
}

/// The same folder, also reached by another path.
pub fn same_dir(a: &Path, b: &Path) -> bool {
    contains(a, b) && contains(b, a)
}

/// The place used before, if it is not the current one and may hold data. A place of another library is not offered
/// (it is never deleted).
pub fn previous_place() -> Option<PathBuf> {
    let text = std::fs::read_to_string(crate::settings::path()).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let p = PathBuf::from(v.get(SETTING_PREVIOUS)?.as_str().filter(|s| !s.is_empty())?);
    (p.exists() && !same_dir(&p, &cache_root::root()) && !foreign(&p)).then_some(p)
}

/// Does the place carry the identity of another library than the open one (once that is known)?
fn foreign(folder: &Path) -> bool {
    let id = LIBRARY_ID.lock().unwrap_or_else(|e| e.into_inner()).clone();
    matches!((read_marker(folder), id), (Some(m), Some(id)) if m.library_id != id)
}

/// Notes a place as the previous one (it may still hold data).
pub fn set_previous(p: &Path) {
    crate::settings::set(SETTING_PREVIOUS, serde_json::Value::String(p.to_string_lossy().to_string()));
}

/// Deletes the previous place's cache (a function of the app after the user's confirmation): see [`remove_place`].
/// Returns the bytes freed (counted before).
pub fn delete_previous() -> Result<u64, String> {
    let Some(old) = previous_place() else { return Ok(0) };
    let bytes = remove_place(&old)?;
    crate::settings::set(SETTING_PREVIOUS, serde_json::Value::Null);
    Ok(bytes)
}

/// What a deletion of a place takes: the folders that can be made again from the originals (stored Sigma bases, face
/// images, working copies from Apple Photos). Not taken: the previews by image ID (small previews and offline copies
/// of photos that are not reachable now cannot be made again) and the merges (their sources may be missing); the
/// normal emptying protects the same contents, and a place does not know which of them are unreachable.
const REMOVABLE: [&str; 4] = ["spp", "faces", "apple-photos-originals", "cache/spp"];

/// The folders [`remove_place`] would delete.
pub fn removable(old: &Path) -> Vec<PathBuf> {
    REMOVABLE.iter().map(|n| old.join(n)).filter(|p| p.is_dir()).collect()
}

/// Bytes [`remove_place`] would free.
pub fn removable_bytes(old: &Path) -> u64 {
    removable(old).iter().map(|p| dir_size(p)).sum()
}

/// Deletes the recomputable folders of the cache at `old` for good (see [`REMOVABLE`]); a folder with an identity
/// file goes as a whole (identity last) once nothing else is left in it. Never the cache in use, a part of it or a
/// folder that contains it (checked here, right before deleting, with canonical paths and folder identity), never a
/// folder of another library. Returns the bytes freed.
pub fn remove_place(old: &Path) -> Result<u64, String> {
    let marker = read_marker(old);
    if marker.is_some() && foreign(old) {
        return Err("Gehört zu einer anderen Bibliothek".into());
    }
    let mut bytes = 0;
    for p in removable(old) {
        if in_use(&p) {
            return Err("Der Zwischenspeicher ist in Gebrauch".into());
        }
        bytes += dir_size(&p);
        std::fs::remove_dir_all(&p).map_err(|e| e.to_string())?;
    }
    if marker.is_some() && !in_use(old) {
        // everything of the identity folder gone: the identity file is the last to go
        let left: Vec<_> = std::fs::read_dir(old).map(|rd| rd.flatten().map(|e| e.file_name()).filter(|n| *n != ID_FILE).collect()).unwrap_or_default();
        if left.is_empty() {
            let _ = std::fs::remove_file(old.join(ID_FILE));
            let _ = std::fs::remove_dir(old);
        }
    }
    Ok(bytes)
}

/// Deletes a folder with an identity file: everything else first, the identity file last (a deletion that is cut
/// short leaves a folder that is still recognised as ours), then the folder.
pub fn remove_identity_folder(folder: &Path) {
    for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if e.file_name() == ID_FILE {
            continue;
        }
        let p = e.path();
        let _ = if e.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
    }
    let _ = std::fs::remove_file(folder.join(ID_FILE));
    let _ = std::fs::remove_dir(folder);
}

/// Size of everything below a folder.
pub fn dir_size(p: &Path) -> u64 {
    let mut sum = 0;
    for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => sum += dir_size(&e.path()),
            Ok(_) => sum += e.metadata().map_or(0, |m| m.len()),
            Err(_) => {}
        }
    }
    sum
}

// ───────────────────────────────────────────── the watcher

/// 0 = look at the drive, 1 = pretend it is gone, 2 = pretend it is there (test hook)
static FORCE: AtomicU8 = AtomicU8::new(0);
/// extra time every probe takes (test hook: a hanging network drive)
static SLOW_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WAKE: (std::sync::Mutex<bool>, std::sync::Condvar) = (std::sync::Mutex::new(false), std::sync::Condvar::new());
static STARTED: std::sync::Once = std::sync::Once::new();

/// Test hook: the place counts as gone (`Some(true)`), as there (`Some(false)`), or is looked at (`None`).
pub fn force_gone(v: Option<bool>) {
    FORCE.store(match v { None => 0, Some(true) => 1, Some(false) => 2 }, Ordering::SeqCst);
    poke();
}

/// Test hook: every probe takes this long more.
pub fn slow_probe(ms: u64) {
    SLOW_MS.store(ms, Ordering::SeqCst);
}

/// Ask the watcher to look now (after a switch, a forced state).
pub fn poke() {
    *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    WAKE.1.notify_all();
}

/// Is the place there? Its drive is connected and the identity file readable.
fn probe(folder: &Path) -> bool {
    let slow = SLOW_MS.load(Ordering::SeqCst);
    if slow > 0 {
        std::thread::sleep(Duration::from_millis(slow));
    }
    match FORCE.load(Ordering::SeqCst) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    if !crate::relink::volume_present(folder) {
        return false;
    }
    let Some(m) = read_marker(folder) else { return false };
    // another library's cache at the place (a rebuilt library, a copied folder of another one): not used
    let wrong = LIBRARY_ID.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|id| *id != m.library_id);
    MISMATCH.store(wrong, Ordering::SeqCst);
    !wrong
}

/// The identity of the open library, known once it is open (`library_uid`): from then on the cache at a chosen place
/// must carry it, and the watcher looks at once.
pub fn set_library_id(id: &str) {
    *LIBRARY_ID.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.to_string());
    poke();
}

/// The chosen place is not used because its cache belongs to another library.
pub fn library_mismatch() -> bool {
    MISMATCH.load(Ordering::SeqCst) && cache_root::is_custom() && matches!(cache_root::state(), CacheState::Missing)
}

static LIBRARY_ID: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static MISMATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [`probe`] in a helper thread with a two second deadline: a hanging network drive counts as missing.
///
/// At most one probe thread exists at a time: a probe that hangs (a network drive that does not answer) is not
/// followed by another one every 10 s – while it hangs the place counts as missing.
fn probe_with_deadline(folder: &Path) -> bool {
    if PROBING.swap(true, Ordering::SeqCst) {
        return false;
    }
    let (tx, rx) = mpsc::channel();
    let f = folder.to_path_buf();
    sysdirs::thread::background("cache-place-probe", move || {
        let up = probe(&f);
        PROBING.store(false, Ordering::SeqCst);
        let _ = tx.send(up);
    });
    rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

static PROBING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Starts the watcher once: every 10 s and at once after a switch it looks at the chosen place and sets the state
/// of `cache_root` (`Ready`/`Missing`); `repaint` is called on a change. Nothing on the standard place.
pub fn spawn_watch(repaint: impl Fn() + Send + 'static) {
    // the browser's interface module has no place to choose and no threads: a loop that waits cannot run there
    // (`sysdirs::thread::background` is only for work that ends by itself)
    if !sysdirs::thread::AVAILABLE {
        return;
    }
    STARTED.call_once(|| {
        sysdirs::thread::background("cache-place-watch", move || {
            let mut seen = cache_root::generation();
            loop {
                {
                    let mut g = WAKE.0.lock().unwrap_or_else(|e| e.into_inner());
                    if !*g {
                        let (g2, _) = WAKE.1.wait_timeout(g, Duration::from_secs(10)).unwrap_or_else(|e| e.into_inner());
                        g = g2;
                    }
                    *g = false;
                }
                if cache_root::is_custom() {
                    let moving = matches!(cache_root::state(), CacheState::Moving { .. });
                    if !moving {
                        let up = probe_with_deadline(&cache_root::root());
                        cache_root::set_state_unless_moving(if up { CacheState::Ready } else { CacheState::Missing });
                    }
                }
                let now = cache_root::generation();
                if now != seen {
                    seen = now;
                    repaint();
                }
            }
        });
    });
}

/// Name of the drive holding a place, for the message ("CACHETEST", "D:", the folder name).
pub fn drive_name(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix("/Volumes/") {
        return rest.split('/').next().unwrap_or(rest).to_string();
    }
    let b = s.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return s[..2].to_ascii_uppercase();
    }
    if let Some(rest) = s.strip_prefix("\\\\") {
        return rest.split('\\').take(2).collect::<Vec<_>>().join("\\");
    }
    p.components().rev().find_map(|c| match c {
        std::path::Component::Normal(n) => Some(n.to_string_lossy().to_string()),
        _ => None,
    }).unwrap_or_default()
}

// ───────────────────────────────────────────── drive properties

/// File system name of the drive holding the existing path `p`.
#[cfg(target_os = "macos")]
fn fs_name(p: &Path) -> Option<String> {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid path and buffer
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    // SAFETY: the kernel fills a null-terminated name
    Some(unsafe { std::ffi::CStr::from_ptr(s.f_fstypename.as_ptr()) }.to_string_lossy().to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn fs_name(p: &Path) -> Option<String> {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid path and buffer
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    (s.f_type as u64 == 0x4d44).then(|| "msdos".to_string())
}

#[cfg(windows)]
fn fs_name(p: &Path) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
    let w: Vec<u16> = p.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let mut root = [0u16; 512];
    // SAFETY: null-terminated path, buffers of the given sizes
    unsafe {
        if GetVolumePathNameW(w.as_ptr(), root.as_mut_ptr(), root.len() as u32) == 0 {
            return None;
        }
        let mut name = [0u16; 64];
        if GetVolumeInformationW(root.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), name.as_mut_ptr(), name.len() as u32) == 0 {
            return None;
        }
        let n = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        Some(String::from_utf16_lossy(&name[..n]))
    }
}

#[cfg(target_family = "wasm")]
fn fs_name(_p: &Path) -> Option<String> {
    None
}

/// What kind of drive holds the existing path `p` (call from a background thread).
#[cfg(target_os = "macos")]
pub fn volume_kind(p: &Path) -> VolumeKind {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else { return VolumeKind::Internal };
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid path and buffer
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return VolumeKind::Internal;
    }
    if s.f_flags & libc::MNT_LOCAL as u32 == 0 {
        VolumeKind::Network
    } else if crate::platform::on_startup_volume(p) {
        VolumeKind::Internal
    } else {
        VolumeKind::Removable
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn volume_kind(p: &Path) -> VolumeKind {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else { return VolumeKind::Internal };
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid path and buffer
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return VolumeKind::Internal;
    }
    match s.f_type as u64 {
        0x6969 | 0x517B | 0xFF534D42 | 0xFE534D42 => VolumeKind::Network,
        _ => VolumeKind::Internal,
    }
}

#[cfg(windows)]
pub fn volume_kind(p: &Path) -> VolumeKind {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
    let w: Vec<u16> = p.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let mut root = [0u16; 512];
    // SAFETY: null-terminated path, buffer of the given size
    let t = unsafe {
        if GetVolumePathNameW(w.as_ptr(), root.as_mut_ptr(), root.len() as u32) == 0 {
            return VolumeKind::Internal;
        }
        GetDriveTypeW(root.as_ptr())
    };
    match t {
        4 => VolumeKind::Network,
        2 => VolumeKind::Removable,
        _ => VolumeKind::Internal,
    }
}

#[cfg(target_family = "wasm")]
pub fn volume_kind(_p: &Path) -> VolumeKind {
    VolumeKind::Internal
}

// ───────────────────────────────────────────── time

fn now_secs() -> i64 {
    sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// `2026-12-22T14:03:09Z` from seconds since 1970.
fn rfc3339(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil-from-days (proleptic Gregorian)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("graineo-cloc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const NO_FS: &dyn Fn(&Path) -> Option<String> = &|_| None;

    #[test]
    fn time_is_formatted() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_782_137_589), "2026-06-22T14:13:09Z");
    }

    #[test]
    fn fresh_folder_is_taken_and_gets_an_identity() {
        let d = tmp("fresh");
        let info = check_target_with(&d, "lib-a", &[], NO_FS).unwrap();
        assert!(!info.existing && !info.other_library);
        let folder = adopt(&d, "lib-a", false).unwrap();
        assert_eq!(folder, d.join(FOLDER));
        let m = read_marker(&folder).unwrap();
        assert_eq!((m.format, m.app.as_str(), m.library_id.as_str()), (1, "graineo", "lib-a"));
        // picked again with the same library: fine, nothing changes
        let again = check_target_with(&d, "lib-a", &[], NO_FS).unwrap();
        assert!(again.existing && !again.other_library);
        assert_eq!(adopt(&d, "lib-a", false).unwrap(), folder);
        assert_eq!(read_marker(&folder).unwrap(), m);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn foreign_folder_without_identity_is_refused() {
        let d = tmp("foreign");
        std::fs::create_dir_all(d.join(FOLDER)).unwrap();
        std::fs::write(d.join(FOLDER).join("something"), "x").unwrap();
        assert_eq!(check_target_with(&d, "lib-a", &[], NO_FS).unwrap_err(), TargetError::Foreign);
        assert!(adopt(&d, "lib-a", true).is_err());
        assert!(d.join(FOLDER).join("something").exists() && read_marker(&d.join(FOLDER)).is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn other_library_is_refused_until_taken_over() {
        let d = tmp("other");
        let folder = adopt(&d, "lib-a", false).unwrap();
        std::fs::create_dir_all(folder.join("images")).unwrap();
        std::fs::create_dir_all(folder.join("spp")).unwrap();
        let info = check_target_with(&d, "lib-b", &[], NO_FS).unwrap();
        assert!(info.other_library);
        assert!(adopt(&d, "lib-b", false).is_err());
        assert!(folder.join("images").exists());
        // content-keyed parts stay, the identity is rewritten, the by-ID parts are gone
        adopt(&d, "lib-b", true).unwrap();
        assert!(folder.join("spp").exists() && !folder.join("images").exists());
        assert_eq!(read_marker(&folder).unwrap().library_id, "lib-b");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn fat32_and_missing_folders_are_refused() {
        let d = tmp("fat");
        let fat: &dyn Fn(&Path) -> Option<String> = &|_| Some("msdos".into());
        assert_eq!(check_target_with(&d, "x", &[], fat).unwrap_err(), TargetError::Fat32);
        let exfat: &dyn Fn(&Path) -> Option<String> = &|_| Some("exfat".into());
        assert!(check_target_with(&d, "x", &[], exfat).is_ok());
        assert_eq!(check_target_with(&d.join("nope"), "x", &[], NO_FS).unwrap_err(), TargetError::Missing);
        assert!(is_fat32("vfat") && is_fat32("FAT32") && !is_fat32("NTFS") && !is_fat32("apfs"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn deleting_a_place_takes_only_what_can_be_made_again() {
        // a place with an identity file: the folders that can be made again go; the previews by image ID and the merges
        // stay (they may belong to photos that are not reachable), so does the identity file
        let d = tmp("remove");
        let folder = adopt(&d, "lib", false).unwrap();
        for dir in ["spp", "faces", "apple-photos-originals", crate::PREVIEW_FOLDER, "merge"] {
            std::fs::create_dir_all(folder.join(dir)).unwrap();
            std::fs::write(folder.join(dir).join("f"), vec![1u8; 100]).unwrap();
        }
        assert!(removable_bytes(&folder) >= 300);
        assert!(remove_place(&folder).unwrap() >= 300);
        for gone in ["spp", "faces", "apple-photos-originals"] {
            assert!(!folder.join(gone).exists(), "{gone}");
        }
        for keep in [crate::PREVIEW_FOLDER, "merge", ID_FILE] {
            assert!(folder.join(keep).exists(), "{keep}");
        }
        // nothing else is left in a place that held only such folders: it goes as a whole, the identity file last
        let only = adopt(&d.join("only"), "lib", false).unwrap_or_else(|_| {
            std::fs::create_dir_all(d.join("only")).unwrap();
            adopt(&d.join("only"), "lib", false).unwrap()
        });
        std::fs::create_dir_all(only.join("spp")).unwrap();
        std::fs::write(only.join("spp/f"), "x").unwrap();
        remove_place(&only).unwrap();
        assert!(!only.exists());
        // the standard place (no identity file) loses the same folders, nothing else that lies there
        let std_place = d.join("std");
        for dir in [crate::PREVIEW_FOLDER, "spp", "faces", "cache/merge", "cache/spp"] {
            std::fs::create_dir_all(std_place.join(dir)).unwrap();
            std::fs::write(std_place.join(dir).join("f"), "x").unwrap();
        }
        for keep in ["library.sqlite", "settings.json", "cache-move.json"] {
            std::fs::write(std_place.join(keep), "keep").unwrap();
        }
        std::fs::create_dir_all(std_place.join("journal")).unwrap();
        remove_place(&std_place).unwrap();
        for gone in ["spp", "faces", "cache/spp"] {
            assert!(!std_place.join(gone).exists(), "{gone}");
        }
        for keep in [crate::PREVIEW_FOLDER, "cache/merge", "library.sqlite", "settings.json", "cache-move.json", "journal"] {
            assert!(std_place.join(keep).exists(), "{keep}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_cache_folder_is_never_read_in_as_photos() {
        assert!(crate::reconcile::skip(FOLDER));
        assert!(crate::reconcile::skip("GRAINEO CACHE"));
        assert!(crate::reconcile::skip("graineo Previews.graineopreviews"));
        assert!(!crate::reconcile::skip("2026"));
        assert!(!crate::reconcile::skip("cache"));
    }

    #[test]
    fn the_same_folder_under_another_path_is_found() {
        let d = tmp("same");
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        assert!(same_dir(&d.join("a"), &d.join("a/../a")));
        assert!(contains(&d.join("a"), &d.join("a/b/not-there-yet")));
        assert!(overlaps(&d.join("a/b"), &d.join("a")));
        assert!(!overlaps(&d.join("a"), &d.join("c")));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.join("a"), d.join("link")).unwrap();
            assert!(same_dir(&d.join("link"), &d.join("a")));
            assert!(contains(&d.join("link"), &d.join("a/b")));
            assert!(contains(&d.join("a"), &d.join("link/b/new")));
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn only_one_probe_thread_exists_while_a_probe_hangs() {
        slow_probe(2500);
        let d = tmp("probe");
        let t = sysdirs::clock::Instant::now();
        assert!(!probe_with_deadline(&d), "a probe that hangs counts as missing after the deadline");
        assert!(t.elapsed() >= Duration::from_millis(1900));
        // the first probe still hangs: no second thread, the answer is immediate
        let t = sysdirs::clock::Instant::now();
        assert!(!probe_with_deadline(&d));
        assert!(t.elapsed() < Duration::from_millis(300), "{:?}", t.elapsed());
        assert!(PROBING.load(Ordering::SeqCst));
        slow_probe(0);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn drive_names() {
        assert_eq!(drive_name(Path::new("/Volumes/CACHETEST/graineo Cache")), "CACHETEST");
        assert_eq!(drive_name(Path::new("D:\\graineo Cache")), "D:");
        assert_eq!(drive_name(Path::new("\\\\nas\\fotos\\graineo Cache")), "nas\\fotos");
    }

    #[test]
    fn run_with_own_data_folder_takes_places_below_it_only() {
        // only this test sets the variable in this crate's tests that read it
        let data = tmp("allow");
        // the run's own data folder comes back at the end: the tests after this one must keep it
        let before = std::env::var_os("GRAINEO_DATA_DIR");
        // SAFETY: no other test of this module reads the variable
        unsafe {
            std::env::set_var("GRAINEO_DATA_DIR", &data);
            std::env::set_var("GRAINEO_CACHE_LOCATION_ALLOW", "CACHETEST, OTHER");
        }
        assert!(allowed_in_run(&data.join("elsewhere")));
        assert!(allowed_in_run(Path::new("/Volumes/CACHETEST")));
        assert!(allowed_in_run(Path::new("/Volumes/OTHER/x")));
        assert!(!allowed_in_run(Path::new("/Volumes/REAL")));
        assert!(!allowed_in_run(Path::new("/Users/x/Desktop")));
        unsafe {
            std::env::remove_var("GRAINEO_DATA_DIR");
            std::env::remove_var("GRAINEO_CACHE_LOCATION_ALLOW");
        }
        // `*` allows every parent, without the variable only the data folder
        unsafe {
            std::env::set_var("GRAINEO_DATA_DIR", &data);
            std::env::set_var("GRAINEO_CACHE_LOCATION_ALLOW", "*");
        }
        assert!(allowed_in_run(Path::new("/Users/x/Desktop")));
        unsafe { std::env::remove_var("GRAINEO_CACHE_LOCATION_ALLOW") };
        assert!(!allowed_in_run(Path::new("/Users/x/Desktop")));
        assert!(allowed_in_run(&data.join("a")));
        match before {
            Some(v) => unsafe { std::env::set_var("GRAINEO_DATA_DIR", v) },
            None => unsafe { std::env::remove_var("GRAINEO_DATA_DIR") },
        }
        let _ = std::fs::remove_dir_all(data);
    }
}
