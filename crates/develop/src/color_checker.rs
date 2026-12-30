//! Colour chart calibration: a correction matrix measured from a photo of a colour chart (ColorChecker Classic, 24
//! patches).
//!
//! Principle after darktable's "color calibration" module (GPL-3.0-or-later, src/iop/channelmixerrgb.c: patches of a
//! chart measured in the scene-linear image, a 3×3 matrix fitted to the reference values, ΔE shown per patch); own
//! implementation:
//! - The patches are sampled in the scene-linear rendering of the photo (linear sRGB primaries, after the camera
//!   matrix and white balance, before tone curve and look), the central half of each patch.
//! - The grey patches neutral 8 … neutral 3.5 set exposure and the chart's white balance (a gain per channel, used for
//!   the fit and the ΔE figures only); the white balance of the photo itself stays the user's.
//! - The matrix acts in linear Rec. 2020 and keeps white (every row sums to 1), so neutrals and the brightness stay.
//!   Least squares in linear RGB as the start, then refined on the mean ΔE00 of all patches (Levenberg–Marquardt).
//! - The chart may lie rotated by 180° or mirrored on the photo: the orientation with the smallest ΔE before the fit
//!   is taken.
//!
//! Reference values: X-Rite (now Calibrite), "ColorChecker Classic" L*a*b* (D50, 2° observer) of charts made after
//! November 2014, as published by the maker for the chart ("New color specifications for ColorChecker SG and Classic
//! Charts", X-Rite 2014). The Calibrite ColorChecker Classic, Passport and Mini carry the same 24 colours.

use serde::{Deserialize, Serialize};

use crate::matrix::Mat3;
use crate::Linear;

/// Columns and rows of the ColorChecker Classic.
pub const COLUMNS: usize = 6;
pub const ROWS: usize = 4;
pub const PATCHES: usize = COLUMNS * ROWS;

/// Names of the 24 patches, row by row from "dark skin" (top left, when the grey row is at the bottom).
pub const NAMES: [&str; PATCHES] = [
    "Dark skin",
    "Light skin",
    "Blue sky",
    "Foliage",
    "Blue flower",
    "Bluish green",
    "Orange",
    "Purplish blue",
    "Moderate red",
    "Purple",
    "Yellow green",
    "Orange yellow",
    "Blue",
    "Green",
    "Red",
    "Yellow",
    "Magenta",
    "Cyan",
    "White 9.5",
    "Neutral 8",
    "Neutral 6.5",
    "Neutral 5",
    "Neutral 3.5",
    "Black 2",
];

/// L*a*b* (D50) of the patches, X-Rite specification for charts after November 2014.
pub const CLASSIC_LAB: [[f64; 3]; PATCHES] = [
    [37.54, 14.37, 14.92],
    [64.66, 19.27, 17.50],
    [49.32, -3.82, -22.54],
    [43.46, -12.74, 22.72],
    [54.94, 9.61, -24.79],
    [70.48, -32.26, -0.37],
    [62.73, 35.83, 56.50],
    [39.43, 10.75, -45.17],
    [50.57, 48.64, 16.67],
    [30.10, 22.54, -20.87],
    [71.77, -24.13, 58.19],
    [71.51, 18.24, 67.37],
    [28.37, 15.42, -49.80],
    [54.38, -39.72, 32.27],
    [42.43, 51.05, 28.62],
    [81.80, 2.67, 80.41],
    [50.63, 51.28, -14.12],
    [49.57, -29.71, -28.32],
    [95.19, -1.03, 2.93],
    [81.29, -0.57, 0.44],
    [66.89, -0.75, -0.06],
    [50.76, -0.13, 0.14],
    [35.63, -0.46, -0.48],
    [20.64, 0.07, -0.46],
];

/// Grey patches for exposure and white balance of the chart (neutral 8 … neutral 3.5; white may clip, black is noisy).
const GREYS: std::ops::Range<usize> = 19..23;

/// A stored correction (`Settings::chart`): the matrix and the figures shown in the panel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartCorrection {
    /// 3×3 in linear Rec. 2020 (D65), rows sum to 1
    pub matrix: [[f32; 3]; 3],
    /// Mean ΔE00 of the 24 patches before and after
    pub delta_e: [f32; 2],
}

