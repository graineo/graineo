//! Quattro: own colour stage.
//!
//! The plain colour matrix of a Foveon camera multiplies the noise of the three layers into strong chroma noise,
//! most visibly in dark and nearly grey areas. This stage forms the output colour in four steps:
//!
//! 1. **Matrix blend** ([`ColorLevel::pixel`]): each pixel is a mix of the matrixed colour and the white-balanced
//!    camera colour (both at the same brightness). The share of the camera colour is close to 1 for dark and little
//!    saturated pixels and falls off with the light level and the saturation (a logistic curve in the level whose
//!    threshold depends on saturation and hue). Small values of the matrixed colour are cored towards zero
//!    (soft `tanh` threshold that fades out above a few raw counts). Channel values below zero (noise around
//!    black) count by their magnitude.
//! 2. **Chroma outlier clamp** ([`chroma_limit`]): the chroma (U, V of BT.601 YUV) of each pixel is limited to the
//!    range of its 3 × 3 neighbours (neighbourhood clamp as used against impulse noise). Brightness stays.
//! 3. **Colour mode fine correction** ([`Axes`], sd Quattro only): the camera stores per colour mode a hue shift
//!    and a saturation factor at 21 hue nodes (CAMF `MultiAxisTable_<mode>`). The chroma (Cb, Cr of BT.601 YCbCr)
//!    is rotated and scaled by the values interpolated linearly between the nodes; luma and grey stay.
//! 4. **Local contrast** ([`local_contrast`], below capture ISO 800): the lightness L* is split into a Laplacian
//!    pyramid (Burt and Adelson 1983); the detail values of each level are amplified with a gain per level that fades
//!    out for strong edges; a* and b* stay.
//!
//! The parameters were fitted so that synthetic and real camera colours come out as in the camera maker's software,
//! and the developed results were checked against its TIFF exports. The fine correction takes its values from the
//! camera file.
//!
//! Units: white-balanced camera counts as for the colour matrix; light levels refer to the saturation of the middle
//! layer divided by SensorISO/100, the coring to the counts before the digital ISO gain.

use rayon::prelude::*;

/// BT.601 luma and colour differences (rows Y, U, V).
const YUV: [f32; 9] = [0.299, 0.587, 0.114, -0.14713, -0.28886, 0.436, 0.615, -0.51499, -0.10001];

/// Chroma outlier clamp: U and V of each pixel limited to the range of its `(2r+1)²` neighbours without the pixel
/// itself, optionally after dropping the `rank` most extreme neighbours on each side (`rank = 0`: plain
/// minimum/maximum, the own stage's choice).
/// `rgb` interleaved, in place; `r = 0` does nothing.
pub fn chroma_limit(rgb: &mut [f32], w: usize, h: usize, r: usize, rank: usize) {
    chroma_limit_with(rgb, w, h, r, rank, true)
}

fn chroma_limit_with(rgb: &mut [f32], w: usize, h: usize, r: usize, rank: usize, fast: bool) {
    const MAX_RANK: usize = 3;
    if r == 0 || w == 0 || h == 0 {
        return;
    }
    let rank = rank.min(MAX_RANK).min((2 * r + 1) * (2 * r + 1) - 2);
    let inv = crate::matrix::Mat3(YUV.map(f64::from)).inverse().expect("YUV invertible").to_f32();
    if fast && r == 1 && rank == 0 && w >= 3 && h >= 3 {
        return chroma_limit_3x3(rgb, w, h, &inv);
    }
    let uv: Vec<[f32; 2]> = rgb.par_chunks(3).map(|p| [1, 2].map(|k| YUV[k * 3] * p[0] + YUV[k * 3 + 1] * p[1] + YUV[k * 3 + 2] * p[2])).collect();
    let r = r as isize;
    rgb.par_chunks_mut(w * 3).enumerate().for_each(|(y, line)| {
        for x in 0..w {
            let p = &mut line[x * 3..x * 3 + 3];
            let luma = YUV[0] * p[0] + YUV[1] * p[1] + YUV[2] * p[2];
            let mut q = uv[y * w + x];
            for (ch, v) in q.iter_mut().enumerate() {
                // the rang+1 smallest (ascending) and largest (descending) neighbour values
                let (mut lo, mut hi) = ([f32::MAX; MAX_RANK + 1], [f32::MIN; MAX_RANK + 1]);
                for dy in -r..=r {
                    let yy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                    for dx in -r..=r {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let n = uv[yy * w + (x as isize + dx).clamp(0, w as isize - 1) as usize][ch];
                        if n < lo[rank] {
                            let mut i = rank;
                            while i > 0 && n < lo[i - 1] {
                                lo[i] = lo[i - 1];
                                i -= 1;
                            }
                            lo[i] = n;
                        }
                        if n > hi[rank] {
                            let mut i = rank;
                            while i > 0 && n > hi[i - 1] {
                                hi[i] = hi[i - 1];
                                i -= 1;
                            }
                            hi[i] = n;
                        }
                    }
                }
                *v = v.clamp(lo[rank], hi[rank]);
            }
            let yuv = [luma, q[0], q[1]];
            for k in 0..3 {
                p[k] = inv[k * 3] * yuv[0] + inv[k * 3 + 1] * yuv[1] + inv[k * 3 + 2] * yuv[2];
            }
        }
    });
}

