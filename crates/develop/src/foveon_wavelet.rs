//! Joint wavelet denoising of a Foveon base (prototype, off by default; key [`crate::SppKey::wavelet`]).
//!
//! An alternative to Sigma's noise reduction, not a change of it: the stage takes the base computed with Sigma's noise
//! reduction reduced (luminance at Sigma's minimum, colour at the middle: `nr = (0, 2)`) and denoises it itself. With
//! the stage off nothing here runs; Sigma's base and its bit-exact reference are untouched.
//!
//! Method (ideas from the joint luminance/colour denoising of vkdt's `fddm` module, BSD-2, and the edge-avoiding
//! à-trous wavelets of Dammertz et al., HPG 2010; own implementation):
//! 1. The working RGB is split into brightness `Y = (r + g + b)/3` and two colour ratios `u = (r − b)/Y`,
//!    `v = (r + b − 2g)/Y` (see [`to_ratio`]). After Sigma's colour matrix the noise lies mostly on the
//!    green-against-red-and-blue axis, which is `v`: colour noise and brightness noise are largely separated.
//! 2. Edge-avoiding à-trous decomposition (B3 spline, dilations 1, 2, 4, …): the weights of every tap come from the
//!    current smooth level of all three channels, each difference divided by its noise at that level, so smoothing
//!    stops at edges of brightness and of colour. The same weights act on all channels (joint).
//! 3. The noise of every channel at every level is measured on the image itself (no model of the camera): the
//!    detail coefficients are binned by the local brightness, and a low quantile of their magnitude gives the
//!    noise deviation per bin (robust against texture, which is sparse). Sigma's detail processing leaves noise
//!    that is not white, so a per-level measurement is needed rather than a propagated pixel noise.
//! 4. Shrinkage per coefficient with a non-negative garrote, `d · max(0, 1 − λ σ²/d²)`: strong (`λ_c`) on all levels of
//!    the colour channels, gentle (`λ_y`) on the fine levels of brightness only; colour detail is kept where
//!    brightness carries detail far above its noise (coloured texture, edges).
//! 5. Back to RGB (exact: the decomposition telescopes).
//!
//! Cost: `LEVELS` passes of 25 taps over three channels, linear in the pixels, no tiles; every pass is a
//! fixed-window filter (suited to a later GPU version).

use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

/// Number of wavelet levels (dilations 1 … 2^(LEVELS−1); 7 levels reach blotches of about 200 px).
pub const LEVELS: usize = 7;

/// Parameters of one run. [`Params::for_strength`] maps the user's strength to them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// garrote factor of the colour channels (in noise variances)
    pub lambda_c: f32,
    /// garrote factor of the brightness channel (0 = brightness untouched)
    pub lambda_y: f32,
    /// number of fine levels on which the brightness is shrunk
    pub y_levels: usize,
    /// edge stop: a difference of this many noise deviations halves a weight (larger = smoother across edges)
    pub edge: f32,
    /// brightness detail above this many noise deviations protects the colour coefficient (0 = no protection)
    pub protect: f32,
    /// single-pixel outliers: a brightness beyond the range of its eight neighbours by more than this many noise
    /// deviations is set to their median (0 = off)
    pub speckle: f32,
    /// radius of the mean restoration ([`restore_means`]; 0 = off)
    pub restore: usize,
    /// levels below this one steer the edge stop by brightness only (Quattro: the colour of the fine levels comes from
    /// the upsampled lower layers and is mostly noise there; the top layer carries the edges)
    pub colour_edges_from: usize,
    /// the noise used is the measured one, but at most this factor times the calibrated noise of the camera at this
    /// ISO ([`crate::foveon_noise_model`]); without a calibration the measured one
    pub model_margin: f32,
    /// column and row offsets ([`destripe`]) up to this many noise deviations of a pixel are removed (0 = off)
    pub destripe: f32,
    /// outlier test on the result ([`despeckle`] against the remaining noise; 0 = off)
    pub post_speckle: f32,
    /// undo the bias of values clipped at 0 ([`unclip_dark`])
    pub unclip: bool,
    /// factor of `lambda_y` on the finest level (1 = the same shrinkage on all brightness levels)
    pub y0_factor: f32,
}

impl Params {
    /// The parameters for the strengths of colour and brightness in percent (0 … 100; 50 = the tuned values of
    /// the research, λ_c = 6, λ_y = 1.5).
    pub fn for_strengths(colour: u8, luma: u8, family: Option<crate::foveon_noise_model::Family>) -> Self {
        let (c, l) = (f32::from(colour.min(100)) / 50.0, f32::from(luma.min(100)) / 50.0);
        let mut p = Self { lambda_c: 6.0 * c, lambda_y: 1.5 * l, y_levels: 3, edge: 3.0, protect: 6.0, speckle: 2.0, restore: 64, colour_edges_from: 0, model_margin: 1.5, destripe: 0.35, post_speckle: 4.0, unclip: true, y0_factor: 1.0 };
        // outlier test on the result at 4 σ instead of 6 (DP1 Merrill ISO 3200/6400, stillife, strength 20: single dots
        // above 20 % of the level −26 %/−28 %, tex1 −1.4 %/−1.8 %; at 3 σ −37 %/−39 % for −2.4 %/−3.1 % texture)
        // Quattro: the column and row correction and the outlier test on the result made it worse (dp0 Quattro ISO 6400:
        // colour noise fine 1.69 → 2.12, tex1 0.384 → 0.357, more dark dots): the lower layers are upsampled 2×, their
        // noise is not white per pixel and the tests take it for stripes and outliers
        if family.is_some_and(|f| f != crate::foveon_noise_model::Family::Merrill) {
            p.destripe = 0.0;
            p.post_speckle = 0.0;
            // the colour of the two finest levels comes from the 2× upsampled lower layers: there only the brightness
            // (the full-resolution top layer) steers the edge stop, with a tighter stop (dp0 Quattro ISO 1600: σL 1.49 →
            // 1.40 at tex1 0.650 → 0.662; ISO 6400 equal noise, tex1 −1 %, ΔE00 −0.16)
            p.colour_edges_from = 2;
            p.edge = 2.0;
            // with Sigma's luminance step 1 as the base ([`base_nr`]) half the brightness shrinkage on the finest level:
            // dp0 Quattro ISO 1600 σL 1.40 → 1.33, tex1 0.662 → 0.680 (Classic 1.83 / 0.679); ISO 6400 σL 1.72 → 1.95,
            // tex1 0.379 → 0.382 (Classic 3.04 / 0.373); dp2 Quattro ISO 6400 tex1 0.352 → 0.363 (Classic 0.394)
            p.y0_factor = 0.5;
        }
        // research overrides only without the disk cache (the key does not know them)
        if let Some(spec) = std::env::var_os("GRAINEO_NO_DISK_CACHE").and(std::env::var("GRAINEO_FW_PARAMS").ok()) {
            p.apply_test_overrides(&spec);
        }
        p
    }

    /// Research overrides `key=value,…` (`lc`, `ly`, `yl`, `edge`, `protect`); only read with a test data folder.
    fn apply_test_overrides(&mut self, spec: &str) {
        if std::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return;
        }
        for kv in spec.split(',') {
            let Some((k, v)) = kv.split_once('=') else { continue };
            let Ok(v) = v.trim().parse::<f32>() else { continue };
            match k.trim() {
                "lc" => self.lambda_c = v,
                "ly" => self.lambda_y = v,
                "yl" => self.y_levels = v as usize,
                "edge" => self.edge = v,
                "protect" => self.protect = v,
                "speckle" => self.speckle = v,
                "rr" => self.restore = v as usize,
                "ce" => self.colour_edges_from = v as usize,
                "mm" => self.model_margin = v,
                "ds" => self.destripe = v,
                "ps" => self.post_speckle = v,
                "y0" => self.y0_factor = v,
                "uc" => self.unclip = v > 0.5,
                _ => {}
            }
        }
    }
}

/// Brightness and colour as ratios: `Y = (r + g + b)/3`, `u = (r − b)/D`, `v = (r + b − 2g)/D` with
/// `D = max(Y, floor)`. Colour as a ratio to the brightness keeps the colour of dark details (a dark purple stroke has
/// a tiny colour difference in counts but the same ratio as a bright one), and brightness detail that stays after
/// denoising scales r, g and b together instead of adding the same amount to each (which would make the saturation
/// of strong colours flicker). Below `floor` the ratios fade to differences, so the darkest noise does not explode.
fn to_ratio(p: [f32; 3], floor: f32) -> [f32; 3] {
    let [r, g, b] = p;
    let y = (r + g + b) / 3.0;
    let d = y.max(floor);
    [y, (r - b) / d, (r + b - 2.0 * g) / d]
}

