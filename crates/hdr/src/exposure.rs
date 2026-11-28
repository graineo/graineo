//! Exposure factors: for neighbouring frames (sorted by exposure) the median of the ratios of well-exposed proxy
//! pixels after alignment, chained to the reference. EXIF serves only as a plausibility check: a measurement more than
//! 0.3 EV away from EXIF (or too little overlap) falls back to EXIF with a warning. With neither a measurement nor
//! EXIF the step is unknown: the frames count as equally exposed (factor 1) and the plan says so.

use crate::align::Warp;
use crate::frames::Frame;
use rayon::prelude::*;

/// Deviation from EXIF (EV) above which the measured factor is not trusted.
pub const EXIF_TOLERANCE_EV: f64 = 0.3;

/// Proxy coordinates of the reference → proxy coordinates of the frame.
#[inline]
pub fn proxy_map(warp: &Warp, x: f64, y: f64, w: usize, h: usize) -> (f64, f64) {
    warp.apply(x, y, w as f64 / 2.0, h as f64 / 2.0, w.max(h) as f64 / 2.0)
}

/// Median of `dark / bright` over proxy pixels where the brighter frame is unsaturated (< 0.85 of clip) and above 2 %
/// of white, and the darker frame above its noise floor. `None` if fewer than 0.5 % of the samples qualify.
pub fn pair_ratio(b: &Frame, wb_: &Warp, d: &Frame, wd: &Warp) -> Option<f64> {
    let (w, h) = (b.g.w, b.g.h);
    if w < 40 || h < 40 {
        return None;
    }
    let mut q: Vec<f64> = (16..h - 16)
        .into_par_iter()
        .step_by(2)
        .flat_map_iter(|y| {
            let mut v = Vec::new();
            for x in (16..w - 16).step_by(2) {
                let (xb, yb) = proxy_map(wb_, x as f64, y as f64, w, h);
                let (xd, yd) = proxy_map(wd, x as f64, y as f64, w, h);
                let (Some(bv), Some(bm), Some(dv)) = (b.g.sample(xb, yb), b.mx.sample_max(xb, yb), d.g.sample(xd, yd)) else { continue };
                if bm >= 0.85 || bv < 0.02 || dv < 0.004 {
                    continue;
                }
                v.push(dv as f64 / bv as f64);
            }
            v
        })
        .collect();
    let total = ((h - 32) / 2) * ((w - 32) / 2);
    if q.len() * 200 < total {
        return None;
    }
    let m = q.len() / 2;
    q.select_nth_unstable_by(m, |a, b| a.total_cmp(b));
    Some(q[m])
}

/// One step of the chain (from the brighter to the darker neighbour).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Step {
    /// measured ratio dark/bright (`None`: too little overlap)
    pub measured: Option<f64>,
    /// EXIF ratio (`None`: EXIF incomplete)
    pub exif: Option<f64>,
    /// used ratio (1.0 when neither a measurement nor EXIF exists)
    pub used: f64,
    /// EXIF was used although a measurement existed (deviation > [`EXIF_TOLERANCE_EV`]) or none was possible.
    /// `false` when there was no EXIF to fall back to (`measured` and `exif` both `None`).
    pub fell_back: bool,
}

/// Exposure factor per frame relative to the reference (`k[ref] = 1`, brighter frames > 1). `order`: frame indices
/// dark → bright; `warps[i]`: warp of frame i onto the reference.
pub fn factors(frames: &[Frame], warps: &[Warp], order: &[usize], reference: usize) -> (Vec<f64>, Vec<Step>) {
    let n = frames.len();
    let mut steps = Vec::with_capacity(n.saturating_sub(1));
    // step[j] = exposure(order[j-1]) / exposure(order[j])  (dark / bright)
    let mut step = vec![1f64; n];
    for j in 1..n {
        let (bi, di) = (order[j], order[j - 1]);
        let measured = pair_ratio(&frames[bi], &warps[bi], &frames[di], &warps[di]).filter(|r| r.is_finite() && *r > 0.0);
        let exif = match (frames[bi].exif, frames[di].exif) {
            (Some(x), Some(y)) if x > 0.0 => Some(y / x),
            _ => None,
        };
        let (used, fell_back) = match (measured, exif) {
            (Some(r), Some(q)) if (r / q).log2().abs() < EXIF_TOLERANCE_EV => (r, false),
            (Some(_), Some(q)) => (q, true),
            (Some(r), None) => (r, false),
            (None, Some(q)) => (q, true),
            // nothing known: equal exposure is assumed, and no EXIF fallback took place
            (None, None) => (1.0, false),
        };
        step[j] = used;
        steps.push(Step { measured, exif, used, fell_back });
    }
    let pos_ref = order.iter().position(|&i| i == reference).unwrap_or(0);
    let mut ks = vec![1f64; n];
    for j in 0..n {
        let mut k = 1.0;
        if j < pos_ref {
            for s in &step[j + 1..=pos_ref] {
                k *= s;
            }
        } else {
            for s in &step[pos_ref + 1..=j] {
                k /= s;
            }
        }
        ks[order[j]] = k;
    }
    (ks, steps)
}