/// [`chroma_limit`] for `r = 1`, `rank = 0` (the own stage's choice): the same result bit for bit, in a form the
/// compiler vectorises. U and V lie in separate planes; per row the minimum and maximum of the three rows above,
/// at and below each column are formed once, and the 8-neighbour range of a pixel is
/// `min(column x−1, column x+1, above x, below x)` (minimum and maximum are exact, so the order does not matter).
/// Edge pixels repeat the edge as in the general form, where the clamped neighbour can be the pixel itself; rows 0
/// and h−1 and columns 0 and w−1 therefore take the general neighbourhood rule.
fn chroma_limit_3x3(rgb: &mut [f32], w: usize, h: usize, inv: &[f32; 9]) {
    let mut u = vec![0f32; w * h];
    let mut v = vec![0f32; w * h];
    u.par_chunks_mut(w).zip(v.par_chunks_mut(w)).zip(rgb.par_chunks(w * 3)).for_each(|((ur, vr), line)| {
        for ((p, uo), vo) in line.chunks_exact(3).zip(ur.iter_mut()).zip(vr.iter_mut()) {
            *uo = YUV[3] * p[0] + YUV[4] * p[1] + YUV[5] * p[2];
            *vo = YUV[6] * p[0] + YUV[7] * p[1] + YUV[8] * p[2];
        }
    });
    let (u, v) = (&u[..], &v[..]);
    rgb.par_chunks_mut(w * 3).enumerate().for_each(|(y, line)| {
        let ya = y.saturating_sub(1);
        let yb = (y + 1).min(h - 1);
        // per plane: column min/max over the 3 rows, and min/max of the rows above and below only
        let mut bounds = [[0f32; 2]; 2];
        let mut lo = [vec![0f32; w], vec![0f32; w]];
        let mut hi = [vec![0f32; w], vec![0f32; w]];
        let mut lo2 = [vec![0f32; w], vec![0f32; w]];
        let mut hi2 = [vec![0f32; w], vec![0f32; w]];
        for (c, plane) in [u, v].into_iter().enumerate() {
            let (a, m, b) = (&plane[ya * w..ya * w + w], &plane[y * w..y * w + w], &plane[yb * w..yb * w + w]);
            for x in 0..w {
                let ab_lo = a[x].min(b[x]);
                let ab_hi = a[x].max(b[x]);
                lo2[c][x] = ab_lo;
                hi2[c][x] = ab_hi;
                lo[c][x] = ab_lo.min(m[x]);
                hi[c][x] = ab_hi.max(m[x]);
            }
        }
        let general = y == 0 || y == h - 1;
        for x in 0..w {
            let p = &mut line[x * 3..x * 3 + 3];
            let luma = YUV[0] * p[0] + YUV[1] * p[1] + YUV[2] * p[2];
            let mut q = [u[y * w + x], v[y * w + x]];
            if general || x == 0 || x == w - 1 {
                for (c, plane) in [u, v].into_iter().enumerate() {
                    let (mut l, mut g) = (f32::MAX, f32::MIN);
                    for dy in -1isize..=1 {
                        let yy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                        for dx in -1isize..=1 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let n = plane[yy * w + (x as isize + dx).clamp(0, w as isize - 1) as usize];
                            if n < l {
                                l = n;
                            }
                            if n > g {
                                g = n;
                            }
                        }
                    }
                    bounds[c] = [l, g];
                }
            } else {
                for c in 0..2 {
                    bounds[c] = [lo[c][x - 1].min(lo[c][x + 1]).min(lo2[c][x]), hi[c][x - 1].max(hi[c][x + 1]).max(hi2[c][x])];
                }
            }
            for c in 0..2 {
                q[c] = q[c].clamp(bounds[c][0], bounds[c][1]);
            }
            let yuv = [luma, q[0], q[1]];
            for k in 0..3 {
                p[k] = inv[k * 3] * yuv[0] + inv[k * 3 + 1] * yuv[1] + inv[k * 3 + 2] * yuv[2];
            }
        }
    });
}

