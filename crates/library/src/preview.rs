//! Preview cache of the library: thumbnails as JPEG, kept by image ID in the preview store ([`store`]) in the package
//! `~/Library/Caches/graineo/graineo Previews.graineopreviews/` (macOS shows it as a single file;
//! elsewhere a normal folder `previews`). Per photo a small preview (setting `previewSmall`: 512, 1024, 1280 or 2048 px, new
//! installations 1280, updated installations keep the 512 they had) for grid, filmstrip, single image placeholder and
//! search, and for photos on other drives an offline copy (setting `previewLarge`). This module still reads the older
//! key folders ([`Cache`]) until the migration ([`migrate`]) has moved them over; previews of other levels are tidied
//! away in the background ([`Cache::tidy_levels`]).
//!
//! - Only for display, never for export. Can be regenerated at any time.
//! - Source: embedded preview (X3F via `x3f`, other RAWs via rawler), image files via
//!   macOS ImageIO ([`crate::imageio`]). The originals are only read. Developed previews
//!   ([`write_developed`]) take precedence: they show graineo's own development.
//! - Key: FNV-1a over path, size and modification time – if the file changes, a new
//!   thumbnail is created automatically. The key names the file version only, not its orientation: a preview
//!   stands upright as the library shows the photo (the file's own orientation plus [`extra_rotation`] for a
//!   rotation from the library; a developed preview also carries the photo's own 90° turns). When only the
//!   orientation changes, the stored previews are turned in place ([`turn`]) – nothing is developed again.
//!   Until 1.8.1 the key also carried the library orientation; [`legacy_keys`] moves such entries once.
//! - Offline copy (the large level) only for photos whose original is NOT on the startup volume (external drive,
//!   NAS – whether connected or not, [`Cache::set_protection`]): prepared in the background; a separate optional limit
//!   may remove older copies of reachable originals, while unreachable originals stay protected. It
//!   is the only view once the drive is gone. Photos on this Mac get no large preview: the single image shows the
//!   small one as a placeholder and then loads the original. There is no limit in GB; below [`MIN_FREE`] of free
//!   space on the volume nothing more is written (and nothing is deleted for it).
//! - The offline copy shows the development, not the camera JPEG: for RAW and X3F the app installs a developer
//!   ([`set_developer`]); background jobs develop the photo in the chosen level (one at a time, low priority) and
//!   mark the JPEG as developed ([`Cache::is_developed`]). A camera JPEG stored meanwhile (single image before the
//!   development, "Move to …") is a stand-in that a background job replaces – first the new one, then the old one
//!   goes (atomic rename over it); it is never removed without a replacement. JPEG/HEIC originals: scaled from the
//!   original, never larger than it.
//! - [`Generator`]: background threads with three queues – visible tiles first, then jobs to do soon (after an import,
//!   stand-ins to develop), then (throttled, can be switched off) the rest of the library.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};

use crate::picture_file::{self, Picture};
use crate::upkeep::Chore;

use image::RgbImage;

mod backlog;
mod one_read;
pub mod guarded_read;
pub mod legacy_keys;
pub mod migrate;
pub mod regrow;
pub mod renew;
pub mod store;
pub mod turn;
mod workarounds;
use workarounds::{any_tiff_jpeg, cr3_fast, dng_fast, iiq_fast, nef_fast, orf_fast, srw_fast};
#[cfg(test)]
use workarounds::iiq_preview_bytes;

/// Choices of the small level (grid, filmstrip, search). Earlier choice 256 is read as 512.
pub const SMALL_CHOICES: [u32; 4] = [512, 1024, 1280, 2048];
/// Largest small level: everything above it is a large level (offline copy).
pub const SMALL_MAX: u32 = 2048;
/// Long edge of a tile's picture in memory, one fixed size whatever the stored preview and the tiles on screen (a very large tile may be a little soft, nothing is read or computed again for it). 60 tiles of 1280 px
/// are 300 MB, of 512 px 50 MB.
pub const TILE_MAX: u32 = 512;
/// "Full resolution" as a level (the embedded preview or the development unreduced; JPEG cannot be larger).
pub const FULL: u32 = 65535;
/// Choices of the large level, the offline copy for photos on other drives (setting `previewLarge`).
pub const LARGE_CHOICES: [u32; 3] = [2560, 4000, FULL];
pub const SMALL_DEFAULT: u32 = 1280;
/// The small level of the versions before the choice existed.
const SMALL_EARLIER: u32 = 512;
pub const LARGE_DEFAULT: u32 = 2560;
/// Stored choice for disabling offline copies; never used as an image size.
pub const OFF: u32 = 1;
/// One GB (decimal, as the Finder counts).
pub const GB: u64 = 1_000_000_000;
/// Below this much free space nothing more is written, protected previews included; nothing is deleted for it
/// either (`GRAINEO_PREVIEW_MIN_FREE_GB`).
pub const MIN_FREE: u64 = sysdirs::CACHE_MIN_FREE;
/// A preview of `level` as the grid shows it: at most [`TILE_MAX`]; an offline copy stays as it is.
pub fn for_tile(img: RgbImage, level: u32) -> RgbImage {
    if is_heavy(level) || img.width().max(img.height()) <= TILE_MAX { img } else { downscale(img, TILE_MAX) }
}

/// Rough size of one small preview per level (bytes; JPEG quality 82, mean of 60 photos of several cameras).
pub fn small_estimate(level: u32) -> u64 {
    match level {
        0..=512 => 35_000,
        513..=1024 => 115_000,
        1025..=1280 => 170_000,
        _ => 380_000,
    }
}

/// Rough size of one large preview per level when there are none yet to measure (bytes; JPEG quality 82).
pub fn large_estimate(level: u32) -> u64 {
    match level {
        0..=2560 => 800_000,
        2561..=4000 => 2_500_000,
        _ => 10_000_000,
    }
}
const QUALITY: u8 = 82;
/// JPEG quality of the developed grid previews ([`write_developed`]).
const DEVELOPED_QUALITY: u8 = 88;

/// A preview as JPEG of this quality (the one encoder of the stores here).
fn encode_jpeg(img: &RgbImage, quality: u8) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality)).ok()?;
    Some(buf)
}

/// Develops the offline copy of a RAW or X3F (installed by the app, which knows the development): path, level →
/// image (upright, with crop), at most `level` px.
pub type Developer = dyn Fn(&Path, u32) -> Result<RgbImage, String> + Send + Sync;

static DEVELOPER: std::sync::OnceLock<Box<Developer>> = std::sync::OnceLock::new();

/// Install the developer for offline copies (once, at startup of the app).
pub fn set_developer(d: Box<Developer>) {
    let _ = DEVELOPER.set(d);
}

/// Is the offline copy of this format made by the development (RAW, X3F – with a developer installed)?
pub fn develops(format: &str) -> bool {
    DEVELOPER.get().is_some() && crate::is_raw(format)
}

/// Comment segment right after the start of a JPEG: this preview shows the development (not the camera JPEG).
const DEVELOPED_MARK: &[u8] = b"graineo:developed";
/// What [`has_mark`] checks: only the end of the comment. The part before it names the program and is not compared,
/// so previews in the cache stay valid when it changes (the cache is never rewritten; regenerating every developed
/// preview would cost hours of computing).
const DEVELOPED_SUFFIX: &[u8] = b":developed";

fn with_mark(buf: Vec<u8>) -> Vec<u8> {
    if buf.len() < 2 || buf[..2] != [0xFF, 0xD8] {
        return buf;
    }
    let len = (DEVELOPED_MARK.len() + 2) as u16;
    let mut out = Vec::with_capacity(buf.len() + DEVELOPED_MARK.len() + 4);
    out.extend_from_slice(&buf[..2]);
    out.extend_from_slice(&[0xFF, 0xFE]);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(DEVELOPED_MARK);
    out.extend_from_slice(&buf[2..]);
    out
}

/// Does a preview file (its bytes) show the development? (see [`Cache::is_developed`])
pub fn is_developed_bytes(b: &[u8]) -> bool {
    b.len() >= 32 && has_mark(&b[..32])
}

fn has_mark(head: &[u8]) -> bool {
    if head.len() < 6 || head[..4] != [0xFF, 0xD8, 0xFF, 0xFE] {
        return false;
    }
    let n = (u16::from_be_bytes([head[4], head[5]]) as usize).saturating_sub(2);
    head.get(6..6 + n).is_some_and(|t| t.len() > DEVELOPED_SUFFIX.len() && t.ends_with(DEVELOPED_SUFFIX))
}

/// Stable key (FNV-1a 64) – independent of Rust version and database IDs. Formats whose development changed so
/// that their developed previews are wrong carry a version ([`compute_version`]): a new version gives new keys, and
/// the previews are made anew (only those files, not the whole cache).
pub fn cache_key(path: &str, size: i64, mtime: i64) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.bytes().chain(size.to_le_bytes()).chain(mtime.to_le_bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    match compute_version(path) {
        0 => h,
        v => (h ^ v as u64).wrapping_mul(0x0100_0000_01b3),
    }
}

/// Version of the development of a format, part of [`cache_key`] when not 0. X3I (merged SFD bracket): 1 = start tone
/// like the base exposure (before: dark, grey bracket tone); 2 = merge without the wrong colours of dark areas, the
/// coloured specks at clipped highlights and the dot lattice of the focus pixels.
pub fn compute_version(path: &str) -> u32 {
    let ext = std::path::Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("x3i") { 2 } else { 0 }
}

/// Small pictures made while the place of the cache is not there (nothing can be written): the tiles on screen keep
/// their pictures when they are asked for again. At most [`mem_tiles::CAP`], the least recently used one goes first.
pub mod mem_tiles {
    use super::RgbImage;
    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;

    /// Most pictures kept.
    pub const CAP: usize = 500;

    type Key = (i64, bool);
    static MEM: Mutex<Option<(HashMap<Key, RgbImage>, VecDeque<Key>)>> = Mutex::new(None);

    pub fn put(id: i64, heavy: bool, img: &RgbImage) {
        let mut g = MEM.lock().unwrap_or_else(|e| e.into_inner());
        let (map, order) = g.get_or_insert_with(Default::default);
        let k = (id, heavy);
        if map.insert(k, img.clone()).is_some() {
            order.retain(|o| *o != k);
        }
        order.push_back(k);
        while order.len() > CAP {
            if let Some(old) = order.pop_front() {
                map.remove(&old);
            }
        }
    }

    pub fn has(id: i64, heavy: bool) -> bool {
        MEM.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|(m, _)| m.contains_key(&(id, heavy)))
    }

    /// The picture, counted as used.
    pub fn get(id: i64, heavy: bool) -> Option<RgbImage> {
        let mut g = MEM.lock().unwrap_or_else(|e| e.into_inner());
        let (map, order) = g.as_mut()?;
        let k = (id, heavy);
        let img = map.get(&k)?.clone();
        order.retain(|o| *o != k);
        order.push_back(k);
        Some(img)
    }

    pub fn len() -> usize {
        MEM.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |(m, _)| m.len())
    }

    pub fn clear() {
        *MEM.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// The minimum free space of the cache's drive below which nothing is written: [`MIN_FREE`], or the test switch
/// `GRAINEO_PREVIEW_MIN_FREE_GB` (small stand-in drives).
pub fn min_free_default() -> u64 {
    env_gb("GRAINEO_PREVIEW_MIN_FREE_GB").unwrap_or(MIN_FREE)
}

fn env_gb(name: &str) -> Option<u64> {
    std::env::var(name).ok().and_then(|s| s.trim().parse::<f64>().ok()).map(|g| (g * (1u64 << 30) as f64) as u64)
}

// ───────────────────────────────────────────── Levels

static SMALL_LEVEL: AtomicU32 = AtomicU32::new(0);
static LARGE_LEVEL: AtomicU32 = AtomicU32::new(0);
/// Levels changed since the library last looked ([`take_levels_changed`]).
static LEVELS_CHANGED: AtomicBool = AtomicBool::new(false);
/// "Regenerate previews" requested ([`take_regenerate`]).
static REGENERATE: AtomicBool = AtomicBool::new(false);

/// Small level from a setting value (unknown values and the earlier 256: the default).
pub fn parse_small(v: &serde_json::Value) -> u32 {
    match v.as_u64().map(|n| n as u32) {
        Some(256) => 512,
        Some(n) if SMALL_CHOICES.contains(&n) => n,
        _ => SMALL_DEFAULT,
    }
}

/// Large level from a setting value: 2560, 4000 or "full" (unknown values: default).
pub fn parse_large(v: &serde_json::Value) -> u32 {
    if v.as_str() == Some("full") { return FULL; }
    if v.as_str() == Some("off") { return OFF; }
    v.as_u64().map(|n| n as u32).filter(|n| LARGE_CHOICES.contains(n) && *n != FULL).unwrap_or(LARGE_DEFAULT)
}

/// Setting value of a large level.
pub fn large_value(level: u32) -> serde_json::Value {
    if level == OFF {
        serde_json::json!("off")
    } else if level == FULL {
        serde_json::json!("full")
    } else {
        serde_json::json!(level)
    }
}

/// Is there a folder with 2-hex-digit name holding files (the layout of the key folders and of the store's folders)?
fn has_key_folders(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.flatten().any(|e| {
            e.file_name().to_str().is_some_and(|n| n.len() == 2 && n.bytes().all(|b| b.is_ascii_hexdigit()))
                && std::fs::read_dir(e.path()).is_ok_and(|mut r| r.next().is_some())
        })
    })
}

/// Previews of an earlier version are there (key folders, developed grid previews, or the store): an installation
/// that was updated, as opposed to a new one.
fn existing_previews() -> bool {
    let dir = crate::cache_folder();
    has_key_folders(&dir)
        || has_key_folders(&dir.join(STORE_FOLDER))
        || std::fs::read_dir(developed_folder()).is_ok_and(|rd| rd.flatten().any(|e| e.path().extension().is_some_and(|x| x == "jpg")))
}

/// Setting value of the small level; without a stored value: new installations take the default, installations that
/// already have previews keep the size these have (512, the earlier default), so an update makes nothing anew; the
/// value is written down then.
fn stored_small(s: &serde_json::Value) -> u32 {
    let v = s.get("previewSmall");
    let (level, write) = small_from(v, v.is_none() && existing_previews());
    if write {
        crate::settings::set("previewSmall", serde_json::json!(level));
    }
    level
}

/// (level, write it down) from the stored value; `existing`: there are previews of an earlier version.
fn small_from(stored: Option<&serde_json::Value>, existing: bool) -> (u32, bool) {
    match stored {
        Some(v) => (parse_small(v), false),
        None if existing => (SMALL_EARLIER, true),
        None => (SMALL_DEFAULT, false),
    }
}

fn load_levels() {
    if SMALL_LEVEL.load(Ordering::Relaxed) == 0 {
        let s = crate::settings::read();
        let _ = SMALL_LEVEL.compare_exchange(0, stored_small(&s), Ordering::Relaxed, Ordering::Relaxed);
        let _ = LARGE_LEVEL.compare_exchange(0, parse_large(s.get("previewLarge").unwrap_or(&serde_json::Value::Null)), Ordering::Relaxed, Ordering::Relaxed);
    }
}

/// Edge length of the small level (grid, filmstrip, search).
pub fn small() -> u32 {
    load_levels();
    SMALL_LEVEL.load(Ordering::Relaxed)
}

/// Edge length of the large level (single image, full screen); [`FULL`] = unreduced.
pub fn large() -> u32 {
    match large_choice() { OFF => LARGE_DEFAULT, level => level }
}

/// The selected offline-copy option, including [`OFF`].
pub fn large_choice() -> u32 {
    load_levels();
    LARGE_LEVEL.load(Ordering::Relaxed)
}

pub fn offline_level() -> Option<u32> { match large_choice() { OFF => None, level => Some(level) } }

/// Whether background offline copies are enabled.
pub fn offline_enabled() -> bool { offline_level().is_some() }

/// Maximum bytes for offline copies; zero or a missing setting means unlimited.
static OFFLINE_LIMIT: std::sync::OnceLock<AtomicU64> = std::sync::OnceLock::new();
pub const OFFLINE_LIMIT_CHOICES: [u64; 5] = [0, 10, 20, 50, 100];
fn offline_limit_cell() -> &'static AtomicU64 {
    OFFLINE_LIMIT.get_or_init(|| AtomicU64::new(parse_offline_limit(&crate::settings::value("offlineCopyLimitGB"))))
}
pub fn parse_offline_limit(value: &serde_json::Value) -> u64 {
    value.as_u64().filter(|n| OFFLINE_LIMIT_CHOICES.contains(n)).unwrap_or(0)
}
pub fn offline_limit_gb() -> u64 { offline_limit_cell().load(Ordering::Relaxed) }
pub fn offline_limit_bytes() -> Option<u64> { (offline_limit_gb() > 0).then(|| offline_limit_gb() * GB) }
pub fn set_offline_limit_gb(gb: u64) {
    if OFFLINE_LIMIT_CHOICES.contains(&gb) {
        offline_limit_cell().store(gb, Ordering::Relaxed);
        crate::settings::set("offlineCopyLimitGB", serde_json::json!(gb));
        LEVELS_CHANGED.store(true, Ordering::SeqCst);
    }
}
fn offline_target(limit: u64) -> u64 { limit / 100 * 90 }

/// The single rule for the offline budget, asked both before developing and before writing.
/// Before the work the size is unknown: the copy must fit below the 90% target with an estimate
/// (`max(previous, average large preview)`). The write itself only has to fit below the limit: the 10% between
/// target and limit absorbs the estimate error, so work that was admitted is never thrown away afterwards
/// (a single JPEG is far smaller than 10% of even the smallest limit).
fn offline_admission(used: u64, reserved: u64, previous: u64, incoming: OfflineSize, limit: u64) -> bool {
    let (incoming, bound) = match incoming {
        OfflineSize::Estimate(e) => (e.max(previous), offline_target(limit)),
        OfflineSize::Actual(a) => (a, limit),
    };
    used.saturating_add(reserved).saturating_add(incoming.saturating_sub(previous)) <= bound
}

/// Size of an offline copy for [`offline_admission`]: estimated before developing, exact before writing.
#[derive(Clone, Copy)]
enum OfflineSize { Estimate(u64), Actual(u64) }

fn background_level_allowed(enabled: bool, level: u32) -> bool { enabled || !is_heavy(level) }

/// The two levels in use (small, large).
pub fn active_levels(small: u32, large: u32) -> [u32; 2] {
    [small, large]
}

/// Choose levels (settings `previewSmall`, `previewLarge`); the library then regenerates in the background.
pub fn set_levels(small_level: u32, large_level: u32) {
    let s = if SMALL_CHOICES.contains(&small_level) { small_level } else { SMALL_DEFAULT };
    let l = if large_level == OFF || LARGE_CHOICES.contains(&large_level) { large_level } else { LARGE_DEFAULT };
    if (s, l) == (small(), large_choice()) {
        return;
    }
    SMALL_LEVEL.store(s, Ordering::Relaxed);
    LARGE_LEVEL.store(l, Ordering::Relaxed);
    crate::settings::set("previewSmall", serde_json::json!(s));
    crate::settings::set("previewLarge", large_value(l));
    LEVELS_CHANGED.store(true, Ordering::SeqCst);
}

/// Did the levels change? (Resets the flag.)
pub fn take_levels_changed() -> bool {
    LEVELS_CHANGED.swap(false, Ordering::SeqCst)
}

/// Ask the library to regenerate all previews (those of unreachable photos stay).
pub fn request_regenerate() {
    REGENERATE.store(true, Ordering::SeqCst);
}

pub fn take_regenerate() -> bool {
    REGENERATE.swap(false, Ordering::SeqCst)
}

/// Large level (offline copy): everything above the small levels.
pub fn is_heavy(level: u32) -> bool {
    level > SMALL_MAX
}

// ───────────────────────────────────────────── Package folder and moving in

/// Last rendered single-image placeholders (distinct from the developed grid previews).
pub fn last_view_folder() -> PathBuf {
    // A flag, not a `Once`: the interface asks here in every frame of the single view, and a `Once` makes every
    // caller wait for the one that runs it. That one was a background thread at low priority (`preview-check`),
    // starved under load: the window hung for 10 s. Whoever comes first starts the move; nobody ever waits.
    static MOVE_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let target = crate::cache_folder().join("developed");
    if first_call(&MOVE_STARTED) {
        let old = crate::data_dir().join("previews").join("developed");
        let destination = target.clone();
        sysdirs::thread::background("move-last-views", move || {
            if let Err(e) = move_last_views(&old, &destination) { eprintln!("last views: migration incomplete: {e}"); }
        });
    }
    target
}

/// True for exactly one caller, without ever blocking another one.
fn first_call(flag: &std::sync::atomic::AtomicBool) -> bool {
    !flag.swap(true, std::sync::atomic::Ordering::Relaxed)
}

/// Move only missing entries; collisions and failures leave the original in place.
pub fn move_last_views(old: &Path, target: &Path) -> Result<usize, String> {
    if old == target || !old.is_dir() { return Ok(0); }
    std::fs::create_dir_all(target).map_err(|e| e.to_string())?;
    let mut moved = 0;
    let mut error = None;
    for entry in std::fs::read_dir(old).map_err(|e| e.to_string())?.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_file()) { continue; }
        let dest = target.join(entry.file_name());
        if dest.exists() { continue; }
        match crate::files::rename_no_replace(&entry.path(), &dest) {
            Ok(()) => moved += 1,
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
                // A custom preview folder can be on another volume. Copy through a side file, verify,
                // and only then remove the unchanged source; never replace an existing target.
                let copy = || -> std::io::Result<()> {
                    use std::io::Write;
                    let source = entry.path();
                    let bytes = std::fs::read(&source)?;
                    let temp = target.join(format!(".last-view-{}-{}.tmp", std::process::id(), moved));
                    let result = (|| {
                        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
                        file.write_all(&bytes)?;
                        file.sync_all()?;
                        if std::fs::read(&temp)? != bytes { return Err(std::io::Error::other("last view copy mismatch")); }
                        crate::files::rename_no_replace(&temp, &dest)?;
                        if std::fs::read(&source)? == bytes { std::fs::remove_file(&source)?; }
                        Ok(())
                    })();
                    if result.is_err() { let _ = std::fs::remove_file(&temp); }
                    result
                };
                match copy() { Ok(()) => moved += 1, Err(e) => error = Some(e.to_string()) }
            }
            Err(_) => {} // a concurrent target wins; keep the source
        }
    }
    let _ = std::fs::remove_dir(old);
    if let Some(e) = error { Err(e) } else { Ok(moved) }
}

