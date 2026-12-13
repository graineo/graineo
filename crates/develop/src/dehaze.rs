//! Dehaze ("Dunst entfernen", −1 … +1) with sky protection ("Himmel schützen", 0 … 1).
//!
//! Global haze-reference subtraction in white-normalised camera RGB (after the white balance, so a neutral grey has
//! equal channels and the clip white is 1): one
//! haze colour A for the whole image, chosen as the mean of the darkest-channel candidates on an analysis grid of at
//! most 512 px (minimum filter with a large radius, after He, Sun & Tang, "Single Image Haze Removal Using Dark
//! Channel Prior", CVPR 2009), and black/white points from 1 % percentiles. Per pixel: a soft black-floor subtraction
//! (cubic knee), a haze share that grows with the slider (exponent 1 − 0.6·strength), the haze fraction t = min(q/A), a chroma gate (only achromatic or haze-coloured parts are treated as
//! haze, so vivid colours do not shift), a bounded gain, a saturation limit, white stays white (normalised by the
//! result for white) and a shadow guard (no channel loses much of its signal).
//!
//! Sky protection after darktable's haze removal (`src/iop/hazeremoval.c`, GPL-3.0): the lower bound of the
//! transmission is exp(−distance·d_max), with the depth d_max = −1.125·ln(1 − h95) of the haziest 5 % of the image;
//! the bound eases the correction where the haze is densest (sky, far distance) without touching the near scene.
//!
//! There is no spatial map: the analysis grid ([`HazeField`]) is computed once per image and only yields a few global
//! numbers per white balance (cached), so preview, crops, 100 % view, export and the GPU agree by construction.

use rayon::prelude::*;
use std::sync::{Arc, Mutex};

const EPS: f32 = 1.192_092_9e-7;
/// Longest edge of the analysis grid.
pub(crate) const GRID_EDGE: usize = 512;
/// Luminance weights in white-normalised camera RGB.
pub const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
/// Default of the slider "Himmel schützen".
pub const SKY_PROTECT_DEFAULT: f32 = 0.3;

/// Analysis grid: block means of the image in its own units.
#[derive(serde::Serialize, serde::Deserialize)]
struct Grid {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
}

/// Global numbers of one white balance (white-normalised units).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Estimate {
    /// haze colour
    pub a: [f32; 3],
    /// black point (1 % percentile, lowest channel)
    pub floor: f32,
    /// white point (99 % percentile, highest channel)
    pub white: f32,
    /// haze fraction reached by the haziest 5 % of the grid (sky protection)
    pub h95: f32,
}

/// Dehaze analysis of one image (whole image; crops and rescaled versions share it).
#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct HazeField {
    pub width: usize,
    pub height: usize,
    grid: Arc<Grid>,
    cache: Arc<Mutex<Vec<([u32; 3], Option<Estimate>)>>>,
}

impl std::fmt::Debug for HazeField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HazeField({}×{}, grid {}×{})", self.width, self.height, self.grid.w, self.grid.h)
    }
}

impl HazeField {
    /// Analysis grid of interleaved linear RGB `data` (`w × h`, any scale). `_scale` is kept for the callers (the grid
    /// only depends on the image).
    pub fn analyze(data: &[f32], w: usize, h: usize, _scale: f32) -> Self {
        let step = w.max(h).div_ceil(GRID_EDGE).max(1);
        let (gw, gh) = (w.div_ceil(step).max(1), h.div_ceil(step).max(1));
        let px: Vec<[f32; 3]> = (0..gw * gh)
            .into_par_iter()
            .map(|k| {
                let (gx, gy) = (k % gw, k / gw);
                let (x0, y0) = (gx * w / gw, gy * h / gh);
                let (x1, y1) = (((gx + 1) * w / gw).max(x0 + 1).min(w), ((gy + 1) * h / gh).max(y0 + 1).min(h));
                let mut acc = [0f64; 3];
                for y in y0..y1 {
                    for x in x0..x1 {
                        let i = (y * w + x) * 3;
                        for c in 0..3 {
                            acc[c] += data[i + c] as f64;
                        }
                    }
                }
                let n = ((x1 - x0) * (y1 - y0)).max(1) as f64;
                acc.map(|v| (v / n) as f32)
            })
            .collect();
        Self { width: w, height: h, grid: Arc::new(Grid { w: gw, h: gh, px }), cache: Arc::new(Mutex::new(Vec::new())) }
    }