fn from_ratio(o: [f32; 3], floor: f32) -> [f32; 3] {
    let [y, u, v] = o;
    let d = y.max(floor);
    [y + d * (v / 6.0 + u / 2.0), y - d * v / 3.0, y + d * (v / 6.0 - u / 2.0)]
}

/// Largest colour ratio the stage works with: the bound of colours with non-negative channels (`|u| ≤ 3`, `−6 ≤ v ≤ 3`).
const RATIO_GAMUT: f32 = 6.0;

/// [`to_ratio`] with the colour ratios limited to `±RATIO_GAMUT`. Colours far outside the gamut (Sigma's matrix on
/// the rim of a clipped neon tube: r = 30 000, b = −39 000 at Y = −7 000 counts) have ratios of several hundred to
/// the floor; smoothed onto their neighbours (the clipped white tube, its glow), such ratios turned white into a
/// saturated colour several times brighter (sd Quattro H, ISO 6400; the mean restoration then spread that excess as a
/// halo in the opposite colour, a red sign turned cyan). What the limit cuts off is kept per pixel in counts
/// ([`ratio_rest`]) and added back unchanged.
fn to_ratio_limited(p: [f32; 3], floor: f32) -> [f32; 3] {
    let [y, u, v] = to_ratio(p, floor);
    [y, u.clamp(-RATIO_GAMUT, RATIO_GAMUT), v.clamp(-RATIO_GAMUT, RATIO_GAMUT)]
}

/// The part of `p` (counts) that [`to_ratio_limited`] cuts off; 0 for every colour inside the limit.
fn ratio_rest(p: [f32; 3], floor: f32) -> [f32; 3] {
    let q = from_ratio(to_ratio_limited(p, floor), floor);
    [p[0] - q[0], p[1] - q[1], p[2] - q[2]]
}

/// Brightness bins of the noise measurement (logarithmic in `Y / white`).
pub const BINS: usize = 24;
const BIN_LO: f32 = -12.0; // log2 of the lowest bin

/// Continuous bin position of a brightness (bin `k` is centred on `k + 0.5`).
fn bin_pos(y: f32, white: f32) -> f32 {
    let l = (y.max(1e-6 * white) / white).log2();
    ((l - BIN_LO) / -BIN_LO * BINS as f32).clamp(0.0, BINS as f32 - 1e-3)
}

fn bin_of(y: f32, white: f32) -> usize {
    bin_pos(y, white) as usize
}

/// Brightness at the centre of bin `b`.
pub fn bin_centre(b: usize, white: f32) -> f32 {
    white * (BIN_LO * (1.0 - (b as f32 + 0.5) / BINS as f32)).exp2()
}

/// Noise deviation per bin and channel of one level.
#[derive(Clone, Debug)]
pub struct LevelNoise {
    pub sigma: [[f32; 3]; BINS],
}

impl LevelNoise {
    /// Linear between the centres of the neighbouring bins (no steps at the bin borders).
    fn at_y(&self, y: f32, white: f32) -> [f32; 3] {
        let t = bin_pos(y, white) - 0.5;
        if t <= 0.0 {
            return self.sigma[0];
        }
        let b = t as usize;
        if b + 1 >= BINS {
            return self.sigma[BINS - 1];
        }
        let f = t - b as f32;
        let (a, c) = (self.sigma[b], self.sigma[b + 1]);
        [a[0] + f * (c[0] - a[0]), a[1] + f * (c[1] - a[1]), a[2] + f * (c[2] - a[2])]
    }
}

/// Low-quantile estimate of the noise deviation: for a zero-mean Gaussian the 25 % quantile of |d| is 0.3186 σ.
const Q: f32 = 0.25;
const Q_TO_SIGMA: f32 = 1.0 / 0.318_639;
/// every `SAMPLE`-th pixel (of the flat index) enters the measurement
const SAMPLE: usize = 7;

/// Noise of the detail of `src` against its plain à-trous smoothing at dilation `step`, per brightness bin of that
/// smoothing; also the number of samples per bin. Only the sampled pixels are smoothed (no full image is kept).
fn measure(src: &[[f32; 3]], w: usize, h: usize, step: usize, white: f32) -> (LevelNoise, [usize; BINS]) {
    let n = w * h;
    let samples: Vec<(usize, [f32; 3])> = (0..n.div_ceil(SAMPLE)).into_par_iter().map(|k| {
        let j = k * SAMPLE;
        // shifted per row, so a width divisible by SAMPLE does not measure only every SAMPLE-th column
        let (y, x) = (j / w, (j % w + j / w) % w);
        let i = y * w + x;
        let mut a = [0f32; 3];
        for (j, hj) in H.iter().enumerate() {
            let yy = mirror(y as isize + (j as isize - 2) * step as isize, h);
            for (l, hl) in H.iter().enumerate() {
                let xx = mirror(x as isize + (l as isize - 2) * step as isize, w);
                let p = src[yy * w + xx];
                let g = hj * hl;
                a[0] += g * p[0];
                a[1] += g * p[1];
                a[2] += g * p[2];
            }
        }
        let c = src[i];
        (bin_of(a[0], white), [(c[0] - a[0]).abs(), (c[1] - a[1]).abs(), (c[2] - a[2]).abs()])
    }).collect();
    noise_from_samples(samples)
}

/// Noise per bin from samples `(bin, |detail| per channel)` (low quantile per bin; bins with fewer than 400 samples
/// take the nearest known bin), and the samples per bin. Shared by the processor and the card path.
pub(crate) fn noise_from_samples(samples: Vec<(usize, [f32; 3])>) -> (LevelNoise, [usize; BINS]) {
    let mut per_bin: Vec<[Vec<f32>; 3]> = (0..BINS).map(|_| [Vec::new(), Vec::new(), Vec::new()]).collect();
    for (b, d) in samples {
        for c in 0..3 {
            per_bin[b][c].push(d[c]);
        }
    }
    let mut sigma = [[0f32; 3]; BINS];
    let mut count = [0usize; BINS];
    let mut known = [false; BINS];
    for b in 0..BINS {
        count[b] = per_bin[b][0].len();
        if count[b] < 400 {
            continue;
        }
        known[b] = true;
        for c in 0..3 {
            let v = &mut per_bin[b][c];
            let k = ((v.len() as f32) * Q) as usize;
            let (_, q, _) = v.select_nth_unstable_by(k, |a, b| a.total_cmp(b));
            sigma[b][c] = *q * Q_TO_SIGMA;
        }
    }
    // bins without enough samples: nearest known bin
    for b in 0..BINS {
        if known[b] {
            continue;
        }
        let near = (0..BINS).filter(|&k| known[k]).min_by_key(|&k| (k as isize - b as isize).unsigned_abs());
        if let Some(k) = near {
            sigma[b] = sigma[k];
        }
    }
    (LevelNoise { sigma }, count)
}

/// The measured noise of a level, each value capped at `margin` times the calibrated noise of the camera (`model`,
/// deviations in counts relative to white, see [`crate::foveon_noise_model`]). The colour channels are ratios to
/// `max(Y, floor)`, so their count deviation is divided by that at the bin centre. Where the measurement takes texture
/// for noise (low ISO, detailed photos) the calibration bounds it; where the calibration is lower than this photo's
/// noise the measurement stays (no cap below the measurement's own error).
fn capped(meas: &LevelNoise, model: Option<&[[f32; 2]; 3]>, margin: f32, white: f32, floor: f32) -> LevelNoise {
    let Some(m) = model else { return meas.clone() };
    let mut out = meas.clone();
    for b in 0..BINS {
        let yc = bin_centre(b, white);
        let yr = yc / white;
        for c in 0..3 {
            let s = white * (m[c][0] * yr + m[c][1]).max(0.0).sqrt();
            let s = if c == 0 { s } else { s / yc.max(floor) };
            // never below a quarter of the measurement: a calibration value at its fit bound must not switch the
            // level's shrinkage to "everything is signal"
            out.sigma[b][c] = meas.sigma[b][c].min((margin * s).max(0.25 * meas.sigma[b][c]));
        }
    }
    out
}

