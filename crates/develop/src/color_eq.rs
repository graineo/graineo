//! Colour mixer (HSL) kernel of process 2: hue, saturation and brightness per colour range in darktable UCS, with the
//! corrections smoothed by a guided filter on the chromaticity (no hue jumps between ranges, no noise in the weights).
//!
//! Origin: the "color equalizer" of **darktable** (`src/iop/colorequal.c`, master, commit 974510a7, 2026-11-29),
//! license **GPL-3.0-or-later**, Copyright (C) darktable developers (module by Aurélien Pierre and Martin Bařinka et al.):
//! periodic radial-basis interpolation of the node values over the hue (`_periodic_RBF_interpolate`), saturation
//! weighting (`_init_satweights`), chromaticity prefilter (`_prefilter_chromaticity`), guided filter of the corrections
//! by the UV chromaticity (`_guide_with_chromaticity`), saturation-gradient halo brake and the per-pixel application
//! (`process`).
//! Changes: Rust; graineo's eight ranges and slider meanings: the range values are spread over the hue with the legacy
//! mixer's crossfade between neighbouring range centres (mapped to UCS hues) instead of the periodic RBF over 45° nodes,
//! and hue shift and brightness are damped on muted colours as before (`min(2.5·s, 1)`), so the same slider values act
//! about as strongly as in process 1; fixed defaults for threshold, radii and white; the brightness gain is limited
//! below; works on display-referred linear sRGB in horizontal bands with the slider-independent analysis cached per
//! image (large images analyse and finish each band in one go); gamut mapping and conversion back go through a table
//! over hue, saturation and brightness (square-root axes, exact math outside it), the per-pixel conversions use
//! branch-free approximations of pow, atan2 and sin/cos that the compiler vectorises; no GUI, no mask views.
//! Process 3 (1.8.1) has no hard thresholds: the guided-filter slopes have no determinant limit (darktable's),
//! the hue tables fade in on nearly neutral pixels, and the change is added to the input (`in + T(new) − T(old)`)
//! instead of replacing it by the gamut-mapped conversion; one code more in the input moves the output by a few codes,
//! and graphics card and processor agree to a code. Process 2 keeps the thresholds (old edits render as before).

use rayon::prelude::*;

use crate::ucs;

const NODES: usize = 8;
const SAT_EFFECT: f32 = 2.0;
const BRIGHT_EFFECT: f32 = 8.0;
/// Slider ±1 → hue shift in degrees (as the legacy mixer at full strength).
const HUE_DEGREES: f32 = 30.0;
/// Slider ±1 → brightness node 1 ± this (fitted so the new mixer matches the legacy one on mid-saturated colours,
/// see `tests::strength_matches_legacy`).
const BRIGHT_NODE: f32 = 0.075;
/// Slider ±1 → saturation node 1 ± this (same fit).
const SAT_NODE: f32 = 0.63;
/// Lower limit of the brightness gain (the legacy mixer reaches 0.4 at −1).
const MIN_BRIGHTNESS: f32 = 0.35;
/// Bands per worker thread (several, so the threads stay busy until the end) and the smallest band height.
const BANDS_PER_THREAD: usize = 2;
const MIN_BAND: usize = 32;
/// Gaussians narrower than this (pixels) give the neighbours less than 0.4 % weight: the filters are skipped.
pub(crate) const FILTER_MIN_SIGMA: f32 = 0.3;

/// Hue tables built from the eight slider triples.
pub struct ColorEq {
    pub(crate) hue: [f32; ucs::LUT_ELEM],
    pub(crate) sat: [f32; ucs::LUT_ELEM],
    pub(crate) bright: [f32; ucs::LUT_ELEM],
    pub(crate) max_brightness: f32,
    /// Continuous weighting (process 3, [`crate::process::smooth_mixer`]): no hard thresholds, the change is applied as
    /// a difference to the input (see [`finish_band`]); off for process 2, which stays bit for bit as it was.
    pub(crate) steady: bool,
}

fn node_positions() -> &'static [f32; NODES] {
    static P: std::sync::OnceLock<[f32; NODES]> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let lw = ucs::y_to_l_star(1.0);
        crate::look::HSL_CENTERS.map(|h| {
            let c = hsv(h);
            ucs::srgb_to_jch(c, lw)[2]
        })
    })
}

/// Fully saturated sRGB colour of an HSV hue (degrees), linear.
fn hsv(h: f32) -> [f32; 3] {
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = 1.0 - (hp % 2.0 - 1.0).abs();
    let e = match hp as u32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    };
    e.map(graineo_color::srgb_decode)
}

/// HSV hue (degrees) of the colours at each UCS hue step of a table: the eight colour ranges keep exactly the extent
/// they have in the legacy mixer (linear crossfade between neighbouring range centres), only measured in UCS.
fn hsv_hue_of_ucs() -> &'static [f32; ucs::LUT_ELEM] {
    static T: std::sync::OnceLock<[f32; ucs::LUT_ELEM]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let lw = ucs::y_to_l_star(1.0);
        // mid-saturated colours around the HSV circle, as UCS hue → HSV hue pairs sorted by UCS hue
        let mut pairs: Vec<(f32, f32)> = (0..3600)
            .map(|i| {
                let h = i as f32 / 10.0;
                let c = hsv(h).map(|v| 0.25 + 0.5 * v);
                (ucs::srgb_to_jch(c, lw)[2], h)
            })
            .collect();
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        std::array::from_fn(|i| {
            let u = (i as f32 * 360.0 / ucs::LUT_ELEM as f32).to_radians() - std::f32::consts::PI;
            let j = pairs.partition_point(|p| p.0 < u);
            let (a, b) = (pairs[(j + pairs.len() - 1) % pairs.len()], pairs[j % pairs.len()]);
            let span = ucs::delta_h(b.0, a.0);
            let t = if span.abs() > 1e-6 { (ucs::delta_h(u, a.0) / span).clamp(0.0, 1.0) } else { 0.0 };
            let dh = (b.1 - a.1 + 540.0).rem_euclid(360.0) - 180.0;
            (a.1 + t * dh).rem_euclid(360.0)
        })
    })
}

/// Table over the UCS hue of the eight range values with a width per range (1.8): with all widths neutral and linear weights exactly
/// [`ranges`]; with `smooth` the soft weights of process 3; otherwise the deviations from `neutral` (0 for the hue, 1 for the gains) weighted by
/// [`crate::look::hsl_weights_width`] (overlapping ranges add up, gaps stay neutral).
fn ranges_width(values: [f32; NODES], neutral: f32, width: &[f32; NODES], smooth: bool) -> [f32; ucs::LUT_ELEM] {
    if crate::look::hsl_widths_neutral(width) && !smooth {
        return ranges(values);
    }
    let hh = hsv_hue_of_ucs();
    std::array::from_fn(|i| {
        let w = crate::look::mixer_weights(hh[i], width, smooth);
        neutral + (0..NODES).map(|k| w[k] * (values[k] - neutral)).sum::<f32>()
    })
}

/// Table over the UCS hue of the eight range values, weighted as the legacy mixer weights its ranges.
fn ranges(values: [f32; NODES]) -> [f32; ucs::LUT_ELEM] {
    let hh = hsv_hue_of_ucs();
    std::array::from_fn(|i| {
        let w = crate::look::hsl_weights(hh[i]);
        (0..NODES).map(|k| w[k] * values[k]).sum()
    })
}

/// Periodic RBF interpolation of node values over the hue circle into a table over [−π, π) (darktable's scheme; kept
/// for comparison, the mixer uses [`ranges`]).
#[allow(dead_code)]
fn rbf(values: [f32; NODES], smoothing: f32, clip: bool) -> [f32; ucs::LUT_ELEM] {
    let pos = node_positions();
    let m = (3.0 * smoothing.sqrt()).ceil() as usize;
    let coeff = |l: usize| (-((l * l) as f32) / smoothing).exp();
    let kernel = |d: f32| (0..m).map(|l| coeff(l) * (l as f32 * d.abs()).cos()).sum::<f32>().exp();
    // A x = values (Gaussian elimination with partial pivoting, f64)
    let mut a = [[0f64; NODES + 1]; NODES];
    for i in 0..NODES {
        for j in 0..NODES {
            a[i][j] = kernel(pos[i] - pos[j]) as f64;
        }
        a[i][NODES] = values[i] as f64;
    }
    for c in 0..NODES {
        let p = (c..NODES).max_by(|&x, &y| a[x][c].abs().total_cmp(&a[y][c].abs())).unwrap_or(c);
        a.swap(c, p);
        let d = a[c][c];
        if d.abs() < 1e-12 {
            continue;
        }
        for r in 0..NODES {
            if r != c {
                let f = a[r][c] / d;
                for k in c..=NODES {
                    a[r][k] -= f * a[c][k];
                }
            }
        }
    }
    let lambda: [f32; NODES] = std::array::from_fn(|i| if a[i][i].abs() < 1e-12 { 0.0 } else { (a[i][NODES] / a[i][i]) as f32 });
    std::array::from_fn(|i| {
        let hue = (i as f32 * 360.0 / ucs::LUT_ELEM as f32).to_radians() - std::f32::consts::PI;
        let v: f32 = (0..NODES).map(|k| lambda[k] * kernel(hue - pos[k])).sum();
        if clip {
            v.max(0.0)
        } else {
            v
        }
    })
}

