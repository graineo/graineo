//! High-ISO chain, step 2a: colour noise reduction of the colour grid.
//!
//! The grid is filtered on two scales, at its own size and at half size, and the two results are mixed by
//! brightness (Burt and Adelson 1983; multi-scale range filtering after Zhang and Gunturk 2008). Each scale runs
//! the same passes on the white-balanced grid:
//!
//! 1. Chroma pre-filter: where a cell is dark or grey and no edge runs through its 3 × 3 neighbourhood, its colour
//!    differences (BT.601) become the neighbourhood mean; the luma stays.
//! 2. Range filter over a square window (Tomasi and Manduchi 1998): the weight of a neighbour falls exponentially
//!    with its squared distance to the centre in units of the noise variance, which follows from the sensor's
//!    noise model (variance a + b·v + c·v², raised towards black).
//! 3. Edge-aware recursive mean (Deriche 1987; Gastal and Oliveira 2011): a map of how many neighbours lie within
//!    the noise of each cell controls how far a forward and a backward running mean reach along rows and columns.
//!
//! Input and output: the grid in the units of the chain, before the white balance.

use rayon::prelude::*;

use super::Px;

/// Noise variance of a grid value per layer (bottom, middle, top mean): constant, linear and quadratic part.
const MODEL: [[f64; 3]; 3] = [[97.448, 0.1934, -5e-7], [60.657, 0.11, -2e-7], [5.21075, 0.10855, 2e-7]];

/// Strength of the range filter per colour step, for the full and the half scale.
const STRENGTH: [[f32; 5]; 2] = [[1.0, 0.5, 0.1, 0.05, 0.02], [1.5, 1.0, 0.5, 0.1, 0.06]];
/// The same for long exposures: fixed values for the full scale, factors on a polynomial of the ISO stops for the
/// half scale.
const NIGHT_STRENGTH: [f32; 5] = [0.5, 0.25, 0.05, 0.025, 0.01];
const NIGHT_HALF: [f64; 3] = [5.0, 2.5, 1.0];

/// Window radius and smallest counted weight of the range filter per scale.
const WINDOW: [(usize, f32); 2] = [(5, 0.3), (15, 0.75)];
/// Steps of the weight curve e^(−8·i/2047).
pub(super) const WEIGHT_STEPS: usize = 2048;
/// Entries of the curve that raises the variance towards black.
const DARK_STEPS: usize = 14384;
/// Radius of the edge map window and the reach of the recursive mean on a flat area.
const EDGE_RADIUS: usize = 5;
const REACH: f32 = 0.9;

/// In cells the pre-filter smoothed as dark, the variances of the three layers are mixed with this matrix.
const DARK_MIX: [[f64; 3]; 3] = [
    [0.1440004023245225, 0.3828545816329895, 0.014439858093753227],
    [0.10394208867656735, 0.35594662117735154, 0.01666031421879885],
    [0.09933340423738898, 0.3828538306536156, 0.10021776990222239],
];

/// Settings of the stage for one image.
#[derive(Clone, Copy, Debug)]
pub struct GridDenoise {
    /// daylight white balance on the grid values, middle layer = 1
    pub gains: [f64; 3],
    /// colour noise step 0 … 4 (2 = camera setting)
    pub step: usize,
    /// factor on the noise variance (block means: 0.25)
    pub variance: f64,
    /// long exposure, see [`night`]
    pub night: Option<Night>,
    /// where the range filter computes
    pub exec: super::gpu::Exec,
}

/// Long exposure: the half scale keeps at least `share` of the mix, and the filter strengths change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Night {
    pub share: f32,
    /// ISO stops above 100 (0 … 6)
    pub stops: f64,
}

/// Long-exposure settings from the capture ISO and the dark-current score (shutter time in ms times the doubling of
/// the dark current per 8 °C); `None` up to a score of 160 000.
pub fn night(capture_iso: f64, score: f32) -> Option<Night> {
    (score > 160_000.0).then(|| Night { share: (0.2 + 0.8 * (score - 160_000.0) / 320_000.0).clamp(0.0, 1.0), stops: (capture_iso.clamp(100.0, 6400.0) / 100.0).log2() })
}

impl GridDenoise {
    fn step(&self) -> usize {
        self.step.min(4)
    }

    /// Strength of the range filter on `scale` (0 = full, 1 = half).
    fn strength(&self, scale: usize) -> f32 {
        match (self.night, scale) {
            (None, _) => STRENGTH[scale][self.step()],
            (Some(_), 0) => NIGHT_STRENGTH[self.step()],
            (Some(n), _) => {
                let l = n.stops;
                let base = 0.000202 * l.powi(4) - 0.002618 * l.powi(3) + 0.009848 * l * l - 0.002074 * l + 0.007;
                (base * NIGHT_HALF[self.step().min(2)]) as f32
            }
        }
    }
}

/// Rounds to the nearest whole number, halves upwards.
#[inline]
fn nearest(v: f64) -> usize {
    (v + 1.5e-8).round_ties_even().max(0.0) as usize
}

/// Factor on the variance by brightness: 1 at white, `1 + rise` at black.
fn dark_curve(rise: f32) -> Vec<f32> {
    let mut curve: Vec<f32> = (0..DARK_STEPS).map(|i| (i as f32 / DARK_STEPS as f32).powf(4.0) * rise + 1.0).collect();
    curve.push(rise + 1.0);
    curve
}

/// The noise model of one scale.
struct Noise {
    /// per layer: constant, linear, quadratic
    model: [[f64; 3]; 3],
    dark: Vec<f32>,
}

