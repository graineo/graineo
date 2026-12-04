//! Highlight reconstruction "inpaint opposed" on mosaic data (Bayer and X-Trans).
//!
//! Origin: Rust port of `_process_opposed()` and `_calc_refavg()` from **darktable**
//! `src/iop/hlreconstruct/opposed.c` and `segbased.c` (master, retrieved 2026-10-27),
//! license **GPL-3.0-or-later**, Copyright (C) 2022-2026 darktable developers
//! (method by garagecoder, Iain and Hanno Schwalm).
//!
//! Idea: for a blown channel, the mean of the two *other* channels in the
//! 3×3 neighborhood (averaged in cube-root space) is a good estimate. A global
//! chrominance correction from the unclipped photosites right next to blown
//! areas compensates color casts. Result: values above the white point (highlights get
//! detail/color instead of ending hard at 1).
//!
//! Changes: Rust/rayon instead of C/OpenMP, no hash/GUI cache, no "late correction"
//! (correction factor 1), mask in 3×3 superpixels as in the original.

use rayon::prelude::*;

/// darktable `highlights_clip_magics[OPPOSED]`
const CLIP_MAGIC: f32 = 0.987;

#[inline]
fn cube(x: f32) -> f32 {
    x * x * x
}

/// Highlight reconstruction method of the mosaic stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// "inpaint opposed" ([`opposed`]): the standard.
    #[default]
    Opposed,
    /// "inpaint opposed" refined by the segmentation-based method for large blown areas ([`crate::highlights_seg`]).
    Segments,
}

