//! Automatic look ("Auto", ⌘U): all tone and colour sliders are determined together so that the rendered photo
//! reaches a target appearance.
//!
//! 1. The current rendering (tone sliders neutral) is measured once: brightness statistics in L* (mean, spread,
//!    percentiles) plus mean chroma and clipping ([`Features`]).
//! 2. From these measurements a target vector is derived for all features at once ([`target`]): a little brighter
//!    and more open for dark photos, a deeper black point, more separation, noticeably livelier colour. The model
//!    is a small regression fitted to a reference set of photos and the same on every platform.
//! 3. One linear least-squares problem over all sliders together (box bounds, mild priors on the slider shape)
//!    with a fixed sensitivity matrix per pipeline ([`Pipeline`]).
//! 4. One confirmation rendering; the sensitivity matrix is corrected along the step taken (secant update) and the
//!    whole vector is solved again from the first measurement.
//!
//! No slider is computed from the result of another one: every solve covers the whole vector. Two renderings of a
//! small analysis image (≈ 320 px) per run.
//!
//! The black point is set with the blacks slider for other RAWs. Sigma has no blacks slider, so there the black point
//! is set with the point curve ([`apply`] sets a two-point RGB curve only if the photo has no curve of its own).

use crate::Settings;

/// Number of features.
pub const NF: usize = 10;
/// Number of sliders.
pub const NS: usize = 10;

/// Feature names (order of [`Features`]).
pub const FEATURES: [&str; NF] = ["L", "p10", "p90", "sd", "p005", "p995", "C", "clip", "v001", "v999"];
/// Slider names (order of [`Vector`]).
pub const SLIDERS: [&str; NS] = ["exposure", "contrast", "highlight", "shadow", "whites", "blacks", "vibrance", "saturation", "black_point", "white_point"];

/// Slider values in the order of [`SLIDERS`]; `black_point` / `white_point` are the input values of the curve that
/// map to black / white (`white_point` 0 = none, i.e. 1).
pub type Vector = [f64; NS];
/// Measurements in the order of [`FEATURES`]: mean L*, L* at 10 % and 90 %, spread of L*, L* at 0.5 % and 99.5 %,
/// mean chroma C*, share of pixels with a channel at white (%), channel values (0 … 1) below which 0.1 % and above
/// which 0.1 % of all channel values lie (the levels end points, as a levels auto on the rendered image).
pub type Features = [f64; NF];

/// The rendering path the sliders act in: sensitivities and available sliders differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pipeline {
    /// Sigma (Foveon): no whites/blacks sliders
    Sigma,
    /// Other RAWs and images (rawdev)
    Raw,
}

