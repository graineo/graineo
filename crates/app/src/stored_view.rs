//! Best stored version of a photo for a given size and development state: the large level of the preview store
//! ([`library::preview::large`]), when it shows exactly the photo's current development and is large enough.
//!
//! - **State:** a stored large preview counts only when its fingerprint ([`crate::browse::large`], written with every
//!   large preview: offline copy, developed large level, slideshow render) equals the fingerprint the photo's current
//!   settings should have ([`crate::browse::expected`]). The texture alone does not say what it shows: an offline copy
//!   of a JPEG or an unedited copy made before an edit would otherwise stand in for the development.
//! - **Size:** [`MIN_SHARE_PERCENT`] of the long edge needed is enough (see there).
//! - **Storing:** what the slideshow developed in screen size goes into the same store, reduced to the large level,
//!   marked as developed and stamped with its fingerprint ([`store`]) – also for photos on this Mac and photos only
//!   viewed (not in the library). It is an offline entry of the store: for a photo on another drive it is its offline copy
//!   (the limit of the offline copies); for a photo on this Mac it is ordinary cache that counts towards the cache limit
//!   (trimmed least recently used first, `Store::set_local_images`). "Regenerate" removes both. Never anywhere else than
//!   in the app's cache folder.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Share of the needed long edge a stored version must have to serve without developing again. A slideshow shows
/// photos from a distance and at rest: a version of 60 % of the screen's edge, scaled up by the GPU, still looks sharp
/// at viewing distance, while developing a RAW in screen size costs seconds of processor per slide on a slow machine
/// (tester report, slideshow sluggish). With the default large level (2560 px) this covers screens up to ≈ 4260 px
/// wide (4K at full size, a 5K screen with a photo not filling it).
pub const MIN_SHARE_PERCENT: u32 = 60;

/// Does a stored version with long edge `have` serve a photo that needs `need` pixels?
pub fn large_enough(have: u32, need: u32) -> bool {
    have as u64 * 100 >= need as u64 * MIN_SHARE_PERCENT as u64
}

/// Does the stored large preview show the current development? `stamp`: its fingerprint, if any; `expected`: the
/// fingerprint of the photo's current settings.
pub fn current(stamp: Option<u64>, expected: u64) -> bool {
    stamp == Some(expected)
}

/// What a caller gets for a photo.
#[derive(Clone)]
pub enum Version<T> {
    /// shows the current development and is large enough
    Ready(T),
    /// a current version is in the store and being read (a moment)
    Loading,
    /// nothing usable stored (none, outdated or too small): develop
    Missing,
}

/// Decide from what is known: `stamp_current` ([`current`]), the loaded texture's long edge, whether the store holds the
/// level at all. Pure (unit tests).
pub fn decide<T>(stamp_current: bool, loaded: Option<(T, u32)>, in_store: bool, need: u32) -> Version<T> {
    if !stamp_current {
        return Version::Missing;
    }
    match loaded {
        Some((t, edge)) if large_enough(edge, need) => Version::Ready(t),
        // loaded but too small: the stored one is the same file, reading it again does not help
        Some(_) => Version::Missing,
        None if in_store => Version::Loading,
        None => Version::Missing,
    }
}

/// Where a render of one photo goes: the preview store, its key and level, the library file (textures), the original's
/// path (fingerprint) and the fingerprint the render shows.
pub struct Target {
    pub cache: std::sync::Arc<library::preview::Cache>,
    pub image: i64,
    pub key: u64,
    pub file: i64,
    pub path: PathBuf,
    pub fingerprint: u64,
}

/// Files whose stored large version was replaced (the library drops its texture of them).
static REPLACED: Mutex<Vec<i64>> = Mutex::new(Vec::new());

/// Store a render (any size) as the photo's large version: reduced to the large level, marked as developed, with its
/// fingerprint. Call on a background thread (encodes a JPEG, writes a file). Returns: stored.
pub fn store(t: &Target, img: image::RgbImage) -> bool {
    let level = library::preview::large();
    let img = library::preview::downscale(img, level);
    use library::preview::store::{Kind, Look, Mark, Space, Written};
    let mark = Mark { look: Look::Developed, fp: Some(t.fingerprint), src: None, rev: 0 };
    // (a photo only viewed has no image ID: the stand-in of its file, as everywhere in the store)
    let written = t.cache.store().write(library::preview::store::store_id(t.image, t.key), Kind::Offline, &img, &mark, Space::Keep);
    if written != Written::Yes {
        crate::log(&format!("stored version {}: not written ({})", t.path.display(), if written == Written::NoSpace { "space" } else { "failed" }));
        return false;
    }
    crate::log(&format!("stored version {}: {}x{}", t.path.display(), img.width(), img.height()));
    // a developed large level of an earlier edit (offline copies) would be taken before this one when the store's
    // entry is made again; the stamp below no longer describes it
    if library::preview::has_developed(t.file, level) {
        library::preview::remove_developed(t.file, &[level]);
    }
    crate::browse::set_large(&t.path, level, t.fingerprint);
    REPLACED.lock().unwrap_or_else(|e| e.into_inner()).push(t.file);
    true
}

/// Files whose stored version was replaced since the last call.
pub fn take_replaced() -> Vec<i64> {
    std::mem::take(&mut *REPLACED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Fingerprint of the large level stored for `path`.
pub fn stamp(path: &Path) -> Option<u64> {
    crate::browse::large(path, library::preview::large())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixty_percent_of_the_edge_is_enough() {
        assert!(large_enough(2560, 2560));
        assert!(large_enough(2560, 3024), "Retina laptop full screen");
        assert!(large_enough(2560, 3840), "4K full screen: 67 %");
        assert!(!large_enough(2560, 5120), "5K full screen: 50 %");
        assert!(large_enough(600, 1000) && !large_enough(599, 1000));
    }

    #[test]
    fn an_outdated_or_missing_stamp_never_serves() {
        assert!(current(Some(7), 7));
        assert!(!current(Some(6), 7), "earlier edit or camera JPEG");
        assert!(!current(None, 7), "no stamp: unknown what it shows");
        assert!(matches!(decide(false, Some(("tex", 2560)), true, 2000), Version::Missing));
        assert!(matches!(decide::<&str>(false, None, true, 2000), Version::Missing), "not even read");
    }

    #[test]
    fn current_versions_serve_when_loaded_and_large_enough() {
        assert!(matches!(decide(true, Some(("tex", 2560)), true, 3024), Version::Ready("tex")));
        assert!(matches!(decide(true, Some(("tex", 1024)), true, 3024), Version::Missing), "too small: develop");
        assert!(matches!(decide::<&str>(true, None, true, 3024), Version::Loading));
        assert!(matches!(decide::<&str>(true, None, false, 3024), Version::Missing));
    }
}
