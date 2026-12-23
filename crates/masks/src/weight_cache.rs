//! The weights of the layers between two renderings: one owner, one key, bounded memory.
//!
//! A slider step used to rasterize every mask again: the weights of every layer (brush strokes dab by dab, gradients,
//! raster leaves resampled, refined edges) were computed for every step, although the step touched one slider of one
//! layer. The strokes stay what is stored; the weights are derived, so they are kept here, per layer, under a key that
//! holds everything they depend on:
//!
//! - the mask (its JSON, compared whole: the stored truth, no hash that could collide) and the refined edge,
//! - the crop: whole image size (`view.full`), offset and the size of the crop,
//! - the picture the layer sees, **only** when a leaf reads it (luminance, colour, colour range, auto brush, refined
//!   edge; see [`reads_picture`]): a fingerprint of every value, so a change of an earlier layer or of any slider before
//!   the stage gives another key. Geometry-only layers keep their weights through every global slider step.
//!
//! Not kept: a layer whose raster leaf is not there yet (pending, or not resolvable now: the weights would change when it
//! arrives), the weights of "Haut glätten" (computed in the same step as the smoothing), and sizes above [`ENTRY_MAX`]
//! (a full-size export renders once; keeping 96 MB per layer would only push the useful entries out).
//!
//! The strength of a layer (`amount`) is not part of the weights, so its slider does not invalidate them.
//! Memory: [`BUDGET`] bytes in all by default (15 masks of a preview take 170 MB, of a 3.6 MP crop 220 MB), emptied by
//! [`clear`] under memory pressure. When it is full, the least recently used entry goes only if it was not used in the
//! last two rounds of the layers; otherwise the newcomer is not kept (cycling through more layers than fit would
//! otherwise push out exactly the one needed next, and nothing would ever be a hit). The prefix sums for growing strokes (`PREFIX` in the crate root) stay beside this: they serve a mask that
//! changes with every point, this serves masks that do not change.
//!
//! One global cache ([`get`], used by both compute paths of the stage); [`Cache`] itself is an instance so tests have
//! their own.

use super::*;
use std::sync::{Arc, Mutex};

/// Weights of one layer over its crop, shared with the cache.
pub type Weights = Arc<Vec<f32>>;

/// Default budget of all kept weights together (bytes).
pub const BUDGET: usize = 384 << 20;
/// Largest entry kept (bytes): a preview and a 100 % crop of the screen fit, a full-size export does not.
pub const ENTRY_MAX: usize = 48 << 20;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Key {
    mask: Vec<u8>,
    refine: u32,
    full: [usize; 2],
    offset: [usize; 2],
    size: [usize; 2],
    /// fingerprint of the picture the layer sees; 0 when the weights do not read it
    picture: u64,
}

struct Entry {
    key: Key,
    hash: u64,
    weights: Weights,
    used: u64,
}

struct State {
    entries: Vec<Entry>,
    bytes: usize,
    tick: u64,
    budget: usize,
    hits: u64,
    misses: u64,
}

/// Kept weights, hits and misses (see [`Cache::stats`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub entries: usize,
    pub bytes: usize,
    pub hits: u64,
    pub misses: u64,
}

/// A cache of layer weights.
pub struct Cache(Mutex<State>);