/// The matrix of `c` in linear sRGB primaries (`S⁻¹·K·S` with S = sRGB → Rec. 2020): the same correction for a pipeline
/// whose linear stage has sRGB primaries (Sigma photos).
pub fn srgb_matrix(c: &ChartCorrection) -> Option<Mat3> {
    let s = rec2020_from_srgb()?;
    let k = Mat3(std::array::from_fn(|i| c.matrix[i / 3][i % 3] as f64));
    Some(s.inverse()?.mul(&k).mul(&s))
}

/// The correction of `s` for a Sigma pipeline (linear sRGB primaries); none for black and white or with the layer
/// mixer (they replace the camera colour the chart was measured with).
pub fn sigma_matrix(s: &crate::Settings) -> Option<Mat3> {
    s.chart.as_ref().filter(|_| !s.monochrome && s.layer_matrix.is_none() && !s.bypass.calibration).and_then(srgb_matrix)
}

fn rec2020_from_srgb() -> Option<Mat3> {
    let m = graineo_color::LinearSpace::Rec2020.from_srgb().ok()?;
    Some(Mat3(std::array::from_fn(|i| m[i / 3][i % 3])))
}

// ── Colour math (f64) ─────────────────────────────────────────────────────────────────────────────────────────────

/// Linear sRGB → XYZ (D50), Bradford-adapted (the colorants of the ICC sRGB profile).
const SRGB_TO_XYZ_D50: [f64; 9] = [0.4360747, 0.3850649, 0.1430804, 0.2225045, 0.7168786, 0.0606169, 0.0139322, 0.0971045, 0.7141733];
const D50: [f64; 3] = [0.96422, 1.0, 0.82521];

