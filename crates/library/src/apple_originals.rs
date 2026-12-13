//! Originals of photos from Apple Photos: the readable file (the original in the Photos library when it is stored
//! locally there, otherwise a working copy in a cache folder, fetched through PhotoKit, downloaded from iCloud if
//! necessary) and the original name (`IMG_1234.HEIC`) instead of the identifier.
//!
//! The PhotoKit call itself lives in the app (Objective-C runtime); it installs it once at start with
//! [`set_fetcher`]. Without a fetcher (tools, engine-only builds) photos only in iCloud cannot be read.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

/// Writes the original of the asset `uuid` to the given file.
pub type Fetcher = fn(uuid: &str, target: &Path) -> Result<(), String>;

static FETCHER: OnceLock<Fetcher> = OnceLock::new();
static NAMES: Mutex<Option<std::collections::HashMap<i64, String>>> = Mutex::new(None);

/// Maximum size of the cache for originals from Apple Photos (2 GB).
const CACHE_MAX: u64 = 2 * 1024 * 1024 * 1024;

/// Install the PhotoKit fetcher (once, at start).
pub fn set_fetcher(f: Fetcher) {
    let _ = FETCHER.set(f);
}

/// Original name of a photo from Apple Photos (e.g. `IMG_1234.HEIC`) instead of the identifier.
pub fn original_name(file: i64) -> Option<String> {
    let mut g = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(crate::apple_photos::read_names).get(&file).cloned()
}

/// Are the original names read already? (A sync reads them again after changes, see [`forget_names`].)
pub fn names_known() -> bool {
    NAMES.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Forget the original names (after a sync that changed the photos); read again on the next question.
pub fn forget_names() {
    *NAMES.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Folder of the working copies (originals from Apple Photos for editing); can be emptied at any time.
pub fn cache() -> PathBuf {
    crate::cache_folder().parent().map(|p| p.join("apple-photos-originals")).unwrap_or_else(|| sysdirs::process::temp_dir().join("graineo-apple-photos-originals"))
}

/// Used space and number of working copies.
pub fn cache_status() -> (u64, usize) {
    sysdirs::vfs::read_dir(cache()).map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).fold((0, 0), |(b, n), m| (b + m.len(), n + 1))).unwrap_or((0, 0))
}

/// Remove all working copies (own temporary files; the original stays in Apple Photos).
pub fn clear_cache() {
    let _ = sysdirs::vfs::remove_dir_all(cache());
}

/// Remove the oldest working copies until the cache is below the maximum size.
fn prune() {
    let Ok(rd) = sysdirs::vfs::read_dir(cache()) else { return };
    let mut v: Vec<(SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.accessed().or_else(|_| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH), m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = v.iter().map(|x| x.1).sum();
    v.sort_by_key(|x| x.0);
    for (_, n, p) in v {
        if total <= CACHE_MAX {
            break;
        }
        if sysdirs::vfs::remove_file(&p).is_ok() {
            total -= n;
        }
    }
}

/// Readable file for a photo from Apple Photos: the original in the Photos library if it is stored locally there,
/// otherwise a working copy in the cache (fetched through the installed [`Fetcher`]).
pub fn original(path: &Path) -> Result<PathBuf, String> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    let uuid = crate::apple_photos::uuid_from_path(path).ok_or("keine Kennung")?;
    let name = path.file_name().ok_or("kein Dateiname")?;
    let target = cache().join(name);
    if target.is_file() {
        return Ok(target);
    }
    sysdirs::vfs::create_dir_all(cache()).map_err(|e| e.to_string())?;
    // Test hook: GRAINEO_NO_PHOTOKIT=1 – test runs never query Apple Photos (no dialog, no iCloud download)
    if std::env::var_os("GRAINEO_NO_PHOTOKIT").is_some() {
        return Err("PhotoKit in Testläufen abgeschaltet".into());
    }
    let Some(fetch) = FETCHER.get() else { return Err("Apple Fotos gibt es nur auf dem Mac".into()) };
    let part = cache().join(format!(".{uuid}.laden"));
    let _ = sysdirs::vfs::remove_file(&part);
    fetch(&uuid, &part)?;
    sysdirs::vfs::rename(&part, &target).map_err(|e| e.to_string())?;
    prune();
    Ok(target)
}