impl Noise {
    /// Variance of value `v` of layer `c`, raised towards black.
    #[inline]
    fn raised(&self, c: usize, v: f32) -> f32 {
        let [a, b, q] = self.model[c];
        let u = f64::from(v.max(0.0));
        let at = 14382 - f64::from(v.clamp(1.0, 14382.0)).floor() as usize;
        ((q * u + b) * u + a) as f32 * self.dark[at]
    }

    /// Plain variance (magnitude) of value `v` of layer `c`.
    #[inline]
    fn plain(&self, c: usize, v: f32) -> f32 {
        let [a, b, q] = self.model[c];
        let v = f64::from(v);
        (q * v * v + b * v + a).abs() as f32
    }

    fn balanced(&self, gains: &[f64; 3]) -> Noise {
        Noise { model: std::array::from_fn(|c| [gains[c] * gains[c] * self.model[c][0], gains[c] * self.model[c][1], self.model[c][2]]), dark: self.dark.clone() }
    }
}

#[inline]
fn yuv(p: &Px) -> [f32; 3] {
    let (r, g, b) = (f64::from(p[0]), f64::from(p[1]), f64::from(p[2]));
    [(0.299 * r + 0.587 * g + 0.114 * b) as f32, ((-0.28886 * g - 0.14713 * r) + 0.436 * b) as f32, ((-0.10001 * b - 0.51499 * g) + 0.615 * r) as f32]
}

#[inline]
fn rgb(y: f32, u: f32, v: f32) -> Px {
    let (y, u, v) = (f64::from(y), f64::from(u), f64::from(v));
    [(v * 1.13983 + y) as f32, ((v * -0.5806 + u * -0.39465) + y) as f32, (u * 2.03211 + y) as f32]
}

/// Chroma pre-filter of the white-balanced grid `img`. Returns the filtered grid and, per cell, whether it was
/// smoothed as a dark cell (the range filter mixes the variances there).
fn prefilter(img: &[Px], w: usize, h: usize, noise: &Noise, gains: &[f64; 3]) -> (Vec<Px>, Vec<bool>) {
    let top_gain = gains[0].max(gains[1]).max(gains[2]) as f32;
    let (full_until, none_from, dark_until) = (200.0 * top_gain, 225.0 * top_gain, 212.5 * top_gain);
    let black = (noise.model[0][0].sqrt() * 6.0) as f32;
    let mut out = img.to_vec();
    let mut dark = vec![false; w * h];
    if w < 3 || h < 3 {
        return (out, dark);
    }
    out.par_chunks_mut(w).zip(dark.par_chunks_mut(w)).enumerate().for_each(|(y, (row, dark_row))| {
        if y == 0 || y + 1 == h {
            return;
        }
        for x in 1..w - 1 {
            let centre = &img[y * w + x];
            let variance: [f32; 3] = std::array::from_fn(|c| noise.raised(c, centre[c]));
            let mut beyond = [0u32; 3];
            let (mut mean, mut mean_yuv) = ([0f32; 3], [0f32; 3]);
            for yy in y - 1..=y + 1 {
                for n in &img[yy * w + x - 1..=yy * w + x + 1] {
                    let t = yuv(n);
                    for c in 0..3 {
                        let d = n[c] - centre[c];
                        beyond[c] += u32::from(variance[c] < d * d);
                        mean[c] += n[c] * (1.0 / 9.0);
                        mean_yuv[c] += t[c] * (1.0 / 9.0);
                    }
                }
            }
            let is_dark = mean_yuv[0] <= black;
            let edge = (beyond[1] > 2 && beyond[0] > 2) || (beyond[2] > 2 && (beyond[1] > 2 || beyond[0] > 2)) || beyond.iter().any(|&n| n > 6);
            let grey = !is_dark && mean.iter().all(|&m| m >= 1.0) && {
                let (rb, gb) = (f64::from(mean[0]) / f64::from(mean[2]), f64::from(mean[1]) / f64::from(mean[2]));
                (0.95..=1.05).contains(&rb) && (0.95..=1.05).contains(&gb)
            };
            if !(is_dark || !edge || grey) {
                continue;
            }
            // grey cells take the smoothed colour fully, dark ones up to a luma limit with a short fade
            let level = mean_yuv[0].trunc();
            let share = if grey {
                1.0
            } else if mean_yuv[0] > dark_until || level >= none_from {
                0.0
            } else if level <= full_until {
                1.0
            } else {
                (none_from - level) / (none_from - full_until)
            };
            if share <= 0.0 {
                continue;
            }
            dark_row[x] = !grey;
            let smooth = rgb(yuv(centre)[0], mean_yuv[1], mean_yuv[2]);
            for c in 0..3 {
                row[x][c] = smooth[c] * share + (f64::from(centre[c]) * (1.0 - f64::from(share))) as f32;
            }
        }
    });
    (out, dark)
}

/// Per cell the three factors that turn a squared layer difference into steps of the weight curve.
fn range_factors(img: &[Px], dark: &[bool], noise: &Noise, strength: f32) -> Vec<Px> {
    let steps = (WEIGHT_STEPS - 1) as f32 / (8.0 / strength);
    img.par_iter()
        .zip(dark.par_iter())
        .map(|(p, &mixed)| {
            let mut v: [f32; 3] = std::array::from_fn(|c| noise.raised(c, p[c]));
            if mixed {
                let plain = v.map(f64::from);
                v = std::array::from_fn(|i| ((plain[2] * DARK_MIX[i][2] + plain[1] * DARK_MIX[i][1]) + plain[0] * DARK_MIX[i][0]) as f32);
            }
            v.map(|x| steps / x)
        })
        .collect()
}

