//! What a photo says about its too bright highlights ([`Found`]), measured once and kept: in memory and as a small note
//! beside the disk cache.
//!
//! It is measured on the photo as it opens (starting values, exposure 0), never on the current edit, so the automatic
//! strength and the top do not wander while a slider moves. A base made for other settings leads to the same result: then
//! the base of the starting values is fetched for the measurement.

use super::{cells, Evidence, FULL, WHITE};
use crate::{Calibration, Linear, Settings, SppKey};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Counts up when the measurement changes (stored notes are then measured again).
const REVISION: u32 = 4;
/// Edge length of a cell of the stored trust (pixels of the base).
pub(super) const TRUST_CELL: usize = 16;
/// Smallest log2 count and range of the stored brightness of the guesses.
const LEVELS: (f32, f32) = (8.0, 10.0);
/// How much the darker guesses and the brighter measured ones beside them count for it: each EV weighs 2 ^ this as much.
const LEAN: (f32, f32) = (4.0, 8.0);
/// Radius (pixels) of the strip around the guesses that tells how bright the measured ones are where they end.
const RIM: usize = 4;
/// Reach of that brightness around the guesses (radius of the bell in cells).
const LEVEL_REACH: usize = 6;
/// Photos kept in memory.
const KEPT: usize = 256;

/// The measurement of one photo.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Found {
    /// 0 … 1: how much of the return the photo itself suggests
    pub strength: f32,
    /// log2 of the count below which nearly everything worth it lies
    pub top: f32,
    /// both for the grey value in black and white: drawing that is colour alone does not count there
    pub grey_strength: f32,
    pub grey_top: f32,
    /// log2 of the count below which nearly everything the sensor measured lies, in colour and in black and white
    pub peak: f32,
    pub grey_peak: f32,
    /// log2 of the count only stray pixels exceed ([`brightest`]), in colour and in black and white
    pub bright: f32,
    pub grey_bright: f32,
    /// how much of the strength arrives ([`Evidence::share`])
    pub share: f32,
    pub grey_share: f32,
    /// where the colour is a guess; `None`: nowhere
    pub trust: Option<Trust>,
    /// how bright the guesses and the measured pixels beside them are, around them, in colour and in black and white
    /// ([`Trust::levels`])
    pub guessed: Option<[Trust; 2]>,
    pub grey_guessed: Option<[Trust; 2]>,
}

/// Trust in the colour (0 a guess … 255 measured), smooth, in cells of the whole photo.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Trust {
    pub(super) gw: usize,
    pub(super) gh: usize,
    /// cells per width and height of the photo
    pub(super) across: [f32; 2],
    /// runs of equal values: value, length (most of a photo is measured)
    runs: Vec<(u8, u32)>,
}