/// Colour mode fine correction of the sd Quattro from the camera's table (see module): hue shift (degrees) and
/// saturation factor at the hue nodes 0°, 18°, …, 360° of the chroma plane (0° = +Cb, 90° = +Cr).
#[derive(Clone, Debug, PartialEq)]
pub struct Axes {
    shift: [f32; 21],
    sat: [f32; 21],
}

/// BT.601 YCbCr with 8-bit coefficients (as in JPEG files): rows Y, Cb, Cr.
const YCC: [f32; 9] = [77.0 / 256.0, 150.0 / 256.0, 29.0 / 256.0, -43.0 / 256.0, -85.0 / 256.0, 128.0 / 256.0, 128.0 / 256.0, -107.0 / 256.0, -21.0 / 256.0];

impl Axes {
    /// From the CAMF table (210 values: hue shifts of 5 rows × 21 nodes, then the saturation factors); the first row
    /// of each group is used (the rows are equal in the known files). `None` for an identity table or a wrong size.
    pub fn from_table(v: &[f64]) -> Option<Self> {
        if v.len() != 210 || !v.iter().all(|x| x.is_finite()) {
            return None;
        }
        let (shift, sat) = (&v[0..21], &v[105..126]);
        if shift.iter().all(|s| s.abs() < 1e-9) && sat.iter().all(|s| (s - 1.0).abs() < 1e-9) {
            return None;
        }
        Some(Self { shift: std::array::from_fn(|i| shift[i] as f32), sat: std::array::from_fn(|i| sat[i] as f32) })
    }

    /// Apply to one pixel (linear or encoded, any scale; luma and grey stay).
    #[inline]
    pub fn apply(&self, p: &mut [f32]) {
        let ycc: [f32; 3] = std::array::from_fn(|k| YCC[k * 3] * p[0] + YCC[k * 3 + 1] * p[1] + YCC[k * 3 + 2] * p[2]);
        let (cb, cr) = (ycc[1], ycc[2]);
        if cb == 0.0 && cr == 0.0 {
            return;
        }
        let deg = cr.atan2(cb).to_degrees().rem_euclid(360.0);
        let i = ((deg / 18.0) as usize).min(19);
        let t = (deg - 18.0 * i as f32) / 18.0;
        let shift = self.shift[i] + t * (self.shift[i + 1] - self.shift[i]);
        let sat = self.sat[i] + t * (self.sat[i + 1] - self.sat[i]);
        let (s, c) = shift.to_radians().sin_cos();
        let (cb2, cr2) = (sat * (c * cb - s * cr), sat * (s * cb + c * cr));
        let (dcb, dcr) = (cb2 - cb, cr2 - cr);
        // back to RGB: only the chroma changed (inverse of YCC applied to the difference)
        let d = ycc_inverse();
        for k in 0..3 {
            p[k] += d[k * 3 + 1] * dcb + d[k * 3 + 2] * dcr;
        }
    }