// ------------------------------------------------------------------------------------------------------------------
// Foveon: one factor per layer
//
// The three layers of a Foveon pixel need not scale by exactly the same factor between two exposures: measured on DP2
// Merrill brackets, the top layer of a 1/1600 s frame received about 3 % more light relative to the other two than at
// longer times, independent of brightness (a shutter effect). With one factor per frame the colour of the highlight
// transition then depends on which frames contribute there. Where the frames carry all three layers at every pixel,
// the step between neighbouring frames is therefore also measured per layer, in the range where the merge switches
// frames (the brighter frame from [`LAYER_LO`] up to [`LAYER_HI`] of its clip level), and used only when the
// measurement is solid; otherwise the common factor stays.

/// Brighter frame: lower end of the measuring range (value of the layer), and the fallback when it holds too few samples.
pub const LAYER_LO: f32 = 0.2;
pub const LAYER_LO_FALLBACK: f32 = 0.08;
/// Brighter frame: the largest value of the layer within ±2 px stays below this fraction of its clip level.
pub const LAYER_HI: f32 = 0.75;
/// Darker frame: the layer above this value.
pub const LAYER_DARK_MIN: f32 = 0.02;
/// Fewest samples per layer and step (sample grid every [`LAYER_STRIDE`] px).
pub const LAYER_MIN_SAMPLES: usize = 2000;
pub const LAYER_STRIDE: usize = 4;
/// Largest half-width of the 95 % confidence interval of the median, relative.
pub const LAYER_MAX_CI: f64 = 0.004;
/// Largest difference between the medians of the darker and the brighter half of the samples (relative): a layer
/// factor that depends on brightness is no factor (a black level that is off by a few counts shows this way; measured
/// on DP2 Merrill brackets: 0.0–0.4 % for sound frames, 1.1 % for a frame whose black level is off by 4–6 counts).
pub const LAYER_MAX_SPLIT: f64 = 0.0075;
/// Largest deviation of a layer factor from the common factor (per step and for the chained factor of a frame).
pub const LAYER_LIMIT: f64 = 0.08;

/// Measurement of one layer between two neighbouring frames.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LayerMeasure {
    /// median of dark / bright
    pub ratio: f64,
    pub n: usize,
    /// half-width of the 95 % confidence interval of the median, relative
    pub ci: f64,
    /// difference of the medians of the darker and the brighter half of the samples, relative
    pub split: f64,
    /// lower end of the measuring range used ([`LAYER_LO`] or [`LAYER_LO_FALLBACK`])
    pub lo: f32,
}

/// One step of the chain, per layer.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LayerStep {
    /// per layer (`None`: too few samples)
    pub measured: [Option<LayerMeasure>; 3],
    /// used step per layer relative to the common step (1 = the common factor)
    pub used: [f64; 3],
    /// why the common step was kept (`None`: the layer steps are used)
    pub fallback: Option<String>,
}

#[inline]
fn bilinear(pl: &[[f32; 3]], w: usize, x: f64, y: f64) -> [f32; 3] {
    let (x0, y0) = (x as usize, y as usize);
    let (fx, fy) = ((x - x0 as f64) as f32, (y - y0 as f64) as f32);
    let (p00, p10, p01, p11) = (pl[y0 * w + x0], pl[y0 * w + x0 + 1], pl[(y0 + 1) * w + x0], pl[(y0 + 1) * w + x0 + 1]);
    std::array::from_fn(|c| (p00[c] * (1.0 - fx) + p10[c] * fx) * (1.0 - fy) + (p01[c] * (1.0 - fx) + p11[c] * fx) * fy)
}