/// Feature sensitivity per slider unit (columns in the order of [`SLIDERS`]), measured as the mean of probe
/// renderings over the reference set (`graineo-dev auto-look --jacobian`).
const J_RAW: [[f64; NS]; NF] = [
    // exposure contrast highlight shadow whites blacks vibrance saturation black_point white_point
    [14.2, -1.3, 6.4, 7.9, 1.5, 3.0, 0.0, 0.0, -58.9, 0.0],
    [13.6, -6.3, 0.0, 16.0, 0.0, 6.5, 0.0, 0.0, -91.7, 0.0],
    [11.5, 5.0, 18.3, 0.0, 3.5, 0.0, 0.0, 0.0, -15.0, 0.0],
    [-2.7, 4.6, 5.8, -5.7, 1.9, -2.2, 0.0, 0.0, 25.2, 0.0],
    [4.3, -3.3, 0.0, 6.7, 0.0, 5.0, 0.0, 0.0, -71.7, 0.0],
    [7.9, 7.0, 15.8, 0.0, 7.8, 0.0, 0.0, 0.0, -10.0, 0.0],
    [2.0, 2.0, -0.6, 2.9, -0.5, 1.1, 2.1, 14.2, 13.3, 0.0],
    [0.5, 0.2, 0.5, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0],
    [0.0; NS],
    [0.0; NS],
];
const J_SIGMA: [[f64; NS]; NF] = [
    [10.7, -3.3, 1.6, 2.4, 0.0, 0.0, 0.0, 0.0, -75.4, 0.0],
    [4.4, -3.5, 0.5, 1.3, 0.0, 0.0, 0.0, 0.0, -73.4, 0.0],
    [13.6, 2.0, 2.5, 2.2, 0.0, 0.0, 0.0, -0.7, -33.4, 0.0],
    [3.0, 2.8, 0.7, 0.2, 0.0, 0.0, -0.1, -0.4, 21.3, 0.0],
    [1.2, -1.3, 0.2, 0.5, 0.0, 0.0, 0.0, 0.0, -68.4, 0.0],
    [10.1, 2.8, 1.8, 1.2, 0.0, 0.0, -0.2, -0.7, -16.7, 0.0],
    [2.0, 0.2, 0.1, 0.1, 0.0, 0.0, 3.5, 15.7, 4.3, 0.0],
    [0.5, 0.2, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    [0.0; NS],
    [0.0; NS],
];

/// Box bounds per slider (lower, upper).
const LO: Vector = [-1.0, -0.2, -0.8, -0.3, -0.5, -1.0, 0.0, 0.0, 0.0, 0.0];
const HI: Vector = [1.0, 0.5, 0.2, 0.8, 0.5, 0.3, 1.0, 0.4, 0.06, 0.0];
/// Priors (centre, weight): the shape of the result (contrast slightly up, highlights slightly down),
/// otherwise small sliders preferred.
const PRIOR: [(f64, f64); NS] = [(0.0, 1.0), (0.12, 4.0), (-0.15, 2.0), (0.0, 2.0), (0.0, 3.0), (0.0, 1.5), (0.0, 0.5), (0.0, 2.0), (0.0, 20.0), (0.0, 1.0)];
/// Tolerance per feature (1 / weight in the least-squares problem).
const TOL: Features = [1.0, 2.0, 1.5, 1.5, 1.5, 2.0, 1.0, 0.15, 1e9, 1e9];

/// Measure features of an sRGB image (values 0 … 1 per channel, `px` yields RGB triples).
pub fn features(px: impl Iterator<Item = [f32; 3]>) -> Option<Features> {
    const BINS: usize = 2000;
    let mut hist = vec![0u32; BINS];
    let mut chan = vec![0u32; BINS];
    let (mut n, mut sum, mut sum2, mut sc, mut clip) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for p in px {
        let [l, a, b] = lab(p);
        let l = l.clamp(0.0, 100.0);
        hist[((l / 100.0 * (BINS - 1) as f64) + 0.5) as usize] += 1;
        n += 1.0;
        sum += l;
        sum2 += l * l;
        sc += (a * a + b * b).sqrt();
        for &c in &p {
            chan[((c as f64).clamp(0.0, 1.0) * (BINS - 1) as f64 + 0.5) as usize] += 1;
        }
        if p.iter().any(|&c| c >= 0.995) {
            clip += 1.0;
        }
    }
    if n < 100.0 {
        return None;
    }
    let pct = |q: f64| -> f64 {
        let limit = q / 100.0 * n;
        let mut acc = 0.0;
        for (i, &v) in hist.iter().enumerate() {
            acc += v as f64;
            if acc >= limit {
                return i as f64 / (BINS - 1) as f64 * 100.0;
            }
        }
        100.0
    };
    let mean = sum / n;
    let (lo, hi) = levels_ends(&chan);
    Some([mean, pct(10.0), pct(90.0), (sum2 / n - mean * mean).max(0.0).sqrt(), pct(0.5), pct(99.5), sc / n, clip / n * 100.0, lo, hi])
}

/// Share of all channel values that may clip at each end of the levels stretch.
pub const LEVELS_CLIP: f64 = 0.001;

/// Channel values (0 … 1) below / above which [`LEVELS_CLIP`] of the counts of `hist` lie (bins evenly over 0 … 1).
fn levels_ends(hist: &[u32]) -> (f64, f64) {
    let total: u64 = hist.iter().map(|&v| v as u64).sum();
    let last = (hist.len() - 1) as f64;
    let limit = (total as f64 * LEVELS_CLIP) as u64;
    let mut acc = 0u64;
    let lo = hist.iter().position(|&v| {
        acc += v as u64;
        acc > limit
    });
    acc = 0;
    let hi = hist.iter().rev().position(|&v| {
        acc += v as u64;
        acc > limit
    });
    match (lo, hi) {
        (Some(lo), Some(hi)) => (lo as f64 / last, (last - hi as f64) / last),
        _ => (0.0, 1.0),
    }
}

/// CIE L*a*b* (D65) of an sRGB triple.
fn lab(p: [f32; 3]) -> [f64; 3] {
    let lin = p.map(|c| {
        let c = (c as f64).clamp(0.0, 1.0);
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let x = (0.4124 * lin[0] + 0.3576 * lin[1] + 0.1805 * lin[2]) / 0.95047;
    let y = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
    let z = (0.0193 * lin[0] + 0.1192 * lin[1] + 0.9505 * lin[2]) / 1.08883;
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// The two-point curve of a slider vector applied to one display value (input `black_point` → 0, `white_point` → 1,
/// linear between: a monotone spline through two points is a straight line).
pub fn end_points(v: f32, x: &Vector) -> f32 {
    let (bp, wp) = (x[8] as f32, white_of(x) as f32);
    if bp <= 0.0 && wp >= 1.0 {
        v
    } else {
        ((v - bp) / (wp - bp).max(1e-3)).clamp(0.0, 1.0)
    }
}

/// The white end point of a vector (0 stands for none, i.e. 1).
fn white_of(x: &Vector) -> f64 {
    if x[9] <= 0.0 { 1.0 } else { x[9] }
}

/// Target vector for all features from the measurement of the starting rendering. Regression over the reference
/// set: a change per feature from the brightness and spread of the photo (the darker the photo, the more it opens;
/// bright, flat photos get a little darker and more separated), black point at about half its value, chroma ×1.3,
/// no new clipping.
pub fn target(f0: &Features) -> Features {
    let r = [1.0, (f0[0] - 50.0) / 25.0, (f0[3] - 22.0) / 8.0, (f0[0] - 60.0).max(0.0) / 10.0];
    let lin = |b: [f64; 4]| b.iter().zip(r).map(|(b, r)| b * r).sum::<f64>();
    let mut t = *f0;
    t[0] += lin([1.77, -1.14, 0.48, -2.03]);
    t[1] += lin([0.63, 0.63, 0.64, -2.30]);
    t[2] += lin([0.45, -4.12, -1.05, 0.21]);
    t[3] += lin([0.04, -1.65, -0.78, 1.18]);
    t[4] = f0[4] * 0.52;
    t[5] += lin([0.92, -3.20, -1.37, -0.44]);
    t[6] = f0[6] * lin([0.267, 0.0, -0.086, -0.051]).exp();
    t[1] = t[1].max(0.0);
    // the levels ends are measured, not aimed at (zero rows in the sensitivities, infinite tolerance)
    t[8] = f0[8];
    t[9] = f0[9];
    t[5] = t[5].min(100.0);
    t
}

/// Slider bounds for a pipeline and the photo's ISO (lifting shadows is limited by noise); `curve_free`: the photo
/// has no point curve of its own, so the black point may be set.
fn bounds(pipe: Pipeline, iso: f64, curve_free: bool) -> (Vector, Vector) {
    let (lo, mut hi) = (LO, HI);
    let stops = (iso.max(100.0) / 100.0).log2();
    hi[3] = (0.8 - 0.15 * stops).clamp(0.2, 0.8);
    let mut lo = lo;
    if pipe == Pipeline::Sigma {
        for k in [4, 5] {
            lo[k] = 0.0;
            hi[k] = 0.0;
        }
    }
    // other RAWs set the black point with the blacks slider; the point curve only for Sigma (no blacks slider)
    if !curve_free || pipe == Pipeline::Raw {
        hi[8] = 0.0;
    }
    (lo, hi)
}

/// Bounded, regularised linear least squares: minimise ‖W (f0 + J x − t)‖² + Σ wᵢ² (xᵢ − μᵢ)² with lo ≤ x ≤ hi
/// (cyclic coordinate descent; the problem is convex and tiny).
fn solve_linear(f0: &Features, j: &[[f64; NS]; NF], t: &Features, lo: &Vector, hi: &Vector) -> Vector {
    let w: Features = TOL.map(|v| 1.0 / v);
    // normal equations H x = g of the quadratic
    let mut h = [[0f64; NS]; NS];
    let mut g = [0f64; NS];
    for k in 0..NF {
        let r = t[k] - f0[k];
        for a in 0..NS {
            g[a] += w[k] * w[k] * j[k][a] * r;
            for b in 0..NS {
                h[a][b] += w[k] * w[k] * j[k][a] * j[k][b];
            }
        }
    }
    for a in 0..NS {
        let (mu, pw) = PRIOR[a];
        h[a][a] += pw * pw;
        g[a] += pw * pw * mu;
    }
    let mut x = [0f64; NS];
    for a in 0..NS {
        x[a] = 0f64.clamp(lo[a], hi[a]);
    }
    for _ in 0..400 {
        let mut moved = 0f64;
        for a in 0..NS {
            if h[a][a] <= 0.0 || lo[a] == hi[a] {
                continue;
            }
            let rest: f64 = (0..NS).filter(|&b| b != a).map(|b| h[a][b] * x[b]).sum();
            let v = ((g[a] - rest) / h[a][a]).clamp(lo[a], hi[a]);
            moved = moved.max((v - x[a]).abs());
            x[a] = v;
        }
        if moved < 1e-7 {
            break;
        }
    }
    x
}

/// Fixed sensitivity matrix of a pipeline.
pub fn jacobian(pipe: Pipeline) -> [[f64; NS]; NF] {
    match pipe {
        Pipeline::Sigma => J_SIGMA,
        Pipeline::Raw => J_RAW,
    }
}

/// Solve the slider vector. `render` develops the analysis image with a slider vector (end points excluded: they
/// are applied by [`features`]' caller through [`end_points`]) and measures it.
///
/// 1. The regression (fitted to Apple's automatic) solves all sliders from the starting rendering.
/// 2. A photo that leaves part of its range unused gets a levels stretch instead ([`levels_plan`]: two-point curve
///    at 0.1 % clipping, faded in with the unused range, the regression faded out); a well spread photo keeps the
///    regression's result.
/// 3. A photo that stays very dark under the stretch is low key ([`is_low_key`]): the exposure anchor lifts it and
///    the regression shapes it from there.
///
/// Three to eight renderings of the analysis image. `iso` limits the shadows, `curve_free` allows the end points.
pub fn solve(pipe: Pipeline, iso: f64, curve_free: bool, render: &mut dyn FnMut(&Vector) -> Option<Features>) -> Option<Vector> {
    let start = render(&[0.0; NS])?;
    let regression = solve_from(pipe, iso, curve_free, false, &start, render)?;
    let Some(plan) = levels_plan(&start) else { return Some(regression) };
    // measure the stretched photo: a low-key photo stays dark under the stretch and is lifted instead
    let mut stretched = [0.0; NS];
    stretched[8] = plan.black;
    stretched[9] = plan.white;
    if render(&stretched).is_some_and(|f| is_low_key(&f)) {
        return anchored(pipe, iso, curve_free, &start, render);
    }
    if !curve_free {
        return Some(regression);
    }
    Some(snapped(&blend(&regression, &plan)))
}

/// Levels stretch of the rendered photo: black and white end points of the two-point curve and how strongly they
/// replace the regression's result (0 … 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels {
    pub black: f64,
    pub white: f64,
    pub strength: f64,
}

/// Unused range (sum of both ends, channel values) up to which a photo counts as well spread and keeps the
/// regression's result, and the further range over which the stretch takes over completely.
const LEVELS_KEEP: f64 = 0.02;
const LEVELS_RAMP: f64 = 0.06;
/// Mean L* after the stretch below which a photo is low key: almost everything lies deep, the stretch brings out
/// nothing, and the exposure anchor lifts it instead (measured: low-key X3F 6.4; night 17.6, dark still life 23.6,
/// snow 34.1).
const LOW_KEY_MEAN: f64 = 12.0;

/// The levels stretch from the measurement of the starting rendering: end points where 0.1 % of all channel values
/// clip at each end (as a levels auto on the rendered image, midtones not aimed at), weighted by how much of the
/// range the photo leaves unused. `None` when the photo already spans its range.
pub fn levels_plan(f0: &Features) -> Option<Levels> {
    let (black, white) = (f0[8].clamp(0.0, 0.2), f0[9].clamp(0.3, 1.0));
    let unused = black + (1.0 - white);
    let strength = ((unused - LEVELS_KEEP) / LEVELS_RAMP).clamp(0.0, 1.0);
    (strength > 0.0).then_some(Levels { black, white, strength })
}

/// Whether the stretched rendering is still very dark (see [`LOW_KEY_MEAN`]).
pub fn is_low_key(stretched: &Features) -> bool {
    stretched[0] < LOW_KEY_MEAN
}

/// The regression's vector faded out by the strength of the stretch, the two-point curve faded in.
pub fn blend(regression: &Vector, plan: &Levels) -> Vector {
    let k = plan.strength;
    let mut x: Vector = std::array::from_fn(|a| regression[a] * (1.0 - k));
    x[8] = regression[8] * (1.0 - k) + plan.black * k;
    x[9] = 1.0 - (1.0 - plan.white) * k;
    if x[9] >= 1.0 {
        x[9] = 0.0;
    }
    x
}

/// Low-key path: the exposure anchor first brings the photo to a normal brightness, then the regression shapes it
/// from there.
fn anchored(pipe: Pipeline, iso: f64, curve_free: bool, start: &Features, render: &mut dyn FnMut(&Vector) -> Option<Features>) -> Option<Vector> {
    let mut ev = 0.0;
    let mut f0 = *start;
    for _ in 0..ANCHOR_RENDERS {
        let step = anchor_step(start, &f0);
        if step.abs() < 0.05 {
            break;
        }
        let next = (ev + step).clamp(0.0, ANCHOR_MAX_EV);
        let mut x = [0.0; NS];
        x[0] = next;
        let Some(f) = render(&x) else { break };
        ev = next;
        f0 = f;
    }
    let mut at = |x: &Vector| {
        let mut v = *x;
        v[0] += ev;
        render(&v)
    };
    let mut x = solve_from(pipe, iso, curve_free, ev > 0.0, &f0, &mut at)?;
    x[0] += ev;
    Some(snapped(&x))
}

/// Largest exposure lift of the anchor (EV).
const ANCHOR_MAX_EV: f64 = 4.0;
/// Renderings at most for the anchor.
const ANCHOR_RENDERS: usize = 4;
/// Mean L* below which the anchor lifts, and the mean L* it lifts to (the regression adds its few points on top).
const ANCHOR_BELOW: f64 = 30.0;
/// The anchor only acts on real underexposure: the 99.5 % L* of the starting rendering must lie below this as well
/// (a dark scene with bright parts, night or low key, keeps the regression's result).
const ANCHOR_TOP_BELOW: f64 = 60.0;
const ANCHOR_AIM: f64 = 42.0;
/// Highlight limits of the anchor: the 99.5 % L* may rise up to this value (or stays where it already is), and at
/// most this share of pixels (%) may newly reach white. A small specular highlight or sun (< 0.5 %) does not
/// hold the photo back.
const ANCHOR_P995: f64 = 97.0;
const ANCHOR_NEW_CLIP: f64 = 0.5;

/// Relative luminance Y (0 … 1) of an L* value.
fn y_of(l: f64) -> f64 {
    let f = (l.clamp(0.0, 100.0) + 16.0) / 116.0;
    if f > 6.0 / 29.0 { f * f * f } else { 3.0 * (6.0f64 / 29.0).powi(2) * (f - 4.0 / 29.0) }
}

/// Exposure step (EV) of the anchor from the features of the starting rendering `start` and of the current one
/// `cur`: lift the mean brightness to [`ANCHOR_AIM`] when the photo started darker than [`ANCHOR_BELOW`], limited by
/// the highlights (99.5 % L* and the share of clipped pixels). Negative when the last step overshot the highlight
/// limit (takes part of it back). Only dark photos are lifted; bright ones are left to the regression.
pub fn anchor_step(start: &Features, cur: &Features) -> f64 {
    if start[0] >= ANCHOR_BELOW || start[5] >= ANCHOR_TOP_BELOW {
        return 0.0;
    }
    let clip_limit = start[7] + ANCHOR_NEW_CLIP;
    let p_limit = ANCHOR_P995.max(start[5]);
    // over a limit: back off in proportion (tone curve shoulder: roughly 1 EV per 10 L* near white)
    if cur[7] > clip_limit + 0.05 {
        return -((cur[7] / clip_limit.max(0.1)).log2() * 0.5).clamp(0.1, 1.0);
    }
    let up = (y_of(ANCHOR_AIM) / y_of(cur[0]).max(1e-4)).log2();
    let room = if cur[5] >= p_limit { 0.0 } else { (y_of(p_limit) / y_of(cur[5]).max(1e-4)).log2() };
    up.min(room).max(0.0)
}

/// The joint solve from the measurement `f0` of the starting rendering (see [`solve`]).
/// `anchored`: the exposure was lifted; then contrast does not flatten the lifted photo further, the shadows are not
/// pushed back down (a dark photo keeps its opened shadows) and blacks only go down, to real black points.
fn solve_from(pipe: Pipeline, iso: f64, curve_free: bool, anchored: bool, f0: &Features, render: &mut dyn FnMut(&Vector) -> Option<Features>) -> Option<Vector> {
    let f0 = *f0;
    let t = target(&f0);
    let (mut lo, mut hi) = bounds(pipe, iso, curve_free);
    if anchored {
        lo[1] = lo[1].max(0.0);
        lo[3] = lo[3].max(0.0);
        hi[5] = hi[5].min(0.0);
    }
    let mut j = jacobian(pipe);
    let x1 = snapped(&solve_linear(&f0, &j, &t, &lo, &hi));
    let Some(f1) = render(&x1) else { return Some(x1) };
    // secant correction of the sensitivities along the step (scaled by the slider ranges so that small sliders
    // like the black point are not drowned)
    let scale: Vector = std::array::from_fn(|a| (HI[a] - LO[a]).max(1e-6));
    let xs: Vector = std::array::from_fn(|a| x1[a] / scale[a]);
    let norm: f64 = xs.iter().map(|v| v * v).sum();
    if norm > 1e-9 {
        for k in 0..NF {
            let pred: f64 = (0..NS).map(|a| j[k][a] * x1[a]).sum();
            let miss = (f1[k] - f0[k]) - pred;
            for a in 0..NS {
                j[k][a] += miss * xs[a] / norm / scale[a];
            }
        }
    }
    Some(snapped(&solve_linear(&f0, &j, &t, &lo, &hi)))
}

/// Rounded to the slider steps (exposure 0.05 EV, black point 0.005, the others 0.01); no "-0".
pub fn snapped(x: &Vector) -> Vector {
    std::array::from_fn(|a| {
        let step = match a {
            0 => 0.05,
            8 | 9 => 0.005,
            _ => 0.01,
        };
        let v = (x[a] / step).round() * step;
        if v == 0.0 { 0.0 } else { v }
    })
}

/// Whether the photo's point curve is free for the automatic black point: no curve, or only the black-point curve
/// an earlier "Auto" set.
pub fn curve_free(s: &Settings) -> bool {
    let c = &s.tone_curve;
    let own = |p: &crate::curve::Points| crate::curve::is_identity(p);
    own(&c.red) && own(&c.green) && own(&c.blue) && (own(&c.rgb) || is_black_point_curve(&c.rgb))
}

/// The two-point end-point curve an earlier "Auto" set.
fn is_black_point_curve(p: &crate::curve::Points) -> bool {
    p.len() == 2 && p[0][1] == 0.0 && p[0][0] <= 0.2 && p[1][1] == 1.0 && p[1][0] >= 0.3
}

/// Settings for one analysis rendering: the slider vector applied, black point left out (it acts on the
/// rendered values, see [`black_point`]), Fill Light off.
pub fn probe_settings(base: &Settings, x: &Vector) -> Settings {
    let mut s = base.clone();
    set_sliders(&mut s, x);
    if curve_free(base) {
        s.tone_curve.rgb.clear();
    }
    s
}

fn set_sliders(s: &mut Settings, x: &Vector) {
    s.exposure = x[0];
    s.contrast = x[1];
    s.highlight = x[2];
    s.shadow = x[3];
    s.fill_light = 0.0;
    s.raw.whites = x[4] as f32;
    s.raw.blacks = x[5] as f32;
    s.vibrance = x[6] as f32;
    s.saturation = x[7] as f32;
}

/// Apply a solved vector to the settings (the black point as a two-point RGB curve when the curve is free).
pub fn apply(x: &Vector, s: &mut Settings) {
    let free = curve_free(s);
    set_sliders(s, x);
    if free {
        let white = white_of(x);
        s.tone_curve.rgb = if x[8] > 0.0 || white < 1.0 { vec![[x[8] as f32, 0.0], [white as f32, 1.0]] } else { Vec::new() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The linear model reaches its target when it can: with the true sensitivities the second solve lands on the
    /// target within the tolerances, and every value stays inside its bounds.
    #[test]
    fn solve_reaches_a_linear_target_inside_the_bounds() {
        let j = jacobian(Pipeline::Raw);
        let f0: Features = [40.0, 10.0, 75.0, 22.0, 2.0, 85.0, 15.0, 0.0, 0.0, 1.0];
        let mut render = |x: &Vector| -> Option<Features> { Some(std::array::from_fn(|k| f0[k] + (0..NS).map(|a| j[k][a] * x[a]).sum::<f64>())) };
        let x = solve(Pipeline::Raw, 100.0, true, &mut render).unwrap();
        let (lo, hi) = bounds(Pipeline::Raw, 100.0, true);
        for a in 0..NS {
            assert!(x[a] >= lo[a] - 1e-9 && x[a] <= hi[a] + 1e-9, "{} {}", SLIDERS[a], x[a]);
        }
        let f = render(&x).unwrap();
        let t = target(&f0);
        assert!((f[0] - t[0]).abs() < 1.5, "mean L* {} vs {}", f[0], t[0]);
        assert!(f[6] > f0[6], "more colour");
    }

    /// Sigma has no whites/blacks; a photo's own curve keeps the black point at 0.
    #[test]
    fn bounds_follow_pipeline_and_curve() {
        let (lo, hi) = bounds(Pipeline::Sigma, 100.0, false);
        assert_eq!((lo[4], hi[4], lo[5], hi[5], hi[8]), (0.0, 0.0, 0.0, 0.0, 0.0));
        let mut s = Settings::default();
        assert!(curve_free(&s));
        apply(&[0.0, 0.1, 0.0, 0.0, 0.0, 0.0, 0.2, 0.0, 0.02, 0.0], &mut s);
        assert_eq!(s.tone_curve.rgb, vec![[0.02, 0.0], [1.0, 1.0]]);
        assert!(curve_free(&s), "the automatic black point may be replaced by the next Auto");
        s.tone_curve.rgb = vec![[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]];
        assert!(!curve_free(&s));
    }

    fn l_of(y: f64) -> f64 {
        if y > 216.0 / 24389.0 { 116.0 * y.cbrt() - 16.0 } else { 24389.0 / 27.0 * y }
    }

    /// A photo whose brightness follows the exposure (scene-linear, no tone curve): mean, 10/90 % and 0.5/99.5 % L*
    /// from linear luminances scaled by 2^ev, clipping once the 99.5 % passes white. The other sliders act through the
    /// fixed matrix.
    fn scene(mean_y: f64, p995_y: f64) -> impl FnMut(&Vector) -> Option<Features> {
        let j = jacobian(Pipeline::Raw);
        move |x: &Vector| {
            let g = x[0].exp2();
            let top = (p995_y * g).min(1.0);
            let mut f: Features = [l_of(mean_y * g), l_of(mean_y * g * 0.3), l_of(mean_y * g * 2.5), 20.0, l_of(mean_y * g * 0.02), l_of(top), 10.0, if p995_y * g > 1.0 { 2.0 } else { 0.0 }, 0.0, 1.0];
            for k in 0..NF {
                f[k] += (1..NS).map(|a| j[k][a] * x[a]).sum::<f64>();
            }
            Some(f)
        }
    }

    /// The low-key path: a far underexposed photo (mean L* ≈ 15, highlights at L* ≈ 42) is lifted by more than 2 EV,
    /// without flattening contrast or lifting blacks; the regression alone gave +0.45.
    #[test]
    fn anchor_lifts_a_dark_photo_strongly() {
        let mut r = scene(0.019, 0.13);
        let start = r(&[0.0; NS]).unwrap();
        let x = anchored(Pipeline::Raw, 100.0, true, &start, &mut r).unwrap();
        assert!(x[0] >= 2.0 && x[0] <= 3.5, "exposure {}", x[0]);
        assert!(x[1] >= 0.0 && x[3] >= 0.0 && x[5] <= 0.0, "contrast {} shadows {} blacks {}", x[1], x[3], x[5]);
    }

    /// Bright photos (snow, mean L* ≈ 70) and photos whose highlights already reach white are not lifted by the
    /// anchor.
    #[test]
    fn bright_or_clipped_photo_is_not_anchored() {
        let start: Features = [70.0, 50.0, 90.0, 15.0, 20.0, 98.0, 5.0, 0.0, 0.0, 1.0];
        assert_eq!(anchor_step(&start, &start), 0.0);
        let backlit: Features = [25.0, 5.0, 60.0, 25.0, 1.0, 99.0, 10.0, 3.0, 0.0, 1.0];
        assert_eq!(anchor_step(&backlit, &backlit), 0.0);
        let x = solve(Pipeline::Raw, 100.0, true, &mut scene(0.42, 0.9)).unwrap();
        assert!(x[0] <= 1.0, "exposure {}", x[0]);
    }

    /// The highlights limit the lift: a dark photo with a bright window just below white rises only a little, and a
    /// step that clipped too much is partly taken back.
    #[test]
    fn highlights_limit_the_anchor() {
        let start: Features = [20.0, 5.0, 45.0, 20.0, 1.0, 55.0, 10.0, 0.0, 0.0, 1.0];
        let near_white: Features = [35.0, 10.0, 80.0, 20.0, 2.0, 95.0, 10.0, 0.0, 0.0, 1.0];
        let step = anchor_step(&start, &near_white);
        assert!(step > 0.0 && step < 0.3, "{step}");
        let night: Features = [15.0, 3.0, 40.0, 20.0, 1.0, 75.0, 10.0, 0.1, 0.0, 1.0];
        assert_eq!(anchor_step(&night, &night), 0.0, "bright parts: no anchor");
        let over: Features = [40.0, 15.0, 80.0, 20.0, 3.0, 100.0, 10.0, 3.0, 0.0, 1.0];
        assert!(anchor_step(&start, &over) < 0.0);
    }

    /// Levels stretch from the measured channel ends (numbers of the test photos, neutral rendering): the snowy
    /// village uses only 1 … 44 % of the range and is stretched fully, a normal landscape (3 … 99.6 %) only a little,
    /// a photo spanning its range not at all.
    #[test]
    fn levels_plan_scales_with_the_unused_range() {
        let f = |lo: f64, hi: f64| -> Features { [30.0, 10.0, 60.0, 20.0, 2.0, 80.0, 10.0, 0.0, lo, hi] };
        let snow = levels_plan(&f(0.012, 0.439)).unwrap();
        assert_eq!((snow.black, snow.white, snow.strength), (0.012, 0.439, 1.0));
        let normal = levels_plan(&f(0.027, 0.996)).unwrap();
        assert!(normal.strength > 0.1 && normal.strength < 0.3, "{normal:?}");
        assert_eq!(levels_plan(&f(0.0, 1.0)), None);
        assert_eq!(levels_plan(&f(0.004, 0.99)), None);
    }

    /// Low key: the stretched low-key X3F stays at mean L* 6.4, night (17.6), dark still life (23.6) and snow (34.1)
    /// do not.
    #[test]
    fn low_key_is_dark_after_the_stretch() {
        let f = |l: f64| -> Features { [l, 1.0, 20.0, 10.0, 0.0, 70.0, 5.0, 0.0, 0.0, 1.0] };
        assert!(is_low_key(&f(6.4)));
        for l in [17.6, 23.6, 34.1] {
            assert!(!is_low_key(&f(l)), "{l}");
        }
    }

    /// The stretch fades the regression out and the curve in; at full strength only the curve is left.
    #[test]
    fn blend_fades_regression_and_curve() {
        let mut reg = [0.0; NS];
        reg[0] = 0.4;
        reg[5] = -0.3;
        let full = blend(&reg, &Levels { black: 0.02, white: 0.5, strength: 1.0 });
        assert_eq!((full[0], full[5], full[8], full[9]), (0.0, 0.0, 0.02, 0.5));
        let half = blend(&reg, &Levels { black: 0.02, white: 0.5, strength: 0.5 });
        assert!((half[0] - 0.2).abs() < 1e-9 && (half[9] - 0.75).abs() < 1e-9 && (half[8] - 0.01).abs() < 1e-9);
        let mut s = Settings::default();
        apply(&full, &mut s);
        assert_eq!(s.tone_curve.rgb, vec![[0.02, 0.0], [0.5, 1.0]]);
        assert!(curve_free(&s), "the automatic end points may be replaced by the next Auto");
    }

    #[test]
    fn features_of_grey_and_end_points() {
        let f = features(std::iter::repeat_n([0.5f32; 3], 1000)).unwrap();
        assert!((f[0] - 53.4).abs() < 0.3 && f[3] < 0.1 && f[6] < 0.1, "{f:?}");
        let mut x = [0.0; NS];
        x[8] = 0.04;
        assert_eq!(end_points(0.02, &x), 0.0);
        assert!((end_points(0.52, &x) - 0.5).abs() < 1e-6);
        x[9] = 0.5;
        assert_eq!(end_points(0.6, &x), 1.0);
    }
}