    /// Hue shifts (degrees) and saturation factors at the 21 hue nodes, then the inverse of the YCbCr matrix: the
    /// numbers of [`Axes::apply`] for the graphics card (`quattro_axes.wgsl`).
    pub fn numbers(&self) -> [f32; 51] {
        let mut n = [0.0; 51];
        n[..21].copy_from_slice(&self.shift);
        n[21..42].copy_from_slice(&self.sat);
        n[42..].copy_from_slice(ycc_inverse());
        n
    }

    /// Apply to gamma-encoded 16-bit pixels (interleaved RGB).
    pub fn apply_u16(&self, px: &mut [u16]) {
        for q in px.chunks_exact_mut(3) {
            let mut p = [q[0] as f32, q[1] as f32, q[2] as f32];
            self.apply(&mut p);
            for k in 0..3 {
                q[k] = p[k].round().clamp(0.0, 65535.0) as u16;
            }
        }
    }
}

fn ycc_inverse() -> &'static [f32; 9] {
    static INV: std::sync::OnceLock<[f32; 9]> = std::sync::OnceLock::new();
    INV.get_or_init(|| crate::matrix::Mat3(YCC.map(f64::from)).inverse().expect("YCbCr invertible").to_f32())
}

/// Parameters of the matrix blend for one class of images (fitted, see module): share of the camera colour
/// `1 / (1 + (q / q50')^n)` with the light level `q` and `q50' = q50 · (s + s0)^(−e) · hue(hue)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mix {
    /// light level at which a fully saturated pixel keeps half of the camera colour
    pub q50: f32,
    /// saturation offset and exponent of the threshold: `q50 · (s + s0)^(−e)`
    pub s0: f32,
    pub e: f32,
    /// steepness of the transition
    pub n: f32,
    /// hue weight of the threshold at red, yellow, green, cyan, blue, magenta (linear in between)
    pub hue: [f32; 6],
}

/// Compact cameras (dp Quattro).
pub const MIX_DP: Mix = Mix { q50: 0.000525, s0: 0.0215, e: 0.757, n: 1.964, hue: [0.946, 1.047, 1.133, 1.169, 0.785, 0.972] };
/// Interchangeable-lens cameras (sd Quattro, sd Quattro H) at full size.
pub const MIX_SD: Mix = Mix { q50: 0.001326, s0: 0.0186, e: 0.621, n: 2.263, hue: [0.737, 1.114, 1.231, 1.065, 0.709, 1.309] };
/// sd Quattro (H) binned (high ISO, see [`crate::quattro::binning_factor`]): less chroma noise per pixel. Fitted again
/// after the own noise reduction of the colour grid ([`crate::quattro_noise`]): on real binned images (sd Quattro
/// and sd Quattro H at ISO 6400) the own colour stage was fitted to the camera maker's colour stage on the same
/// denoised grid (8 × 8 block colour); checked on two further binned sd Quattro images (ISO 800, 1600).
pub const MIX_SD_BINNED: Mix = Mix { q50: 0.000539, s0: 0.1877, e: 1.383, n: 1.611, hue: [0.695, 0.778, 0.713, 1.686, 0.605, 1.199] };

/// Coring of the matrixed colour (fitted, see module): each channel `t` (in raw signal units `u = t / gain`) moves
/// towards zero by `A · tanh(u / B)`, fading out linearly up to `|u| = U`.
pub const KERN_A: f32 = 9.07;
pub const KERN_B: f32 = 8.09;
pub const KERN_U: f32 = 53.7;

/// [`Axes::apply`] on the card, appended to the kernels that take it.
pub const AXES_WGSL: &str = include_str!("quattro_axes.wgsl");

/// Own colour stage of one image (see module).
#[derive(Clone, Debug)]
pub struct ColorLevel {
    /// white-balanced camera counts → output counts (colour matrix with ISO factor)
    pub matrix: [f32; 9],
    /// ISO factor (camera colour at the brightness of the matrixed colour)
    pub iso: f32,
    /// counts → light level: 1 / (saturation of the middle layer in counts · SensorISO/100)
    pub level: f32,
    /// output counts → raw signal units of the coring: 1 / (ISO factor · SensorISO/100)
    pub signal: f32,
    pub mix: Mix,
}