/// Index `i` reflected into `0..n` (mirrored borders: clamping would smear the border row over 64–128 px on the
/// coarse levels).
fn mirror(i: isize, n: usize) -> usize {
    let n = n as isize;
    if n == 1 {
        return 0;
    }
    let p = 2 * (n - 1);
    let m = i.rem_euclid(p);
    (if m < n { m } else { p - m }) as usize
}

/// B3 spline taps (1 4 6 4 1)/16.
const H: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];

/// One edge-avoiding à-trous step of `src` (`w × h`) at dilation `step`. Differences are measured in noise deviations
/// of this level (`noise`, interpolated by the brightness of the centre); `chroma_edges` weights the colour channels in
/// the edge stop (0 = only brightness steers, for planes whose colour is mostly noise at this scale).
#[allow(clippy::too_many_arguments)]
fn eaw_step(src: &[[f32; 3]], w: usize, h: usize, step: usize, noise: &LevelNoise, white: f32, edge: f32, chroma_edges: f32) -> Vec<[f32; 3]> {
    let mut out = vec![[0f32; 3]; src.len()];
    let k = 1.0 / (edge * edge);
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let c = src[y * w + x];
            let s = noise.at_y(c[0], white);
            let is = [1.0 / s[0].max(1e-9 * white), chroma_edges / s[1].max(1e-9), chroma_edges / s[2].max(1e-9)];
            let mut acc = [0f32; 3];
            let mut wsum = 0f32;
            for (j, hj) in H.iter().enumerate() {
                let yy = mirror(y as isize + (j as isize - 2) * step as isize, h);
                let r = &src[yy * w..yy * w + w];
                for (i, hi) in H.iter().enumerate() {
                    let xx = mirror(x as isize + (i as isize - 2) * step as isize, w);
                    let p = r[xx];
                    let d0 = (p[0] - c[0]) * is[0];
                    let d1 = (p[1] - c[1]) * is[1];
                    let d2 = (p[2] - c[2]) * is[2];
                    // rational edge stop: 1 / (1 + d²/edge²), cheaper than exp and with longer tails
                    let wgt = hj * hi / (1.0 + k * (d0 * d0 + d1 * d1 + d2 * d2));
                    acc[0] += wgt * p[0];
                    acc[1] += wgt * p[1];
                    acc[2] += wgt * p[2];
                    wsum += wgt;
                }
            }
            let inv = 1.0 / wsum;
            *o = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
        }
    });
    out
}

/// The brightness below which colour is kept as a difference instead of a ratio: twice the noise of the brightness
/// at the finest level in the darkest well-populated bin (read noise dominates there).
fn brightness_floor(data: &[f32], w: usize, h: usize, white: f32) -> f32 {
    let y: Vec<[f32; 3]> = data.par_chunks_exact(3).map(|q| [(q[0] + q[1] + q[2]) / 3.0, 0.0, 0.0]).collect();
    let (noise, count) = measure(&y, w, h, 1, white);
    let total: usize = count.iter().sum();
    // darkest bin holding at least 1 % of the samples
    let b = (0..BINS).find(|&b| count[b] * 100 >= total).unwrap_or(0);
    (2.0 * noise.sigma[b][0]).max(1e-4 * white)
}

/// Single-pixel outliers (heavy tails of the noise after Sigma's detail processing, hot and dead photosites): a
/// brightness beyond the range of its eight neighbours by more than `k` noise deviations of the finest level becomes
/// their median; the same for each colour ratio (a lone coloured pixel, `1.5 k`), with its own deviation.
fn despeckle(src: &[[f32; 3]], w: usize, h: usize, white: f32, k: f32, noise: &LevelNoise) -> Vec<[f32; 3]> {
    let mut out = src.to_vec();
    if w < 3 || h < 3 {
        return out;
    }
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        if y == 0 || y + 1 == h {
            return;
        }
        for x in 1..w - 1 {
            let c = src[y * w + x];
            let s = noise.at_y(c[0], white);
            for ch in 0..3 {
                let mut n = [0f32; 8];
                let mut i = 0;
                for dy in [-1isize, 0, 1] {
                    for dx in [-1isize, 0, 1] {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        n[i] = src[((y as isize + dy) as usize) * w + (x as isize + dx) as usize][ch];
                        i += 1;
                    }
                }
                let (lo, hi) = n.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
                // beyond the range of all eight neighbours (a test against their median took texture: DP3 Merrill ISO 800
                // tex1 0.85 → 0.77); colour ratios with a wider margin
                let t = if ch == 0 { k } else { 1.5 * k } * s[ch];
                // a bright point far above the noise tails (a star, a point light) is kept: noise tails end at a few σ
                let star = ch == 0 && c[ch] > hi + STAR * s[ch];
                if !star && (c[ch] > hi + t || c[ch] < lo - t) {
                    n.sort_unstable_by(f32::total_cmp);
                    row[x][ch] = 0.5 * (n[3] + n[4]);
                }
            }
        }
    });
    out
}

/// A brightness this many noise deviations above all its neighbours is a real point (star, point light), not noise.
const STAR: f32 = 12.0;

/// Rows of a column window for [`destripe`].
const STRIPE_WINDOW: usize = 256;

/// Column and row noise of the sensor: Sigma's luminance smoothing at its minimum step leaves offsets that are
/// constant along a column (measured on a DP3 Merrill at ISO 800: column deviation about 15 % of the pixel noise, three
/// times that of Sigma's standard base); white-noise shrinkage does not touch them, so after the colour noise is gone they
/// show as vertical streaks. Per channel and column (in windows of `STRIPE_WINDOW` rows) the median of the horizontal
/// high-pass (pixel − mean of the 8 neighbours in the row) is the column's offset; it is subtracted, limited to
/// `limit` noise deviations of a pixel of that brightness (real vertical lines of the scene are far stronger and lose
/// at most that much). The same for rows with vertical high-pass. Index of the result: `band.py` (column mean of the
/// high-pass against the pixel noise / √rows).
fn destripe(data: &mut [f32], w: usize, h: usize, white: f32, limit: f32) {
    if w < 9 || h < 9 {
        return;
    }
    let y: Vec<[f32; 3]> = data.par_chunks_exact(3).map(|q| [(q[0] + q[1] + q[2]) / 3.0, 0.0, 0.0]).collect();
    let (noise, _) = measure(&y, w, h, 1, white);
    drop(y);
    // noise of a pixel of one channel ≈ detail deviation of Y at the finest level × 1.12 (the B3 step keeps about 79 % of
    // white noise variance) × √3 (a channel against the mean of three; their noise is nearly independent before the matrix
    // and positively correlated after it, so this is an upper estimate)
    let sigma_at = |v: f32| noise.at_y(v.max(0.0), white)[0] * 1.12 * 1.732;
    // columns: offsets per window of rows; every window reads its rows in order (cache-friendly, one buffer per window)
    let col = stripe_offsets(data, w, h, true, limit, &sigma_at);
    apply_offsets(data, w, h, &col, true, limit, &sigma_at);
    // rows: the same with the image's rows as lines
    let row = stripe_offsets(data, w, h, false, limit, &sigma_at);
    apply_offsets(data, w, h, &row, false, limit, &sigma_at);
}