/// Moves the previous cache folder `old` into `new` by renaming (never copying). If `new` does not exist
/// yet, each entry is renamed over; if it exists, only what is missing there is moved and the rest of the old folder
/// is removed, so nothing takes up space twice. The subfolder `developed` stays (it belongs to the data folder
/// in test runs). Returns: number of entries moved. Errors leave the remainder in place – the cache then simply
/// fills again.
pub fn move_into(old: &Path, new: &Path) -> Result<usize, String> {
    if !old.is_dir() || old == new {
        return Ok(0);
    }
    std::fs::create_dir_all(new).map_err(|e| format!("{}: {e}", new.display()))?;
    let mut moved = 0;
    let mut errors = Vec::new();
    for e in std::fs::read_dir(old).map_err(|e| format!("{}: {e}", old.display()))?.flatten() {
        let name = e.file_name();
        if name == "developed" {
            continue;
        }
        let target = new.join(&name);
        if !target.exists() {
            match std::fs::rename(e.path(), &target) {
                Ok(()) => moved += 1,
                Err(err) => errors.push(format!("{}: {err}", e.path().display())),
            }
            continue;
        }
        // present in both: merge one level down (files of the 2-hex folders, developed-grid)
        if e.path().is_dir() && target.is_dir() {
            if let Ok(rd) = std::fs::read_dir(e.path()) {
                for f in rd.flatten() {
                    let t = target.join(f.file_name());
                    if t.exists() {
                        let _ = std::fs::remove_file(f.path());
                    } else if std::fs::rename(f.path(), &t).is_ok() {
                        moved += 1;
                    }
                }
            }
            let _ = std::fs::remove_dir(e.path());
        } else if e.path().is_file() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let _ = std::fs::remove_dir(old);
    if errors.is_empty() {
        Ok(moved)
    } else {
        Err(errors.join("; "))
    }
}

// ───────────────────────────────────────────── Cache

struct Entry {
    bytes: u64,
    /// last used (counter, larger = more recent)
    last: u64,
}

struct State {
    files: HashMap<(u64, u32), Entry>,
    sum_total: u64,
    clock: u64,
    /// keys of photos whose original is not on the startup volume or not reachable: never evicted
    protected: HashSet<u64>,
    /// of these: not reachable right now (also kept on "regenerate")
    unreachable: HashSet<u64>,
    offline_paths: HashMap<u64, PathBuf>,
    /// counts the calls of [`Cache::set_protection`]
    protection_generation: u64,
    /// protection was set at least once: before that nothing is evicted (the app doesn't know yet which
    /// photos lie on other drives)
    protection_known: bool,
    /// bytes of the small levels (never evicted)
    small_bytes: u64,
    /// bytes of the large levels of photos on the startup volume (left over from earlier versions, tidied away)
    large_bytes: u64,
    /// bytes of the large levels of protected photos (other drives, unreachable; never evicted)
    large_protected_bytes: u64,
    offline_reserved: u64,
    /// number of large previews (all photos)
    large_files: usize,
}

impl State {
    /// Owner of the offline budget rule ([`offline_admission`]): only large copies of protected photos (other
    /// drives) count; before the protection is known nothing heavy is admitted.
    fn offline_admits(&self, key: u64, level: u32, size: OfflineSize, limit: u64) -> bool {
        if !is_heavy(level) { return true; }
        if !self.protection_known { return false; }
        if !self.protected.contains(&key) { return true; }
        let previous = self.files.get(&(key, level)).map_or(0, |e| e.bytes);
        offline_admission(self.large_protected_bytes, self.offline_reserved, previous, size, limit)
    }

    fn empty() -> State {
        State { files: HashMap::new(), sum_total: 0, clock: 0, protected: HashSet::new(), unreachable: HashSet::new(), offline_paths: HashMap::new(), protection_known: false, protection_generation: 0, small_bytes: 0, large_bytes: 0, large_protected_bytes: 0, offline_reserved: 0, large_files: 0 }
    }

    fn add(&mut self, k: (u64, u32), bytes: u64, last: u64) {
        if let Some(old) = self.files.insert(k, Entry { bytes, last }) {
            self.account(k, old.bytes, false);
        }
        self.account(k, bytes, true);
    }

    fn take(&mut self, k: (u64, u32)) -> bool {
        match self.files.remove(&k) {
            Some(e) => {
                self.account(k, e.bytes, false);
                true
            }
            None => false,
        }
    }

    fn account(&mut self, k: (u64, u32), bytes: u64, add: bool) {
        if is_heavy(k.1) {
            self.large_files = if add { self.large_files + 1 } else { self.large_files.saturating_sub(1) };
        }
        let slot = if !is_heavy(k.1) {
            &mut self.small_bytes
        } else if self.protected.contains(&k.0) {
            &mut self.large_protected_bytes
        } else {
            &mut self.large_bytes
        };
        if add {
            *slot += bytes;
            self.sum_total += bytes;
        } else {
            *slot = slot.saturating_sub(bytes);
            self.sum_total = self.sum_total.saturating_sub(bytes);
        }
    }

    fn recount(&mut self) {
        let (mut sm, mut la, mut lp) = (0, 0, 0);
        for (k, e) in &self.files {
            if !is_heavy(k.1) {
                sm += e.bytes;
            } else if self.protected.contains(&k.0) {
                lp += e.bytes;
            } else {
                la += e.bytes;
            }
        }
        (self.small_bytes, self.large_bytes, self.large_protected_bytes) = (sm, la, lp);
    }
}

/// Usage of the preview store in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    /// small level (never evicted)
    pub small: u64,
    /// large level of photos whose original is on this Mac (left over from earlier versions, tidied away)
    pub large: u64,
    /// large level of photos whose original is on other drives or not reachable (never evicted)
    pub large_other: u64,
    /// number of large previews
    pub large_files: usize,
}

/// The cache on disk.
pub struct Cache {
    /// the folder (follows the place of the cache while the program runs, see [`Cache::rebind`])
    dir: RwLock<PathBuf>,
    /// a cache at the standard place of the program: it follows `sysdirs::cache_root` (`false`: a folder of its own)
    follows_place: bool,
    /// generation of `cache_root` the folder, inventory and store belong to
    seen_generation: AtomicU64,
    pub min_free: u64,
    state: Mutex<State>,
    paused: AtomicBool,
    /// last look at the free space while paused ([`Cache::paused_now`])
    space_looked: Mutex<Option<sysdirs::clock::Instant>>,
    /// keys (file version) whose preview failed for good ([`guarded_read::failed_for_good`]): not tried again, also
    /// after a restart, until the file changes (a new key)
    unreadable: Mutex<HashSet<u64>>,
    /// the store by image ID ([`store::Store`], `<dir>/images`): where every new preview goes; the older files of this
    /// cache (path keys) are only read until the migration has moved them over
    store: RwLock<Arc<store::Store>>,
    /// a helper thread has read the inventory after the place changed ([`Cache::rebind`])
    inventory_ready: AtomicBool,
}

/// Folder of the store by image ID inside the cache folder.
const STORE_FOLDER: &str = "images";

/// Folder of the store by image ID (inside the cache folder).
pub fn store_folder() -> PathBuf {
    crate::cache_folder().join(STORE_FOLDER)
}

/// The store by image ID at its standard place (one per process, shared by the cache of the library, the large
/// previews, the placeholder in Develop and the remote access).
pub fn standard_store() -> Arc<store::Store> {
    standard_store_with(true)
}

/// [`standard_store`] for the interface when the place has just changed: the store of a new place is made empty and
/// its inventory is read in a helper thread, nobody waits for it.
fn standard_store_with(wait: bool) -> Arc<store::Store> {
    // one per place of the cache: another place (chosen, standard, back) opens a store anew
    static STORE: Mutex<Option<(u64, Arc<store::Store>)>> = Mutex::new(None);
    let (s, fresh) = {
        let mut held = STORE.lock().unwrap_or_else(|e| e.into_inner());
        let generation = sysdirs::cache_root::generation();
        match held.as_ref() {
            Some((g, s)) if *g == generation => (s.clone(), false),
            _ => {
                let s = Arc::new(store::Store::empty(&store_folder()));
                *held = Some((generation, s.clone()));
                let loading = s.clone();
                sysdirs::thread::background("preview-store-load", move || loading.load());
                (s, true)
            }
        }
    };
    // the first caller of a new store gives the loader a moment (a local folder is read in that time, callers that
    // expect the files of a small cache see them); a slow drive is not waited for
    if fresh && wait {
        s.wait_loaded(std::time::Duration::from_millis(250));
    }
    s
}

/// File in the cache folder listing the keys of [`Cache::unreadable`] (one hex key per line).
const UNREADABLE_FILE: &str = "failed-previews.txt";

/// File of a thumbnail in the cache folder `dir` (two hex digits of the key as subfolder).
pub fn file_in(dir: &Path, key: u64, level: u32) -> PathBuf {
    dir.join(format!("{:02x}", key >> 56)).join(format!("{key:016x}-{level}.jpg"))
}

fn read_unreadable(dir: &Path) -> HashSet<u64> {
    std::fs::read_to_string(dir.join(UNREADABLE_FILE)).map(|t| t.lines().filter_map(|l| u64::from_str_radix(l.trim(), 16).ok()).collect()).unwrap_or_default()
}

/// Is this a folder of the cache (two hex digits, e.g. `3f`)?
fn is_shard(name: &str) -> bool {
    name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Cache {
    /// Opens the cache and reads the inventory (file names + size, older ones evicted first).
    pub fn open(dir: &Path) -> Cache {
        Self::open_with(dir, Arc::new(store::Store::open(&dir.join(STORE_FOLDER))))
    }

    fn open_with(dir: &Path, store: Arc<store::Store>) -> Cache {
        Cache {
            state: Mutex::new(Self::scan(dir)),
            dir: RwLock::new(dir.to_path_buf()),
            follows_place: false,
            seen_generation: AtomicU64::new(sysdirs::cache_root::generation()),
            // unit tests write a few tiny previews: they must not fail on a machine with less than 20 GB free
            min_free: if cfg!(test) { env_gb("GRAINEO_PREVIEW_MIN_FREE_GB").unwrap_or(0) } else { min_free_default() },
            paused: AtomicBool::new(false),
            space_looked: Mutex::new(None),
            unreadable: Mutex::new(read_unreadable(dir)),
            store: RwLock::new(store),
            inventory_ready: AtomicBool::new(false),
        }
    }

    /// Reads the inventory of a cache folder (file names + size, older ones evicted first).
    fn scan(dir: &Path) -> State {
        let list = Self::scan_list(dir);
        let mut state = State::empty();
        for (i, (k, b, _)) in list.into_iter().enumerate() {
            state.add(k, b, i as u64);
        }
        state.clock = state.files.len() as u64;
        state
    }

    /// The files of the key folders, oldest first (reads the disk).
    fn scan_list(dir: &Path) -> Vec<((u64, u32), u64, std::time::SystemTime)> {
        let _ = sysdirs::cache_root::create_dir_all(dir);
        let mut list: Vec<((u64, u32), u64, std::time::SystemTime)> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for sub in rd.flatten() {
                // only the key folders (not developed-grid etc.)
                if !sub.file_name().to_str().is_some_and(is_shard) {
                    continue;
                }
                let Ok(rd2) = std::fs::read_dir(sub.path()) else { continue };
                for f in rd2.flatten() {
                    let name = f.file_name();
                    let Some(n) = name.to_str() else { continue };
                    let Some((k, rest)) = n.split_once('-') else { continue };
                    let (Ok(k), Some(s)) = (u64::from_str_radix(k, 16), rest.strip_suffix(".jpg").and_then(|s| s.parse::<u32>().ok())) else { continue };
                    if let Ok(m) = f.metadata() {
                        list.push(((k, s), m.len(), m.modified().unwrap_or(std::time::UNIX_EPOCH)));
                    }
                }
            }
        }
        list.sort_by_key(|e| e.2);
        list
    }

    /// The store by image ID (see [`store`]).
    pub fn store(&self) -> Arc<store::Store> {
        self.store.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The folder of this cache.
    fn dir(&self) -> PathBuf {
        self.dir.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// A cache at the standard place of the program follows `sysdirs::cache_root`: after the place changed (chosen,
    /// back to standard, not there, back again) it reads folder, store and inventory anew. `true` if it did; the
    /// caller then tells the protection sets again (they belong to the inventory). Never blocks long: the
    /// inventory of a place that is not there is empty.
    pub fn rebind(self: &Arc<Self>) -> bool {
        let g = sysdirs::cache_root::generation();
        if !self.follows_place || self.seen_generation.swap(g, Ordering::AcqRel) == g {
            return false;
        }
        let dir = crate::cache_folder();
        // at once: nothing in the inventory, like a place that is not there (the interface goes on working without the
        // cache); a helper thread reads the inventory and the store and tells when it is there ([`Cache::take_inventory_ready`])
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = State::empty();
        *self.unreadable.lock().unwrap_or_else(|e| e.into_inner()) = HashSet::new();
        *self.dir.write().unwrap_or_else(|e| e.into_inner()) = dir.clone();
        *self.store.write().unwrap_or_else(|e| e.into_inner()) = standard_store_with(false);
        self.paused.store(false, Ordering::Relaxed);
        *self.space_looked.lock().unwrap_or_else(|e| e.into_inner()) = None;
        mem_tiles::clear();
        let me = self.clone();
        sysdirs::thread::background("cache-inventory", move || {
            let list = Self::scan_list(&dir);
            let unreadable = read_unreadable(&dir);
            // the place changed again meanwhile: the next rebind reads for that one
            if me.seen_generation.load(Ordering::Acquire) != g {
                return;
            }
            {
                let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                let n = list.len() as u64;
                for e in st.files.values_mut() {
                    e.last += n;
                }
                st.clock += n;
                for (i, (k, b, _)) in list.into_iter().enumerate() {
                    if !st.files.contains_key(&k) {
                        st.add(k, b, i as u64);
                    }
                }
            }
            me.unreadable.lock().unwrap_or_else(|e| e.into_inner()).extend(unreadable);
            me.inventory_ready.store(true, Ordering::SeqCst);
        });
        true
    }

    /// The helper thread of [`Cache::rebind`] has read the inventory (once per change): the caller tells the protection
    /// sets again.
    pub fn take_inventory_ready(&self) -> bool {
        self.inventory_ready.swap(false, Ordering::SeqCst)
    }

    /// Is this level of the photo stored: in the store (by image ID, or by the stand-in of `key` for a photo outside
    /// the library), or (older files, until the migration has moved them) in this cache under `key`?
    pub fn holds(&self, image: i64, key: u64, level: u32) -> bool {
        self.store().has(store::store_id(image, key), kind_of(level)) || self.has(key, level)
    }

    /// Does the stored preview of this level show the development (not the camera's picture)?
    pub fn holds_developed(&self, image: i64, key: u64, level: u32) -> bool {
        if let Some(m) = self.store().mark(store::store_id(image, key), kind_of(level)) {
            return m.look == store::Look::Developed;
        }
        self.has(key, level) && self.is_developed(key, level)
    }

    /// Did the preview of this file version fail for good (damaged file, ImageIO hung)?
    pub fn is_unreadable(&self, key: u64) -> bool {
        self.unreadable.lock().unwrap_or_else(|e| e.into_inner()).contains(&key)
    }

    /// Remember a final failure (also for the next start); the file changed is a new key and is tried again.
    pub fn mark_unreadable(&self, key: u64) {
        if !self.unreadable.lock().unwrap_or_else(|e| e.into_inner()).insert(key) {
            return;
        }
        use std::io::Write;
        let written = std::fs::OpenOptions::new().create(true).append(true).open(self.dir().join(UNREADABLE_FILE)).and_then(|mut f| writeln!(f, "{key:016x}"));
        if let Err(e) = written {
            eprintln!("previews: failed preview not remembered: {e}");
        }
    }

    /// The cache at its standard place; on first use the previous folder is moved into the package.
    pub fn standard() -> Cache {
        static MOVED: std::sync::Once = std::sync::Once::new();
        let dir = crate::cache_folder();
        MOVED.call_once(|| {
            if let Some(old) = crate::legacy_cache_folder() {
                if old.is_dir() {
                    match move_into(&old, &dir) {
                        Ok(n) => eprintln!("previews: {n} entries moved from {} to {}", old.display(), dir.display()),
                        Err(e) => eprintln!("previews: moving from {} incomplete ({e}); missing ones are regenerated", old.display()),
                    }
                }
            }
        });
        let mut c = Self::open_with(&dir, standard_store());
        c.follows_place = true;
        c
    }

    pub fn folder(&self) -> PathBuf {
        self.dir()
    }

    pub fn path(&self, key: u64, level: u32) -> PathBuf {
        file_in(&self.dir(), key, level)
    }

    pub fn has(&self, key: u64, level: u32) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).files.contains_key(&(key, level))
    }

    /// Usage (bytes, files).
    pub fn occupied(&self) -> (u64, usize) {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (s.sum_total, s.files.len())
    }

    /// Keys of photos whose original lies on another drive than the startup volume (`other_drives`, external or
    /// network, whether connected or not) or is not reachable right now (`unreachable`): their previews are never
    /// evicted – they are the only view once the drive is gone. Replaces the previous sets. Until the first call
    /// nothing is evicted at all.
    pub fn set_protection(&self, other_drives: HashSet<u64>, unreachable: HashSet<u64>) {
        self.set_protection_with_paths(other_drives, unreachable, HashMap::new());
    }

    /// Keep the original paths so an offline trim can recheck reachability immediately before deletion.
    pub fn set_protection_with_paths(&self, other_drives: HashSet<u64>, unreachable: HashSet<u64>, paths: HashMap<u64, PathBuf>) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.protected = other_drives;
        s.protected.extend(unreachable.iter().copied());
        s.unreachable = unreachable;
        s.offline_paths = paths;
        s.protection_known = true;
        s.protection_generation += 1;
        s.recount();
    }

    /// Has the protection been set at least once (before that the app does not know which photos lie on other
    /// drives, and nothing may be trimmed)?
    pub fn protection_known(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).protection_known
    }

    /// Inventory for trimming ([`crate::cache_limit`]): (key, level, bytes, LRU counter; larger = more recent).
    pub fn inventory(&self) -> Vec<(u64, u32, u64, u64)> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).files.iter().map(|(k, e)| (k.0, k.1, e.bytes, e.last)).collect()
    }

    /// Is the original of this photo not reachable right now (as the library last told)?
    pub fn is_unreachable(&self, key: u64) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).unreachable.contains(&key)
    }

    /// Is this photo protected (original on another drive or not reachable)? Only these get their large preview
    /// prepared in the background; for photos on this Mac it is made when viewed (the original loads fast anyway).
    pub fn is_protected(&self, key: u64) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).protected.contains(&key)
    }

    /// Snapshot of offline copies, without filesystem access under the inventory lock.
    fn offline_inventory(&self) -> Vec<((u64, u32), u64, u64, Option<PathBuf>, bool)> {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.files.iter().filter(|((key, level), _)| is_heavy(*level) && s.protected.contains(key))
            .map(|(key, e)| (*key, e.bytes, e.last, s.offline_paths.get(&key.0).cloned(), s.unreachable.contains(&key.0))).collect()
    }

    /// Bytes whose originals are missing or whose reachability is not known (call off the UI thread).
    pub fn offline_unreachable_bytes(&self) -> u64 {
        let mut folders = HashMap::<PathBuf, bool>::new();
        self.offline_inventory().into_iter().filter(|(_, _, _, path, gone)| {
            if *gone { return true; }
            let Some(parent) = path.as_ref().and_then(|p| p.parent()) else { return true };
            !*folders.entry(parent.to_path_buf()).or_insert_with(|| parent.is_dir())
        }).map(|(_, bytes, _, _, _)| bytes).sum()
    }

    /// Whether developing this copy is worth it: the same rule the write applies afterwards
    /// ([`State::offline_admits`]), so no work is done whose result would be refused.
    pub fn offline_can_generate(&self, key: u64, level: u32) -> bool {
        let Some(limit) = offline_limit_bytes() else { return true };
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let estimate = s.large_bytes.checked_div(s.large_files as u64).unwrap_or(0);
        s.offline_admits(key, level, OfflineSize::Estimate(estimate), limit)
    }

    /// Trim only reachable offline copies, oldest first; inaccessible originals and their copies are never touched.
    pub fn trim_offline(&self, limit: u64, go_on: &dyn Fn() -> bool) -> (u64, u64) {
        if limit == 0 || !store_cleanup_allowed() { return (0, 0); }
        let folder = self.folder();
        let roots = crate::cache_limit::Roots::new(&[folder.as_path()]);
        let target = offline_target(limit);
        let (known, total) = { let s = self.state.lock().unwrap_or_else(|e| e.into_inner()); (s.protection_known, s.large_protected_bytes) };
        if !known || total <= limit { return (0, 0); }
        let mut candidates = Vec::new();
        let mut inaccessible = 0;
        for (key, bytes, age, original, gone) in self.offline_inventory() {
            if !go_on() { return (0, inaccessible); }
            match original {
                Some(path) if !gone && path.is_file() => candidates.push((key, age, path)),
                _ => inaccessible += bytes,
            }
        }
        // If protected copies alone exceed the target, removing reachable copies cannot achieve it.
        if inaccessible > target { return (0, inaccessible); }
        candidates.sort_by_key(|(_, age, _)| *age);
        let mut freed = 0;
        for ((key, level), _, original) in candidates {
            if !go_on() { break; }
            if !original.is_file() { continue; }
            // decide under the inventory lock, delete without it (disk I/O, possibly slow), then book it
            let bytes = {
                let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if s.large_protected_bytes <= target { break; }
                if s.unreachable.contains(&key) || !s.protected.contains(&key) || s.offline_paths.get(&key) != Some(&original) { continue; }
                s.files.get(&(key, level)).map_or(0, |e| e.bytes)
            };
            let path = self.path(key, level);
            if bytes > 0 && roots.allows(&path) && std::fs::remove_file(&path).is_ok() {
                self.state.lock().unwrap_or_else(|e| e.into_inner()).take((key, level));
                freed += bytes;
            }
        }
        (freed, inaccessible)
    }

    /// Changes with every [`Cache::set_protection`] (0 = not known yet).
    pub fn protection_generation(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).protection_generation
    }

    /// Number of photos not reachable right now.
    pub fn unreachable_count(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).unreachable.len()
    }

    /// Usage split into small, large (original on this Mac) and large (original on other drives or not reachable).
    pub fn usage(&self) -> Usage {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Usage { small: s.small_bytes, large: s.large_bytes, large_other: s.large_protected_bytes, large_files: s.large_files }
    }

    /// Free space on the volume of the store (bytes).
    pub fn free_space(&self) -> Option<u64> {
        crate::free(&self.dir())
    }

    /// Writing paused (not enough space on the volume)?
    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Read a thumbnail (decoded, RGB). Records the use for the LRU order.
    pub fn read(&self, key: u64, level: u32) -> Option<RgbImage> {
        let persist_use = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.clock += 1;
            let clock = s.clock;
            s.files.get_mut(&(key, level))?.last = clock;
            is_heavy(level) && s.protected.contains(&key) && offline_limit_bytes().is_some()
        };
        let path = self.path(key, level);
        let bytes = std::fs::read(&path).ok()?;
        match image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) {
            Ok(img) => {
                // The inventory is rebuilt from file times at startup; retain offline LRU across sessions.
                if persist_use {
                    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path) {
                        let _ = f.set_modified(sysdirs::clock::now());
                    }
                }
                Some(img.to_rgb8())
            },
            Err(_) => {
                self.remove(key, level);
                None
            }
        }
    }

    /// All levels present for `key` (ascending).
    pub fn levels_of(&self, key: u64) -> Vec<u32> {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<u32> = s.files.keys().filter(|k| k.0 == key).map(|k| k.1).collect();
        v.sort_unstable();
        v
    }

    /// The level present for `key` closest to `level` (preferably larger), e.g. after a change of the levels
    /// while the original is not reachable.
    pub fn nearest_level(&self, key: u64, level: u32) -> Option<u32> {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let levels: Vec<u32> = s.files.keys().filter(|k| k.0 == key).map(|k| k.1).collect();
        best_level(&levels, level)
    }

    /// Remove an entry (file and index), e.g. because a developed preview takes its place.
    pub fn remove(&self, key: u64, level: u32) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).take((key, level));
        let _ = std::fs::remove_file(self.path(key, level));
    }

    /// Remove all levels of a key.
    pub fn remove_all(&self, key: u64) {
        let levels: Vec<u32> = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let l: Vec<u32> = s.files.keys().filter(|k| k.0 == key).map(|k| k.1).collect();
            for &x in &l {
                s.take((key, x));
            }
            l
        };
        for l in levels {
            let _ = std::fs::remove_file(self.path(key, l));
        }
    }

    /// Write a thumbnail (JPEG). `false` if space on the volume is too low.
    pub fn write(&self, key: u64, level: u32, img: &RgbImage) -> bool {
        self.write_with(key, level, img, false)
    }

    /// Write a preview that shows the development (marked, see [`Cache::is_developed`]).
    pub fn write_marked(&self, key: u64, level: u32, img: &RgbImage) -> bool {
        self.write_with(key, level, img, true)
    }

    /// Does the stored preview show the development (not the camera JPEG)? Reads only the start of the file.
    pub fn is_developed(&self, key: u64, level: u32) -> bool {
        use std::io::Read;
        let mut head = [0u8; 32];
        std::fs::File::open(self.path(key, level)).and_then(|mut f| f.read_exact(&mut head)).is_ok() && has_mark(&head)
    }

    /// Paused for lack of space, looking at the free space again every few seconds: before 1.8.1 the background
    /// stayed paused until a tile on screen wrote again, even after space had been freed.
    pub fn paused_now(&self) -> bool {
        if !self.paused() {
            return false;
        }
        let mut looked = self.space_looked.lock().unwrap_or_else(|e| e.into_inner());
        if looked.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(10)) {
            return true;
        }
        *looked = Some(sysdirs::clock::Instant::now());
        !self.check_space()
    }

    /// Free space below the minimum: pause writing (also before a development that would not be stored anyway).
    fn check_space(&self) -> bool {
        // a chosen place that is not there: nothing is written (and the background pauses)
        let ok = sysdirs::cache_root::usable() && crate::free(&self.dir()).unwrap_or(0) >= self.min_free;
        self.paused.store(!ok, Ordering::Relaxed);
        ok
    }

    fn write_with(&self, key: u64, level: u32, img: &RgbImage, developed: bool) -> bool {
        if !offline_enabled() && is_heavy(level) && self.is_protected(key) { return false; }
        let free = crate::free(&self.dir()).unwrap_or(0);
        if free < self.min_free || !sysdirs::cache_root::usable() {
            self.paused.store(true, Ordering::Relaxed);
            return false;
        }
        self.paused.store(false, Ordering::Relaxed);
        let Some(buf) = encode_jpeg(img, QUALITY) else { return false };
        let buf = if developed { with_mark(buf) } else { buf };
        // Reserve capacity while holding the inventory lock; disk I/O itself must not hold that lock.
        let reserved = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut reserved = 0;
            if let Some(limit) = offline_limit_bytes().filter(|_| is_heavy(level)) {
                if !st.offline_admits(key, level, OfflineSize::Actual(buf.len() as u64), limit) { return false; }
                if st.protected.contains(&key) {
                    let previous = st.files.get(&(key, level)).map_or(0, |e| e.bytes);
                    reserved = (buf.len() as u64).saturating_sub(previous);
                    st.offline_reserved += reserved;
                }
            }
            reserved
        };
        let target = self.path(key, level);
        if let Some(d) = target.parent() { let _ = sysdirs::cache_root::create_dir_all(d); }
        let tmp = target.with_extension("tmp");
        let written = std::fs::write(&tmp, &buf).is_ok() && std::fs::rename(&tmp, &target).is_ok();
        if !written { let _ = std::fs::remove_file(&tmp); }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.offline_reserved = st.offline_reserved.saturating_sub(reserved);
        if !written { return false; }
        st.clock += 1;
        let clock = st.clock;
        st.add((key, level), buf.len() as u64, clock);
        true
    }

    /// The original moved (new path → new key): its previews move along under the new key (rename within the cache, nothing
    /// is computed again). An entry already present under the new key stays. Returns: number of entries moved.
    pub fn rekey(&self, old: u64, new: u64) -> usize {
        if old == new {
            return 0;
        }
        self.levels_of(old).into_iter().filter(|&l| self.move_level(old, new, l, false)).count()
    }

    /// Move one stored level from `old` to `new` (rename within the cache, nothing is computed). An entry already
    /// under `new` stays and the moved one goes, unless `replace` (then the moved one takes its place).
    /// Returns: moved.
    fn move_level(&self, old: u64, new: u64, level: u32, replace: bool) -> bool {
        let (a, b) = (self.path(old, level), self.path(new, level));
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(e) = s.files.get(&(old, level)).map(|e| Entry { bytes: e.bytes, last: e.last }) else { return false };
        if !replace && (s.files.contains_key(&(new, level)) || b.exists()) {
            s.take((old, level));
            drop(s);
            let _ = std::fs::remove_file(&a);
            return false;
        }
        if let Some(d) = b.parent() {
            let _ = sysdirs::cache_root::create_dir_all(d);
        }
        if std::fs::rename(&a, &b).is_err() {
            return false;
        }
        s.take((old, level));
        s.add((new, level), e.bytes, e.last);
        true
    }

    /// Delete everything except the previews of unreachable photos (those of reachable photos on other drives are
    /// made again from the original). Returns: number removed.
    pub fn clear_unprotected(&self) -> usize {
        if !store_cleanup_allowed() {
            return 0;
        }
        // the files of this cache are only taken over by the migration ([`migrate`]): until it is complete nothing is
        // removed here (a preview of an offline photo could be the only view it has)
        if !migrate::done(self) {
            return 0;
        }
        let gone: Vec<(u64, u32)> = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let v: Vec<(u64, u32)> = s.files.keys().copied().filter(|k| !s.unreachable.contains(&k.0)).collect();
            for &k in &v {
                s.take(k);
            }
            v
        };
        for &(k, l) in &gone {
            let _ = std::fs::remove_file(self.path(k, l));
        }
        gone.len()
    }

    /// Tidy away previews of levels other than `small` and `large` (earlier levels, e.g. 256 or the former grid
    /// level 1024) and the large previews of photos on this Mac that do not show the development (camera JPEGs left over;
    /// a developed one, stored by the slideshow, stays). Missing previews of the chosen levels are first derived from a larger level present, without
    /// the original: the small one for every photo, the large one for protected photos. A superfluous preview of a
    /// protected photo (other drive, not reachable) only goes once the chosen level of its kind (small/large) exists,
    /// so such a photo never ends up without a view. `go_on` is asked between photos (stops early, e.g. when the
    /// levels changed again). Returns: (derived, removed).
    pub fn tidy_levels(&self, small: u32, large: u32, go_on: &dyn Fn() -> bool) -> (usize, usize) {
        // never before the migration has taken the old files over (see [`Cache::clear_unprotected`])
        if !store_cleanup_allowed() || !migrate::done(self) {
            return (0, 0);
        }
        let (per_key, protected) = {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut m: HashMap<u64, Vec<u32>> = HashMap::new();
            for &(k, l) in s.files.keys() {
                m.entry(k).or_default().push(l);
            }
            (m, s.protected.clone())
        };
        let (mut derived, mut removed) = (0, 0);
        for (key, levels) in per_key {
            if !go_on() {
                break;
            }
            let is_protected = protected.contains(&key);
            let mut have: Vec<u32> = levels.clone();
            for target in [small, large] {
                if have.contains(&target) || (target == large && !is_protected) {
                    continue;
                }
                let Some(src) = levels.iter().copied().filter(|&l| l > target).min() else { continue };
                let Some(b) = std::fs::read(self.path(key, src)).ok() else { continue };
                let marked = has_mark(&b);
                let Some(img) = jpeg_downscaled(&b, target) else { continue };
                if self.write_with(key, target, &downscale(img, target), marked) {
                    have.push(target);
                    derived += 1;
                }
            }
            for l in levels {
                // photos on this Mac keep only the small level (no offline copy) – and a developed large version the
                // slideshow stored (it shows the development in screen size; the cache limit trims it like any other)
                if l == small || (l == large && (is_protected || self.is_developed(key, l))) {
                    continue;
                }
                let replacement = if l <= SMALL_MAX { small } else { large };
                if is_protected && !have.contains(&replacement) {
                    continue;
                }
                self.remove(key, l);
                removed += 1;
            }
        }
        (derived, removed)
    }

    /// Delete everything.
    pub fn clear(&self) {
        if !store_cleanup_allowed() { return; }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for (k, st) in s.files.keys().copied().collect::<Vec<_>>() {
            let _ = std::fs::remove_file(self.path(k, st));
        }
        s.files.clear();
        s.sum_total = 0;
        s.large_files = 0;
        s.recount();
    }
}