impl Cache {
    pub const fn new(budget: usize) -> Self {
        Self(Mutex::new(State { entries: Vec::new(), bytes: 0, tick: 0, budget, hits: 0, misses: 0 }))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sets the memory budget (bytes; 0 = keep nothing) and drops what no longer fits.
    pub fn set_budget(&self, bytes: usize) {
        let mut c = self.lock();
        c.budget = bytes;
        evict(&mut c, 0);
    }

    pub fn budget(&self) -> usize {
        self.lock().budget
    }

    /// Drops every kept weight (memory pressure, tests).
    pub fn clear(&self) {
        let mut c = self.lock();
        c.entries.clear();
        c.bytes = 0;
    }

    pub fn stats(&self) -> Stats {
        let c = self.lock();
        Stats { entries: c.entries.len(), bytes: c.bytes, hits: c.hits, misses: c.misses }
    }

    /// The weights of `layer` (without its strength) over the crop `view` of the picture `image` the layer sees: kept
    /// ones when nothing they depend on changed, otherwise computed and kept. `None`: not kept for this size or budget;
    /// the caller computes as before ([`Layer::weights`]).
    pub fn get(&self, layer: &Layer, image: Image<'_>, view: View) -> Result<Option<Weights>> {
        let bytes = image.width * image.height * 4;
        if bypassed() || bytes > ENTRY_MAX || bytes > self.budget() {
            return Ok(None);
        }
        let (key, hash) = key_of(layer, image, view)?;
        {
            let mut c = self.lock();
            c.tick += 1;
            let tick = c.tick;
            if let Some(e) = c.entries.iter_mut().find(|e| e.hash == hash && e.key == key) {
                e.used = tick;
                let w = e.weights.clone();
                c.hits += 1;
                return Ok(Some(w));
            }
            c.misses += 1;
        }
        let (weights, complete) = layer.weights_complete(image, view)?;
        let weights = Arc::new(weights);
        if complete {
            let mut c = self.lock();
            c.tick += 1;
            let tick = c.tick;
            // a second thread may have computed the same meanwhile
            if !c.entries.iter().any(|e| e.hash == hash && e.key == key) {
                make_room(&mut c, bytes);
                if c.bytes + bytes <= c.budget {
                    c.bytes += bytes;
                    c.entries.push(Entry { key, hash, weights: weights.clone(), used: tick });
                }
            }
        }
        Ok(Some(weights))
    }
}

/// Makes room for `room` bytes by dropping stale entries (not used within the last two rounds of the entries held).
fn make_room(c: &mut State, room: usize) {
    while !c.entries.is_empty() && c.bytes + room > c.budget {
        let (oldest, used) = c.entries.iter().enumerate().map(|(i, e)| (i, e.used)).min_by_key(|(_, u)| *u).expect("not empty");
        // each lookup and each insertion counts one tick: a round of n layers is about 2 n ticks
        if c.tick.saturating_sub(used) <= 4 * c.entries.len() as u64 {
            return;
        }
        c.bytes -= c.entries[oldest].weights.len() * 4;
        c.entries.swap_remove(oldest);
    }
}

/// Drops the least recently used entries until `room` bytes fit (budget lowered, tests).
fn evict(c: &mut State, room: usize) {
    while !c.entries.is_empty() && c.bytes + room > c.budget {
        let (oldest, _) = c.entries.iter().enumerate().min_by_key(|(_, e)| e.used).expect("not empty");
        c.bytes -= c.entries[oldest].weights.len() * 4;
        c.entries.swap_remove(oldest);
    }
}

static GLOBAL: Cache = Cache::new(BUDGET);

thread_local! {
    /// Cache switched off on this thread (tests compare against computing everything anew).
    static BYPASS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn bypassed() -> bool {
    BYPASS.with(|c| c.get())
}

/// Runs `f` on this thread without the cache (every weight is computed anew), for comparisons.
pub fn without<T>(f: impl FnOnce() -> T) -> T {
    let before = BYPASS.with(|c| c.replace(true));
    let out = f();
    BYPASS.with(|c| c.set(before));
    out
}

/// [`Cache::get`] on the global cache.
pub(crate) fn get(layer: &Layer, image: Image<'_>, view: View) -> Result<Option<Weights>> {
    GLOBAL.get(layer, image, view)
}

/// Sets the budget of the global cache (bytes; 0 = keep nothing).
pub fn set_budget(bytes: usize) {
    GLOBAL.set_budget(bytes)
}

/// Drops everything the global cache holds (memory pressure).
pub fn clear() {
    GLOBAL.clear()
}

/// Entries, bytes, hits and misses of the global cache since the start (measuring).
pub fn stats() -> Stats {
    GLOBAL.stats()
}

/// Do the weights of `layer` read the picture the layer sees?
pub(crate) fn reads_picture(layer: &Layer) -> bool {
    if layer.refines() {
        return true;
    }
    let mut reads = false;
    layer.mask.visit(&mut |m| reads |= matches!(m, Mask::Luminance { .. } | Mask::Color { .. } | Mask::ColorRange { .. } | Mask::Brush { auto: Some(_), .. }));
    reads
}

/// A fingerprint of every value of `data`, in parallel.
pub(crate) fn fingerprint(data: &[f32]) -> u64 {
    use std::hash::{Hash, Hasher};
    let parts: Vec<u64> = data
        .par_chunks(1 << 16)
        .map(|c| c.iter().fold(0xcbf29ce484222325u64, |a, v| (a ^ v.to_bits() as u64).wrapping_mul(0x100000001b3)))
        .collect();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

pub(crate) fn key_of(layer: &Layer, image: Image<'_>, view: View) -> Result<(Key, u64)> {
    use std::hash::{Hash, Hasher};
    let mask = serde_json::to_vec(&layer.mask).map_err(|e| e.to_string())?;
    let key = Key {
        mask,
        refine: if layer.refines() { layer.refine.to_bits() } else { 0 },
        full: view.full,
        offset: view.offset,
        size: [image.width, image.height],
        picture: if reads_picture(layer) { fingerprint(image.data) | 1 } else { 0 },
    };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&key.mask, key.refine, key.full, key.offset, key.size, key.picture).hash(&mut h);
    let hash = h.finish();
    Ok((key, hash))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize, k: f32) -> Vec<f32> {
        (0..w * h * 3).map(|i| ((i * 37 % 1000) as f32 / 1000.0) * k).collect()
    }

    fn layer(mask: Mask) -> Layer {
        Layer::new(mask, Adjustments { exposure: 0.4, ..Default::default() })
    }

    fn radial(cx: f32) -> Mask {
        Mask::Radial { center: [cx, 0.5], radii: [0.3, 0.2], angle: 0.1, feather: 0.5 }
    }

    fn luminance() -> Mask {
        Mask::Luminance { low: 0.1, high: 0.5, feather: 0.2 }
    }

    fn view(w: usize, h: usize) -> View {
        View { full: [w, h], offset: [0, 0] }
    }

    fn weights(c: &Cache, l: &Layer, data: &[f32], w: usize, h: usize, v: View) -> Weights {
        c.get(l, Image::new(w, h, data).unwrap(), v).unwrap().expect("kept")
    }

    #[test]
    fn same_layer_same_crop_is_kept_and_equals_the_computed_weights() {
        let c = Cache::new(BUDGET);
        let (w, h) = (48, 32);
        let data = picture(w, h, 1.0);
        let l = layer(radial(0.37));
        let a = weights(&c, &l, &data, w, h, view(w, h));
        let b = weights(&c, &l, &data, w, h, view(w, h));
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(*a, l.weights(Image::new(w, h, &data).unwrap(), view(w, h)).unwrap());
        assert_eq!((c.stats().hits, c.stats().misses), (1, 1));
    }

    #[test]
    fn every_dependency_is_part_of_the_key() {
        let c = Cache::new(BUDGET);
        let (w, h) = (48, 32);
        let data = picture(w, h, 1.0);
        let base = layer(radial(0.41));
        let a = weights(&c, &base, &data, w, h, view(w, h));
        // another mask
        assert!(!Arc::ptr_eq(&a, &weights(&c, &layer(radial(0.42)), &data, w, h, view(w, h))));
        // another crop of the whole picture, another whole picture
        assert!(!Arc::ptr_eq(&a, &weights(&c, &base, &data, w, h, View { full: [w, h], offset: [3, 2] })));
        assert!(!Arc::ptr_eq(&a, &weights(&c, &base, &data, w, h, View { full: [w * 2, h * 2], offset: [0, 0] })));
        // another crop size
        let small = picture(40, 30, 1.0);
        assert!(!Arc::ptr_eq(&a, &weights(&c, &base, &small, 40, 30, view(w, h))));
        // not the strength, not the sliders, not the name, and not the picture for a geometry-only mask
        let mut other = base.clone();
        other.amount = 0.5;
        other.adjustments.exposure = -1.0;
        other.name = Some("x".into());
        assert!(Arc::ptr_eq(&a, &weights(&c, &other, &picture(w, h, 0.5), w, h, view(w, h))));
    }

    #[test]
    fn masks_that_read_the_picture_follow_it() {
        let c = Cache::new(BUDGET);
        let (w, h) = (48, 32);
        let (d1, d2) = (picture(w, h, 1.0), picture(w, h, 0.5));
        for mask in [
            luminance(),
            Mask::Color { reference: [0.3, 0.3, 0.3], radius: 0.2, feather: 0.2 },
            Mask::ColorRange { samples: vec![[0.3, 0.2, 0.1]], radius: 0.1, feather: 0.1 },
            Mask::Brush { points: vec![[0.5, 0.5], [0.6, 0.5]], radius: 0.1, hardness: 0.5, flow: 1.0, density: 1.0, auto: Some(AutoMask { reference: [0.3, 0.3, 0.3], tolerance: 0.3 }) },
            Mask::Combine { operation: Operation::Intersect, left: Box::new(radial(0.43)), right: Box::new(luminance()) },
        ] {
            let l = layer(mask);
            let a = weights(&c, &l, &d1, w, h, view(w, h));
            assert!(Arc::ptr_eq(&a, &weights(&c, &l, &d1, w, h, view(w, h))));
            assert!(!Arc::ptr_eq(&a, &weights(&c, &l, &d2, w, h, view(w, h))), "{:?}", l.mask);
        }
        // a refined edge reads the picture, too
        let mut l = layer(radial(0.44));
        l.refine = 0.5;
        let a = weights(&c, &l, &d1, w, h, view(w, h));
        assert!(!Arc::ptr_eq(&a, &weights(&c, &l, &d2, w, h, view(w, h))));
        l.refine = 0.6;
        assert!(!Arc::ptr_eq(&a, &weights(&c, &l, &d1, w, h, view(w, h))));
    }

    #[test]
    fn a_raster_that_is_not_there_yet_is_not_kept() {
        let c = Cache::new(BUDGET);
        let (w, h) = (48, 32);
        let data = picture(w, h, 1.0);
        let id = raster::RasterData::from_weights(12, 8, &[1.0; 96]).id();
        let l = layer(Mask::Raster { raster: id.clone(), source: RasterSource::Painted, feather: 0.0, range: None, edge: 0.0 });
        let before = weights(&c, &l, &data, w, h, view(w, h));
        assert!(before.iter().all(|v| *v == 0.0), "pending raster: weight 0");
        // it arrives: the next rendering sees it (nothing stale was kept)
        raster::remember(Arc::new(raster::RasterData::from_weights(12, 8, &[1.0; 96])));
        let after = weights(&c, &l, &data, w, h, view(w, h));
        assert!(after.iter().any(|v| *v > 0.0));
        // and now it is kept
        assert!(Arc::ptr_eq(&after, &weights(&c, &l, &data, w, h, view(w, h))));
    }

    #[test]
    fn kept_weights_render_the_same_image_as_computing_every_time() {
        let (w, h) = (96, 64);
        let data = picture(w, h, 1.0);
        let doc = Document {
            version: 4,
            layers: vec![
                layer(radial(0.46)),
                layer(Mask::Brush { points: (0..40).map(|i| [0.2 + i as f32 * 0.015, 0.5]).collect(), radius: 0.05, hardness: 0.5, flow: 0.5, density: 1.0, auto: None }),
                layer(Mask::Combine { operation: Operation::Intersect, left: Box::new(radial(0.47)), right: Box::new(luminance()) }),
                Layer { amount: 0.6, ..layer(Mask::Linear { start: [0.5, 0.2], end: [0.5, 0.8] }) },
            ],
        };
        let image = Image::new(w, h, &data).unwrap();
        let v = view(w, h);
        let reference = without(|| apply_view_graded(image, &doc, v, &[]).unwrap());
        let cold = apply_view_graded(image, &doc, v, &[]).unwrap();
        let warm = apply_view_graded(image, &doc, v, &[]).unwrap();
        assert_eq!(reference, cold);
        assert_eq!(reference, warm);
        // a slider of one layer: the others keep their weights, the picture is the one computing everything gives
        let mut doc2 = doc.clone();
        doc2.layers[0].adjustments.exposure = 0.9;
        assert_eq!(without(|| apply_view_graded(image, &doc2, v, &[]).unwrap()), apply_view_graded(image, &doc2, v, &[]).unwrap());
    }

    #[test]
    fn the_budget_bounds_the_memory_stale_entries_go_and_cycling_does_not_thrash() {
        let (w, h) = (64, 64);
        let data = picture(w, h, 1.0);
        let entry = w * h * 4;
        let c = Cache::new(3 * entry);
        let ls: Vec<Layer> = (0..5).map(|i| layer(radial(0.5 + 0.001 * (i + 1) as f32 + 0.1))).collect();
        let kept: Vec<Weights> = ls[..3].iter().map(|l| weights(&c, l, &data, w, h, view(w, h))).collect();
        // full of fresh entries: the newcomers are computed but not kept, the first three stay hits (no thrashing)
        let newcomer = weights(&c, &ls[3], &data, w, h, view(w, h));
        assert!(!Arc::ptr_eq(&newcomer, &weights(&c, &ls[3], &data, w, h, view(w, h))));
        for (l, k) in ls[..3].iter().zip(&kept) {
            assert!(Arc::ptr_eq(k, &weights(&c, l, &data, w, h, view(w, h))));
        }
        assert!(c.stats().bytes <= 3 * entry);
        // layers 1 and 2 go on being used, layer 0 is not: it becomes stale and makes room for a newcomer
        for _ in 0..8 {
            weights(&c, &ls[1], &data, w, h, view(w, h));
            weights(&c, &ls[2], &data, w, h, view(w, h));
        }
        let fresh = weights(&c, &ls[3], &data, w, h, view(w, h));
        assert!(Arc::ptr_eq(&fresh, &weights(&c, &ls[3], &data, w, h, view(w, h))));
        assert!(!Arc::ptr_eq(&kept[0], &weights(&c, &ls[0], &data, w, h, view(w, h))));
        assert!(c.stats().bytes <= 3 * entry);
        // lowering the budget drops what no longer fits
        c.set_budget(entry);
        assert!(c.stats().bytes <= entry);
        // too big for the whole budget: never kept
        let big = picture(128, 128, 1.0);
        assert!(c.get(&ls[0], Image::new(128, 128, &big).unwrap(), view(128, 128)).unwrap().is_none());
        c.clear();
        assert_eq!(c.stats().bytes, 0);
    }
}