    /// The analysis from its grid of cell means (`gw × gh` interleaved RGB, as [`Self::grid_cells`] gives them), e.g.
    /// computed on the card (`analysis_gpu::HazeCells`).
    pub fn from_cells(w: usize, h: usize, gw: usize, gh: usize, cells: &[f32]) -> Self {
        let px = cells.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        Self { width: w, height: h, grid: Arc::new(Grid { w: gw, h: gh, px }), cache: Arc::new(Mutex::new(Vec::new())) }
    }

    /// Grid size and cell means (interleaved RGB).
    pub fn grid_cells(&self) -> (usize, usize, Vec<f32>) {
        (self.grid.w, self.grid.h, self.grid.px.as_flattened().to_vec())
    }

    fn sized(&self, w: usize, h: usize) -> Self {
        Self { width: w, height: h, grid: self.grid.clone(), cache: self.cache.clone() }
    }

    /// Crop `[x, y, w, h]` (the correction is global: same numbers).
    pub fn crop(&self, _x: usize, _y: usize, w: usize, h: usize) -> Self {
        self.sized(w, h)
    }

    /// Downscaled to `w × h`.
    pub fn downsample(&self, _factor: usize, w: usize, h: usize) -> Self {
        self.sized(w, h)
    }

    /// For a rectangle `[x, y, w, h]` of the image.
    pub fn resample(&self, _full_w: usize, _full_h: usize, region: [usize; 4]) -> Self {
        self.sized(region[2], region[3])
    }

    /// Haze colour, black and white point for the white normalisation `norm` (factors per channel that make a neutral
    /// at clip level equal to 1), cached per normalisation. `None`: no haze candidate (e.g. a black image).
    pub fn estimate(&self, norm: [f32; 3]) -> Option<Estimate> {
        let key = norm.map(f32::to_bits);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, e)) = cache.iter().find(|(k, _)| *k == key) {
            return *e;
        }
        let e = estimate_grid(&self.grid, norm);
        if cache.len() > 8 {
            cache.remove(0);
        }
        cache.push((key, e));
        e
    }

    /// Parameters for slider position `amount` (−1 … +1) and sky protection `protect` (0 … 1; below 0: none, the
    /// plain reference); `norm` as in [`Self::estimate`]. `None` at 0 or without a haze estimate.
    pub fn at(&self, amount: f32, protect: f32, norm: [f32; 3]) -> Option<Dehaze> {
        let amount = amount.clamp(-1.0, 1.0);
        if amount == 0.0 || !amount.is_finite() || norm.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return None;
        }
        let mut e = self.estimate(norm)?;
        e.a = neutralised(e.a);
        Some(Dehaze::new(e, amount, protect, norm))
    }
}

/// Share of the estimated haze colour's chroma that is kept: the haze colour is mostly neutral at its estimated
/// brightness, so removing haze does not tint the image in the opposite colour (a cyan haze would turn a bright sky
/// pink; a neutral haze tone is the safer default for the same reason).
const HAZE_CHROMA: f32 = 0.25;

fn neutralised(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, LUMA);
    a.map(|v| l + (v - l) * HAZE_CHROMA)
}

fn min_filter(src: &[u32], w: usize, h: usize, r: usize) -> Vec<u32> {
    let mut tmp = vec![0u32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            let (a, b) = (x.saturating_sub(r), (x + r + 1).min(w));
            *v = src[y * w + a..y * w + b].iter().copied().min().unwrap_or(65535);
        }
    });
    let mut out = vec![0u32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let (a, b) = (y.saturating_sub(r), (y + r + 1).min(h));
        for (x, v) in row.iter_mut().enumerate() {
            *v = (a..b).map(|yy| tmp[yy * w + x]).min().unwrap_or(65535);
        }
    });
    out
}

