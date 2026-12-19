//! Noise reduction for non-Sigma RAWs.
//!
//! Own implementation; ideas from darktable "denoise (profiled)" (`src/iop/denoiseprofile.c`,
//! GPL-3.0-or-later: variance stabilization with the generalized Anscombe transform,
//! wavelets in an opponent color space with separate strength for luminance and color) and
//! RawTherapee "Noise Reduction" (separate luminance/chrominance sliders, detail slider).
//! No code taken; the thresholds do not follow darktable but a locally adaptive
//! Wiener shrinkage per wavelet level.
//!
//! Chain:
//! 1. **Noise model from the image** ([`estimate`]): on the white-balanced mosaic (where
//!    the photosites are still independent) per color second differences of same-color neighbors in a
//!    row, averaged in 16×16 blocks, sorted by brightness; per brightness level the lower
//!    decile of the block variances (flat areas) → line `variance = a·value + b` (Poisson-Gaussian).
//! 2. **Noise amplitude per wavelet level by simulation** ([`simulate_profile`]): a flat
//!    mosaic with exactly this noise is developed with the *same* demosaic and transformed –
//!    so the correlations of the demosaic (RCD, Markesteijn) are included in the thresholds.
//! 3. **Denoising after the demosaic** ([`apply`]): one common Anscombe transform
//!    for all channels (noise ≈ 1, gray stays gray),
//!    opponent color space Y/U/V, à-trous wavelets (B3 spline, 5 levels luminance, 6 levels color),
//!    per coefficient Wiener gain `max(0, E − T²)/E` with the local energy `E`
//!    (5×5, stretched by the level spacing) and `T = k·σ_level`, back, unbiased inverse
//!    Anscombe (Mäkitalo & Foi 2013, closed-form approximation).
//!
//! Why after the demosaic: luminance and color can only be separated after the demosaic
//! (separate "Luminance"/"Color" sliders), color noise is low-frequency (several pixels in size)
//! and needs large levels, and the demosaic correlation is accounted for via the simulation (2.).
//! Denoising before the demosaic would only handle luminance well.

use rayon::prelude::*;

/// Sliders as in common photo apps ("noise reduction"): all 0…100.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoiseReduction {
    /// luminance (reference default 0 = off)
    pub luminance: f32,
    /// luminance detail (default 50): higher = spare the fine levels
    pub luminance_detail: f32,
    /// color (reference default 25)
    pub color: f32,
    /// color detail (default 50): higher = spare fine color edges
    pub color_detail: f32,
}

impl Default for NoiseReduction {
    fn default() -> Self {
        Self { luminance: 0.0, luminance_detail: 50.0, color: 25.0, color_detail: 50.0 }
    }
}

impl NoiseReduction {
    pub const OFF: Self = Self { luminance: 0.0, luminance_detail: 50.0, color: 0.0, color_detail: 50.0 };

    pub fn active(&self) -> bool {
        self.luminance > 0.0 || self.color > 0.0
    }
}

/// Poisson-Gaussian noise model per channel: variance = a·value + b (normalized, white-balanced values).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoiseModel {
    pub a: [f32; 3],
    pub b: [f32; 3],
}

impl NoiseModel {
    /// Noise (σ) at value `v` for channel `c`.
    pub fn sigma(&self, c: usize, v: f32) -> f32 {
        (self.a[c] * v + self.b[c]).max(0.0).sqrt()
    }
}

const BLOCK: usize = 16;
const STEPS: usize = 24;
/// The lower decile of the block variances underestimates the true variance; factor from the simulation
/// with pure noise (test `estimator_is_unbiased`).
const DECILE_CORRECTION: f32 = 1.33;

/// Estimate the noise model from the white-balanced mosaic. `clip[c]`: from here on a value counts as
/// blown (not used); `wb`: white balance factors the mosaic was
/// multiplied with. None if too few flat areas are found.
pub fn estimate(m: &[f32], w: usize, h: usize, color_at: &(impl Fn(usize, usize) -> usize + Sync), clip: [f32; 3], wb: [f32; 3]) -> Option<NoiseModel> {
    estimate_detailed(m, w, h, color_at, clip, wb).map(|e| e.model)
}

/// One photo's noise estimate with what it rests on ([`estimate_detailed`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Estimate {
    pub model: NoiseModel,
    /// Poisson gain and read-noise variance in raw value units (before white balance): `var = gain·x + read`.
    /// Independent of the white balance, so photos of one camera and ISO can be compared and averaged
    /// ([`crate::noise_profile`]).
    pub gain: f32,
    pub read: f32,
    /// How far the estimate can be trusted, 0 … 1: 1 = the flattest blocks of every brightness level look like pure
    /// noise; texture everywhere (foliage, fabric) lifts even the lowest block variances and lowers it.
    pub confidence: f32,
}

/// Ratio median/lower decile of the block variances for pure noise (chi-square spread of 16×16 blocks; measured in
/// the test `confidence_drops_with_texture`). Above it the flattest blocks still carry texture.
const PURE_NOISE_SPREAD: f32 = 1.35;