/// Rough space for the offline copies of `photos` photos: the mean size of the offline copies present (once there
/// are at least 20 to go by), otherwise [`large_estimate`] of the level.
pub fn projected_offline(u: &Usage, photos: usize, level: u32) -> u64 {
    if level == OFF { return 0; }
    let per = if u.large_files >= 20 { (u.large + u.large_other) / u.large_files as u64 } else { large_estimate(level) };
    per * photos as u64
}

/// Do the offline copies still missing fit? `projected` (all), `present` (already there), `free` on the volume,
/// `min_free` must stay free. Returns the space they lack (`None`: they fit).
pub fn offline_shortfall(projected: u64, present: u64, free: u64, min_free: u64) -> Option<u64> {
    let missing = projected.saturating_sub(present);
    let usable = free.saturating_sub(min_free);
    (missing > usable).then(|| missing - usable)
}

/// Among the available levels, the one that serves `wanted` best: the smallest that is at least as large,
/// otherwise the largest.
pub fn best_level(available: &[u32], wanted: u32) -> Option<u32> {
    available.iter().copied().filter(|&l| l >= wanted).min().or_else(|| available.iter().copied().max())
}




pub use raw::rgb8::jpeg_downscaled;
/// Reading the embedded previews of photo files is shared with the engine (the browser's engine worker reads the grid
/// previews, `raw::file_preview`).
pub use raw::file_preview::{downscale, Meta};
pub(crate) use raw::file_preview::{crate_exif_date, exif_model, from_source, jpeg_or_full, orient, tiff_value, x3f as x3f_preview, MAX_RAW_PIXELS};




/// Minimal TIFF reader for the directories at the start of the file (DNG): entries of an IFD.
struct Tiff<'a> {
    b: &'a [u8],
    le: bool,
    /// file offset of `b[0]` (0 for a buffer from the start of the file; otherwise a piece read from further back)
    base: usize,
}

impl<'a> Tiff<'a> {
    fn new(b: &'a [u8]) -> Option<Self> {
        match b.get(0..4)? {
            b"II*\0" => Some(Tiff { b, le: true, base: 0 }),
            b"MM\0*" => Some(Tiff { b, le: false, base: 0 }),
            _ => None,
        }
    }
    /// `len` bytes at the file offset `o`
    fn bytes(&self, o: usize, len: usize) -> Option<&'a [u8]> {
        let o = o.checked_sub(self.base)?;
        self.b.get(o..o.checked_add(len)?)
    }
    fn u16_(&self, o: usize) -> Option<u16> {
        let x = self.bytes(o, 2)?;
        Some(if self.le { u16::from_le_bytes([x[0], x[1]]) } else { u16::from_be_bytes([x[0], x[1]]) })
    }
    fn u32_(&self, o: usize) -> Option<u32> {
        let x = self.bytes(o, 4)?;
        Some(if self.le { u32::from_le_bytes([x[0], x[1], x[2], x[3]]) } else { u32::from_be_bytes([x[0], x[1], x[2], x[3]]) })
    }
    /// numbers of an entry (SHORT or LONG, also several)
    fn numbers(&self, ifd: usize, tag: u16) -> Option<Vec<u32>> {
        for i in 0..self.u16_(ifd)? as usize {
            let e = ifd + 2 + i * 12;
            if self.u16_(e)? != tag {
                continue;
            }
            let (type_id, n) = (self.u16_(e + 2)?, self.u32_(e + 4)? as usize);
            let size = match type_id {
                3 => 2,
                4 | 13 => 4,
                _ => return None,
            };
            let start = if n * size <= 4 { e + 8 } else { self.u32_(e + 8)? as usize };
            return (0..n.min(64)).map(|k| if size == 2 { self.u16_(start + k * 2).map(u32::from) } else { self.u32_(start + k * 4) }).collect();
        }
        None
    }
    fn number(&self, ifd: usize, tag: u16) -> Option<u32> {
        self.numbers(ifd, tag)?.first().copied()
    }
    /// position of the 4-byte value field of an entry (offset or inline value), for any type
    fn field(&self, ifd: usize, tag: u16) -> Option<usize> {
        (0..self.u16_(ifd)? as usize).map(|i| ifd + 2 + i * 12).find(|&e| self.u16_(e) == Some(tag)).map(|e| e + 8)
    }
    /// text of an ASCII entry
    fn ascii(&self, ifd: usize, tag: u16) -> Option<String> {
        let f = self.field(ifd, tag)?;
        let n = self.u32_(f - 4)? as usize;
        let b = if n <= 4 { self.bytes(f, n)? } else { self.bytes(self.u32_(f)? as usize, n)? };
        Some(String::from_utf8_lossy(b).trim_end_matches('\0').trim().to_string())
    }
}

/// Orientation, camera and capture time from IFD0 of a TIFF-based RAW, applied to the preview `img`.
fn tiff_finish(t: &Tiff, ifd0: usize, img: RgbImage) -> (RgbImage, Meta) {
    let o = t.number(ifd0, 0x0112).unwrap_or(1);
    let camera = t.ascii(ifd0, 0x0110).filter(|s| !s.is_empty());
    let capture = t.number(ifd0, 0x8769).and_then(|exif| {
        // DateTimeOriginal in the EXIF IFD (ASCII, pointer to 20 bytes)
        let s = t.ascii(exif as usize, 0x9003)?;
        crate_exif_date(&s)
    });
    (orient(img, o as u16), Meta { width: None, height: None, capture, camera })
}

/// JPEG previews (offset, length) of IFD0 and its SubIFDs: JPEGInterchangeFormat 0x0201/0x0202 with Compression 6 or
/// without a Compression entry (Samsung SRW leaves it out). Also the IFDs chained after IFD0: Pentax PEF keeps its
/// full-size JPEG in IFD2 (IFD1 holds a 160 px thumbnail), not in a SubIFD.
fn tiff_jpegs(t: &Tiff, ifd0: usize) -> Vec<(u64, usize)> {
    let mut ifds = vec![ifd0];
    ifds.extend(t.numbers(ifd0, 330).unwrap_or_default().into_iter().map(|o| o as usize));
    let mut next = ifd0;
    for _ in 0..8 {
        let Some(n) = t.u16_(next).and_then(|n| t.u32_(next + 2 + n as usize * 12)).map(|o| o as usize) else { break };
        if n == 0 || ifds.contains(&n) {
            break;
        }
        ifds.push(n);
        next = n;
    }
    ifds.into_iter()
        .filter(|&ifd| matches!(t.number(ifd, 259), Some(6) | None))
        .filter_map(|ifd| Some((t.number(ifd, 0x0201)? as u64, t.number(ifd, 0x0202)? as usize)))
        .collect()
}

/// Of the JPEG candidates (offset, length) the smallest one that reaches `min` (long edge), decoded downscaled and
/// finished with the orientation, camera and time of IFD0.
fn smallest_jpeg(path: &Path, t: &Tiff, ifd0: usize, mut jpegs: Vec<(u64, usize)>, min: u32) -> Option<(RgbImage, Meta)> {
    use std::io::{Read, Seek, SeekFrom};
    jpegs.retain(|&(_, len)| len > 1000 && len <= 40 << 20);
    jpegs.sort_by_key(|&(_, len)| len);
    let mut f = std::fs::File::open(path).ok()?;
    for (off, len) in jpegs {
        // a little more than the stated length: the maker note preview of the NX300 is 133 bytes short, the decoder
        // ignores what follows the end of the image
        let mut jpeg = Vec::with_capacity(len + 1024);
        if f.seek(SeekFrom::Start(off)).is_err() || (&mut f).take(len as u64 + 1024).read_to_end(&mut jpeg).is_err() || jpeg.len() < len {
            continue;
        }
        let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(&jpeg));
        let Some(info) = d.read_info().ok().and_then(|_| d.info()) else { continue };
        if (info.width.max(info.height) as u32) < min {
            continue;
        }
        let Some(img) = jpeg_downscaled(&jpeg, min) else { continue };
        return Some(tiff_finish(t, ifd0, img));
    }
    None
}

/// Embedded preview of a RAW via rawler (only the header and preview JPEG are read,
/// the sensor data is not decoded). `min`: desired minimum size.
fn raw_preview(path: &Path, min: u32) -> Result<(RgbImage, Meta), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let fast = match crate::extension_format(ext) {
        Some("CR3") => cr3_fast(path, min),
        Some("DNG") => dng_fast(path, min),
        Some("NEF") => nef_fast(path, min),
        // ORF and the ORI frame of a high-resolution shot
        Some("ORF") => orf_fast(path, min),
        // other TIFF-based RAWs whose JPEG the RAW reader does not offer (Samsung SRW, Hasselblad 3FR, Mamiya/Leaf
        // MOS, Epson ERF …; Samsung SRW and Phase One IIQ have their own readers above): the same search for a JPEG in IFD0 and its SubIFDs as for NEF
        Some("SRW") => srw_fast(path, min),
        Some("IIQ") => iiq_fast(path, min),
        Some("3FR" | "MOS" | "ERF" | "DCR" | "KDC" | "MEF" | "PEF" | "ARW") => nef_fast(path, min),
        _ => None,
    };
    if let Some(r) = fast {
        return Ok(r);
    }
    // The embedded preview almost always lies in the first megabyte or the first few (CR2, ARW, NEF,
    // RAF, DNG …). Read only this start first; the whole file only if the preview is not completely
    // there. If a reference points behind the part read, the reader reports an error instead of partial data.
    // CRW (CIFF) keeps its directory at the end of the file: the start alone makes the RAW reader panic (caught, but
    // logged as a crash each time), so it reads the whole file right away
    let limits: &[usize] = if crate::extension_format(ext) == Some("CRW") { &[] } else { &[1 << 20, 6 << 20] };
    for &limit in limits {
        match read_header(path, limit) {
            Some((header, whole)) => {
                let src = rawler::rawsource::RawSource::new_from_shared_vec(std::sync::Arc::new(header)).with_path(path);
                if let Ok((img, m)) = from_source(&src, min) {
                    if img.width().max(img.height()) >= min || (whole && img.width().max(img.height()) * 2 >= min) {
                        if std::env::var_os("GRAINEO_PREVIEW_LOG").is_some() {
                            eprintln!("preview from the first {} MB: {}", limit >> 20, path.display());
                        }
                        return Ok((img, m));
                    }
                }
                if whole {
                    break;
                }
            }
            None => break,
        }
    }
    if std::env::var_os("GRAINEO_PREVIEW_LOG").is_some() {
        eprintln!("preview from the whole file: {}", path.display());
    }
    let src = rawler::rawsource::RawSource::new(path).map_err(|e| e.to_string())?;
    // no embedded preview at all (CRW, cinema DNG, some compact cameras) or only a tiny one for a large level (Leica
    // M8, Hasselblad 3FR: 320 px; PEF: 720 px): develop the sensor data roughly
    match from_source(&src, min) {
        Ok((img, m)) if img.width().max(img.height()) * 2 >= min => Ok((img, m)),
        Ok((img, m)) => Ok(decoded_preview(&src, min).unwrap_or((img, m))),
        // the RAW reader refuses the file (a camera newer than its list, a file cut short): any embedded JPEG of a
        // TIFF-based RAW, even one smaller than asked, still beats an empty tile
        Err(e) => decoded_preview(&src, min).or_else(|d| any_tiff_jpeg(path, min).ok_or(format!("{e}; {d}"))),
    }
}

/// Preview from the sensor data for RAWs without an embedded preview: the decoder's own simple development (scaling,
/// demosaic, white balance, camera matrix, crop) in linear sRGB, +1 EV as graineo's standard development starts, sRGB
/// curve, downscaled to `min`. Rough, but the tile is not empty; opening the photo develops it properly.
fn decoded_preview(src: &rawler::rawsource::RawSource, min: u32) -> Result<(RgbImage, Meta), String> {
    use rawler::decoders::RawDecodeParams;
    use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};
    let run = || -> Result<(RgbImage, Meta), String> {
        let dec = rawler::get_decoder(src).map_err(|e| e.to_string())?;
        let p = RawDecodeParams::default();
        let probe = dec.raw_image(src, &p, true).map_err(|e| e.to_string())?;
        if !probe.width.checked_mul(probe.height).is_some_and(|n| n > 0 && n <= MAX_RAW_PIXELS) {
            return Err("implausible image size".to_string());
        }
        let raw = dec.raw_image(src, &p, false).map_err(|e| e.to_string())?;
        let meta = dec.raw_metadata(src, &p).ok();
        let steps = [
            ProcessingStep::Rescale,
            ProcessingStep::Demosaic,
            ProcessingStep::FujiRotate,
            ProcessingStep::CropActiveArea,
            ProcessingStep::WhiteBalance,
            ProcessingStep::Calibrate,
            ProcessingStep::CropDefault,
        ];
        let (w, h, px): (usize, usize, Vec<[f32; 3]>) = match RawDevelop::new_with(&steps).develop_intermediate(&raw).map_err(|e| e.to_string())? {
            Intermediate::ThreeColor(p) => (p.dim().w, p.dim().h, p.data),
            Intermediate::Monochrome(p) => (p.dim().w, p.dim().h, p.data.iter().map(|&v| [v; 3]).collect()),
            Intermediate::FourColor(_) => return Err("vier Farben".into()),
        };
        let encode = |v: f32| {
            let v = (v * 2.0).clamp(0.0, 1.0);
            let e = if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            (e * 255.0 + 0.5) as u8
        };
        let rgb: Vec<u8> = px.iter().flat_map(|p| [encode(p[0]), encode(p[1]), encode(p[2])]).collect();
        let img = RgbImage::from_raw(w as u32, h as u32, rgb).ok_or("Bildgröße passt nicht")?;
        let img = downscale(img, min);
        let o = meta.as_ref().and_then(|m| m.exif.orientation).unwrap_or(1);
        let m = Meta {
            width: None,
            height: None,
            capture: meta.as_ref().and_then(|m| m.exif.date_time_original.clone().or(m.exif.create_date.clone())).and_then(|d| crate_exif_date(&d)),
            camera: exif_model(src).or_else(|| meta.as_ref().map(|m| if m.model.starts_with(&m.make) { m.model.clone() } else { format!("{} {}", m.make, m.model) })).filter(|s| !s.trim().is_empty()),
        };
        Ok((orient(img, o), m))
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).map_err(|_| "Leser abgestürzt".to_string())?
}