impl ColorEq {
    /// Tables for the colour mixer values `hsl` ([hue, saturation, luminance] −1 … +1 per range); `None` when neutral.
    pub fn new(hsl: &[[f32; 3]; 8], width: &[f32; 8], smooth: bool) -> Option<Self> {
        if hsl.iter().flatten().all(|v| *v == 0.0) {
            return None;
        }
        // hue: the shift the legacy mixer gives the range's own colour (HSV degrees), measured as a UCS hue angle, so
        // the same slider value turns the range colour to the same new colour
        let lw = ucs::y_to_l_star(1.0);
        let hue: [f32; NODES] = std::array::from_fn(|i| {
            let c = crate::look::HSL_CENTERS[i];
            let to = ucs::srgb_to_jch(hsv(c + hsl[i][0].clamp(-1.0, 1.0) * HUE_DEGREES), lw)[2];
            ucs::delta_h(to, ucs::srgb_to_jch(hsv(c), lw)[2])
        });
        let sat = hsl.map(|v| 1.0 + v[1].clamp(-1.0, 1.0) * SAT_NODE);
        let bright = hsl.map(|v| 1.0 + v[2].clamp(-1.0, 1.0) * BRIGHT_NODE);
        let (hue, sat_t, bright_t) = (ranges_width(hue, 0.0, width, smooth), ranges_width(sat, 1.0, width, smooth), ranges_width(bright, 1.0, width, smooth));
        // overlapping wide ranges can add up beyond a single range's gain
        let max_brightness = if crate::look::hsl_widths_neutral(width) && !smooth { bright.iter().fold(1.0f32, |a, b| a.max(*b)) } else { bright_t.iter().fold(1.0f32, |a, b| a.max(*b)) };
        Some(Self { hue, sat: sat_t, bright: bright_t, max_brightness, steady: smooth })
    }
}

#[inline]
fn satweight(s: f32) -> f32 {
    // darktable: logistic with factor −60 over 0.5·sat (contrast 0)
    1.0 / (1.0 + ucs::fexp(-30.0 * s.clamp(-1.0, 1.0)))
}

/// [`ucs::fpow`] without the early return (the same value for `x > 0`, 0 otherwise), so loops over it vectorise.
#[inline(always)]
fn pow_v(x: f32, y: f32) -> f32 {
    let r = ucs::fexp2(ucs::flog2(x.max(f32::MIN_POSITIVE)) * y);
    if x > 0.0 {
        r
    } else {
        0.0
    }
}

use ucs::{L_STAR_RANGE, L_STAR_UPPER_LIMIT};

/// Forward conversion of one linear sRGB pixel: UCS chromaticity (u, v) and L*, as `ucs::srgb_to_jch` computes them.
#[inline(always)]
fn forward_px(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let m = &ucs::SRGB_TO_XYZ;
    let (x, y, z) = (m[0][0] * r + m[0][1] * g + m[0][2] * b, m[1][0] * r + m[1][1] * g + m[1][2] * b, m[2][0] * r + m[2][1] * g + m[2][2] * b);
    let sum = x + y + z;
    let pos = sum > 0.0;
    let (cx, cy) = if pos { (x / sum, y / sum) } else { (0.31271, 0.32902) };
    let ud = -0.783941002840055 * cx + 0.277512987809202 * cy + 0.153836578598858;
    let vd = 0.745273540913283 * cx - 0.205375866083878 * cy - 0.165478376301988;
    let dd = 0.318707282433486 * cx + 2.16743692732158 * cy + 0.291320554395942;
    let div = if dd >= 0.0 { dd.max(f32::MIN_POSITIVE) } else { dd.min(-f32::MIN_POSITIVE) };
    let (u, v) = (ud / div, vd / div);
    let us = 1.39656225667 * u / (u.abs() + 1.49217352929);
    let vs = 1.4513954287 * v / (v.abs() + 1.52488637914);
    let yh = pow_v(y.max(0.0), 0.631651345306265);
    let l = L_STAR_RANGE * yh / (yh + 1.12426773749357);
    (-1.124983854323892 * us - 0.980483721769325 * vs, 1.86323315098672 * us + 1.971853092390862 * vs, l)
}

/// L*, UV → HSB (`ucs::jch_to_hsb(ucs::luv_to_jch(..))`).
#[inline(always)]
fn hsb_px(l: f32, u: f32, v: f32, lw: f32) -> (f32, f32, f32) {
    let m2 = u * u + v * v;
    let j = l / lw;
    let c = 15.932993652962535 * pow_v(l.max(0.0), 0.6523997524738018) * pow_v(m2, 0.6007557017508491) / lw;
    let b = j * (pow_v(c.max(0.0), 1.33654221029386) + 1.0);
    (ucs::fatan2(v, u), if b > 0.0 { c / b } else { 0.0 }, b)
}

/// Gamut mapping and back conversion of one HSB pixel to linear sRGB (`ucs::gamut_map_hsb` + `ucs::jch_to_srgb` of
/// `ucs::hsb_to_jch`); `m2max` = the gamut table at the hue (looked up beforehand), `lk` = log2(K / l_white) of
/// the caller. The powers share their logarithms (6 log2, 7 exp2 instead of 8 + 8).
#[inline(always)]
fn back_px(h: f32, s: f32, b: f32, m2max: f32, lw: f32, lk: f32) -> [f32; 3] {
    const E_C: f32 = 1.33654221029386;
    const E_L: f32 = 0.6523997524738018;
    const E_M: f32 = 0.6007557017508491;
    const E_R: f32 = 0.8322850678616855;
    const TINY: f32 = f32::MIN_POSITIVE;
    // boundary saturation at the lightness and hue of the pixel
    let c = s * b;
    let lc = ucs::flog2(c.max(TINY));
    let j = b / (if c > 0.0 { ucs::fexp2(E_C * lc) } else { 0.0 } + 1.0);
    let jl = j * lw;
    // log2 of the boundary chroma K·(j·lw)^E_L·m2max^E_M / lw
    let lmc = lk + E_L * ucs::flog2(jl.max(TINY)) + E_M * ucs::flog2(m2max.max(TINY));
    let ok = jl > 0.0 && m2max > 0.0;
    let max_c = if ok { ucs::fexp2(lmc) } else { 0.0 };
    let bb = j * (if ok { ucs::fexp2(E_C * lmc) } else { 0.0 } + 1.0);
    let bs = if bb > 0.0 { max_c / bb } else { 0.0 };
    // soft clip of the saturation above 0.8 of the boundary
    let soft = 0.8 * bs;
    let norm = bs - soft;
    let clipped = soft + (1.0 - ucs::fexp(-(s - soft) / norm.max(TINY))) * norm;
    let s = if s > soft && norm > 0.0 { clipped } else { s };
    // HSB → JCH → xyY
    let c = s * b;
    let lc = ucs::flog2(c.max(TINY));
    let j = b / (if c > 0.0 { ucs::fexp2(E_C * lc) } else { 0.0 } + 1.0);
    let l_star = (j * lw).clamp(0.0, L_STAR_UPPER_LIMIT);
    // colourfulness (c·lw / (K·l_star^E_L))^E_R
    let m = if l_star != 0.0 && c > 0.0 { ucs::fexp2(E_R * (lc - lk - E_L * ucs::flog2(l_star.max(TINY)))) } else { 0.0 };
    let (sn, cs) = ucs::fsincos(h);
    let (up, vp) = (m * cs, m * sn);
    let us = -5.037522385190711 * up - 2.504856328185843 * vp;
    let vs = 4.760029407436461 * up + 2.874012963239247 * vp;
    let u = -1.49217352929 * us / (us.abs() - 1.39656225667);
    let v = -1.52488637914 * vs / (vs.abs() - 1.4513954287);
    let xd = 0.167171472114775 * u + 0.141299802443708 * v - 0.00801531300850582;
    let yd = -0.150959086409163 * u - 0.155185060382272 * v - 0.00843312433578007;
    let dd = 0.940254742367256 * u + v - 0.0256325967652889;
    let div = if dd >= 0.0 { dd.max(TINY) } else { dd.min(-TINY) };
    let (x, y) = (xd / div, yd / div);
    let q = 1.12426773749357 * l_star / (L_STAR_RANGE - l_star);
    let yy = if q > 0.0 { ucs::fexp2(1.5831518565279648 * ucs::flog2(q)) } else { 0.0 };
    let yd = y.max(1e-12);
    let xyz = [x * yy / yd, yy, (1.0 - x - y) * yy / yd];
    ucs::mulv(&ucs::XYZ_TO_SRGB, xyz)
}