impl Mode {
    pub fn to_u8(self) -> u8 {
        match self {
            Mode::Opposed => 0,
            Mode::Segments => 1,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        if v == 1 {
            Mode::Segments
        } else {
            Mode::Opposed
        }
    }
}

/// Reconstruction with the chosen method (see [`Mode`]); `bayer`: Bayer pattern (else X-Trans). Returns the number of
/// blown photosites; with 0, `cfa` stays unchanged.
pub(crate) fn reconstruct(cfa: &mut [f32], w: usize, h: usize, wb: [f32; 3], mode: Mode, bayer: bool, color_at: &(impl Fn(usize, usize) -> usize + Sync)) -> usize {
    match mode {
        Mode::Opposed => opposed(cfa, w, h, wb, color_at),
        Mode::Segments => {
            let input = cfa.to_vec();
            let n = opposed_with(cfa, w, h, wb, color_at, true);
            if n > 0 {
                crate::highlights_seg::segments(&input, cfa, w, h, wb, bayer, color_at);
                if !legacy() {
                    neutralize_blown(cfa, w, h, wb, color_at);
                }
            }
            n
        }
    }
}

/// Highlight reconstruction for images that arrive already interpolated (linear DNG, Canon sRAW/mRAW): `px` is
/// white-balanced linear camera RGB whose colours saturate at `wb[c]`. The three colours of every pixel are laid out
/// side by side as a pseudo-mosaic (`R G B R G B …`, one image row per mosaic row), so every 3×3 window holds all
/// three colours of three vertically adjacent pixels and the mosaic methods ([`reconstruct`]: inpaint opposed, the
/// segmentation for large areas, the neutral lift) run unchanged. Returns the number of blown samples; with 0, `px`
/// stays unchanged. Values are never lowered.
pub fn reconstruct_rgb(px: &mut [[f32; 3]], w: usize, h: usize, wb: [f32; 3], mode: Mode) -> usize {
    if w == 0 || h == 0 || px.len() != w * h {
        return 0;
    }
    let clips = [CLIP_MAGIC * wb[0], CLIP_MAGIC * wb[1], CLIP_MAGIC * wb[2]];
    // cheap exit: nothing at the clip level
    if !px.par_iter().any(|p| (0..3).any(|c| p[c] >= clips[c])) {
        return 0;
    }
    let mut cfa: Vec<f32> = px.iter().flat_map(|p| p.iter().copied()).collect();
    let color_at = |x: usize, _y: usize| x % 3;
    let n = reconstruct(&mut cfa, 3 * w, h, wb, mode, false, &color_at);
    if n > 0 {
        px.par_iter_mut().zip(cfa.par_chunks(3)).for_each(|(p, v)| {
            for c in 0..3 {
                p[c] = p[c].max(v[c]);
            }
        });
    }
    n
}

/// `cfa`: white-balanced, normalized mosaic values (white point per color = `wb[c]`).
/// Returns the number of blown photosites; with 0, `cfa` stays unchanged.
/// Afterwards blown colours are lifted towards the brightest colour around them (see [`neutralize_blown`]).
pub(crate) fn opposed(cfa: &mut [f32], w: usize, h: usize, wb: [f32; 3], color_at: &(impl Fn(usize, usize) -> usize + Sync)) -> usize {
    let n = opposed_with(cfa, w, h, wb, color_at, true);
    if n > 0 && !legacy() {
        neutralize_blown(cfa, w, h, wb, color_at);
    }
    n
}

/// The highlight handling of the single-frame development ([`opposed`]: blown colours reconstructed from the others,
/// fully blown places neutral) on a normalised mosaic that is **not** white-balanced yet, whose colours saturate at
/// `clip[c]` (raw units, 1 = nominal white). `wb`: the white balance the picture is developed with. Values are never
/// lowered. Returns the number of blown photosites (0: the mosaic is unchanged). For merging exposure brackets:
/// where even the darkest frame is blown, the merge shows what a single RAW shows there.
pub fn reconstruct_mosaic(norm: &mut [f32], w: usize, h: usize, wb: [f32; 3], clip: [f32; 3], color_at: &(impl Fn(usize, usize) -> usize + Sync)) -> usize {
    if w == 0 || h == 0 || norm.len() != w * h {
        return 0;
    }
    // white-balanced values whose saturation per colour is wb[c]; the measured clip level lies a little below the
    // real pile-up (see the callers), so saturated photosites come out above the threshold of `opposed`
    let to: [f32; 3] = std::array::from_fn(|c| wb[c] / clip[c].max(1e-6));
    let mut cfa: Vec<f32> = norm.par_chunks(w).enumerate().flat_map_iter(|(y, row)| row.iter().enumerate().map(move |(x, v)| v * to[color_at(x, y)])).collect();
    let n = opposed(&mut cfa, w, h, wb, color_at);
    if n == 0 {
        return 0;
    }
    norm.par_chunks_mut(w).zip(cfa.par_chunks(w)).enumerate().for_each(|(y, (row, src))| {
        for (x, (o, v)) in row.iter_mut().zip(src).enumerate() {
            // (never lower than measured: the frame's own values stay where nothing was blown)
            *o = o.max(v / to[color_at(x, y)]);
        }
    });
    n
}

/// Test switch `GRAINEO_HL_LEGACY=1`: the highlight handling before 1.5 (demosaic input clipped at 1, chrominance map
/// sampled by nearest neighbour, no neutral lift) – for before/after comparisons only.
pub(crate) fn legacy() -> bool {
    static L: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *L.get_or_init(|| std::env::var("GRAINEO_HL_LEGACY").as_deref() == Ok("1"))
}

/// Neutral lift (see [`neutralize_blown`]): start/end for the own colour (share of its saturation `wb[c]` in the 3×3
/// neighbourhood) and start/end for the weakest colour of the neighbourhood (all three near saturation).
const OWN_FROM: f32 = 0.85;
const OWN_TO: f32 = 1.0;
const ALL_FROM: f32 = 0.6;
const ALL_TO: f32 = 0.95;

/// A blown colour is only known to be *at least* its clip level, and the reconstruction estimates it from the other
/// two colours, which may be lower bounds themselves. In white-balanced terms the clip levels differ per colour
/// (red/blue at their gain, green at 1), so a blown green below a brighter red *and* blue turns pink or magenta.
/// Two smooth lifts on the mosaic, never lowering a value:
/// - a colour at (or close to) its saturation is lifted to the middle of the three colour means of its 3×3
///   neighbourhood when it is the lowest: no blown colour stays below both others (no pink/magenta), while the
///   order of the unclipped colours, i.e. the hue (orange sunset: red > green > blue), is kept;
/// - where all three colours approach saturation the scene colour is unknown: lift towards the brightest mean
///   (neutral white, a lower bound of the scene).
///
/// Bayer and X-Trans (every 3×3 window holds all three colours); preview binning, CPU and GPU demosaic all see the
/// same values.
fn neutralize_blown(cfa: &mut [f32], w: usize, h: usize, wb: [f32; 3], color_at: &(impl Fn(usize, usize) -> usize + Sync)) {
    if w < 3 || h < 3 {
        return;
    }
    let src = cfa.to_vec();
    let inv = [1.0 / wb[0], 1.0 / wb[1], 1.0 / wb[2]];
    cfa.par_chunks_mut(w).enumerate().for_each(|(row, out)| {
        let (y0, y1) = (row.saturating_sub(1), (row + 2).min(h));
        for (col, o) in out.iter_mut().enumerate() {
            // cheap exit: the own value far below its saturation keeps the neighbourhood mean below the start
            let own = color_at(col, row);
            if src[row * w + col] * inv[own] < 0.5 * ALL_FROM {
                continue;
            }
            let (x0, x1) = (col.saturating_sub(1), (col + 2).min(w));
            let mut sum = [0f32; 3];
            let mut n = [0f32; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    let c = color_at(x, y);
                    sum[c] += src[y * w + x];
                    n[c] += 1.0;
                }
            }
            if n.iter().any(|k| *k == 0.0) {
                continue;
            }
            let mean = [sum[0] / n[0], sum[1] / n[1], sum[2] / n[2]];
            let ratio = [mean[0] * inv[0], mean[1] * inv[1], mean[2] * inv[2]];
            let k_own = ratio[own];
            if k_own <= OWN_FROM.min(ALL_FROM) {
                continue;
            }
            let smooth = |x: f32, a: f32, b: f32| {
                let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            };
            let top = mean[0].max(mean[1]).max(mean[2]);
            let low = mean[0].min(mean[1]).min(mean[2]);
            let mid = mean[0] + mean[1] + mean[2] - top - low;
            let mut v = *o;
            v += smooth(k_own, OWN_FROM, OWN_TO) * (mid - v).max(0.0);
            v += smooth(ratio[0].min(ratio[1]).min(ratio[2]), ALL_FROM, ALL_TO) * (top - v).max(0.0);
            *o = v;
        }
    });
}