impl Trust {
    fn new(cells: &[f32], gw: usize, gh: usize, across: [f32; 2]) -> Self {
        let mut runs: Vec<(u8, u32)> = Vec::new();
        for v in cells.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8) {
            match runs.last_mut() {
                Some((last, n)) if *last == v => *n += 1,
                _ => runs.push((v, 1)),
            }
        }
        Self { gw, gh, across, runs }
    }

    /// The cells row by row, 0 … 1.
    pub(super) fn cells(&self) -> Vec<f32> {
        let mut v: Vec<f32> = self.runs.iter().flat_map(|(v, n)| std::iter::repeat_n(f32::from(*v) / 255.0, *n as usize)).collect();
        v.resize(self.gw * self.gh, 1.0);
        v
    }

    /// From one value per pixel of a picture of `w × h`, each the mean of `scale × scale` pixels of the base; `None` when every colour was measured.
    pub(super) fn of(trust: &[f32], w: usize, h: usize, scale: usize) -> Option<Self> {
        let cell = TRUST_CELL.div_ceil(scale);
        if trust.iter().all(|t| *t >= 1.0) {
            return None;
        }
        let (c, gw, gh) = cells(trust, w, h, cell);
        Some(Self::new(&super::bell(&c, gw, gh, 1), gw, gh, [w as f32 / cell as f32, h as f32 / cell as f32]))
    }

    /// Brightness (log2 count of the brightest channel of `data`) in and around the cells with guesses, read back by
    /// [`Self::level_cells`]: of the guesses, as a mean that follows the darker ones, so that none of them turns grey; and of
    /// the measured pixels right beside them, as a mean that follows the brighter ones, so that they keep their drawing.
    fn levels(data: &[f32], trust: &[f32], w: usize, h: usize, scale: usize) -> Option<[Self; 2]> {
        use rayon::prelude::*;
        let cell = TRUST_CELL.div_ceil(scale);
        if trust.iter().all(|t| *t >= 1.0) {
            return None;
        }
        let mean = |share: &[f32], lean: f32| {
            let bright: Vec<f32> = data.par_chunks(3).zip(share).map(|(p, n)| n * (lean * (p[0].max(p[1]).max(p[2]).max(1.0).log2() - LEVELS.0)).exp2()).collect();
            let ((sum, gw, gh), (share, ..)) = (cells(&bright, w, h, cell), cells(share, w, h, cell));
            let (sum, share) = (super::bell(&sum, gw, gh, LEVEL_REACH), super::bell(&share, gw, gh, LEVEL_REACH));
            let level: Vec<f32> = sum.iter().zip(&share).map(|(s, n)| if *n > 1e-4 { ((s / n).max(1e-30).log2() / lean / LEVELS.1).clamp(0.0, 1.0) } else { 0.0 }).collect();
            Self::new(&level, gw, gh, [w as f32 / cell as f32, h as f32 / cell as f32])
        };
        let guess: Vec<f32> = trust.iter().map(|t| 1.0 - t).collect();
        let beside: Vec<f32> = crate::quattro::box_blur(&guess, w, h, RIM.div_ceil(scale)).par_iter().zip(trust).map(|(g, t)| g.max(0.0) * t).collect();
        Some([mean(&guess, -LEAN.0), mean(&beside, LEAN.1)])
    }

    /// The cells of [`Self::levels`] as log2 counts.
    pub(super) fn level_cells(&self) -> Vec<f32> {
        self.cells().into_iter().map(|v| LEVELS.0 + v * LEVELS.1).collect()
    }

    /// The same places after the lens correction `key` of the photo at `path`.
    fn through_lens(&self, path: &Path, key: &crate::lens::GeoKey) -> Self {
        let data = self.cells().into_iter().flat_map(|v| [v, 1.0, 1.0]).collect();
        let lin = Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: self.gw, height: self.gh, data, detail: None };
        let lin = crate::lens::correct_base(path, key, lin);
        // the correction of the vignetting brightens all three channels alike
        let v: Vec<f32> = lin.data.chunks_exact(3).map(|p| p[0] / p[1].max(1e-6)).collect();
        Self::new(&v, self.gw, self.gh, self.across)
    }
}

impl Found {
    /// The value of the slider the photo suggests in colour or in black and white: its strength as far as it arrives.
    /// 0 where the automatic changes nothing.
    pub fn suggested(&self, monochrome: bool) -> f32 {
        super::AUTO_FULL * if monochrome { self.grey_strength * self.grey_share } else { self.strength * self.share }
    }

    /// The measurement for a picture whose lens correction is `lens`.
    pub(super) fn through_lens(self: &Arc<Self>, path: &Path, lens: Option<&crate::lens::GeoKey>) -> Arc<Self> {
        match (&self.trust, lens) {
            (Some(t), Some(k)) => {
                let moved = |t: &Option<[Trust; 2]>| t.as_ref().map(|t| t.each_ref().map(|t| t.through_lens(path, k)));
                Arc::new(Self { trust: Some(t.through_lens(path, k)), guessed: moved(&self.guessed), grey_guessed: moved(&self.grey_guessed), ..(**self).clone() })
            }
            _ => self.clone(),
        }
    }