/// Offsets per window and line (`columns`: line = column, window = band of `STRIPE_WINDOW` rows; else line = row,
/// window = band of columns), already corrected for shared offsets of neighbouring lines and limited.
fn stripe_offsets(data: &[f32], w: usize, h: usize, columns: bool, limit: f32, sigma_at: &(dyn Fn(f32) -> f32 + Sync)) -> Vec<Vec<[f32; 3]>> {
    let (len, across) = if columns { (h, w) } else { (w, h) };
    // whole windows; the rest joins the last one (no median from a few values)
    let windows = (len / STRIPE_WINDOW).max(1);
    let px = |line: usize, j: usize| if columns { j * w + line } else { line * w + j };
    let raw: Vec<Vec<[f32; 4]>> = (0..windows).into_par_iter().map(|k| {
        let (a, b) = (k * STRIPE_WINDOW, if k + 1 == windows { len } else { (k + 1) * STRIPE_WINDOW });
        let n = b - a;
        // high-pass of every pixel of the window across the lines, laid out per line: hp[line][j]
        let mut hp = vec![0f32; across * n * 3];
        let mut bright = vec![0f32; across];
        for j in a..b {
            for line in 0..across {
                let q = px(line, j) * 3;
                for c in 0..3 {
                    let mut m = 0f32;
                    for d in 1..=4isize {
                        m += data[px(mirror(line as isize - d, across), j) * 3 + c] + data[px(mirror(line as isize + d, across), j) * 3 + c];
                    }
                    hp[(line * 3 + c) * n + (j - a)] = data[q + c] - m / 8.0;
                    bright[line] += data[q + c];
                }
            }
        }
        (0..across).map(|line| {
            let mut o = [0f32; 4];
            for c in 0..3 {
                let v = &mut hp[(line * 3 + c) * n..(line * 3 + c + 1) * n];
                let (_, med, _) = v.select_nth_unstable_by(n / 2, f32::total_cmp);
                o[c] = *med;
            }
            o[3] = limit * sigma_at(bright[line] / (3 * n) as f32);
            o
        }).collect()
    }).collect();
    // an offset its neighbours share is an edge of the scene (the high-pass of a long step is c/2, 3c/8, c/4, c/8 next to
    // it), not sensor noise (independent per line): subtract the mean of the neighbours at ±1 and ±2, then limit
    let fixed: Vec<Vec<[f32; 3]>> = raw.iter().map(|win| {
        (0..across).map(|line| {
            let lim = win[line][3];
            let mut o = [0f32; 3];
            for c in 0..3 {
                let nb: f32 = [-2isize, -1, 1, 2].iter().map(|d| win[mirror(line as isize + d, across)][c]).sum::<f32>() / 4.0;
                o[c] = (win[line][c] - nb).clamp(-lim, lim);
            }
            o
        }).collect()
    }).collect();
    // a sensor stripe runs along the whole line, a thin line of the scene (the groove of a window frame) only through
    // part of it: an offset counts only as far as the neighbouring windows agree ([`agree`])
    (0..windows).map(|k| {
        let (k0, k1) = (k.saturating_sub(1), (k + 1).min(windows - 1));
        (0..across).map(|line| std::array::from_fn(|c| agree(fixed[k0][line][c], fixed[k][line][c], fixed[k1][line][c]))).collect()
    }).collect()
}

/// The common part of three estimates of one offset: 0 when their signs differ, otherwise the one closest to 0.
fn agree(a: f32, b: f32, c: f32) -> f32 {
    if a > 0.0 && b > 0.0 && c > 0.0 {
        a.min(b).min(c)
    } else if a < 0.0 && b < 0.0 && c < 0.0 {
        a.max(b).max(c)
    } else {
        0.0
    }
}

/// Subtract the offsets of [`stripe_offsets`], interpolated between the window centres (no steps at window borders),
/// each limited again to `limit` × the noise at the pixel's own brightness: the offset of a window is limited by the
/// noise at the window's mean brightness, and where a line of the window runs through a bright detail (the white frame
/// of a window, SD1 Merrill ISO 800) that limit let the scene's own column structure through as an offset, subtracted
/// from the dark rest of the column as a bright streak 256–512 px long.
fn apply_offsets(data: &mut [f32], w: usize, h: usize, off: &[Vec<[f32; 3]>], columns: bool, limit: f32, sigma_at: &(dyn Fn(f32) -> f32 + Sync)) {
    let windows = off.len();
    let len = if columns { h } else { w };
    let at = |j: usize| -> (usize, usize, f32) {
        let t = ((j as f32 + 0.5) / STRIPE_WINDOW as f32 - 0.5).clamp(0.0, (windows - 1) as f32);
        let _ = len;
        let k0 = t as usize;
        let k1 = (k0 + 1).min(windows - 1);
        (k0, k1, t - k0 as f32)
    };
    data.par_chunks_exact_mut(w * 3).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let (line, j) = if columns { (x, y) } else { (y, x) };
            let (k0, k1, f) = at(j);
            let (a, b) = (off[k0][line], off[k1][line]);
            let q = &mut row[x * 3..x * 3 + 3];
            let lim = limit * sigma_at((q[0] + q[1] + q[2]) / 3.0);
            for c in 0..3 {
                q[c] -= (a[c] + f * (b[c] - a[c])).clamp(-lim, lim);
            }
        }
    });
}

/// Undo the bias of values clipped at 0 in dark areas (the Quattro preparation clips its channels at 0: 4 % of the
/// blue values of a dp0 Quattro at ISO 6400; every smoothing of clipped noise lifts the mean and tints the shadows).
/// Per channel the local share `p` of zeros and the local mean `m` of the clipped values (box of 13 × 13 px) give
/// mean and deviation of the unclipped normal distribution, `μ = a σ`, `a = Φ⁻¹(1 − p)`,
/// `σ = m / (a (1 − p) + φ(a))` (moments of a rectified normal variable, as in Foi, "Clipped noisy images:
/// heteroskedastic modeling and practical denoising", Signal Processing 2009); the pixel is shifted by `μ − m`.
/// Only where at least 1 % is clipped; elsewhere nothing changes.
fn unclip_dark(data: &mut [f32], w: usize, h: usize) {
    let zeros: Vec<[f32; 3]> = data.par_chunks_exact(3).map(|q| [f32::from(q[0] <= 0.0), f32::from(q[1] <= 0.0), f32::from(q[2] <= 0.0)]).collect();
    // nothing to do where hardly anything is clipped (Merrill: 0.01–0.09 %; the 1 % threshold below needs a local
    // share anyway): a cheap global count first
    let clipped: usize = zeros.par_iter().map(|z| (z[0] + z[1] + z[2]) as usize).sum();
    if clipped * 1000 < zeros.len() {
        return;
    }
    let p = box_blur(&zeros, w, h, 6);
    drop(zeros);
    let vals: Vec<[f32; 3]> = data.par_chunks_exact(3).map(|q| [q[0].max(0.0), q[1].max(0.0), q[2].max(0.0)]).collect();
    let m = box_blur(&vals, w, h, 6);
    drop(vals);
    data.par_chunks_exact_mut(3).enumerate().for_each(|(i, q)| {
        for c in 0..3 {
            let pc = p[i][c];
            if pc < 0.01 {
                continue;
            }
            // above 80 % clipped the estimate rests on a handful of values
            let pc = pc.min(0.8);
            let a = inv_phi(1.0 - pc);
            let pdf = (-0.5 * a * a).exp() * 0.398_942_3;
            let denom = a * (1.0 - pc) + pdf;
            if denom <= 1e-6 {
                continue;
            }
            let sigma = m[i][c] / denom;
            // only pixels within the clipped distribution (a window over an edge would darken the bright side)
            if q[c] > (a + 3.0) * sigma {
                continue;
            }
            q[c] += a * sigma - m[i][c];
        }
    });
}

/// Inverse of the standard normal distribution function (Acklam's rational approximation, |error| < 1.2e-9 in f64;
/// ample in f32).
fn inv_phi(p: f32) -> f32 {
    let p = f64::from(p.clamp(1e-6, 1.0 - 1e-6));
    const A: [f64; 6] = [-3.969683028665376e1, 2.209460984245205e2, -2.759285104469687e2, 1.383577518672690e2, -3.066479806614716e1, 2.506628277459239];
    const B: [f64; 5] = [-5.447609879822406e1, 1.615858368580409e2, -1.556989798598866e2, 6.680131188771972e1, -1.328068155288572e1];
    const C: [f64; 6] = [-7.784894002430293e-3, -3.223964580411365e-1, -2.400758277161838, -2.549732539343734, 4.374664141464968, 2.938163982698783];
    const D: [f64; 4] = [7.784695709041462e-3, 3.224671290700398e-1, 2.445134137142996, 3.754408661907416];
    let x = if p < 0.02425 {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5]) / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= 1.0 - 0.02425 {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5]) / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    };
    x as f32
}