/// The weight curve of a scale: e^(−8·i/2047), zero below `floor`.
pub(super) fn weight_curve(floor: f32) -> Vec<f32> {
    (0..WEIGHT_STEPS)
        .map(|i| {
            let w = (i as f32 * (-8.0 / (WEIGHT_STEPS - 1) as f32)).exp();
            if w >= floor { w } else { 0.0 }
        })
        .collect()
}

/// Range filter: every cell becomes the weighted mean of the `(2r+1)²` cells around it (edge cells repeated).
pub(super) fn range_filter(img: &[Px], factors: &[Px], w: usize, h: usize, r: usize, curve: &[f32]) -> Vec<Px> {
    let mut out = vec![[0f32; 3]; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| range_filter_row(img, factors, w, h, r, curve, y, row));
    out
}

/// One cell of [`range_filter`]: the neighbours line by line, left to right (edge cells repeated). This order is the
/// reference: [`range_filter_block`] keeps it per cell, so both give the same bits.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn range_filter_cell(img: &[Px], factors: &[Px], w: usize, r: usize, curve: &[f32], y: usize, x: usize, lines: &[usize]) -> Px {
    let r = r as isize;
    let (centre, f) = (img[y * w + x], factors[y * w + x]);
    let (mut total, mut acc) = (0f32, [0f32; 3]);
    let inside = x as isize >= r && x as isize + r < w as isize;
    for &line in lines {
        let mut take = |n: &Px| {
            let (d0, d1, d2) = (n[0] - centre[0], n[1] - centre[1], n[2] - centre[2]);
            let step = ((d2 * d2 * f[2] + d1 * d1 * f[1]) + d0 * d0 * f[0]) + 0.5;
            if step < WEIGHT_STEPS as f32 {
                let wt = curve[step as usize];
                total += wt;
                acc[0] += wt * n[0];
                acc[1] += wt * n[1];
                acc[2] += wt * n[2];
            }
        };
        if inside {
            img[line + x - r as usize..=line + x + r as usize].iter().for_each(&mut take);
        } else {
            for dx in -r..=r {
                take(&img[line + (x as isize + dx).clamp(0, w as isize - 1) as usize]);
            }
        }
    }
    if total > 0.0 { acc.map(|v| v / total) } else { centre }
}

/// Cells handled together by [`range_filter_block`] (one NEON vector).
#[cfg(target_arch = "aarch64")]
const LANES: usize = 4;

/// [`LANES`] neighbouring cells of [`range_filter`] away from the left and right edge, with NEON, lane by lane in the
/// order of [`range_filter_cell`]: the same neighbours, the same operations (separate multiply and add, no fused
/// multiply-add) and the same sums per cell, so the bits do not change. A neighbour beyond the weight curve adds +0
/// or −0, which leaves the sums unchanged (they start at +0 and never become −0).
#[cfg(target_arch = "aarch64")]
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn range_filter_block(img: &[Px], factors: &[Px], w: usize, r: usize, curve: &[f32], y: usize, x0: usize, lines: &[usize], out: &mut [Px]) {
    use std::arch::aarch64::*;
    assert!(x0 >= r && x0 + r + LANES <= w && out.len() == LANES && curve.len() == WEIGHT_STEPS);
    // SAFETY: NEON is part of every aarch64 processor; every load reads 4 whole cells inside the row checked above
    // (`lines` hold row starts of `img`), every curve index is below WEIGHT_STEPS (masked to 0 otherwise).
    unsafe {
        let centre = vld3q_f32(img.as_ptr().add(y * w + x0) as *const f32);
        let f = vld3q_f32(factors.as_ptr().add(y * w + x0) as *const f32);
        let (half, limit, zero) = (vdupq_n_f32(0.5), vdupq_n_f32(WEIGHT_STEPS as f32), vdupq_n_f32(0.0));
        let (mut total, mut a0, mut a1, mut a2) = (zero, zero, zero, zero);
        let cp = curve.as_ptr();
        for &line in lines {
            assert!(line + x0 + r + LANES <= img.len());
            let mut p = img.as_ptr().add(line + x0 - r) as *const f32;
            for _ in 0..=2 * r {
                let n = vld3q_f32(p);
                let (d0, d1, d2) = (vsubq_f32(n.0, centre.0), vsubq_f32(n.1, centre.1), vsubq_f32(n.2, centre.2));
                let step = vaddq_f32(vaddq_f32(vaddq_f32(vmulq_f32(vmulq_f32(d2, d2), f.2), vmulq_f32(vmulq_f32(d1, d1), f.1)), vmulq_f32(vmulq_f32(d0, d0), f.0)), half);
                let ok = vcltq_f32(step, limit);
                let idx = vandq_u32(vcvtq_u32_f32(step), ok);
                let mut wt = vdupq_n_f32(*cp.add(vgetq_lane_u32::<0>(idx) as usize));
                wt = vsetq_lane_f32::<1>(*cp.add(vgetq_lane_u32::<1>(idx) as usize), wt);
                wt = vsetq_lane_f32::<2>(*cp.add(vgetq_lane_u32::<2>(idx) as usize), wt);
                wt = vsetq_lane_f32::<3>(*cp.add(vgetq_lane_u32::<3>(idx) as usize), wt);
                let wt = vbslq_f32(ok, wt, zero);
                total = vaddq_f32(total, wt);
                a0 = vaddq_f32(a0, vmulq_f32(wt, n.0));
                a1 = vaddq_f32(a1, vmulq_f32(wt, n.1));
                a2 = vaddq_f32(a2, vmulq_f32(wt, n.2));
                p = p.add(3);
            }
        }
        let some = vcgtq_f32(total, zero);
        let res = float32x4x3_t(vbslq_f32(some, vdivq_f32(a0, total), centre.0), vbslq_f32(some, vdivq_f32(a1, total), centre.1), vbslq_f32(some, vdivq_f32(a2, total), centre.2));
        vst3q_f32(out.as_mut_ptr() as *mut f32, res);
    }
}