/// [`estimate`] with the raw-unit parameters and the confidence of the estimate.
pub fn estimate_detailed(m: &[f32], w: usize, h: usize, color_at: &(impl Fn(usize, usize) -> usize + Sync), clip: [f32; 3], wb: [f32; 3]) -> Option<Estimate> {
    // per pattern position (x mod 6, y mod 6): distance to the nearest same-color pixel left/right
    let mut nb = [[(0usize, 0usize); 6]; 6];
    for (py, row) in nb.iter_mut().enumerate() {
        for (px, o) in row.iter_mut().enumerate() {
            let c = color_at(px + 12, py + 12);
            let l = (1..=6).find(|&d| color_at(px + 12 - d, py + 12) == c).unwrap_or(6);
            let r = (1..=6).find(|&d| color_at(px + 12 + d, py + 12) == c).unwrap_or(6);
            *o = (l, r);
        }
    }
    let bw = w / BLOCK;
    let bh = h / BLOCK;
    if bw < 4 || bh < 4 {
        return None;
    }
    // per block and color: (mean, variance of the second difference / factor)
    let blocks: Vec<[(f32, f32, u32); 3]> = (0..bh)
        .into_par_iter()
        .flat_map_iter(|by| {
            let nb = &nb;
            (0..bw).map(move |bx| {
                let mut s = [0f64; 3];
                let mut s2 = [0f64; 3];
                let mut n = [0u32; 3];
                for y in by * BLOCK..(by + 1) * BLOCK {
                    for x in bx * BLOCK..(bx + 1) * BLOCK {
                        let (l, r) = nb[y % 6][x % 6];
                        if x < l || x + r >= w {
                            continue;
                        }
                        let c = color_at(x, y);
                        let (a, v, b) = (m[y * w + x - l], m[y * w + x], m[y * w + x + r]);
                        if v >= clip[c] || a >= clip[c] || b >= clip[c] {
                            continue;
                        }
                        // second difference with weights for unequal distances (linearly interpolated)
                        let (fl, fr) = (r as f32 / (l + r) as f32, l as f32 / (l + r) as f32);
                        let d = v - fl * a - fr * b;
                        s[c] += v as f64;
                        s2[c] += (d * d / (1.0 + fl * fl + fr * fr)) as f64;
                        n[c] += 1;
                    }
                }
                std::array::from_fn(|c| if n[c] >= 16 { ((s[c] / n[c] as f64) as f32, (s2[c] / n[c] as f64) as f32, n[c]) } else { (0.0, -1.0, 0) })
            })
        })
        .collect();
    // Physically, before white balance the same line holds for all colors (gain g,
    // read noise r); with the factor k_c: a_c = k_c·g, b_c = k_c²·r. Therefore fit all colors together
    // in raw value units (more robust than per color).
    let mut pts_acc: Vec<(f32, f32, f32)> = Vec::new();
    // per level: (median / lower decile of the block variances, blocks) – the texture measure of the confidence
    let mut spread: Vec<(f32, f32)> = Vec::new();
    for c in 0..3 {
        let k = wb[c].max(1e-6);
        // levels by √value (dark areas resolved more finely)
        let mut push_stops: Vec<Vec<(f32, f32)>> = vec![Vec::new(); STEPS];
        let top = clip[c].max(1e-3);
        for bl in &blocks {
            let (mean, var, _) = bl[c];
            // skip empty/constant blocks (e.g. masked border, raw value 0) and values below black
            if var <= 1e-12 || mean <= 0.0 || mean > 0.95 * top {
                continue;
            }
            let s = ((mean.max(0.0) / top).sqrt() * STEPS as f32) as usize;
            push_stops[s.min(STEPS - 1)].push((mean, var));
        }
        // per level: lower decile (flat areas)
        for st in push_stops.iter_mut() {
            if st.len() < 24 {
                continue;
            }
            st.sort_by(|x, y| x.1.total_cmp(&y.1));
            let var = st[st.len() / 10].1 * DECILE_CORRECTION;
            spread.push((st[st.len() / 2].1 / st[st.len() / 10].1.max(1e-30), st.len() as f32));
            let mean = st.iter().map(|p| p.0).sum::<f32>() / st.len() as f32;
            pts_acc.push((mean / k, var / (k * k), st.len() as f32));
        }
    }
    if pts_acc.is_empty() {
        return None;
    }
    // weighted line var = g·x + r; weight ~ √count / var² (relative errors)
    let (mut sw, mut sx, mut sy, mut sxx, mut sxy) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for &(x, y, n) in &pts_acc {
        let wgt = (n as f64).sqrt() / (y as f64 * y as f64).max(1e-30);
        sw += wgt;
        sx += wgt * x as f64;
        sy += wgt * y as f64;
        sxx += wgt * x as f64 * x as f64;
        sxy += wgt * x as f64 * y as f64;
    }
    let det = sw * sxx - sx * sx;
    let (mut g, mut r) = if pts_acc.len() >= 2 && det.abs() > 1e-40 { (((sw * sxy - sx * sy) / det) as f32, ((sxx * sy - sx * sxy) / det) as f32) } else { (0.0, (sy / sw) as f32) };
    if g < 0.0 {
        g = 0.0;
        r = (sy / sw) as f32;
    }
    // read noise never exactly 0 (Anscombe needs b > −3/8·a²)
    let min_var = pts_acc.iter().map(|p| p.1).fold(f32::MAX, f32::min);
    r = r.max(0.05 * min_var).max(1e-14);
    let a = std::array::from_fn(|c| wb[c] * g);
    let b = std::array::from_fn(|c| wb[c] * wb[c] * r);
    Some(Estimate { model: NoiseModel { a, b }, gain: g, read: r, confidence: confidence(&mut spread, pts_acc.len()) })
}

/// Confidence of an estimate from the spread of the block variances per level (weighted median over the levels,
/// relative to pure noise) and the number of levels the line rests on.
fn confidence(spread: &mut [(f32, f32)], levels: usize) -> f32 {
    if spread.is_empty() {
        return 0.0;
    }
    spread.sort_by(|x, y| x.0.total_cmp(&y.0));
    let half = spread.iter().map(|p| p.1).sum::<f32>() / 2.0;
    let mut acc = 0.0;
    let mut med = spread[spread.len() - 1].0;
    for p in spread.iter() {
        acc += p.1;
        if acc >= half {
            med = p.0;
            break;
        }
    }
    let t = (med / PURE_NOISE_SPREAD - 1.0).max(0.0);
    let c = 1.0 / (1.0 + (t / 0.25).powi(2));
    // one or two levels: the line (gain vs. read noise) is barely determined
    if levels < 4 { 0.5 * c } else { c }
}

// ---------------------------------------------------------------------------------------------
// Variance stabilization

/// Generalized Anscombe transform per channel: values with variance a·v + b → variance ≈ 1.
#[derive(Clone, Copy)]
struct Anscombe {
    a: f32,
    /// σ² of the Gaussian part in Poisson units (b / a²)
    s2: f32,
    /// pure Gaussian noise (a ≈ 0): simple scaling with 1/√b
    gauss: Option<f32>,
}

impl Anscombe {
    fn new(a: f32, b: f32) -> Self {
        if a <= 1e-9 || b / (a * a) > 1e6 {
            Self { a, s2: 0.0, gauss: Some(1.0 / b.max(1e-20).sqrt()) }
        } else {
            Self { a, s2: b / (a * a), gauss: None }
        }
    }

    #[inline]
    fn forward(&self, v: f32) -> f32 {
        if let Some(g) = self.gauss {
            return v * g;
        }
        let x = v / self.a;
        2.0 * (x + 0.375 + self.s2).max(0.0).sqrt()
    }