impl ColorLevel {
    /// Share of the camera colour for the white-balanced camera colour `v` (counts).
    #[inline]
    pub fn fraction(&self, v: [f32; 3]) -> f32 {
        let c = v.map(f32::abs);
        let max = c[0].max(c[1]).max(c[2]);
        if max <= 0.0 {
            return 1.0;
        }
        let min = c[0].min(c[1]).min(c[2]);
        let d = max - min;
        let s = d / max;
        // hue 0 … 6 (red, yellow, green, cyan, blue, magenta)
        let hue = if d <= 0.0 {
            0.0
        } else if c[0] == max {
            ((c[1] - c[2]) / d).rem_euclid(6.0)
        } else if c[1] == max {
            (c[2] - c[0]) / d + 2.0
        } else {
            (c[0] - c[1]) / d + 4.0
        };
        let m = &self.mix;
        let i = (hue as usize).min(5);
        let f = hue - i as f32;
        // geometric interpolation between the hue nodes
        let wt = (m.hue[i].ln() * (1.0 - f) + m.hue[(i + 1) % 6].ln() * f).exp();
        let q50 = m.q50 * (s + m.s0).powf(-m.e) * wt;
        let q = max * self.level;
        1.0 / (1.0 + (q / q50).powf(m.n))
    }

    /// One pixel: white-balanced camera counts → output counts. Negative values (noise below black) count by their
    /// magnitude, as in the camera maker's output.
    #[inline]
    pub fn pixel(&self, v: [f32; 3]) -> [f32; 3] {
        let v = v.map(f32::abs);
        let m = &self.matrix;
        let t: [f32; 3] = std::array::from_fn(|r| m[r * 3] * v[0] + m[r * 3 + 1] * v[1] + m[r * 3 + 2] * v[2]);
        let a = self.fraction(v);
        std::array::from_fn(|k| {
            let u = t[k] * self.signal;
            let fade = (1.0 - u.abs() / KERN_U).max(0.0);
            let core = t[k] - KERN_A * (u / KERN_B).tanh() * fade / self.signal;
            core + a * (self.iso * v[k] - core)
        })
    }
}

/// Gains of the local contrast per pyramid level (finest first) and the detail amplitude (L*) above which the gain
/// fades out (fitted, see module).
pub const CONTRAST_GAINS: [f32; 7] = [1.443, 1.13, 1.214, 1.202, 1.083, 1.006, 0.993];
pub const CONTRAST_SOFT: f32 = 20.7;

/// sRGB (D65) → XYZ (IEC 61966-2-1).
const RGB2XYZ: [f64; 9] = [0.4124564, 0.3575761, 0.1804375, 0.2126729, 0.7151522, 0.0721750, 0.0193339, 0.1191920, 0.9503041];

/// L*a*b* companding in f32 (the precision is far below a visible step: relative error of the cube root about 1 ulp).
#[inline(always)]
fn lab_f(t: f32) -> f32 {
    const D: f32 = 6.0 / 29.0;
    if t > D * D * D { crate::fastmath::cbrt_pos(t) } else { t / (3.0 * D * D) + 4.0 / 29.0 }
}

#[inline(always)]
fn lab_finv(v: f32) -> f32 {
    const D: f32 = 6.0 / 29.0;
    if v > D { v * v * v } else { 3.0 * D * D * (v - 4.0 / 29.0) }
}

/// RGB counts (`white` = L* 100) → XYZ / white point in one matrix, and back.
pub(crate) fn lab_matrices(white: f32) -> ([f32; 9], [f32; 9]) {
    let wn: [f64; 3] = std::array::from_fn(|r| RGB2XYZ[r * 3] + RGB2XYZ[r * 3 + 1] + RGB2XYZ[r * 3 + 2]);
    let k = 1.0 / white as f64;
    let fwd: [f32; 9] = std::array::from_fn(|i| (RGB2XYZ[i] * k / wn[i / 3]) as f32);
    let inv64 = crate::matrix::Mat3(RGB2XYZ).inverse().expect("sRGB matrix invertible").0;
    let back: [f32; 9] = std::array::from_fn(|i| (inv64[i] * wn[i % 3] / k) as f32);
    (fwd, back)
}