/// One output row of [`range_filter`]: on aarch64 the cells near the left and right edge one by one, the rest in
/// NEON blocks of `LANES`; elsewhere cell by cell. On x86_64 also compiled for AVX2+FMA and chosen at run time (same arithmetic, no contraction: the bits
/// do not change).
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn range_filter_row_impl(img: &[Px], factors: &[Px], w: usize, h: usize, r: usize, curve: &[f32], y: usize, row: &mut [Px]) {
    let ri = r as isize;
    let lines: Vec<usize> = (-ri..=ri).map(|dy| (y as isize + dy).clamp(0, h as isize - 1) as usize * w).collect();
    let mut x = 0;
    while x < w {
        #[cfg(target_arch = "aarch64")]
        if x >= r && x + LANES + r <= w {
            range_filter_block(img, factors, w, r, curve, y, x, &lines, &mut row[x..x + LANES]);
            x += LANES;
            continue;
        }
        row[x] = range_filter_cell(img, factors, w, r, curve, y, x, &lines);
        x += 1;
    }
}

/// Runs the AVX2+FMA build of [`range_filter_row_impl`] when the CPU has both (x86_64, chosen once per process;
/// `GRAINEO_SIMD=base` forces the baseline), otherwise the baseline.
#[allow(clippy::too_many_arguments)]
fn range_filter_row(img: &[Px], factors: &[Px], w: usize, h: usize, r: usize, curve: &[f32], y: usize, row: &mut [Px]) {
    #[cfg(target_arch = "x86_64")]
    if crate::simd::avx2_fma() {
        // SAFETY: AVX2 and FMA were detected at run time.
        return unsafe { range_filter_row_avx2(img, factors, w, h, r, curve, y, row) };
    }
    range_filter_row_impl(img, factors, w, h, r, curve, y, row)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn range_filter_row_avx2(img: &[Px], factors: &[Px], w: usize, h: usize, r: usize, curve: &[f32], y: usize, row: &mut [Px]) {
    range_filter_row_impl(img, factors, w, h, r, curve, y, row)
}

/// Per cell the squared distance per layer beyond which a neighbour counts as lying across an edge: three noise
/// variances.
fn edge_limits(img: &[Px], noise: &Noise) -> Vec<Px> {
    img.par_iter().map(|p| std::array::from_fn(|c| noise.plain(c, p[c]) * 3.0)).collect()
}

/// Edge map: 1 where all cells of the 11 × 11 window lie within the centre's `limits` in every layer, falling to 0
/// with the share of cells that do not. A border stays 0 (the recursive mean stops there).
fn edge_map(img: &[Px], limits: &[Px], w: usize, h: usize) -> Vec<f32> {
    let r = EDGE_RADIUS;
    let mut map = vec![0f32; w * h];
    if w < 2 * r + 3 || h < 2 * r + 1 {
        return map;
    }
    map.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        if y < r || y + r > h {
            return;
        }
        edge_map_row(img, limits, w, h, r, y, row);
    });
    map
}

/// One row of [`edge_map`] (inner rows only); AVX2+FMA version on x86_64 chosen at run time, same bits.
#[inline(always)]
fn edge_map_row_impl(img: &[Px], limits: &[Px], w: usize, h: usize, r: usize, y: usize, row: &mut [f32]) {
    for x in r..w - r - 1 {
        let (centre, limit) = (&img[y * w + x], &limits[y * w + x]);
        let mut beyond = 0u32;
        for yy in y - r..=(y + r).min(h - 1) {
            for n in &img[yy * w + x - r..=yy * w + x + r] {
                let d = [n[0] - centre[0], n[1] - centre[1], n[2] - centre[2]];
                beyond += u32::from(d[0] * d[0] > limit[0]) | u32::from(d[1] * d[1] > limit[1]) | u32::from(d[2] * d[2] > limit[2]);
            }
        }
        row[x] = (1.0 - beyond as f32 / 120.0).clamp(0.0, 1.0);
    }
}

/// Runs the AVX2+FMA build of [`edge_map_row_impl`] when the CPU has both (x86_64, chosen once per process;
/// `GRAINEO_SIMD=base` forces the baseline), otherwise the baseline.
#[allow(clippy::too_many_arguments)]
fn edge_map_row(img: &[Px], limits: &[Px], w: usize, h: usize, r: usize, y: usize, row: &mut [f32]) {
    #[cfg(target_arch = "x86_64")]
    if crate::simd::avx2_fma() {
        // SAFETY: AVX2 and FMA were detected at run time.
        return unsafe { edge_map_row_avx2(img, limits, w, h, r, y, row) };
    }
    edge_map_row_impl(img, limits, w, h, r, y, row)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn edge_map_row_avx2(img: &[Px], limits: &[Px], w: usize, h: usize, r: usize, y: usize, row: &mut [f32]) {
    edge_map_row_impl(img, limits, w, h, r, y, row)
}

/// Forward and backward running mean along one line; `reach(j)` (0 … 1) is how much of the sum so far cell `j`
/// takes over. `scratch` holds the forward pass.
fn running_mean(line: &mut [Px], reach: impl Fn(usize) -> f32, scratch: &mut Vec<(Px, f32)>) {
    let n = line.len();
    if n < 2 {
        return;
    }
    scratch.clear();
    scratch.push((line[0], 1.0));
    for j in 1..n {
        let k = reach(j) * REACH;
        let (sum, count) = scratch[j - 1];
        scratch.push((std::array::from_fn(|c| sum[c] * k + line[j][c]), count * k + 1.0));
    }
    let (mut sum, mut count) = (line[n - 1], 1.0f32);
    line[n - 1] = scratch[n - 1].0.map(|v| v / scratch[n - 1].1);
    for j in (0..n - 1).rev() {
        let k = reach(j) * REACH;
        let x = line[j];
        sum = std::array::from_fn(|c| sum[c] * k + x[c]);
        count = count * k + 1.0;
        line[j] = if j == 0 {
            sum.map(|v| v / count)
        } else {
            let (forward, forward_count) = scratch[j];
            std::array::from_fn(|c| ((forward[c] + sum[c]) - x[c]) / ((forward_count + count) - 1.0))
        };
    }
}

/// Edge-aware recursive mean of `img`: along the rows, then along the columns of the result.
fn smooth_within_edges(img: &mut [Px], map: &[f32], w: usize, h: usize) {
    img.par_chunks_mut(w).zip(map.par_chunks(w)).for_each_init(Vec::new, |scratch, (row, reach)| running_mean(row, |j| reach[j], scratch));
    let mut turned = vec![[0f32; 3]; w * h];
    let rows: &[Px] = img;
    turned.par_chunks_mut(h).enumerate().for_each_init(Vec::new, |scratch, (x, column)| {
        for (y, v) in column.iter_mut().enumerate() {
            *v = rows[y * w + x];
        }
        running_mean(column, |y| map[y * w + x], scratch);
    });
    img.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            *v = turned[x * h + y];
        }
    });
}