/// Statistics of one layer from `(bright / dark, bright value)` samples (any order).
fn layer_stats(mut s: Vec<(f32, f32)>, lo: f32) -> Option<LayerMeasure> {
    let n = s.len();
    if n < LAYER_MIN_SAMPLES {
        return None;
    }
    let median = |v: &mut [f32]| {
        let m = v.len() / 2;
        v.select_nth_unstable_by(m, |a, b| a.total_cmp(b));
        v[m] as f64
    };
    // the darker and the brighter half of the samples
    let mb = n / 2;
    s.select_nth_unstable_by(mb, |a, b| a.1.total_cmp(&b.1));
    let mut lower: Vec<f32> = s[..mb].iter().map(|p| p.0).collect();
    let mut upper: Vec<f32> = s[mb..].iter().map(|p| p.0).collect();
    let (m1, m2) = (median(&mut lower), median(&mut upper));
    let mut r: Vec<f32> = s.iter().map(|p| p.0).collect();
    r.sort_unstable_by(|a, b| a.total_cmp(b));
    let med = r[n / 2] as f64;
    if !(med.is_finite() && med > 0.0) {
        return None;
    }
    // order statistics of the median: ranks n/2 ± 1.96·√n/2
    let half = 0.98 * (n as f64).sqrt();
    let (il, ih) = (((n as f64 / 2.0) - half).floor().max(0.0) as usize, (((n as f64 / 2.0) + half).ceil() as usize).min(n - 1));
    let ci = (r[ih] - r[il]) as f64 / 2.0 / med;
    Some(LayerMeasure { ratio: 1.0 / med, n, ci, split: (m1 / m2 - 1.0).abs(), lo })
}

/// Per layer: median of `dark / bright` over samples on a grid of the reference where the brighter frame's layer lies in
/// the measuring range and the darker frame's above [`LAYER_DARK_MIN`] (both aligned, bilinear). Foveon frames only.
pub fn layer_pair(b: &Frame, wb_: &Warp, d: &Frame, wd: &Warp) -> [Option<LayerMeasure>; 3] {
    let (Some(pb), Some(pd)) = (b.planar.as_deref(), d.planar.as_deref()) else { return [None; 3] };
    let (w, h) = (b.w, b.h);
    if w < 64 || h < 64 || d.w != w || d.h != h || pb.len() < w * h || pd.len() < w * h {
        return [None; 3];
    }
    let (cx, cy, cs) = (w as f64 / 2.0, h as f64 / 2.0, w.max(h) as f64 / 2.0);
    let clip = b.clip;
    let inside = |x: f64, y: f64| x >= 3.0 && y >= 3.0 && x < (w - 4) as f64 && y < (h - 4) as f64;
    let samples: Vec<[Vec<(f32, f32)>; 3]> = (16..h - 16)
        .into_par_iter()
        .step_by(LAYER_STRIDE)
        .map(|y| {
            let mut out: [Vec<(f32, f32)>; 3] = Default::default();
            for x in (16..w - 16).step_by(LAYER_STRIDE) {
                let (xb, yb) = wb_.apply(x as f64, y as f64, cx, cy, cs);
                let (xd, yd) = wd.apply(x as f64, y as f64, cx, cy, cs);
                if !inside(xb, yb) || !inside(xd, yd) {
                    continue;
                }
                let bv = bilinear(pb, w, xb, yb);
                let dv = bilinear(pd, w, xd, yd);
                // largest value of each layer of the brighter frame within ±2 px
                let (xi, yi) = (xb.round() as usize, yb.round() as usize);
                let mut mx = [0f32; 3];
                for yy in yi - 2..=yi + 2 {
                    for p in &pb[yy * w + xi - 2..=yy * w + xi + 2] {
                        for c in 0..3 {
                            mx[c] = mx[c].max(p[c]);
                        }
                    }
                }
                for c in 0..3 {
                    if bv[c] >= LAYER_LO_FALLBACK && mx[c] < LAYER_HI * clip[c] && dv[c] > LAYER_DARK_MIN {
                        out[c].push((bv[c] / dv[c], bv[c]));
                    }
                }
            }
            out
        })
        .collect();
    std::array::from_fn(|c| {
        let all: Vec<(f32, f32)> = samples.iter().flat_map(|s| s[c].iter().copied()).collect();
        let upper: Vec<(f32, f32)> = all.iter().copied().filter(|p| p.1 >= LAYER_LO).collect();
        if upper.len() >= LAYER_MIN_SAMPLES {
            layer_stats(upper, LAYER_LO)
        } else {
            layer_stats(all, LAYER_LO_FALLBACK)
        }
    })
}