/// Local means of the colour as before the stage. Colour as a ratio to a noisy brightness is not mean-true (the
/// noise of the denominator and of the colour difference are correlated after Sigma's matrix: measured −2 % blue on a
/// dp0 Quattro at ISO 1600, a yellow cast); the low-pass of the change (input − output, colour part only, the
/// brightness stays as denoised), three box passes of `radius`, is added back, so means over ≈ 1.5 `radius` stay those of Sigma's base.
/// The change is low-passed as a ratio to the pixel's brightness `max(Y, floor)` and scaled back with the brightness of
/// the pixel it lands on: in counts, the change of a bright detail (the white core of a red neon sign, where the
/// colour smoothing leaves a large excess) spread over 64 px was subtracted from its dark surroundings and turned
/// their red into its opposite colour (cyan halo, sd Quattro H ISO 6400). In flat areas both are the same.
/// Largest colour correction of [`restore_means`] per channel, as a share of the pixel's brightness: the bias it undoes
/// is a few per cent (−2 % blue, dp0 Quattro ISO 1600); larger means come from real colour changes of the stage next
/// to bright coloured lights (the smoothing moved colour between a neon tube and its glow), which must not be pushed
/// into the surroundings (an orange instead of red glow around a red sign).
const RESTORE_LIMIT: f32 = 0.05;

fn restore_means(data: &mut [[f32; 3]], orig: &[f32], w: usize, h: usize, radius: usize, floor: f32) {
    let norm = |b: &[f32; 3]| ((b[0] + b[1] + b[2]) / 3.0).max(floor);
    let diff: Vec<[f32; 3]> = orig.par_chunks_exact(3).zip(data.par_iter()).map(|(a, b)| {
        let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let m = (d[0] + d[1] + d[2]) / 3.0;
        let n = norm(b);
        [(d[0] - m) / n, (d[1] - m) / n, (d[2] - m) / n]
    }).collect();
    // the low-pass of radius ≥ 64 px is smooth: computed on blocks of `F` × `F` px (means), blurred there with radius /
    // `F`, and read back bilinearly (same result within a few per mille of the correction, a fraction of the time)
    const F: usize = 8;
    let (sw, sh) = (w.div_ceil(F), h.div_ceil(F));
    let mut small = vec![[0f32; 3]; sw * sh];
    small.par_chunks_mut(sw).enumerate().for_each(|(by, row)| {
        for (bx, o) in row.iter_mut().enumerate() {
            let (mut a, mut n) = ([0f32; 3], 0f32);
            for y in by * F..((by + 1) * F).min(h) {
                for x in bx * F..((bx + 1) * F).min(w) {
                    let d = diff[y * w + x];
                    a[0] += d[0];
                    a[1] += d[1];
                    a[2] += d[2];
                    n += 1.0;
                }
            }
            *o = [a[0] / n, a[1] / n, a[2] / n];
        }
    });
    drop(diff);
    let r = (radius / F).max(1);
    for _ in 0..3 {
        small = box_blur(&small, sw, sh, r);
    }
    data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let fy = ((y as f32 + 0.5) / F as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let (y0, ty) = (fy as usize, fy - fy.floor());
        let y1 = (y0 + 1).min(sh - 1);
        for (x, q) in row.iter_mut().enumerate() {
            let fx = ((x as f32 + 0.5) / F as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let (x0, tx) = (fx as usize, fx - fx.floor());
            let x1 = (x0 + 1).min(sw - 1);
            let n = norm(q);
            for c in 0..3 {
                let top = small[y0 * sw + x0][c] * (1.0 - tx) + small[y0 * sw + x1][c] * tx;
                let bot = small[y1 * sw + x0][c] * (1.0 - tx) + small[y1 * sw + x1][c] * tx;
                q[c] += n * (top * (1.0 - ty) + bot * ty).clamp(-RESTORE_LIMIT, RESTORE_LIMIT);
            }
        }
    });
}

fn box_blur(src: &[[f32; 3]], w: usize, h: usize, r: usize) -> Vec<[f32; 3]> {
    let n = (2 * r + 1) as f64;
    // horizontal: running sum per row (rows in parallel)
    let mut tmp = vec![[0f32; 3]; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        let row = &src[y * w..y * w + w];
        let mut acc = [0f64; 3];
        for k in 0..=2 * r {
            let p = row[mirror(k as isize - r as isize, w)];
            for c in 0..3 {
                acc[c] += f64::from(p[c]);
            }
        }
        for (x, o) in out.iter_mut().enumerate() {
            *o = [(acc[0] / n) as f32, (acc[1] / n) as f32, (acc[2] / n) as f32];
            let add = row[mirror(x as isize + r as isize + 1, w)];
            let sub = row[mirror(x as isize - r as isize, w)];
            for c in 0..3 {
                acc[c] += f64::from(add[c]) - f64::from(sub[c]);
            }
        }
    });
    // vertical: running sums of a band of columns down the rows (bands in parallel, rows read in order)
    const BAND: usize = 64;
    let bands: Vec<(usize, Vec<[f32; 3]>)> = (0..w.div_ceil(BAND)).into_par_iter().map(|bi| {
        let (x0, x1) = (bi * BAND, ((bi + 1) * BAND).min(w));
        let bw = x1 - x0;
        let mut acc = vec![[0f64; 3]; bw];
        for k in 0..=2 * r {
            let yy = mirror(k as isize - r as isize, h);
            for (i, a) in acc.iter_mut().enumerate() {
                let p = tmp[yy * w + x0 + i];
                for c in 0..3 {
                    a[c] += f64::from(p[c]);
                }
            }
        }
        let mut out = vec![[0f32; 3]; bw * h];
        for y in 0..h {
            let (ya, ys) = (mirror(y as isize + r as isize + 1, h), mirror(y as isize - r as isize, h));
            for (i, a) in acc.iter_mut().enumerate() {
                out[y * bw + i] = [(a[0] / n) as f32, (a[1] / n) as f32, (a[2] / n) as f32];
                let (pa, ps) = (tmp[ya * w + x0 + i], tmp[ys * w + x0 + i]);
                for c in 0..3 {
                    a[c] += f64::from(pa[c]) - f64::from(ps[c]);
                }
            }
        }
        (x0, out)
    }).collect();
    let mut out = tmp;
    for (x0, band) in bands {
        let bw = band.len() / h;
        for y in 0..h {
            out[y * w + x0..y * w + x0 + bw].copy_from_slice(&band[y * bw..(y + 1) * bw]);
        }
    }
    out
}

/// Time per step (developer tools: `GRAINEO_FW_TIMING=1` with a test data folder, stderr).
struct Lap {
    t: Option<sysdirs::clock::Instant>,
}

impl Lap {
    fn new() -> Lap {
        let on = std::env::var_os("GRAINEO_DATA_DIR").is_some() && std::env::var_os("GRAINEO_FW_TIMING").is_some();
        Lap { t: on.then(sysdirs::clock::Instant::now) }
    }

    fn lap(&mut self, what: &str) {
        if let Some(t) = self.t {
            eprintln!("foveon wavelet: {what} {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
            self.t = Some(sysdirs::clock::Instant::now());
        }
    }
}

/// What one run measured (for the measuring tool and the calibration of [`crate::foveon_noise_model`]).
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// measured noise deviation per level, bin and channel (Y in counts, colour ratios unitless), before the cap
    pub measured: Vec<[[f32; 3]; BINS]>,
    /// samples per bin and level
    pub count: Vec<[usize; BINS]>,
    /// brightness floor of the colour ratios (counts)
    pub floor: f32,
}

/// The calibrated noise handed to [`denoise`]: per level and channel `(a, b)` with
/// `(σ_counts / white)² = a · Y/white + b` (Y channel in counts; colour channels as count differences of the ratio's
/// numerator), already for the photo's ISO.
pub type ModelNoise = [[[f32; 2]; 3]; LEVELS];

/// Denoise an interleaved linear RGB image (`w × h`, white = `white`) in place. `model`: calibrated noise of the camera
/// at this ISO (caps the measured one); `cancel` is checked between the levels.
pub fn denoise(data: &mut [f32], w: usize, h: usize, white: f32, p: &Params, model: Option<&ModelNoise>, cancel: &AtomicBool) -> Result<Report, String> {
    denoise_on(data, w, h, white, p, model, cancel, true)
}