/// CIE L*a*b* (D50) of a linear sRGB value.
pub fn lab_from_linear_srgb(rgb: [f64; 3]) -> [f64; 3] {
    let xyz = Mat3(SRGB_TO_XYZ_D50).apply(rgb);
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(xyz[0] / D50[0]), f(xyz[1] / D50[1]), f(xyz[2] / D50[2]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Linear sRGB of a L*a*b* (D50) value.
pub fn linear_srgb_from_lab(lab: [f64; 3]) -> [f64; 3] {
    let fy = (lab[0] + 16.0) / 116.0;
    let (fx, fz) = (fy + lab[1] / 500.0, fy - lab[2] / 200.0);
    let inv = |f: f64| if f.powi(3) > 216.0 / 24389.0 { f.powi(3) } else { (116.0 * f - 16.0) * 27.0 / 24389.0 };
    let xyz = [inv(fx) * D50[0], inv(fy) * D50[1], inv(fz) * D50[2]];
    Mat3(SRGB_TO_XYZ_D50).inverse().expect("sRGB matrix").apply(xyz)
}

/// Colour difference CIEDE2000 (Sharma, Wu, Dalal 2005; kL = kC = kH = 1).
pub fn de00(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (l1, a1, b1) = (a[0], a[1], a[2]);
    let (l2, a2, b2) = (b[0], b[1], b[2]);
    let cb = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
    let g = 0.5 * (1.0 - (cb.powi(7) / (cb.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let hue = |y: f64, x: f64| if x == 0.0 && y == 0.0 { 0.0 } else { y.atan2(x).to_degrees().rem_euclid(360.0) };
    let (h1, h2) = (hue(b1, a1p), hue(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let mut dh = h2 - h1;
    if dh > 180.0 {
        dh -= 360.0;
    } else if dh < -180.0 {
        dh += 360.0;
    }
    if c1p * c2p == 0.0 {
        dh = 0.0;
    }
    let dh_big = 2.0 * (c1p * c2p).sqrt() * (dh.to_radians() / 2.0).sin();
    let lb = (l1 + l2) / 2.0;
    let cbp = (c1p + c2p) / 2.0;
    let hs = h1 + h2;
    let hb = if c1p * c2p == 0.0 {
        hs
    } else if (h1 - h2).abs() > 180.0 {
        if hs < 360.0 { (hs + 360.0) / 2.0 } else { (hs - 360.0) / 2.0 }
    } else {
        hs / 2.0
    };
    let t = 1.0 - 0.17 * (hb - 30.0).to_radians().cos() + 0.24 * (2.0 * hb).to_radians().cos() + 0.32 * (3.0 * hb + 6.0).to_radians().cos()
        - 0.2 * (4.0 * hb - 63.0).to_radians().cos();
    let dth = 30.0 * (-((hb - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cbp.powi(7) / (cbp.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lb - 50.0).powi(2) / (20.0 + (lb - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cbp;
    let sh = 1.0 + 0.015 * cbp * t;
    let rt = -(2.0 * dth).to_radians().sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dh_big / sh).powi(2) + rt * (dc / sc) * (dh_big / sh)).sqrt()
}

// ── Grid on the photo ─────────────────────────────────────────────────────────────────────────────────────────────

/// Projective map of the unit square onto the quadrilateral `c` (top left, top right, bottom right, bottom left).
#[derive(Clone, Copy, Debug)]
pub struct Quad {
    h: [f64; 9],
}

impl Quad {
    pub fn new(c: [[f32; 2]; 4]) -> Option<Quad> {
        // Heckbert's square-to-quad mapping
        let p = c.map(|q| [q[0] as f64, q[1] as f64]);
        let (x0, y0, x1, y1, x2, y2, x3, y3) = (p[0][0], p[0][1], p[1][0], p[1][1], p[2][0], p[2][1], p[3][0], p[3][1]);
        let (sx, sy) = (x0 - x1 + x2 - x3, y0 - y1 + y2 - y3);
        let h = if sx.abs() < 1e-12 && sy.abs() < 1e-12 {
            [x1 - x0, x2 - x1, x0, y1 - y0, y2 - y1, y0, 0.0, 0.0, 1.0]
        } else {
            let (dx1, dx2, dy1, dy2) = (x1 - x2, x3 - x2, y1 - y2, y3 - y2);
            let den = dx1 * dy2 - dx2 * dy1;
            if den.abs() < 1e-12 {
                return None;
            }
            let g = (sx * dy2 - dx2 * sy) / den;
            let hh = (dx1 * sy - sx * dy1) / den;
            [x1 - x0 + g * x1, x3 - x0 + hh * x3, x0, y1 - y0 + g * y1, y3 - y0 + hh * y3, y0, g, hh, 1.0]
        };
        let q = Quad { h };
        // the corners must not fold over (convex, same turning direction)
        let cross = |a: [f64; 2], b: [f64; 2], o: [f64; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
        let turns: Vec<f64> = (0..4).map(|i| cross(p[(i + 1) % 4], p[(i + 3) % 4], p[i])).collect();
        (turns.iter().all(|t| *t > 0.0) || turns.iter().all(|t| *t < 0.0)).then_some(q)
    }

    /// Point at (u, v) of the unit square.
    pub fn at(&self, u: f64, v: f64) -> [f64; 2] {
        let h = &self.h;
        let w = h[6] * u + h[7] * v + h[8];
        [(h[0] * u + h[1] * v + h[2]) / w, (h[3] * u + h[4] * v + h[5]) / w]
    }
}

/// Centre of patch `i` (row by row) in unit-square coordinates.
pub fn patch_uv(i: usize) -> [f64; 2] {
    [((i % COLUMNS) as f64 + 0.5) / COLUMNS as f64, ((i / COLUMNS) as f64 + 0.5) / ROWS as f64]
}

/// Outline of the measured area of patch `i` (the central half of its cell), as four points on the photo.
pub fn patch_outline(q: &Quad, i: usize) -> [[f64; 2]; 4] {
    let [u, v] = patch_uv(i);
    let (du, dv) = (0.25 / COLUMNS as f64, 0.25 / ROWS as f64);
    [q.at(u - du, v - dv), q.at(u + du, v - dv), q.at(u + du, v + dv), q.at(u - du, v + dv)]
}

/// One measured patch: mean of the scene-linear values and their spread (relative standard deviation of the brightness).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub rgb: [f64; 3],
    pub spread: f64,
}

/// Mean over the central half of each patch (a 9 × 9 point grid, bilinear). `None`: the grid lies outside the image.
pub fn sample(img: &Linear, q: &Quad) -> Option<[Sample; PATCHES]> {
    const N: usize = 9;
    let (w, h) = (img.width, img.height);
    if w < 2 || h < 2 || img.data.len() < w * h * 3 {
        return None;
    }
    let px = |x: usize, y: usize, c: usize| img.data[(y * w + x) * 3 + c] as f64;
    let bilinear = |p: [f64; 2]| -> Option<[f64; 3]> {
        let (x, y) = (p[0] - 0.5, p[1] - 0.5);
        if !(x >= 0.0 && y >= 0.0 && x <= (w - 1) as f64 && y <= (h - 1) as f64) {
            return None;
        }
        let (x0, y0) = ((x.floor() as usize).min(w - 2), (y.floor() as usize).min(h - 2));
        let (fx, fy) = (x - x0 as f64, y - y0 as f64);
        Some(std::array::from_fn(|c| {
            let top = px(x0, y0, c) * (1.0 - fx) + px(x0 + 1, y0, c) * fx;
            let bottom = px(x0, y0 + 1, c) * (1.0 - fx) + px(x0 + 1, y0 + 1, c) * fx;
            top * (1.0 - fy) + bottom * fy
        }))
    };
    let mut out = [Sample { rgb: [0.0; 3], spread: 0.0 }; PATCHES];
    for (i, o) in out.iter_mut().enumerate() {
        let [u, v] = patch_uv(i);
        let mut sum = [0.0; 3];
        let mut ys = Vec::with_capacity(N * N);
        for a in 0..N {
            for b in 0..N {
                let du = ((a as f64 + 0.5) / N as f64 - 0.5) * 0.5 / COLUMNS as f64;
                let dv = ((b as f64 + 0.5) / N as f64 - 0.5) * 0.5 / ROWS as f64;
                let p = bilinear(q.at(u + du, v + dv))?;
                if !p.iter().all(|v| v.is_finite()) {
                    return None;
                }
                (0..3).for_each(|c| sum[c] += p[c]);
                ys.push(0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]);
            }
        }
        let n = (N * N) as f64;
        let rgb = sum.map(|s| s / n);
        let mean = ys.iter().sum::<f64>() / n;
        let var = ys.iter().map(|y| (y - mean).powi(2)).sum::<f64>() / n;
        *o = Sample { rgb, spread: if mean > 1e-9 { var.sqrt() / mean } else { 0.0 } };
    }
    Some(out)
}

// ── Fit ───────────────────────────────────────────────────────────────────────────────────────────────────────────

/// How the 24 values were laid on the chart: index of the measured value for each reference patch.
fn orientations() -> [[usize; PATCHES]; 4] {
    let at = |f: &dyn Fn(usize, usize) -> (usize, usize)| -> [usize; PATCHES] {
        std::array::from_fn(|i| {
            let (c, r) = f(i % COLUMNS, i / COLUMNS);
            r * COLUMNS + c
        })
    };
    [
        at(&|c, r| (c, r)),
        at(&|c, r| (COLUMNS - 1 - c, ROWS - 1 - r)),
        at(&|c, r| (COLUMNS - 1 - c, r)),
        at(&|c, r| (c, ROWS - 1 - r)),
    ]
}

/// Grid position of reference patch `i` when the chart lies in `orientation` (0 as placed, 1 half turn, 2/3 mirrored).
pub fn grid_index(orientation: usize, i: usize) -> usize {
    orientations()[orientation % 4][i]
}

/// Result of a measurement.
#[derive(Clone, Debug)]
pub struct Fit {
    /// Correction in linear Rec. 2020, rows sum to 1
    pub matrix: [[f64; 3]; 3],
    /// ΔE00 per reference patch before and after
    pub before: [f64; PATCHES],
    pub after: [f64; PATCHES],
    /// Which corner holds "dark skin": 0 as placed, 1 turned by 180°, 2/3 mirrored
    pub orientation: usize,
    /// Colour cast of the grey patches in the photo (mean |a*b*| distance of neutral 8 … 3.5 before the chart's white
    /// balance), a hint to set the white balance with the eyedropper
    pub grey_cast: f64,
    /// Largest spread inside a patch (a misplaced grid shows high values)
    pub max_spread: f64,
}

impl Fit {
    pub fn mean_before(&self) -> f64 {
        self.before.iter().sum::<f64>() / PATCHES as f64
    }
    pub fn mean_after(&self) -> f64 {
        self.after.iter().sum::<f64>() / PATCHES as f64
    }
    pub fn max_after(&self) -> f64 {
        self.after.iter().cloned().fold(0.0, f64::max)
    }
    pub fn correction(&self) -> ChartCorrection {
        ChartCorrection { matrix: self.matrix.map(|r| r.map(|v| v as f32)), delta_e: [self.mean_before() as f32, self.mean_after() as f32] }
    }
}

/// Reference patches as linear sRGB (D50 Lab → D65-relative sRGB through the Bradford-adapted colorants).
pub fn reference_srgb() -> [[f64; 3]; PATCHES] {
    CLASSIC_LAB.map(linear_srgb_from_lab)
}

/// Gain per channel that maps the grey patches of `m` onto the reference greys (least squares per channel).
fn grey_gains(m: &[[f64; 3]; PATCHES], r: &[[f64; 3]; PATCHES]) -> Option<[f64; 3]> {
    let g: [f64; 3] = std::array::from_fn(|c| {
        let (num, den) = GREYS.fold((0.0, 0.0), |(n, d), i| (n + r[i][c] * m[i][c], d + m[i][c] * m[i][c]));
        if den > 1e-18 { num / den } else { f64::NAN }
    });
    g.iter().all(|v| v.is_finite() && *v > 0.0).then_some(g)
}

/// ΔE00 of every patch of `m` (already exposed and balanced) against the reference.
fn delta_e(m: &[[f64; 3]; PATCHES]) -> [f64; PATCHES] {
    std::array::from_fn(|i| de00(lab_from_linear_srgb(m[i]), CLASSIC_LAB[i]))
}

/// The matrix from its six free values (each row sums to 1).
fn from_params(p: &[f64; 6]) -> Mat3 {
    Mat3([p[0], p[1], 1.0 - p[0] - p[1], p[2], p[3], 1.0 - p[2] - p[3], p[4], p[5], 1.0 - p[4] - p[5]])
}

/// Applies the Rec. 2020 matrix `k` to linear sRGB values.
fn apply_srgb(k: &Mat3, s: &Mat3, s_inv: &Mat3, m: &[[f64; 3]; PATCHES]) -> [[f64; 3]; PATCHES] {
    let t = s_inv.mul(k).mul(s);
    m.map(|v| t.apply(v))
}

/// Least squares in linear Rec. 2020 with every row summing to 1 (Lagrange multiplier).
fn least_squares(a: &[[f64; 3]; PATCHES], b: &[[f64; 3]; PATCHES]) -> Option<[f64; 6]> {
    let mut p = [0.0; 6];
    for row in 0..3 {
        let mut m = [[0.0; 4]; 4];
        let mut rhs = [0.0; 4];
        for i in 0..PATCHES {
            for j in 0..3 {
                for k in 0..3 {
                    m[j][k] += a[i][j] * a[i][k];
                }
                rhs[j] += a[i][j] * b[i][row];
            }
        }
        for j in 0..3 {
            m[j][3] = 1.0;
            m[3][j] = 1.0;
        }
        rhs[3] = 1.0;
        let x = solve_n(m, rhs)?;
        p[row * 2] = x[0];
        p[row * 2 + 1] = x[1];
    }
    Some(p)
}

/// Fits the correction to the 24 measured patches (scene-linear sRGB primaries, as [`sample`] returns them).
pub fn fit(samples: &[Sample; PATCHES]) -> Result<Fit, &'static str> {
    let reference = reference_srgb();
    let s = rec2020_from_srgb().ok_or("colour space")?;
    let s_inv = s.inverse().ok_or("colour space")?;
    let raw: [[f64; 3]; PATCHES] = samples.map(|p| p.rgb);
    // orientation of the chart: the one whose balanced patches are closest to the reference
    let mut best: Option<(f64, usize, [[f64; 3]; PATCHES], [f64; 3])> = None;
    for (o, map) in orientations().iter().enumerate() {
        let m: [[f64; 3]; PATCHES] = std::array::from_fn(|i| raw[map[i]]);
        let Some(g) = grey_gains(&m, &reference) else { continue };
        let balanced = m.map(|v| [v[0] * g[0], v[1] * g[1], v[2] * g[2]]);
        let mean = delta_e(&balanced).iter().sum::<f64>() / PATCHES as f64;
        if best.as_ref().is_none_or(|b| mean < b.0) {
            best = Some((mean, o, balanced, g));
        }
    }
    let (_, orientation, balanced, gains) = best.ok_or("grey patches too dark")?;
    // cast of the photo's greys: one exposure for all channels instead of the per-channel gains
    let exposure = gains.iter().sum::<f64>() / 3.0;
    let grey_cast = GREYS
        .map(|i| {
            let m = orientations()[orientation][i];
            let lab = lab_from_linear_srgb(raw[m].map(|v| v * exposure));
            lab[1].hypot(lab[2])
        })
        .sum::<f64>()
        / GREYS.len() as f64;
    let before = delta_e(&balanced);
    // start: least squares in linear Rec. 2020
    let a = balanced.map(|v| s.apply(v));
    let b = reference.map(|v| s.apply(v));
    let mut p = least_squares(&a, &b).ok_or("measurement unusable")?;
    // refine on ΔE00 (Levenberg–Marquardt with a numeric Jacobian over the six free values)
    let residuals = |p: &[f64; 6]| delta_e(&apply_srgb(&from_params(p), &s, &s_inv, &balanced));
    let cost = |r: &[f64; PATCHES]| r.iter().map(|v| v * v).sum::<f64>();
    let mut r = residuals(&p);
    let mut lambda = 1e-3;
    for _ in 0..60 {
        let mut jac = [[0.0; 6]; PATCHES];
        for k in 0..6 {
            let mut q = p;
            q[k] += 1e-6;
            let rq = residuals(&q);
            for i in 0..PATCHES {
                jac[i][k] = (rq[i] - r[i]) / 1e-6;
            }
        }
        let mut jtj = [[0.0; 6]; 6];
        let mut jtr = [0.0; 6];
        for i in 0..PATCHES {
            for a in 0..6 {
                jtr[a] += jac[i][a] * r[i];
                for b in 0..6 {
                    jtj[a][b] += jac[i][a] * jac[i][b];
                }
            }
        }
        let mut improved = false;
        for _ in 0..8 {
            let mut m = jtj;
            for (d, row) in m.iter_mut().enumerate() {
                row[d] *= 1.0 + lambda;
            }
            let Some(step) = solve_n(m, jtr) else { break };
            let q: [f64; 6] = std::array::from_fn(|k| p[k] - step[k]);
            let rq = residuals(&q);
            if cost(&rq) < cost(&r) {
                let gain = cost(&r) - cost(&rq);
                p = q;
                r = rq;
                lambda = (lambda * 0.3).max(1e-9);
                improved = gain > 1e-10;
                break;
            }
            lambda *= 10.0;
        }
        if !improved {
            break;
        }
    }
    let k = from_params(&p);
    // a sane correction: no huge gains, no colour flipped
    if k.0.iter().any(|v| !v.is_finite() || v.abs() > 4.0) || k.inverse().is_none() || det(&k) < 0.05 {
        return Err("measurement unusable");
    }
    let max_spread = samples.iter().map(|s| s.spread).fold(0.0, f64::max);
    Ok(Fit { matrix: std::array::from_fn(|i| std::array::from_fn(|j| k.0[i * 3 + j])), before, after: r, orientation, grey_cast, max_spread })
}

fn det(m: &Mat3) -> f64 {
    let a = &m.0;
    a[0] * (a[4] * a[8] - a[5] * a[7]) - a[1] * (a[3] * a[8] - a[5] * a[6]) + a[2] * (a[3] * a[7] - a[4] * a[6])
}

/// Solves an n×n system (Gaussian elimination with pivoting).
fn solve_n<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
    for col in 0..N {
        let piv = (col..N).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        if a[piv][col].abs() < 1e-15 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        for row in col + 1..N {
            let f = a[row][col] / a[col][col];
            for k in col..N {
                a[row][k] -= f * a[col][k];
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = [0.0; N];
    for row in (0..N).rev() {
        let s: f64 = (row + 1..N).map(|k| a[row][k] * x[k]).sum();
        x[row] = (b[row] - s) / a[row][row];
    }
    Some(x)
}

/// A scene-linear image turned upright by `q` quarter turns clockwise.
pub fn upright(img: &Linear, q: u8) -> Linear {
    let (w, h) = (img.width, img.height);
    let q = q % 4;
    let (ow, oh) = if q % 2 == 1 { (h, w) } else { (w, h) };
    let mut data = vec![0f32; ow * oh * 3];
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match q {
                0 => (x, y),
                1 => (y, h - 1 - x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (w - 1 - y, x),
            };
            let s = (sy * w + sx) * 3;
            data[(y * ow + x) * 3..][..3].copy_from_slice(&img.data[s..s + 3]);
        }
    }
    Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: ow, height: oh, data, detail: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic photo of the chart: patches with gaps on a dark board, the patch colours run through `camera`
    /// (linear sRGB in, "camera" colours out), scaled by `exposure`.
    pub(crate) fn chart_photo(camera: &Mat3, exposure: f64, quad: [[f32; 2]; 4], w: usize, h: usize) -> Linear {
        let q = Quad::new(quad).unwrap();
        // inverse map by search: render in unit-square space through the forward map of every pixel's cell
        let reference = reference_srgb();
        let mut data = vec![0.02f32; w * h * 3];
        let steps = 900;
        for a in 0..steps {
            for b in 0..steps * ROWS / COLUMNS {
                let (u, v) = ((a as f64 + 0.5) / steps as f64, (b as f64 + 0.5) / (steps * ROWS / COLUMNS) as f64);
                let (cu, cv) = (u * COLUMNS as f64, v * ROWS as f64);
                let (fu, fv) = (cu.fract(), cv.fract());
                let inside = (0.12..0.88).contains(&fu) && (0.12..0.88).contains(&fv);
                let p = q.at(u, v);
                let (x, y) = (p[0] as isize, p[1] as isize);
                if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
                    continue;
                }
                let rgb = if inside {
                    let i = cv as usize * COLUMNS + cu as usize;
                    camera.apply(reference[i]).map(|v| v * exposure)
                } else {
                    [0.01; 3]
                };
                let o = (y as usize * w + x as usize) * 3;
                for c in 0..3 {
                    data[o + c] = rgb[c] as f32;
                }
            }
        }
        Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w, height: h, data, detail: None }
    }

    /// A camera with crosstalk: desaturated, a hue twist, but white stays white.
    fn camera() -> Mat3 {
        Mat3([0.80, 0.15, 0.05, 0.10, 0.82, 0.08, 0.02, 0.18, 0.80])
    }

    #[test]
    fn de00_matches_sharma_reference_pairs() {
        // pairs 1, 7 and 17 of Sharma, Wu, Dalal (2005), table 1
        let cases = [
            ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
            ([50.0, 0.0, 0.0], [50.0, -1.0, 2.0], 2.3669),
            ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
        ];
        for (a, b, e) in cases {
            assert!((de00(a, b) - e).abs() < 1e-3, "{a:?} {b:?}: {} ≠ {e}", de00(a, b));
        }
    }

    #[test]
    fn lab_round_trip_and_white() {
        for lab in CLASSIC_LAB {
            let back = lab_from_linear_srgb(linear_srgb_from_lab(lab));
            assert!(de00(lab, back) < 1e-6);
        }
        let white = lab_from_linear_srgb([1.0; 3]);
        assert!((white[0] - 100.0).abs() < 1e-3 && white[1].abs() < 0.01 && white[2].abs() < 0.01, "{white:?}");
    }

    #[test]
    fn grid_maps_corners_and_rejects_folded_quads() {
        let c = [[10.0, 20.0], [610.0, 40.0], [600.0, 430.0], [20.0, 400.0]];
        let q = Quad::new(c).unwrap();
        for (i, (u, v)) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].into_iter().enumerate() {
            let p = q.at(u, v);
            assert!((p[0] - c[i][0] as f64).abs() < 1e-6 && (p[1] - c[i][1] as f64).abs() < 1e-6, "{i}: {p:?}");
        }
        assert!(Quad::new([[0.0, 0.0], [100.0, 0.0], [0.0, 100.0], [100.0, 100.0]]).is_none(), "folded");
    }

    /// The matrix fitted to a synthetic chart photo brings the patches back onto the reference: ΔE00 well below 1
    /// after, clearly above before; white stays white; works on a tilted chart and on one turned by 180°.
    #[test]
    fn fit_on_a_synthetic_chart_hits_the_reference() {
        let cam = camera();
        for (quad, turned) in [
            ([[40.0, 30.0], [560.0, 50.0], [550.0, 400.0], [30.0, 380.0]], false),
            ([[550.0, 400.0], [30.0, 380.0], [40.0, 30.0], [560.0, 50.0]], true),
        ] {
            let img = chart_photo(&cam, 0.7, quad, 600, 440);
            let q = Quad::new(quad).unwrap();
            let s = sample(&img, &q).unwrap();
            let f = fit(&s).unwrap();
            assert_eq!(f.orientation, 0, "corner order follows the placed quad (turned {turned})");
            assert!(f.mean_before() > 3.0, "before {}", f.mean_before());
            assert!(f.mean_after() < 0.5, "after {}", f.mean_after());
            assert!(f.max_after() < 1.5, "max after {}", f.max_after());
            for row in f.matrix {
                assert!((row.iter().sum::<f64>() - 1.0).abs() < 1e-9);
            }
            assert!(f.grey_cast < 0.5, "neutral camera: no cast ({})", f.grey_cast);
            assert!(f.max_spread < 0.05, "uniform patches ({})", f.max_spread);
        }
    }

    /// A grid placed with "dark skin" at the wrong corner (chart upside down on the photo) is recognised.
    #[test]
    fn upside_down_chart_is_recognised() {
        let quad = [[40.0, 30.0], [560.0, 50.0], [550.0, 400.0], [30.0, 380.0]];
        let img = chart_photo(&camera(), 0.7, quad, 600, 440);
        let placed = [quad[2], quad[3], quad[0], quad[1]];
        let f = fit(&sample(&img, &Quad::new(placed).unwrap()).unwrap()).unwrap();
        assert_eq!(f.orientation, 1);
        assert!(f.mean_after() < 0.5, "after {}", f.mean_after());
    }

    #[test]
    fn upright_turns_clockwise() {
        // 2 × 1: left red, right blue → turned clockwise: top red, bottom blue
        let img = Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: 2, height: 1, data: vec![1.0, 0.0, 0.0, 0.0, 0.0, 1.0], detail: None };
        let t = upright(&img, 1);
        assert_eq!((t.width, t.height), (1, 2));
        assert_eq!(t.data, vec![1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        let t = upright(&img, 2);
        assert_eq!(t.data, vec![0.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
    }

    /// A colour cast of the photo is reported, but does not end up in the matrix (it keeps white).
    #[test]
    fn grey_cast_is_reported_not_fitted() {
        let warm = Mat3::diag([1.15, 1.0, 0.8]).mul(&camera());
        let quad = [[40.0, 30.0], [560.0, 50.0], [550.0, 400.0], [30.0, 380.0]];
        let img = chart_photo(&warm, 0.7, quad, 600, 440);
        let f = fit(&sample(&img, &Quad::new(quad).unwrap()).unwrap()).unwrap();
        assert!(f.grey_cast > 3.0, "cast {}", f.grey_cast);
        assert!(f.mean_after() < 0.6);
        for row in f.matrix {
            assert!((row.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        }
    }

    /// The correction in sRGB primaries is the same transform as in Rec. 2020.
    #[test]
    fn srgb_form_is_the_same_correction() {
        let c = ChartCorrection { matrix: [[1.1, -0.05, -0.05], [0.02, 0.95, 0.03], [0.0, -0.1, 1.1]], delta_e: [3.0, 1.0] };
        let k = srgb_matrix(&c).unwrap();
        let s = rec2020_from_srgb().unwrap();
        let v = [0.3, 0.5, 0.2];
        let direct = s.inverse().unwrap().apply(Mat3(std::array::from_fn(|i| c.matrix[i / 3][i % 3] as f64)).apply(s.apply(v)));
        let via = k.apply(v);
        assert!((0..3).all(|i| (direct[i] - via[i]).abs() < 1e-6));
        let white = k.apply([1.0; 3]);
        assert!(white.iter().all(|w| (w - 1.0).abs() < 1e-6), "{white:?}");
    }

    #[test]
    fn serialises_compactly() {
        let c = ChartCorrection { matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], delta_e: [3.5, 0.8] };
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(j, r#"{"matrix":[[1.0,0.0,0.0],[0.0,1.0,0.0],[0.0,0.0,1.0]],"deltaE":[3.5,0.8]}"#);
        assert_eq!(serde_json::from_str::<ChartCorrection>(&j).unwrap(), c);
    }
}