/// Gaussian blur (separable, truncated at 3σ, edges clamped) of an interleaved buffer with `ch` channels. Symmetric
/// taps as whole-row multiply-adds (vectorised); the horizontal pass writes into a scratch buffer, the vertical one
/// reads it back, so no copy of the image is needed.
fn gauss(buf: &mut [f32], w: usize, h: usize, ch: usize, sigma: f32) {
    let Some(k) = gauss_taps(sigma) else { return };
    if w == 0 || h == 0 {
        return;
    }
    let r = k.len() - 1;
    let stride = w * ch;
    let mut tmp = vec![0f32; h * stride];
    // horizontal: one padded row at a time
    let mut row = vec![0f32; (w + 2 * r) * ch];
    for (line, out) in buf.chunks_exact(stride).zip(tmp.chunks_exact_mut(stride)) {
        row[r * ch..r * ch + stride].copy_from_slice(line);
        for x in 0..r {
            for c in 0..ch {
                row[x * ch + c] = line[c];
                row[(r + w + x) * ch + c] = line[(w - 1) * ch + c];
            }
        }
        let c = &row[r * ch..r * ch + stride];
        for (o, v) in out.iter_mut().zip(c) {
            *o = k[0] * v;
        }
        for (j, &kv) in k.iter().enumerate().skip(1) {
            let (a, b) = (&row[(r - j) * ch..(r - j) * ch + stride], &row[(r + j) * ch..(r + j) * ch + stride]);
            for ((o, x), y) in out.iter_mut().zip(a).zip(b) {
                *o += kv * (x + y);
            }
        }
    }
    // vertical
    let line = |y: isize| &tmp[(y.clamp(0, h as isize - 1) as usize) * stride..][..stride];
    for (y, out) in buf.chunks_exact_mut(stride).enumerate() {
        let y = y as isize;
        for (o, v) in out.iter_mut().zip(line(y)) {
            *o = k[0] * v;
        }
        for (j, &kv) in k.iter().enumerate().skip(1) {
            for ((o, a), b) in out.iter_mut().zip(line(y - j as isize)).zip(line(y + j as isize)) {
                *o += kv * (a + b);
            }
        }
    }
}