/// [`denoise`], with the levels on the card where possible (`card`) or always on the processor (reference).
#[allow(clippy::too_many_arguments)]
pub(crate) fn denoise_on(data: &mut [f32], w: usize, h: usize, white: f32, p: &Params, model: Option<&ModelNoise>, cancel: &AtomicBool, card: bool) -> Result<Report, String> {
    let n = w * h;
    assert_eq!(data.len(), n * 3);
    let check = || if cancel.load(Ordering::Relaxed) { Err("cancelled".to_string()) } else { Ok(()) };
    // the whole stage on the card ([`crate::foveon_wavelet_gpu`]); `None`: the processor computes it below
    if card && crate::foveon_wavelet_gpu::denoise(data, w, h, white, p, model, cancel).is_some() {
        return Ok(Report::default());
    }
    check()?;
    let mut lap = Lap::new();
    check()?;
    if p.unclip {
        unclip_dark(data, w, h);
    }
    lap.lap("unclip");
    if p.destripe > 0.0 {
        destripe(data, w, h, white, p.destripe);
    }
    lap.lap("destripe");
    check()?;
    let floor = brightness_floor(data, w, h, white);
    let mut report = Report { floor, ..Default::default() };
    let mut cur: Vec<[f32; 3]> = data.par_chunks_exact(3).map(|q| to_ratio_limited([q[0], q[1], q[2]], floor)).collect();
    if p.speckle > 0.0 {
        let (meas, _) = measure(&cur, w, h, 1, white);
        let noise = capped(&meas, model.map(|m| &m[0]), p.model_margin, white, floor);
        cur = despeckle(&cur, w, h, white, p.speckle, &noise);
    }
    lap.lap("floor, ratio, despeckle");
    check()?;
    let mut first_noise = LevelNoise { sigma: [[0.0; 3]; BINS] };
    let mut acc: Vec<[f32; 3]> = vec![[0.0; 3]; n];
    for lvl in 0..LEVELS {
        let step = 1 << lvl;
        // noise of this level, measured on a plain (not edge-avoiding) split of the current level, capped by the
        // calibration
        let (meas, count) = measure(&cur, w, h, step, white);
        let noise = capped(&meas, model.map(|m| &m[lvl]), p.model_margin, white, floor);
        if lvl == 0 {
            first_noise = meas.clone();
        }
        report.measured.push(meas.sigma);
        report.count.push(count);
        let chroma_edges = if lvl < p.colour_edges_from { 0.0 } else { 1.0 };
        // the edge stop uses the measured noise (a too low calibration would stop all smoothing); the shrinkage the capped one
        let next = eaw_step(&cur, w, h, step, &meas, white, p.edge, chroma_edges);
        let shrink_y = lvl < p.y_levels && p.lambda_y > 0.0;
        let (lambda_c, lambda_y) = (p.lambda_c, if lvl == 0 { p.lambda_y * p.y0_factor } else { p.lambda_y });
        let protect = p.protect;
        acc.par_iter_mut().enumerate().for_each(|(i, a)| {
            let d = [cur[i][0] - next[i][0], cur[i][1] - next[i][1], cur[i][2] - next[i][2]];
            let s = noise.at_y(next[i][0], white);
            let garrote = |d: f32, s: f32, l: f32| -> f32 {
                let d2 = d * d;
                if d2 <= 1e-30 {
                    return 0.0;
                }
                d * (1.0 - l * s * s / d2).max(0.0)
            };
            let y = if shrink_y { garrote(d[0], s[0], lambda_y) } else { d[0] };
            // colour protection: where brightness detail stands far above its noise, colour detail is real
            let z = if protect > 0.0 { ((d[0].abs() / s[0].max(1e-12) - 0.5 * protect) / (0.5 * protect)).clamp(0.0, 1.0) } else { 0.0 };
            a[0] += y;
            a[1] += garrote(d[1], s[1], lambda_c * (1.0 - z));
            a[2] += garrote(d[2], s[2], lambda_c * (1.0 - z));
        });
        cur = next;
        lap.lap("level");
        check()?;
    }
    // the result goes into `cur`; the input stays in `data` until the mean restoration
    cur.par_iter_mut().zip(acc.par_iter()).for_each(|(c, a)| {
        *c = [c[0] + a[0], c[1] + a[1], c[2] + a[2]];
    });
    drop(acc);
    // lone pixels left by the shrinkage: a garrote keeps every coefficient far above the noise, so the heavy tails of
    // the noise survive as isolated bright and dark dots once their surroundings are smooth; tested against the noise
    // that is left (measured on the result)
    if p.post_speckle > 0.0 {
        let (mut meas, _) = measure(&cur, w, h, 1, white);
        // colour never below 0.3 of the input's noise: after strong shrinkage the remaining colour noise is near 0, and
        // every local colour extreme (a coloured dot) would become the median; brightness keeps the remaining noise (with
        // the floor on brightness too the lone dots of DP1 Merrill ISO 6400 came back)
        for b in 0..BINS {
            for c in 1..3 {
                meas.sigma[b][c] = meas.sigma[b][c].max(0.3 * first_noise.sigma[b][c]);
            }
        }
        cur = despeckle(&cur, w, h, white, p.post_speckle, &meas);
    }
    lap.lap("post despeckle");
    cur.par_iter_mut().zip(data.par_chunks_exact(3)).for_each(|(c, q)| {
        let (o, rest) = (from_ratio(*c, floor), ratio_rest([q[0], q[1], q[2]], floor));
        *c = [o[0] + rest[0], o[1] + rest[1], o[2] + rest[2]];
    });
    if p.restore > 0 {
        restore_means(&mut cur, data, w, h, p.restore, floor);
    }
    lap.lap("ratio back, restore means");
    // what stays below 0 after denoising is clipped once (far less biased than before: the noise is lower)
    data.par_chunks_exact_mut(3).zip(cur.par_iter()).for_each(|(q, c)| {
        for k in 0..3 {
            q[k] = c[k].max(0.0);
        }
    });
    Ok(report)
}

/// The base for `key` with `key.wavelet` set: Sigma's base with its noise reduction reduced ([`BASE_NR_KEY`]) and
/// without the Foveon detail bands, then [`denoise`], then the detail bands (they act on the denoised image, so they
/// lift texture instead of noise).
pub(crate) fn working(path: &std::path::Path, key: &crate::SppKey, cancel: &AtomicBool, base_for: &dyn Fn(&crate::SppKey) -> Result<crate::Linear, String>) -> Result<crate::Linear, String> {
    let Some([colour, luma]) = key.wavelet else { return base_for(key) };
    let photo = crate::foveon_noise_model::for_photo(path);
    let input = crate::SppKey { wavelet: None, nr: base_nr(photo.map(|p| p.0)), texture: crate::TEXTURE_NEUTRAL, ..key.clone() };
    // ISO 100–200 of a calibrated camera: Sigma's base at its middle steps (the start values) (the stage would only trade its texture for noise
    // that is not there)
    if photo.is_some_and(|(_, iso)| iso <= LOW_ISO) {
        return base_for(&crate::SppKey { wavelet: None, nr: (2, 2), ..key.clone() });
    }
    // ISO 200–400: Sigma's base at its middle steps and only the colour of the stage, growing with the ISO (no jump from
    // ISO 200 to 250, where a base with Sigma's luminance step 0 under a weak stage was noisier than ISO 200; Quattro below
    // ISO 400 has no slider steps of its own either)
    let ramp = photo.map_or(1.0, |(_, iso)| ((iso - LOW_ISO) / LOW_ISO).clamp(0.0, 1.0));
    let input = if ramp < 1.0 { crate::SppKey { nr: (2, 2), ..input } } else { input };
    let mut lin = base_for(&input)?;
    let white = if key.prepared { 65535.0 } else { 32766.0 };
    let family = photo.map(|p| p.0);
    let model = photo.and_then(|(f, iso)| crate::foveon_noise_model::expected(f, iso));
    let mut p = Params::for_strengths(colour, luma, family);
    // the calibration varies by a factor 2–3 between photos of one ISO (exposure, white balance); above ISO 800 the
    // measurement is dominated by noise and more reliable than the cap, so the margin widens with the ISO
    if let Some((_, iso)) = photo {
        p.model_margin *= (iso / 800.0).max(1.0);
    }
    // soft start above LOW_ISO: the shrinkage grows from 0 at ISO 200 to full at ISO 400 (no jump between Sigma's base and
    // the stage); the base is the stage's own already
    if ramp < 1.0 {
        p.lambda_c *= ramp;
        p.lambda_y = 0.0;
    }
    let (w, h) = (lin.width, lin.height);
    let report = denoise(&mut lin.data, w, h, white, &p, model.as_ref(), cancel)?;
    if let Some(out) = test_report_path() {
        write_report(&out, &report, white, photo);
    }
    if let Some(d) = lin.detail.take() {
        lin.detail = Some(std::sync::Arc::new(denoised_detail(&lin.data, w, h, &d)));
    }
    if key.texture != crate::TEXTURE_NEUTRAL {
        crate::foveon_texture::apply(&mut lin.data, w, h, key.texture_gains());
    }
    Ok(lin)
}