/// At most `limit` bytes from the start of the file; `true` if that is already the whole file.
fn read_header(path: &Path, limit: usize) -> Option<(Vec<u8>, bool)> {
    use std::io::Read;
    let mut b = Vec::with_capacity(limit);
    std::fs::File::open(path).ok()?.take(limit as u64).read_to_end(&mut b).ok()?;
    let whole = b.len() < limit;
    Some((b, whole))
}





/// Get the image from the file with at most `max` pixels edge length (upright, sRGB).
pub fn load(path: &Path, format: &str, max: u32) -> Result<(RgbImage, Meta), String> {
    // Apple Photos: the version of the photo graineo works with (what Photos shows), on this Mac or Photos' small one
    if format != "VIDEO" && crate::apple_photos::in_photos_library(path) {
        if let Some(shown) = crate::apple_versions::for_preview(path).filter(|p| p != path) {
            let f = crate::format_from_extension(&shown.to_string_lossy()).unwrap_or("JPG");
            return load(&shown, f, max);
        }
    }
    // a video from there, or nothing of the photo on this Mac: Apple's local preview file
    if crate::apple_photos::in_photos_library(path) && (format == "VIDEO" || !path.is_file()) {
        let m = path.ancestors().find(|a| a.extension().is_some_and(|e| e == "photoslibrary")).ok_or("Bibliothek nicht gefunden")?;
        let uuid = crate::apple_photos::uuid_from_path(path).ok_or("keine Kennung")?;
        let v = crate::apple_photos::preview_for(m, &uuid).ok_or("keine lokale Vorschau in Apple Fotos")?;
        let img = image::open(&v).map_err(|e| e.to_string())?.to_rgb8();
        return Ok((downscale(img, max), Meta::default()));
    }
    match format {
        "VIDEO" => Ok((downscale(crate::video::preview(path, max)?, max), Meta::default())),
        "X3F" | "X3I" => {
            // image size from the header of the largest embedded preview (camera output size, unrotated as with ImageIO)
            let size = x3f::read_image_size(path);
            Ok((downscale(x3f_preview(path, max)?, max), Meta { width: size.map(|s| s.0), height: size.map(|s| s.1), ..Meta::default() }))
        }
        f if crate::is_raw(f) => {
            let (img, m) = raw_preview(path, max)?;
            Ok((downscale(img, max), m))
        }
        _ => {
            #[cfg(target_os = "macos")]
            {
                // the embedded thumbnail (HEIC: 320 px) suffices for the small level – otherwise decode downscaled;
                // checked (TIFF) and under a time limit: damaged files made ImageIO hang (guarded_read.rs)
                let (w, h, rgb) = guarded_read::thumb(path, format, max)?;
                let e = crate::imageio::properties(path);
                let img = downscale(RgbImage::from_raw(w, h, rgb).ok_or("Bildgröße passt nicht")?, max);
                let m = e.map(|e| Meta { width: e.width, height: e.height, capture: e.capture, camera: e.camera }).unwrap_or_default();
                Ok((img, m))
            }
            #[cfg(not(target_os = "macos"))]
            {
                load_image_own(path, format, max)
            }
        }
    }
}

/// Preview of an image file without ImageIO (Windows, Linux; compiled everywhere for the tests).
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn load_image_own(path: &Path, format: &str, max: u32) -> Result<(RgbImage, Meta), String> {
    // JPEG: decode at the DCT scale nearest above the level (1/2 … 1/8) instead of all pixels – a 24 MP
    // JPEG took the full decode for every grid preview (tester feedback 1.7.0: about 0.7 s per photo)
    let bytes = if format == "JPG" { std::fs::read(path).ok() } else { None };
    let img = match bytes.as_deref().and_then(|b| Some((b, jpeg_downscaled(b, max)?))) {
        Some((b, img)) => Picture { image: downscale(img, max).into(), colour: picture_file::colour(picture_file::profile_of(b).as_deref(), false) },
        None => {
            let Picture { image, colour } = picture_file::open(path)?;
            // (the first step of `downscale`)
            Picture { image: if image.width().max(image.height()) > 3 * max { image.thumbnail(2 * max, 2 * max) } else { image }, colour }
        }
    };
    // small first, then its colours to sRGB
    let img = downscale(img.srgb8().ok_or("Bild nicht lesbar")?, max);
    let e = crate::imageio::properties(path);
    // upright by the file's EXIF orientation, as ImageIO's thumbnail on macOS (before, a JPEG/PNG/TIFF taken
    // in portrait showed lying on its side in the grid and the info panel)
    let o = e.as_ref().and_then(|e| e.orientation).and_then(|o| u16::try_from(o).ok()).unwrap_or(1);
    let m = e.map(|e| Meta { width: e.width, height: e.height, capture: e.capture, camera: e.camera }).unwrap_or_default();
    Ok((orient(img, o), m))
}

// ───────────────────────────────────────────── Developed previews (after editing, batch re-render of Lightroom-edited photos)

/// Folder of the developed previews (`<cache>/developed-grid/<file ID>-<level>.jpg`): what graineo's own development
/// of a photo shows (instead of the Lightroom export or camera JPEG). The generator takes them before decoding the file;
/// they are never evicted. Pure cache, can be regenerated by developing again.
pub fn developed_folder() -> PathBuf {
    crate::cache_folder().join("developed-grid")
}

fn developed_path(file: i64, level: u32) -> PathBuf {
    developed_folder().join(format!("{file}-{level}.jpg"))
}

/// The levels of the developed grid previews of a file, ascending.
pub fn developed_levels(file: i64) -> Vec<u32> {
    let mut v = developed_index().get(&file).cloned().unwrap_or_default();
    v.sort_unstable();
    v
}

/// Which levels exist per file (read from the folder, then kept up to date; read again when the place of the cache
/// changed).
fn developed_index() -> IndexGuard {
    static INDEX: Mutex<(u64, Option<HashMap<i64, Vec<u32>>>)> = Mutex::new((0, None));
    let mut g = INDEX.lock().unwrap_or_else(|e| e.into_inner());
    let generation = sysdirs::cache_root::generation();
    if g.1.is_none() {
        // the first reading of the process
        *g = (generation, Some(read_developed_index()));
    } else if g.0 != generation {
        // the place changed (switched, gone, back): the interface goes on with nothing, like a place that is not there;
        // a helper thread reads the folder and fills the index in (what was written meanwhile stays)
        *g = (generation, Some(HashMap::new()));
        sysdirs::thread::background("developed-index", move || {
            let read = read_developed_index();
            let mut g = INDEX.lock().unwrap_or_else(|e| e.into_inner());
            if g.0 == generation {
                let m = g.1.get_or_insert_with(HashMap::new);
                for (f, levels) in read {
                    let e = m.entry(f).or_default();
                    for l in levels {
                        if !e.contains(&l) {
                            e.push(l);
                        }
                    }
                }
            }
        });
    }
    IndexGuard(g)
}

/// The levels per file as the folder of the developed previews holds them.
fn read_developed_index() -> HashMap<i64, Vec<u32>> {
    let mut m: HashMap<i64, Vec<u32>> = HashMap::new();
    if sysdirs::cache_root::readable() {
        if let Ok(rd) = std::fs::read_dir(developed_folder()) {
            for e in rd.flatten() {
                let name = e.file_name();
                let Some((f, l)) = name.to_str().and_then(|n| n.strip_suffix(".jpg")).and_then(|n| n.split_once('-')) else { continue };
                if let (Ok(f), Ok(l)) = (f.parse::<i64>(), l.parse::<u32>()) {
                    m.entry(f).or_default().push(l);
                }
            }
        }
    }
    m
}

/// The levels per file, held while a caller looks at them.
struct IndexGuard(std::sync::MutexGuard<'static, (u64, Option<HashMap<i64, Vec<u32>>>)>);

impl std::ops::Deref for IndexGuard {
    type Target = HashMap<i64, Vec<u32>>;
    fn deref(&self) -> &Self::Target {
        self.0 .1.as_ref().expect("index read")
    }
}

impl std::ops::DerefMut for IndexGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0 .1.as_mut().expect("index read")
    }
}

/// The one rule for everything that tidies the previews by what the open library says (photos that are gone, reachable
/// or protected originals, limits, "empty"): it only runs on the real library. While a backup is viewed (or another
/// library is open) the open database lists other photos than the files of the shared stores belong to, so tidying
/// by it would remove the previews and offline copies of newer photos.
pub fn store_cleanup_allowed() -> bool {
    crate::backup_view::active().is_none() && crate::db_path() == crate::real_db_path()
}

/// Held while a preview goes into the folder of developed previews, so that the folder is not removed under it.
static DEVELOPED_FOLDER_STAYS: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// Remove the folder of developed previews if it is empty.
fn remove_empty_developed_folder() {
    let _alone = DEVELOPED_FOLDER_STAYS.write().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_dir(developed_folder());
}

/// Store a developed preview (JPEG, atomic). Returns: written.
pub fn write_developed(file: i64, level: u32, img: &RgbImage) -> bool {
    let target = developed_path(file, level);
    let part = target.with_extension("teil");
    let Some(buf) = encode_jpeg(img, DEVELOPED_QUALITY) else { return false };
    let _stays = DEVELOPED_FOLDER_STAYS.read().unwrap_or_else(|e| e.into_inner());
    let _ = sysdirs::cache_root::create_dir_all(developed_folder());
    if std::fs::write(&part, &buf).is_ok() && std::fs::rename(&part, &target).is_ok() {
        let mut ix = developed_index();
        let v = ix.entry(file).or_default();
        if !v.contains(&level) {
            v.push(level);
        }
        true
    } else {
        let _ = std::fs::remove_file(&part);
        false
    }
}

/// Remove developed previews of these levels (e.g. the outdated large one after a new edit).
pub fn remove_developed(file: i64, levels: &[u32]) {
    for &l in levels {
        let _ = std::fs::remove_file(developed_path(file, l));
    }
    if let Some(v) = developed_index().get_mut(&file) {
        v.retain(|l| !levels.contains(l));
    }
}

/// The file of a developed preview was removed by someone else: drop it from the index of levels.
pub fn forget_developed(file: i64, level: u32) {
    if let Some(v) = developed_index().get_mut(&file) {
        v.retain(|l| *l != level);
    }
}

/// Remove every developed preview of `file` (the photo is gone for good: its file id may be given to another photo),
/// and its merge result marker ([`clear_merge_result`]).
pub fn remove_all_developed(file: i64) {
    if !store_cleanup_allowed() { return; }
    let levels = developed_index().get(&file).cloned().unwrap_or_default();
    remove_developed(file, &levels);
    clear_merge_result(file);
}

// ───────────────────────────────────────────── Merge result marker (HDR)

/// Folder of the merge result markers: one empty file per merged photo (named by its library file ID) whose result
/// was made once. The merge code asks it whether a photo without a computed state ever had a result (then it is not
/// a leftover to drop). It lives in the data folder, not in the cache: the cleaning of the caches never takes it.
pub fn merge_result_folder() -> PathBuf {
    crate::data_dir().join("merge-results")
}

/// The markers in memory (read from the folder once, kept up to date; read again if the data folder is another one).
fn merge_results() -> std::sync::MutexGuard<'static, (PathBuf, HashSet<i64>)> {
    static INDEX: std::sync::OnceLock<Mutex<(PathBuf, HashSet<i64>)>> = std::sync::OnceLock::new();
    let mut g = INDEX.get_or_init(|| Mutex::new((PathBuf::new(), HashSet::new()))).lock().unwrap_or_else(|e| e.into_inner());
    let dir = merge_result_folder();
    if g.0 != dir {
        let files = std::fs::read_dir(&dir).map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str()?.parse::<i64>().ok()).collect()).unwrap_or_default();
        *g = (dir, files);
    }
    g
}

/// The merge of this photo has produced a result (its picture is stored as the small preview). Returns: the marker
/// is there; when it is not, nothing may be removed that stands for the result (the migration keeps the old file).
pub fn set_merge_result(file: i64) -> bool {
    let mut g = merge_results();
    let _ = std::fs::create_dir_all(&g.0);
    if std::fs::write(g.0.join(file.to_string()), b"").is_ok() {
        g.1.insert(file);
        true
    } else {
        g.1.contains(&file)
    }
}

/// Does the merged photo have a result: the marker, or (until the migration has moved them) an older developed preview
/// of its file?
pub fn has_merge_result(file: i64) -> bool {
    merge_results().1.contains(&file) || has_any_developed(file)
}

/// The marker goes (the photo is gone for good, or its merge is taken back).
pub fn clear_merge_result(file: i64) {
    if !store_cleanup_allowed() { return; }
    let mut g = merge_results();
    if g.1.remove(&file) {
        let _ = std::fs::remove_file(g.0.join(file.to_string()));
    }
}

/// [`remove_all_developed`] for every file of a removal from `library` (after its commit). The previews belong to the
/// app's own library: the file numbers of any other one are other photos, nothing is removed for them.
pub fn forget_files(library: &Path, files: &[i64]) {
    if library != crate::db_path() {
        return;
    }
    for &f in files {
        remove_all_developed(f);
    }
}

/// Remove every stored preview of these files and their virtual copies: they show another picture now (edited in Apple
/// Photos). Like [`forget_files`] only for the app's own library. Returns their images.
pub(crate) fn remove_of_files(db: &crate::db::Db, files: &[i64]) -> Vec<i64> {
    let mut images = Vec::new();
    if files.is_empty() || db.path != crate::db_path() {
        return images;
    }
    let store = standard_store();
    let Ok(mut st) = db.conn.prepare("SELECT id FROM image WHERE file = ?1") else { return images };
    for &file in files {
        remove_developed(file, &developed_levels(file));
        for image in st.query_map([file], |r| r.get::<_, i64>(0)).into_iter().flatten().flatten() {
            store.remove_all(image);
            let _ = std::fs::remove_file(last_view_folder().join(format!("{image}.jpg")));
            images.push(image);
        }
    }
    images
}

/// Photo on this Mac: remove its developed large previews (no offline copy here). The small level `small` is
/// derived from them first if it is missing, so the edit stays visible in the grid. Returns: number removed.
pub fn remove_developed_large(file: i64, small: u32) -> usize {
    let levels = developed_index().get(&file).cloned().unwrap_or_default();
    let large: Vec<u32> = levels.iter().copied().filter(|&l| is_heavy(l)).collect();
    if large.is_empty() {
        return 0;
    }
    if !levels.contains(&small) {
        match read_developed_best(file, small) {
            Some((img, true)) if write_developed(file, small, &img) => {}
            _ => return 0,
        }
    }
    remove_developed(file, &large);
    large.len()
}

/// Is a developed preview of exactly this level present?
pub fn has_developed(file: i64, level: u32) -> bool {
    developed_index().get(&file).is_some_and(|v| v.contains(&level))
}

/// Is a developed preview of any level present?
pub fn has_any_developed(file: i64) -> bool {
    developed_index().get(&file).is_some_and(|v| !v.is_empty())
}

/// Read a developed preview of exactly this level, if present.
pub fn read_developed(file: i64, level: u32) -> Option<RgbImage> {
    // a place that is not there is not read at all (a hanging network drive would hold the caller)
    if !sysdirs::cache_root::readable() {
        return None;
    }
    image::open(developed_path(file, level)).ok().map(|i| i.to_rgb8())
}

/// Developed preview for `level`: exactly this one, otherwise the best other level (reduced if larger).
/// `bool`: exact or at least as large as requested (may go into the store under this level).
pub fn read_developed_best(file: i64, level: u32) -> Option<(RgbImage, bool)> {
    if let Some(img) = read_developed(file, level) {
        return Some((img, true));
    }
    let levels = developed_index().get(&file).cloned().unwrap_or_default();
    let other = best_level(&levels.into_iter().filter(|&l| l != level).collect::<Vec<_>>(), level)?;
    let img = read_developed(file, other)?;
    Some((downscale(img, level), other >= level))
}

/// A job for the generator.
#[derive(Clone, Debug)]
pub struct Job {
    pub file: i64,
    pub path: PathBuf,
    pub format: String,
    pub key: u64,
    pub level: u32,
    /// orientation according to the library (e.g. rotated in Lightroom); if it differs from the file, the preview is rotated afterwards
    pub orientation: Option<i64>,
    /// the photo's image ID (a virtual copy has its own): its previews are kept in the store by image ID
    /// ([`store::Store`]); <= 0 = none (a folder viewed without the library, tools, tests): the store then uses the
    /// stand-in ID of `key` ([`Job::store_id`])
    pub image: i64,
    /// a virtual copy: the developed previews of its file belong to the original, not to it
    pub copy: bool,
}

impl Job {
    /// The ID the previews of this job are stored under ([`store::store_id`]).
    pub fn store_id(&self) -> i64 {
        store::store_id(self.image, self.key)
    }
}

/// Makes the previews of a [`Generator`] elsewhere: the browser's computing core reached by message (the engine's
/// `Job::PreviewLoad`), where the interface has no threads. `done` gets the preview as [`load_upright`] makes it; it
/// may be called from any thread, also before `make` returns.
pub trait Maker: Send + Sync {
    fn make(&self, job: Job, done: Box<dyn FnOnce(Result<(RgbImage, Meta), String>) + Send>);
}

/// Previews a [`Maker`] makes at the same time.
/// Two (three before 17.12.2026): each read holds a whole RAW file and its decoded preview in the computing core, whose
/// memory never shrinks; measured in Chrome, three at once let a pass over a large folder grow the page past 2 GB.
const MAKER_PARALLEL: usize = 2;

/// Clockwise quarter turns of an EXIF orientation (pure rotations only, no mirroring).
pub fn quarter(o: i64) -> Option<u8> {
    match o {
        1 => Some(0),
        6 => Some(1),
        3 => Some(2),
        8 => Some(3),
        _ => None,
    }
}

pub use photo_meta::orientation::{exif_orientation, exif_quarters};

/// By how many quarter turns the preview (already made upright according to the file) must be rotated so that
/// it matches the orientation in the library (e.g. a rotation from Lightroom). Reads only the
/// properties of the file, and only if the library knows a rotation at all.
pub fn extra_rotation(path: &Path, format: &str, library_orientation: Option<i64>) -> u8 {
    let Some(expected) = library_orientation.and_then(quarter) else { return 0 };
    if !follows_library_orientation(format) {
        return 0;
    }
    let file = crate::imageio::properties(path).map_or(1, |e| e.orientation.map_or(1, i64::from));
    let Some(actual) = quarter(file) else { return 0 };
    (expected + 4 - actual) % 4
}

/// Does the preview of this format follow a rotation from the library? Not videos, and not X3F/X3I: their
/// previews stand upright by the camera's own orientation (header), which the library takes over unchanged.
pub fn follows_library_orientation(format: &str) -> bool {
    !matches!(format, "VIDEO" | "X3F" | "X3I")
}

/// The one rotation of previews (also used to turn stored ones, [`turn`]).
pub use raw::rgb8::rotate;

/// [`load`] turned to the library's orientation (`library_orientation`, e.g. a rotation from Lightroom): the photo
/// as the grid shows it before any development. The one place that applies the library orientation to a decoded
/// preview (generator, face images, remote access).
pub fn load_upright(path: &Path, format: &str, max: u32, library_orientation: Option<i64>) -> Result<(RgbImage, Meta), String> {
    let (img, meta) = load(path, format, max)?;
    Ok((rotate(img, extra_rotation(path, format, library_orientation)), meta))
}

/// Result: image in the requested level (only for visible jobs) and extra knowledge.
pub struct Outcome {
    pub file: i64,
    /// image ID of the job (0 = none)
    pub image_id: i64,
    pub key: u64,
    pub level: u32,
    pub image: Option<RgbImage>,
    pub meta: Option<Meta>,
    pub error: Option<String>,
}

struct Inner {
    cache: Arc<Cache>,
    /// who makes the previews: `None` = the worker threads of this generator, else a [`Maker`] (shown jobs only,
    /// nothing stored in the cache)
    maker: Option<Arc<dyn Maker>>,
    /// one job before all others (large preview of the single image); not replaced by [`Generator::visible`]
    urgent: Mutex<Option<Job>>,
    front: Mutex<VecDeque<Job>>,
    /// after the visible ones: large previews of the next images while paging (returned like visible ones)
    ahead: Mutex<VecDeque<Job>>,
    /// before the background, independent of its switch: previews right after an import (from the card), stand-ins
    /// of an offline copy to develop (seen in the single image); then the background (the rest of the library).
    /// Grid previews before offline copies, the open work counted once per preview (preview/backlog.rs)
    backlog: Mutex<backlog::Backlog>,
    /// jobs whose development failed in this run, by key (not tried again until the next start or
    /// [`Generator::develop_again`])
    failed: Mutex<HashMap<u64, Job>>,
    running: Mutex<HashSet<(u64, u32)>>,
    /// shown jobs whose last attempt failed: attempts so far, when to try again (`None`: given up until the next
    /// start) and the job ([`RETRY_DELAYS`]; a short NAS outage recovers by itself)
    retry: Mutex<HashMap<(u64, u32), (usize, Option<sysdirs::clock::Instant>, Job)>>,
    /// shown jobs reading their original right now (not a cache hit): at most workers − 1, so a cache hit never
    /// waits behind slow reads (NAS, large RAWs)
    reading_shown: AtomicUsize,
    /// keep a worker for cache hits (tests; see [`shown_order`])
    keep_reader: AtomicBool,
    /// of those: run for the background (they hand back no image)
    running_back: Mutex<HashSet<(u64, u32)>>,
    /// number of workers (0 in tests without threads)
    workers: AtomicUsize,
    /// worker threads still running; with no handle left ([`Generator`] and its clones dropped) an idle worker ends
    workers_alive: AtomicUsize,
    signal: Condvar,
    wait_for: Mutex<()>,
    outcomes: Mutex<Vec<Outcome>>,
    wake: Box<dyn Fn(bool) + Send + Sync>,
    pub background: AtomicBool,
    generated: AtomicUsize,
    error: AtomicUsize,
    /// background jobs of a large level running right now (at most one, so visible tiles always find a free worker)
    heavy_running: AtomicUsize,
    /// how many background jobs of a large level may run at the same time (1; the app allows 2 while it is idle)
    heavy_limit: AtomicUsize,
    /// catch-up mode for many missing previews ([`Generator::set_bulk`])
    bulk: AtomicBool,
    /// total generation compute time (µs) – for measurement
    time_us: AtomicU64,
}