fn estimate_grid(g: &Grid, norm: [f32; 3]) -> Option<Estimate> {
    let (w, h) = (g.w, g.h);
    let n = w * h;
    // 16-bit codes of the white-normalised grid, intensity r/4 + g/2 + b/4
    let codes: Vec<[u32; 4]> = g
        .px
        .iter()
        .map(|p| {
            let c: [u32; 3] = std::array::from_fn(|i| ((p[i] * norm[i]).clamp(0.0, 1.0) * 65535.0 + 0.5) as u32);
            [c[0], c[1], c[2], (c[0] >> 2) + (c[1] >> 1) + (c[2] >> 2)]
        })
        .collect();
    let radius = w.min(h).min(64) / 4;
    let dark = min_filter(&codes.iter().map(|c| c[0].min(c[1]).min(c[2])).collect::<Vec<_>>(), w, h, radius);
    // candidates: highest dark value, darker first on ties, then position; not at the border, not brighter than 1/4
    let wanted = (n / 1000).clamp(100, 1000);
    let mut cand: Vec<(u32, u32, usize)> = (0..n)
        .filter(|&i| {
            let (x, y) = (i % w, i / w);
            x >= radius && y >= radius && x + radius < w && y + radius < h && dark[i] != 0 && codes[i][3] <= 16384
        })
        .map(|i| (dark[i], codes[i][3], i))
        .collect();
    let order = |a: &(u32, u32, usize), b: &(u32, u32, usize)| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2));
    if cand.len() > wanted {
        cand.select_nth_unstable_by(wanted, order);
        cand.truncate(wanted);
    }
    let mut sum = [0f64; 3];
    for &(_, _, i) in &cand {
        for c in 0..3 {
            sum[c] += codes[i][c] as f64;
        }
    }
    let a: [f32; 3] = sum.map(|v| ((v / (65535.0 * cand.len().max(1) as f64)) as f32).clamp(0.0, 1.0));
    if cand.is_empty() || a.iter().all(|v| *v <= 0.0) {
        return None;
    }
    // black and white point: 1 % percentiles per channel on 256 bins
    let mut hist = vec![[0u32; 3]; 256];
    for c in &codes {
        for i in 0..3 {
            hist[(c[i] >> 8) as usize][i] += 1;
        }
    }
    let pc = (n / 100).max(1) as u32;
    let (mut lows, mut highs) = ([0f32; 3], [1f32; 3]);
    let (mut lc, mut hc) = ([0u32; 3], [0u32; 3]);
    for b in 0..256 {
        for i in 0..3 {
            if lc[i] < pc {
                lows[i] = b as f32 / 255.0;
            }
            if hc[i] < pc {
                highs[i] = (255 - b) as f32 / 255.0;
            }
            lc[i] += hist[b][i];
            hc[i] += hist[255 - b][i];
        }
    }
    for i in 0..3 {
        lows[i] = lows[i].min(0.95);
        highs[i] = highs[i].max(0.05);
        let center = (lows[i] * highs[i]).sqrt();
        if highs[i] <= 4.0 * lows[i] {
            lows[i] = (0.5 * center).min(0.95);
            highs[i] = (2.0 * center).max(0.05);
        }
    }
    // haze fraction of the haziest 5 % (sky protection)
    let mut frac: Vec<f32> = codes.iter().map(|c| (0..3).map(|i| c[i] as f32 / 65535.0 / a[i].max(EPS)).fold(f32::MAX, f32::min).clamp(0.0, 1.0)).collect();
    let k = (n * 95 / 100).min(n - 1);
    let h95 = *frac.select_nth_unstable_by(k, |x, y| x.total_cmp(y)).1;
    Some(Estimate { a, floor: lows[0].min(lows[1]).min(lows[2]), white: highs[0].max(highs[1]).max(highs[2]), h95 })
}