/// The detail image of the sharpness slider for the denoised base: Sigma's one ("L", high-pass of the brightness of its
/// own base) carries the noise this stage removed, so moving the slider would bring it back. Same construction
/// (brightness sum minus its 3 × 3 mean, fixed point × 4, limited to the i16 range) on the denoised image; the
/// strength fields stay. Classic's high-pass of its output step is left as it is.
fn denoised_detail(data: &[f32], w: usize, h: usize, old: &crate::sharpness::SharpDetail) -> crate::sharpness::SharpDetail {
    if old.is_classic_high_pass() || old.l.len() != w * h {
        return old.clone();
    }
    let sum: Vec<f32> = data.par_chunks_exact(3).map(|q| q[0].max(0.0) + q[1].max(0.0) + q[2].max(0.0)).collect();
    let mut l = vec![0i16; w * h];
    l.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let mut m = 0f32;
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    m += sum[mirror(y as isize + dy, h) * w + mirror(x as isize + dx, w)];
                }
            }
            *o = (4.0 * (sum[y * w + x] - m / 9.0)).round().clamp(-32768.0, 32767.0) as i16;
        }
    });
    crate::sharpness::SharpDetail { l, base: old.base, scale: old.scale }
}

/// `key` with the extended noise reduction reduced to what acts on this photo: up to [`LOW_ISO`] Sigma's base at its
/// middle steps (no stage), up to `2 × LOW_ISO` the brightness strength 0 (only colour acts there). Keys that give the
/// same base become the same key (one cache entry).
pub fn effective_key(path: &std::path::Path, key: &crate::SppKey) -> crate::SppKey {
    let Some([c, _]) = key.wavelet else { return key.clone() };
    match crate::foveon_noise_model::for_photo(path) {
        Some((_, iso)) if iso <= LOW_ISO => crate::SppKey { wavelet: None, nr: (2, 2), ..key.clone() },
        Some((_, iso)) if iso < 2.0 * LOW_ISO => crate::SppKey { wavelet: Some([c, 0]), ..key.clone() },
        _ => key.clone(),
    }
}

/// Developer tools: `GRAINEO_FW_REPORT=<file.json>` (with a test data folder) writes the measured noise per level.
fn test_report_path() -> Option<String> {
    std::env::var_os("GRAINEO_DATA_DIR")?;
    std::env::var("GRAINEO_FW_REPORT").ok()
}

fn write_report(out: &str, r: &Report, white: f32, photo: Option<(crate::foveon_noise_model::Family, f32)>) {
    let centres: Vec<f32> = (0..BINS).map(|b| bin_centre(b, white)).collect();
    let text = format!(
        "{{\"white\": {white}, \"floor\": {}, \"family\": \"{:?}\", \"iso\": {}, \"centres\": {:?}, \"measured\": {:?}, \"count\": {:?}}}",
        r.floor,
        photo.map(|p| p.0),
        photo.map_or(0.0, |p| p.1),
        centres,
        r.measured.iter().map(|l| l.iter().map(|c| c.to_vec()).collect::<Vec<_>>()).collect::<Vec<_>>(),
        r.count.iter().map(|c| c.to_vec()).collect::<Vec<_>>(),
    );
    let _ = sysdirs::vfs::write(out, text);
}

/// Version of the method in the disk cache key (raise with every change of the result: method, calibration table,
/// [`LOW_ISO`]).
pub const VERSION: u32 = 8;

/// Up to this capture ISO the stage leaves Sigma's base as it is.
pub const LOW_ISO: f32 = 200.0;

/// Sigma's slider steps in a key with the stage on (they have no effect under the stage, so a fixed value keeps one
/// cache entry per photo; see `Settings::spp_key_class`).
pub const BASE_NR_KEY: (i8, i8) = (0, 2);