/// Background threads for thumbnails (a clone is another handle to the same threads and queues).
#[derive(Clone)]
pub struct Generator {
    inner: Arc<Inner>,
}

impl Inner {
    fn new(cache: Arc<Cache>, wake: Box<dyn Fn(bool) + Send + Sync>) -> Inner {
        Inner {
            cache,
            maker: None,
            urgent: Mutex::new(None),
            front: Mutex::new(VecDeque::new()),
            ahead: Mutex::new(VecDeque::new()),
            backlog: Mutex::new(backlog::Backlog::default()),
            failed: Mutex::default(),
            running: Mutex::new(HashSet::new()),
            retry: Mutex::new(HashMap::new()),
            reading_shown: AtomicUsize::new(0),
            keep_reader: AtomicBool::new(false),
            running_back: Mutex::new(HashSet::new()),
            workers: AtomicUsize::new(0),
            workers_alive: AtomicUsize::new(0),
            signal: Condvar::new(),
            wait_for: Mutex::new(()),
            outcomes: Mutex::new(Vec::new()),
            wake,
            background: AtomicBool::new(false),
            generated: AtomicUsize::new(0),
            error: AtomicUsize::new(0),
            heavy_running: AtomicUsize::new(0),
            heavy_limit: AtomicUsize::new(1),
            bulk: AtomicBool::new(false),
            time_us: AtomicU64::new(0),
        }
    }
}

impl Generator {
    /// `threads`: number of workers; `wake` is called after each result (e.g. redraw), with `true` for a visible
    /// tile (wanted at once) and `false` for background work (a redraw within a second is enough).
    pub fn new(cache: Arc<Cache>, threads: usize, wake: Box<dyn Fn(bool) + Send + Sync>) -> Generator {
        GENERATOR_START.get_or_init(sysdirs::clock::Instant::now);
        let inner = Arc::new(Inner::new(cache, wake));
        inner.workers.store(threads.max(1), Ordering::Relaxed);
        for i in 0..threads.max(1) {
            let inn = inner.clone();
            inner.workers_alive.fetch_add(1, Ordering::SeqCst);
            if std::thread::Builder::new().name(format!("vorschau-{i}")).spawn(move || workers(inn, i)).is_err() {
                inner.workers_alive.fetch_sub(1, Ordering::SeqCst);
            }
        }
        Generator { inner }
    }

    /// A generator whose previews a [`Maker`] makes (browser): no threads here; shown jobs (urgent, visible, ahead) go
    /// to the maker as they are queued, their results come back through [`Generator::fetch`] like the workers' ones.
    pub fn with_maker(cache: Arc<Cache>, maker: Arc<dyn Maker>, wake: Box<dyn Fn(bool) + Send + Sync>) -> Generator {
        GENERATOR_START.get_or_init(sysdirs::clock::Instant::now);
        let mut inner = Inner::new(cache, wake);
        inner.maker = Some(maker);
        inner.workers.store(1, Ordering::Relaxed);
        Generator { inner: Arc::new(inner) }
    }

    pub fn cache(&self) -> &Arc<Cache> {
        &self.inner.cache
    }

    /// Visible jobs (replace the previous ones; order = priority).
    pub fn visible(&self, jobs: Vec<Job>) {
        *self.inner.front.lock().unwrap_or_else(|e| e.into_inner()) = jobs.into();
        self.inner.signal.notify_all();
        pump(&self.inner);
    }

    /// Jobs after the visible ones, returned like them (large previews of the next images while paging); replace
    /// the previous ones.
    pub fn ahead(&self, jobs: Vec<Job>) {
        *self.inner.ahead.lock().unwrap_or_else(|e| e.into_inner()) = jobs.into();
        self.inner.signal.notify_all();
        pump(&self.inner);
    }

    /// One job before all visible ones (e.g. the large preview of the photo in the single image view);
    /// a later call replaces it.
    pub fn urgent(&self, job: Job) {
        *self.inner.urgent.lock().unwrap_or_else(|e| e.into_inner()) = Some(job);
        self.inner.signal.notify_all();
        pump(&self.inner);
    }

    /// [`Generator::urgent`] unless another urgent job still waits (it is never pushed out): was it taken?
    pub fn urgent_if_free(&self, job: Job) -> bool {
        {
            let mut slot = self.inner.urgent.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_some() {
                return false;
            }
            *slot = Some(job);
        }
        self.inner.signal.notify_all();
        pump(&self.inner);
        true
    }

    /// Jobs to do soon, before the background and even with it switched off (e.g. right after an import: from the
    /// file on the card, under the key of the copy). Added at the end; never replaced by [`Generator::background`].
    pub fn soon(&self, jobs: Vec<Job>) {
        let jobs = jobs.into_iter().filter(|j| background_level_allowed(offline_enabled(), j.level));
        self.inner.backlog.lock().unwrap_or_else(|e| e.into_inner()).push_soon(jobs);
        self.inner.signal.notify_all();
    }

    /// What kept the photo at `path` from being developed is gone (its neural denoising is there now): its offline
    /// copies that failed for that are made soon.
    pub fn develop_again(&self, path: &Path) {
        let mut failed = self.inner.failed.lock().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<u64> = failed.iter().filter(|(_, j)| j.path == path).map(|(k, _)| *k).collect();
        let jobs: Vec<Job> = keys.iter().filter_map(|k| failed.remove(k)).collect();
        drop(failed);
        if !jobs.is_empty() {
            self.soon(jobs);
        }
    }

    /// Jobs to do soon still open.
    pub fn open_soon(&self) -> usize {
        self.inner.backlog.lock().unwrap_or_else(|e| e.into_inner()).soon_len()
    }

    /// Background jobs (the rest of the library, generation only without returning the image). The list was made in
    /// another thread a moment ago: what was made meanwhile is left out.
    pub fn background(&self, jobs: Vec<Job>) {
        let inn = &self.inner;
        let jobs = jobs.into_iter().filter(|j| background_level_allowed(offline_enabled(), j.level)).collect();
        inn.backlog.lock().unwrap_or_else(|e| e.into_inner()).set_back(jobs, &|a| to_do(inn, a));
        self.inner.signal.notify_all();
    }

    pub fn background_on(&self, old_name: bool) {
        self.inner.background.store(old_name, Ordering::Relaxed);
        self.inner.signal.notify_all();
    }

    pub fn background_running(&self) -> bool {
        self.inner.background.load(Ordering::Relaxed)
    }

    /// Background jobs of a large level (offline copies) allowed at the same time (at least 1). While the user works
    /// one is enough; when nothing happens, a second one uses the time the first spends reading and decoding.
    pub fn set_heavy_limit(&self, n: usize) {
        if self.inner.heavy_limit.swap(n.max(1), Ordering::SeqCst) < n {
            self.inner.signal.notify_all();
        }
    }

    /// Catch-up mode: background jobs run at utility priority without the pause between photos (many previews
    /// missing and nobody working; switched off again as soon as the user works or the backlog is small).
    pub fn set_bulk(&self, on: bool) {
        self.inner.bulk.store(on, Ordering::Relaxed);
    }

    /// Previews still to make off the screen (soon and background, each preview once, without the ones made
    /// meanwhile), split into grid previews (small levels) and offline copies (large level, a development each for
    /// a RAW): `(previews, offline copies)`.
    pub fn open_split(&self) -> (usize, usize) {
        let (small, large) = self.inner.backlog.lock().unwrap_or_else(|e| e.into_inner()).open();
        (small, if offline_enabled() { large } else { 0 })
    }

    /// Previews still to make off the screen.
    pub fn open_set(&self) -> usize {
        let (light, heavy) = self.open_split();
        light + heavy
    }

    /// (generated, errors, mean time per image in ms)
    pub fn counter(&self) -> (usize, usize, f64) {
        let n = self.inner.generated.load(Ordering::Relaxed);
        let us = self.inner.time_us.load(Ordering::Relaxed);
        (n, self.inner.error.load(Ordering::Relaxed), if n > 0 { us as f64 / n as f64 / 1000.0 } else { 0.0 })
    }

    /// One line of the queue state for measurements (`GRAINEO_PREVIEW_TRACE`, library_ui.rs): generated, errors,
    /// queued soon/back (light, heavy), running (all, heavy), bulk.
    pub fn trace_line(&self) -> String {
        let inn = &self.inner;
        let [(soon_light, soon_heavy), (back_light, back_heavy)] = inn.backlog.lock().unwrap_or_else(|e| e.into_inner()).queued();
        let (open_light, open_heavy) = self.open_split();
        let (cached, files) = inn.cache.occupied();
        format!(
            "generated {} developed {} errors {} open {open_light}/{open_heavy} soon {soon_light}/{soon_heavy} back {back_light}/{back_heavy} running {} heavy {} bulk {} paused {} cache_files {files} cache_mb {}",
            inn.generated.load(Ordering::Relaxed),
            DEVELOPMENTS.load(Ordering::Relaxed),
            inn.error.load(Ordering::Relaxed),
            inn.running.lock().unwrap_or_else(|e| e.into_inner()).len(),
            inn.heavy_running.load(Ordering::SeqCst),
            inn.bulk.load(Ordering::Relaxed),
            inn.cache.paused(),
            cached >> 20
        )
    }

    /// Fetch finished results.
    pub fn fetch(&self) -> Vec<Outcome> {
        std::mem::take(&mut *self.inner.outcomes.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// With a [`Maker`]: hand the next shown jobs to it while fewer than [`MAKER_PARALLEL`] are out (urgent first, then
/// visible, then ahead; one already out is not sent twice). Its answer becomes an [`Outcome`] and sends the next.
fn pump(inn: &Arc<Inner>) {
    let Some(maker) = inn.maker.clone() else { return };
    loop {
        let next = {
            let mut running = inn.running.lock().unwrap_or_else(|e| e.into_inner());
            if running.len() >= MAKER_PARALLEL {
                return;
            }
            let free = |a: &Job| !running.contains(&(a.key, a.level));
            let mut urgent = inn.urgent.lock().unwrap_or_else(|e| e.into_inner());
            let picked = match urgent.take() {
                Some(a) if free(&a) => Some(a),
                Some(a) => {
                    *urgent = Some(a);
                    None
                }
                None => None,
            };
            drop(urgent);
            let picked = picked.or_else(|| {
                [&inn.front, &inn.ahead].into_iter().find_map(|q| {
                    let mut v = q.lock().unwrap_or_else(|e| e.into_inner());
                    let n = v.iter().position(|a| free(a))?;
                    v.remove(n)
                })
            });
            let Some(a) = picked else { return };
            running.insert((a.key, a.level));
            a
        };
        let (back, job) = (inn.clone(), next.clone());
        let t = sysdirs::clock::Instant::now();
        maker.make(
            next,
            Box::new(move |r| {
                back.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&(job.key, job.level));
                let mut out = Outcome { file: job.file, image_id: job.image, key: job.key, level: job.level, image: None, meta: None, error: None };
                match r {
                    Ok((img, meta)) => {
                        out.image = Some(for_tile(img, job.level));
                        out.meta = Some(meta);
                        back.generated.fetch_add(1, Ordering::Relaxed);
                        back.time_us.fetch_add(t.elapsed().as_micros() as u64, Ordering::Relaxed);
                    }
                    Err(e) => {
                        back.error.fetch_add(1, Ordering::Relaxed);
                        out.error = Some(e);
                    }
                }
                note_shown_result(&back, &job, out.error.is_none());
                back.outcomes.lock().unwrap_or_else(|e| e.into_inner()).push(out);
                (back.wake)(true);
                pump(&back);
            }),
        );
    }
}

/// Does a background job still have something to do: the preview is missing, or the offline copy of a RAW is only
/// the camera JPEG (stand-in) and its development has not failed in this run.
fn to_do(inn: &Inner, a: &Job) -> bool {
    if !background_level_allowed(offline_enabled(), a.level) || !inn.cache.offline_can_generate(a.key, a.level) { return false; }
    if inn.cache.is_unreadable(a.key) {
        return false;
    }
    if !job_has(&inn.cache, a, a.level) {
        return true;
    }
    is_heavy(a.level) && develops(&a.format) && !inn.failed.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&a.key) && !job_is_developed(&inn.cache, a, a.level)
}

/// Where a job came from (what it may cause afterwards).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// [`Generator::urgent`]: the large preview of the photo opened in the single image view
    Urgent,
    /// visible tiles and jobs ahead (paging, the fields of a comparison)
    Shown,
    /// soon (right after an import the user started, a development seen in the single image): generation only
    Soon,
    /// background: generation only
    Back,
}

/// Waits before a failed shown preview is tried again; after the last one it stays failed until the next start.
const RETRY_DELAYS: [std::time::Duration; 4] =
    [std::time::Duration::from_secs(2), std::time::Duration::from_secs(5), std::time::Duration::from_secs(15), std::time::Duration::from_secs(30)];

/// After a shown job: success forgets earlier failures, a failure plans the next attempt (or gives up).
fn note_shown_result(inn: &Inner, a: &Job, ok: bool) {
    let mut retry = inn.retry.lock().unwrap_or_else(|e| e.into_inner());
    if ok {
        retry.remove(&(a.key, a.level));
        return;
    }
    // failed for good (damaged file): no further attempts
    if inn.cache.is_unreadable(a.key) {
        retry.insert((a.key, a.level), (RETRY_DELAYS.len(), None, a.clone()));
        return;
    }
    let attempts = retry.get(&(a.key, a.level)).map_or(0, |e| e.0) + 1;
    let due = RETRY_DELAYS.get(attempts - 1).map(|d| sysdirs::clock::Instant::now() + *d);
    retry.insert((a.key, a.level), (attempts, due, a.clone()));
}

/// Test aid for measurements (only with `GRAINEO_DATA_DIR`): `GRAINEO_TEST_SHOWN_ORDER=fifo` takes shown jobs strictly
/// in the order of the queue (before 1.8), `reserve` prefers cache hits and keeps a worker for them; default: hits
/// first, reads may use every worker. Returns (prefer hits, keep a worker).
///
/// Measured (grid_bench, 1200 photos, half of them cached, reads slowed to 300 ms): placeholders while scrolling
/// 41 % (fifo) → 25 % (hits) / 23 % (reserve); but keeping a worker made complete screens after jumps 29 % slower
/// (hits: 7 %), so the default does not keep one.
fn shown_order() -> (bool, bool) {
    static ORDER: std::sync::OnceLock<(bool, bool)> = std::sync::OnceLock::new();
    *ORDER.get_or_init(|| {
        let v = std::env::var_os("GRAINEO_DATA_DIR").and_then(|_| std::env::var("GRAINEO_TEST_SHOWN_ORDER").ok());
        match v.as_deref() {
            Some("fifo") => (false, false),
            Some("reserve") => (true, true),
            _ => (true, false),
        }
    })
}

fn nearest(inn: &Inner) -> Option<(Job, Origin)> {
    let workers = inn.workers.load(Ordering::Relaxed);
    // shown jobs reading their original leave one worker for cache hits (512 px JPEG, milliseconds)
    let (hits_first, reserve) = shown_order();
    let reserve = reserve || inn.keep_reader.load(Ordering::Relaxed);
    let reads_full = reserve && workers >= 2 && inn.reading_shown.load(Ordering::SeqCst) >= workers - 1;
    let mut retry = inn.retry.lock().unwrap_or_else(|e| e.into_inner());
    let running = inn.running.lock().unwrap_or_else(|e| e.into_inner());
    // A shown job waits while the same preview is being made for another shown job (that one hands the image back).
    // One being made for the background hands back no image and runs at the lowest priority: the shown job is made
    // anyway. Before, a shown job in either case was dropped and the filmstrip of a viewed folder kept its placeholders.
    let blocked = {
        let back = inn.running_back.lock().unwrap_or_else(|e| e.into_inner());
        move |a: &Job| running.contains(&(a.key, a.level)) && !back.contains(&(a.key, a.level))
    };
    {
        let mut urgent = inn.urgent.lock().unwrap_or_else(|e| e.into_inner());
        if urgent.as_ref().is_some_and(|a| !blocked(a)) {
            return urgent.take().map(|a| (a, Origin::Urgent));
        }
    }
    // a failed shown job is due again (the queues skip it while it waits or after giving up)
    if !reads_full {
        let now = sysdirs::clock::Instant::now();
        if let Some(e) = retry.values_mut().find(|e| e.1.is_some_and(|t| t <= now) && !blocked(&e.2)) {
            // the outcome plans the next attempt; until then it is not picked again
            e.1 = Some(now + std::time::Duration::from_secs(3600));
            return Some((e.2.clone(), Origin::Shown));
        }
    }
    let waiting = |a: &Job| retry.contains_key(&(a.key, a.level));
    for queue in [&inn.front, &inn.ahead] {
        let mut v = queue.lock().unwrap_or_else(|e| e.into_inner());
        // cache hits first, in the order of the queue (the leading edge of the scroll stays first among them); a
        // job reading its original only while a worker stays free for them
        let hit = if !hits_first { None } else { v.iter().position(|a| !blocked(a) && !waiting(a) && job_has(&inn.cache, a, a.level)) };
        let pick = hit.or_else(|| if reads_full { None } else { v.iter().position(|a| !blocked(a) && !waiting(a)) });
        if let Some(n) = pick {
            return v.remove(n).map(|a| (a, Origin::Shown));
        }
    }
    drop(blocked);
    drop(retry);
    let running = inn.running.lock().unwrap_or_else(|e| e.into_inner());
    if inn.cache.paused_now() {
        return None;
    }
    // one worker always stays free for shown jobs (background jobs of a RAW can take seconds each)
    if workers >= 2 && running.len() >= workers - 1 {
        return None;
    }
    // grid previews first (soon, then the rest of the library if switched on), then offline copies while a slot for
    // one is free (at most one at a time, two while the user is idle)
    let background = inn.background.load(Ordering::Relaxed);
    let slot = inn.heavy_running.load(Ordering::SeqCst) < inn.heavy_limit.load(Ordering::SeqCst).max(1);
    let allowed = backlog::Allowed {
        // the background lane (rest of the library, offline copies) asks the planner; shown jobs above and "soon" (an
        // import the user started) do not
        back: background && lane_may_run(Chore::Raster),
        heavy_back: background && slot && lane_may_run(Chore::Offline),
        heavy: slot,
    };
    let next = inn.backlog.lock().unwrap_or_else(|e| e.into_inner()).next(allowed, &|a| running.contains(&(a.key, a.level)), &|a| to_do(inn, a));
    // the slot is taken here, under the lock of `running` every worker picks under: counted only afterwards in the
    // worker, two workers could both see a free slot (three offline copies at a limit of two were measured)
    if next.as_ref().is_some_and(|(a, _)| is_heavy(a.level)) {
        inn.heavy_running.fetch_add(1, Ordering::SeqCst);
    }
    next.map(|(a, from)| (a, if from == backlog::From::Soon { Origin::Soon } else { Origin::Back }))
}

/// May the background lane take a piece of `c`? Without open work only the pause counts: the question itself would take
/// a turn from the other chores.
fn lane_may_run(c: Chore) -> bool {
    if crate::upkeep::open(c) > 0 { crate::upkeep::may_run(c).is_ok() } else { crate::upkeep::gate().is_ok() && !crate::upkeep::chore_paused(c) }
}

/// After a shown job of a large level left the camera JPEG standing in for a RAW: develop it soon? Only for the photo
/// opened in the single image view: fields of a comparison and photos read ahead
/// keep the camera JPEG (a Quattro X3F costs about a minute of processor each, which went on long after closing the
/// comparison).
fn develop_soon_after(origin: Origin) -> bool {
    origin == Origin::Urgent
}


/// Run the current thread at low priority (macOS: QoS utility, below the UI; only `BACKGROUND` would keep it on the efficiency cores), e.g. for previews made while
/// a move runs.
pub fn low_priority_thread() {
    low_priority();
}

/// Run the current thread at the lowest priority (macOS: QoS background – efficiency cores, throttled disk and network
/// access), for work nobody waits for (e.g. looking for folders not in the catalog).
pub fn background_priority_thread() {
    pools::platform::background_priority();
}

fn low_priority() {
    // QOS_CLASS_UTILITY: below the UI (visible tiles still come quickly; `BACKGROUND` would also throttle them)
    pools::platform::set_priority(pools::platform::Priority::Utility);
}

/// The store kind of a level: the small level (grid, placeholder) or the offline copy.
pub fn kind_of(level: u32) -> store::Kind {
    if is_heavy(level) { store::Kind::Offline } else { store::Kind::Small }
}

/// Does the store (or, for older files, the cache by key) hold this level of the job's photo?
fn job_has(cache: &Cache, a: &Job, level: u32) -> bool {
    if !sysdirs::cache_root::readable() {
        return mem_tiles::has(a.store_id(), is_heavy(level));
    }
    cache.store().has(a.store_id(), kind_of(level)) || cache.has(a.key, level)
}

/// Does the stored preview of this level show the development?
fn job_is_developed(cache: &Cache, a: &Job, level: u32) -> bool {
    if let Some(m) = cache.store().mark(a.store_id(), kind_of(level)) {
        return m.look == store::Look::Developed;
    }
    cache.is_developed(a.key, level)
}

/// Read the stored preview of this level (store first, then the older cache).
fn job_read(cache: &Cache, a: &Job, level: u32) -> Option<RgbImage> {
    if !sysdirs::cache_root::readable() {
        return mem_tiles::get(a.store_id(), is_heavy(level));
    }
    if let Some((img, _)) = cache.store().read(a.store_id(), kind_of(level)) {
        return Some(img);
    }
    cache.read(a.key, level)
}