/// Local contrast on L* (see module) of linear RGB counts `rgb` (`w × h`, interleaved, in place); `white`: counts of
/// L* = 100. The colour conversions run in f32 (against f64: ΔE00 of the result below 0.01).
pub fn local_contrast(rgb: &mut [f32], w: usize, h: usize, white: f32, gains: &[f32], soft: f32) {
    if w < 2 || h < 2 || gains.is_empty() {
        return;
    }
    let (fwd, back) = lab_matrices(white);
    let mut l = vec![0f32; w * h];
    let ab: Vec<[f32; 2]> = rgb
        .par_chunks(3)
        .zip(l.par_iter_mut())
        .map(|(p, l)| {
            let f: [f32; 3] = std::array::from_fn(|r| lab_f(fwd[r * 3] * p[0] + fwd[r * 3 + 1] * p[1] + fwd[r * 3 + 2] * p[2]));
            *l = 116.0 * f[1] - 16.0;
            [500.0 * (f[0] - f[1]), 200.0 * (f[1] - f[2])]
        })
        .collect();
    let nl = pyramid_amplify(&l, w, h, gains, soft);
    rgb.par_chunks_mut(3).enumerate().for_each(|(i, p)| {
        let fy = (nl[i] + 16.0) / 116.0;
        let xyz = [lab_finv(fy + ab[i][0] / 500.0), lab_finv(fy), lab_finv(fy - ab[i][1] / 200.0)];
        for r in 0..3 {
            p[r] = back[r * 3] * xyz[0] + back[r * 3 + 1] * xyz[1] + back[r * 3 + 2] * xyz[2];
        }
    });
}

/// 5-tap binomial blur (1 4 6 4 1)/16, separable, edges repeated.
fn binomial(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut tmp = vec![0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| blur_row(&src[y * w..(y + 1) * w], row, 1));
    let mut out = vec![0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let r: [&[f32]; 5] = std::array::from_fn(|i| {
            let yy = (y + i).saturating_sub(2).min(h - 1);
            &tmp[yy * w..(yy + 1) * w]
        });
        blur_column(&r, row);
    });
    out
}

/// Binomial weights (1 4 6 4 1)/16.
const BINOMIAL: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];

/// Five weighted values summed in the order of the taps, as an iterator sum (the arithmetic of every blur value
/// stays the same in the vectorised inner loops and at the edges).
#[inline(always)]
fn tap5(v: [f32; 5]) -> f32 {
    let k = BINOMIAL;
    [k[0] * v[0], k[1] * v[1], k[2] * v[2], k[3] * v[3], k[4] * v[4]].into_iter().sum()
}

/// Horizontal blur of one row at every `step`-th position (`out[i]` at `x = step · i`), edges repeated.
fn blur_row(s: &[f32], out: &mut [f32], step: usize) {
    let w = s.len();
    let at = |x: usize| tap5(std::array::from_fn(|i| s[(x + i).saturating_sub(2).min(w - 1)]));
    for (i, o) in out.iter_mut().enumerate() {
        let x = step * i;
        *o = if x >= 2 && x + 2 < w { tap5([s[x - 2], s[x - 1], s[x], s[x + 1], s[x + 2]]) } else { at(x) };
    }
}

/// Vertical blur: five rows (edges already repeated by the caller) into one.
fn blur_column(r: &[&[f32]; 5], out: &mut [f32]) {
    let n = out.len();
    let (r0, r1, r2, r3, r4) = (&r[0][..n], &r[1][..n], &r[2][..n], &r[3][..n], &r[4][..n]);
    for x in 0..n {
        out[x] = tap5([r0[x], r1[x], r2[x], r3[x], r4[x]]);
    }
}