/// The steps of Sigma's noise reduction under the stage: luminance at Sigma's minimum (0, little smoothing, texture),
/// colour at the middle (2). Not "off" (−1): that base is clipped at 0 (33 % zeros at ISO 6400), every smoothing
/// turns the clipped noise into a green veil. Research: `GRAINEO_FW_BASE_NR=l,c` with a test
/// data folder.
///
/// Quattro: luminance step 1. Its smoothing of the 2× upsampled lower layers keeps the fine texture of the top layer
/// better than the stage can afterwards (dp0 Quattro ISO 1600 with the same stage: σL 1.40 → 1.01, tex1 0.662 → 0.676;
/// step 2: 0.70 / 0.674). Brightness gain on the finest levels after the shrinkage, measured: tex1 +0.003 at +15 % σL.
fn base_nr(family: Option<crate::foveon_noise_model::Family>) -> (i8, i8) {
    if std::env::var_os("GRAINEO_DATA_DIR").is_some() && std::env::var_os("GRAINEO_NO_DISK_CACHE").is_some() {
        if let Some((l, c)) = std::env::var("GRAINEO_FW_BASE_NR").ok().and_then(|v| v.split_once(',').map(|(a, b)| (a.trim().parse().ok(), b.trim().parse().ok()))) {
            if let (Some(l), Some(c)) = (l, c) {
                return (l, c);
            }
        }
    }
    match family {
        Some(f) if f != crate::foveon_noise_model::Family::Merrill => (1, 2),
        _ => (0, 2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opponent_round_trip() {
        let p = [0.3, 0.7, 0.1];
        let q = from_ratio(to_ratio(p, 0.05), 0.05);
        for c in 0..3 {
            assert!((p[c] - q[c]).abs() < 1e-6);
        }
    }

    /// Without shrinkage the decomposition is exact (telescoping sum).
    #[test]
    fn identity_without_shrinkage() {
        let (w, h) = (64, 48);
        let mut data: Vec<f32> = (0..w * h * 3).map(|i| 1000.0 + ((i * 2654435761usize) % 997) as f32).collect();
        let orig = data.clone();
        let p = Params { lambda_c: 0.0, lambda_y: 0.0, y_levels: 0, edge: 3.0, protect: 0.0, speckle: 0.0, restore: 0, colour_edges_from: 0, model_margin: 1.5, destripe: 0.0, post_speckle: 0.0, unclip: false, y0_factor: 1.0 };
        let never = AtomicBool::new(false);
        denoise(&mut data, w, h, 32766.0, &p, None, &never).unwrap();
        let max = data.iter().zip(&orig).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(max < 0.05, "max deviation {max}");
    }

    /// Clipped Gaussian noise around a small mean: the shift brings the local mean back near the true one.
    #[test]
    fn unclip_restores_mean() {
        let (w, h) = (128, 128);
        let mut seed = 7u64;
        let mut rnd = || {
            let mut s = 0f32;
            for _ in 0..12 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s += (seed >> 40) as f32 / (1u64 << 24) as f32;
            }
            s - 6.0
        };
        let mut data: Vec<f32> = (0..w * h * 3).map(|i| if i % 3 == 2 { (20.0 + 100.0 * rnd()).max(0.0) } else { 1000.0 + rnd() }).collect();
        let mean = |d: &[f32]| d.iter().skip(2).step_by(3).sum::<f32>() / (w * h) as f32;
        let before = mean(&data);
        unclip_dark(&mut data, w, h);
        let after = mean(&data);
        assert!(before > 45.0, "clipped mean {before}");
        assert!((after - 20.0).abs() < 8.0, "restored mean {after}");
        assert!((inv_phi(0.975) - 1.959_964).abs() < 1e-4);
    }

    /// Synthetic grey with colour noise: colour noise drops strongly, the mean stays.
    #[test]
    fn removes_colour_noise_keeps_mean() {
        let (w, h) = (256, 256);
        let mut seed = 12345u64;
        let mut rnd = || {
            // sum of uniforms ≈ Gaussian
            let mut s = 0f32;
            for _ in 0..4 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s += ((seed >> 40) as f32 / (1u64 << 24) as f32) - 0.5;
            }
            s * 1.732
        };
        let mut data = Vec::with_capacity(w * h * 3);
        for _ in 0..w * h {
            // noise mostly along green against red+blue, as after Sigma's matrix
            let a = rnd() * 300.0;
            let b = rnd() * 60.0;
            // brightness noise as well (real data always has it; without it the colour protection sees every
            // brightness coefficient as far above its noise)
            let y = rnd() * 80.0;
            data.extend_from_slice(&[6000.0 - 0.5 * a + b + y, 6000.0 + a + y, 6000.0 - 0.5 * a - b + y]);
        }
        let chroma_rms = |d: &[f32]| -> f32 {
            let s: f32 = d.chunks_exact(3).map(|q| {
                let (r, g, b) = (q[0], q[1], q[2]);
                (r - b) * (r - b) / 2.0 + (r + b - 2.0 * g) * (r + b - 2.0 * g) / 6.0
            }).sum();
            (s / (d.len() / 3) as f32).sqrt()
        };
        let before = chroma_rms(&data);
        let mean_before: f32 = data.iter().sum::<f32>() / data.len() as f32;
        let p = Params { restore: 0, ..Params::for_strengths(50, 50, None) };
        denoise(&mut data, w, h, 32766.0, &p, None, &AtomicBool::new(false)).unwrap();
        let after = chroma_rms(&data);
        let mean_after: f32 = data.iter().sum::<f32>() / data.len() as f32;
        assert!(after < 0.2 * before, "colour noise {before} → {after}");
        assert!((mean_after - mean_before).abs() < 0.01 * mean_before);
    }

    /// Saturated coloured glows around bright, almost white cores (a neon sign at night) on a dark, noisy ground: the
    /// hue of each glow must survive the stage. The mean restoration used to spread the colour change of the bright core
    /// over its surroundings in counts and turned a red glow cyan (sd Quattro H, ISO 6400).
    #[test]
    fn keeps_hue_of_saturated_glows() {
        let colours: [[f32; 3]; 6] = [[1.0, 0.04, 0.02], [0.04, 1.0, 0.05], [0.03, 0.06, 1.0], [1.0, 0.03, 1.0], [1.0, 0.9, 0.03], [0.03, 0.9, 1.0]];
        for card in [false, true] {
            for col in colours {
                let (w, h) = (384, 256);
                let mut seed = 99u64;
                let mut rnd = || {
                    let mut s = 0f32;
                    for _ in 0..4 {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        s += ((seed >> 40) as f32 / (1u64 << 24) as f32) - 0.5;
                    }
                    s * 1.732
                };
                let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
                let mut data = Vec::with_capacity(w * h * 3);
                for y in 0..h {
                    for x in 0..w {
                        let (dx, dy) = ((x as f32 - cx) / 90.0, (y as f32 - cy) / 50.0);
                        let r2 = dx * dx + dy * dy;
                        // glow of the colour around a clipped white tube (68 000 counts) with a rim of 1 px whose
                        // brightness is below 0 while its colour is far outside the gamut, as Sigma's matrix leaves it
                        // between a clipped tube and its glow (measured on the sign: Y = −7 000 at u = 500)
                        let glow = 3000.0 * (-r2 * 0.3).exp();
                        // several tubes (the letters of a sign)
                        let (dy, dx) = (((y as isize + 12) % 24 - 12).abs(), (x as isize - cx as isize).abs());
                        let n: f32 = col.iter().sum();
                        for c in 0..3 {
                            let v = if dy < 6 && dx < 60 {
                                68_000.0
                            } else if dy < 7 && dx < 61 {
                                30_000.0 * col[c] - (30_000.0 * n + 3000.0) / (3.0 - n) * (1.0 - col[c])
                            } else {
                                300.0 + glow * col[c]
                            };
                            // noise growing with the signal as at ISO 6400 (photon noise)
                            data.push(v + (1000.0f32 * 1000.0 + 200.0 * v.abs()).sqrt() * rnd());
                        }
                    }
                }
                let orig = data.clone();
                // without the correction of clipped values: it reads the rim's negative channels as clipped noise
                // (a separate model, `unclip_restores_mean`)
                let p = Params { unclip: false, ..Params::for_strengths(50, 20, Some(crate::foveon_noise_model::Family::SdQuattroH)) };
                // the calibrated noise of the camera as in the app (without it the noise measured on the rims rules)
                let model = crate::foveon_noise_model::expected(crate::foveon_noise_model::Family::SdQuattroH, 6400.0);
                let p = Params { model_margin: p.model_margin * 8.0, ..p };
                denoise_on(&mut data, w, h, 65535.0, &p, model.as_ref(), &AtomicBool::new(false), card).unwrap();
                // mean colour of a ring of the glow (outside the tube), as a hue angle in the opponent plane
                let hue = |d: &[f32]| {
                    let (mut a, mut b) = (0f64, 0f64);
                    for y in 0..h {
                        for x in 0..w {
                            let (dx, dy) = ((x as f32 - cx) / 90.0, (y as f32 - cy) / 50.0);
                            let r2 = dx * dx + dy * dy;
                            if (0.8..1.6).contains(&r2) {
                                let q = &d[(y * w + x) * 3..][..3];
                                a += f64::from(q[0] - q[2]);
                                b += f64::from(q[0] + q[2] - 2.0 * q[1]);
                            }
                        }
                    }
                    b.atan2(a * 3f64.sqrt()).to_degrees()
                };
                let (before, after) = (hue(&orig), hue(&data));
                // no channel far above the input: the rim's ratios on a brighter pixel gave 16 × the input's peak
                // (r ≈ 1.3 · 10⁶); left now: the tube's edge pixels next to the rim take up to the gamut bound of its
                // colour (≈ 3.3 ×, clipped white on screen either way)
                let peak = |d: &[f32]| d.iter().fold(0f32, |a, v| a.max(*v));
                assert!(peak(&data) < 4.0 * peak(&orig), "colour {col:?} card {card}: peak {} → {}", peak(&orig), peak(&data));
                let mut diff = (after - before).abs();
                if diff > 180.0 {
                    diff = 360.0 - diff;
                }
                assert!(diff < 5.0, "colour {col:?} card {card}: hue {before:.1}° → {after:.1}°");
            }
        }
    }

    /// Thin bright vertical lines of the scene that end inside a stripe window (the grooves of a white window frame above
    /// a dark roof, SD1 Merrill ISO 800) are not sensor stripes: the dark part of their columns must stay free of
    /// streaks (column means there no further from their neighbours' than without the stage).
    #[test]
    fn no_streaks_below_bright_lines() {
        let (w, h) = (192, 1024);
        let mut seed = 5u64;
        let mut rnd = || {
            let mut s = 0f32;
            for _ in 0..4 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s += ((seed >> 40) as f32 / (1u64 << 24) as f32) - 0.5;
            }
            s * 1.732
        };
        let mut data = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                // white frame in the upper 300 rows with dark grooves every 12 columns, dark roof below
                let v = if y < 300 { if x % 12 < 2 { 9000.0 } else { 26_000.0 } } else { 1500.0 };
                let s = (200.0f32 * 200.0 + 8.0 * v).sqrt();
                for _ in 0..3 {
                    data.push(v + s * rnd());
                }
            }
        }
        // column streak index of the dark rows next to the frame (rows 300–400, reached by the interpolation of the
        // offsets towards the next window centre at 384): largest |column mean − mean of its four neighbours| in counts
        let streak = |d: &[f32]| {
            let m: Vec<f32> = (0..w).map(|x| (300..400).map(|y| d[(y * w + x) * 3] + d[(y * w + x) * 3 + 1] + d[(y * w + x) * 3 + 2]).sum::<f32>() / 300.0).collect();
            (2..w - 2).map(|x| (m[x] - (m[x - 2] + m[x - 1] + m[x + 1] + m[x + 2]) / 4.0).abs()).fold(0f32, f32::max)
        };
        for card in [false, true] {
            let run = |destripe: f32| {
                let mut out = data.clone();
                let p = Params { destripe, ..Params::for_strengths(50, 5, Some(crate::foveon_noise_model::Family::Merrill)) };
                denoise_on(&mut out, w, h, 32766.0, &p, None, &AtomicBool::new(false), card).unwrap();
                streak(&out)
            };
            // against the same stage without the stripe correction (the scene has no sensor stripes; before the fix:
            // 33 without, 1362 with)
            let (without, with) = (run(0.0), run(Params::for_strengths(50, 5, None).destripe));
            assert!(with < 1.5 * without + 2.0, "card {card}: column streaks {without:.1} without the stripe correction, {with:.1} with");
        }
    }
}