/// Store the preview of a job (with a large level also the small one if missing); `marked`: it shows the development.
/// It always goes into the store: by image ID, for a photo outside the library by the stand-in ID of its key.
fn store(cache: &Cache, a: &Job, img: &RgbImage, marked: bool) {
    // the place of the cache is not there: nothing is written; a small picture (a tile on screen) is kept in memory
    if !sysdirs::cache_root::usable() {
        if !is_heavy(a.level) {
            mem_tiles::put(a.store_id(), false, img);
        }
        return;
    }
    let small_level = small();
    let (st, id) = (cache.store(), a.store_id());
    let mark = if marked { store::Mark { look: store::Look::Developed, fp: None, src: None, rev: 0 } } else { store::Mark::camera(None) };
    if offline_enabled() || !is_heavy(a.level) || crate::platform::needs_no_offline_copy(&a.path) {
        st.write(id, kind_of(a.level), img, &mark, store::Space::Keep);
    }
    if a.level > small_level && !st.has(id, store::Kind::Small) {
        st.write(id, store::Kind::Small, &downscale(img.clone(), small_level), &mark, store::Space::Keep);
    }
}

/// Offline copies developed in this run (measurements, `GRAINEO_PREVIEW_TRACE`).
static DEVELOPMENTS: AtomicUsize = AtomicUsize::new(0);

/// Make the preview of a job and store it (a developed preview takes precedence over decoding the file; with a large
/// level the small one is stored along if missing). `develop` (background): the offline copy of a RAW/X3F is the
/// development in this level – if it fails, a camera JPEG present stays, otherwise one is stored as a stand-in.
/// Returns: the image and extra knowledge from decoding.
fn produce(cache: &Cache, a: &Job, develop: bool) -> Result<(RgbImage, Option<Meta>), String> {
    // a developed preview (after editing, batch) takes precedence over decoding the file
    // (the store by image ID first; the developed grid previews of the older stores belong to the file, so not to a copy)
    let stored_dev = cache.store().read(a.store_id(), kind_of(a.level)).filter(|(_, m)| m.look == store::Look::Developed).map(|(img, _)| img);
    let from_store_dev = stored_dev.is_some();
    let developed = match stored_dev {
        Some(img) => Some((img, true)),
        None if a.copy => None,
        None => read_developed_best(a.file, a.level),
    };
    if develop && is_heavy(a.level) && develops(&a.format) {
        if let Some((img, true)) = developed {
            if !from_store_dev {
                store(cache, a, &img, true);
            }
            return Ok((img, None));
        }
        if !cache.check_space() {
            return Err("zu wenig freier Platz für Vorschauen".into());
        }
        let developer = DEVELOPER.get().ok_or("keine Entwicklung")?;
        DEVELOPMENTS.fetch_add(1, Ordering::Relaxed);
        match developer(&a.path, a.level) {
            Ok(img) => {
                let img = downscale(img, a.level);
                store(cache, a, &img, true);
                return Ok((img, None));
            }
            // the stand-in present stays (never removed without a replacement)
            Err(e) if job_has(cache, a, a.level) => return Err(e),
            Err(_) => {}
        }
    }
    // upright as the library shows it (developed previews already contain the orientation)
    // a file version that failed for good is not read again (guarded_read.rs); a new final failure is remembered
    let loaded = || {
        if cache.is_unreadable(a.key) {
            return Err(guarded_read::final_error("failed before"));
        }
        #[cfg(test)]
        tests::count_read(&a.path);
        let r = test_read_hook(&a.path).and_then(|_| load_upright(&a.path, &a.format, a.level, a.orientation)).map(|(img, m)| (img, m, false));
        if let Err(e) = &r {
            if guarded_read::failed_for_good(e) {
                eprintln!("preview: {} – {e}; not tried again until the file changes", a.path.display());
                cache.mark_unreadable(a.key);
            }
        }
        r
    };
    // a larger level already in the store serves as well and is much faster than decoding the original
    // (e.g. the small level after changing it, from the large one)
    let from_store = || {
        if kind_of(a.level) == store::Kind::Small && cache.store().has(a.store_id(), store::Kind::Offline) {
            let b = std::fs::read(cache.store().path(a.store_id(), store::Kind::Offline)).ok()?;
            let img = jpeg_downscaled(&b, a.level)?;
            let marked = store::mark_of_bytes(&b[..b.len().min(256)]).look == store::Look::Developed;
            return Some((downscale(img, a.level), Meta::default(), marked));
        }
        let l = [small(), large()].into_iter().filter(|&l| l > a.level && cache.has(a.key, l)).min()?;
        let b = std::fs::read(cache.path(a.key, l)).ok()?;
        let img = jpeg_downscaled(&b, a.level)?;
        Some((downscale(img, a.level), Meta::default(), has_mark(&b)))
    };
    let outcome = match developed {
        Some((img, full)) => Ok((img, None, full, true)),
        None => match from_store().map(Ok).unwrap_or_else(loaded) {
            Ok((img, meta, marked)) => Ok((img, Some(meta), true, marked)),
            // original not reachable: the nearest level still present (e.g. after changing the levels)
            // (stored if it was at least as large: then it serves the level fully)
            Err(e) => match nearest_stored(cache, a) {
                Some((l, img, marked)) => Ok((downscale(img, a.level), None, l >= a.level, marked)),
                None => Err(e),
            },
        },
    };
    let (img, meta, full, marked) = outcome?;
    // only store what serves the level (no smaller stand-in under the name of the large level)
    if full {
        store(cache, a, &img, marked);
    }
    Ok((img, meta))
}

/// The picture the grid shows for a library file's original, from the store by image ID only (the small preview, else
/// the offline copy reduced to `level`): for readers that know a file and want its look without decoding anything.
pub fn read_stored_of_file(file: i64, level: u32) -> Option<RgbImage> {
    let st = standard_store();
    let image = st.original_of(file)?;
    if let Some((img, _)) = st.read(image, store::Kind::Small) {
        return Some(downscale(img, level));
    }
    st.read(image, store::Kind::Offline).map(|(img, _)| downscale(img, level))
}

/// The stored preview closest to the job's level (the other kind of the store, or the nearest level of the older
/// cache) while the original is not reachable: (its level, the image, shows the development).
fn nearest_stored(cache: &Cache, a: &Job) -> Option<(u32, RgbImage, bool)> {
    let (own, other) = if kind_of(a.level) == store::Kind::Small { (store::Kind::Small, store::Kind::Offline) } else { (store::Kind::Offline, store::Kind::Small) };
    for kind in [own, other] {
        if let Some((img, m)) = cache.store().read(a.store_id(), kind) {
            let l = if kind == own { a.level } else if kind == store::Kind::Small { small() } else { large() };
            return Some((l, img, m.look == store::Look::Developed));
        }
    }
    let l = cache.nearest_level(a.key, a.level)?;
    cache.read(a.key, l).map(|img| (l, img, cache.is_developed(a.key, l)))
}

/// Make sure the preview of this job is in the cache (e.g. before moving the original to a location that may be
/// unreachable later). Returns: `true` if it was made now, `false` if it was there already.
pub fn ensure(cache: &Cache, job: &Job) -> Result<bool, String> {
    if job_has(cache, job, job.level) {
        return Ok(false);
    }
    produce(cache, job, false)?;
    Ok(job_has(cache, job, job.level))
}

/// Make sure the offline copy (large level) of this job is in the cache, for a RAW/X3F as the development (a camera
/// JPEG present is replaced) – from the original at its current place, e.g. while "Move to …" still has it on this
/// Mac. If the development fails, a camera JPEG stands in. Returns: `true` if something was made now.
pub fn ensure_offline(cache: &Cache, job: &Job) -> Result<bool, String> {
    if !offline_enabled() { return Ok(false); }
    let developed_wanted = develops(&job.format);
    if job_has(cache, job, job.level) && (!developed_wanted || job_is_developed(cache, job, job.level)) {
        return Ok(false);
    }
    match produce(cache, job, true) {
        Ok(_) => Ok(job_has(cache, job, job.level)),
        // development failed, but a stand-in is there
        Err(_) if job_has(cache, job, job.level) => Ok(true),
        Err(e) => Err(e),
    }
}

fn workers(inn: Arc<Inner>, _nr: usize) {
    low_priority();
    loop {
        let Some((a, origin)) = nearest(&inn) else {
            // idle and nobody holds the generator any more (library view closed, test app dropped): nothing can queue
            // work again, the thread ends. Only the workers' own handles are left when the count of handles is not
            // above the count of running workers (each worker leaves the count before it drops its handle).
            if Arc::strong_count(&inn) <= inn.workers_alive.load(Ordering::SeqCst) {
                inn.workers_alive.fetch_sub(1, Ordering::SeqCst);
                return;
            }
            let g = inn.wait_for.lock().unwrap_or_else(|e| e.into_inner());
            let _ = inn.signal.wait_timeout(g, std::time::Duration::from_millis(500)).unwrap();
            continue;
        };
        let visible = matches!(origin, Origin::Urgent | Origin::Shown);
        if !visible && !inn.cache.offline_can_generate(a.key, a.level) { continue; }
        inn.running.lock().unwrap_or_else(|e| e.into_inner()).insert((a.key, a.level));
        if !visible {
            inn.running_back.lock().unwrap_or_else(|e| e.into_inner()).insert((a.key, a.level));
        }
        // whatever happens below (also a panic in a reader): "running" and the heavy counter are reset
        let mut guard = RunningMark { inn: &inn, key: (a.key, a.level), heavy: false };
        // a background grid job of a file decoded whole (compressed TIFF) whose offline copy is still open makes both
        // levels from one read (preview/one_read.rs)
        let widened = {
            let large_level = large();
            let mut running = inn.running.lock().unwrap_or_else(|e| e.into_inner());
            let open = inn.backlog.lock().unwrap_or_else(|e| e.into_inner()).is_open(a.key, large_level);
            let w = if inn.cache.offline_can_generate(a.key, large_level) {
                one_read::widened_level(&a.format, a.level, large_level, visible, open, running.contains(&(a.key, large_level)))
            } else { None };
            if w.is_some() {
                running.insert((a.key, large_level));
                inn.running_back.lock().unwrap_or_else(|e| e.into_inner()).insert((a.key, large_level));
            }
            w
        };
        let _widened_guard = widened.map(|l| RunningMark { inn: &inn, key: (a.key, l), heavy: false });
        let made = Job { level: widened.unwrap_or(a.level), ..a.clone() };
        // visible tiles soon (utility), the rest of the library at the lowest priority (efficiency cores); the gates
        // of the development serve them accordingly (soon / idle, never before the photo on screen)
        if visible {
            low_priority();
            pools::set_intent(pools::Intent::Soon);
        } else if origin == Origin::Soon || inn.bulk.load(Ordering::Relaxed) {
            // many previews missing (new library, large import) and the user idle: utility instead of background –
            // background QoS throttles disk access and keeps the work on the efficiency cores (tester feedback 1.7.0:
            // 5000 photos took an hour)
            low_priority();
            pools::set_intent(pools::Intent::Idle);
        } else {
            background_priority_thread();
            pools::set_intent(pools::Intent::Idle);
        }
        // the slot of an offline copy was taken in `nearest`
        let heavy = !visible && is_heavy(a.level);
        guard.heavy = heavy;
        let mut result = Outcome { file: a.file, image_id: a.image, key: a.key, level: a.level, image: None, meta: None, error: None };
        let existing = if visible { job_read(&inn.cache, &a, a.level) } else { None };
        if let Some(img) = existing {
            result.image = Some(img);
        } else {
            let t = sysdirs::clock::Instant::now();
            let _reading = visible.then(|| ReadingMark::new(&inn));
            // a damaged photo may make a reader (image crate, X3F, ImageIO) panic: that photo fails, the worker lives on
            let produced = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| produce(&inn.cache, &made, !visible))).unwrap_or_else(|p| {
                let why = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
                eprintln!("preview: reader crashed on {}: {why}", a.path.display());
                inn.failed.lock().unwrap_or_else(|e| e.into_inner()).insert(a.key, a.clone());
                Err(format!("Leser abgestürzt: {why}"))
            });
            match produced {
                Ok((img, meta)) => {
                    result.meta = meta;
                    if visible {
                        result.image = Some(img);
                    }
                    inn.generated.fetch_add(1, Ordering::Relaxed);
                    inn.time_us.fetch_add(t.elapsed().as_micros() as u64, Ordering::Relaxed);
                }
                Err(e) => {
                    inn.error.fetch_add(1, Ordering::Relaxed);
                    result.error = Some(e);
                }
            }
            if visible {
                note_shown_result(&inn, &a, result.error.is_none());
            }
            // (not after an import the user started: they wait for these previews, the pause cost a third of the rate)
            if origin == Origin::Back && !inn.bulk.load(Ordering::Relaxed) {
                // throttled: leave the system some air
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }
        if heavy {
            inn.heavy_running.fetch_sub(1, Ordering::SeqCst);
            guard.heavy = false;
        }
        // made (or given up for this run, whoever asked for it): out of the open work; a large level stores the small
        // one along
        {
            let mut backlog = inn.backlog.lock().unwrap_or_else(|e| e.into_inner());
            backlog.done(a.key, a.level);
            backlog.done(made.key, made.level);
            let small_level = small();
            if a.level != small_level && job_has(&inn.cache, &a, small_level) {
                backlog.done(a.key, small_level);
            }
        }
        if is_heavy(a.level) && develops(&a.format) && !job_is_developed(&inn.cache, &a, a.level) {
            if !visible {
                // development failed: the stand-in (if any) stays, not tried again in this run (unless space was short
                // or the file was not there, e.g. a card taken out after the import – the copy is tried later)
                if !inn.cache.paused() && a.path.is_file() {
                    inn.failed.lock().unwrap_or_else(|e| e.into_inner()).insert(a.key, a.clone());
                }
            } else if offline_enabled() && develop_soon_after(origin) && result.error.is_none() && !inn.failed.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&a.key) && a.path.is_file() {
                // the single image shows the camera JPEG for now: develop it soon (replaces it)
                let mut backlog = inn.backlog.lock().unwrap_or_else(|e| e.into_inner());
                if !backlog.soon_has(a.key, a.level) {
                    backlog.push_soon([a.clone()]);
                }
                drop(backlog);
                inn.signal.notify_all();
            }
        }
        drop(guard);
        result.image = result.image.map(|i| for_tile(i, a.level));
        inn.outcomes.lock().unwrap_or_else(|e| e.into_inner()).push(result);
        (inn.wake)(visible);
    }
}

/// Counts a shown job reading its original (see [`Inner::reading_shown`]); also when unwinding.
struct ReadingMark<'a>(&'a Inner);

impl<'a> ReadingMark<'a> {
    fn new(inn: &'a Inner) -> Self {
        inn.reading_shown.fetch_add(1, Ordering::SeqCst);
        ReadingMark(inn)
    }
}

impl Drop for ReadingMark<'_> {
    fn drop(&mut self) {
        self.0.reading_shown.fetch_sub(1, Ordering::SeqCst);
        self.0.signal.notify_all();
    }
}

/// Test aids (only with `GRAINEO_DATA_DIR`): `GRAINEO_TEST_READ_DELAY_MS=<ms>` slows every read of an original (a NAS
/// or a large RAW); `GRAINEO_TEST_READ_FAIL="<part of the path>@<s>"` lets reads of matching files fail during the
/// first s seconds after the generator started (a short NAS outage).
fn test_read_hook(path: &Path) -> Result<(), String> {
    static HOOK: std::sync::OnceLock<(u64, Option<(String, f32)>)> = std::sync::OnceLock::new();
    let (delay, fail) = HOOK.get_or_init(|| {
        if std::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return (0, None);
        }
        let delay = std::env::var("GRAINEO_TEST_READ_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        let fail = std::env::var("GRAINEO_TEST_READ_FAIL").ok().and_then(|v| {
            let (part, s) = v.rsplit_once('@')?;
            Some((part.to_string(), s.parse().ok()?))
        });
        (delay, fail)
    });
    if *delay > 0 {
        std::thread::sleep(std::time::Duration::from_millis(*delay));
    }
    if let Some((part, s)) = fail {
        let since = GENERATOR_START.get().map_or(0.0, |t| t.elapsed().as_secs_f32());
        if since < *s && path.to_string_lossy().contains(part.as_str()) {
            return Err(format!("test: read fails for {s} s"));
        }
    }
    Ok(())
}

static GENERATOR_START: std::sync::OnceLock<sysdirs::clock::Instant> = std::sync::OnceLock::new();

/// Marks a preview as being produced; on drop (also when unwinding) removes the mark and gives back the heavy slot.
struct RunningMark<'a> {
    inn: &'a Inner,
    key: (u64, u32),
    heavy: bool,
}

