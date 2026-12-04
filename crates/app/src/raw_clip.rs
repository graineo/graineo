//! Where the RAW of the open photo is clipped (the sensor overflowed, before the highlight reconstruction): a coarse
//! map, one bit per colour channel and cell, for the pointer dots of the display (scope_pointer.rs: red ring) and the
//! mark "RAW" in its readout box.
//!
//! Computed once per photo ("compute once in full": not per setting), in the background at low priority, after the
//! first preview of the photo was rendered; the UI never waits for it and shows no red ring until it is there.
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

/// Longest side of the map in cells.
const MAP_SIDE: usize = 768;

/// One bit per channel (R = 1, G = 2, B = 4) and cell.
#[derive(Debug, PartialEq)]
pub struct ClipMap {
    cols: usize,
    rows: usize,
    bits: Vec<u8>,
}

impl ClipMap {
    /// The map of a `width`×`height` image whose value at (x, y) is clipped in the channels of `clipped(x, y)`
    /// (bits as in the map): a cell is set when any of its pixels is.
    pub fn build(width: usize, height: usize, clipped: impl Fn(usize, usize) -> u8 + Sync) -> Self {
        use rayon::prelude::*;
        let step = width.max(height).div_ceil(MAP_SIDE).max(1);
        let (cols, rows) = (width.div_ceil(step).max(1), height.div_ceil(step).max(1));
        let mut bits = vec![0u8; cols * rows];
        bits.par_chunks_mut(cols).enumerate().for_each(|(r, line)| {
            for y in r * step..((r + 1) * step).min(height) {
                for x in 0..width {
                    line[x / step] |= clipped(x, y);
                }
            }
        });
        Self { cols, rows, bits }
    }

    /// As [`Self::build`], stopping (`None`) as soon as `stop` says so (checked per row of cells).
    pub fn build_cancellable(width: usize, height: usize, stop: &(dyn Fn() -> bool + Sync), clipped: impl Fn(usize, usize) -> u8 + Sync) -> Option<Self> {
        use rayon::prelude::*;
        let step = width.max(height).div_ceil(MAP_SIDE).max(1);
        let (cols, rows) = (width.div_ceil(step).max(1), height.div_ceil(step).max(1));
        let mut bits = vec![0u8; cols * rows];
        bits.par_chunks_mut(cols).enumerate().try_for_each(|(r, line)| {
            if stop() {
                return Err(());
            }
            for y in r * step..((r + 1) * step).min(height) {
                for x in 0..width {
                    line[x / step] |= clipped(x, y);
                }
            }
            Ok(())
        }).ok()?;
        Some(Self { cols, rows, bits })
    }

    /// Clipped channels anywhere in the neighbourhood `span` (fractions of the image) around u,v: the maximum, not the
    /// mean, so a few overflowed values already count. `None` outside the image.
    pub fn at(&self, u: f32, v: f32, span: [f32; 2]) -> Option<[bool; 3]> {
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return None;
        }
        let cell = |t: f32, n: usize| ((t.clamp(0.0, 1.0) * n as f32) as usize).min(n - 1);
        let (c0, c1) = (cell(u - span[0] / 2.0, self.cols), cell(u + span[0] / 2.0, self.cols));
        let (r0, r1) = (cell(v - span[1] / 2.0, self.rows), cell(v + span[1] / 2.0, self.rows));
        let mut b = 0u8;
        for r in r0..=r1 {
            for c in c0..=c1 {
                b |= self.bits[r * self.cols + c];
            }
        }
        Some(std::array::from_fn(|k| b & (1 << k) != 0))
    }
}

/// Maps of the last few photos: `None` while computed, or when the photo has none (no RAW, prepared Sigma camera).
static MAPS: Mutex<Vec<(PathBuf, Option<Arc<ClipMap>>)>> = Mutex::new(Vec::new());
/// Photos whose map is kept (a few: going back and forth needs no new decode; a map is at most 768×512 bytes).
const KEEP: usize = 4;

fn maps() -> std::sync::MutexGuard<'static, Vec<(PathBuf, Option<Arc<ClipMap>>)>> {
    MAPS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A Bayer/X-Trans photo shown now whose map is not computed yet: computed only when a pointer with the RAW ring