    /// Measures `counts`, the base of the starting values reduced by `scale`; `trust` (one value per pixel) is only asked for when something
    /// is too bright.
    fn measure(cal: &Calibration, counts: &Linear, scale: usize, trust: impl FnOnce() -> Option<Vec<f32>>) -> Self {
        let (w, h) = (counts.width, counts.height);
        let levels = |s: &Settings| {
            let tone = crate::output_tone(cal, s, cal.mode(s.color_mode.as_deref()));
            (super::output_level(cal, s, &tone, WHITE), super::output_level(cal, s, &tone, FULL).log2())
        };
        let colour = Settings::default();
        let (white, full) = levels(&colour);
        let sure = if super::anything_above(&counts.data, white) { trust() } else { None };
        let e = Evidence::of(&counts.data, w, h, white, sure.as_deref(), scale);
        let mono = Settings { monochrome: true, ..Settings::default() };
        let (grey_white, grey_full) = levels(&mono);
        let grey = crate::grey_of_counts(cal, &mono);
        let seen: Vec<f32> = {
            use rayon::prelude::*;
            counts.data.par_chunks(3).flat_map_iter(|p| [grey([p[0], p[1], p[2]]); 3]).collect()
        };
        let g = Evidence::of(&seen, w, h, grey_white, sure.as_deref(), scale);
        Self { strength: e.strength, top: full + e.top, grey_strength: g.strength, grey_top: grey_full + g.top, peak: full + e.peak, grey_peak: grey_full + g.peak, bright: brightest(&counts.data), grey_bright: brightest(&seen), share: e.share, grey_share: g.share, trust: sure.as_deref().and_then(|t| Trust::of(t, w, h, scale)), guessed: sure.as_deref().and_then(|t| Trust::levels(&counts.data, t, w, h, scale)), grey_guessed: sure.as_deref().and_then(|t| Trust::levels(&seen, t, w, h, scale)) }
    }
}

/// log2 of the brightest channel that all but one in [`STRAY`] pixels of `data` stay below.
fn brightest(data: &[f32]) -> f32 {
    use rayon::prelude::*;
    let level = |p: &[f32]| p[0].max(p[1]).max(p[2]).max(1.0).log2();
    let zero = || vec![0u32; BINS];
    let bins = data.par_chunks(3 * 65536).fold(zero, |mut b, part| {
        part.chunks_exact(3).for_each(|p| b[((level(p) * PER_EV) as usize).min(BINS - 1)] += 1);
        b
    }).reduce(zero, |a, b| a.iter().zip(&b).map(|(a, b)| a + b).collect());
    let mut left = (data.len() / 3 / STRAY) as u32;
    let i = bins.iter().rposition(|n| { let over = *n > left; left = left.saturating_sub(*n); over }).unwrap_or(0);
    (i + 1) as f32 / PER_EV
}
const STRAY: usize = 50_000;
/// Steps of [`brightest`]: per EV, and all of them.
const PER_EV: f32 = 100.0;
const BINS: usize = 2000;

type Known = Vec<(PathBuf, Arc<Found>)>;
static KNOWN: Mutex<Known> = Mutex::new(Vec::new());
/// One measurement at a time: a second asker waits for the first instead of developing the same photo again.
static MEASURING: Mutex<()> = Mutex::new(());

fn remember(path: &Path, f: &Arc<Found>) {
    remember_in(&KNOWN, path, f);
}

fn remember_in(list: &Mutex<Known>, path: &Path, f: &Arc<Found>) {
    let mut k = list.lock().unwrap_or_else(|e| e.into_inner());
    k.retain(|(p, _)| p != path);
    if k.len() >= KEPT {
        k.remove(0);
    }
    k.push((path.to_path_buf(), f.clone()));
}

/// The measurement of the photo at `path` from memory only (cheap, for the interface).
pub fn known(path: &Path) -> Option<Arc<Found>> {
    recall_in(&KNOWN, path)
}

fn recall_in(list: &Mutex<Known>, path: &Path) -> Option<Arc<Found>> {
    list.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(p, _)| p == path).map(|(_, f)| f.clone())
}

/// [`known`], else from the stored note (reads a small file).
pub fn recall(path: &Path) -> Option<Arc<Found>> {
    known(path).or_else(|| {
        let found: Found = serde_json::from_slice(&crate::diskcache::note(path, "highlights-return", REVISION)?).ok()?;
        let f = Arc::new(found);
        remember(path, &f);
        Some(f)
    })
}