/// All passes of one scale on `img` (`w × h`).
/// The noise model of `scale` (0 = full, 1 = half) for the settings `p`.
fn scale_noise(p: &GridDenoise, scale: usize) -> Noise {
    let share = if scale == 0 { 1.0 } else { 0.25 } * p.variance;
    let rise = if scale == 1 && p.night.is_some() { 5.0 } else { 31.0 };
    Noise { model: MODEL.map(|m| m.map(|v| v * share)), dark: dark_curve(rise) }
}

/// Everything the graphics card needs for the passes of one scale ([`super::grid_gpu`]), from the same functions
/// as the processor path; the f64 parts of the noise model as f32.
pub(super) struct ScaleNumbers {
    /// white balance on the grid values
    pub gains: [f32; 3],
    /// noise model on the white-balanced grid (pre-filter, range factors), per layer constant, linear, quadratic
    pub balanced: [[f32; 3]; 3],
    /// noise model on the grid itself (edge limits)
    pub plain: [[f32; 3]; 3],
    /// factor on the variance towards black (`DARK_STEPS + 1` entries)
    pub dark: Vec<f32>,
    /// pre-filter: luma below which dark cells count as black, full share up to, no share from, dark cells up to
    pub black: f32,
    pub full_until: f32,
    pub none_from: f32,
    pub dark_until: f32,
    /// steps of the weight curve per unit of variance
    pub steps: f32,
    /// mixing matrix of the variances in cells smoothed as dark (row-major)
    pub dark_mix: [f32; 9],
    pub radius: usize,
    pub curve: Vec<f32>,
}

pub(super) fn scale_numbers(p: &GridDenoise, scale: usize) -> ScaleNumbers {
    let noise = scale_noise(p, scale);
    let balanced = noise.balanced(&p.gains);
    let top_gain = p.gains[0].max(p.gains[1]).max(p.gains[2]) as f32;
    let (radius, floor) = WINDOW[scale];
    let f32s = |m: &[[f64; 3]; 3]| m.map(|r| r.map(|v| v as f32));
    ScaleNumbers {
        gains: p.gains.map(|g| g as f32),
        balanced: f32s(&balanced.model),
        plain: f32s(&noise.model),
        black: (balanced.model[0][0].sqrt() * 6.0) as f32,
        full_until: 200.0 * top_gain,
        none_from: 225.0 * top_gain,
        dark_until: 212.5 * top_gain,
        steps: (WEIGHT_STEPS - 1) as f32 / (8.0 / p.strength(scale)),
        dark_mix: std::array::from_fn(|i| DARK_MIX[i / 3][i % 3] as f32),
        radius,
        curve: weight_curve(floor),
        dark: noise.dark,
    }
}

/// Radius of the edge map window and reach of the recursive mean, for the card.
pub(super) const CARD_EDGE: (usize, f32) = (EDGE_RADIUS, REACH);

fn scale_pass(img: &[Px], w: usize, h: usize, p: &GridDenoise, scale: usize, clock: &mut super::Clock) -> Vec<Px> {
    let noise = scale_noise(p, scale);
    let gains = p.gains.map(|g| g as f32);
    let balanced: Vec<Px> = img.par_iter().map(|v| [v[0] * gains[0], v[1] * gains[1], v[2] * gains[2]]).collect();
    let balanced_noise = noise.balanced(&p.gains);
    let (pre, dark) = prefilter(&balanced, w, h, &balanced_noise, &p.gains);
    drop(balanced);
    let factors = range_factors(&pre, &dark, &balanced_noise, p.strength(scale));
    let (radius, floor) = WINDOW[scale];
    let curve = weight_curve(floor);
    clock.lap(if scale == 0 { "grid: pre-filter, full scale" } else { "grid: pre-filter, half scale" });
    let mut out = super::gpu::range_filter(p.exec, &pre, &factors, w, h, radius, &curve).unwrap_or_else(|| range_filter(&pre, &factors, w, h, radius, &curve));
    out.par_iter_mut().for_each(|v| *v = [v[0] / gains[0], v[1] / gains[1], v[2] / gains[2]]);
    clock.lap(if scale == 0 { "grid: range filter 11 x 11" } else { "grid: range filter 31 x 31" });
    let limits = edge_limits(img, &noise);
    let map = super::gpu::edge_map(p.exec, img, &limits, w, h, EDGE_RADIUS).unwrap_or_else(|| edge_map(img, &limits, w, h));
    clock.lap(if scale == 0 { "grid: edge map, full scale" } else { "grid: edge map, half scale" });
    smooth_within_edges(&mut out, &map, w, h);
    clock.lap(if scale == 0 { "grid: edge-aware mean, full scale" } else { "grid: edge-aware mean, half scale" });
    out
}