/// asks for it ([`at`]) and the photo has been shown for [`MOSAIC_DWELL`] (a second decode of the whole RAW is
/// expensive: flicking through photos must not start one per photo).
struct Wanted {
    path: PathBuf,
    since: std::time::Instant,
    mosaic: bool,
}

static WANTED: Mutex<Option<Wanted>> = Mutex::new(None);
const MOSAIC_DWELL: std::time::Duration = std::time::Duration::from_secs(1);
/// Generation of the shown photo: a map computation of an older one stops (before and while building the map).
static SHOWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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
        let p = path.to_path_buf();
        let generation = SHOWN.load(std::sync::atomic::Ordering::Relaxed);
        ensure(path, move || {
            let rb = sensor_view::RawImage::open(&p).ok()?;
            if SHOWN.load(std::sync::atomic::Ordering::Relaxed) != generation {
                return None;
            }
            let sat = rb.saturation_color();
            let z = rb.crop;
            ClipMap::build_cancellable(z.w, z.h, &|| SHOWN.load(std::sync::atomic::Ordering::Relaxed) != generation, |x, y| {
                let (sx, sy) = (z.x + x, z.y + y);
                let c = rb.color(sx, sy);
                if rb.value(sx, sy) >= sat[c] { 1 << c } else { 0 }
            })
        });
    }
}

/// The small pool computing the maps: two threads at background priority (never the app's main pool).
fn pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .thread_name(|i| format!("raw-clip-{i}"))
            .start_handler(|_| {
                library::platform::background_priority();
                pools::set_intent(pools::Intent::Idle);
            })
            .build()
            .ok()
    })
    .as_ref()
}

/// Starts computing the map of photo `path` once (nothing when it is there or being computed; one computation at a
/// time); `make` runs in the small background pool.
fn ensure(path: &Path, make: impl FnOnce() -> Option<ClipMap> + Send + 'static) {
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    {
        let mut m = maps();
        if m.iter().any(|(p, _)| p == path) {
            return;
        }
        if BUSY.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        m.insert(0, (path.to_path_buf(), None));
        m.truncate(KEEP);
    }
    let Some(pool) = pool() else {
        BUSY.store(false, std::sync::atomic::Ordering::Release);
        return;
    };
    let path = path.to_path_buf();
    pool.spawn(move || {
        let t = std::time::Instant::now();
        let made = make().map(Arc::new);
        crate::log(&format!("raw clip map {}: {} in {} ms", path.display(), if made.is_some() { "made" } else { "none" }, t.elapsed().as_millis()));
        let mut m = maps();
        match m.iter().position(|(p, _)| *p == path) {
            // stopped for another photo: forget it, so coming back computes it
            Some(i) if made.is_none() && cancelled_for(&path) => {
                m.remove(i);
            }
            Some(i) => m[i].1 = made,
            None => {}
        }
        drop(m);
        BUSY.store(false, std::sync::atomic::Ordering::Release);
    });
}

fn cancelled_for(path: &Path) -> bool {
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_none_or(|w| w.path != path)
}

/// Sigma photo `path` with its raw layers and calibration (called after a preview was rendered): cheap, the layers
/// are in memory already.
pub fn ensure_sigma(path: &Path, raw: &Arc<x3f::RawImage>, cal: &Arc<develop::Calibration>) {
    shown(path, false);
    let (raw, cal) = (raw.clone(), cal.clone());
    ensure(path, move || {
        let clip = develop::raw_clip(&cal)?;
        let [x0, y0, x1, y1] = cal.active;
        if x1 >= raw.columns || y1 >= raw.rows || x1 < x0 || y1 < y0 {
            return None;
        }
        Some(ClipMap::build(x1 - x0 + 1, y1 - y0 + 1, |x, y| {
            let p = raw.pixel(y0 + y, x0 + x);
            (0..3).fold(0u8, |b, c| if p[c] as f32 >= clip[c] { b | 1 << c } else { b })
        }))
    });
}