/// Parameters of one slider position.
#[derive(Clone, Copy, Debug)]
pub struct Dehaze {
    /// white normalisation (data → normalised)
    pub norm: [f32; 3],
    /// haze colour (normalised)
    pub a: [f32; 3],
    pub floor: f32,
    pub white: f32,
    /// signed strength (negative amounts count double: adding haze)
    pub strength: f32,
    /// lower bound of the transmission (sky protection; 0.05 without)
    pub t_min: f32,
    /// per-channel factor that keeps white at white
    pub renorm: [f32; 3],
    /// black floor subtracted when removing haze, and the haze colour after it (with its luminance)
    sub: f32,
    reference: [f32; 3],
    reference_luma: f32,
    /// exponent of the haze share 1 − 0.6·strength: at full strength more of the pixel counts as haze, so the slider
    /// reaches a strong effect at 1 while acting about as before at 0.5
    pub share_exp: f32,
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn saturation(v: [f32; 3]) -> f32 {
    let hi = v[0].max(v[1]).max(v[2]);
    if hi <= 0.0 {
        return 0.0;
    }
    (hi - v[0].min(v[1]).min(v[2])).max(0.0) / hi
}

fn soft_subtract(v: [f32; 3], a: f32) -> [f32; 3] {
    v.map(|x| {
        let d = x - a;
        let knee = (a - d.abs()).max(0.0);
        d.max(0.0) + knee * knee * knee / (6.0 * a * a).max(EPS)
    })
}

/// Sky protection: lower bound of the transmission for `protect` (0 … 1) and the haze fraction of the haziest 5 %.
pub fn t_min(protect: f32, h95: f32) -> f32 {
    let distance = 1.0 - 0.75 * protect.clamp(0.0, 1.0);
    let d_max = -1.125 * (1.0 - h95).max(1e-6).ln();
    (-distance * d_max).exp().clamp(1.0 / 1024.0, 1.0).max(0.05)
}

impl Dehaze {
    /// Without sky protection (`protect` < 0) the bound is a proven starting value of 0.05.
    pub fn new(e: Estimate, amount: f32, protect: f32, norm: [f32; 3]) -> Self {
        let strength = if amount > 0.0 { amount } else { 2.0 * amount };
        let t_min = if protect < 0.0 { 0.05 } else { t_min(protect, e.h95) };
        let floor = e.floor;
        let sub = if strength > 0.0 { (2.0 * strength).min(1.0) * floor } else { 0.0 };
        let mut reference = e.a.map(|v| v.max(EPS));
        if strength > 0.0 {
            reference = soft_subtract(reference, sub).map(|v| v.max(EPS));
        }
        let reference_luma = dot(reference, LUMA);
        let mut d = Self { norm, a: e.a, floor, white: e.white.max(0.05), strength, t_min, renorm: [1.0; 3], sub, reference, reference_luma, share_exp: if strength > 0.0 { 1.0 - 0.6 * strength.min(1.0) } else { 1.0 } };
        if strength > 0.0 {
            let w = d.white;
            let r = d.core([w; 3]);
            d.renorm = r.map(|v| w / v.max(EPS));
        }
        d
    }

    /// Haze-reference subtraction of one normalised, non-negative pixel.
    #[inline]
    fn core(&self, pixel: [f32; 3]) -> [f32; 3] {
        let s = self.strength;
        let reference = self.reference;
        let mut q = pixel;
        let mut residual = [0f32; 3];
        if s > 0.0 {
            let value = soft_subtract(pixel, self.sub);
            let mut fraction = self.reference_luma / (dot(value, LUMA) + self.reference_luma).max(EPS);
            if self.share_exp != 1.0 {
                // the stronger share applies to neutral, hazy pixels; colourful ones keep the plain share
                let sp = saturation(pixel);
                fraction = fraction.max(0.0).powf(1.0 - (1.0 - self.share_exp) * (1.0 - (5.0 * sp).min(1.0)));
            }
            q = [value[0] * fraction, value[1] * fraction, value[2] * fraction];
            let r = 1.0 - fraction;
            residual = [value[0] * r, value[1] * r, value[2] * r];
        }
        let raw_min = (q[0] / reference[0]).min(q[1] / reference[1]).min(q[2] / reference[2]);
        let mut transmission = raw_min.clamp(0.0, 1.0);
        if s > 0.0 {
            let norm = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt() + EPS;
            let d: [f32; 3] = std::array::from_fn(|c| q[c] - reference[c] * raw_min);
            let chroma = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() + EPS;
            let gate = 1.0 / (1.0 + (4.0 * (0.5 - (3.0 * norm - 8.0 * chroma) / norm)).exp());
            transmission *= gate;
            for c in 0..3 {
                residual[c] += q[c] * (1.0 - gate);
                q[c] *= gate;
            }
        }
        let floor = if s > 0.0 { self.t_min } else { 0.05 };
        let gain = 1.0 / (1.0 - transmission * s).max(floor);
        let mut out: [f32; 3] = std::array::from_fn(|c| residual[c] + reference[c] + (q[c] - reference[c]) * gain);
        let mut limit = ((2.0 * raw_min + 0.5) * (2.0 * raw_min + 0.5) + 1.0).sqrt() * saturation(q);
        if s > 0.0 {
            // colourful pixels may gain less saturation than neutral, hazy ones (no oversaturated flowers at 1)
            let sp = saturation(pixel);
            // and bright pixels less than dark ones: camera RGB (above all Foveon) looks paler than the output, so a
            // bright, seemingly pale colour would leave the output gamut and clip into flat patches
            let bright = (dot(pixel, LUMA) / self.white.max(EPS)).clamp(0.0, 1.0);
            let room = (1.0 - sp) * (1.0 - sp) * (1.0 - bright) * (1.0 - bright);
            limit = limit.min(sp + (limit - sp).max(0.0) * room);
        }
        let sat = saturation(out);
        if limit < sat {
            let l = dot(out, LUMA);
            let t = limit / sat;
            out = out.map(|v| l + (v - l) * t);
        }
        out
    }

