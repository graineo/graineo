//! Originals of photos from Apple Photos: the readable file (the original in the Photos library when it is stored
//! locally there, otherwise a working copy in a cache folder, fetched through PhotoKit, downloaded from iCloud if
//! necessary) and the original name (`IMG_1234.HEIC`) instead of the identifier. Working copies of Apple's edited
//! versions lie beside them; which of the two a photo is decides [`crate::apple_versions`].
//!
//! The PhotoKit call itself lives in the app (Objective-C runtime); it installs it once at start with
//! [`set_fetcher`]. Without a fetcher (tools, engine-only builds) photos only in iCloud cannot be read.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

/// What to fetch of an asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// as captured or imported
    Original,
    /// as edited in Apple Photos, in full size
    Edited,
}

/// Writes the wanted version of the asset `uuid` to the given file.
pub type Fetcher = fn(uuid: &str, wanted: Wanted, target: &Path) -> Result<(), String>;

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
    sysdirs::cache_root::dir(sysdirs::cache_root::CacheArea::AppleOriginals)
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

/// Readable file with the original of a photo from Apple Photos: the one in the Photos library if it is stored locally
/// there, otherwise a working copy in the cache (fetched through the installed [`Fetcher`]).
pub fn original(path: &Path) -> Result<PathBuf, String> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    let uuid = crate::apple_photos::uuid_from_path(path).ok_or("keine Kennung")?;
    let name = path.file_name().ok_or("kein Dateiname")?;
    if let Some(p) = original_copy(path) {
        return Ok(p);
    }
    fetch(&uuid, Wanted::Original, |_| Ok(name.to_string_lossy().into_owned()))
}

/// The working copy of an original, if there is one.
pub(crate) fn original_copy(path: &Path) -> Option<PathBuf> {
    Some(cache().join(path.file_name()?)).filter(|p| p.is_file())
}

/// Formats Apple Photos renders edited photos in.
const EDITED_FORMATS: [&str; 4] = ["heic", "jpeg", "tiff", "png"];

fn edited_name(uuid: &str, time: i64) -> String {
    format!("{uuid}.edited-{time}")
}

/// The working copy of Apple's edited version of `time`, if there is one (an earlier edit is another picture).
pub(crate) fn edited_copy(uuid: &str, time: i64) -> Option<PathBuf> {
    EDITED_FORMATS.iter().map(|e| cache().join(format!("{}.{e}", edited_name(uuid, time)))).find(|p| p.is_file())
}

/// Fetch Apple's edited version of `time` as a working copy; copies of earlier edits go.
pub(crate) fn fetch_edited(uuid: &str, time: i64) -> Result<PathBuf, String> {
    let p = fetch(uuid, Wanted::Edited, |part| Ok(format!("{}.{}", edited_name(uuid, time), format_of(part)?)))?;
    let of_photo = format!("{uuid}.edited-");
    for e in sysdirs::vfs::read_dir(cache()).into_iter().flatten().flatten() {
        if e.path() != p && e.file_name().to_string_lossy().starts_with(&of_photo) {
            let _ = sysdirs::vfs::remove_file(e.path());
        }
    }
    Ok(p)
}

/// Format of a fetched picture by its first bytes (one of [`EDITED_FORMATS`]).
fn format_of(p: &Path) -> Result<&'static str, String> {
    use std::io::Read;
    let mut head = Vec::new();
    sysdirs::vfs::File::open(p).and_then(|f| f.take(12).read_to_end(&mut head)).map_err(|e| e.to_string())?;
    match head.as_slice() {
        [0xff, 0xd8, ..] => Ok("jpeg"),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => Ok("heic"),
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => Ok("tiff"),
        [0x89, b'P', b'N', b'G', ..] => Ok("png"),
        _ => Err("unbekanntes Bildformat".into()),
    }
}

/// Have the installed [`Fetcher`] write a working copy; `name` gives its file name, from the finished file.
fn fetch(uuid: &str, wanted: Wanted, name: impl FnOnce(&Path) -> Result<String, String>) -> Result<PathBuf, String> {
    // a side file of its own per download: the photo may be opened and exported at the same time
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let Some(fetcher) = FETCHER.get() else { return Err("Apple Fotos gibt es nur auf dem Mac".into()) };
    sysdirs::cache_root::create_dir_all(cache()).map_err(|e| e.to_string())?;
    let part = cache().join(format!(".{uuid}.{}-{}.laden", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let fetched = fetcher(uuid, wanted, &part).and_then(|()| {
        let target = cache().join(name(&part)?);
        sysdirs::vfs::rename(&part, &target).map_err(|e| e.to_string())?;
        Ok(target)
    });
    if fetched.is_err() {
        let _ = sysdirs::vfs::remove_file(&part);
    }
    prune();
    fetched
}