/// One pyramid step down: the binomial blur at the kept (even) positions only, `(w/2) × (h/2)` (rounded up). Same
/// arithmetic per value as blurring the whole level and taking every second sample.
fn shrink(src: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let (w2, h2) = (w.div_ceil(2), h.div_ceil(2));
    let mut tmp = vec![0f32; w2 * h];
    tmp.par_chunks_mut(w2).enumerate().for_each(|(y, row)| blur_row(&src[y * w..(y + 1) * w], row, 2));
    let mut out = vec![0f32; w2 * h2];
    out.par_chunks_mut(w2).enumerate().for_each(|(y2, row)| {
        let y = 2 * y2;
        let r: [&[f32]; 5] = std::array::from_fn(|i| {
            let yy = (y + i).saturating_sub(2).min(h - 1);
            &tmp[yy * w2..(yy + 1) * w2]
        });
        blur_column(&r, row);
    });
    (out, w2, h2)
}

/// 2× enlargement of two grids of the same size `w2`-wide to `w × h`: values on the even positions, binomial
/// interpolation in between, normalised by the weights that fall on known values (so a constant stays constant up to
/// the edges). The weight blur is shared by both.
fn enlarge_pair(a: &[f32], b: &[f32], w2: usize, w: usize, h: usize) -> (Vec<f32>, Vec<f32>) {
    let stuff = |src: Option<&[f32]>| {
        let mut z = vec![0f32; w * h];
        z.par_chunks_mut(w).enumerate().filter(|(y, _)| y % 2 == 0).for_each(|(y, row)| {
            for x in (0..w).step_by(2) {
                row[x] = src.map_or(1.0, |s| s[(y / 2) * w2 + x / 2]);
            }
        });
        binomial(&z, w, h)
    };
    let m = stuff(None);
    let div = |z: Vec<f32>| -> Vec<f32> { z.par_iter().zip(m.par_iter()).map(|(a, b)| a / b).collect() };
    (div(stuff(Some(a))), div(stuff(Some(b))))
}