    /// Unbiased inverse transform (closed-form approximation after Mäkitalo & Foi 2013), for
    /// small z the algebraic inverse.
    #[inline]
    fn inverse(&self, z: f32) -> f32 {
        if let Some(g) = self.gauss {
            return z / g;
        }
        let x = if z > 1.2 {
            const S: f32 = 1.224_744_9; // √(3/2)
            let zi = 1.0 / z;
            0.25 * z * z + 0.25 * S * zi - 1.375 * zi * zi + 0.625 * S * zi * zi * zi - 0.125 - self.s2
        } else {
            0.25 * z * z - 0.375 - self.s2
        };
        x * self.a
    }
}

// ---------------------------------------------------------------------------------------------
// Wavelets

const B3: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];
const BOX: [f32; 5] = [0.2; 5];

#[inline]
fn mirror(i: isize, n: usize) -> usize {
    let n = n as isize;
    let mut i = i;
    if i < 0 {
        i = -i;
    }
    if i >= n {
        i = 2 * (n - 1) - i;
    }
    i.clamp(0, n - 1) as usize
}

/// Separable 5-tap filter with hole spacing `step` (à trous), mirrored borders.
fn filter5(src: &[f32], dst: &mut [f32], tmp: &mut [f32], w: usize, h: usize, step: usize, k: &[f32; 5]) {
    let s = step as isize;
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let r = &src[y * w..(y + 1) * w];
        // inside: plain slices (vectorised); the borders mirror. Same expression per pixel as before.
        let lo = (2 * step).min(w);
        let hi = w.saturating_sub(2 * step).max(lo);
        let border = |x: usize| -> f32 {
            let xi = x as isize;
            (0..5).map(|t| k[t] * r[mirror(xi + (t as isize - 2) * s, w)]).sum()
        };
        for x in (0..lo).chain(hi..w) {
            row[x] = border(x);
        }
        if hi > lo {
            let (a, b, c) = (&r[lo - 2 * step..hi - 2 * step], &r[lo - step..hi - step], &r[lo..hi]);
            let (d, e) = (&r[lo + step..hi + step], &r[lo + 2 * step..hi + 2 * step]);
            for (i, o) in row[lo..hi].iter_mut().enumerate() {
                *o = k[0] * a[i] + k[1] * b[i] + k[2] * c[i] + k[3] * d[i] + k[4] * e[i];
            }
        }
    });
    let tmp: &[f32] = tmp;
    dst.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let yi = y as isize;
        let rows: [&[f32]; 5] = std::array::from_fn(|t| {
            let yy = mirror(yi + (t as isize - 2) * s, h);
            &tmp[yy * w..(yy + 1) * w]
        });
        for (x, o) in row.iter_mut().enumerate() {
            *o = k[0] * rows[0][x] + k[1] * rows[1][x] + k[2] * rows[2][x] + k[3] * rows[3][x] + k[4] * rows[4][x];
        }
    });
}

/// Denoise one plane: `p` is replaced by the sum of the shrunk details plus residual.
/// `thresholds[l]` = T per level (0 = leave the level unchanged).
fn denoise_plane(p: &mut [f32], w: usize, h: usize, thresholds: &[f32]) {
    let n = w * h;
    let mut cur = p.to_vec();
    let mut next = vec![0f32; n];
    let mut en = vec![0f32; n];
    let mut sq = vec![0f32; n];
    let mut tmp = vec![0f32; n];
    p.iter_mut().for_each(|v| *v = 0.0);
    for (l, &t) in thresholds.iter().enumerate() {
        let step = 1usize << l;
        filter5(&cur, &mut next, &mut tmp, w, h, step, &B3);
        // detail = cur − next (in cur)
        cur.par_iter_mut().zip(next.par_iter()).for_each(|(c, nx)| *c -= nx);
        if t > 0.0 {
            sq.par_iter_mut().zip(cur.par_iter()).for_each(|(e, d)| *e = d * d);
            filter5(&sq, &mut en, &mut tmp, w, h, step, &BOX);
            let t2 = t * t;
            cur.par_iter_mut().zip(en.par_iter()).for_each(|(d, &e)| {
                let g = if e > t2 { (e - t2) / e } else { 0.0 };
                *d *= g;
            });
        }
        p.par_iter_mut().zip(cur.par_iter()).for_each(|(o, d)| *o += d);
        std::mem::swap(&mut cur, &mut next);
    }
    p.par_iter_mut().zip(cur.par_iter()).for_each(|(o, r)| *o += r);
}

pub const LAYERS_Y: usize = 5;
pub const LAYERS_C: usize = 6;

/// Noise amplitude (σ) per wavelet level in Y, U, V after Anscombe – valid for a specific
/// noise model and demosaic.
#[derive(Debug, Clone)]
pub struct Profile {
    pub model: NoiseModel,
    pub sigma: [[f32; LAYERS_C]; 3],
}

impl Profile {
    /// The same noise with its amplitude multiplied by `k` (variance by `k²`): the residual noise of an image mixed
    /// from a noise-free version and `k` parts of the original. The level thresholds are relative to the stabilized
    /// noise and stay.
    pub fn scaled(&self, k: f32) -> Profile {
        let k2 = k * k;
        Profile { model: NoiseModel { a: self.model.a.map(|v| v * k2), b: self.model.b.map(|v| v * k2) }, sigma: self.sigma }
    }
}

/// *One* transform for all channels (mean of the models): this way gray stays gray in the stabilized
/// space (U = V = 0), and shrinking the color levels does not shift hues. The residual variance that differs
/// per channel (white balance) is contained in the simulated level thresholds.
fn joint_anscombe(m: &NoiseModel) -> [Anscombe; 3] {
    let a = (m.a[0] + m.a[1] + m.a[2]) / 3.0;
    let b = (m.b[0] + m.b[1] + m.b[2]) / 3.0;
    [Anscombe::new(a, b); 3]
}

#[inline]
fn to_yuv(r: f32, g: f32, b: f32) -> [f32; 3] {
    [(r + g + b) / 3.0, 0.5 * (r - b), 0.5 * (r + b) - g]
}

#[inline]
fn from_yuv(y: f32, u: f32, v: f32) -> [f32; 3] {
    let g = y - v * (2.0 / 3.0);
    let rb = y + v / 3.0;
    [rb + u, g, rb - u]
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32 + 0.5) / (1u64 << 24) as f32
    }

    /// Standard normal distributed (Box-Muller)
    fn gauss(&mut self) -> f32 {
        let (u1, u2) = (self.next(), self.next());
        (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos()
    }
}