/// Like [`opposed`]; `local = true` (the default): *local*
/// chrominance correction instead of a global one – mean per 3×3 superpixel, gaps
/// filled from the surroundings with a push-pull pyramid (own addition, not from darktable).
pub(crate) fn opposed_with(cfa: &mut [f32], w: usize, h: usize, wb: [f32; 3], color_at: &(impl Fn(usize, usize) -> usize + Sync), local: bool) -> usize {
    let clips = [CLIP_MAGIC * wb[0], CLIP_MAGIC * wb[1], CLIP_MAGIC * wb[2]];
    let mean = w / 3;
    let mh = h / 3;
    if mean < 8 || mh < 8 {
        return 0;
    }
    let msize = mean * mh;
    // mask per color (3×3 superpixels)
    let mut mask = vec![0u8; 6 * msize];
    let n_clipped: usize = {
        let (m0, _) = mask.split_at_mut(3 * msize);
        let rows: Vec<(usize, [Vec<u8>; 3])> = (0..mh)
            .into_par_iter()
            .map(|mrow| {
                let mut r: [Vec<u8>; 3] = [vec![0; mean], vec![0; mean], vec![0; mean]];
                let mut n = 0usize;
                for mcol in 0..mean {
                    for y in 3 * mrow..3 * mrow + 3 {
                        for x in 3 * mcol..3 * mcol + 3 {
                            let c = color_at(x, y);
                            if cfa[y * w + x] >= clips[c] {
                                r[c][mcol] = 1;
                                n += 1;
                            }
                        }
                    }
                }
                (n, r)
            })
            .collect();
        let mut n = 0;
        for (mrow, (k, r)) in rows.into_iter().enumerate() {
            n += k;
            for c in 0..3 {
                m0[c * msize + mrow * mean..c * msize + (mrow + 1) * mean].copy_from_slice(&r[c]);
            }
        }
        n
    };
    if n_clipped == 0 {
        return 0;
    }
    // expand the mask slightly (circle with radius ~3 superpixels)
    {
        let (src, dst) = mask.split_at_mut(3 * msize);
        dst.par_chunks_mut(mean).enumerate().for_each(|(ri, out)| {
            let c = ri / mh;
            let row = ri % mh;
            let m = &src[c * msize..(c + 1) * msize];
            for col in 0..mean {
                let safe = col >= 3 && row >= 3 && col < mean - 3 && row < mh - 3;
                out[col] = if safe { dilated(m, row * mean + col, mean) } else { m[row * mean + col] };
            }
        });
    }
    // chrominance correction from photosites just below the clip next to blown areas
    let lo = [0.2 * clips[0], 0.2 * clips[1], 0.2 * clips[2]];
    let cfa_ro: &[f32] = cfa;
    // per superpixel row in parallel: sum and count per color and superpixel (global = sum of these)
    let row_acc: Vec<[(Vec<f32>, Vec<f32>); 3]> = (0..mh)
        .into_par_iter()
        .map(|mr| {
            let mut z: [(Vec<f32>, Vec<f32>); 3] = std::array::from_fn(|_| (vec![0f32; mean], vec![0f32; mean]));
            for row in 3 * mr..3 * mr + 3 {
                for col in 0..mean * 3 {
                    let c = color_at(col, row);
                    let v = cfa_ro[row * w + col];
                    let k = col / 3;
                    if v < clips[c] && v > lo[c] && mask[(c + 3) * msize + mr * mean + k] != 0 {
                        z[c].0[k] += v - refavg(cfa_ro, w, h, row, col, color_at);
                        z[c].1[k] += 1.0;
                    }
                }
            }
            z
        })
        .collect();
    let chroma: [f32; 3] = std::array::from_fn(|c| {
        let s: f64 = row_acc.iter().flat_map(|z| z[c].0.iter()).map(|&v| v as f64).sum();
        let n: f64 = row_acc.iter().flat_map(|z| z[c].1.iter()).map(|&v| v as f64).sum();
        if n > 100.0 { (s / n) as f32 } else { 0.0 }
    });
    let map: Option<[Vec<f32>; 3]> = local.then(|| {
        let mut v: Vec<Vec<f32>> = (0..3usize)
            .into_par_iter()
            .map(|c| {
                // only superpixels with data contribute; without any data the global value is enough
                if row_acc.iter().all(|z| z[c].1.iter().all(|&k| k == 0.0)) {
                    return vec![chroma[c]; msize];
                }
                let sum: Vec<f32> = row_acc.iter().flat_map(|z| z[c].0.iter().copied()).collect();
                let n: Vec<f32> = row_acc.iter().flat_map(|z| z[c].1.iter().copied()).collect();
                push_pull(&sum, &n, mean, mh, chroma[c])
            })
            .collect();
        let b = v.pop().unwrap_or_default();
        let g = v.pop().unwrap_or_default();
        let r = v.pop().unwrap_or_default();
        [r, g, b]
    });
    // replace (compute on a copy so that neighbors are read unchanged)
    let src = cfa.to_vec();
    cfa.par_chunks_mut(w).enumerate().for_each(|(row, out)| {
        for (col, o) in out.iter_mut().enumerate() {
            let c = color_at(col, row);
            let v = src[row * w + col];
            if v >= clips[c] {
                let r = refavg(&src, w, h, row, col, color_at);
                let ch = match &map {
                    Some(k) if !legacy() => bilinear(&k[c], mean, mh, (col as f32 + 0.5) / 3.0 - 0.5, (row as f32 + 0.5) / 3.0 - 0.5),
                    Some(k) => k[c][(row / 3).min(mh - 1) * mean + (col / 3).min(mean - 1)],
                    None => chroma[c],
                };
                *o = v.max(r + ch);
            }
        }
    });
    n_clipped
}