/// Laplacian pyramid of `l` with each detail value `d` of level `i` multiplied by `1 + (gains[i] − 1) / (1 + (d/soft)²)`
/// (finest level first): small details are amplified fully, strong edges less.
fn pyramid_amplify(l: &[f32], w: usize, h: usize, gains: &[f32], soft: f32) -> Vec<f32> {
    let mut levels: Vec<(Vec<f32>, usize, usize)> = vec![(l.to_vec(), w, h)];
    for _ in 0..gains.len() {
        let (a, aw, ah) = levels.last().unwrap();
        if *aw < 2 || *ah < 2 {
            break;
        }
        let next = shrink(a, *aw, *ah);
        levels.push(next);
    }
    let (mut acc, mut aw, _) = levels.pop().unwrap();
    // the unamplified level below the current one is the shrink of it, computed above: kept, not computed again
    let mut lower = acc.clone();
    while let Some((a, lw, lh)) = levels.pop() {
        let g = gains[levels.len()];
        let (up_lo, up_acc) = enlarge_pair(&lower, &acc, aw, lw, lh);
        acc = (0..lw * lh)
            .into_par_iter()
            .map(|i| {
                let d = a[i] - up_lo[i];
                up_acc[i] + d * (1.0 + (g - 1.0) / (1.0 + (d / soft) * (d / soft)))
            })
            .collect();
        lower = a;
        aw = lw;
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyramid_with_unit_gains_is_identity() {
        let (w, h) = (97, 61);
        let l: Vec<f32> = (0..w * h).map(|i| ((i * 37) % 101) as f32).collect();
        let out = pyramid_amplify(&l, w, h, &[1.0; 7], CONTRAST_SOFT);
        let err = out.iter().zip(&l).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(err < 1e-2, "{err}");
    }

    #[test]
    fn flat_image_keeps_contrast_stage_unchanged() {
        let (w, h) = (64, 48);
        let mut rgb = vec![4000f32; w * h * 3];
        local_contrast(&mut rgb, w, h, 16384.0, &CONTRAST_GAINS, CONTRAST_SOFT);
        assert!(rgb.iter().all(|v| (v - 4000.0).abs() < 0.5), "{:?}", &rgb[..3]);
    }

    #[test]
    fn blend_keeps_camera_colour_in_the_dark_only() {
        let st = ColorLevel { matrix: [1.6, -0.4, -0.2, -0.3, 1.5, -0.2, -0.1, -0.4, 1.5], iso: 1.0, level: 1.0 / 16384.0, signal: 1.0, mix: MIX_DP };
        assert!(st.fraction([3.0, 2.0, 1.5]) > 0.9);
        assert!(st.fraction([3000.0, 2000.0, 1500.0]) < 0.01);
        // grey stays grey either way
        let g = st.pixel([5.0, 5.0, 5.0]);
        assert!((g[0] - g[1]).abs() < 1e-3 && (g[1] - g[2]).abs() < 1e-3);
    }

    #[test]
    fn clamp_removes_single_chroma_outlier() {
        let (w, h) = (9, 9);
        let mut rgb = vec![100f32; w * h * 3];
        rgb[(4 * w + 4) * 3] = 160.0;
        chroma_limit(&mut rgb, w, h, 1, 0);
        let p = &rgb[(4 * w + 4) * 3..(4 * w + 4) * 3 + 3];
        assert!((p[0] - p[1]).abs() < 1e-2 && (p[1] - p[2]).abs() < 1e-2, "{p:?}");
    }

    /// The blur in its first, plain form (reference for the vectorised one).
    fn binomial_plain(src: &[f32], w: usize, h: usize, step: usize) -> Vec<f32> {
        const K: [f32; 5] = BINOMIAL;
        let (w2, h2) = (w.div_ceil(step), h.div_ceil(step));
        let mut tmp = vec![0f32; w2 * h];
        for y in 0..h {
            for x2 in 0..w2 {
                tmp[y * w2 + x2] = (0..5).map(|i| K[i] * src[y * w + (step * x2 + i).saturating_sub(2).min(w - 1)]).sum();
            }
        }
        let mut out = vec![0f32; w2 * h2];
        for y2 in 0..h2 {
            for x2 in 0..w2 {
                out[y2 * w2 + x2] = (0..5).map(|i| K[i] * tmp[(step * y2 + i).saturating_sub(2).min(h - 1) * w2 + x2]).sum();
            }
        }
        out
    }

    #[test]
    fn blur_and_shrink_are_bit_identical_to_the_plain_form() {
        for (w, h) in [(1, 1), (2, 3), (5, 4), (67, 41)] {
            let src: Vec<f32> = (0..w * h).map(|i| ((i * 7919) % 1013) as f32 * 0.37 - 150.0).collect();
            let a = binomial(&src, w, h);
            assert!(a.iter().zip(&binomial_plain(&src, w, h, 1)).all(|(x, y)| x.to_bits() == y.to_bits()), "{w}x{h}");
            let (b, _, _) = shrink(&src, w, h);
            assert!(b.iter().zip(&binomial_plain(&src, w, h, 2)).all(|(x, y)| x.to_bits() == y.to_bits()), "shrink {w}x{h}");
        }
    }

    #[test]
    fn clamp_fast_form_is_bit_identical() {
        for (w, h) in [(3, 3), (4, 7), (61, 37)] {
            let mut seed = 12345u32;
            let rgb: Vec<f32> = (0..w * h * 3)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    (seed >> 8) as f32 / 4096.0 - 800.0
                })
                .collect();
            let (mut a, mut b) = (rgb.clone(), rgb);
            chroma_limit_with(&mut a, w, h, 1, 0, true);
            chroma_limit_with(&mut b, w, h, 1, 0, false);
            assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()), "{w}x{h}");
        }
    }

    #[test]
    fn fine_correction_keeps_grey_and_luma() {
        let mut t = vec![0.0; 210];
        t[105..].fill(1.0);
        for r in 0..5 {
            t[r * 21 + 7] = 5.0;
            t[105 + r * 21 + 12] = 1.2;
        }
        let a = Axes::from_table(&t).unwrap();
        let mut g = [300.0f32, 300.0, 300.0];
        a.apply(&mut g);
        assert!(g.iter().all(|v| (v - 300.0).abs() < 1e-3));
        let mut p = [400.0f32, 300.0, 100.0];
        let y = |p: &[f32; 3]| YCC[0] * p[0] + YCC[1] * p[1] + YCC[2] * p[2];
        let y0 = y(&p);
        a.apply(&mut p);
        assert!((y(&p) - y0).abs() < 1e-2);
    }
}