/// Generate a flat mosaic (gray `level`) with the noise model, develop it with `demosaic`,
/// transform it and measure the noise amplitude per level.
pub fn simulate_profile(
    model: NoiseModel,
    color_at: &(impl Fn(usize, usize) -> usize + Sync),
    demosaic: &dyn Fn(&[f32], usize, usize) -> Vec<[f32; 3]>,
) -> Profile {
    simulate_profile_with(model, color_at, 264, &|m, w, h| (demosaic(m, w, h), w, h))
}

/// Like [`simulate_profile`], but with arbitrary processing that may change the size
/// (e.g. binning + downscaling for the preview): mosaic `n_source`², result (rgb, w, h).
/// This way the profile matches the downscaled preview image exactly.
pub fn simulate_profile_with(
    model: NoiseModel,
    color_at: &(impl Fn(usize, usize) -> usize + Sync),
    n_source: usize,
    process: &dyn Fn(&[f32], usize, usize) -> (Vec<[f32; 3]>, usize, usize),
) -> Profile {
    const MARGIN: usize = 32;
    let level = 0.18f32;
    let nq = n_source.div_ceil(6) * 6;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let m: Vec<f32> = (0..nq * nq)
        .map(|i| {
            let c = color_at(i % nq, i / nq);
            level + model.sigma(c, level) * rng.gauss()
        })
        .collect();
    let (rgb, nw, nh) = process(&m, nq, nq);
    let anscombe = joint_anscombe(&model);
    let n = nw * nh;
    let mut layers: [Vec<f32>; 3] = std::array::from_fn(|_| vec![0f32; n]);
    for (i, p) in rgb.iter().enumerate().take(n) {
        let yuv = to_yuv(anscombe[0].forward(p[0]), anscombe[1].forward(p[1]), anscombe[2].forward(p[2]));
        for k in 0..3 {
            layers[k][i] = yuv[k];
        }
    }
    let border = MARGIN.min(nw.min(nh) / 4);
    let mut sigma = [[0f32; LAYERS_C]; 3];
    let mut tmp = vec![0f32; n];
    let mut next = vec![0f32; n];
    for k in 0..3 {
        let mut cur = layers[k].clone();
        for (l, s) in sigma[k].iter_mut().enumerate() {
            filter5(&cur, &mut next, &mut tmp, nw, nh, 1 << l, &B3);
            let (mut s2, mut cnt) = (0f64, 0f64);
            for y in border..nh - border {
                for x in border..nw - border {
                    let d = cur[y * nw + x] - next[y * nw + x];
                    s2 += (d * d) as f64;
                    cnt += 1.0;
                }
            }
            *s = (s2 / cnt.max(1.0)).sqrt() as f32;
            std::mem::swap(&mut cur, &mut next);
        }
    }
    Profile { model, sigma }
}

/// Strength factors per level from the sliders. Luminance 0…100 → k 0…3,
/// color 0…100 → k 0…12 (25 ≙ 3: on GR III/EOS RP ISO 6400 as clean as the default 25 of common photo apps). Detail shifts strength away from the fine levels.
fn thresholds(p: &Profile, r: &NoiseReduction) -> [[f32; LAYERS_C]; 3] {
    let mut t = [[0f32; LAYERS_C]; 3];
    let ky = (r.luminance / 100.0).clamp(0.0, 1.0) * 3.0;
    let kc = (r.color / 100.0).clamp(0.0, 1.0) * 12.0;
    let dy = (r.luminance_detail / 100.0).clamp(0.0, 1.0);
    let dc = (r.color_detail / 100.0).clamp(0.0, 1.0);
    for l in 0..LAYERS_Y {
        t[0][l] = ky * luma_factor(l, dy) * p.sigma[0][l];
    }
    for l in 0..LAYERS_C {
        for k in 1..3 {
            t[k][l] = kc * color_factor(l, dc) * p.sigma[k][l];
        }
    }
    t
}

/// Share of luminance level `l` in the strength, from the detail slider `dy` (0…1).
fn luma_factor(l: usize, dy: f32) -> f32 {
    let f = match l {
        0 => 1.25 - dy,
        1 => 1.15 - 0.5 * dy,
        2 => 1.05 - 0.15 * dy,
        _ => 0.9,
    };
    f.max(0.0)
}

/// Share of colour level `l` in the strength, from the colour detail slider `dc` (0…1).
fn color_factor(l: usize, dc: f32) -> f32 {
    let f = match l {
        0 => 1.3 - 0.6 * dc,
        1 => 1.2 - 0.4 * dc,
        _ => 1.0,
    };
    f.max(0.0)
}

/// Typical size (pixels) of what the luminance and the colour noise reduction smooth: the middle of the wavelet
/// levels (level `l` holds the detail between 2^l and 2^(l+1) pixels), weighted by their thresholds – the level
/// factors of the detail sliders times the noise `sigma` per level (fine → coarse; `None`: equal), averaged in log
/// scale. For displays (the detail graph of the app).
pub fn level_sizes(r: &NoiseReduction, sigma: Option<[f32; LAYERS_C]>) -> (f32, f32) {
    let dy = (r.luminance_detail / 100.0).clamp(0.0, 1.0);
    let dc = (r.color_detail / 100.0).clamp(0.0, 1.0);
    let size = |l: usize| (l as f32 + 0.5).exp2();
    let mean = |n: usize, w: &dyn Fn(usize) -> f32| {
        let (s, ws) = (0..n).fold((0.0f32, 0.0f32), |(s, ws), l| {
            let w = w(l) * sigma.map_or(1.0, |g| g[l].max(0.0));
            (s + w * size(l).ln(), ws + w)
        });
        if ws > 0.0 { (s / ws).exp() } else { size(0) }
    };
    (mean(LAYERS_Y, &|l| luma_factor(l, dy)), mean(LAYERS_C, &|l| color_factor(l, dc)))
}

/// Everything another implementation (GPU, `rawdev::gpu`) needs for [`apply`].
#[derive(Debug, Clone)]
pub struct Parameter {
    /// Anscombe: a, s2 (Poisson units) or pure Gaussian (factor 1/√b)
    pub a: f32,
    pub s2: f32,
    pub gauss: Option<f32>,
    /// thresholds per wavelet level; empty = do not denoise the level (channel)
    pub y: Vec<f32>,
    pub u: Vec<f32>,
    pub v: Vec<f32>,
    /// luminance weights (sum 1) when the colour step keeps the luminance per pixel ([`keep_luminance`]); `None`:
    /// as before (also whenever the colour step is off)
    pub keep_luminance: Option<[f32; 3]>,
}