impl Drop for RunningMark<'_> {
    fn drop(&mut self) {
        if self.heavy {
            self.inn.heavy_running.fetch_sub(1, Ordering::SeqCst);
        }
        self.inn.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.key);
        self.inn.running_back.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.key);
        // a shown job may have waited for this run (see `nearest`)
        self.inn.signal.notify_all();
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_tile_is_limited_and_an_offline_copy_is_not() {
        let img = image::RgbImage::new(2048, 1365);
        assert_eq!(super::for_tile(img.clone(), 2048).dimensions().0, super::TILE_MAX);
        assert_eq!(super::for_tile(img.clone(), 2560).dimensions(), (2048, 1365), "offline copy");
        let small = image::RgbImage::new(1280, 853);
        assert_eq!(super::for_tile(small, 1280).dimensions().0, super::TILE_MAX);
        assert_eq!(super::kind_of(2048), super::store::Kind::Small);
    }

    /// `last_view_folder` starts its move once and never makes a caller wait for another one: while one caller is
    /// still "inside" (it holds the flag), the others return at once with `false`.
    #[test]
    fn first_call_is_true_once_and_never_waits() {
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        assert!(super::first_call(&flag));
        let started = sysdirs::clock::Instant::now();
        let others: Vec<_> = (0..8).map(|_| { let f = flag.clone(); std::thread::spawn(move || super::first_call(&f)) }).collect();
        assert!(others.into_iter().all(|t| !t.join().unwrap()));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn offline_limit_trims_reachable_lru_and_prevents_refill() {
        use super::*;
        let root = std::env::temp_dir().join(format!("graineo-offline-limit-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        let dir = root.join("cache/previews");
        let keys = [1u64 << 56, 2u64 << 56, 3u64 << 56];
        let mut paths = HashMap::new();
        for (i, key) in keys.iter().enumerate() {
            let original = root.join(format!("original-{i}.raw"));
            if i != 2 { std::fs::write(&original, b"original").unwrap(); }
            paths.insert(*key, original);
            let file = file_in(&dir, *key, 2560);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, vec![i as u8; 80]).unwrap();
            std::fs::OpenOptions::new().write(true).open(&file).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(i as u64 + 1)).unwrap();
            let small = file_in(&dir, *key, 512);
            std::fs::write(small, b"small").unwrap();
        }
        let c = Cache::open(&dir);
        c.set_protection_with_paths(keys.into_iter().collect(), HashSet::new(), paths);
        assert_eq!(parse_offline_limit(&serde_json::Value::Null), 0);
        assert_eq!(parse_offline_limit(&serde_json::json!(42)), 0);
        assert_eq!(c.trim_offline(0, &|| true).0, 0);
        assert_eq!(c.trim_offline(300, &|| true).0, 0);
        let (freed, unavailable) = c.trim_offline(220, &|| true);
        assert_eq!((freed, unavailable), (80, 80));
        assert!(!c.path(keys[0], 2560).exists());
        assert!(c.path(keys[1], 2560).exists() && c.path(keys[2], 2560).exists());
        assert!(keys.iter().all(|k| c.path(*k, 512).exists()));
        // Missing originals alone exceed the target: no further reachable copy is deleted.
        assert_eq!(c.trim_offline(80, &|| true).0, 0);
        assert!(c.path(keys[1], 2560).exists());
        assert!(!offline_admission(160, 0, 0, OfflineSize::Actual(80), 220));
        assert!(offline_admission(80, 0, 0, OfflineSize::Actual(80), 220));
        let _ = std::fs::remove_dir_all(root);
    }

    /// One rule decides "develop" and "write": whatever is admitted before the work (estimate, 90% target) is
    /// also accepted afterwards (actual size, limit), and an existing stand-in that would grow beyond the target is
    /// not developed at all (before: developed at every start and thrown away).
    #[test]
    fn offline_rule_develop_and_write_agree() {
        use super::*;
        let gb = GB;
        let limit = 10 * gb;
        // (used, reserved, previous, estimate, actual)
        let cases: [(u64, u64, u64, u64, u64); 6] = [
            (0, 0, 0, 30_000_000, 32_000_000),
            (9 * gb - 40_000_000, 0, 0, 30_000_000, 35_000_000),
            (9 * gb - 10_000_000, 0, 5_000_000, 30_000_000, 31_000_000), // stand-in on the threshold
            (9 * gb, 0, 5_000_000, 30_000_000, 31_000_000),
            (5 * gb, 4 * gb, 0, 30_000_000, 30_000_000),
            (12 * gb, 0, 0, 30_000_000, 30_000_000),
        ];
        for (used, reserved, previous, estimate, actual) in cases {
            let develop = offline_admission(used, reserved, previous, OfflineSize::Estimate(estimate), limit);
            let write = offline_admission(used, reserved, previous, OfflineSize::Actual(actual), limit);
            assert!(!develop || write, "developed but refused: used {used} previous {previous} actual {actual}");
        }
        // the measured case: an existing stand-in at the threshold is not developed again
        assert!(!offline_admission(9 * gb - 1_000_000, 0, 5_000_000, OfflineSize::Estimate(30_000_000), limit));
    }

    /// The preview of an image file without ImageIO (Windows, Linux) stands upright by the file's EXIF orientation:
    /// a JPEG taken in portrait (orientation 6, 64×40 pixels stored) gives a 40×64 preview. Before, it lay on its side.
    #[test]
    fn own_image_preview_follows_exif_orientation() {
        let dir = std::env::temp_dir().join(format!("graineo-preview-orient-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("portrait.jpg");
        // left half dark, right half bright: after turning 90° clockwise the top half is dark
        let img = RgbImage::from_fn(64, 40, |x, _| if x < 32 { image::Rgb([20, 20, 20]) } else { image::Rgb([230, 230, 230]) });
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
        std::fs::write(&p, &jpeg).unwrap();
        // EXIF with orientation 6 through the own writer, then the orientation tag set to 6
        crate::export_meta::write_own(&p, &crate::export_meta::OwnFields::default()).unwrap();
        let mut b = std::fs::read(&p).unwrap();
        let at = b.windows(4).position(|w| w == [0x12, 0x01, 0x03, 0x00]).expect("orientation tag");
        b[at + 8] = 6;
        std::fs::write(&p, &b).unwrap();
        assert_eq!(crate::exif_header::properties(&p).and_then(|e| e.orientation), Some(6));
        let (prev, _) = load_image_own(&p, "JPG", 320).unwrap();
        assert_eq!(prev.dimensions(), (40, 64));
        assert!(prev.get_pixel(20, 5).0[0] < 100 && prev.get_pixel(20, 58).0[0] > 150);
        std::fs::remove_dir_all(dir).unwrap();
    }
    use super::*;
    use serde_json::json;

    /// The grid preview of a large JPEG is decoded at a DCT scale (Windows/Linux path of [`load`]), not in full: at
    /// least as large as the level, at most twice. Prints the time of both ways (24 MP).
    #[test]
    fn jpeg_preview_decodes_scaled() {
        let (w, h) = (6000u32, 4000u32);
        let img = RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x ^ y) % 239) as u8]));
        let mut b = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, 90).encode_image(&img).unwrap();
        let t = sysdirs::clock::Instant::now();
        let full = image::load_from_memory_with_format(&b, image::ImageFormat::Jpeg).unwrap().to_rgb8();
        let t_full = t.elapsed();
        let t = sysdirs::clock::Instant::now();
        let scaled = jpeg_downscaled(&b, 512).unwrap();
        let t_scaled = t.elapsed();
        eprintln!("24 MP JPEG: full decode {t_full:?}, scaled decode {t_scaled:?} ({}×{})", scaled.width(), scaled.height());
        assert_eq!((full.width(), full.height()), (w, h));
        let long = scaled.width().max(scaled.height());
        assert!((512..=1024).contains(&long), "scaled long side {long}");
    }

    /// Sizes from a damaged IIQ directory never reserve memory: empty, overflowing, larger than the file.
    #[test]
    fn iiq_thumbnail_size_is_checked() {
        assert_eq!(iiq_preview_bytes(296, 222, 60 << 20), Some(296 * 222 * 3));
        assert_eq!(iiq_preview_bytes(0, 222, 60 << 20), None);
        assert_eq!(iiq_preview_bytes(65536, 65536, u64::MAX), None, "w·h·3 wraps to 0 in 32 bits");
        assert_eq!(iiq_preview_bytes(usize::MAX, 3, u64::MAX), None);
        assert_eq!(iiq_preview_bytes(8192, 8192, 1 << 20), None, "more than the file holds");
        assert_eq!(iiq_preview_bytes(8193, 10, u64::MAX), None);
    }

    #[test]
    fn x3i_keys_carry_the_compute_version() {
        // other formats keep their keys (no regeneration of the whole cache)
        assert_eq!(compute_version("/a/b.X3F"), 0);
        assert_eq!(compute_version("/a/b.x3i"), 2);
        let plain = |p: &str| {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in p.bytes().chain(5i64.to_le_bytes()).chain(7i64.to_le_bytes()) {
                h ^= b as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            h
        };
        assert_eq!(cache_key("/a/b.X3F", 5, 7), plain("/a/b.X3F"));
        assert_ne!(cache_key("/a/b.X3I", 5, 7), plain("/a/b.X3I"));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("graineo-preview-{name}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Reads of originals per path in `produce` (tests run in parallel, each with its own files).
    static READS: Mutex<Option<HashMap<PathBuf, usize>>> = Mutex::new(None);

    pub(super) fn count_read(path: &Path) {
        *READS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).entry(path.to_path_buf()).or_default() += 1;
    }

    fn reads(path: &Path) -> usize {
        READS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(path).copied()).unwrap_or(0)
    }

    /// The migration of the older key folders is complete (what tidies those folders waits for it, [`migrate::done`]).
    fn migrated(c: &Cache) {
        migrate::finish(c, &migrate::Report::default());
    }

    /// A TIFF on another drive needs the grid preview and the offline copy: the background makes both from one read
    /// of the original (preview/one_read.rs) instead of inflating the whole file twice.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_tiff_is_read_once_for_both_levels() {
        let d = tmp("tiff-one-read");
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("scan.tif");
        std::fs::write(&path, crate::tiff_check::tests::tiff(1)).unwrap();
        let cache = Arc::new(Cache::open(&d.join("cache")));
        let g = Generator::new(cache.clone(), 1, Box::new(|_| {}));
        let job = |level: u32| Job { file: 1, path: path.clone(), format: "TIFF".into(), key: 0xB001, level, orientation: None, image: 0, copy: false };
        g.soon(vec![job(small()), job(large())]);
        let t = sysdirs::clock::Instant::now();
        while !(cache.holds(0, 0xB001, small()) && cache.holds(0, 0xB001, large()) && g.open_soon() == 0) && t.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(cache.holds(0, 0xB001, small()) && cache.holds(0, 0xB001, large()), "both levels made");
        assert_eq!(reads(&path), 1, "the original was read once");
        assert_eq!(g.inner.backlog.lock().unwrap_or_else(|e| e.into_inner()).open(), (0, 0), "nothing left open");
        drop(g);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Start with a store whose inventory is still being read: a preview on the disk is found and read, the original
    /// is not opened again.
    #[test]
    fn a_stored_preview_is_not_made_again_while_the_store_is_loading() {
        let d = tmp("store-loading");
        let path = d.join("a.jpg");
        RgbImage::from_pixel(1600, 1000, image::Rgb([90, 120, 200])).save(&path).unwrap();
        let job = Job { file: 1, path: path.clone(), format: "JPG".into(), key: 0xC0A1, level: small(), orientation: None, image: 7, copy: false };
        let first = Cache::open(&d.join("cache"));
        assert_eq!(ensure(&first, &job), Ok(true));
        assert_eq!(reads(&path), 1);
        drop(first);
        // the next start: the store is made empty, the helper thread has not read it yet
        let loading = Arc::new(store::Store::empty(&d.join("cache").join(STORE_FOLDER)));
        let cache = Cache::open_with(&d.join("cache"), loading.clone());
        assert!(!loading.is_loaded());
        assert!(cache.holds(7, 0xC0A1, small()));
        assert_eq!(ensure(&cache, &job), Ok(false), "nothing to make");
        assert!(job_read(&cache, &job, small()).is_some());
        assert_eq!(reads(&path), 1, "the original was not read again");
        loading.load();
        assert_eq!(ensure(&cache, &job), Ok(false));
        assert_eq!(loading.usage().files, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Previews of a job with an image ID go into the store by image ID (a virtual copy has its own files), not into
    /// the older cache; the older cache is still read where the store has nothing.
    #[test]
    fn jobs_with_an_image_id_use_the_store_by_image_id() {
        let d = tmp("store-by-image");
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("a.jpg");
        RgbImage::from_pixel(1600, 1000, image::Rgb([90, 120, 200])).save(&path).unwrap();
        let cache = Cache::open(&d.join("cache"));
        let job = |image: i64, copy: bool, level: u32| Job { file: 1, path: path.clone(), format: "JPG".into(), key: 0xC001, level, orientation: None, image, copy };
        assert_eq!(ensure(&cache, &job(7, false, small())), Ok(true));
        assert!(cache.store().has(7, store::Kind::Small), "in the store by image ID");
        assert!(!cache.has(0xC001, small()), "not in the older cache");
        assert!(cache.holds(7, 0xC001, small()) && !cache.holds(8, 0xC002, small()));
        // the virtual copy of the same file: its own file, made from its own job
        assert_eq!(ensure(&cache, &job(8, true, small())), Ok(true));
        assert!(cache.store().has(8, store::Kind::Small));
        // a development stored after an edit is what the job reads (and it counts as developed)
        let edited = RgbImage::from_pixel(100, 60, image::Rgb([200, 10, 10]));
        let mark = store::Mark { look: store::Look::Developed, fp: Some(5), src: None, rev: 0 };
        cache.store().write(8, store::Kind::Small, &edited, &mark, store::Space::Force);
        assert!(cache.holds_developed(8, 0xC001, small()) && !cache.holds_developed(7, 0xC001, small()));
        let read = job_read(&cache, &job(8, true, small()), small()).unwrap();
        assert!(read.get_pixel(10, 10)[0] > 150, "the edited one, not the camera's");
        // the original is gone: the stored one still serves (nearest stored picture)
        std::fs::remove_file(&path).unwrap();
        assert!(produce(&cache, &job(7, false, small()), false).is_ok());
        assert_eq!(ensure(&cache, &job(9, false, small())).is_err(), true, "nothing stored, nothing to read");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A truncated TIFF (strips beyond the end of the file) fails at once instead of reaching ImageIO, the failure is
    /// remembered across a restart (new cache handle on the same folder) and the file is not read again; an intact
    /// TIFF still makes its preview, and the background has nothing left to do for the damaged one.
    #[test]
    fn damaged_tiff_fails_once_and_for_good() {
        let d = tmp("damaged-tiff");
        let good = crate::tiff_check::tests::tiff(2);
        let photos = d.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        let cut = photos.join("cut.tif");
        std::fs::write(&cut, &good[..good.len() - 10]).unwrap();
        let ok = photos.join("ok.tif");
        std::fs::write(&ok, &good).unwrap();
        let cache_dir = d.join("cache");
        let job = |file: i64, path: &Path| Job { file, path: path.to_path_buf(), format: "TIFF".into(), key: 0xA000 + file as u64, level: 64, orientation: None, image: 0, copy: false };
        {
            let cache = Cache::open(&cache_dir);
            let t = sysdirs::clock::Instant::now();
            let e = ensure(&cache, &job(1, &cut)).unwrap_err();
            assert!(guarded_read::failed_for_good(&e), "{e}");
            assert!(t.elapsed() < std::time::Duration::from_secs(2));
            assert!(cache.is_unreadable(0xA001));
            #[cfg(target_os = "macos")]
            assert_eq!(ensure(&cache, &job(2, &ok)), Ok(true));
        }
        // "next start": a new cache on the same folder knows it, nothing is read (the file now intact would decode)
        std::fs::write(&cut, &good).unwrap();
        let cache = Arc::new(Cache::open(&cache_dir));
        assert!(cache.is_unreadable(0xA001));
        let e = ensure(&cache, &job(1, &cut)).unwrap_err();
        assert!(e.contains("failed before"), "{e}");
        let inn = Inner::new(cache, Box::new(|_| {}));
        assert!(!to_do(&inn, &job(1, &cut)), "background skips it");
        // a shown job gives up at once
        note_shown_result(&inn, &job(1, &cut), false);
        assert!(inn.retry.lock().unwrap_or_else(|e| e.into_inner()).get(&(0xA001, 64)).is_some_and(|e| e.1.is_none()));
    }

    /// Only the photo opened in the single image view (urgent) has its stand-in
    /// developed later; fields of a comparison and photos read ahead never queue a development (it ran on for minutes
    /// after closing a comparison of Quattro X3F).
    #[test]
    fn only_the_single_image_queues_a_later_development() {
        let d = tmp("origin");
        let inn = Inner::new(Arc::new(Cache::open(&d)), Box::new(|_| {}));
        let job = |file: i64| Job { file, path: PathBuf::from(format!("/nowhere/{file}.X3F")), format: "X3F".into(), key: file as u64, level: 2560, orientation: None, image: 0, copy: false };
        *inn.urgent.lock().unwrap_or_else(|e| e.into_inner()) = Some(job(1));
        inn.front.lock().unwrap_or_else(|e| e.into_inner()).push_back(job(2));
        inn.ahead.lock().unwrap_or_else(|e| e.into_inner()).extend([job(3), job(4)]);
        let order: Vec<(i64, Origin)> = std::iter::from_fn(|| nearest(&inn)).map(|(a, o)| (a.file, o)).collect();
        assert_eq!(order, vec![(1, Origin::Urgent), (2, Origin::Shown), (3, Origin::Shown), (4, Origin::Shown)]);
        assert!(develop_soon_after(Origin::Urgent));
        assert!(!develop_soon_after(Origin::Shown), "comparison fields / read ahead");
        assert!(!develop_soon_after(Origin::Back));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A shown job for a preview that another shown job is making right now waits for it (that one hands the image
    /// back); one being made for the background (no image back, lowest priority) does not hold it up. Before, both
    /// were dropped and the filmstrip of a viewed folder kept its placeholders.
    #[test]
    fn a_shown_job_is_never_lost_behind_a_running_one() {
        let d = tmp("running");
        let inn = Inner::new(Arc::new(Cache::open(&d)), Box::new(|_| {}));
        let job = |file: i64| Job { file, path: PathBuf::from(format!("/nowhere/{file}.CR2")), format: "CR2".into(), key: file as u64, level: 320, orientation: None, image: 0, copy: false };
        // 2 runs for a shown job, 3 for the background
        inn.running.lock().unwrap_or_else(|e| e.into_inner()).extend([(2, 320), (3, 320)]);
        inn.running_back.lock().unwrap_or_else(|e| e.into_inner()).insert((3, 320));
        inn.front.lock().unwrap_or_else(|e| e.into_inner()).extend([job(2), job(3), job(4)]);
        assert_eq!(nearest(&inn).map(|(a, o)| (a.file, o)), Some((3, Origin::Shown)), "the background run does not hold it up");
        assert_eq!(nearest(&inn).map(|(a, _)| a.file), Some(4));
        assert_eq!(nearest(&inn).map(|(a, _)| a.file), None, "2 waits while it runs");
        inn.running.lock().unwrap_or_else(|e| e.into_inner()).clear();
        assert_eq!(nearest(&inn).map(|(a, o)| (a.file, o)), Some((2, Origin::Shown)), "and comes after it");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The worker threads end once no handle to the generator is left (library view closed, test app dropped);
    /// while one is left they keep running.
    #[test]
    fn workers_end_when_the_generator_is_dropped() {
        let d = tmp("workers-end");
        let g = Generator::new(Arc::new(Cache::open(&d)), 3, Box::new(|_| {}));
        let weak = Arc::downgrade(&g.inner);
        let copy = g.clone();
        drop(g);
        std::thread::sleep(std::time::Duration::from_millis(700));
        assert_eq!(copy.inner.workers_alive.load(Ordering::SeqCst), 3, "a clone keeps them running");
        drop(copy);
        let t = sysdirs::clock::Instant::now();
        // they look every 500 ms while idle
        while weak.strong_count() > 0 && t.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(weak.strong_count(), 0, "all workers ended (after {} ms)", t.elapsed().as_millis());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// With several workers one always stays free for shown jobs: the background does not take the last one.
    #[test]
    fn the_background_leaves_a_worker_for_shown_jobs() {
        let d = tmp("reserve");
        let inn = Inner::new(Arc::new(Cache::open(&d)), Box::new(|_| {}));
        inn.workers.store(4, Ordering::Relaxed);
        let job = |file: i64| Job { file, path: PathBuf::from(format!("/nowhere/{file}.CR2")), format: "CR2".into(), key: file as u64, level: 320, orientation: None, image: 0, copy: false };
        inn.backlog.lock().unwrap_or_else(|e| e.into_inner()).push_soon([job(5), job(6)]);
        inn.running.lock().unwrap_or_else(|e| e.into_inner()).extend([(1, 320), (2, 320), (3, 320)]);
        assert!(nearest(&inn).is_none(), "three of four busy: the last one waits for shown jobs");
        inn.front.lock().unwrap_or_else(|e| e.into_inner()).push_back(job(7));
        assert_eq!(nearest(&inn).map(|(a, _)| a.file), Some(7));
        inn.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&(3, 320));
        assert_eq!(nearest(&inn).map(|(a, o)| (a.file, o)), Some((5, Origin::Soon)));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Cache hits of shown jobs come before jobs reading their original (in the queue's order), and reads of shown
    /// jobs can leave one worker for the hits.
    #[test]
    fn shown_cache_hits_first_and_reads_leave_a_worker() {
        let d = tmp("hits");
        let inn = Inner::new(Arc::new(Cache::open(&d)), Box::new(|_| {}));
        inn.workers.store(3, Ordering::Relaxed);
        let job = |file: i64| Job { file, path: PathBuf::from(format!("/nowhere/{file}.CR2")), format: "CR2".into(), key: file as u64, level: 320, orientation: None, image: 0, copy: false };
        let img = RgbImage::from_pixel(8, 8, image::Rgb([9, 9, 9]));
        inn.cache.write_with(3, 320, &img, false);
        inn.cache.write_with(4, 320, &img, false);
        inn.front.lock().unwrap_or_else(|e| e.into_inner()).extend([job(1), job(2), job(3), job(4)]);
        assert_eq!(nearest(&inn).map(|(a, _)| a.file), Some(3));
        assert_eq!(nearest(&inn).map(|(a, _)| a.file), Some(4));
        inn.reading_shown.store(3, Ordering::SeqCst);
        assert_eq!(nearest(&inn).map(|(a, _)| a.file), Some(1), "by default reads may take every worker");
        inn.front.lock().unwrap_or_else(|e| e.into_inner()).push_front(job(1));
        inn.keep_reader.store(true, Ordering::Relaxed);
        inn.reading_shown.store(2, Ordering::SeqCst);
        assert!(nearest(&inn).is_none(), "two of three workers read originals: the last one waits for hits");
        inn.reading_shown.store(1, Ordering::SeqCst);
        assert_eq!(nearest(&inn).map(|(a, _)| a.file), Some(1), "then the leading edge first");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A failed shown job waits 2 s, 5 s, 15 s, 30 s before the next attempts, then gives up until the next start;
    /// success forgets the failures.
    #[test]
    fn failed_shown_jobs_retry_with_growing_waits() {
        let d = tmp("retry");
        let inn = Inner::new(Arc::new(Cache::open(&d)), Box::new(|_| {}));
        let a = Job { file: 1, path: PathBuf::from("/nowhere/1.JPG"), format: "JPG".into(), key: 1, level: 320, orientation: None, image: 0, copy: false };
        note_shown_result(&inn, &a, false);
        inn.front.lock().unwrap_or_else(|e| e.into_inner()).push_back(a.clone());
        assert!(nearest(&inn).is_none(), "waits, also when shown again");
        let due = |inn: &Inner| inn.retry.lock().unwrap_or_else(|e| e.into_inner()).get(&(1, 320)).map(|e| (e.0, e.1));
        let (n, t) = due(&inn).unwrap();
        assert_eq!(n, 1);
        assert!(t.unwrap() > sysdirs::clock::Instant::now() + std::time::Duration::from_millis(1500));
        // make it due
        inn.retry.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&(1, 320)).unwrap().1 = Some(sysdirs::clock::Instant::now());
        assert_eq!(nearest(&inn).map(|(a, o)| (a.file, o)), Some((1, Origin::Shown)));
        for k in 2..=4 {
            note_shown_result(&inn, &a, false);
            assert_eq!(due(&inn).unwrap().0, k);
            assert!(due(&inn).unwrap().1.is_some());
        }
        note_shown_result(&inn, &a, false);
        assert_eq!(due(&inn).unwrap(), (5, None), "given up");
        assert!(nearest(&inn).is_none());
        note_shown_result(&inn, &a, true);
        assert!(due(&inn).is_none());
        assert_eq!(nearest(&inn).map(|(a, _)| a.file), Some(1));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn developed_mark_only_checks_the_end() {
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xDB, 0, 4, 0, 0];
        assert!(has_mark(&with_mark(jpeg.clone())));
        assert!(!has_mark(&jpeg));
        let comment = |text: &[u8]| {
            let mut v = vec![0xFF, 0xD8, 0xFF, 0xFE, 0, (text.len() + 2) as u8];
            v.extend_from_slice(text);
            v.extend_from_slice(&jpeg[2..]);
            v
        };
        assert!(has_mark(&comment(b"another-name:developed")), "the program name before the colon is not compared");
        assert!(!has_mark(&comment(b":developed")));
        assert!(!has_mark(&comment(b"developed by someone")));
        assert!(!has_mark(&comment(b"x:developed-not")));
    }

    #[test]
    fn levels_from_settings() {
        assert_eq!(parse_small(&json!(512)), 512);
        assert_eq!(parse_small(&json!(1024)), 1024);
        assert_eq!(parse_small(&json!(1280)), 1280);
        // the earlier choice 256 reads as 512, unknown values become the default 1280
        assert_eq!(parse_small(&json!(256)), 512);
        assert_eq!(parse_small(&json!(300)), SMALL_DEFAULT);
        // an update: previews exist, no stored size → keeps 512 and writes it down (nothing is made anew); new installation: default
        assert_eq!(small_from(None, true), (512, true));
        assert_eq!(small_from(None, false), (SMALL_DEFAULT, false));
        assert_eq!(small_from(Some(&json!(1024)), true), (1024, false));
        assert_eq!(parse_small(&serde_json::Value::Null), 1280);
        assert_eq!(parse_large(&json!(4000)), 4000);
        assert_eq!(parse_large(&json!("full")), FULL);
        assert_eq!(parse_large(&json!(65535)), LARGE_DEFAULT);
        assert_eq!(parse_large(&json!(1024)), LARGE_DEFAULT);
        assert_eq!(parse_large(&large_value(FULL)), FULL);
        assert_eq!(parse_large(&large_value(2560)), 2560);
        assert_eq!(large_value(OFF), json!("off"));
        assert_eq!(parse_large(&json!("off")), OFF);
        assert_eq!(parse_large(&json!("unknown")), LARGE_DEFAULT);
        assert!(!background_level_allowed(false, 2560));
        assert!(background_level_allowed(false, 512));
        assert!(background_level_allowed(true, 2560));
        assert_eq!(projected_offline(&Usage::default(), 100, OFF), 0);
    }

    #[test]
    fn exactly_two_levels() {
        assert_eq!(active_levels(512, 2560), [512, 2560]);
        assert_eq!(active_levels(1024, FULL), [1024, FULL]);
        // every small choice is a small level, every large choice a large one
        assert!(SMALL_CHOICES.iter().all(|&l| !is_heavy(l)));
        assert!(LARGE_CHOICES.iter().all(|&l| is_heavy(l)));
        // earlier levels (256, grid level 1024) count as small ones, not towards the limit
        assert!(!is_heavy(256) && !is_heavy(1024));
    }

    #[test]
    fn best_level_prefers_the_next_larger() {
        assert_eq!(best_level(&[256, 1024, 2560], 512), Some(1024));
        assert_eq!(best_level(&[256, 1024], 4000), Some(1024));
        assert_eq!(best_level(&[], 256), None);
    }

    #[test]
    fn protection_sets_and_regenerate() {
        let d = tmp("cache");
        let c = Cache::open(&d);
        migrated(&c);
        let img = RgbImage::from_pixel(64, 48, image::Rgb([90, 120, 150]));
        // before the drives are known no offline copies are prepared in the background
        assert_eq!(c.protection_generation(), 0);
        // 7: on another drive (connected), 6: not reachable
        c.set_protection([7u64 << 56].into_iter().collect(), [6u64 << 56].into_iter().collect());
        assert_eq!(c.protection_generation(), 1);
        assert!(c.is_protected(7 << 56) && c.is_protected(6 << 56) && !c.is_protected(8 << 56));
        for (k, l) in [(7u64 << 56, 2560), (6 << 56, 2560), (8 << 56, 512), (8 << 56, 2560)] {
            assert!(c.write(k, l, &img));
        }
        // offline copies are never evicted: no limit
        assert!(c.has(7 << 56, 2560) && c.has(6 << 56, 2560));
        let u = c.usage();
        assert!(u.small > 0 && u.large > 0 && u.large_other > 0);
        assert_eq!(u.large_files, 3);
        assert_eq!(u.small + u.large + u.large_other, c.occupied().0);
        assert_eq!(c.unreachable_count(), 1);
        // "regenerate" keeps only the previews of unreachable photos (other drives are made again from the original)
        assert_eq!(c.clear_unprotected(), 3);
        assert!(c.has(6 << 56, 2560) && !c.has(7 << 56, 2560));
        assert_eq!(c.usage().large_files, 1);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn nothing_is_written_below_the_minimum_free_space() {
        let d = tmp("full");
        let c = Cache { min_free: u64::MAX, ..Cache::open(&d) };
        let img = RgbImage::from_pixel(64, 48, image::Rgb([90, 120, 150]));
        c.set_protection([1u64 << 56].into_iter().collect(), HashSet::new());
        // also offline copies (protected) are not written, and nothing is deleted for it
        assert!(!c.write(1 << 56, 2560, &img) && c.paused());
        assert_eq!(MIN_FREE, 20 << 30);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn tidying_keeps_the_chosen_levels_and_never_strands_a_protected_photo() {
        let d = tmp("tidy");
        let c = Cache::open(&d);
        migrated(&c);
        let img = |w: u32| RgbImage::from_fn(w, w * 2 / 3, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, 90]));
        let (a, b, e, f, g) = (1u64 << 56, 2u64 << 56, 3u64 << 56, 4u64 << 56, 5u64 << 56);
        // a: on this Mac with the old levels 256 + 1024 + 4000; b: same, but on another drive;
        // e: unreachable, only 256 (nothing to derive 512 from); f: unreachable, 1024 + 4000;
        // g: on this Mac, 512 + 2560 (large previews of earlier versions)
        for (k, l) in [(a, 256), (a, 1024), (a, 4000), (b, 256), (b, 1024), (b, 4000), (e, 256), (f, 1024), (f, 4000), (g, 512), (g, 2560)] {
            assert!(c.write(k, l, &img(l.min(1200))));
        }
        c.set_protection([b].into_iter().collect(), [e, f].into_iter().collect());
        let (derived, removed) = c.tidy_levels(512, 2560, &|| true);
        // photos on this Mac: only the small level, the large ones go
        assert_eq!(c.levels_of(a), vec![512]);
        assert_eq!(c.levels_of(g), vec![512]);
        // b and f (protected): 512 from 1024 and the offline copy 2560 from 4000 derived, then the old levels go
        assert_eq!(c.levels_of(b), vec![512, 2560]);
        assert_eq!(c.levels_of(f), vec![512, 2560]);
        // e: no new small level could be made → the old one stays as the only view
        assert_eq!(c.levels_of(e), vec![256]);
        assert_eq!((derived, removed), (5, 9));
        // a derived preview has the size of its level
        let small = c.read(b, 512).unwrap();
        assert_eq!(small.width().max(small.height()), 512);
        // stopping early leaves the rest in place
        assert!(c.write(a, 1024, &img(1024)));
        assert_eq!(c.tidy_levels(512, 2560, &|| false), (0, 0));
        assert!(c.has(a, 1024));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A developed large version of a photo on this Mac (stored by the slideshow) stays when tidying; an unmarked one
    /// (camera JPEG of an earlier version) goes.
    #[test]
    fn tidying_keeps_a_developed_large_version_of_a_local_photo() {
        let d = tmp("tidy-developed");
        let c = Cache::open(&d);
        migrated(&c);
        let img = RgbImage::from_fn(900, 600, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, 90]));
        let (dev, cam) = (6u64 << 56, 7u64 << 56);
        for k in [dev, cam] {
            assert!(c.write(k, 512, &img));
        }
        assert!(c.write_marked(dev, 2560, &img));
        assert!(c.write(cam, 2560, &img));
        c.set_protection(HashSet::new(), HashSet::new());
        c.tidy_levels(512, 2560, &|| true);
        assert_eq!(c.levels_of(dev), vec![512, 2560]);
        assert_eq!(c.levels_of(cam), vec![512]);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The end of the move to the store removes the folder when it is empty, at any moment.
    #[test]
    fn a_developed_preview_is_written_while_its_empty_folder_is_removed() {
        crate::test_safety::own_folders();
        let img = RgbImage::new(8, 8);
        let done = std::sync::atomic::AtomicBool::new(false);
        let lost = std::thread::scope(|s| {
            s.spawn(|| while !done.load(Ordering::Relaxed) { remove_empty_developed_folder() });
            let lost = (0..500).filter(|_| {
                let written = write_developed(987_654_322, 512, &img);
                remove_developed(987_654_322, &[512]);
                !written
            }).count();
            done.store(true, Ordering::Relaxed);
            lost
        });
        assert_eq!(lost, 0);
    }

    #[test]
    fn developed_large_of_local_photos_goes_after_the_small_one_exists() {
        // the developed folder belongs to the data folder: only in an own test folder
        let Some(dir) = std::env::var_os("GRAINEO_DATA_DIR") else { return };
        assert!(Path::new(&dir).starts_with("/private/tmp") || Path::new(&dir).starts_with(std::env::temp_dir()), "test only with an own data folder");
        let img = RgbImage::from_fn(2560, 1707, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, 90]));
        let file = 987_654_321;
        assert!(write_developed(file, 2560, &img));
        assert_eq!(remove_developed_large(file, 512), 1);
        assert!(has_developed(file, 512) && !has_developed(file, 2560));
        assert_eq!(read_developed(file, 512).unwrap().width(), 512);
        assert_eq!(remove_developed_large(file, 512), 0);
        remove_developed(file, &[512]);
    }

    #[test]
    fn offline_space_projection() {
        let few = Usage { small: 0, large: 0, large_other: 5_000_000, large_files: 5 };
        // too few offline copies to go by: estimate of the level
        assert_eq!(projected_offline(&few, 1000, 2560), 800_000_000);
        assert_eq!(projected_offline(&few, 1000, FULL), 10_000_000_000);
        let many = Usage { small: 0, large: 0, large_other: 40_000_000, large_files: 40 };
        assert_eq!(projected_offline(&many, 16_000, 4000), 16_000_000_000);
        // 16 GB projected, 1 GB there, 30 GB free − 20 GB minimum = 10 GB usable: 5 GB short
        assert_eq!(offline_shortfall(16 * GB, GB, 30 * GB, 20 * GB), Some(5 * GB));
        assert_eq!(offline_shortfall(16 * GB, GB, 40 * GB, 20 * GB), None);
        assert_eq!(offline_shortfall(GB, 0, 5 * GB, 20 * GB), Some(GB));
    }

    #[test]
    fn moving_in_renames_and_takes_no_space_twice() {
        let d = tmp("move");
        let (old, new) = (d.join("previews"), d.join(crate::PREVIEW_FOLDER));
        for (dir, name) in [("ab", "ab00000000000001-256.jpg"), ("ab", "ab00000000000002-256.jpg"), ("developed-grid", "5-256.jpg"), ("developed", "12.jpg")] {
            std::fs::create_dir_all(old.join(dir)).unwrap();
            std::fs::write(old.join(dir).join(name), b"x").unwrap();
        }
        // first time: everything is renamed into the package (except the data folder's "developed")
        assert_eq!(move_into(&old, &new).unwrap(), 2);
        assert!(new.join("ab/ab00000000000002-256.jpg").exists() && new.join("developed-grid/5-256.jpg").exists());
        assert!(!old.join("ab").exists() && old.join("developed/12.jpg").exists());
        // remains of an older program state: missing ones are moved, duplicates removed, the old folder empties
        std::fs::remove_dir_all(old.join("developed")).unwrap();
        std::fs::create_dir_all(old.join("ab")).unwrap();
        std::fs::write(old.join("ab/ab00000000000002-256.jpg"), b"alt").unwrap();
        std::fs::write(old.join("ab/ab00000000000003-256.jpg"), b"neu").unwrap();
        assert_eq!(move_into(&old, &new).unwrap(), 1);
        assert!(!old.exists());
        assert_eq!(std::fs::read(new.join("ab/ab00000000000002-256.jpg")).unwrap(), b"x");
        assert!(new.join("ab/ab00000000000003-256.jpg").exists());
        // nothing there: nothing to do
        assert_eq!(move_into(&old, &new).unwrap(), 0);
        // the moved cache is read completely
        assert_eq!(Cache::open(&new).occupied().1, 3);
        std::fs::remove_dir_all(d).unwrap();
    }
}

#[cfg(test)]
mod x3f_shape_tests {
    use super::*;

    /// Shape check for X3F (`GRAINEO_TEST_X3F_DIR`, every X3F there; skipped without it): the library thumbnail
    /// (embedded preview turned by the header rotation) and the upright size the library stores (preview size and
    /// orientation, see `exif::read`) describe the same shape. A mismatch draws a photo squeezed into a cell of the
    /// other orientation (forum report, Classic file shown narrow and tall).
    #[test]
    fn x3f_thumbnail_and_stored_shape_agree() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_X3F_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_X3F_DIR not set, skipped");
            return;
        };
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f"))).collect();
        files.sort();
        let mut checked = 0;
        for p in &files {
            let Ok((img, _)) = load(p, "X3F", 320) else {
                eprintln!("{}: no embedded preview", p.display());
                continue;
            };
            let thumb = img.width() as f32 / img.height() as f32;
            let c = crate::exif::read(p, "X3F").unwrap_or_default();
            let (Some(w), Some(h)) = (c.width, c.height) else {
                eprintln!("{}: thumbnail {}×{}, no stored size", p.display(), img.width(), img.height());
                continue;
            };
            let stored = if matches!(c.orientation, Some(5..=8)) { h as f32 / w as f32 } else { w as f32 / h as f32 };
            eprintln!("{}: thumbnail {}×{} ({thumb:.3}), stored {w}×{h} orientation {:?} ({stored:.3}), header rotation {:?}", p.display(), img.width(), img.height(), c.orientation, x3f::read_header_rotation(p));
            assert!((thumb / stored - 1.0).abs() < 0.05, "{}: thumbnail {thumb:.3} against stored {stored:.3}", p.display());
            checked += 1;
        }
        eprintln!("checked: {checked} of {}", files.len());
    }
}

#[cfg(test)]
mod nef_tests {
    use super::*;

    /// NEF/NRW sample files (`GRAINEO_TEST_NEF_DIR`, e.g. the CC0 files of raw.pixls.us; skipped without it): the
    /// fast way finds a preview for every file, also for High Efficiency NEFs, with the same aspect ratio and
    /// orientation as the RAW reader's full-size preview.
    /// Pentax PEF keeps its full-size JPEG in IFD2 (chained after IFD0, not a SubIFD): the large level comes from it
    /// instead of developing the sensor data. `GRAINEO_TEST_PEF`: a PEF file (e.g. a K-5 file from raw.pixls.us).
    #[test]
    fn pef_takes_the_full_size_jpeg() {
        let Some(p) = std::env::var_os("GRAINEO_TEST_PEF").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_PEF not set, skipped");
            return;
        };
        let (img, meta) = nef_fast(&p, 2560).expect("no fast preview from the PEF");
        assert!(img.width().max(img.height()) >= 2560, "{}×{}", img.width(), img.height());
        assert!(meta.camera.as_deref().is_some_and(|c| c.to_ascii_uppercase().contains("PENTAX")), "{:?}", meta.camera);
    }

    #[test]
    fn nef_fast_matches_the_raw_reader() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_NEF_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_NEF_DIR not set, skipped");
            return;
        };
        let mut n = 0;
        for p in std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())) {
            if !p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("nef") || e.eq_ignore_ascii_case("nrw")) {
                continue;
            }
            for min in [400, 1600] {
                let (fast, meta) = nef_fast(&p, min).unwrap_or_else(|| panic!("no fast preview: {}", p.display()));
                assert!(fast.width().max(fast.height()) >= min, "{} {min}: {}×{}", p.display(), fast.width(), fast.height());
                assert!(meta.camera.as_deref().is_some_and(|c| c.to_ascii_uppercase().contains("NIKON") || c.contains("COOLPIX")), "{}: {:?}", p.display(), meta.camera);
                let src = rawler::rawsource::RawSource::new(&p).unwrap();
                let (slow, _) = from_source(&src, min).unwrap();
                let ratio = |i: &RgbImage| i.width() as f32 / i.height() as f32;
                assert!((ratio(&fast) - ratio(&slow)).abs() < 0.02, "{}: aspect {} vs {}", p.display(), ratio(&fast), ratio(&slow));
            }
            n += 1;
        }
        assert!(n > 0, "no NEF/NRW in {}", dir.display());
    }

    /// Old Panasonic/Leica `.RAW` without a format number (DMC-FZ50, Digilux 3; `GRAINEO_TEST_PANASONIC_RAW_DIR`, skipped
    /// without it): the start of the file alone is an error of the reader, not a panic (each one was logged as a crash),
    /// and the preview comes from the whole file. `GRAINEO_TEST_KEEP` writes the previews there.
    #[test]
    fn old_panasonic_raw_previews_without_a_panic() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_PANASONIC_RAW_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_PANASONIC_RAW_DIR not set, skipped");
            return;
        };
        let mut n = 0;
        for p in std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())) {
            if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("raw")) {
                continue;
            }
            let (header, whole) = read_header(&p, 1 << 20).unwrap();
            assert!(!whole);
            let src = rawler::rawsource::RawSource::new_from_shared_vec(std::sync::Arc::new(header)).with_path(&p);
            let dec = rawler::get_decoder(&src).unwrap();
            assert!(dec.raw_image(&src, &Default::default(), true).is_err(), "{}: the start alone is no image", p.display());
            let (img, meta) = raw_preview(&p, 1024).unwrap();
            assert!(img.width().max(img.height()) >= 1024, "{}: {}×{}", p.display(), img.width(), img.height());
            assert!(meta.camera.is_some());
            if let Some(out) = std::env::var_os("GRAINEO_TEST_KEEP") {
                img.save(std::path::Path::new(&out).join(p.with_extension("png").file_name().unwrap())).unwrap();
            }
            n += 1;
        }
        assert!(n > 0, "no RAW in {}", dir.display());
    }

    /// A RAW of a camera the RAW reader does not know and a RAW cut short (`GRAINEO_TEST_UNKNOWN_DIR`, files
    /// `unknown-camera.*` and `truncated.*`; skipped without it): the unknown camera still gets the embedded camera JPEG
    /// as tile, the cut file at least does not panic.
    #[test]
    fn unknown_camera_and_truncated_raw_keep_the_camera_preview() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_UNKNOWN_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_UNKNOWN_DIR not set, skipped");
            return;
        };
        for p in std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())) {
            if !p.file_stem().is_some_and(|s| s == "unknown-camera" || s == "truncated") {
                continue;
            }
            match raw_preview(&p, 400) {
                Ok((img, _)) => {
                    eprintln!("{}: {}x{}", p.display(), img.width(), img.height());
                    assert!(img.width().max(img.height()) >= 160, "{}", p.display());
                }
                // a file cut short may have lost its preview (Sony keeps IFD0 at the end of the file)
                Err(e) if p.file_stem().is_some_and(|s| s == "truncated") => eprintln!("{}: no preview ({e})", p.display()),
                Err(e) => panic!("{}: {e}", p.display()),
            }
        }
    }

    /// A folder of RAW sample files of every kind (`GRAINEO_TEST_FORMATS_DIR`, e.g. the CC0 files of raw.pixls.us,
    /// also in subfolders; skipped without it): every file the list knows as RAW gets a thumbnail,
    /// also those without an embedded preview (CRW, SRW, MRW, IIQ, cinema DNG …), and a large level that is not a
    /// tiny embedded preview blown up. Files the decoder cannot read at all (GoPro GPR) are not in the list.
    #[test]
    fn every_raw_format_gets_a_preview() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_FORMATS_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_FORMATS_DIR not set, skipped");
            return;
        };
        let mut dirs = vec![dir.clone()];
        let mut n = 0;
        while let Some(d) = dirs.pop() {
            for p in std::fs::read_dir(&d).unwrap().filter_map(|e| e.ok().map(|e| e.path())) {
                if p.is_dir() {
                    dirs.push(p);
                    continue;
                }
                let Some(f) = crate::format_from_extension(&p.to_string_lossy()) else { continue };
                if !crate::is_raw(f) || f == "X3F" || f == "X3I" {
                    continue;
                }
                let (small, _) = raw_preview(&p, 400).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                assert!(small.width().max(small.height()) >= 200, "{}: {}x{}", p.display(), small.width(), small.height());
                let (large, _) = raw_preview(&p, 2560).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                assert!(large.width().max(large.height()) * 2 >= 2560 || large.width().max(large.height()) >= 900, "{}: {}x{}", p.display(), large.width(), large.height());
                n += 1;
            }
        }
        assert!(n > 0, "no RAW in {}", dir.display());
    }

    /// ORF sample files (`GRAINEO_TEST_ORF_DIR`, e.g. the CC0 files of raw.pixls.us, also in subfolders; skipped
    /// without it): the RAW reader offers no preview for ORF, the maker-note reader finds one with the sensor's
    /// aspect ratio and the camera name (files without one in the maker note get a preview from the sensor data).
    #[test]
    fn orf_fast_finds_the_preview() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_ORF_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_ORF_DIR not set, skipped");
            return;
        };
        let mut files = Vec::new();
        let mut dirs = vec![dir.clone()];
        while let Some(d) = dirs.pop() {
            for p in std::fs::read_dir(&d).unwrap().filter_map(|e| e.ok().map(|e| e.path())) {
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("orf")) {
                    files.push(p);
                }
            }
        }
        assert!(!files.is_empty(), "no ORF in {}", dir.display());
        for p in files {
            // a few early compacts (C-7070) store no preview in the maker note: the tile comes from the sensor data
            let Some((img, meta)) = orf_fast(&p, 400) else {
                let (img, _) = raw_preview(&p, 400).unwrap_or_else(|e| panic!("no preview: {}: {e}", p.display()));
                assert!(img.width().max(img.height()) >= 400, "{}", p.display());
                continue;
            };
            let ratio = img.width().max(img.height()) as f32 / img.width().min(img.height()) as f32;
            assert!(img.width().max(img.height()) >= 400 && (ratio - 4.0 / 3.0).abs() < 0.02, "{}: {}×{}", p.display(), img.width(), img.height());
            assert!(meta.camera.is_some(), "{}: no camera", p.display());
            assert!(raw_preview(&p, 400).is_ok(), "{}", p.display());
        }
    }

    /// SRW and IIQ sample files (`GRAINEO_TEST_FORMATS_DIR`, also in subfolders; skipped without it): the own readers
    /// find the embedded preview for the tile level, with the sensor's aspect ratio (3:2 or 4:3) and the camera name;
    /// the large level of an SRW comes from the full-size JPEG, that of an IIQ (thumbnail only) is left to the fallback.
    #[test]
    fn srw_and_iiq_fast_find_the_preview() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_FORMATS_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_FORMATS_DIR not set, skipped");
            return;
        };
        let mut dirs = vec![dir];
        let mut n = 0;
        while let Some(d) = dirs.pop() {
            for p in std::fs::read_dir(&d).unwrap().filter_map(|e| e.ok().map(|e| e.path())) {
                if p.is_dir() {
                    dirs.push(p);
                    continue;
                }
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                if ext != "srw" && ext != "iiq" {
                    continue;
                }
                let fast = |min| if ext == "srw" { srw_fast(&p, min) } else { iiq_fast(&p, min) };
                let (img, meta) = fast(400).unwrap_or_else(|| panic!("no fast preview: {}", p.display()));
                let ratio = img.width().max(img.height()) as f32 / img.width().min(img.height()) as f32;
                assert!(img.width().max(img.height()) >= 280 && ((ratio - 1.5).abs() < 0.03 || (ratio - 4.0 / 3.0).abs() < 0.03), "{}: {}x{}", p.display(), img.width(), img.height());
                assert!(meta.camera.is_some() && meta.capture.is_some(), "{}: {:?}", p.display(), meta);
                if ext == "srw" {
                    let (large, _) = fast(2560).unwrap_or_else(|| panic!("no large preview: {}", p.display()));
                    assert!(large.width().max(large.height()) >= 2560, "{}", p.display());
                } else {
                    assert!(fast(2560).is_none(), "{}", p.display());
                }
                n += 1;
            }
        }
        assert!(n > 0, "no SRW/IIQ found");
    }
}