/// The measurement of the photo at `path`, made now if it is not known; `base`: the base at hand with its key, used when
/// it is the one of the starting values. `None` for cameras without the return or when the photo cannot be developed.
/// Blocking, possibly for seconds: worker threads only.
pub(crate) fn find(path: &Path, cal: &Calibration, base: Option<(&SppKey, &Linear)>) -> Option<Arc<Found>> {
    if !super::possible(cal) {
        return None;
    }
    if let Some(f) = recall(path) {
        return Some(f);
    }
    let _one = MEASURING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = known(path) {
        return Some(f);
    }
    let prepared = cal.is_prepared();
    // without the lens correction: the places of the guesses are known before it
    let key = SppKey { lens: None, ..Settings::default().spp_key_at(path, prepared) };
    let go_on = std::sync::atomic::AtomicBool::new(false);
    let own;
    let counts = match base.filter(|(k, _)| **k == key) {
        Some((_, lin)) => lin,
        None => {
            own = crate::diskcache::working_key(path, &key, &go_on).ok()?;
            &own
        }
    };
    let found = Arc::new(Found::measure(cal, counts, 1, || trust(path, &key, counts, &go_on)));
    remember(path, &found);
    if let Ok(bytes) = serde_json::to_vec(&*found) {
        crate::diskcache::store_note(path, "highlights-return", REVISION, &bytes);
    }
    Some(found)
}

/// Measurements on first pictures, until the one of the exact base is there: never stored, never for an export.
static FIRST: Mutex<Known> = Mutex::new(Vec::new());

/// Measures the photo at `path` on its first picture, so that the automatic return and its slider start with nearly the
/// value of the exact one. `counts`: the picture in counts, reduced by `scale`, and the trust in its colours. Nothing when the photo is measured.
pub(crate) fn measure_first(path: &Path, cal: &Calibration, scale: usize, counts: impl FnOnce() -> (Linear, Option<Vec<f32>>)) {
    if !super::possible(cal) || recall(path).is_some() || first(path).is_some() {
        return;
    }
    let (counts, trust) = counts();
    remember_in(&FIRST, path, &Arc::new(Found::measure(cal, &counts, scale, || trust)));
}

/// What [`measure_first`] found (cheap, for the interface).
pub(crate) fn first(path: &Path) -> Option<Arc<Found>> {
    recall_in(&FIRST, path)
}

/// Trust in the colour per pixel of the base of `key` (`counts`): 0 where the sensor clipped and the rebuild had to guess.
fn trust(path: &Path, key: &SppKey, counts: &Linear, cancel: &std::sync::atomic::AtomicBool) -> Option<Vec<f32>> {
    let (w, h) = (counts.width, counts.height);
    if key.prepared {
        let p = crate::quattro::prepared_for(path, key.engine, key.variant).ok()?;
        return Some(p.rescue.as_ref()?.trust(w, h, (p.raw.columns / w.max(1)).max(1)));
    }
    if !crate::highlight_rebuild::enabled_merrill() {
        return None;
    }
    if crate::highlight_post::weight(path).is_none() {
        // the base came from the disk cache: developing it once tells the places
        crate::spp::working_key(path, key, cancel).ok()?;
    }
    let weight = crate::highlight_post::weight(path)??;
    ((weight.width, weight.height) == (w, h)).then(|| weight.values().iter().map(|v| if *v >= 1.0 { 0.0 } else { 1.0 }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_is_small_and_reads_back() {
        let (w, h) = (640, 480);
        let v: Vec<f32> = (0..w * h).map(|i| if i % w < 100 && i / w < 100 { 0.0 } else { 1.0 }).collect();
        let t = Trust::of(&v, w, h, 1).expect("a guess");
        assert!(t.runs.len() < 200, "{}", t.runs.len());
        let c = t.cells();
        assert_eq!(c.len(), t.gw * t.gh);
        assert!(c[0] < 0.01 && c[t.gw * t.gh - 1] == 1.0);
        let f = Found { strength: 0.4, top: 12.5, grey_strength: 0.3, grey_top: 12.0, peak: 12.6, grey_peak: 12.1, bright: 12.7, grey_bright: 12.2, share: 0.5, grey_share: 1.0, trust: Some(t), guessed: None, grey_guessed: None };
        assert_eq!(serde_json::from_slice::<Found>(&serde_json::to_vec(&f).unwrap()).unwrap(), f);
        assert!(Trust::of(&vec![1.0; w * h], w, h, 1).is_none());
    }
}