/// Parameters for [`apply`] (None: nothing to do).
pub fn parameter(profile: &Profile, r: &NoiseReduction, w: usize, h: usize, keep_luminance: Option<[f32; 3]>) -> Option<Parameter> {
    if !r.active() || w < 16 || h < 16 {
        return None;
    }
    let ans1 = joint_anscombe(&profile.model)[0];
    let t = thresholds(profile, r);
    Some(Parameter {
        a: ans1.a,
        s2: ans1.s2,
        gauss: ans1.gauss,
        y: if r.luminance > 0.0 { t[0][..LAYERS_Y].to_vec() } else { Vec::new() },
        u: if r.color > 0.0 { t[1].to_vec() } else { Vec::new() },
        v: if r.color > 0.0 { t[2].to_vec() } else { Vec::new() },
        keep_luminance: keep_luminance.filter(|_| r.color > 0.0),
    })
}

/// Luminance weights of linear Rec. 709 / sRGB (fallback when the camera matrix is unknown, finished images).
pub const REC709_LUMINANCE: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// Luminance weights for [`apply`] from the Y row of the matrix that maps the (white-balanced) camera RGB of the image
/// to XYZ: negative parts dropped, normalised to sum 1 (so that the additive correction near black changes Y by exactly
/// the difference). Falls back to [`REC709_LUMINANCE`] when the row is unusable.
pub fn luminance_weights(y_row: [f32; 3]) -> [f32; 3] {
    let w = y_row.map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
    let s = w[0] + w[1] + w[2];
    if s > 1e-6 { w.map(|v| v / s) } else { REC709_LUMINANCE }
}

/// Below this luminance (linear, white = 1) the correction is additive instead of a factor.
const KEEP_ADDITIVE_BELOW: f32 = 1e-4;

/// Share of the largest channel below which the luminance counts as small for the colour (saturated blue, red). The
/// same floor and the same rule as `develop::look::luma_gain` (the sharpening of saturated colours).
pub const KEEP_PEAK_FLOOR: f32 = 0.3;

/// Put the luminance of `p` back to `y_ref` (weights `w`, sum 1): the colour step should only change the colour.
/// Multiplicative (hue and saturation of the result stay, factor limited to ¼…4), near or below zero additive.
/// In a saturated colour the luminance is a small part of the largest channel (blue: a tenth) and is dominated by the
/// noise of the weak channels, so the factor `y_ref / y` carried that noise onto the strong channel (blue areas got
/// noisier than before the colour step). Below [`KEEP_PEAK_FLOOR`] of the largest channel the change is therefore
/// taken relative to that floor: the strong channel never moves by more than 1 / 0.3 of the luminance change, as for a
/// neutral. At or above the floor (greys, skin, pastels) this is exactly `y_ref / y` as before.
#[inline]
pub fn keep_luminance(p: [f32; 3], w: [f32; 3], y_ref: f32) -> [f32; 3] {
    let y = w[0] * p[0] + w[1] * p[1] + w[2] * p[2];
    if y > KEEP_ADDITIVE_BELOW && y_ref > 0.0 {
        let floor = KEEP_PEAK_FLOOR * p[0].max(p[1]).max(p[2]);
        let k = if y >= floor { y_ref / y } else { 1.0 + (y_ref - y) / floor };
        let k = k.clamp(0.25, 4.0);
        p.map(|v| v * k)
    } else {
        let d = y_ref - y;
        p.map(|v| v + d)
    }
}

/// Denoise (linear, white-balanced camera RGB, w×h). Unchanged when the sliders are inactive.
///
/// `keep_luminance`: luminance weights of the image's camera RGB ([`luminance_weights`]). With them the colour step
/// keeps the luminance per pixel: the reference is the luminance after the luminance step and before the colour step
/// (one extra plane), set back after the inverse transform ([`keep_luminance`]). Without it (older process versions),
/// the colour step keeps only the unweighted mean of the stabilised channels, so small saturated blue details get
/// brighter and green ones darker. Only acts when the colour slider is on.
pub fn apply(px: &mut [[f32; 3]], w: usize, h: usize, profile: &Profile, r: &NoiseReduction, keep_luminance: Option<[f32; 3]>) {
    if !r.active() || w < 16 || h < 16 {
        return;
    }
    let m = profile.model;
    let anscombe = joint_anscombe(&m);
    let n = w * h;
    let t = thresholds(profile, r);
    let mut y = vec![0f32; n];
    let mut u = vec![0f32; n];
    let mut v = vec![0f32; n];
    y.par_iter_mut().zip(u.par_iter_mut()).zip(v.par_iter_mut()).zip(px.par_iter()).for_each(|(((y, u), v), p)| {
        let q = to_yuv(anscombe[0].forward(p[0]), anscombe[1].forward(p[1]), anscombe[2].forward(p[2]));
        *y = q[0];
        *u = q[1];
        *v = q[2];
    });
    if r.luminance > 0.0 {
        denoise_plane(&mut y, w, h, &t[0][..LAYERS_Y]);
    }
    let keep = keep_luminance.filter(|_| r.color > 0.0);
    // reference luminance: after the luminance step, before the colour step; without a luminance step the input
    // itself (the inverse transform of an undenoised value is not exact in deep shadows)
    let y_ref: Vec<f32> = match keep {
        Some(wt) if r.luminance <= 0.0 => px.par_iter().map(|p| wt[0] * p[0] + wt[1] * p[1] + wt[2] * p[2]).collect(),
        Some(wt) => y
            .par_iter()
            .zip(u.par_iter())
            .zip(v.par_iter())
            .map(|((&y, &u), &v)| {
                let q = from_yuv(y, u, v);
                let p = [anscombe[0].inverse(q[0]), anscombe[1].inverse(q[1]), anscombe[2].inverse(q[2])];
                wt[0] * p[0] + wt[1] * p[1] + wt[2] * p[2]
            })
            .collect(),
        None => Vec::new(),
    };
    if r.color > 0.0 {
        denoise_plane(&mut u, w, h, &t[1]);
        denoise_plane(&mut v, w, h, &t[2]);
    }
    px.par_iter_mut().zip(y.par_iter()).zip(u.par_iter()).zip(v.par_iter()).enumerate().for_each(|(i, (((p, &y), &u), &v))| {
        let q = from_yuv(y, u, v);
        let out = [anscombe[0].inverse(q[0]), anscombe[1].inverse(q[1]), anscombe[2].inverse(q[2])];
        *p = match keep {
            Some(wt) => self::keep_luminance(out, wt, y_ref[i]),
            None => out,
        };
    });
}