    /// Applies to a pixel `p` in the units of the analysed data (`_k`: pixel index, unused – the correction is global).
    #[inline]
    pub fn pixel(&self, _k: usize, p: [f32; 3]) -> [f32; 3] {
        let rgb: [f32; 3] = std::array::from_fn(|c| p[c] * self.norm[c]);
        let mut c = self.core(rgb.map(|v| v.max(0.0)));
        if self.strength > 0.0 {
            for i in 0..3 {
                c[i] = c[i] * self.renorm[i] + rgb[i].min(0.0);
            }
            // shadow guard: blend back when a channel would lose much of its signal
            let mut loss = 0f32;
            for i in 0..3 {
                loss = loss.max((rgb[i] - c[i]).max(0.0) / rgb[i].abs().max(1e-6));
            }
            if loss > 0.0 {
                let t = 1.0 / (1.0 + loss);
                c = std::array::from_fn(|i| rgb[i] + (c[i] - rgb[i]) * t);
            }
        } else {
            for i in 0..3 {
                c[i] += rgb[i].min(0.0);
            }
        }
        std::array::from_fn(|i| c[i] / self.norm[i])
    }
}

/// Normalisation for data whose neutral at clip level is the vector `white` (data units): factors 1/white.
pub fn norm_for_white(white: [f32; 3]) -> [f32; 3] {
    white.map(|v| if v > 0.0 && v.is_finite() { 1.0 / v } else { 1.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hazy test scene: coloured ground below, bright grey haze rising towards the top.
    fn scene(w: usize, h: usize) -> Vec<f32> {
        let mut d = vec![0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let haze = 1.0 - y as f32 / h as f32;
                let obj = [0.05 + 0.1 * ((x / 7) % 3 == 0) as u8 as f32, 0.08, 0.04 + 0.1 * ((x / 11) % 2) as f32];
                for c in 0..3 {
                    d[i + c] = obj[c] * (1.0 - 0.8 * haze) + 0.6 * 0.8 * haze;
                }
            }
        }
        d
    }

    #[test]
    fn zero_changes_nothing() {
        let d = scene(200, 150);
        let f = HazeField::analyze(&d, 200, 150, 1.0);
        assert!(f.at(0.0, 0.3, [1.0; 3]).is_none());
    }

    #[test]
    fn white_stays_white() {
        let d = scene(300, 200);
        let f = HazeField::analyze(&d, 300, 200, 1.0);
        for amount in [0.3f32, 0.5, 1.0] {
            for protect in [0.0f32, 0.3, 1.0] {
                let dz = f.at(amount, protect, [1.0; 3]).expect("haze found");
                let w = dz.white;
                let o = dz.pixel(0, [w; 3]);
                for c in o {
                    assert!((c - w).abs() < 1e-3, "white {w} → {o:?}");
                }
            }
        }
    }

    #[test]
    fn neutral_image_stays_neutral() {
        // grey scene only: the haze colour is grey and the result has no colour cast
        let (w, h) = (256, 256);
        let d: Vec<f32> = (0..w * h).flat_map(|k| [0.05 + 0.5 * (k / w) as f32 / h as f32; 3]).collect();
        let f = HazeField::analyze(&d, w, h, 1.0);
        let e = f.estimate([1.0; 3]).unwrap();
        assert!((e.a[0] - e.a[1]).abs() < 1e-3 && (e.a[1] - e.a[2]).abs() < 1e-3, "{e:?}");
        for amount in [-1.0f32, 0.5, 1.0] {
            let dz = f.at(amount, 0.3, [1.0; 3]).unwrap();
            for k in (0..w * h).step_by(997) {
                let o = dz.pixel(k, [d[k * 3]; 3]);
                assert!((o[0] - o[1]).abs() < 1e-4 && (o[1] - o[2]).abs() < 1e-4, "{amount}: {o:?}");
            }
        }
    }

    #[test]
    fn removing_and_adding_haze() {
        let d = scene(300, 200);
        let f = HazeField::analyze(&d, 300, 200, 1.0);
        let a = f.estimate([1.0; 3]).unwrap().a;
        let dist = |o: [f32; 3]| (0..3).map(|c| (o[c] - a[c]).abs()).sum::<f32>();
        // an object under medium haze (bluish), its distance to the haze colour grows when removing, shrinks when adding
        let p = [0.25, 0.28, 0.33];
        let rem = f.at(1.0, 0.0, [1.0; 3]).unwrap().pixel(0, p);
        let add = f.at(-0.5, 0.3, [1.0; 3]).unwrap().pixel(0, p);
        assert!(dist(add) < dist(p), "adding haze moves towards the haze colour: {add:?}");
        assert!(dist(rem) > dist(p), "removing moves away from it: {rem:?}");
    }

    #[test]
    fn sky_protection_limits_the_gain() {
        assert!(t_min(1.0, 0.8) > t_min(0.3, 0.8));
        assert!(t_min(0.3, 0.8) > t_min(0.0, 0.8));
        assert!((t_min(0.0, 0.0) - 1.0).abs() < 1e-6, "no haze: nothing to remove");
    }

    #[test]
    fn white_balance_changes_the_estimate_not_the_grid() {
        let d = scene(300, 200);
        let f = HazeField::analyze(&d, 300, 200, 1.0);
        let a = f.estimate([1.0; 3]).unwrap();
        let b = f.estimate([1.0, 0.8, 1.2]).unwrap();
        assert_ne!(a.a, b.a);
        assert_eq!(f.crop(10, 10, 50, 50).estimate([1.0; 3]), Some(a), "crops share the analysis");
    }

    /// The automatic haze estimate (haze colour from the candidate selection, percentiles, h95) is computed once on
    /// the processor and handed to every consumer (CPU pixel stage, GPU output stage) as the same parameters: it
    /// must not depend on the number of threads of the analysis, and every view (crop, downscale, resample) must
    /// yield bit-identical parameters.
    #[test]
    fn auto_estimate_is_independent_of_threads_and_views() {
        let (w, h) = (1203, 801);
        let d = scene(w, h);
        let run = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            pool.install(|| HazeField::analyze(&d, w, h, 1.0))
        };
        let one = run(1);
        let many = run(7);
        for norm in [[1.0f32; 3], [1.0, 0.8, 1.2]] {
            let e1 = one.estimate(norm).expect("haze found");
            assert_eq!(many.estimate(norm), Some(e1), "thread count changed the estimate");
            let bits = |dz: Dehaze| (dz.a.map(f32::to_bits), dz.floor.to_bits(), dz.white.to_bits(), dz.t_min.to_bits(), dz.renorm.map(f32::to_bits));
            let full = bits(one.at(0.6, 0.3, norm).unwrap());
            for view in [one.crop(100, 50, 400, 300), one.downsample(4, w / 4, h / 4), one.resample(w, h, [17, 23, 640, 480]), many.clone()] {
                assert_eq!(bits(view.at(0.6, 0.3, norm).unwrap()), full, "a view changed the parameters");
            }
        }
    }
}

#[cfg(test)]
mod bench {
    #[test]
    #[ignore]
    fn speed() {
        use rayon::prelude::*;
        let (w, h) = (2048, 1365);
        let d: Vec<f32> = (0..w * h * 3).map(|i| ((i * 7919) % 1000) as f32 / 3000.0).collect();
        let f = super::HazeField::analyze(&d, w, h, 1.0);
        let t = sysdirs::clock::Instant::now();
        let dz = f.at(0.5, 0.3, [1.0; 3]).unwrap();
        eprintln!("estimate {:?}", t.elapsed());
        let mut px: Vec<[f32; 3]> = d.chunks(3).map(|c| [c[0], c[1], c[2]]).collect();
        for _ in 0..3 {
            let t = sysdirs::clock::Instant::now();
            px.par_iter_mut().enumerate().for_each(|(k, p)| *p = dz.pixel(k, *p));
            eprintln!("pixels {:?}", t.elapsed());
        }
        let t = sysdirs::clock::Instant::now();
        let mut acc = 0f32;
        for (k, p) in px.iter().enumerate().take(1_000_000) {
            acc += dz.pixel(k, *p)[1];
        }
        eprintln!("single thread 1 M px {:?} ({acc})", t.elapsed());
        eprintln!("threads {}", rayon::current_num_threads());
    }
}