/// Fill gaps of a sparsely populated map (sum, count) from coarser levels (push-pull);
/// without any data: `fallback`.
fn push_pull(sum: &[f32], n: &[f32], w: usize, h: usize, fallback: f32) -> Vec<f32> {
    if w <= 1 || h <= 1 {
        let (s, k) = (sum.iter().sum::<f32>(), n.iter().sum::<f32>());
        return vec![if k > 0.0 { s / k } else { fallback }; w * h];
    }
    let (w2, h2) = (w.div_ceil(2), h.div_ceil(2));
    let mut s2 = vec![0f32; w2 * h2];
    let mut n2 = vec![0f32; w2 * h2];
    for y in 0..h {
        for x in 0..w {
            s2[(y / 2) * w2 + x / 2] += sum[y * w + x];
            n2[(y / 2) * w2 + x / 2] += n[y * w + x];
        }
    }
    let coarse = push_pull(&s2, &n2, w2, h2, fallback);
    // per cell: own mean, pulled towards the coarser value when there is little data
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let g = if !legacy() { bilinear(&coarse, w2, h2, (x as f32 + 0.5) / 2.0 - 0.5, (y as f32 + 0.5) / 2.0 - 0.5) } else { coarse[(y / 2) * w2 + x / 2] };
            let k = n[i];
            if k <= 0.0 {
                g
            } else {
                let a = k / (k + 4.0);
                a * sum[i] / k + (1.0 - a) * g
            }
        })
        .collect()
}