/// Size of the half scale along an axis of `n` cells: the smallest even number of at least half.
pub(super) fn half_size(n: usize) -> usize {
    (n.div_ceil(2) + 1) & !1
}

/// Resamples `src` (`w × h`) to `nw × nh` with the taps `taps(position, source length)`, rows first.
fn resample<const N: usize>(src: &[Px], w: usize, h: usize, nw: usize, nh: usize, taps: fn(usize, usize) -> [(usize, f32); N]) -> Vec<Px> {
    let mut wide = vec![[0f32; 3]; nw * h];
    wide.par_chunks_mut(nw).zip(src.par_chunks(w)).for_each(|(out, line)| {
        for (x, o) in out.iter_mut().enumerate() {
            for (at, wt) in taps(x, w) {
                *o = std::array::from_fn(|c| o[c] + wt * line[at][c]);
            }
        }
    });
    let mut out = vec![[0f32; 3]; nw * nh];
    out.par_chunks_mut(nw).enumerate().for_each(|(y, row)| {
        for (at, wt) in taps(y, h) {
            for (o, v) in row.iter_mut().zip(&wide[at * nw..(at + 1) * nw]) {
                *o = std::array::from_fn(|c| o[c] + wt * v[c]);
            }
        }
    });
    out
}

/// Halving with the binomial weights (1 3 3 1)/8 around the pair of cells 2i, 2i + 1.
fn halve_taps(i: usize, n: usize) -> [(usize, f32); 4] {
    let at = |d: isize| (2 * i as isize + d).clamp(0, n as isize - 1) as usize;
    [(at(-1), 0.125), (at(0), 0.375), (at(1), 0.375), (at(2), 0.125)]
}

/// Doubling: linear between the two nearest cells (¾ and ¼).
fn double_taps(i: usize, n: usize) -> [(usize, f32); 2] {
    let cell = (i / 2) as isize;
    let other = if i % 2 == 0 { cell - 1 } else { cell + 1 };
    [(cell.clamp(0, n as isize - 1) as usize, 0.75), (other.clamp(0, n as isize - 1) as usize, 0.25)]
}

/// The two curves of [`mix_scales`]: share of the half scale by brightness ([`MIX_STEPS`] entries) and the factor
/// by the disagreement of the scales (1024 entries).
pub(super) fn mix_tables() -> (Vec<f32>, Vec<f32>) {
    let by_brightness: Vec<f32> = (0..MIX_STEPS)
        .map(|i| {
            let y = ((4.0f32 - i as f32 * 0.000_209_161_27) - 1.0) / 3.0;
            ((y.powf(64.0) * 3.0 + 1.0) - 1.0) / 3.0
        })
        .collect();
    let agreement: Vec<f32> = (0..1024).map(|i| f64::from(i as f32 / -1023.0 * 3.0).tanh().clamp(-1.0, 1.0) as f32 + 1.0).collect();
    (by_brightness, agreement)
}

/// Brightness offset and steps of the curve that mixes the scales.
pub(super) const MIX_OFFSET: f64 = 448.21875;
const MIX_STEPS: usize = 14343;

/// Mixes the half scale `coarse` (enlarged) into the full scale `fine` (in place): mostly in the dark, less where
/// the two scales disagree (an edge the half scale blurred); `least` is the smallest share of the half scale.
fn mix_scales(fine: &mut [Px], coarse: &[Px], least: f32) {
    let (by_brightness, agreement) = mix_tables();
    fine.par_iter_mut().zip(coarse.par_iter()).for_each(|(f, c)| {
        let peak = f[0].max(f[1].max(f[2]));
        let mut share = by_brightness[nearest((f64::from(peak) - MIX_OFFSET).clamp(1.0, MIX_STEPS as f64)) - 1];
        if c.iter().all(|&v| v > 0.0) {
            let apart: [f32; 3] = std::array::from_fn(|k| (c[k] - f[k]).abs().powf(1.5) / c[k]);
            let bright = (c[0].max(c[1].max(c[2])).max(200.0) - 200.0).min(2800.0) / 2800.0;
            let t = ((bright * ((apart[1] + apart[0]) + apart[2])).min(3.0) / 3.0 * 1023.0).clamp(0.0, 1023.0);
            share *= agreement[nearest(f64::from(t))];
        }
        if least > 0.0 {
            share = share.max(least);
        }
        *f = std::array::from_fn(|k| c[k] * share + (f64::from(f[k]) * (1.0 - f64::from(share))) as f32);
    });
}