/// Manual probe over real files (not run by default): `GRAINEO_TIFF_PROBE_DIR=<folder> cargo test -p library
/// tiff_probe -- --ignored --nocapture` prints, per file, the structural check verdict and the preview result and time
/// at both levels through the real path ([`load`]: check, ImageIO under the time limit).
#[cfg(test)]
mod tiff_probe {
    /// Removing photos of another library (same file numbers, other photos) leaves the developed previews alone.
    #[test]
    fn a_removal_from_another_library_keeps_the_previews() {
        crate::test_safety::own_folders();
        let (file, level) = (9_200_001, 256);
        assert!(super::write_developed(file, level, &image::RgbImage::new(8, 8)));
        super::forget_files(&std::env::temp_dir().join("other/library.sqlite"), &[file]);
        assert!(super::has_developed(file, level));
        super::forget_files(&crate::db_path(), &[file]);
        assert!(!super::has_developed(file, level));
    }

    #[test]
    #[ignore]
    fn tiff_probe() {
        let Ok(dir) = std::env::var("GRAINEO_TIFF_PROBE_DIR") else { return };
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        for p in files {
            let check = crate::tiff_check::check(&p);
            let mut out = format!("{:<34} check {:<10}", p.file_name().unwrap().to_string_lossy(), if check.is_ok() { "ok" } else { "DEFECT" });
            for level in [super::small(), super::large()] {
                let t = sysdirs::clock::Instant::now();
                let r = super::load(&p, "TIFF", level);
                let ms = t.elapsed().as_millis();
                match r {
                    Ok((img, _)) => out += &format!(" | {level}: {}x{} {ms} ms", img.width(), img.height()),
                    Err(e) => out += &format!(" | {level}: ERR {e} {ms} ms"),
                }
            }
            if check.is_err() {
                // what ImageIO itself does with the file (no check, 30 s limit)
                for level in [super::small(), super::large()] {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let q = p.clone();
                    let t = sysdirs::clock::Instant::now();
                    std::thread::spawn(move || {
                        let _ = tx.send(crate::imageio::thumb(&q, level, true).map(|r| (r.0, r.1)));
                    });
                    match rx.recv_timeout(std::time::Duration::from_secs(30)) {
                        Ok(r) => out += &format!(" | imageio {level}: {r:?} {} ms", t.elapsed().as_millis()),
                        Err(_) => out += &format!(" | imageio {level}: HANG > 30 s"),
                    }
                }
            }
            println!("{out}");
        }
    }
}