/// Taps of [`gauss`]: the centre weight, then the weight at distance 1, 2 … (normalised); `None` below 0.1 px, where
/// the neighbours' weight (e^−50) is lost in the rounding and the blur would not change a value.
pub(crate) fn gauss_taps(sigma: f32) -> Option<Vec<f32>> {
    if sigma < 0.1 {
        return None;
    }
    let r = (3.0 * sigma).ceil().max(1.0) as usize;
    let k: Vec<f32> = (0..=2 * r).map(|i| (-((i as f32 - r as f32).powi(2)) / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = k.iter().sum();
    // k[0] = centre, k[j] = weight at distance j
    Some(k[r..].iter().map(|v| v / sum).collect())
}

/// Determinant below which the guided filter falls back to the local mean (slopes 0; darktable's `4·FLT_EPSILON`).
const DET_MIN: f32 = 4.0 * f32::EPSILON;

/// Inverse of a 2×2 covariance plus `eps`, times the 2-vector pairs → the guided-filter slopes.
///
/// Process 2 switches the slopes off below [`DET_MIN`] (darktable's limit): a chromaticity variance of about 7e-4
/// decides between "local mean" and "nearly the pixel itself", and one code in the input (or the rounding of the
/// graphics card) can flip it. With `steady` (process 3) there is no limit: the determinant of a covariance plus `eps`
/// is at least `eps²` (kept so against rounding), so the slopes always follow the regression continuously.
#[inline]
fn slopes(cov: &[f32], eps: f32, c0: [f32; 2], c1: [f32; 2], steady: bool) -> [f32; 4] {
    let s = [cov[0] + eps, cov[1], cov[1], cov[2] + eps];
    let det = s[0] * s[3] - s[1] * s[2];
    let det = if steady {
        det.max(eps * eps)
    } else if det.abs() <= DET_MIN {
        return [0.0; 4];
    } else {
        det
    };
    let inv = [s[3] / det, -s[1] / det, -s[2] / det, s[0] / det];
    [c0[0] * inv[0] + c0[1] * inv[1], c0[0] * inv[2] + c0[1] * inv[3], c1[0] * inv[0] + c1[1] * inv[1], c1[0] * inv[2] + c1[1] * inv[3]]
}

/// Gate of the hue tables on nearly neutral pixels (hue undefined): process 2 uses the tables above `hs·hb = 1e-6`
/// and nothing below; process 3 fades them in over `1e-6 … 2e-6`.
#[inline]
fn neutral_gate(hs_hb: f32, steady: bool) -> f32 {
    if steady {
        (hs_hb * 1e6 - 1.0).clamp(0.0, 1.0)
    } else if hs_hb > 1e-6 {
        1.0
    } else {
        0.0
    }
}

/// Blurred mean and covariance (UU, UV, VV) of the UV guide.
fn covariance(uv: &[f32], w: usize, h: usize, sigma: f32) -> (Vec<f32>, Vec<f32>) {
    let mut mean = uv.to_vec();
    let mut cov: Vec<f32> = uv.chunks_exact(2).flat_map(|p| [p[0] * p[0], p[0] * p[1], p[1] * p[1]]).collect();
    gauss(&mut mean, w, h, 2, sigma);
    gauss(&mut cov, w, h, 3, sigma);
    for (c, m) in cov.chunks_exact_mut(3).zip(mean.chunks_exact(2)) {
        c[0] -= m[0] * m[0];
        c[1] -= m[0] * m[1];
        c[2] -= m[1] * m[1];
    }
    (mean, cov)
}

/// Filter radii of the module (darktable defaults: chroma size 1.5, effect size 1) at `roi_scale`.
pub(crate) struct Radii {
    pub hue: f32,
    pub par: f32,
    pub sat: f32,
    pub scharr: f32,
}

impl Radii {
    pub(crate) fn at(roi_scale: f32) -> Self {
        Self { hue: (0.5 * 1.5 * roi_scale).max(0.2), par: (0.5 * roi_scale).max(0.2), sat: roi_scale.max(0.5), scharr: roi_scale.max(0.5) }
    }
    /// Rows of overlap a band needs so its core rows equal a whole-image computation.
    pub(crate) fn margin(&self) -> usize {
        let r = |s: f32| (3.0 * s).ceil() as usize;
        r(self.sat) + 2 * r(self.hue) + 1 + r(self.scharr).max(2 * r(self.par)) + 2 * r(self.par) + 2
    }
}

/// Reach (full image pixels) of the colour mixer at full resolution: the overlap a band needs ([`Radii::margin`]).
pub fn reach() -> usize {
    Radii::at(1.0).margin()
}

/// darktable default saturation threshold (0.1) as the shift of the logistic weight.
pub(crate) fn sat_shift() -> f32 {
    -0.015 + 0.3 * (5.0f32 * 0.1).powi(2)
}

/// Everything of one band that does not depend on the slider values (cached per image while a slider is dragged).
struct BandAnalysis {
    w: usize,
    h: usize,
    /// rows of the band that are written (relative)
    core: (usize, usize),
    /// hue, saturation, brightness (darktable UCS) of the prefiltered pixels
    hh: Vec<f32>,
    hs: Vec<f32>,
    hb: Vec<f32>,
    /// prefiltered UV chromaticity
    uv: Vec<f32>,
    sat: Vec<f32>,
    /// legacy mixer strength `min(2.5·s, 1)` of the encoded HSV saturation: hue shift and brightness act less on muted
    /// colours (as the same sliders did before)
    strength: Vec<f32>,
    /// blurred squared saturation gradient (without the slider-dependent amplitude)
    grad: Vec<f32>,
    mean: Vec<f32>,
    cov: Vec<f32>,
}

fn analyse_band(src: &[f32], w: usize, h: usize, roi_scale: f32, core: (usize, usize), steady: bool) -> BandAnalysis {
    let n = w * h;
    let white = ucs::y_to_l_star(1.0);
    let rad = Radii::at(roi_scale);
    let shift = sat_shift();
    let mut uv = vec![0f32; 2 * n];
    let mut lstar = vec![0f32; n];
    let mut sat = vec![0f32; n];
    let mut strength = vec![0f32; n];
    // decoding goes through a table (gathers); the rest of the conversion runs as a separate, vectorised loop
    let (mut lr, mut lg, mut lb) = (vec![0f32; n], vec![0f32; n], vec![0f32; n]);
    for (k, e) in src[..3 * n].chunks_exact(3).enumerate() {
        lr[k] = ucs::decode(e[0]);
        lg[k] = ucs::decode(e[1]);
        lb[k] = ucs::decode(e[2]);
        let (emx, emn) = (e[0].max(e[1]).max(e[2]), e[0].min(e[1]).min(e[2]));
        strength[k] = if emx > 1e-6 { (2.5 * (emx - emn) / emx).min(1.0) } else { 0.0 };
    }
    {
        let (lr, lg, lb, uv, lstar, sat) = (&lr[..n], &lg[..n], &lb[..n], &mut uv[..2 * n], &mut lstar[..n], &mut sat[..n]);
        for k in 0..n {
            let (r, g, b) = (lr[k], lg[k], lb[k]);
            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
            sat[k] = if mx > 1e-6 && mx - mn > 1e-6 { (mx - mn) / mx } else { 0.0 };
            let (u, v, l) = forward_px(r, g, b);
            uv[2 * k] = u;
            uv[2 * k + 1] = v;
            lstar[k] = l;
        }
    }
    gauss(&mut sat, w, h, 1, rad.sat);
    gauss(&mut strength, w, h, 1, rad.sat);
    // chromaticity prefilter (guide = UV itself); a no-op below FILTER_MIN_SIGMA
    if rad.hue > FILTER_MIN_SIGMA {
        let (mean, cov) = covariance(&uv, w, h, rad.hue);
        let mut a = vec![0f32; 4 * n];
        let mut b = vec![0f32; 2 * n];
        for k in 0..n {
            let c = &cov[3 * k..3 * k + 3];
            let s = slopes(c, 1e-5, [c[0], c[1]], [c[1], c[2]], steady);
            a[4 * k..4 * k + 4].copy_from_slice(&s);
            b[2 * k] = mean[2 * k] - s[0] * mean[2 * k] - s[1] * mean[2 * k + 1];
            b[2 * k + 1] = mean[2 * k + 1] - s[2] * mean[2 * k] - s[3] * mean[2 * k + 1];
        }
        gauss(&mut a, w, h, 4, rad.hue);
        gauss(&mut b, w, h, 2, rad.hue);
        for k in 0..n {
            let (u, v) = (uv[2 * k], uv[2 * k + 1]);
            let cu = a[4 * k] * u + a[4 * k + 1] * v + b[2 * k];
            let cv = a[4 * k + 2] * u + a[4 * k + 3] * v + b[2 * k + 1];
            let wgt = satweight(sat[k] - shift);
            uv[2 * k] = u + wgt * (cu - u);
            uv[2 * k + 1] = v + wgt * (cv - v);
        }
    }
    let (mut hh, mut hs, mut hb) = (vec![0f32; n], vec![0f32; n], vec![0f32; n]);
    {
        let (lstar, uv, hh, hs, hb) = (&lstar[..n], &uv[..2 * n], &mut hh[..n], &mut hs[..n], &mut hb[..n]);
        for k in 0..n {
            let (a, b, c) = hsb_px(lstar[k], uv[2 * k], uv[2 * k + 1], white);
            hh[k] = a;
            hs[k] = b;
            hb[k] = c;
        }
    }
    let mut grad = vec![0f32; n];
    if w >= 3 && h >= 3 {
        for y in 0..h {
            let vy = y.clamp(1, h - 2);
            let (r0, r1, r2) = (&sat[(vy - 1) * w..vy * w], &sat[vy * w..(vy + 1) * w], &sat[(vy + 1) * w..(vy + 2) * w]);
            for x in 0..w {
                let vx = x.clamp(1, w - 2);
                let (c47, c162) = (47.0 / 255.0, 162.0 / 255.0);
                let gx = c47 * (r0[vx - 1] - r0[vx + 1] + r2[vx - 1] - r2[vx + 1]) + c162 * (r1[vx - 1] - r1[vx + 1]);
                let gy = c47 * (r0[vx - 1] - r2[vx - 1] + r0[vx + 1] - r2[vx + 1]) + c162 * (r0[vx] - r2[vx]);
                grad[y * w + x] = ((gx * gx + gy * gy).sqrt() - 0.02).max(0.0).powi(2);
            }
        }
    }
    gauss(&mut grad, w, h, 1, rad.scharr);
    let (mean, cov) = if rad.par > FILTER_MIN_SIGMA { covariance(&uv, w, h, rad.par) } else { (Vec::new(), Vec::new()) };
    BandAnalysis { w, h, core, hh, hs, hb, uv, sat, strength, grad, mean, cov }
}

/// The slider-dependent part of one band: corrections, their guided filter, application and conversion back.
/// `out` holds the band's core rows of the input on entry and the result on return.
fn finish_band(eq: &ColorEq, an: &BandAnalysis, roi_scale: f32, out: &mut [f32]) {
    let (w, h, n) = (an.w, an.h, an.w * an.h);
    let white = ucs::y_to_l_star(1.0);
    let lut = ucs::srgb_gamut_lut();
    let rad = Radii::at(roi_scale);
    let shift = sat_shift();
    let bright_shift = shift + 0.01 * eq.max_brightness;
    let gradient_amp = 4.0 * eq.max_brightness.sqrt() * roi_scale * roi_scale;
    let uv = &an.uv;
    let (hh, hs, hb) = (&an.hh, &an.hs, &an.hb);
    let mut hue_c = vec![0f32; n];
    // process 3 filters the saturation gain minus one (0 where nothing changes): the guided filter is affine, so the
    // result is the same, but its cross covariance no longer cancels two products of about 1 (f32 rounding that the
    // filter's 1/eps amplified into differences between processor and graphics card)
    let gain_offset = if eq.steady { 1.0 } else { 0.0 };
    let mut corr_s = vec![1.0 - gain_offset; n];
    let mut b_s = vec![0f32; n];
    for k in 0..n {
        let gate = neutral_gate(hs[k] * hb[k], eq.steady);
        if gate > 0.0 {
            // the three tables at the same hue (as `ucs::lookup`)
            let x = ucs::LUT_ELEM as f32 * (hh[k] + std::f32::consts::PI) / (2.0 * std::f32::consts::PI);
            let xp = x.floor();
            let i = (xp as i64).rem_euclid(ucs::LUT_ELEM as i64) as usize;
            let j = (xp as i64 + 1).rem_euclid(ucs::LUT_ELEM as i64) as usize;
            let f = x - xp;
            let at = |t: &[f32; ucs::LUT_ELEM]| t[i] + f * (t[j] - t[i]);
            if eq.steady {
                hue_c[k] = gate * at(&eq.hue) * an.strength[k];
                corr_s[k] = gate * (at(&eq.sat) - 1.0);
                b_s[k] = gate * (at(&eq.bright) - 1.0) * an.strength[k];
            } else {
                hue_c[k] = at(&eq.hue) * an.strength[k];
                corr_s[k] = at(&eq.sat);
                // brightness as the legacy mixer weights it (by its strength, not again by the UCS saturation)
                b_s[k] = (at(&eq.bright) - 1.0) * an.strength[k];
            }
        }
    }
    // guided filter of the corrections by the chromaticity; below FILTER_MIN_SIGMA (downscaled previews) the kernel
    // has no weight beyond the pixel itself, so it is left out (same result, a fraction of the time)
    let (fs, fb) = if rad.par > FILTER_MIN_SIGMA {
        let mut xc: Vec<f32> = (0..n).flat_map(|k| [uv[2 * k] * corr_s[k], uv[2 * k + 1] * corr_s[k], uv[2 * k] * b_s[k], uv[2 * k + 1] * b_s[k]]).collect();
        gauss(&mut corr_s, w, h, 1, rad.par);
        gauss(&mut b_s, w, h, 1, 0.1 * rad.par);
        gauss(&mut xc, w, h, 4, rad.par);
        let mut a = vec![0f32; 4 * n];
        let mut b = vec![0f32; 2 * n];
        for k in 0..n {
            let (mu, mv) = (an.mean[2 * k], an.mean[2 * k + 1]);
            let c0 = [xc[4 * k] - mu * corr_s[k], xc[4 * k + 1] - mv * corr_s[k]];
            let c1 = [xc[4 * k + 2] - mu * b_s[k], xc[4 * k + 3] - mv * b_s[k]];
            let s = slopes(&an.cov[3 * k..3 * k + 3], 1e-6, c0, c1, eq.steady);
            a[4 * k..4 * k + 4].copy_from_slice(&s);
            b[2 * k] = corr_s[k] - s[0] * mu - s[1] * mv;
            b[2 * k + 1] = b_s[k] - s[2] * mu - s[3] * mv;
        }
        gauss(&mut a, w, h, 4, rad.par);
        gauss(&mut b, w, h, 2, rad.par);
        let fs = (0..n).map(|k| a[4 * k] * uv[2 * k] + a[4 * k + 1] * uv[2 * k + 1] + b[2 * k]).collect::<Vec<f32>>();
        let fb = (0..n).map(|k| a[4 * k + 2] * uv[2 * k] + a[4 * k + 3] * uv[2 * k + 1] + b[2 * k + 1]).collect::<Vec<f32>>();
        (fs, fb)
    } else {
        (corr_s, b_s)
    };
    let (c0, c1) = an.core;
    let lk = (15.932993652962535f32 / white).log2();
    let table = back_table();
    // per row: the new HSB of the pixels that change (scalar part with the table look-ups), then gamut mapping and the
    // conversion back as a separate loop without look-ups or branches (vectorised), then encoding
    let mut ph = vec![0f32; w];
    let mut ps = vec![0f32; w];
    let mut pb = vec![0f32; w];
    let mut pm = vec![0f32; w];
    let mut idx = vec![0usize; w];
    let mut keep_row = vec![false; w];
    let mut ph_row = vec![0f32; w];
    let mut ps_row = vec![0f32; w];
    let mut pb_row = vec![0f32; w];
    let mut rgb = vec![[0f32; 3]; w];
    for y in c0..c1 {
        let row = y * w;
        let out_row = &mut out[(y - c0) * w * 3..(y - c0 + 1) * w * 3];
        // new HSB and table coordinates of the whole row (vectorised)
        {
            let (fs, fb, sat, grad, hue, h0, s0, b0) = (&fs[row..row + w], &fb[row..row + w], &an.sat[row..row + w], &an.grad[row..row + w], &hue_c[row..row + w], &hh[row..row + w], &hs[row..row + w], &hb[row..row + w]);
            let (keep, ph, ps, pb) = (&mut keep_row[..w], &mut ph_row[..w], &mut ps_row[..w], &mut pb_row[..w]);
            for x in 0..w {
                let cs = 1.0 + (fs[x] + gain_offset - 1.0) * satweight(sat[x] - shift);
                let cb = fb[x] * (1.0 - (gradient_amp * grad[x]).clamp(0.0, 1.0)) * satweight(sat[x] - bright_shift);
                // nothing to change (neutral tones, untouched ranges): the input stays as it was
                keep[x] = hue[x].abs() < 1e-6 && (cs - 1.0).abs() < 1e-6 && cb.abs() < 1e-7;
                ph[x] = h0[x] + hue[x];
                ps[x] = (s0[x] * (1.0 + SAT_EFFECT * (cs - 1.0))).max(0.0);
                // brightness gain: darktable's linear form, limited below (strongly saturated colours would turn black)
                pb[x] = (b0[x] * (1.0 + BRIGHT_EFFECT * cb).max(MIN_BRIGHTNESS)).max(0.0);
            }
        }
        if eq.steady {
            steady_row(table, lut, white, lk, out_row, &keep_row[..w], (&ph_row[..w], &ps_row[..w], &pb_row[..w]), (&hh[row..row + w], &hs[row..row + w], &hb[row..row + w]));
            continue;
        }
        let mut n = 0;
        for x in 0..w {
            if keep_row[x] {
                // the input as it was
                continue;
            }
            if let Some(v) = back_lookup(table, ph_row[x], ps_row[x], pb_row[x]) {
                out_row[x * 3..x * 3 + 3].copy_from_slice(&v);
                continue;
            }
            idx[n] = x;
            ph[n] = ph_row[x];
            ps[n] = ps_row[x];
            pb[n] = pb_row[x];
            pm[n] = ucs::lookup(lut, ph[n]);
            n += 1;
        }
        // gamut mapping and conversion back of the changed pixels: no look-ups, no branches (vectorised)
        {
            let (ph, ps, pb, pm, rgb) = (&ph[..n], &ps[..n], &pb[..n], &pm[..n], &mut rgb[..n]);
            for i in 0..n {
                rgb[i] = back_px(ph[i], ps[i], pb[i], pm[i], white, lk);
            }
        }
        for (&x, v) in idx[..n].iter().zip(&rgb[..n]) {
            for c in 0..3 {
                out_row[x * 3 + c] = ucs::encode(v[c].max(0.0));
            }
        }
    }
}

/// Output of one row in process 3: the mixer's change is added to the input, `out = in + T(new) − T(old)`, where `T`
/// is the gamut mapping and conversion back of an HSB colour ([`back_steady`]). No correction gives exactly the input,
/// and the output follows the correction continuously: process 2 writes `T(new)` instead, so a pixel jumps from the
/// untouched input to its gamut-mapped (soft-clipped) conversion as soon as a correction appears – up to thousands of
/// codes on saturated colours at the edge of a range – and the table's own error (tens of codes on light neutrals)
/// shows as a step too.
#[allow(clippy::too_many_arguments)]
fn steady_row(table: &[[f32; 3]], lut: &[f32; ucs::LUT_ELEM], white: f32, lk: f32, out_row: &mut [f32], keep: &[bool], new: (&[f32], &[f32], &[f32]), old: (&[f32], &[f32], &[f32])) {
    for x in 0..keep.len() {
        if keep[x] {
            continue;
        }
        let tn = back_steady(table, lut, white, lk, new.0[x], new.1[x], new.2[x]);
        let to = back_steady(table, lut, white, lk, old.0[x], old.1[x], old.2[x]);
        // never below 0, nor below an input that already is (extended values of the wide-gamut look): no correction
        // keeps such a value as it is instead of clipping it
        for c in 0..3 {
            let v = out_row[x * 3 + c];
            out_row[x * 3 + c] = (v + tn[c] - to[c]).max(v.min(0.0));
        }
    }
}

/// Saturation or brightness from which process 3 blends the table into the exact conversion (smoothstep up to
/// [`BACK_MAX`]): a hard switch at the table's edge would be a step of the table's error.
const BACK_BLEND: f32 = 1.6;

/// Encoded sRGB of an HSB colour after gamut mapping (process 3): the table, the exact conversion beyond it, blended
/// continuously between [`BACK_BLEND`] and [`BACK_MAX`].
#[inline]
fn back_steady(table: &[[f32; 3]], lut: &[f32; ucs::LUT_ELEM], white: f32, lk: f32, h: f32, s: f32, b: f32) -> [f32; 3] {
    let x = ((s.max(b) - BACK_BLEND) / (BACK_MAX - BACK_BLEND)).clamp(0.0, 1.0);
    let t = x * x * (3.0 - 2.0 * x);
    let exact = || back_px(h, s, b, ucs::lookup(lut, h), white, lk).map(|v| ucs::encode(v.max(0.0)));
    if t >= 1.0 {
        return exact();
    }
    let a = back_lookup(table, h, s, b).expect("inside the table");
    if t <= 0.0 {
        return a;
    }
    let e = exact();
    [a[0] + t * (e[0] - a[0]), a[1] + t * (e[1] - a[1]), a[2] + t * (e[2] - a[2])]
}

/// Back-conversion table: hue steps over [−π, π), saturation and brightness steps on square-root axes over [0, 2].
pub(crate) const BACK_H: usize = 256;
pub(crate) const BACK_S: usize = 64;
pub(crate) const BACK_B: usize = 64;
const BACK_MAX: f32 = 2.0;

/// Encoded sRGB after gamut mapping and conversion back ([`back_px`]) on the grid of `BACK_*`.
pub(crate) fn back_table() -> &'static [[f32; 3]] {
    static T: std::sync::OnceLock<Vec<[f32; 3]>> = std::sync::OnceLock::new();
    if let Some(t) = T.get() {
        return t;
    }
    // built outside the OnceLock initialiser (in parallel, no thread blocks while rayon works); a second thread that
    // races here builds the same table once more
    let white = ucs::y_to_l_star(1.0);
    let lk = (15.932993652962535f32 / white).log2();
    let gamut = ucs::srgb_gamut_lut();
    let t: Vec<[f32; 3]> = (0..BACK_H * BACK_S * BACK_B)
        .into_par_iter()
        .map(|i| {
            let (ih, is, ib) = (i / (BACK_S * BACK_B), (i / BACK_B) % BACK_S, i % BACK_B);
            let h = -std::f32::consts::PI + ih as f32 * std::f32::consts::TAU / BACK_H as f32;
            let sv = (is as f32 / (BACK_S - 1) as f32).powi(2) * BACK_MAX;
            let bv = (ib as f32 / (BACK_B - 1) as f32).powi(2) * BACK_MAX;
            back_px(h, sv, bv, ucs::lookup(gamut, h), white, lk).map(|v| ucs::encode(v.max(0.0)))
        })
        .collect();
    let _ = T.set(t);
    T.get().expect("set above")
}

/// Trilinear look-up of [`back_table`]; `None` outside the table.
#[inline]
fn back_lookup(t: &[[f32; 3]], h: f32, s: f32, b: f32) -> Option<[f32; 3]> {
    if !(s <= BACK_MAX && b <= BACK_MAX) {
        return None;
    }
    let fh = (h + std::f32::consts::PI) * (BACK_H as f32 / std::f32::consts::TAU);
    let fh = fh - (fh / BACK_H as f32).floor() * BACK_H as f32;
    let h0 = (fh as usize).min(BACK_H - 1);
    let h1 = (h0 + 1) % BACK_H;
    let th = fh - h0 as f32;
    let fs = (s / BACK_MAX).max(0.0).sqrt() * (BACK_S - 1) as f32;
    let s0 = (fs as usize).min(BACK_S - 2);
    let ts = fs - s0 as f32;
    let fb = (b / BACK_MAX).max(0.0).sqrt() * (BACK_B - 1) as f32;
    let b0 = (fb as usize).min(BACK_B - 2);
    let tb = fb - b0 as f32;
    let at = |h: usize, s: usize| {
        let i = (h * BACK_S + s) * BACK_B + b0;
        let (p, q) = (t[i], t[i + 1]);
        [p[0] + tb * (q[0] - p[0]), p[1] + tb * (q[1] - p[1]), p[2] + tb * (q[2] - p[2])]
    };
    let lerp = |p: [f32; 3], q: [f32; 3], f: f32| [p[0] + f * (q[0] - p[0]), p[1] + f * (q[1] - p[1]), p[2] + f * (q[2] - p[2])];
    let a = lerp(at(h0, s0), at(h0, s0 + 1), ts);
    let c = lerp(at(h1, s0), at(h1, s0 + 1), ts);
    Some(lerp(a, c, th))
}

/// Analysis of the whole image in bands.
struct Analysis {
    key: (usize, usize, u32, u32, bool),
    bands: Vec<(usize, BandAnalysis)>,
}

/// Bands of rows (start, end, extended start, extended end) with the overlap the filters need.
fn bands(h: usize, roi_scale: f32) -> Vec<(usize, usize, usize, usize)> {
    let margin = Radii::at(roi_scale).margin();
    let band = h.div_ceil(rayon::current_num_threads() * BANDS_PER_THREAD).max(MIN_BAND);
    (0..h.div_ceil(band))
        .map(|b| {
            let (y0, y1) = (b * band, ((b + 1) * band).min(h));
            (y0, y1, y0.saturating_sub(margin), (y1 + margin).min(h))
        })
        .collect()
}

fn analyse(src: &[f32], w: usize, h: usize, roi_scale: f32, key: (usize, usize, u32, u32, bool)) -> Analysis {
    let bands = bands(h, roi_scale)
        .into_par_iter()
        .map(|(y0, y1, e0, e1)| (y0, analyse_band(&src[e0 * w * 3..e1 * w * 3], w, e1 - e0, roi_scale, (y0 - e0, y1 - e0), key.4)))
        .collect();
    Analysis { key, bands }
}

/// The analysis of the last small image (preview) is kept while only the colour mixer changes.
static CACHE: std::sync::Mutex<Option<std::sync::Arc<Analysis>>> = std::sync::Mutex::new(None);
/// Images up to this many pixels keep their analysis (preview size; an export is computed once).
const CACHE_PIXELS: usize = 4_000_000;

/// Checksum of the image (CRC-32 of 64 K-value blocks in parallel, combined), to recognise the same input again.
fn hash(data: &[f32]) -> u32 {
    let parts: Vec<u32> = data.par_chunks(1 << 16).map(|c| crc32fast::hash(bytemuck::cast_slice(c))).collect();
    crc32fast::hash(bytemuck::cast_slice(&parts))
}

/// Applies the colour mixer to an encoded sRGB image (3 floats per pixel, 0 … 1 nominal), in place. `scale` = full image
/// pixels per output pixel (the filter radii follow the image, so preview, crop and export agree).
pub fn apply(data: &mut [f32], w: usize, h: usize, hsl: &[[f32; 3]; 8], width: &[f32; 8], smooth: bool, scale: f32) {
    apply_with(data, w, h, hsl, width, smooth, smooth, scale);
}

/// [`apply`] with the continuous weighting chosen separately (`steady`; in the app it comes with `smooth`, process 3):
/// for the report that compares the process-3 kernel of 1.8.0 (`steady = false`) with the current one.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn apply_with(data: &mut [f32], w: usize, h: usize, hsl: &[[f32; 3]; 8], width: &[f32; 8], smooth: bool, steady: bool, scale: f32) {
    let Some(mut eq) = ColorEq::new(hsl, width, smooth) else {
        return;
    };
    eq.steady = steady;
    if w == 0 || h == 0 {
        return;
    }
    let roi_scale = (1.0 / scale.max(1e-3)).min(1.0);
    // build the table before the band loop (never lazily inside it)
    back_table();
    let cacheable = w * h <= CACHE_PIXELS;
    let key = (w, h, roi_scale.to_bits(), if cacheable { hash(data) } else { 0 }, eq.steady);
    if cacheable {
        let cached = CACHE.lock().ok().and_then(|c| c.as_ref().filter(|a| a.key == key).cloned());
        let an = cached.unwrap_or_else(|| {
            let a = std::sync::Arc::new(analyse(data, w, h, roi_scale, key));
            if let Ok(mut c) = CACHE.lock() {
                *c = Some(a.clone());
            }
            a
        });
        // the analysis holds everything the bands read: they are finished in place
        let rows = an.bands.first().map_or(h, |(_, b)| b.core.1 - b.core.0);
        data.par_chunks_mut(rows * w * 3).zip(an.bands.par_iter()).for_each(|(out, (_, b))| finish_band(&eq, b, roi_scale, out));
    } else if crate::look_gpu::color_eq(&eq, data, w, h, roi_scale) {
        // large images (export) on the graphics card when there is one
    } else {
        // large images (export) are computed once: each band is analysed and finished in one go, so only one band's
        // analysis per thread is in memory; the bands read their neighbours' rows, so the results are copied back after
        let outs: Vec<(usize, Vec<f32>)> = bands(h, roi_scale)
            .into_par_iter()
            .map(|(y0, y1, e0, e1)| {
                let an = analyse_band(&data[e0 * w * 3..e1 * w * 3], w, e1 - e0, roi_scale, (y0 - e0, y1 - e0), eq.steady);
                let mut out = data[y0 * w * 3..y1 * w * 3].to_vec();
                finish_band(&eq, &an, roi_scale, &mut out);
                (y0, out)
            })
            .collect();
        for (y0, out) in outs {
            data[y0 * w * 3..y0 * w * 3 + out.len()].copy_from_slice(&out);
        }
    }
}

