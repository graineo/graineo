//! Where the RAW of the open photo is clipped (the sensor overflowed, before the highlight reconstruction): a coarse
//! map, one bit per colour channel and cell, for the pointer dots of the display (scope_pointer.rs: red ring) and the
//! mark "RAW" in its readout box.
//!
//! Computed once per photo ("compute once in full": not per setting) by the engine (`Job::RawClip`,
//! [`engine::raw_clip`]) at low priority, after the first preview of the photo was rendered; the UI never waits for it
//! and shows no red ring until it is there. This module keeps the maps of the last photos and decides when one is
//! wanted; the app sends the jobs it asks for ([`take_requests`]) and hands their answers back ([`arrived`]).
//! - Sigma (Merrill, the raw layers of the own pipeline): a layer value at or above [`develop::raw_clip`];
//!   the prepared cameras (Quattro, Classic) treat their highlights while being prepared, so their raw image no
//!   longer shows the overflow: no map, white rings only.
//! - Bayer and X-Trans: the saturation the sensor analysis measures per colour ([`sensor_view::RawImage::saturation_color`],
//!   a pile-up at the maximum), each sensor value at or above it.
//!
//! The map covers the developed image before crop and rotation (the active area of a Sigma file, the crop of the
//! sensor otherwise), the same frame as the zone map of the tone equalizer and the overlays of the sensor view.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub use engine::raw_clip::{ClipMap, Source};

/// Maps of the last few photos: `None` while computed, or when the photo has none (no RAW, prepared Sigma camera).
static MAPS: Mutex<Vec<(PathBuf, Option<Arc<ClipMap>>)>> = Mutex::new(Vec::new());
/// Photos whose map is kept (a few: going back and forth needs no new decode; a map is at most 768×512 bytes).
const KEEP: usize = 4;

fn maps() -> std::sync::MutexGuard<'static, Vec<(PathBuf, Option<Arc<ClipMap>>)>> {
    MAPS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The photo shown now. A Bayer/X-Trans photo whose map is not computed yet: computed only when a pointer with the RAW
/// ring asks for it ([`at`]) and the photo has been shown for [`MOSAIC_DWELL`] (a second decode of the whole RAW is
/// expensive: flicking through photos must not start one per photo).
struct Wanted {
    path: PathBuf,
    since: sysdirs::clock::Instant,
    mosaic: bool,
    /// the map being computed for this photo stops when another one is shown
    cancel: engine::live::Cancel,
}

static WANTED: Mutex<Option<Wanted>> = Mutex::new(None);
const MOSAIC_DWELL: std::time::Duration = std::time::Duration::from_secs(1);

/// Maps to compute (one at a time): the jobs the app sends next.
static REQUESTS: Mutex<Vec<engine::jobs::Job>> = Mutex::new(Vec::new());
/// A map is being computed.
static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Clipped RAW channels around u,v of photo `path` (fractions of the whole developed image, `span` as for
/// [`ClipMap::at`]); `None` while the map is not there. Asking is what starts the map of a Bayer/X-Trans photo.
pub fn at(path: &Path, u: f32, v: f32, span: [f32; 2]) -> Option<[bool; 3]> {
    let found = maps().iter().find(|(p, _)| p == path).map(|(_, m)| m.clone());
    match found {
        Some(m) => m?.at(u, v, span),
        None => {
            start_wanted(path);
            None
        }
    }
}

fn start_wanted(path: &Path) {
    let ready = {
        let w = WANTED.lock().unwrap_or_else(|e| e.into_inner());
        w.as_ref().is_some_and(|w| w.mosaic && w.path == path && w.since.elapsed() >= MOSAIC_DWELL)
    };
    if ready {
        ensure(path, Source::Mosaic);
    }
}

/// The photo shown now (a rendering of it started); a computation for another one stops.
fn shown(path: &Path, mosaic: bool) {
    let mut w = WANTED.lock().unwrap_or_else(|e| e.into_inner());
    if w.as_ref().is_some_and(|w| w.path == path) {
        return;
    }
    if let Some(old) = w.take() {
        old.cancel.cancel();
    }
    *w = Some(Wanted { path: path.to_path_buf(), since: sysdirs::clock::Instant::now(), mosaic, cancel: engine::live::Cancel::new() });
}

/// Asks the engine once for the map of photo `path` (nothing when it is there or being computed; one computation at a
/// time).
fn ensure(path: &Path, source: Source) {
    let cancel = {
        let w = WANTED.lock().unwrap_or_else(|e| e.into_inner());
        match w.as_ref().filter(|w| w.path == path) {
            Some(w) => w.cancel.clone(),
            None => return,
        }
    };
    let mut m = maps();
    if m.iter().any(|(p, _)| p == path) || BUSY.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    m.insert(0, (path.to_path_buf(), None));
    m.truncate(KEEP);
    REQUESTS.lock().unwrap_or_else(|e| e.into_inner()).push(engine::jobs::Job::RawClip { path: path.to_path_buf(), source, cancel });
}

/// The jobs to send (each frame, by the app).
pub fn take_requests() -> Vec<engine::jobs::Job> {
    std::mem::take(&mut *REQUESTS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Answer of `Job::RawClip` for photo `path` (`None`: it has no map, or the computation stopped).
pub fn arrived(path: &Path, map: Option<ClipMap>) {
    let stopped = map.is_none() && WANTED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_none_or(|w| w.path != path);
    let mut m = maps();
    match m.iter().position(|(p, _)| p == path) {
        // stopped for another photo: forget it, so coming back computes it
        Some(i) if stopped => {
            m.remove(i);
        }
        Some(i) => m[i].1 = map.map(Arc::new),
        None => {}
    }
    drop(m);
    BUSY.store(false, std::sync::atomic::Ordering::Release);
}

/// Bayer or X-Trans photo `path` is shown (other files: no map). Computes nothing yet: the map needs a second decode
/// of the whole RAW, started only on demand ([`at`]).
pub fn ensure_mosaic(path: &Path) {
    shown(path, true);
}

/// A preview of the open photo `loaded` arrived: where its RAW is clipped is worked out once per photo, in the
/// engine (the kind of photo decides how, see [`engine::raw_clip`]).
pub fn rendered(loaded: &engine::docs::Loaded) {
    let p = &loaded.previews;
    match &loaded.facts {
        Some(f) if f.finished => shown_finished(&p.path),
        Some(_) => ensure_mosaic(&p.path),
        None => {
            shown(&p.path, false);
            ensure(&p.path, Source::Sigma(p.doc));
        }
    }
}

/// A finished image (JPEG, HEIC, TIFF …) is shown: it has no RAW, so no map (opening it as a RAW only failed after a
/// full decode, e.g. 118 s for 200 MP).
pub fn shown_finished(path: &Path) {
    shown(path, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Bayer/X-Trans photo computes nothing until a pointer asks after the dwell time.
    #[test]
    fn mosaic_map_only_on_demand() {
        let p = Path::new("/nonexistent/raw-clip-test.cr2");
        ensure_mosaic(p);
        assert_eq!(at(p, 0.5, 0.5, [0.0; 2]), None);
        assert!(!maps().iter().any(|(q, _)| q == p), "no computation before the dwell time");
    }
}