/// Rows of the neighbourhood [`apply`] reads around a pixel: the à-trous levels (5 taps at step 2^l for the
/// smoothing and again for the local energy) add up to less than this.
pub const REACH: usize = 4 << LAYERS_C;

/// [`apply`] from `src` into `dst` (both `w × h`), in bands of `band` rows, each computed with [`REACH`] rows above and
/// below: the same pixels as [`apply`] on the whole image (every filter tap is the same expression per pixel; only the
/// mirrored borders of a band differ, and they lie in the discarded margin), with temporary planes for one band
/// instead of the whole image (≈ 36 bytes per pixel, 7 GB at 200 MP).
pub fn apply_banded(src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize, profile: &Profile, r: &NoiseReduction, keep_luminance: Option<[f32; 3]>, band: usize) {
    // full-width parts of the one executor for parts of the detail stage (`crate::bands`)
    for (y0, y1) in crate::bands::bands(h, band) {
        let part = crate::bands::part_with(src, w, h, [0, y0, w, y1 - y0], REACH, &|px, bw, bh| apply(px, bw, bh, profile, r, keep_luminance));
        dst[y0 * w..y1 * w].copy_from_slice(&part);
    }
}

// ---- finished images: noise without a mosaic (JPEG/TIFF, and linear RAW such as Canon sRAW/mRAW or linear DNG) ----

/// Noise model of a finished image: per channel the variance of the second difference in the
/// quietest blocks (lowest tenth), as Gaussian noise (variance independent of the value).
pub fn image_noise_model(px: &[[f32; 3]], w: usize, h: usize) -> Option<NoiseModel> {
    const B: usize = 16;
    let (bw, bh) = (w / B, h / B);
    if bw < 4 || bh < 4 {
        return None;
    }
    let mut b = [0f32; 3];
    for c in 0..3 {
        let mut v: Vec<f32> = (0..bh)
            .into_par_iter()
            .flat_map_iter(|by| {
                (0..bw).map(move |bx| {
                    let (mut s, mut s2, mut n) = (0f64, 0f64, 0f64);
                    for y in by * B..(by + 1) * B {
                        for x in (bx * B + 1)..((bx + 1) * B - 1) {
                            let d = (2.0 * px[y * w + x][c] - px[y * w + x - 1][c] - px[y * w + x + 1][c]) as f64;
                            s += d;
                            s2 += d * d;
                            n += 1.0;
                        }
                    }
                    ((s2 / n - (s / n) * (s / n)) / 6.0) as f32
                })
            })
            .collect();
        v.sort_by(|a, b| a.total_cmp(b));
        b[c] = v[v.len() / 10].max(1e-10) * 1.33;
    }
    Some(NoiseModel { a: [0.0; 3], b })
}

/// Smallest scale the noise of a downscaled finished image is simulated at (see [`image_profile`]).
const PROFILE_MIN_SCALE: f32 = 0.2;

/// Noise profile for a finished image (channels independent), optionally downscaled by `f`.
///
/// The simulated square grows with 1/f² (≈ 800/f samples per edge): for a panorama with a 30 000 px long edge
/// that was 134 million samples, 1.5 GB and 3 s just to open it. Below [`PROFILE_MIN_SCALE`] the simulation runs at
/// that scale with the noise variance reduced by (f/min)² – downscaling by 1/f averages ≈ 1/f² pixels, so the
/// downscaled noise is the same. Images up to ≈ 10 000 px long edge compute exactly as before.
pub fn image_profile(mut m: NoiseModel, mut f: f32) -> Profile {
    if f < PROFILE_MIN_SCALE {
        let k = (f / PROFILE_MIN_SCALE).powi(2);
        m.b = m.b.map(|b| b * k);
        m.a = m.a.map(|a| a * k);
        f = PROFILE_MIN_SCALE;
    }
    image_profile_exact(m, f)
}