/// The photo shown now (a rendering of it started); a computation for another one stops.
fn shown(path: &Path, mosaic: bool) {
    let mut w = WANTED.lock().unwrap_or_else(|e| e.into_inner());
    if w.as_ref().is_some_and(|w| w.path == path) {
        return;
    }
    SHOWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    *w = Some(Wanted { path: path.to_path_buf(), since: std::time::Instant::now(), mosaic });
}

/// Bayer or X-Trans photo `path` is shown (other files: no map). Computes nothing yet: the map needs a second decode
/// of the whole RAW, started only on demand ([`at`]).
pub fn ensure_mosaic(path: &Path) {
    shown(path, true);
}

/// A finished image (JPEG, HEIC, TIFF …) is shown: it has no RAW, so no map (opening it as a RAW only failed after a
/// full decode, e.g. 118 s for 200 MP).
pub fn shown_finished(path: &Path) {
    shown(path, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map that is no longer wanted stops while it is built.
    #[test]
    fn building_stops_when_asked() {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let done = std::sync::atomic::AtomicUsize::new(0);
        let m = ClipMap::build_cancellable(2000, 1000, &|| stop.load(std::sync::atomic::Ordering::Relaxed), |_, _| {
            if done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 10_000 {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            0
        });
        assert!(m.is_none());
        assert!(done.load(std::sync::atomic::Ordering::Relaxed) < 2000 * 1000);
        let full = ClipMap::build_cancellable(200, 100, &|| false, |x, y| u8::from((x, y) == (5, 5)));
        assert_eq!(full, Some(ClipMap::build(200, 100, |x, y| u8::from((x, y) == (5, 5)))));
    }

    /// Cost of one map of a Bayer/X-Trans photo (the second decode), formerly paid for every photo shown:
    /// `GRAINEO_RAW_DIR=<folder> cargo test -p graineo --release raw_clip -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cost_of_a_mosaic_map() {
        let Ok(dir) = std::env::var("GRAINEO_RAW_DIR") else { return };
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let t = std::time::Instant::now();
            let Ok(rb) = sensor_view::RawImage::open(&e.path()) else { continue };
            let sat = rb.saturation_color();
            let z = rb.crop;
            let m = ClipMap::build(z.w, z.h, |x, y| {
                let c = rb.color(z.x + x, z.y + y);
                if rb.value(z.x + x, z.y + y) >= sat[c] { 1 << c } else { 0 }
            });
            println!("{}: {} ms, map {} bytes", e.file_name().to_string_lossy(), t.elapsed().as_millis(), m.bits.len());
        }
    }

    /// A Bayer/X-Trans photo computes nothing until a pointer asks after the dwell time.
    #[test]
    fn mosaic_map_only_on_demand() {
        let p = Path::new("/nonexistent/raw-clip-test.cr2");
        ensure_mosaic(p);
        assert_eq!(at(p, 0.5, 0.5, [0.0; 2]), None);
        assert!(!maps().iter().any(|(q, _)| q == p), "no computation before the dwell time");
    }

    #[test]
    fn a_clipped_value_marks_its_cell_and_the_neighbourhood() {
        // 2000×1000 (step 3): red clipped at one pixel, green in a small field, blue nowhere
        let m = ClipMap::build(2000, 1000, |x, y| {
            let r = if (x, y) == (1500, 200) { 1 } else { 0 };
            let g = if (100..110).contains(&x) && (900..910).contains(&y) { 2 } else { 0 };
            r | g
        });
        assert_eq!(m.at(1500.0 / 2000.0, 200.0 / 1000.0, [0.0; 2]), Some([true, false, false]));
        assert_eq!(m.at(0.5, 0.5, [0.0; 2]), Some([false; 3]));
        // near the red pixel: only within the neighbourhood
        assert_eq!(m.at(1510.0 / 2000.0, 200.0 / 1000.0, [0.0; 2]), Some([false; 3]));
        assert_eq!(m.at(1510.0 / 2000.0, 200.0 / 1000.0, [0.012, 0.012]), Some([true, false, false]));
        assert_eq!(m.at(105.0 / 2000.0, 905.0 / 1000.0, [0.0; 2]), Some([false, true, false]));
        assert_eq!(m.at(1.5, 0.5, [0.0; 2]), None);
    }
}