/// Measurement helper (`graineo-dev look-kernels`): milliseconds of the analysis and of the slider-dependent part.
#[doc(hidden)]
pub fn timing(data: &[f32], w: usize, h: usize, hsl: &[[f32; 3]; 8], scale: f32) -> (f64, f64) {
    let Some(eq) = ColorEq::new(hsl, &[1.0; 8], false) else {
        return (0.0, 0.0);
    };
    let roi_scale = (1.0 / scale.max(1e-3)).min(1.0);
    back_table();
    let t = sysdirs::clock::Instant::now();
    let an = analyse(data, w, h, roi_scale, (0, 0, 0, 0, eq.steady));
    let ta = t.elapsed().as_secs_f64() * 1000.0;
    let t = sysdirs::clock::Instant::now();
    let _: Vec<Vec<f32>> = an
        .bands
        .par_iter()
        .map(|(y0, b)| {
            let mut out = data[y0 * w * 3..(y0 + b.core.1 - b.core.0) * w * 3].to_vec();
            finish_band(&eq, b, roi_scale, &mut out);
            out
        })
        .collect();
    (ta, t.elapsed().as_secs_f64() * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(rgb_enc: [f32; 3], hsl: &[[f32; 3]; 8]) -> [f32; 3] {
        let (w, h) = (8, 8);
        let mut d: Vec<f32> = (0..w * h).flat_map(|_| rgb_enc).collect();
        apply(&mut d, w, h, hsl, &[1.0; 8], false, 1.0);
        [d[3 * 27], d[3 * 27 + 1], d[3 * 27 + 2]]
    }

    #[test]
    fn neutral_is_untouched_and_grays_stay() {
        let zero = [[0.0f32; 3]; 8];
        assert!(ColorEq::new(&zero, &[1.0; 8], false).is_none());
        let mut hsl = zero;
        hsl[0] = [0.5, 0.5, 0.5];
        let g = patch([0.5, 0.5, 0.5], &hsl);
        for c in 0..3 {
            assert!((g[c] - 0.5).abs() < 2e-3, "gray moved: {g:?}");
        }
    }

    #[test]
    fn red_range_acts_on_red_not_on_blue() {
        let mut hsl = [[0.0f32; 3]; 8];
        hsl[0][1] = -1.0; // desaturate reds
        let r = patch([0.8, 0.25, 0.2], &hsl);
        assert!(r[0] - r[2] < 0.3, "red not desaturated: {r:?}");
        let b = patch([0.2, 0.3, 0.8], &hsl);
        assert!((b[2] - 0.8).abs() < 0.03 && (b[0] - 0.2).abs() < 0.03, "blue changed: {b:?}");
    }

    /// The node strengths are chosen so the new mixer acts about as strongly as the legacy one on mid-saturated colours.
    #[test]
    fn strength_matches_legacy() {
        let colours = [
            [0.75f32, 0.35, 0.3],
            [0.7, 0.55, 0.25],
            [0.35, 0.6, 0.3],
            [0.3, 0.45, 0.75],
            [0.6, 0.35, 0.65],
            [0.2, 0.45, 0.85],
            [0.85, 0.15, 0.1],
            [0.9, 0.8, 0.2],
            [0.3, 0.5, 0.15],
            [0.85, 0.65, 0.55],
            [0.55, 0.6, 0.65],
        ];
        let nc = colours.len() as f32;
        let lab = |c: [f32; 3]| {
            let xyz = ucs::mulv(&ucs::SRGB_TO_XYZ, c.map(graineo_color::srgb_decode));
            let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
            let (fx, fy, fz) = (f(xyz[0] / 0.95047), f(xyz[1]), f(xyz[2] / 1.08883));
            [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
        };
        let mut report = String::new();
        for ch in 0..3 {
            let (mut dl_old, mut dl_new) = (0.0f32, 0.0f32);
            for c in colours {
                let mut hsl = [[0.0f32; 3]; 8];
                for r in hsl.iter_mut() {
                    r[ch] = 0.5;
                }
                let old = crate::look::apply_hsl_legacy(c, &hsl);
                let new = patch(c, &hsl);
                let (l0, lo, ln) = (lab(c), lab(old), lab(new));
                dl_old += ((lo[0] - l0[0]).powi(2) + (lo[1] - l0[1]).powi(2) + (lo[2] - l0[2]).powi(2)).sqrt();
                dl_new += ((ln[0] - l0[0]).powi(2) + (ln[1] - l0[1]).powi(2) + (ln[2] - l0[2]).powi(2)).sqrt();
            }
            report += &format!("channel {ch}: legacy ΔE {:.2}, new ΔE {:.2}\n", dl_old / nc, dl_new / nc);
            let ratio = dl_new / dl_old;
            assert!((0.8..1.25).contains(&ratio), "{report}");
        }
        eprintln!("{report}");
    }

    /// Neutral widths leave the mixer tables bit for bit as before (1.8 width per range).
    #[test]
    fn neutral_width_tables_unchanged() {
        let mut hsl = [[0.0f32; 3]; 8];
        hsl[0] = [0.4, -0.6, 0.3];
        hsl[5] = [0.3, 0.5, -0.6];
        let a = ColorEq::new(&hsl, &[1.0; 8], false).unwrap();
        // the same tables as the 1.7 construction
        let lw = ucs::y_to_l_star(1.0);
        let hue: [f32; NODES] = std::array::from_fn(|i| {
            let c = crate::look::HSL_CENTERS[i];
            let to = ucs::srgb_to_jch(hsv(c + hsl[i][0] * HUE_DEGREES), lw)[2];
            ucs::delta_h(to, ucs::srgb_to_jch(hsv(c), lw)[2])
        });
        let old_hue = ranges(hue);
        let old_sat = ranges(hsl.map(|v| 1.0 + v[1] * SAT_NODE));
        let old_bright = ranges(hsl.map(|v| 1.0 + v[2] * BRIGHT_NODE));
        assert!(a.hue.iter().zip(&old_hue).all(|(x, y)| x.to_bits() == y.to_bits()));
        assert!(a.sat.iter().zip(&old_sat).all(|(x, y)| x.to_bits() == y.to_bits()));
        assert!(a.bright.iter().zip(&old_bright).all(|(x, y)| x.to_bits() == y.to_bits()));
        // a narrower blue changes the tables only near blue
        let mut w = [1.0f32; 8];
        w[5] = 0.5;
        let n = ColorEq::new(&hsl, &w, false).unwrap();
        assert!(n.bright.iter().zip(&a.bright).any(|(x, y)| x != y));
    }
    /// Slider states of the continuity tests: one range each way, all ranges, and widths with overlaps and gaps.
    fn ramp_cases() -> Vec<([[f32; 3]; 8], [f32; 8])> {
        let mut a = [[0.0f32; 3]; 8];
        a[0] = [0.4, -0.6, 0.3];
        a[4] = [-0.5, 0.8, -0.4];
        let b = [[0.6f32, 1.0, -0.8]; 8];
        let mut c = [[0.0f32; 3]; 8];
        c[3] = [-1.0, -1.0, 1.0];
        c[6] = [1.0, 1.0, -1.0];
        vec![(a, [1.0; 8]), (b, [1.0; 8]), (c, [0.4, 1.0, 1.0, 2.5, 1.0, 0.3, 3.0, 1.0])]
    }

    /// Encoded sRGB of an HSV colour (hue in degrees).
    fn hsv_enc(h: f32, s: f32, v: f32) -> [f32; 3] {
        let hp = h.rem_euclid(360.0) / 60.0;
        let x = 1.0 - (hp % 2.0 - 1.0).abs();
        let e = match hp as u32 {
            0 => [1.0, x, 0.0],
            1 => [x, 1.0, 0.0],
            2 => [0.0, 1.0, x],
            3 => [0.0, x, 1.0],
            4 => [x, 0.0, 1.0],
            _ => [1.0, 0.0, x],
        };
        e.map(|c| v * (1.0 - s + s * c))
    }

    /// The mixer on a flat 8 × 8 patch (no neighbourhood: the pointwise function of the colour).
    fn flat(c: [f32; 3], hsl: &[[f32; 3]; 8], width: &[f32; 8], smooth: bool) -> [f32; 3] {
        let mut d: Vec<f32> = (0..64).flat_map(|_| c).collect();
        apply(&mut d, 8, 8, hsl, width, smooth, 1.0);
        [d[81], d[82], d[83]]
    }

    /// Output steps (16-bit codes) along a ramp `t ∈ [t0, t1]` of `steps` steps: (step, its start t), largest first.
    fn steps_along(ramp: &dyn Fn(f32) -> [f32; 3], (t0, t1): (f32, f32), steps: usize, hsl: &[[f32; 3]; 8], width: &[f32; 8], smooth: bool) -> Vec<(f32, f32)> {
        let at = |i: usize| t0 + (t1 - t0) * i as f32 / steps as f32;
        let mut prev = flat(ramp(at(0)), hsl, width, smooth);
        let mut v = Vec::with_capacity(steps);
        for i in 1..=steps {
            let o = flat(ramp(at(i)), hsl, width, smooth);
            v.push(((0..3).map(|k| (o[k] - prev[k]).abs()).fold(0f32, f32::max) * 65535.0, at(i - 1)));
            prev = o;
        }
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v
    }

    /// Largest jump along a ramp: the four largest steps of `steps` are sampled 64 times finer; a continuous function
    /// splits a step into small ones, a jump keeps its size in one of them. Returns (largest step, largest sub-step).
    fn jump(ramp: &dyn Fn(f32) -> [f32; 3], steps: usize, hsl: &[[f32; 3]; 8], width: &[f32; 8], smooth: bool) -> (f32, f32, f32) {
        let coarse = steps_along(ramp, (0.0, 1.0), steps, hsl, width, smooth);
        let dt = 1.0 / steps as f32;
        let (mut sub, mut at) = (0f32, 0f32);
        for &(_, t) in coarse.iter().take(4) {
            let fine = steps_along(ramp, (t, t + dt), 64, hsl, width, smooth);
            if fine[0].0 > sub {
                (sub, at) = (fine[0].0, fine[0].1);
            }
        }
        (coarse[0].0, sub, at)
    }

    /// The ramps of the table: hue at several saturations and values, saturation and value at several hues.
    fn ramps() -> Vec<(String, Box<dyn Fn(f32) -> [f32; 3]>)> {
        let mut r: Vec<(String, Box<dyn Fn(f32) -> [f32; 3]>)> = Vec::new();
        for s in [1.0f32, 0.9, 0.6, 0.3, 0.05] {
            for v in [1.0f32, 0.5, 0.15] {
                r.push((format!("hue s {s} v {v}"), Box::new(move |t| hsv_enc(360.0 * t, s, v))));
            }
        }
        for h in (0..360).step_by(20).map(|h| h as f32 + 7.0) {
            r.push((format!("saturation h {h} v 0.8"), Box::new(move |t| hsv_enc(h, t, 0.8))));
            r.push((format!("value h {h} s 0.9"), Box::new(move |t| hsv_enc(h, 0.9, t))));
        }
        r
    }

    /// Continuity table (process 3): along hue, saturation and value ramps no output step survives a 64 times finer
    /// sampling (it would be a jump); process 2 has jumps of thousands of codes at the edges of a touched range (gamut
    /// mapping switched on by the first correction), which the table must still find.
    #[test]
    fn steady_mixer_is_continuous() {
        let steps = 720;
        let mut table = String::new();
        let mut bad = Vec::new();
        let mut p2_worst = 0f32;
        for (ci, (hsl, width)) in ramp_cases().iter().enumerate() {
            for (name, ramp) in ramps() {
                let (step, sub, at) = jump(&*ramp, steps, hsl, width, true);
                table += &format!("case {ci} {name:<24} P3: largest step {step:7.1} codes, finer {sub:6.2} (t {at:.4})");
                // 64 times finer: a continuous ramp gives about 1/64 (×4 for curvature), a jump its full size
                if sub > step / 16.0 + 1.0 {
                    bad.push(format!("case {ci} {name}: {step:.1} → {sub:.2} codes at t {at:.5}"));
                }
                if ci == 0 && name.starts_with("hue") {
                    let (step2, sub2, _) = jump(&*ramp, steps, hsl, width, false);
                    table += &format!("   P2: {step2:7.1} → {sub2:7.1}");
                    if sub2 > step2 / 16.0 + 1.0 {
                        p2_worst = p2_worst.max(sub2);
                    }
                }
                table += "\n";
            }
        }
        eprintln!("{table}");
        assert!(bad.is_empty(), "process 3 jumps:\n{}", bad.join("\n"));
        // the jumps of process 2 are kept on purpose (old edits render as before); the table must still see them
        eprintln!("largest process-2 jump: {p2_worst:.0} codes");
        assert!(p2_worst > 1000.0, "the ramps no longer find the process-2 jumps ({p2_worst} codes): the test lost its teeth");
    }

    /// A textured picture with a tenth of its pixels one code higher: process 3 changes its output by a few codes at most
    /// (process 2: tens, and on real photos thousands where the guided filter's hard determinant threshold flips).
    #[test]
    fn steady_mixer_follows_one_code() {
        let (w, h) = (640, 480);
        let mut seed = 12345u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32
        };
        let mut src = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let noise = 0.02 * (rnd() - 0.5) * ((x / 40) % 4) as f32;
                let c = hsv_enc(360.0 * x as f32 / w as f32, (y / 60) as f32 / 7.0, 0.8);
                src.extend(c.map(|v| ((v + noise).clamp(0.0, 1.0) * 65535.0).round() / 65535.0));
            }
        }
        // one code more on a tenth of the values, and the same pixels a sixteenth of a code more
        let picked: Vec<bool> = (0..src.len()).map(|i| i % 3 == 0 && rnd() < 0.1).collect();
        let nudge = |amount: f32| -> Vec<f32> { src.iter().zip(&picked).map(|(v, p)| if *p { (v + amount / 65535.0).min(1.0) } else { *v }).collect() };
        let run = |d: &[f32], hsl: &[[f32; 3]; 8], width: &[f32; 8]| {
            let mut d = d.to_vec();
            crate::look_gpu::cpu_only(|| apply(&mut d, w, h, hsl, width, true, 1.0));
            d
        };
        let codes = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs() * 65535.0).fold(0f32, f32::max);
        for (ci, (hsl, width)) in ramp_cases().iter().enumerate() {
            let a = run(&src, hsl, width);
            let one = codes(&a, &run(&nudge(1.0), hsl, width));
            let sixteenth = codes(&a, &run(&nudge(1.0 / 16.0), hsl, width));
            eprintln!("case {ci}: one code in → at most {one:.1} codes out, a sixteenth → {sixteenth:.2}");
            // a gain, not a jump: a sixteenth of the input change gives about a sixteenth of the output change, above
            // the f32 rounding of the chain (about half a code: fast pow/exp, the guided filter's 1/eps)
            assert!(sixteenth <= one / 8.0 + 0.6, "case {ci}: {one} codes for one, {sixteenth} for a sixteenth");
            // the strongest case (every slider at ±1, overlapping wide ranges, brightness beyond white) amplifies most
            assert!(one <= if ci == 2 { 16.0 } else { 6.0 }, "case {ci}: {one} codes");
        }
    }

    /// Process 2 stays bit for bit as in 1.8.0 (old edits look as before): checksum of its output on a test picture,
    /// recorded with the 1.8.0 code.
    #[test]
    fn process2_unchanged() {
        let (w, h) = (300, 200);
        let mut src = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let tex = 0.04 * (((x * 7 + y * 13) % 17) as f32 / 16.0 - 0.5);
                let c = hsv_enc(360.0 * x as f32 / w as f32, y as f32 / h as f32, 0.9);
                src.extend(c.map(|v| (v + tex).clamp(0.0, 1.0)));
            }
        }
        let mut sums = Vec::new();
        for (hsl, width) in ramp_cases() {
            let mut d = src.clone();
            crate::look_gpu::cpu_only(|| apply(&mut d, w, h, &hsl, &width, false, 1.0));
            sums.push(crc32fast::hash(bytemuck::cast_slice(&d)));
        }
        eprintln!("process 2 checksums: {sums:08x?}");
        assert_eq!(sums, P2_SUMS);
    }

    const P2_SUMS: [u32; 3] = [0x80f8_15da, 0x4658_eec8, 0x0b93_c8c2];
}
