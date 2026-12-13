//! Where the RAW of a photo is clipped (the sensor overflowed, before the highlight reconstruction): a coarse map, one
//! bit per colour channel and cell, computed in the engine (`Job::RawClip`) for the pointer dots of the display
//! (`app/src/raw_clip.rs` keeps the maps and decides when one is wanted).
//! - Sigma (Merrill, the raw layers of the own pipeline): a layer value at or above [`develop::raw_clip`];
//!   the prepared cameras (Quattro, Classic) treat their highlights while being prepared: no map.
//! - Bayer and X-Trans: the saturation the sensor analysis measures per colour ([`sensor_view::RawImage::saturation_color`],
//!   a pile-up at the maximum), each sensor value at or above it (a second decode of the whole RAW).
//!
//! The map covers the developed image before crop and rotation (the active area of a Sigma file, the crop of the
//! sensor otherwise).

use std::path::Path;

/// Longest side of the map in cells.
const MAP_SIDE: usize = 768;

/// One bit per channel (R = 1, G = 2, B = 4) and cell.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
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

/// Which data a map is made from.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Source {
    /// the raw layers of the loaded Sigma photo
    Sigma(crate::DocId),
    /// the Bayer/X-Trans file, decoded once more
    Mosaic,
}

/// The map of photo `path` from `source`, in the small background pool; `None` when the photo has none (prepared
/// Sigma camera, not a RAW) or `stop` said so meanwhile.
pub fn make(path: &Path, source: &Source, stop: &(dyn Fn() -> bool + Sync)) -> Option<ClipMap> {
    let pool = pool()?;
    pool.install(|| match source {
        Source::Sigma(id) => {
            let (e, cal) = crate::docs::previews(*id)?;
            let raw = e.raw;
            let clip = develop::raw_clip(&cal)?;
            let [x0, y0, x1, y1] = cal.active;
            if x1 >= raw.columns || y1 >= raw.rows || x1 < x0 || y1 < y0 {
                return None;
            }
            ClipMap::build_cancellable(x1 - x0 + 1, y1 - y0 + 1, stop, |x, y| {
                let p = raw.pixel(y0 + y, x0 + x);
                (0..3).fold(0u8, |b, c| if p[c] as f32 >= clip[c] { b | 1 << c } else { b })
            })
        }
        Source::Mosaic => {
            let rb = sensor_view::RawImage::open(path).ok()?;
            if stop() {
                return None;
            }
            let sat = rb.saturation_color();
            let z = rb.crop;
            ClipMap::build_cancellable(z.w, z.h, stop, |x, y| {
                let (sx, sy) = (z.x + x, z.y + y);
                let c = rb.color(sx, sy);
                if rb.value(sx, sy) >= sat[c] { 1 << c } else { 0 }
            })
        }
    })
}

/// The small pool computing the maps: two threads at background priority (never the main pool).
fn pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .thread_name(|i| format!("raw-clip-{i}"))
            .start_handler(|_| {
                pools::platform::background_priority();
                pools::set_intent(pools::Intent::Idle);
            })
            .build()
            .ok()
    })
    .as_ref()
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
    /// `GRAINEO_RAW_DIR=<folder> cargo test -p engine --release raw_clip -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cost_of_a_mosaic_map() {
        let Ok(dir) = std::env::var("GRAINEO_RAW_DIR") else { return };
        for e in sysdirs::vfs::read_dir(dir).unwrap().flatten() {
            let t = sysdirs::clock::Instant::now();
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