/// Turned off for comparisons with `GRAINEO_HDR_LAYER_FACTORS=0`.
pub fn layer_factors_enabled() -> bool {
    std::env::var("GRAINEO_HDR_LAYER_FACTORS").as_deref() != Ok("0")
}

/// Whether the measured layer steps of one step of the chain can be used (`Err`: why not); `Ok`: each layer's step
/// relative to the common step.
fn judge(m: &[Option<LayerMeasure>; 3], common: &Step) -> Result<[f64; 3], String> {
    if common.measured.is_none() || common.fell_back {
        return Err("common step not measured".into());
    }
    let mut rel = [1f64; 3];
    for c in 0..3 {
        let Some(l) = m[c] else { return Err(format!("layer {c}: fewer than {LAYER_MIN_SAMPLES} samples")) };
        if l.ci > LAYER_MAX_CI {
            return Err(format!("layer {c}: confidence ±{:.2} %", l.ci * 100.0));
        }
        if l.split > LAYER_MAX_SPLIT {
            return Err(format!("layer {c}: darker and brighter half differ by {:.2} %", l.split * 100.0));
        }
        rel[c] = l.ratio / common.used;
        if (rel[c] - 1.0).abs() > LAYER_LIMIT {
            return Err(format!("layer {c}: {:+.2} % from the common factor", (rel[c] - 1.0) * 100.0));
        }
    }
    Ok(rel)
}

/// Factor per layer relative to the common factor of each frame (`k_layer = k · f[layer]`, the reference `[1; 3]`),
/// chained like [`factors`] from the steps between neighbours. `None` when the frames do not all carry three layers
/// per pixel or no step could be measured per layer: then one factor per frame, as for mosaic sensors.
pub fn layer_factors(frames: &[Frame], warps: &[Warp], order: &[usize], reference: usize, steps: &[Step]) -> (Option<Vec<[f64; 3]>>, Vec<LayerStep>) {
    let n = frames.len();
    if n < 2 || steps.len() + 1 != n || !frames.iter().all(|f| f.planar.as_ref().is_some_and(|p| !p.is_empty())) || !layer_factors_enabled() {
        return (None, Vec::new());
    }
    let mut out = Vec::with_capacity(n - 1);
    // rel[j]: layer step / common step between order[j-1] (dark) and order[j] (bright)
    let mut rel = vec![[1f64; 3]; n];
    for j in 1..n {
        let (bi, di) = (order[j], order[j - 1]);
        let m = layer_pair(&frames[bi], &warps[bi], &frames[di], &warps[di]);
        let (used, fallback) = match judge(&m, &steps[j - 1]) {
            Ok(r) => (r, None),
            Err(why) => ([1.0; 3], Some(why)),
        };
        rel[j] = used;
        out.push(LayerStep { measured: m, used, fallback });
    }
    if out.iter().all(|s| s.fallback.is_some()) {
        return (None, out);
    }
    let pos_ref = order.iter().position(|&i| i == reference).unwrap_or(0);
    let mut f = vec![[1f64; 3]; n];
    for j in 0..n {
        let mut k = [1f64; 3];
        for c in 0..3 {
            if j < pos_ref {
                for s in &rel[j + 1..=pos_ref] {
                    k[c] *= s[c];
                }
            } else {
                for s in &rel[pos_ref + 1..=j] {
                    k[c] /= s[c];
                }
            }
            k[c] = k[c].clamp(1.0 - LAYER_LIMIT, 1.0 + LAYER_LIMIT);
        }
        f[order[j]] = k;
    }
    (Some(f), out)
}