/// Bilinear sample of a `w`×`h` map at `(x, y)` (cell centres at integer positions, clamped at the border).
fn bilinear(m: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let top = m[y0 * w + x0] * (1.0 - fx) + m[y0 * w + x1] * fx;
    let bot = m[y1 * w + x0] * (1.0 - fx) + m[y1 * w + x1] * fx;
    top * (1.0 - fy) + bot * fy
}

fn dilated(m: &[u8], i: usize, w1: usize) -> u8 {
    let at = |d: isize| m[(i as isize + d) as usize];
    let w1 = w1 as isize;
    if at(0) != 0 {
        return 1;
    }
    for d in [-w1 - 1, -w1, -w1 + 1, -1, 1, w1 - 1, w1, w1 + 1] {
        if at(d) != 0 {
            return 1;
        }
    }
    let (w2, w3) = (2 * w1, 3 * w1);
    let ring = [
        -w3 - 2, -w3 - 1, -w3, -w3 + 1, -w3 + 2,
        -w2 - 3, -w2 - 2, -w2 - 1, -w2, -w2 + 1, -w2 + 2, -w2 + 3,
        -w1 - 3, -w1 - 2, -w1 + 2, -w1 + 3,
        -3, -2, 2, 3,
        w1 - 3, w1 - 2, w1 + 2, w1 + 3,
        w2 - 3, w2 - 2, w2 - 1, w2, w2 + 1, w2 + 2, w2 + 3,
        w3 - 2, w3 - 1, w3, w3 + 1, w3 + 2,
    ];
    ring.iter().any(|&d| at(d) != 0) as u8
}