/// The stage: `grid` (`w × h`) → denoised grid.
pub fn denoise(grid: &[Px], w: usize, h: usize, p: &GridDenoise) -> Vec<Px> {
    assert_eq!(grid.len(), w * h, "grid size");
    let mut clock = super::Clock::start();
    // fast way: the whole stage as one job on the card (one upload, one readback)
    if let Some(out) = super::gpu::on_card(|| super::grid_gpu::denoise(grid, w, h, p)) {
        clock.lap("grid: both scales on the card");
        return out;
    }
    let _step = super::gpu::on_processor(p.exec);
    let mut fine = scale_pass(grid, w, h, p, 0, &mut clock);
    let (hw, hh) = (half_size(w), half_size(h));
    let small = resample(grid, w, h, hw, hh, halve_taps);
    let coarse = scale_pass(&small, hw, hh, p, 1, &mut clock);
    let coarse = resample(&coarse, hw, hh, w, h, double_taps);
    mix_scales(&mut fine, &coarse, p.night.map_or(0.0, |n| n.share));
    clock.lap("grid: scales mixed");
    fine
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_map_on_the_card_matches() {
        if !crate::quattro_hi::gpu::available_for_test() {
            return;
        }
        let (w, h) = (203, 97);
        let mut seed = 7u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let img: Vec<Px> = (0..w * h).map(|i| { let b = if i % w < w / 2 { 200.0 } else { 900.0 }; [b + 40.0 * next(), b + 30.0 * next(), b + 20.0 * next()] }).collect();
        let noise = Noise { model: MODEL, dark: dark_curve(31.0) };
        let limits = edge_limits(&img, &noise);
        let card = crate::quattro_hi::gpu::edge_map(crate::quattro_hi::gpu::Exec::GraphicsCard, &img, &limits, w, h, EDGE_RADIUS).expect("card");
        assert_eq!(card, edge_map(&img, &limits, w, h));
    }

    fn settings() -> GridDenoise {
        GridDenoise { gains: [1.2, 1.0, 1.1], step: 2, variance: 1.0, night: None, exec: crate::quattro_hi::gpu::Exec::Processor }
    }

    use crate::quattro_hi::tests::noise;

    #[test]
    fn flat_grid_stays_and_noise_shrinks() {
        let (w, h) = (96, 64);
        let flat = vec![[800f32, 700.0, 600.0]; w * h];
        let out = denoise(&flat, w, h, &settings());
        assert!(out.iter().all(|p| (p[0] - 800.0).abs() < 0.05 && (p[1] - 700.0).abs() < 0.05 && (p[2] - 600.0).abs() < 0.05));
        let noisy: Vec<Px> = (0..w * h).map(|i| [800.0 + 12.0 * noise(3 * i), 700.0 + 10.0 * noise(3 * i + 1), 600.0 + 8.0 * noise(3 * i + 2)]).collect();
        let out = denoise(&noisy, w, h, &settings());
        let spread = |g: &[Px]| (g.iter().map(|p| (p[0] - 800.0).powi(2)).sum::<f32>() / g.len() as f32).sqrt();
        assert!(spread(&out) < 0.3 * spread(&noisy), "{} against {}", spread(&out), spread(&noisy));
    }

    #[test]
    fn a_strong_edge_survives() {
        let (w, h) = (96, 64);
        let img: Vec<Px> = (0..w * h).map(|i| if i % w < w / 2 { [400.0; 3] } else { [4000.0; 3] }).collect();
        let out = denoise(&img, w, h, &settings());
        // the half scale reaches a few cells across the edge on its dark side; further away both sides stay
        let (left, right) = (out[32 * w + w / 2 - 12], out[32 * w + w / 2 + 11]);
        assert!((left[1] - 400.0).abs() < 20.0 && (right[1] - 4000.0).abs() < 40.0, "{left:?} {right:?}");
        let (before, after) = (out[32 * w + w / 2 - 1], out[32 * w + w / 2]);
        assert!(after[1] - before[1] > 1000.0, "{before:?} {after:?}");
    }

    /// The blocks of the range filter give the same bits as the cell-by-cell reference (sizes with odd edges,
    /// both radii, steps beyond the curve).
    #[test]
    fn range_filter_blocks_match_cells() {
        for &(w, h, r) in &[(53usize, 9usize, 5usize), (70, 7, 15), (31, 5, 15), (9, 4, 2)] {
            let img: Vec<Px> = (0..w * h).map(|i| [500.0 + 90.0 * noise(3 * i), 400.0 + 70.0 * noise(3 * i + 1), 300.0 + 40.0 * noise(3 * i + 2)]).collect();
            let factors: Vec<Px> = (0..w * h).map(|i| [0.05 + 0.04 * noise(7 * i), 0.08 + 0.05 * noise(7 * i + 1), 0.1 + 0.05 * noise(7 * i + 2)]).collect();
            let curve = weight_curve(0.3);
            let got = range_filter(&img, &factors, w, h, r, &curve);
            for y in 0..h {
                let ri = r as isize;
                let lines: Vec<usize> = (-ri..=ri).map(|dy| (y as isize + dy).clamp(0, h as isize - 1) as usize * w).collect();
                for x in 0..w {
                    let want = range_filter_cell(&img, &factors, w, r, &curve, y, x, &lines);
                    assert_eq!(got[y * w + x].map(f32::to_bits), want.map(f32::to_bits), "{w}x{h} r {r} at {x},{y}");
                }
            }
        }
    }

    /// Timing of the blocks against the cell-by-cell form on grid sizes of the dp Quattro (one thread per row as in
    /// the app): `cargo test --release -p develop range_filter_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn range_filter_speed() {
        for &(w, h, r) in &[(2712usize, 1808usize, 5usize), (1356, 904, 15)] {
            let img: Vec<Px> = (0..w * h).map(|i| [500.0 + 90.0 * noise(3 * i), 400.0 + 70.0 * noise(3 * i + 1), 300.0 + 40.0 * noise(3 * i + 2)]).collect();
            let factors: Vec<Px> = (0..w * h).map(|i| [0.05 + 0.04 * noise(7 * i), 0.08 + 0.05 * noise(7 * i + 1), 0.1 + 0.05 * noise(7 * i + 2)]).collect();
            let curve = weight_curve(0.3);
            for _ in 0..3 {
                let t = sysdirs::clock::Instant::now();
                let mut cells = vec![[0f32; 3]; w * h];
                cells.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                    let ri = r as isize;
                    let lines: Vec<usize> = (-ri..=ri).map(|dy| (y as isize + dy).clamp(0, h as isize - 1) as usize * w).collect();
                    for (x, o) in row.iter_mut().enumerate() {
                        *o = range_filter_cell(&img, &factors, w, r, &curve, y, x, &lines);
                    }
                });
                let a = t.elapsed();
                let t = sysdirs::clock::Instant::now();
                let blocks = range_filter(&img, &factors, w, h, r, &curve);
                let b = t.elapsed();
                assert!(cells.iter().zip(&blocks).all(|(p, q)| p.map(f32::to_bits) == q.map(f32::to_bits)));
                eprintln!("{w}x{h} r {r}: cells {a:?}, blocks {b:?}");
            }
        }
    }

    #[test]
    fn resampling_keeps_a_constant_and_sizes() {
        assert_eq!((half_size(5424), half_size(2713), half_size(7)), (2712, 1358, 4));
        let (w, h) = (10, 6);
        let img = vec![[5f32, 6.0, 7.0]; w * h];
        let small = resample(&img, w, h, half_size(w), half_size(h), halve_taps);
        let back = resample(&small, half_size(w), half_size(h), w, h, double_taps);
        assert!(back.iter().all(|p| (p[0] - 5.0).abs() < 1e-5 && (p[2] - 7.0).abs() < 1e-5));
    }

    #[test]
    fn long_exposures_start_above_the_score() {
        assert_eq!(night(1600.0, 100_000.0), None);
        let n = night(1600.0, 320_000.0).unwrap();
        assert!((n.share - 0.6).abs() < 1e-6 && (n.stops - 4.0).abs() < 1e-9);
        let p = GridDenoise { night: Some(n), ..settings() };
        assert_eq!(p.strength(0), 0.05);
        assert!(p.strength(1) > 0.0);
    }
}