pub fn image_profile_exact(m: NoiseModel, f: f32) -> Profile {
    let color_at = |x: usize, _y: usize| x % 3;
    let nq = (264.0 * 3.0 / f).ceil() as usize;
    let v = move |m: &[f32], ww: usize, hh: usize| -> (Vec<[f32; 3]>, usize, usize) {
        let w3 = ww / 3;
        let px: Vec<[f32; 3]> = (0..hh).flat_map(|y| (0..w3).map(move |x| (y, x))).map(|(y, x)| [m[y * ww + 3 * x], m[y * ww + 3 * x + 1], m[y * ww + 3 * x + 2]]).collect();
        let (nw, nh) = (((w3 as f32 * f).round() as usize).max(1), ((hh as f32 * f / 3.0).round() as usize).max(1));
        // only a third of the rows needed (keep it square)
        let hh3 = hh / 3;
        let px: Vec<[f32; 3]> = px[..w3 * hh3].to_vec();
        let nh = nh.min(hh3).max(1);
        (crate::development::downscale(&px, w3, hh3, nw, nh), nw, nh)
    };
    simulate_profile_with(m, &color_at, nq, &v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`apply_banded`] gives exactly the pixels of [`apply`] on the whole image.
    #[test]
    fn banded_equals_whole() {
        let (w, h) = (64usize, 1400usize);
        let mut seed = 12345u64;
        let src: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let n = (seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
                let base = 0.3 + 0.2 * ((i % w) as f32 / w as f32);
                [base + 0.02 * n, base + 0.015 * n, base - 0.01 * n]
            })
            .collect();
        let profile = image_profile(NoiseModel { a: [0.0; 3], b: [1e-4; 3] }, 1.0);
        let r = NoiseReduction { luminance: 40.0, luminance_detail: 50.0, color: 30.0, color_detail: 50.0 };
        let keep = Some(REC709_LUMINANCE);
        let mut whole = src.clone();
        apply(&mut whole, w, h, &profile, &r, keep);
        let mut banded = vec![[0.0; 3]; w * h];
        apply_banded(&src, &mut banded, w, h, &profile, &r, keep, 100);
        assert!(whole != src);
        assert!(whole == banded);
    }

    fn bayer(x: usize, y: usize) -> usize {
        [[0, 1], [1, 2]][y & 1][x & 1]
    }

    /// Pure noise of known strength on a brightness gradient: the estimator hits a and b.
    #[test]
    fn estimator_is_unbiased() {
        let (w, h) = (1200, 800);
        let (a, b) = (2e-4f32, 4e-6f32);
        let mut rng = Rng(42);
        let m: Vec<f32> = (0..w * h)
            .map(|i| {
                let v = 0.02 + 0.8 * (i % w) as f32 / w as f32;
                v + (a * v + b).sqrt() * rng.gauss()
            })
            .collect();
        let r = estimate(&m, w, h, &bayer, [1.0; 3], [1.0; 3]).expect("model");
        for c in 0..3 {
            let rel_a = r.a[c] / a;
            eprintln!("c{c}: a {:.3e} ({rel_a:.3}), b {:.3e}", r.a[c], r.b[c]);
            assert!((0.85..1.15).contains(&rel_a), "a channel {c}: {rel_a}");
        }
    }

    #[test]
    fn confidence_drops_with_texture() {
        let (w, h) = (1200, 800);
        let (a, b) = (2e-4f32, 4e-6f32);
        let make = |tex: f32| {
            let mut rng = Rng(42);
            let m: Vec<f32> = (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    // fine texture everywhere, its strength varying from block to block (like foliage): random per pixel
                    let hash = |k: usize| ((k.wrapping_mul(2_654_435_761) >> 7) % 1000) as f32 / 1000.0;
                    let amp = 0.5 + 0.5 * hash((x / 16) * 131 + (y / 16) * 7919);
                    let t = tex * amp * (2.0 * hash(i * 31 + 17) - 1.0);
                    let v = 0.02 + 0.8 * x as f32 / w as f32;
                    v + t + (a * v + b).sqrt() * rng.gauss()
                })
                .collect::<Vec<f32>>();
            estimate_detailed(&m, w, h, &bayer, [1.0; 3], [1.0; 3]).expect("model")
        };
        let flat = make(0.0);
        let rough = make(0.08);
        eprintln!("confidence flat {:.2} rough {:.2}, gain {:.3e} / {:.3e}", flat.confidence, rough.confidence, flat.gain, rough.gain);
        assert!(flat.confidence > 0.8, "pure noise: {}", flat.confidence);
        assert!(rough.confidence < 0.5, "texture: {}", rough.confidence);
        assert!((flat.gain / a - 1.0).abs() < 0.15);
    }

    #[test]
    fn anscombe_round_trip() {
        // Unbiased: the inverse transform of the *mean* of the transformed noisy values
        // hits the true value (Gaussian approximation of the Poisson noise, from ~20 counts).
        let (a, b) = (1e-3f32, 1e-6f32);
        let ans1 = Anscombe::new(a, b);
        let mut rng = Rng(7);
        for v in [0.02f32, 0.1, 0.5, 1.0] {
            let n = 200_000;
            let s = (a * v + b).sqrt();
            let mz: f64 = (0..n).map(|_| ans1.forward(v + s * rng.gauss()) as f64).sum::<f64>() / n as f64;
            let r = ans1.inverse(mz as f32);
            assert!((r - v).abs() / v < 0.01, "{v} → {r}");
        }
    }

    #[test]
    fn yuv_invertible() {
        let q = to_yuv(0.3, 0.5, 0.9);
        let p = from_yuv(q[0], q[1], q[2]);
        assert!((p[0] - 0.3).abs() < 1e-6 && (p[1] - 0.5).abs() < 1e-6 && (p[2] - 0.9).abs() < 1e-6);
    }

    // ---- keeping the luminance in the colour step (process 3) ----

    /// L* of a linear luminance (white = 1).
    fn lstar(y: f64) -> f64 {
        let f = if y > 216.0 / 24389.0 { y.cbrt() } else { (24389.0 / 27.0 * y + 16.0) / 116.0 };
        116.0 * f - 16.0
    }

    type Regions = Vec<(&'static str, Vec<usize>)>;

    /// Synthetic scene (camera RGB = linear sRGB): small saturated details, edges, areas and skin on grey, as in the
    /// measurement of the colour noise reduction. Returns the image and the named regions (pixel indices).
    fn scene(noise: Option<NoiseModel>) -> (Vec<[f32; 3]>, usize, usize, Regions) {
        const W: usize = 384;
        const H: usize = 256;
        const GREY: [f32; 3] = [0.18; 3];
        const BLUE: [f32; 3] = [0.03, 0.06, 0.65];
        const GREEN: [f32; 3] = [0.06, 0.45, 0.04];
        const RED: [f32; 3] = [0.6, 0.05, 0.04];
        const SKIN: [f32; 3] = [0.45, 0.28, 0.2];
        let mut px = vec![GREY; W * H];
        let mut regions: Regions = Vec::new();
        // cells of 64×64, one feature each
        let origin = |cell: usize| ((cell % 6) * 64, (cell / 6) * 64);
        let dot = |r: f32, c: [f32; 3], bg: [f32; 3]| move |x: usize, y: usize| if (x as f32 - 32.0).hypot(y as f32 - 32.0) <= r { Some(c) } else { Some(bg) };
        let line = |wd: usize, c: [f32; 3]| move |x: usize, _y: usize| if (32..32 + wd).contains(&x) { Some(c) } else { None };
        let area = |c: [f32; 3]| move |_x: usize, _y: usize| Some(c);
        let features: Vec<(&'static str, Box<dyn Fn(usize, usize) -> Option<[f32; 3]>>, bool)> = vec![
            ("blue dot r=1", Box::new(dot(1.0, BLUE, GREY)), false),
            ("blue dot r=4", Box::new(dot(4.0, BLUE, GREY)), false),
            ("green dot r=1", Box::new(dot(1.0, GREEN, GREY)), false),
            ("green dot r=4", Box::new(dot(4.0, GREEN, GREY)), false),
            ("blue line 1 px", Box::new(line(1, BLUE)), false),
            ("green line 1 px", Box::new(line(1, GREEN)), false),
            ("skin dot r=1", Box::new(dot(1.0, SKIN, GREY)), false),
            ("red line 1 px", Box::new(line(1, RED)), false),
            ("blue area", Box::new(area(BLUE)), true),
            ("green area", Box::new(area(GREEN)), true),
            ("skin area", Box::new(area(SKIN)), true),
            ("dark: blue dot r=1", Box::new(dot(1.0, BLUE.map(|v| v * 0.15), [0.03; 3])), false),
        ];
        for (cell, (name, f, all)) in features.iter().enumerate() {
            let (cx, cy) = origin(cell);
            let mut idx = Vec::new();
            for y in cy..cy + 64 {
                for x in cx..cx + 64 {
                    if let Some(c) = f(x - cx, y - cy) {
                        px[y * W + x] = c;
                        // the feature itself (not the grey around it), whole cell for areas
                        if *all || c != GREY && c != [0.03; 3] {
                            idx.push(y * W + x);
                        }
                    }
                }
            }
            regions.push((name, idx));
        }
        // edges: 2 px on both sides of a vertical colour/grey edge
        for (k, (name_in, name_out, c)) in [("blue edge inside", "blue edge grey side", BLUE), ("green edge inside", "green edge grey side", GREEN)].into_iter().enumerate() {
            let (cx, cy) = origin(features.len() + k);
            let (mut inner, mut outer) = (Vec::new(), Vec::new());
            for y in cy..cy + 64 {
                for x in cx..cx + 64 {
                    if x - cx >= 32 {
                        px[y * W + x] = c;
                    }
                    match x - cx {
                        32 | 33 => inner.push(y * W + x),
                        30 | 31 => outer.push(y * W + x),
                        _ => {}
                    }
                }
            }
            regions.push((name_in, inner));
            regions.push((name_out, outer));
        }
        if let Some(m) = noise {
            let mut rng = Rng(0x5EED);
            for p in px.iter_mut() {
                for c in 0..3 {
                    p[c] += m.sigma(c, p[c]) * rng.gauss();
                }
            }
        }
        (px, W, H, regions)
    }

    /// Largest |ΔL*| of the region means against the reference, and that region.
    fn worst_shift(a: &[[f32; 3]], reference: &[[f32; 3]], regions: &Regions) -> (f64, &'static str) {
        let yl = |p: &[f32; 3]| REC709_LUMINANCE.iter().zip(p).map(|(w, v)| (*w * *v) as f64).sum::<f64>();
        let mut worst = (0.0, "");
        for (name, idx) in regions {
            let mean = |img: &[[f32; 3]]| idx.iter().map(|&i| yl(&img[i])).sum::<f64>() / idx.len() as f64;
            let d = (lstar(mean(a)) - lstar(mean(reference))).abs();
            if d > worst.0 {
                worst = (d, *name);
            }
        }
        worst
    }

    /// High ISO as in the measurement: variance = a·v + b.
    const HIGH_ISO: NoiseModel = NoiseModel { a: [0.005, 0.0025, 0.004], b: [2e-5, 1e-5, 1.6e-5] };

    /// Process 3: the colour step keeps the luminance of small saturated details, edges and areas against the image
    /// before the colour step (|ΔL*| ≤ 4; without it, processes 1/2, up to 10 and more). The limit was 0.5 until the
    /// correction was bounded in saturated colours ([`keep_luminance`], [`KEEP_PEAK_FLOOR`]): the exact correction
    /// there carried the noise of the weak channels onto the strong one (blue areas 2 to 3 times noisier than without
    /// the colour step, `tests/noise_saturated.rs`), a thin saturated line now keeps most of its luminance instead of
    /// all of it.
    #[test]
    fn color_step_keeps_luminance() {
        let profile = image_profile_exact(HIGH_ISO, 1.0);
        for noisy in [false, true] {
            let (src, w, h, regions) = scene(noisy.then_some(HIGH_ISO));
            for luminance in [0.0f32, 30.0] {
                // reference: the image after the luminance step only
                let mut reference = src.clone();
                apply(&mut reference, w, h, &profile, &NoiseReduction { luminance, color: 0.0, ..Default::default() }, Some(REC709_LUMINANCE));
                for color in [25.0f32, 100.0] {
                    let r = NoiseReduction { luminance, color, ..Default::default() };
                    let mut old = src.clone();
                    apply(&mut old, w, h, &profile, &r, None);
                    let mut new = src.clone();
                    apply(&mut new, w, h, &profile, &r, Some(REC709_LUMINANCE));
                    let (d_old, n_old) = worst_shift(&old, &reference, &regions);
                    let (d_new, n_new) = worst_shift(&new, &reference, &regions);
                    eprintln!("noise {noisy} luminance {luminance} colour {color}: without {d_old:.2} ({n_old}), with {d_new:.3} ({n_new})");
                    assert!(d_new <= 4.0, "colour {color}, luminance {luminance}, noise {noisy}: ΔL* {d_new:.3} at {n_new}");
                    if color == 100.0 {
                        assert!(d_old > 3.0, "the scene no longer shows the shift (ΔL* {d_old:.2}): the test lost its meaning");
                    }
                    // the colour is still smoothed: the blue dot loses saturation as before
                    let sat = |img: &[[f32; 3]]| regions[0].1.iter().map(|&i| (img[i][2] - img[i][1]) as f64).sum::<f64>();
                    assert!(sat(&new) < 0.9 * sat(&reference), "blue dot not desaturated");
                }
            }
        }
    }

    /// Processes 1/2 (`keep_luminance` None) and a colour step that is off ignore the weights: same bytes.
    #[test]
    fn without_colour_step_the_bytes_stay() {
        let profile = image_profile_exact(HIGH_ISO, 1.0);
        let (src, w, h, _) = scene(Some(HIGH_ISO));
        let r = NoiseReduction { luminance: 30.0, color: 0.0, ..Default::default() };
        let mut a = src.clone();
        apply(&mut a, w, h, &profile, &r, None);
        let mut b = src.clone();
        apply(&mut b, w, h, &profile, &r, Some(REC709_LUMINANCE));
        assert!(a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| x.to_bits() == y.to_bits()));
        let p = parameter(&profile, &r, w, h, Some(REC709_LUMINANCE)).unwrap();
        assert!(p.keep_luminance.is_none());
    }

    #[test]
    fn luminance_weights_and_correction() {
        let w = luminance_weights([0.4, 1.2, -0.05]);
        assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-6 && w[2] == 0.0);
        assert_eq!(luminance_weights([f32::NAN, 0.0, 0.0]), REC709_LUMINANCE);
        // additive near black, factor otherwise; the luminance hits the reference
        for (p, yr) in [([0.1f32, 0.3, 0.05], 0.2f32), ([0.0, 0.00001, 0.0], 0.001), ([0.2, 0.2, 0.2], -0.01)] {
            let q = keep_luminance(p, REC709_LUMINANCE, yr);
            let y: f32 = q.iter().zip(REC709_LUMINANCE).map(|(a, b)| a * b).sum();
            assert!((y - yr).abs() < 1e-6, "{p:?} → {q:?}");
        }
    }
}