/// Mean of the two opposite colors in the 3×3 neighborhood (cube-root space), back to linear.
fn refavg(cfa: &[f32], w: usize, h: usize, row: usize, col: usize, color_at: &impl Fn(usize, usize) -> usize) -> f32 {
    let color = color_at(col, row);
    let mut mean = [0f32; 3];
    let mut cnt = [0f32; 3];
    let (y0, x0) = (row.saturating_sub(1), col.saturating_sub(1));
    let (y1, x1) = ((row + 2).min(h - 1), (col + 2).min(w - 1));
    for y in y0..y1 {
        for x in x0..x1 {
            let c = color_at(x, y);
            mean[c] += cfa[y * w + x].max(0.0);
            cnt[c] += 1.0;
        }
    }
    for c in 0..3 {
        mean[c] = if cnt[c] > 0.0 { (mean[c] / cnt[c]).cbrt() } else { 0.0 };
    }
    let r = [0.5 * (mean[1] + mean[2]), 0.5 * (mean[0] + mean[2]), 0.5 * (mean[0] + mean[1])];
    cube(r[color])
}

/// Synthetic test: overexpose the image by `ev` (mosaic × 2^ev, clipped at white
/// per color), reconstruct and compare with the true values – only photosites that
/// are blown only because of the overexposure. Result: (count, mean |log2| error
/// per photosite, mean color error |log2(R/G)| + |log2(B/G)| per 3×3 superpixel) for
/// global (darktable) and local.
pub fn check_synthetic(rf: &crate::RawFile, ev: f32) -> Option<[(usize, f32, f32); 2]> {
    let (mut norm, pat) = rf.mosaic_normalized().ok()?;
    let (w, h) = (rf.info.width, rf.info.height);
    let wb = rf.info.wb.unwrap_or([1.0; 3]);
    let color_at = move |x: usize, y: usize| pat[y % 6][x % 6] as usize;
    let s = ev.exp2();
    let mut true_vals = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let c = color_at(x, y);
            let v = norm[y * w + x] * wb[c];
            // already blown in the original → do not evaluate (NaN)
            true_vals[y * w + x] = if v >= CLIP_MAGIC * wb[c] { f32::NAN } else { v * s };
            norm[y * w + x] = (v * s).min(wb[c]);
        }
    }
    let mut out = [(0usize, 0f32, 0f32); 2];
    for (k, local) in [false, true].into_iter().enumerate() {
        let mut m = norm.clone();
        opposed_with(&mut m, w, h, wb, &color_at, local);
        let (mut n, mut e) = (0usize, 0f64);
        for i in 0..w * h {
            let c = color_at(i % w, i / w);
            if true_vals[i].is_finite() && norm[i] >= CLIP_MAGIC * wb[c] && true_vals[i] > 0.0 {
                n += 1;
                e += ((m[i].max(1e-6) / true_vals[i]).log2()).abs() as f64;
            }
        }
        // color per superpixel (only fully evaluable ones with at least one blown photosite)
        let (mut nf, mut ef) = (0usize, 0f64);
        for my in 0..h / 3 {
            for mx in 0..w / 3 {
                let mut a = [[0f64; 3]; 2];
                let (mut ok, mut clip) = (true, false);
                for y in 3 * my..3 * my + 3 {
                    for x in 3 * mx..3 * mx + 3 {
                        let i = y * w + x;
                        let c = color_at(x, y);
                        if !true_vals[i].is_finite() {
                            ok = false;
                        }
                        clip |= norm[i] >= CLIP_MAGIC * wb[c];
                        a[0][c] += true_vals[i] as f64;
                        a[1][c] += m[i] as f64;
                    }
                }
                if ok && clip && a[0].iter().all(|v| *v > 0.0) && a[1].iter().all(|v| *v > 0.0) {
                    let f = |q: &[f64; 3]| ((q[0] / q[1]).log2(), (q[2] / q[1]).log2());
                    let (t, r) = (f(&a[0]), f(&a[1]));
                    ef += (t.0 - r.0).abs() + (t.1 - r.1).abs();
                    nf += 1;
                }
            }
        }
        out[k] = (n, (e / n.max(1) as f64) as f32, (ef / nf.max(1) as f64) as f32);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic interpolated image: a bright orange lamp whose red clips first, then green, in its core all three.
    fn lamp(w: usize, h: usize, wb: [f32; 3]) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
        let scene: [f32; 3] = [1.0, 0.3, 0.15];
        let mut truth = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 - w as f32 / 2.0, y as f32 - h as f32 / 2.0);
                let k = 12.0 * (-(dx * dx + dy * dy) / (2.0 * 14.0f32.powi(2))).exp() + 0.1;
                truth.push(std::array::from_fn(|c| scene[c] * k));
            }
        }
        let clipped = truth.iter().map(|p| std::array::from_fn(|c| p[c].min(wb[c]))).collect();
        (truth, clipped)
    }

    #[test]
    fn interpolated_blown_highlights_get_a_plausible_colour_without_seams() {
        let (w, h) = (96, 96);
        let wb = [2.0, 1.0, 1.6];
        let (truth, clipped) = lamp(w, h, wb);
        let mut px = clipped.clone();
        let n = reconstruct_rgb(&mut px, w, h, wb, Mode::Segments);
        assert!(n > 0);
        let mut checked = 0;
        for i in 0..w * h {
            let (a, b, t) = (clipped[i], px[i], truth[i]);
            for c in 0..3 {
                assert!(b[c] >= a[c] - 1e-6, "never lowered at {i}");
                assert!(b[c].is_finite());
            }
            // red blown, green and blue still measured: the hue must stay orange (red > green > blue) and red must
            // come closer to the truth than the clipped value
            if a[0] >= CLIP_MAGIC * wb[0] && a[1] < 0.9 * wb[1] && a[2] < 0.9 * wb[2] {
                assert!(b[0] > b[1] && b[1] > b[2], "orange kept at {i}: {b:?}");
                assert!((b[0] - t[0]).abs() < (a[0] - t[0]).abs() + 1e-6, "red closer to the truth at {i}: {a:?} → {b:?} ({t:?})");
                checked += 1;
            }
            // never pink or magenta: a blown green may not stay below both red and blue
            if a[1] >= CLIP_MAGIC * wb[1] {
                assert!(b[1] >= 0.97 * b[0].min(b[2]), "no magenta at {i}: {b:?}");
            }
        }
        assert!(checked > 20, "{checked}");
        // no seams: neighbouring pixels differ by little more than in the truth (the lamp is smooth)
        let step = |v: &[[f32; 3]], i: usize, j: usize| (0..3).map(|c| (v[i][c] - v[j][c]).abs()).fold(0f32, f32::max);
        let mut worst = 0f32;
        let mut worst_truth = 0f32;
        for y in 0..h {
            for x in 0..w - 1 {
                let i = y * w + x;
                worst = worst.max(step(&px, i, i + 1));
                worst_truth = worst_truth.max(step(&truth, i, i + 1));
                if y + 1 < h {
                    worst = worst.max(step(&px, i, i + w));
                }
            }
        }
        assert!(worst < 2.0 * worst_truth + 0.05, "seam: {worst} vs {worst_truth}");
    }

    #[test]
    fn interpolated_image_without_blown_places_stays_bit_identical() {
        let (w, h) = (40, 40);
        let wb = [2.0, 1.0, 1.6];
        let px: Vec<[f32; 3]> = (0..w * h).map(|i| [0.3 + (i % 7) as f32 * 0.01, 0.2, 0.4]).collect();
        let mut out = px.clone();
        assert_eq!(reconstruct_rgb(&mut out, w, h, wb, Mode::Segments), 0);
        assert_eq!(px, out);
    }
}