/// AVX2+FMA versions of the row kernels (chosen at run time) against plain baseline copies: Rust does not contract
/// `a * b + c`, so the bits are the same (x86_64 only; skipped without AVX2/FMA).
#[cfg(all(test, target_arch = "x86_64"))]
mod simd_dispatch_tests {
    use super::*;

    fn test_image(w: usize, h: usize) -> Vec<Px> {
        (0..w * h)
            .map(|i| {
                let v = (i as u32).wrapping_mul(2_654_435_761) >> 20;
                [v as f32, (v % 777) as f32 * 1.3, (v % 1301) as f32 * 0.7]
            })
            .collect()
    }

    #[test]
    fn range_filter_row_avx2_matches_baseline() {
        if !(std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma")) {
            return;
        }
        let (w, h, r) = (97, 23, 5);
        let img = test_image(w, h);
        let factors: Vec<Px> = (0..w * h).map(|i| [1e-3 * (1 + i % 5) as f32, 2e-3, 1.5e-3]).collect();
        let curve: Vec<f32> = (0..WEIGHT_STEPS).map(|i| (-(i as f32) / 300.0).exp()).collect();
        let ri = r as isize;
        for y in [0, 7, h - 1] {
            let mut got = vec![[0f32; 3]; w];
            range_filter_row(&img, &factors, w, h, r, &curve, y, &mut got);
            for (x, g) in got.iter().enumerate() {
                let (centre, f) = (img[y * w + x], factors[y * w + x]);
                let (mut total, mut acc) = (0f32, [0f32; 3]);
                for dy in -ri..=ri {
                    let line = (y as isize + dy).clamp(0, h as isize - 1) as usize * w;
                    for dx in -ri..=ri {
                        let n = img[line + (x as isize + dx).clamp(0, w as isize - 1) as usize];
                        let (d0, d1, d2) = (n[0] - centre[0], n[1] - centre[1], n[2] - centre[2]);
                        let step = ((d2 * d2 * f[2] + d1 * d1 * f[1]) + d0 * d0 * f[0]) + 0.5;
                        if step < WEIGHT_STEPS as f32 {
                            let wt = curve[step as usize];
                            total += wt;
                            acc[0] += wt * n[0];
                            acc[1] += wt * n[1];
                            acc[2] += wt * n[2];
                        }
                    }
                }
                let want = if total > 0.0 { acc.map(|v| v / total) } else { centre };
                assert_eq!(g.map(f32::to_bits), want.map(f32::to_bits), "({x}, {y})");
            }
        }
    }

    #[test]
    fn edge_map_row_avx2_matches_baseline() {
        if !(std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma")) {
            return;
        }
        let (w, h, r) = (64, 30, EDGE_RADIUS);
        let img = test_image(w, h);
        let limits: Vec<Px> = (0..w * h).map(|i| [1e4 * (1 + i % 3) as f32, 5e4, 2e5]).collect();
        let y = h / 2;
        let mut got = vec![0f32; w];
        edge_map_row(&img, &limits, w, h, r, y, &mut got);
        for x in r..w - r - 1 {
            let (centre, limit) = (&img[y * w + x], &limits[y * w + x]);
            let mut beyond = 0u32;
            for yy in y - r..=(y + r).min(h - 1) {
                for n in &img[yy * w + x - r..=yy * w + x + r] {
                    let d = [n[0] - centre[0], n[1] - centre[1], n[2] - centre[2]];
                    beyond += u32::from(d[0] * d[0] > limit[0]) | u32::from(d[1] * d[1] > limit[1]) | u32::from(d[2] * d[2] > limit[2]);
                }
            }
            assert_eq!(got[x].to_bits(), (1.0 - beyond as f32 / 120.0).clamp(0.0, 1.0).to_bits(), "x {x}");
        }
    }
}
