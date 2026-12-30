//! Tonwert-Equalizer (tone equalizer): exposure per brightness zone.
//!
//! Nine zones from −8 EV to 0 EV (0 EV = white of the scene-linear image after exposure). Each zone gets an exposure
//! correction of −2 … +2 EV; between the zones the correction is interpolated smoothly. The correction is a factor
//! on all three channels in the linear stage (like light added to or taken from the scene), so colours keep their
//! ratios.
//!
//! Which zone a pixel belongs to is not decided by the pixel alone but by an edge-preserving brightness mask: a
//! guided filter (He, Sun & Tang, "Guided Image Filtering", ECCV 2010; fast variant on a reduced grid: He & Sun,
//! "Fast Guided Filter", 2015) smooths the brightness inside surfaces and keeps it at edges. A whole surface
//! (a face in backlight, the sky) therefore moves as one, local contrast inside it is kept, and there are no halos at
//! the edges.
//!
//! Method after darktable's tone equalizer (Aurélien Pierre, `src/iop/toneequal.c` and
//! `src/common/fast_guided_filter.h`, GPL-3.0): zones at −8 … 0 EV, radial-basis interpolation with eight Gaussians
//! (σ = √2 EV) fitted by least squares to the nine slider values, correction clamped to ±2 EV, mask diameter in
//! percent of the long image edge, guided-filter coefficients on a downscaled grid, upsampled bilinearly and applied
//! to the full-resolution brightness.
//! Own deviations: the Gaussians are fitted to the slider values in EV (darktable fits the linear factors), so all
//! sliders at 0 give exactly no change and the curve is linear in the sliders; and the guided filter runs on log2
//! brightness (EV) instead of linear brightness. The mask is then
//! independent of the exposure (it only shifts), so it is computed once per image and mask setting, and edges in the
//! shadows are kept as well as edges in the highlights.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Number of zones (sliders).
pub const ZONES: usize = 9;
/// Centre of each zone in EV (0 = white).
pub const ZONE_EV: [f32; ZONES] = [-8.0, -7.0, -6.0, -5.0, -4.0, -3.0, -2.0, -1.0, 0.0];
/// Slider range in EV.
pub const MAX_EV: f32 = 2.0;
/// Lower end of the zone range (the interpolation is only valid in −8 … 0 EV; brightness outside is clamped).
const MIN_EV: f32 = -8.0;
/// Gaussians of the interpolation: eight centres spread evenly over −8 … 0 EV (darktable).
const CENTERS: usize = 8;
/// Width of the Gaussians in EV (darktable's default `smoothing` = √2).
const SIGMA: f64 = std::f64::consts::SQRT_2;
/// Table resolution: entries per EV.
const LUT_PER_EV: usize = 512;
/// Lower bound of the brightness relative to white (−14 EV): noise around black does not decide the mask.
const FLOOR_EV: f32 = -14.0;

/// Settings of the tone equalizer (stored in the development settings as `toneEqualizer`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToneEq {
    /// Main slider "Ausgleich" in EV (−2 … +2): + brightens shadows and midtones, the highlights stay exactly as they
    /// are; − darkens highlights and midtones, the deep shadows stay exactly as they are (see [`balance_ev`])
    pub amount: f32,
    /// Fine adjustment: exposure correction per zone in EV (−2 … +2), from the darkest (−8 EV) to white (0 EV); adds to
    /// the main slider
    pub zones: [f32; ZONES],
    /// Mask smoothing: diameter of the guided filter in percent of the long image edge (1 … 25, default 5)
    pub smoothing: f32,
    /// Edge sharpness of the mask 0 … 1 (default 0.5): higher keeps the mask closer to edges
    pub edges: f32,
    /// Mask exposure in EV (−8 … +8, default 0): shifts the mask brightness before it is sorted into the zones
    #[serde(rename = "maskExposure")]
    pub mask_exposure: f32,
    /// Mask contrast (0.25 … 4, default 1): spreads the mask brightness around [`MASK_PIVOT_EV`]
    #[serde(rename = "maskContrast")]
    pub mask_contrast: f32,
}

impl Default for ToneEq {
    fn default() -> Self {
        Self { amount: 0.0, zones: [0.0; ZONES], smoothing: 5.0, edges: 0.5, mask_exposure: 0.0, mask_contrast: 1.0 }
    }
}

impl ToneEq {
    /// Does the equalizer change anything? (Main slider and all zones at 0: off, the image stays bit-identical.)
    pub fn active(&self) -> bool {
        self.amount != 0.0 || self.zones_active()
    }

    /// Is any fine-adjustment zone set?
    pub fn zones_active(&self) -> bool {
        self.zones.iter().any(|z| *z != 0.0)
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Is the mask compensation neutral (mask exposure 0, contrast 1)? Then the zone brightness is exactly the mask
    /// brightness plus the exposure, as before the compensation existed.
    /// Mask exposure and contrast within their ranges; values that are no numbers (broken or manipulated file) count
    /// as neutral, so they can never turn the image or a fitted value into NaN.
    pub fn mask_compensation(&self) -> (f32, f32) {
        let e = if self.mask_exposure.is_finite() { self.mask_exposure.clamp(-MASK_EXPOSURE_RANGE, MASK_EXPOSURE_RANGE) } else { 0.0 };
        let c = if self.mask_contrast.is_finite() { self.mask_contrast.clamp(MASK_CONTRAST_MIN, MASK_CONTRAST_MAX) } else { 1.0 };
        (e, c)
    }

    pub fn mask_neutral(&self) -> bool {
        self.mask_exposure == 0.0 && self.mask_contrast == 1.0
    }

    /// Key of the mask: it only depends on the image, smoothing and edge sharpness.
    pub fn mask_key(&self) -> (u32, u32) {
        ((self.smoothing.clamp(0.5, 50.0) * 100.0).round() as u32, (self.edges.clamp(0.0, 1.0) * 1000.0).round() as u32)
    }

    /// Regularisation ε of the guided filter in EV²: from 4 (very soft, edge sharpness 0) to 1/64 (edge sharpness 1).
    fn eps(&self) -> f32 {
        (2.0 - 8.0 * self.edges.clamp(0.0, 1.0)).exp2()
    }
}

/// Brightness estimate of a pixel: Euclidean norm of the three channels, scaled so that grey keeps its value (darktable's
/// default estimator "RGB euclidean norm"; saturated colours count a little brighter than their luminance, which keeps
/// strongly coloured highlights from being pushed).
#[inline]
pub fn brightness(p: [f32; 3]) -> f32 {
    ((p[0] * p[0] + p[1] * p[1] + p[2] * p[2]) * (1.0 / 3.0)).sqrt()
}

/// Cell size and grid size of the analysis of an image of `w × h`: at most ≈ 768 cells on the long edge, at least
/// 2 × 2 pixels per cell.
pub fn grid_cells(w: usize, h: usize) -> (usize, usize, usize) {
    let cell = w.max(h).max(1).div_ceil(768).max(2);
    (cell, w.div_ceil(cell).max(1), h.div_ceil(cell).max(1))
}

/// Lowest brightness the analysis takes the logarithm of, for white `white`.
pub fn floor_of(white: f32) -> f32 {
    white.max(1e-12) * FLOOR_EV.exp2()
}

/// Mean log2 brightness per cell of interleaved RGB `data` (`w × h`).
pub fn cell_means(data: &[f32], w: usize, h: usize, white: f32, cell: usize, gw: usize, gh: usize) -> Vec<f32> {
    let floor = floor_of(white);
    (0..gw * gh)
        .into_par_iter()
        .map(|k| {
            let (cx, cy) = (k % gw, k / gw);
            let (mut s, mut n) = (0f32, 0f32);
            for y in cy * cell..((cy + 1) * cell).min(h) {
                for x in cx * cell..((cx + 1) * cell).min(w) {
                    let i = (y * w + x) * 3;
                    s += brightness([data[i], data[i + 1], data[i + 2]]).max(floor).log2();
                    n += 1.0;
                }
            }
            if n > 0.0 { s / n } else { floor.log2() }
        })
        .collect()
}

/// Guided-filter coefficients of a whole image on a reduced grid: mask(EV) = a · log2(brightness) + b.
/// Depends only on the image and the mask settings, never on the zone sliders or the exposure.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Grid {
    /// Size of the analysed image
    pub width: usize,
    pub height: usize,
    /// Grid size and cell size (analysed pixels per grid cell)
    gw: usize,
    gh: usize,
    cell: usize,
    a: Vec<f32>,
    b: Vec<f32>,
    /// Mean log2 brightness per cell (the local mean the detail limit measures fine detail against, [`DetailLimit`])
    g: Vec<f32>,
    /// Mean log2 brightness per block of [`MID_CELLS`] × [`MID_CELLS`] cells (the coarser local mean the mid level of
    /// the detail limit measures against) and its size
    g2: Vec<f32>,
    /// Spread (variance, EV²) of the cell means inside each block: high where a hard edge crosses the block
    v2: Vec<f32>,
    gw2: usize,
    gh2: usize,
    /// Mean log2 brightness and spread per block of [`COARSE_CELLS`] × [`COARSE_CELLS`] cells (the object-sized local
    /// mean of the coarse level, [`DetailLimit::coarse`]) and the block grid's size; empty in grids from before 1.10.1
    #[serde(default)]
    g3: Vec<f32>,
    #[serde(default)]
    v3: Vec<f32>,
    #[serde(default)]
    gw3: usize,
    #[serde(default)]
    gh3: usize,
    /// Data value of white (0 EV before exposure) in the units of the analysed data
    white: f32,
    /// [`ToneEq::mask_key`] the grid was computed for
    pub key: (u32, u32),
}

/// Box mean with radius `r` (clamped window at the borders), rows and columns in parallel.
fn box_mean(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let s = &src[y * w..(y + 1) * w];
        let mut cs = vec![0f64; w + 1];
        for x in 0..w {
            cs[x + 1] = cs[x] + s[x] as f64;
        }
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r + 1).min(w));
            row[x] = ((cs[b] - cs[a]) / (b - a) as f64) as f32;
        }
    });
    // columns: blocks of columns in parallel, each with its own running sums
    const BLOCK: usize = 32;
    let cols: Vec<(usize, Vec<f32>)> = (0..w.div_ceil(BLOCK))
        .into_par_iter()
        .map(|blk| {
            let (x0, x1) = (blk * BLOCK, ((blk + 1) * BLOCK).min(w));
            let bw = x1 - x0;
            let mut cs = vec![0f64; (h + 1) * bw];
            for y in 0..h {
                for i in 0..bw {
                    cs[(y + 1) * bw + i] = cs[y * bw + i] + tmp[y * w + x0 + i] as f64;
                }
            }
            let mut out = vec![0f32; h * bw];
            for y in 0..h {
                let (a, b) = (y.saturating_sub(r), (y + r + 1).min(h));
                let n = (b - a) as f64;
                for i in 0..bw {
                    out[y * bw + i] = ((cs[b * bw + i] - cs[a * bw + i]) / n) as f32;
                }
            }
            (x0, out)
        })
        .collect();
    let mut out = vec![0f32; w * h];
    for (x0, block) in cols {
        let bw = block.len() / h.max(1);
        for y in 0..h {
            out[y * w + x0..y * w + x0 + bw].copy_from_slice(&block[y * bw..(y + 1) * bw]);
        }
    }
    out
}

impl Grid {
    /// Analyse interleaved RGB `data` (`w × h`, linear, any scale): `white` is the data value of white before
    /// exposure (e.g. 1 for values normalised to sensor saturation).
    pub fn analyze(data: &[f32], w: usize, h: usize, white: f32, t: &ToneEq) -> Self {
        let (cell, gw, gh) = grid_cells(w, h);
        Self::from_cell_means(cell_means(data, w, h, white, cell, gw, gh), w, h, white, t)
    }

    /// The grid from the mean log2 brightness per cell ([`cell_means`], or the same computed on the card,
    /// `analysis_gpu::ToneCells`) of an image of `w × h`.
    pub fn from_cell_means(g: Vec<f32>, w: usize, h: usize, white: f32, t: &ToneEq) -> Self {
        let long = w.max(h).max(1);
        let (cell, gw, gh) = grid_cells(w, h);
        // radius of the guided filter in grid cells (diameter in percent of the long edge)
        let diameter = t.smoothing.clamp(0.5, 50.0) / 100.0 * long as f32;
        let r = ((diameter / 2.0) / cell as f32).round().max(1.0) as usize;
        let eps = t.eps();
        // self-guided filter (guide = input): a = var / (var + ε), b = mean · (1 − a); then the window mean of a, b
        let mean = box_mean(&g, gw, gh, r);
        let mean2 = box_mean(&g.iter().map(|v| v * v).collect::<Vec<_>>(), gw, gh, r);
        let (a, b): (Vec<f32>, Vec<f32>) = mean
            .par_iter()
            .zip(mean2.par_iter())
            .map(|(&m, &m2)| {
                let var = (m2 - m * m).max(0.0);
                let a = var / (var + eps);
                (a, m - a * m)
            })
            .unzip();
        let a = box_mean(&a, gw, gh, r);
        let b = box_mean(&b, gw, gh, r);
        let (g2, v2, gw2, gh2) = block_means(&g, gw, gh, MID_CELLS);
        let (g3, v3, gw3, gh3) = block_means(&g, gw, gh, COARSE_CELLS);
        Self { width: w, height: h, gw, gh, cell, a, b, g, g2, v2, gw2, gh2, g3, v3, gw3, gh3, white: white.max(1e-12), key: t.mask_key() }
    }

    /// The same analysed image filtered with other mask settings (from the stored cell means, no new pass over the
    /// image): the edge-preserving mask of Shadows/Highlights beside the equalizer's own ([`crate::sh_zones`]).
    pub fn rederive(&self, t: &ToneEq) -> Self {
        Self::from_cell_means(self.g.clone(), self.width, self.height, self.white, t)
    }

    /// Data value of white the grid was analysed with.
    pub fn white(&self) -> f32 {
        self.white
    }

    /// Does this grid fit the mask settings?
    pub fn fits(&self, t: &ToneEq) -> bool {
        self.key == t.mask_key()
    }

    /// Coefficients (a, b) at a position in analysed pixels (pixel centres at +0.5), bilinear between the cell centres.
    #[inline]
    fn ab(&self, x: f32, y: f32) -> (f32, f32) {
        let c = self.cell as f32;
        let fx = (x / c - 0.5).clamp(0.0, (self.gw - 1) as f32);
        let fy = (y / c - 0.5).clamp(0.0, (self.gh - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.gw - 1), (y0 + 1).min(self.gh - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let lerp = |v: &[f32]| {
            let top = v[y0 * self.gw + x0] * (1.0 - tx) + v[y0 * self.gw + x1] * tx;
            let bottom = v[y1 * self.gw + x0] * (1.0 - tx) + v[y1 * self.gw + x1] * tx;
            top * (1.0 - ty) + bottom * ty
        };
        (lerp(&self.a), lerp(&self.b))
    }

    /// Means, spreads (blocks only, empty for cells), grid size and mean size in analysed pixels of one scale.
    fn scale(&self, scale: Scale) -> (&[f32], &[f32], usize, usize, f32) {
        match scale {
            Scale::Fine => (&self.g, &[], self.gw, self.gh, self.cell as f32),
            Scale::Mid => (&self.g2, &self.v2, self.gw2, self.gh2, (self.cell * MID_CELLS) as f32),
            Scale::Coarse => (&self.g3, &self.v3, self.gw3, self.gh3, (self.cell * COARSE_CELLS) as f32),
        }
    }

    /// Local mean log2 brightness around a position in analysed pixels for a pixel of log2 brightness `l` at one
    /// level of the [`DetailLimit`] (the means of its [`Scale`]): the means within
    /// `level.radius` of that grid, weighted by a tent over the distance and by their likeness to `l`,
    /// `1 / (1 + ((g − l)/τ)²)²`, so means across an edge (much brighter or darker than the pixel) hardly count and
    /// the mean stays on the pixel's side; and the spread (variance, EV²) of those means. `l` itself (spread 0) when
    /// no mean is near.
    #[inline]
    fn local_mean(&self, x: f32, y: f32, l: f32, level: &DetailLevel, scale: Scale) -> (f32, f32) {
        let (g, spreads, gw, gh, c) = self.scale(scale);
        if g.is_empty() {
            return (l, 0.0);
        }
        let fx = (x / c - 0.5).clamp(0.0, (gw - 1) as f32);
        let fy = (y / c - 0.5).clamp(0.0, (gh - 1) as f32);
        let r = level.radius;
        let (x0, x1) = ((fx - r).ceil().max(0.0) as usize, ((fx + r).floor() as usize).min(gw - 1));
        let (y0, y1) = ((fy - r).ceil().max(0.0) as usize, ((fy + r).floor() as usize).min(gh - 1));
        let inv_tau = 1.0 / level.tau;
        let zero = if level.centred { l } else { 0.0 };
        let (mut sw, mut sg, mut sgg) = (0f32, 0f32, 0f32);
        for cy in y0..=y1 {
            let wy = 1.0 - (cy as f32 - fy).abs() / r;
            if wy <= 0.0 {
                continue;
            }
            for cx in x0..=x1 {
                let wx = 1.0 - (cx as f32 - fx).abs() / r;
                if wx <= 0.0 {
                    continue;
                }
                let v = g[cy * gw + cx];
                let t = (v - l) * inv_tau;
                let q = 1.0 / (1.0 + t * t);
                let mut w = wx * wy * q * q;
                if !spreads.is_empty() && level.inner_inv_kappa2 > 0.0 {
                    // blocks a hard edge crosses (cell means disagree inside) hardly count
                    let u = spreads[cy * gw + cx] * level.inner_inv_kappa2;
                    w /= 1.0 + u * u;
                }
                let v = v - zero;
                sw += w;
                sg += w * v;
                sgg += w * v * v;
            }
        }
        // the pixel itself counts with `self_weight` (coarse level): where no like block is near (a small bright
        // object in dark surroundings) the mean stays on the pixel instead of following the few unlike blocks
        if level.self_weight > 0.0 {
            sw += level.self_weight;
            sg += level.self_weight * (l - zero);
            sgg += level.self_weight * (l - zero) * (l - zero);
        }
        if sw > 1e-6 {
            let m = sg / sw;
            (m + zero, (sgg / sw - m * m).max(0.0))
        } else {
            (l, 0.0)
        }
    }

    /// The detail of `l` at one level: its deviation from that level's local mean, softly limited with
    /// [`detail_shape`] and divided by `1 + (spread/κ²)²` ([`DetailLevel`]); and the spread.
    #[inline]
    fn level_detail(&self, x: f32, y: f32, l: f32, level: &DetailLevel, scale: Scale) -> (f32, f32) {
        self.level_detail_above(x, y, l, level, GlintLimit { sigma: level.sigma, inv_kappa2: level.inv_kappa2 }, scale)
    }

    /// [`Self::level_detail`] with another limit for `l` above the local mean (both are 0 at the mean: no seam).
    #[inline]
    fn level_detail_above(&self, x: f32, y: f32, l: f32, level: &DetailLevel, above: GlintLimit, scale: Scale) -> (f32, f32) {
        let (mean, spread) = self.local_mean(x, y, l, level, scale);
        let d = l - mean;
        let (sigma, inv_kappa2) = if d > 0.0 { (above.sigma, above.inv_kappa2) } else { (level.sigma, level.inv_kappa2) };
        let q = spread * inv_kappa2;
        (detail_shape(d, sigma) / (1.0 + q * q), spread)
    }

    /// `l` with its detail taken out at the levels of `limit` ([`DetailLimit`]).
    #[inline]
    fn limit_detail(&self, x: f32, y: f32, l: f32, limit: &DetailLimit) -> f32 {
        let (fine, spread) = self.level_detail_above(x, y, l, &limit.fine, limit.fine_above(), Scale::Fine);
        let d = l - fine;
        match &limit.mid {
            // only where the cell means vary (texture): a flat surface next to a soft edge keeps the fine decision
            Some(mid) => d - self.level_detail(x, y, d, mid, Scale::Mid).0 * texture_gate(spread, mid.texture_kappa2),
            None => d,
        }
    }

    /// The mask brightness `d` (log2, fine and mid detail already taken out) with the coarse level's detail taken out as
    /// well ([`DetailLimit::coarse`]).
    #[inline]
    fn limit_coarse(&self, x: f32, y: f32, d: f32, coarse: &DetailLevel) -> f32 {
        d - self.level_detail(x, y, d, coarse, Scale::Coarse).0
    }
}

/// Means and spreads (variance) of blocks of `f × f` values of a `w × h` grid (the last blocks may be smaller), with
/// the block grid's size.
fn block_means(g: &[f32], w: usize, h: usize, f: usize) -> (Vec<f32>, Vec<f32>, usize, usize) {
    let (bw, bh) = (w.div_ceil(f).max(1), h.div_ceil(f).max(1));
    let (m, v) = (0..bw * bh)
        .map(|k| {
            let (bx, by) = (k % bw, k / bw);
            let (mut s, mut ss, mut n) = (0f32, 0f32, 0f32);
            for y in by * f..((by + 1) * f).min(h) {
                for x in bx * f..((bx + 1) * f).min(w) {
                    let v = g[y * w + x];
                    s += v;
                    ss += v * v;
                    n += 1.0;
                }
            }
            if n > 0.0 { (s / n, (ss / n - (s / n) * (s / n)).max(0.0)) } else { (0.0, 0.0) }
        })
        .unzip();
    (m, v, bw, bh)
}

/// The mask of an image or of a part of it: a view into the [`Grid`] of the whole image. Crops and downscaled copies
/// take their part of the same grid, so preview, 100 % view and export see the same mask.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Mask {
    grid: Arc<Grid>,
    /// Position of pixel (i, j) of this image in the analysed image: (x0 + (i + 0.5) · step, y0 + (j + 0.5) · step)
    x0: f32,
    y0: f32,
    step: f32,
    pub width: usize,
    pub height: usize,
}

impl Mask {
    /// The mask of the analysed image itself.
    pub fn full(grid: Arc<Grid>) -> Self {
        let (width, height) = (grid.width, grid.height);
        Self { grid, x0: 0.0, y0: 0.0, step: 1.0, width, height }
    }

    /// The mask of a picture of `width × height` whose first pixel lies at `at` of the analysed image and whose pixels are
    /// `step` of its pixels wide.
    pub(crate) fn placed(grid: Arc<Grid>, at: [f32; 2], step: f32, width: usize, height: usize) -> Self {
        Self { grid, x0: at[0], y0: at[1], step, width, height }
    }

    /// The mask of the same image part with other mask settings ([`Grid::rederive`]).
    pub fn rederive(&self, t: &ToneEq) -> Self {
        if self.grid.fits(t) {
            return self.clone();
        }
        Self { grid: Arc::new(self.grid.rederive(t)), ..self.clone() }
    }

    /// The grid this mask comes from.
    pub fn grid(&self) -> &Arc<Grid> {
        &self.grid
    }

    /// Crop `[x, y, w, h]` (same rectangle as the image crop).
    pub fn crop(&self, x: usize, y: usize, w: usize, h: usize) -> Self {
        Self { grid: self.grid.clone(), x0: self.x0 + x as f32 * self.step, y0: self.y0 + y as f32 * self.step, step: self.step, width: w, height: h }
    }

    /// Downscaled by an integer factor (block means; the new pixel covers `factor` old ones).
    pub fn downsample(&self, factor: usize, w: usize, h: usize) -> Self {
        Self { grid: self.grid.clone(), x0: self.x0, y0: self.y0, step: self.step * factor as f32, width: w, height: h }
    }

    /// The part `region = [x, y, w, h]` of an image of size `full_w × full_h` that shows the same scene as the
    /// analysed image (e.g. full resolution, analysed at preview size).
    pub fn resample(grid: Arc<Grid>, full_w: usize, full_h: usize, region: [usize; 4]) -> Self {
        let step = (grid.width as f32 / full_w.max(1) as f32 + grid.height as f32 / full_h.max(1) as f32) / 2.0;
        Self { x0: region[0] as f32 * step, y0: region[1] as f32 * step, step, width: region[2], height: region[3], grid }
    }

    /// The pixel's own brightness in EV relative to white (before exposure), same scale as [`Self::ev`].
    #[inline]
    pub fn pixel_ev(&self, p: [f32; 3]) -> f32 {
        let g = &*self.grid;
        (brightness(p).max(g.white * FLOOR_EV.exp2()) / g.white).log2()
    }

    /// Mask brightness in EV relative to white (before exposure) of pixel (x, y) with the colour `p` (same units as
    /// the analysed data).
    #[inline]
    pub fn ev(&self, x: usize, y: usize, p: [f32; 3]) -> f32 {
        let g = &*self.grid;
        let l = brightness(p).max(g.white * FLOOR_EV.exp2()).log2();
        let (a, b) = g.ab(self.x0 + (x as f32 + 0.5) * self.step, self.y0 + (y as f32 + 0.5) * self.step);
        a * l + b - g.white.log2()
    }

    /// [`Self::ev`] with fine detail taken out ([`DetailLimit`]): the mask of the pixel's brightness minus its softly
    /// limited deviation from the local mean, `a · (l − shape(l − mean, σ) / (1 + (spread/κ²)²)) + b`; with a mid
    /// level the same step once more on the result, against the block means, scaled by [`texture_gate`].
    #[inline]
    pub fn ev_detail_limited(&self, x: usize, y: usize, p: [f32; 3], limit: &DetailLimit) -> f32 {
        let g = &*self.grid;
        let l = brightness(p).max(g.white * FLOOR_EV.exp2()).log2();
        let (px, py) = (self.x0 + (x as f32 + 0.5) * self.step, self.y0 + (y as f32 + 0.5) * self.step);
        let (a, b) = g.ab(px, py);
        a * g.limit_detail(px, py, l, limit) + b - g.white.log2()
    }

    /// [`Self::ev_detail_limited`] and, with a coarse level in `limit`, the same with the coarse level's detail taken
    /// out too (`(limited, coarse)`; without a coarse level both are equal).
    #[inline]
    pub fn ev_detail_limited_coarse(&self, x: usize, y: usize, p: [f32; 3], limit: &DetailLimit) -> (f32, f32) {
        let g = &*self.grid;
        let l = brightness(p).max(g.white * FLOOR_EV.exp2()).log2();
        let (px, py) = (self.x0 + (x as f32 + 0.5) * self.step, self.y0 + (y as f32 + 0.5) * self.step);
        let (a, b) = g.ab(px, py);
        // the mask with the fine and mid detail taken out; the coarse level acts on the mask itself, so the guided
        // filter's own local mean (b) cannot bring the shading of a bright object back
        let m = a * g.limit_detail(px, py, l, limit) + b;
        let mc = match &limit.coarse {
            Some(c) => g.limit_coarse(px, py, m, c),
            None => m,
        };
        let w = g.white.log2();
        (m - w, mc - w)
    }
}

/// Correction curve of the fine adjustment: correction in EV over the zone brightness, as a table over −8 … 0 EV.
#[derive(Clone, Debug)]
pub struct Curve {
    lut: Vec<f32>,
}

/// Centres of the eight Gaussians in EV.
fn centers() -> [f64; CENTERS] {
    std::array::from_fn(|j| MIN_EV as f64 + j as f64 * (-MIN_EV as f64) / (CENTERS - 1) as f64)
}

#[inline]
fn gauss(d: f64) -> f64 {
    (-d * d / (2.0 * SIGMA * SIGMA)).exp()
}

/// Least-squares weights of the Gaussians for the nine slider values (in EV): A·w ≈ zones (in EV), with
/// A[i][j] = gauss(zone_i − centre_j), solved over the normal equations (8 × 8, Gaussian elimination).
fn weights(zones: &[f32; ZONES]) -> [f64; CENTERS] {
    let c = centers();
    let a: Vec<[f64; CENTERS]> = ZONE_EV.iter().map(|&z| std::array::from_fn(|j| gauss(z as f64 - c[j]))).collect();
    let y: Vec<f64> = zones.iter().map(|&v| v.clamp(-MAX_EV, MAX_EV) as f64).collect();
    let mut m = [[0f64; CENTERS + 1]; CENTERS];
    for r in 0..CENTERS {
        for k in 0..CENTERS {
            m[r][k] = (0..ZONES).map(|i| a[i][r] * a[i][k]).sum();
        }
        m[r][CENTERS] = (0..ZONES).map(|i| a[i][r] * y[i]).sum();
    }
    for col in 0..CENTERS {
        let piv = (col..CENTERS).max_by(|&p, &q| m[p][col].abs().total_cmp(&m[q][col].abs())).unwrap_or(col);
        m.swap(col, piv);
        let d = m[col][col];
        if d.abs() < 1e-300 {
            continue;
        }
        for r in 0..CENTERS {
            if r != col {
                let f = m[r][col] / d;
                for k in col..=CENTERS {
                    m[r][k] -= f * m[col][k];
                }
            }
        }
    }
    std::array::from_fn(|j| if m[j][j].abs() < 1e-300 { 0.0 } else { m[j][CENTERS] / m[j][j] })
}

impl Curve {
    pub fn new(zones: &[f32; ZONES]) -> Self {
        let w = weights(zones);
        let c = centers();
        let n = (-MIN_EV) as usize * LUT_PER_EV;
        let lut = (0..=n)
            .map(|k| {
                let ev = MIN_EV as f64 + k as f64 / LUT_PER_EV as f64;
                let g: f64 = (0..CENTERS).map(|j| w[j] * gauss(ev - c[j])).sum();
                g.clamp(-MAX_EV as f64, MAX_EV as f64) as f32
            })
            .collect();
        Self { lut }
    }

    /// Correction in EV at zone brightness `ev` (clamped to −8 … 0 EV), interpolated in the table.
    #[inline]
    pub fn ev(&self, ev: f32) -> f32 {
        let t = (ev.clamp(MIN_EV, 0.0) - MIN_EV) * LUT_PER_EV as f32;
        let i = (t as usize).min(self.lut.len() - 2);
        let f = t - i as f32;
        self.lut[i] + f * (self.lut[i + 1] - self.lut[i])
    }

    /// Linear gain at zone brightness `ev`.
    #[inline]
    pub fn gain(&self, ev: f32) -> f32 {
        self.ev(ev).exp2()
    }
}

/// Header of [`Apply::pack`]: indices of its values.
/// WGSL of the tone equalizer's gain (`teq_gain`, `teq_parts`) for a packed [`Apply`], appended to the output stage's
/// kernels of the RAW and the Sigma pipeline (they declare the buffer `b` and `sm`).
pub const GPU_WGSL: &str = include_str!("tone_eq_gpu.wgsl");

pub const PACK_GW: usize = 0;
pub const PACK_GH: usize = 1;
pub const PACK_CELL: usize = 2;
pub const PACK_LOG_WHITE: usize = 3;
pub const PACK_FLOOR: usize = 4;
pub const PACK_X0: usize = 5;
pub const PACK_Y0: usize = 6;
pub const PACK_STEP: usize = 7;
pub const PACK_OFFSET: usize = 8;
pub const PACK_COMP: usize = 9;
pub const PACK_COMP_E: usize = 10;
pub const PACK_COMP_C: usize = 11;
pub const PACK_AMOUNT: usize = 12;
pub const PACK_A: usize = 13;
pub const PACK_B: usize = 14;
pub const PACK_CURVE: usize = 15;
pub const PACK_CURVE_LEN: usize = 16;
pub const PACK_EXTRA: usize = 17;
pub const PACK_EXTRA_LEN: usize = 18;
pub const PACK_EXTRA_LO: usize = 19;
pub const PACK_G: usize = 20;
pub const PACK_DETAIL_ON: usize = 21;
pub const PACK_DETAIL_SIGMA: usize = 22;
pub const PACK_DETAIL_TAU: usize = 23;
pub const PACK_DETAIL_RADIUS: usize = 24;
pub const PACK_BRAKE: usize = 25;
pub const PACK_DETAIL_INV_KAPPA2: usize = 26;
pub const PACK_MID_ON: usize = 27;
pub const PACK_MID_SIGMA: usize = 28;
pub const PACK_MID_TAU: usize = 29;
pub const PACK_MID_RADIUS: usize = 30;
pub const PACK_MID_INV_KAPPA2: usize = 31;
pub const PACK_G2: usize = 32;
pub const PACK_GW2: usize = 33;
pub const PACK_GH2: usize = 34;
pub const PACK_MID_CELL: usize = 35;
pub const PACK_V2: usize = 36;
pub const PACK_MID_INNER: usize = 37;
pub const PACK_MID_TEXTURE: usize = 38;
pub const PACK_COARSE_ON: usize = 39;
pub const PACK_COARSE_SIGMA: usize = 40;
pub const PACK_COARSE_TAU: usize = 41;
pub const PACK_COARSE_RADIUS: usize = 42;
pub const PACK_COARSE_INV_KAPPA2: usize = 43;
pub const PACK_COARSE_INNER: usize = 44;
pub const PACK_G3: usize = 45;
pub const PACK_GW3: usize = 46;
pub const PACK_GH3: usize = 47;
pub const PACK_COARSE_CELL: usize = 48;
pub const PACK_V3: usize = 49;
pub const PACK_COARSE_FROM: usize = 50;
pub const PACK_COARSE_SELF: usize = 51;
pub const PACK_GLINT_SIGMA: usize = 52;
pub const PACK_GLINT_INV_KAPPA2: usize = 53;
pub const PACK_CENTRED: usize = 54;
pub const PACK_HEADER: usize = 55;
/// Table resolution of [`ExtraCurve`] (entries per EV, as the fine adjustment).
pub const EXTRA_PER_EV: usize = LUT_PER_EV;

/// An added correction in EV over the uncompensated zone brightness (mask EV + exposure, 0 = white), as a table over
/// `lo … lo + len / EXTRA_PER_EV` EV (clamped outside). Built with [`ExtraCurve::monotone`], so the result stays
/// monotone where the mask follows the pixel (at edges).
#[derive(Clone, Debug)]
pub struct ExtraCurve {
    lut: Vec<f32>,
    lo: f32,
    /// Zone EV from which up the curve decides by the coarse level of the detail limit ([`DetailLimit::coarse`]);
    /// the curve must be 0 there. `None`: one decision for the whole curve.
    coarse_from: Option<f32>,
}

impl ExtraCurve {
    /// Table of `f` (correction in EV over zone EV) on `lo … hi`, with every falling stretch limited to a slope of
    /// `-max_fall` (0 < max_fall < 1) and integrated outwards from `anchor` (where the limited curve equals `f`).
    ///
    /// Why: at an edge the guided-filter mask follows the pixel (a → 1), so there the correction acts as a curve on
    /// the pixel's own brightness. A correction falling faster than 1 EV per EV would make brighter pixels come out
    /// darker than slightly darker ones (tone reversal: light outlines, dark railings turning lighter than the sky).
    /// With the slope limited the output rises at least by `1 − max_fall` per EV everywhere; inside a surface the mask
    /// is the local mean and the curve acts as before.
    pub fn monotone(f: impl Fn(f32) -> f32, lo: f32, hi: f32, anchor: f32, max_fall: f32) -> Self {
        let n = ((hi - lo) * EXTRA_PER_EV as f32).ceil() as usize + 1;
        let step = 1.0 / EXTRA_PER_EV as f32;
        let at = |i: usize| lo + i as f32 * step;
        let raw: Vec<f32> = (0..n).map(|i| f(at(i))).collect();
        let k0 = (((anchor - lo) * EXTRA_PER_EV as f32).round() as usize).min(n - 1);
        let mut lut = vec![0f32; n];
        lut[k0] = raw[k0];
        for i in k0 + 1..n {
            lut[i] = lut[i - 1] + (raw[i] - raw[i - 1]).max(-max_fall * step);
        }
        for i in (0..k0).rev() {
            // going down: a fall towards brighter (raw[i+1] < raw[i]) is limited
            lut[i] = lut[i + 1] - (raw[i + 1] - raw[i]).max(-max_fall * step);
        }
        Self { lut, lo, coarse_from: None }
    }

    /// The part of the curve above `split` (zone EV, where the curve is 0) decides by the coarse level of the detail
    /// limit ([`DetailLimit::coarse`]), the part below by the fine and mid levels.
    pub fn with_coarse_from(mut self, split: Option<f32>) -> Self {
        self.coarse_from = split;
        self
    }

    /// The correction of a pixel whose decisions are `fine` (fine and mid levels) and `coarse` (with the coarse level):
    /// below [`Self::coarse_from`] by `fine`, above by `coarse` (the curve is 0 at the split, so the parts add).
    #[inline]
    pub fn ev_split(&self, fine: f32, coarse: f32) -> f32 {
        match self.coarse_from {
            Some(s) => self.ev(fine.min(s)) + self.ev(coarse.max(s)) - self.ev(s),
            None => self.ev(fine),
        }
    }

    /// Correction in EV at zone brightness `ev` (clamped to the table), interpolated.
    #[inline]
    pub fn ev(&self, ev: f32) -> f32 {
        let t = ((ev - self.lo) * EXTRA_PER_EV as f32).clamp(0.0, (self.lut.len() - 1) as f32);
        let i = (t as usize).min(self.lut.len() - 2);
        let f = t - i as f32;
        self.lut[i] + f * (self.lut[i + 1] - self.lut[i])
    }
}

/// Soft limit of the deviation `d` (EV) with width `sigma`: `d / (1 + (d/σ)²)`. Follows `d` for small deviations,
/// peaks at `σ/2` for `d = σ` and falls back towards 0 for large ones.
#[inline]
pub fn detail_shape(d: f32, sigma: f32) -> f32 {
    let t = d / sigma;
    d / (1.0 + t * t)
}

/// Detail limit of an added curve ([`Apply::with_detail_limit`]): the curve decides by the surroundings, fine detail
/// keeps its contrast.
///
/// The edge-preserving mask (small ε) follows every pixel by its coefficient a (mask = a · l + b): fully at an edge
/// (wanted, no halo), but also largely inside strong texture (grass, foliage, fur with 0.2–0.4 EV between blades),
/// where the curve then acts on each pixel like a global tone curve and its falling stretches compress the texture.
/// With the limit the mask sees the pixel's brightness `l` minus its fine detail: the deviation from the local mean
/// (the grid's cell means, a few pixels of the analysed image), softly limited with [`detail_shape`]. Small deviations
/// (texture) leave the decision, so a patch of grass gets one gain and keeps its contrast; large ones (an edge
/// crossing the cell) fall back to the pixel itself, so the mask follows the edge as before and no halo forms; so do
/// pixels on the transition of a hard edge, whose surrounding cell means disagree strongly (their spread). Away
/// from edges and texture (pixel = local mean) the decision is exactly the plain mask. Idea after RapidRAW's
/// Shadows/Highlights (region = log luminance − 0.9 · shape(detail)), here inside the guided filter's mask.
///
/// Two levels, like two steps of a Laplacian pyramid with a soft limit per step: the fine level takes out texture of a
/// few pixels against the cell means; the optional mid level then takes out the shading of leaves and clumps (tens
/// of pixels) against the means of blocks of cells, so it keeps its contrast too (a lifted field of leaves stays
/// three-dimensional instead of flattening where the curve falls). Blocks a hard edge crosses hardly count in the mid
/// mean ([`DetailLevel::inner_inv_kappa2`]), so flat surfaces next to an edge keep their own mean, and the mid level
/// only acts inside texture ([`DetailLevel::texture_kappa2`]).
#[derive(Clone, Copy, Debug)]
pub struct DetailLimit {
    /// Fine level: deviations from the cell means (texture of a few pixels: blades, needles)
    pub fine: DetailLevel,
    /// Mid level (optional): deviations of the fine-limited brightness from the block means of [`MID_CELLS`] ×
    /// [`MID_CELLS`] cells (the shading of leaves, clumps and folds over tens of pixels), taken out after the fine level
    pub mid: Option<DetailLevel>,
    /// Coarse level (optional): deviations of the mid-limited brightness from the means of blocks of
    /// [`COARSE_CELLS`] × [`COARSE_CELLS`] cells, weighted by their likeness to it (object-sized: the shading of a white
    /// shoe cap, a cloud, a wall). It only decides the part of the added curve above [`ExtraCurve::coarse_from`]
    /// (Highlights lowered), so a bright object moves as one and keeps its shading; the curve below keeps the decision
    /// of the fine and mid levels. Without texture gate: it is meant for smooth shading.
    pub coarse: Option<DetailLevel>,
    /// Limit of the fine level for pixels brighter than their local mean (glints on wet stone, water, metal); `None`:
    /// the same as for darker pixels. Darker pixels (a rope, a branch before the sky) keep [`Self::fine`].
    pub glints: Option<GlintLimit>,
}

/// The fine level's limit for pixels brighter than their local mean ([`DetailLimit::glints`]).
#[derive(Clone, Copy, Debug)]
pub struct GlintLimit {
    /// Width of the soft limit in EV ([`DetailLevel::sigma`])
    pub sigma: f32,
    /// 1/κ² (EV⁻²) of the spread brake ([`DetailLevel::inv_kappa2`])
    pub inv_kappa2: f32,
}

impl DetailLimit {
    /// The limit of the fine level for pixels brighter than their local mean.
    fn fine_above(&self) -> GlintLimit {
        self.glints.unwrap_or(GlintLimit { sigma: self.fine.sigma, inv_kappa2: self.fine.inv_kappa2 })
    }
}

/// Which means a level of the [`DetailLimit`] measures against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scale {
    /// Cell means
    Fine,
    /// Block means of [`MID_CELLS`] × [`MID_CELLS`] cells
    Mid,
    /// Block means of [`COARSE_CELLS`] × [`COARSE_CELLS`] cells
    Coarse,
}

/// One level of the [`DetailLimit`].
#[derive(Clone, Copy, Debug)]
pub struct DetailLevel {
    /// Width of the soft limit in EV
    pub sigma: f32,
    /// Range width of the local mean in EV ([`Grid::local_mean`])
    pub tau: f32,
    /// Reach of the local mean in means of this level (cells or blocks)
    pub radius: f32,
    /// 1/κ² (EV⁻²): the removal is divided by `1 + (spread/κ²)²` (spread = variance of the weighted means), so
    /// where the means around the pixel disagree (a pixel on the transition of a hard edge, between both sides)
    /// the mask follows the pixel as without the limit, while the milder spread inside texture hardly counts
    pub inv_kappa2: f32,
    /// Mid level only, 1/κ² (EV⁻²) of the spread inside a block: a block's weight in the local mean is divided by
    /// `1 + (inner spread/κ²)²`, so blocks a hard edge crosses (half one side, half the other) hardly count and a
    /// flat surface next to the edge keeps its own mean; 0 = off
    pub inner_inv_kappa2: f32,
    /// Mid level only, κ² (EV²) of the texture gate: its removal is scaled by `spread / (spread + κ²)` with the
    /// spread of the fine level's cell means ([`texture_gate`]), so it acts inside texture (leaves, clumps) but not on
    /// a flat surface next to a soft edge (a lit field beside a shaded one), where it would draw a rim; 0 = off
    pub texture_kappa2: f32,
    /// Weight of the pixel's own value in the local mean (in units of a fully like block at the centre); 0 = off
    pub self_weight: f32,
    /// Sums of the local mean relative to the pixel instead of absolute. The spread is a small difference of large
    /// squares otherwise: rounding then moved the texture gate (κ² 0.005) by up to 0.0025 EV, differently on the card
    /// and on the processor. Off where edits already rendered with the absolute sums.
    pub centred: bool,
}

/// Share of the mid level's removal at a pixel whose cell means spread by `spread` (EV²): `spread / (spread + κ²)`,
/// 1 without a threshold (`kappa2` 0).
#[inline]
pub fn texture_gate(spread: f32, kappa2: f32) -> f32 {
    if kappa2 > 0.0 { spread / (spread + kappa2) } else { 1.0 }
}

/// Cells per block (each direction) of the mid level of the [`DetailLimit`].
pub const MID_CELLS: usize = 4;
/// Cells per block (each direction) of the coarse level of the [`DetailLimit`].
pub const COARSE_CELLS: usize = 8;


#[inline]
fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Brightening: the highlights from here up (EV, pixel and surroundings) stay exactly unchanged.
pub const PROTECT_HIGHLIGHTS_EV: f32 = -1.0;
/// Darkening: the deep shadows from here down (EV, pixel and surroundings) stay exactly unchanged.
pub const PROTECT_SHADOWS_EV: f32 = -7.0;

/// Correction in EV of the main slider "Ausgleich" for a pixel with its own brightness `pixel_ev` and the brightness
/// of its surroundings `zone_ev` (mask), both relative to white after exposure.
///
/// - `amount > 0` (brighten): full effect where the surroundings are darker than −4.5 EV, fading out to exactly 0 at
///   −1 EV; additionally the pixel's own brightness fades the effect out from −4 EV to exactly 0 at −1 EV. Pixels at
///   or above −1 EV (and pixels in surroundings at or above −1 EV) are never touched; the fade over 3 EV keeps the
///   result monotone up to +2 EV, so nothing below −1 EV is lifted past it or into clipping.
/// - `amount < 0` (darken): mirror image for the shadows: full effect from −3 EV up, nothing at or below −6.5 EV
///   surroundings or −7 EV pixel brightness.
#[inline]
pub fn balance_ev(amount: f32, pixel_ev: f32, zone_ev: f32) -> f32 {
    let a = amount.clamp(-MAX_EV, MAX_EV);
    if a > 0.0 {
        if pixel_ev >= PROTECT_HIGHLIGHTS_EV || zone_ev >= PROTECT_HIGHLIGHTS_EV {
            return 0.0;
        }
        a * (1.0 - smoothstep(-4.5, PROTECT_HIGHLIGHTS_EV, zone_ev)) * (1.0 - smoothstep(-4.0, PROTECT_HIGHLIGHTS_EV, pixel_ev))
    } else if a < 0.0 {
        if pixel_ev <= PROTECT_SHADOWS_EV || zone_ev <= -6.5 {
            return 0.0;
        }
        a * smoothstep(-6.5, -3.0, zone_ev) * smoothstep(PROTECT_SHADOWS_EV, -4.0, pixel_ev)
    } else {
        0.0
    }
}

/// Pivot of the mask contrast in EV (middle of the nine zones): contrast spreads the mask brightness around it.
pub const MASK_PIVOT_EV: f32 = -4.0;
/// Range of the mask exposure in EV.
pub const MASK_EXPOSURE_RANGE: f32 = 8.0;
/// Range of the mask contrast.
pub const MASK_CONTRAST_MIN: f32 = 0.25;
pub const MASK_CONTRAST_MAX: f32 = 4.0;
/// "Fit mask": the 5th and 95th percentile of the mask brightness land on these zone brightnesses (EV), so the
/// photo's brightness range fills the nine zones −8 … 0 EV with half a zone to spare at each end.
pub const FIT_LOW: (f64, f32) = (0.05, -7.5);
pub const FIT_HIGH: (f64, f32) = (0.95, -0.5);

/// Zone brightness from the uncompensated one (`ev` = mask EV + exposure) with mask exposure `e` and contrast `c`.
#[inline]
pub fn compensate(ev: f32, e: f32, c: f32) -> f32 {
    (ev + e - MASK_PIVOT_EV) * c + MASK_PIVOT_EV
}

/// Inverse of [`compensate`].
#[inline]
pub fn uncompensate(zone: f32, e: f32, c: f32) -> f32 {
    (zone - MASK_PIVOT_EV) / c + MASK_PIVOT_EV - e
}

/// Brightness (EV, centre of the bin) at which the counts of a zone histogram reach fraction `q` of all counts.
fn hist_percentile(hist: &[u32], q: f64) -> Option<f32> {
    let total: u64 = hist.iter().map(|&n| n as u64).sum();
    if total == 0 {
        return None;
    }
    let goal = (q * total as f64).max(1.0);
    let mut acc = 0u64;
    for (i, &n) in hist.iter().enumerate() {
        acc += n as u64;
        if acc as f64 >= goal {
            // interpolate inside the bin
            let before = (acc - n as u64) as f64;
            let f = if n > 0 { ((goal - before) / n as f64).clamp(0.0, 1.0) } else { 0.5 };
            return Some(HIST_MIN_EV + (i as f64 + f) as f32 / HIST_PER_EV as f32);
        }
    }
    Some(HIST_MAX_EV)
}

/// "Fit mask" (after darktable's mask exposure and contrast compensation, own implementation): mask exposure and
/// contrast for which the 5 % and 95 % percentiles of the zone histogram `hist` (collected with the compensation `t`
/// in effect) land on [`FIT_LOW`] and [`FIT_HIGH`]. `None` when the histogram is empty.
pub fn fit_mask(hist: &[u32], t: &ToneEq) -> Option<(f32, f32)> {
    let lo = hist_percentile(hist, FIT_LOW.0)?;
    let hi = hist_percentile(hist, FIT_HIGH.0)?;
    let (e0, c0) = t.mask_compensation();
    let (r_lo, r_hi) = (uncompensate(lo, e0, c0), uncompensate(hi, e0, c0));
    let span = (r_hi - r_lo).max(0.05);
    let c = ((FIT_HIGH.1 - FIT_LOW.1) / span).clamp(MASK_CONTRAST_MIN, MASK_CONTRAST_MAX);
    // centre the range: the middle of the photo's range on the middle of the targets
    let mid_raw = 0.5 * (r_lo + r_hi);
    let mid_goal = 0.5 * (FIT_LOW.1 + FIT_HIGH.1);
    let e = ((mid_goal - MASK_PIVOT_EV) / c + MASK_PIVOT_EV - mid_raw).clamp(-MASK_EXPOSURE_RANGE, MASK_EXPOSURE_RANGE);
    // two decimals, as the sliders show them
    Some(((e * 100.0).round() / 100.0, (c * 100.0).round() / 100.0))
}

/// Everything one render needs: mask, curve and the exposure offset (zone EV = mask EV + exposure).
pub struct Apply<'a> {
    mask: &'a Mask,
    /// Mask compensation (exposure, contrast), `None` when neutral
    comp: Option<(f32, f32)>,
    /// Fine adjustment (only when a zone is set)
    curve: Option<Curve>,
    amount: f32,
    offset: f32,
    /// Added correction over the uncompensated zone brightness (Shadows/Highlights of non-Sigma RAWs, process 3)
    extra: Option<ExtraCurve>,
    /// Detail limit of the added correction (process 4, [`DetailLimit`])
    detail: Option<DetailLimit>,
    /// The added correction counts as brightening for the noise brake ([`Self::brightening_ev`], process 4)
    brake: bool,
    /// Show the mask instead of the image ("Maske zeigen")
    pub show: bool,
}

impl<'a> Apply<'a> {
    /// `exposure`: exposure in EV acting after this stage (slider plus base exposure of the pipeline).
    pub fn new(t: &ToneEq, mask: &'a Mask, exposure: f32, show: bool) -> Self {
        let comp = (!t.mask_neutral()).then(|| t.mask_compensation());
        Self { mask, comp, curve: t.zones_active().then(|| Curve::new(&t.zones)), amount: t.amount, offset: exposure, extra: None, detail: None, brake: false, show }
    }

    /// With an added correction over the uncompensated zone brightness (mask EV + exposure, see [`ExtraCurve`]).
    pub fn with_extra(mut self, extra: Option<ExtraCurve>) -> Self {
        self.extra = extra;
        self
    }

    /// With the added correction deciding by the surroundings without the fine detail ([`DetailLimit`]).
    pub fn with_detail_limit(mut self, limit: Option<DetailLimit>) -> Self {
        self.detail = limit;
        self
    }

    /// Mark the added correction as brightening the noise brake has to know about ([`Self::brightening_ev`]).
    pub fn with_brake(mut self, on: bool) -> Self {
        self.brake = on;
        self
    }

    /// Positive part of the added correction at pixel (x, y) in EV, for the noise brake (0 unless [`Self::with_brake`]).
    #[inline]
    pub fn brightening_ev(&self, x: usize, y: usize, p: [f32; 3]) -> f32 {
        if self.brake { self.extra_ev(x, y, p).max(0.0) } else { 0.0 }
    }

    /// The added correction at pixel (x, y) in EV: decided by the uncompensated zone brightness, with the detail limit
    /// taken off; above the curve's split by the coarse level as well ([`ExtraCurve::ev_split`]).
    #[inline]
    fn extra_ev(&self, x: usize, y: usize, p: [f32; 3]) -> f32 {
        let Some(c) = &self.extra else { return 0.0 };
        match &self.detail {
            Some(l) => {
                let (fine, coarse) = self.mask.ev_detail_limited_coarse(x, y, p, l);
                if l.coarse.is_some() { c.ev_split(fine + self.offset, coarse + self.offset) } else { c.ev(fine + self.offset) }
            }
            None => c.ev(self.mask.ev(x, y, p) + self.offset),
        }
    }

    /// Does this render change anything?
    pub fn active(&self) -> bool {
        self.curve.is_some() || self.amount != 0.0 || self.extra.is_some()
    }

    /// Zone brightness of pixel (x, y) in EV (0 = white after exposure), with the mask compensation.
    #[inline]
    pub fn zone_ev(&self, x: usize, y: usize, p: [f32; 3]) -> f32 {
        let ev = self.mask.ev(x, y, p) + self.offset;
        match self.comp {
            Some((e, c)) => compensate(ev, e, c),
            None => ev,
        }
    }

    /// Linear gain of pixel (x, y) with colour `p`.
    #[inline]
    pub fn gain(&self, x: usize, y: usize, p: [f32; 3]) -> f32 {
        let raw = self.mask.ev(x, y, p) + self.offset;
        let zone = match self.comp {
            Some((e, c)) => compensate(raw, e, c),
            None => raw,
        };
        let mut ev = self.curve.as_ref().map_or(0.0, |c| c.ev(zone));
        if self.amount != 0.0 {
            ev += balance_ev(self.amount, self.mask.pixel_ev(p) + self.offset, zone);
        }
        if self.extra.is_some() {
            ev += self.extra_ev(x, y, p);
        }
        if ev == 0.0 { 1.0 } else { ev.exp2() }
    }

    /// Everything [`Self::gain`] needs as one flat array, for the GPU output stage of non-Sigma RAWs
    /// (`rawdev/src/gpu_out.wgsl`, `teq_gain`, which mirrors [`Self::gain`]). Layout: a header of [`PACK_HEADER`]
    /// values (indices `PACK_*`), then the coefficient grids a and b, the fine-adjustment table, the added table and,
    /// with a detail limit, the grid of cell means and, with its mid level, the grids of block means and block spreads.
    pub fn pack(&self) -> Vec<f32> {
        let g = &*self.mask.grid;
        let n = g.gw * g.gh;
        let curve = self.curve.as_ref().map_or(&[][..], |c| &c.lut[..]);
        let extra = self.extra.as_ref().map_or(&[][..], |c| &c.lut[..]);
        let mut v = vec![0f32; PACK_HEADER];
        let (comp_on, e, c) = self.comp.map_or((0.0, 0.0, 1.0), |(e, c)| (1.0, e, c));
        let a_off = PACK_HEADER;
        let b_off = a_off + n;
        let curve_off = b_off + n;
        let extra_off = curve_off + curve.len();
        let g_off = extra_off + extra.len();
        let g2_off = g_off + if self.detail.is_some() { n } else { 0 };
        let fine = self.detail.as_ref().map(|l| &l.fine);
        let mid = self.detail.as_ref().and_then(|l| l.mid.as_ref());
        // the coarse level only counts with a split in the added curve and a grid that has its blocks
        let split = self.extra.as_ref().and_then(|c| c.coarse_from);
        let coarse = self.detail.as_ref().and_then(|l| l.coarse.as_ref()).filter(|_| split.is_some() && !g.g3.is_empty());
        let g3_off = g2_off + if mid.is_some() { 2 * g.g2.len() } else { 0 };
        let header: [(usize, f32); PACK_HEADER] = [
            (PACK_GW, g.gw as f32),
            (PACK_GH, g.gh as f32),
            (PACK_CELL, g.cell as f32),
            (PACK_LOG_WHITE, g.white.log2()),
            (PACK_FLOOR, g.white * FLOOR_EV.exp2()),
            (PACK_X0, self.mask.x0),
            (PACK_Y0, self.mask.y0),
            (PACK_STEP, self.mask.step),
            (PACK_OFFSET, self.offset),
            (PACK_COMP, comp_on),
            (PACK_COMP_E, e),
            (PACK_COMP_C, c),
            (PACK_AMOUNT, self.amount.clamp(-MAX_EV, MAX_EV)),
            (PACK_A, a_off as f32),
            (PACK_B, b_off as f32),
            (PACK_CURVE, if curve.is_empty() { 0.0 } else { curve_off as f32 }),
            (PACK_CURVE_LEN, curve.len() as f32),
            (PACK_EXTRA, if extra.is_empty() { 0.0 } else { extra_off as f32 }),
            (PACK_EXTRA_LEN, extra.len() as f32),
            (PACK_EXTRA_LO, self.extra.as_ref().map_or(0.0, |x| x.lo)),
            (PACK_G, if self.detail.is_some() { g_off as f32 } else { 0.0 }),
            (PACK_DETAIL_ON, if self.detail.is_some() { 1.0 } else { 0.0 }),
            (PACK_DETAIL_SIGMA, fine.map_or(1.0, |l| l.sigma)),
            (PACK_BRAKE, if self.brake && self.extra.is_some() { 1.0 } else { 0.0 }),
            (PACK_DETAIL_TAU, fine.map_or(1.0, |l| l.tau)),
            (PACK_DETAIL_RADIUS, fine.map_or(1.0, |l| l.radius)),
            (PACK_DETAIL_INV_KAPPA2, fine.map_or(0.0, |l| l.inv_kappa2)),
            (PACK_MID_ON, if mid.is_some() { 1.0 } else { 0.0 }),
            (PACK_MID_SIGMA, mid.map_or(1.0, |l| l.sigma)),
            (PACK_MID_TAU, mid.map_or(1.0, |l| l.tau)),
            (PACK_MID_RADIUS, mid.map_or(1.0, |l| l.radius)),
            (PACK_MID_INV_KAPPA2, mid.map_or(0.0, |l| l.inv_kappa2)),
            (PACK_G2, if mid.is_some() { g2_off as f32 } else { 0.0 }),
            (PACK_GW2, g.gw2 as f32),
            (PACK_GH2, g.gh2 as f32),
            (PACK_MID_CELL, (g.cell * MID_CELLS) as f32),
            (PACK_V2, if mid.is_some() { (g2_off + g.g2.len()) as f32 } else { 0.0 }),
            (PACK_MID_INNER, mid.map_or(0.0, |l| l.inner_inv_kappa2)),
            (PACK_MID_TEXTURE, mid.map_or(0.0, |l| l.texture_kappa2)),
            (PACK_COARSE_ON, if coarse.is_some() { 1.0 } else { 0.0 }),
            (PACK_COARSE_SIGMA, coarse.map_or(1.0, |l| l.sigma)),
            (PACK_COARSE_TAU, coarse.map_or(1.0, |l| l.tau)),
            (PACK_COARSE_RADIUS, coarse.map_or(1.0, |l| l.radius)),
            (PACK_COARSE_INV_KAPPA2, coarse.map_or(0.0, |l| l.inv_kappa2)),
            (PACK_COARSE_INNER, coarse.map_or(0.0, |l| l.inner_inv_kappa2)),
            (PACK_G3, if coarse.is_some() { g3_off as f32 } else { 0.0 }),
            (PACK_GW3, g.gw3 as f32),
            (PACK_GH3, g.gh3 as f32),
            (PACK_COARSE_CELL, (g.cell * COARSE_CELLS) as f32),
            (PACK_V3, if coarse.is_some() { (g3_off + g.g3.len()) as f32 } else { 0.0 }),
            (PACK_COARSE_FROM, split.unwrap_or(0.0)),
            (PACK_COARSE_SELF, coarse.map_or(0.0, |l| l.self_weight)),
            (PACK_GLINT_SIGMA, self.detail.as_ref().map_or(1.0, |l| l.fine_above().sigma)),
            (PACK_GLINT_INV_KAPPA2, self.detail.as_ref().map_or(0.0, |l| l.fine_above().inv_kappa2)),
            (PACK_CENTRED, if fine.is_some_and(|l| l.centred) { 1.0 } else { 0.0 }),
        ];
        for (i, val) in header {
            v[i] = val;
        }
        v.extend_from_slice(&g.a);
        v.extend_from_slice(&g.b);
        v.extend_from_slice(curve);
        v.extend_from_slice(extra);
        if self.detail.is_some() {
            v.extend_from_slice(&g.g);
        }
        if mid.is_some() {
            v.extend_from_slice(&g.g2);
            v.extend_from_slice(&g.v2);
        }
        if coarse.is_some() {
            v.extend_from_slice(&g.g3);
            v.extend_from_slice(&g.v3);
        }
        v
    }

    /// Grey value 0 … 1 (display-encoded) for "show mask": the nine zones as even steps from black (−8 EV and
    /// below) to white (0 EV and above).
    #[inline]
    pub fn mask_grey(&self, x: usize, y: usize, p: [f32; 3]) -> f32 {
        ((self.zone_ev(x, y, p) - MIN_EV) / -MIN_EV).clamp(0.0, 1.0)
    }
}

/// Zone histogram: lower end in EV (well below the darkest slider, so that "fit mask" sees dark photos; darker
/// pixels count here; the graph folds everything outside −8.5 … 0.5 EV onto its outer columns).
pub const HIST_MIN_EV: f32 = -16.0;
/// Zone histogram: upper end in EV (brighter pixels count here).
pub const HIST_MAX_EV: f32 = 4.0;
/// Zone histogram: bins per EV.
pub const HIST_PER_EV: usize = 16;
/// Number of bins of the zone histogram.
pub const HIST_BINS: usize = (HIST_MAX_EV - HIST_MIN_EV) as usize * HIST_PER_EV;

/// Bin of a zone brightness in EV (outside the range: the first or last bin).
#[inline]
pub fn hist_bin(zone_ev: f32) -> usize {
    (((zone_ev - HIST_MIN_EV) * HIST_PER_EV as f32).max(0.0) as usize).min(HIST_BINS - 1)
}

/// Collects the histogram of the zone brightness (the quantity the curve is evaluated at, see [`Apply::zone_ev`])
/// while an image is rendered. Rows add their counts at once.
#[derive(Debug)]
pub struct HistSink {
    bins: Vec<std::sync::atomic::AtomicU32>,
    used: std::sync::atomic::AtomicBool,
    /// Zone brightness on a coarse grid of the first image rendered (see [`ZoneMap`])
    map: std::sync::OnceLock<MapCells>,
}

/// Long side of the [`ZoneMap`] at most (cells).
pub const MAP_SIDE: usize = 1024;

/// Zone brightness of a rendered image on a grid of every `step`-th pixel (long side at most [`MAP_SIDE`]): the value
/// the curve is evaluated at ([`Apply::zone_ev`], mask with exposure offset and compensation), so the graph can mark
/// where the pixel under the pointer sits without rendering again. The zone sliders never change it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ZoneMap {
    /// Size of the rendered image (the map covers it whole)
    pub width: usize,
    pub height: usize,
    step: usize,
    cols: usize,
    rows: usize,
    ev: Vec<f32>,
}

impl ZoneMap {
    /// Zone brightness in EV at a position of the image given as fractions of its width and height (0 … 1), the
    /// nearest sample; `None` outside the image or where nothing was rendered.
    pub fn at(&self, u: f32, v: f32) -> Option<f32> {
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return None;
        }
        let x = (u * self.width as f32).min(self.width as f32 - 0.5);
        let y = (v * self.height as f32).min(self.height as f32 - 0.5);
        let c = ((x / self.step as f32) as usize).min(self.cols - 1);
        let r = ((y / self.step as f32) as usize).min(self.rows - 1);
        self.ev.get(r * self.cols + c).copied().filter(|e| e.is_finite())
    }
}

/// The cells of a [`ZoneMap`] while rows are rendered in parallel (f32 bits, NaN = not rendered).
#[derive(Debug)]
pub struct MapCells {
    width: usize,
    height: usize,
    step: usize,
    cols: usize,
    cells: Vec<std::sync::atomic::AtomicU32>,
}

impl MapCells {
    fn new(width: usize, height: usize) -> Self {
        let step = width.max(height).div_ceil(MAP_SIDE).max(1);
        let (cols, rows) = (width.div_ceil(step).max(1), height.div_ceil(step).max(1));
        Self { width, height, step, cols, cells: (0..cols * rows).map(|_| std::sync::atomic::AtomicU32::new(f32::NAN.to_bits())).collect() }
    }

    /// Does row `y` hold samples? (Ask once per row, then [`Self::put`] each pixel.)
    #[inline]
    pub fn row(&self, y: usize) -> bool {
        y % self.step == 0
    }

    /// Keep the zone brightness of pixel (x, y) if it is a sample (row already checked with [`Self::row`]).
    #[inline]
    pub fn put(&self, x: usize, y: usize, zone_ev: f32) {
        if x % self.step == 0 {
            let i = (y / self.step) * self.cols + x / self.step;
            if let Some(c) = self.cells.get(i) {
                c.store(zone_ev.to_bits(), std::sync::atomic::Ordering::Relaxed);
            }
        }
    }

    fn take(&self) -> ZoneMap {
        let ev: Vec<f32> = self.cells.iter().map(|c| f32::from_bits(c.load(std::sync::atomic::Ordering::Relaxed))).collect();
        ZoneMap { width: self.width, height: self.height, step: self.step, cols: self.cols, rows: ev.len() / self.cols, ev }
    }
}

impl Default for HistSink {
    fn default() -> Self {
        Self::new()
    }
}

impl HistSink {
    pub fn new() -> Self {
        Self { bins: (0..HIST_BINS).map(|_| std::sync::atomic::AtomicU32::new(0)).collect(), used: std::sync::atomic::AtomicBool::new(false), map: std::sync::OnceLock::new() }
    }

    /// The zone map of a `w × h` image being rendered: the first image sets its size, a later one of another size
    /// (another stage of the same render) gets `None` and leaves it alone.
    pub fn map(&self, w: usize, h: usize) -> Option<&MapCells> {
        Some(self.map.get_or_init(|| MapCells::new(w, h))).filter(|m| (m.width, m.height) == (w, h) && w > 0 && h > 0)
    }

    /// Add the counts of one row (or any part of the image).
    pub fn add(&self, local: &[u32; HIST_BINS]) {
        use std::sync::atomic::Ordering::Relaxed;
        for (b, &n) in self.bins.iter().zip(local.iter()) {
            if n > 0 {
                b.fetch_add(n, Relaxed);
            }
        }
        self.used.store(true, Relaxed);
    }

    /// Add the zone brightness of every pixel of a `w × h` image (`p(x, y)` = the pixel as the tone equalizer sees it).
    pub fn add_image(&self, t: &Apply, w: usize, h: usize, p: impl Fn(usize, usize) -> [f32; 3] + Sync) {
        let map = self.map(w, h);
        (0..h).into_par_iter().for_each(|y| {
            let mut local = [0u32; HIST_BINS];
            let row = map.filter(|m| m.row(y));
            for x in 0..w {
                let z = t.zone_ev(x, y, p(x, y));
                local[hist_bin(z)] += 1;
                if let Some(m) = row {
                    m.put(x, y, z);
                }
            }
            self.add(&local);
        });
    }

    /// The counts, `None` when nothing was added.
    pub fn take(&self) -> Option<Vec<u32>> {
        use std::sync::atomic::Ordering::Relaxed;
        self.used.load(Relaxed).then(|| self.bins.iter().map(|b| b.load(Relaxed)).collect())
    }

    /// The zone map, `None` when no image was rendered.
    pub fn take_map(&self) -> Option<ZoneMap> {
        self.map.get().map(MapCells::take).filter(|m| m.ev.iter().any(|e| e.is_finite()))
    }
}

thread_local! {
    static COLLECT: std::cell::RefCell<Option<Arc<HistSink>>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` (a render on this thread) and collect the zone histogram of what it renders. `None` when nothing was
/// collected (e.g. another view than the developed image). Rendering itself is unchanged: with the equalizer off the
/// mask is computed only for the histogram and the gain stays exactly 1.
pub fn collect<R>(f: impl FnOnce() -> R) -> (R, Option<Vec<u32>>) {
    let (r, hist, _) = collect_map(f);
    (r, hist)
}

/// Like [`collect`], and also the [`ZoneMap`] of what it renders.
pub fn collect_map<R>(f: impl FnOnce() -> R) -> (R, Option<Vec<u32>>, Option<ZoneMap>) {
    let sink = Arc::new(HistSink::new());
    let prev = COLLECT.with(|c| c.replace(Some(sink.clone())));
    let r = f();
    COLLECT.with(|c| *c.borrow_mut() = prev);
    (r, sink.take(), sink.take_map())
}

/// The histogram collector of this thread (set by [`collect`]).
pub fn collector() -> Option<Arc<HistSink>> {
    COLLECT.with(|c| c.borrow().clone())
}

/// Is the mask needed: for the equalizer itself ([`needed`]) or for a zone histogram collected on this thread?
pub fn wanted(s: &crate::Settings) -> bool {
    needed(s) || crate::sh_zones::sigma_wanted(s) || (s.view == crate::View::Developed && collector().is_some())
}

/// Is the tone equalizer needed for these settings (zones set or the mask shown)?
pub fn needed(s: &crate::Settings) -> bool {
    s.view == crate::View::Developed && (s.tone_eq.active() || s.tone_eq_mask)
}

/// Mask for an image: the one handed in (of the whole image, cropped) if it fits the settings, else computed for
/// this image as a whole.
pub fn mask_for(given: Option<&Mask>, data: &[f32], w: usize, h: usize, white: f32, t: &ToneEq) -> Mask {
    match given.filter(|m| m.grid.fits(t) && (m.width, m.height) == (w, h)) {
        Some(m) => m.clone(),
        None => Mask::full(Arc::new(Grid::analyze(data, w, h, white, t))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hist_bins_cover_range() {
        assert_eq!(hist_bin(-100.0), 0);
        assert_eq!(hist_bin(HIST_MIN_EV), 0);
        assert_eq!(hist_bin(-8.0), (-8.0 - HIST_MIN_EV) as usize * HIST_PER_EV);
        assert_eq!(hist_bin(0.0), (0.0 - HIST_MIN_EV) as usize * HIST_PER_EV);
        assert_eq!(hist_bin(50.0), HIST_BINS - 1);
        let sink = HistSink::new();
        assert!(sink.take().is_none());
        let mut row = [0u32; HIST_BINS];
        row[3] = 2;
        sink.add(&row);
        sink.add(&row);
        assert_eq!(sink.take().unwrap()[3], 4);
        let ((), h) = collect(|| assert!(collector().is_some()));
        assert!(h.is_none());
        let ((), _, m) = collect_map(|| ());
        assert!(m.is_none());
        assert!(collector().is_none());
    }

    /// The zone map keeps the zone brightness of every step-th pixel and finds it again from a position in the image.
    #[test]
    fn zone_map_samples_and_looks_up() {
        let sink = HistSink::new();
        let (w, h) = (3000, 1000);
        let m = sink.map(w, h).unwrap();
        assert!(sink.map(10, 10).is_none(), "another size never takes over the map");
        // zone brightness rising from left to right: −8 EV at x = 0, 0 EV at the right edge
        let ev = |x: usize| -8.0 + 8.0 * x as f32 / w as f32;
        for y in 0..h {
            if m.row(y) {
                for x in 0..w {
                    m.put(x, y, ev(x));
                }
            }
        }
        let map = sink.take_map().unwrap();
        assert!(map.cols <= MAP_SIDE && map.rows <= MAP_SIDE);
        for u in [0.0, 0.25, 0.5, 0.99, 1.0] {
            let got = map.at(u, 0.5).unwrap();
            assert!((got - ev((u * w as f32) as usize)).abs() <= 8.0 * map.step as f32 / w as f32 + 1e-4, "{u}: {got}");
        }
        assert!(map.at(-0.1, 0.5).is_none() && map.at(0.5, 1.1).is_none());
        // nothing rendered: no map
        assert!(HistSink::new().take_map().is_none());
    }

    /// Neutral: all zones at 0 → not active (the image stays bit-identical), and the curve itself is exactly 1.
    #[test]
    fn neutral_is_off() {
        let t = ToneEq::default();
        assert!(!t.active());
        let c = Curve::new(&t.zones);
        for k in 0..=80 {
            let ev = -8.0 + k as f32 * 0.1;
            assert!((c.gain(ev) - 1.0).abs() < 1e-6, "gain at {ev}: {}", c.gain(ev));
        }
    }

    /// The fitted curve meets the slider values at the zone centres (within the approximation of nine points by eight
    /// Gaussians) for a smooth setting.
    #[test]
    fn curve_follows_sliders() {
        let z = [1.0, 1.0, 0.8, 0.6, 0.4, 0.2, 0.0, -0.3, -0.5];
        let c = Curve::new(&z);
        for (i, &ev) in ZONE_EV.iter().enumerate() {
            let got = c.gain(ev).log2();
            assert!((got - z[i]).abs() < 0.12, "zone {ev}: {got} vs {}", z[i]);
        }
    }

    /// Brightening the shadows keeps the output ordered (no tone inversion) and leaves white below clipping.
    #[test]
    fn shadows_up_monotone_and_highlights_kept() {
        let z = [1.5, 1.5, 1.4, 1.2, 0.8, 0.4, 0.1, 0.0, 0.0];
        let c = Curve::new(&z);
        let mut last = 0.0f32;
        for k in 0..=1600 {
            let ev = -12.0 + k as f32 * 0.0075;
            let x = ev.exp2();
            let y = x * c.gain(ev);
            assert!(y >= last, "not monotone at {ev}: {y} < {last}");
            last = y;
        }
        // highlights: 0 EV and −0.5 EV stay within 3 % of their value, white does not clip
        for ev in [-0.5f32, -0.25, 0.0] {
            let g = c.gain(ev);
            assert!((g - 1.0).abs() < 0.03, "highlight gain at {ev}: {g}");
        }
        // a pixel just below white stays below clipping
        let x = 0.97f32;
        assert!(x * c.gain(x.log2()) < 1.0, "0.97 → {}", x * c.gain(x.log2()));
    }

    /// Darkening the highlights does not press the shadows.
    #[test]
    fn highlights_down_keeps_shadows() {
        let z = [0.0, 0.0, 0.0, 0.0, 0.0, -0.2, -0.6, -1.0, -1.2];
        let c = Curve::new(&z);
        for ev in [-8.0f32, -7.0, -6.0, -5.0] {
            assert!((c.gain(ev).log2()).abs() < 0.05, "shadow gain at {ev}: {}", c.gain(ev).log2());
        }
        assert!(c.gain(0.0).log2() < -1.0);
    }

    /// Main slider +2: everything at or above −1 EV (pixel or surroundings) keeps exactly its value; below, the result
    /// stays ordered and below −1 EV + rounding (no new clipping); −2 mirrors this for the deep shadows.
    #[test]
    fn balance_protects() {
        for &zone in &[-9.0f32, -6.0, -4.5, -3.0, -2.0, -1.2, -1.0, 0.0, 1.0] {
            let mut last = f32::MIN;
            for k in 0..=1200 {
                let x = -10.0 + k as f32 * 0.01;
                let e = balance_ev(2.0, x, zone);
                if x >= PROTECT_HIGHLIGHTS_EV || zone >= PROTECT_HIGHLIGHTS_EV {
                    assert_eq!(e, 0.0, "pixel {x} zone {zone}");
                } else {
                    assert!(x + e <= PROTECT_HIGHLIGHTS_EV + 1e-4, "lifted past −1 EV: {x} → {}", x + e);
                }
                assert!(x + e >= last - 1e-4, "not monotone at {x} (zone {zone})");
                last = x + e;
                let d = balance_ev(-2.0, x, zone);
                if x <= PROTECT_SHADOWS_EV || zone <= -6.5 {
                    assert_eq!(d, 0.0);
                } else {
                    assert!(x + d >= PROTECT_SHADOWS_EV - 1e-4, "pressed below −7 EV: {x} → {}", x + d);
                }
            }
        }
        // a whole image: +2 EV leaves every pixel at or above −1 EV bit-identical
        let (w, h) = (200usize, 100usize);
        let data: Vec<f32> = (0..w * h).flat_map(|k| {
            let v = (-9.0 + 9.5 * ((k % w) as f32 / w as f32) + 0.3 * ((k / w) as f32 / 7.0).sin()).exp2();
            [v, v * 0.8, v * 1.1]
        }).collect();
        let t = ToneEq { amount: 2.0, ..ToneEq::default() };
        let m = Mask::full(Arc::new(Grid::analyze(&data, w, h, 1.0, &t)));
        let a = Apply::new(&t, &m, 0.0, false);
        let mut changed = 0;
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let p = [data[i], data[i + 1], data[i + 2]];
                let g = a.gain(x, y, p);
                if m.pixel_ev(p) >= PROTECT_HIGHLIGHTS_EV {
                    assert_eq!(g, 1.0, "highlight pixel changed at {x},{y}");
                } else if g > 1.0 {
                    changed += 1;
                    assert!(brightness(p.map(|c| c * g)) <= 0.5f32.powf(1.0) + 1e-4);
                }
            }
        }
        assert!(changed > w * h / 3, "shadows lifted: {changed}");
    }

    /// Image with a dark half and a bright half: the mask is flat inside each half (smoothed texture) and keeps the
    /// edge between them (no halo: the dark side next to the edge stays dark in the mask).
    #[test]
    fn mask_keeps_edges() {
        let (w, h) = (400usize, 200usize);
        let mut data = vec![0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                // dark side −6 EV, bright side −1 EV, with ±0.3 EV texture
                let base: f32 = if x < w / 2 { -6.0 } else { -1.0 };
                let tex = if (x / 3 + y / 3) % 2 == 0 { 0.3 } else { -0.3 };
                let v = (base + tex).exp2();
                data[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&[v, v, v]);
            }
        }
        let t = ToneEq { edges: 0.7, ..ToneEq::default() };
        let m = Mask::full(Arc::new(Grid::analyze(&data, w, h, 1.0, &t)));
        let at = |x: usize| {
            let i = (100 * w + x) * 3;
            m.ev(x, 100, [data[i], data[i + 1], data[i + 2]])
        };
        // inside the surfaces: texture smoothed (±0.3 EV → much less), level kept
        let dark: Vec<f32> = (40..60).map(at).collect();
        let bright: Vec<f32> = (340..360).map(at).collect();
        let spread = |v: &[f32]| v.iter().cloned().fold(f32::MIN, f32::max) - v.iter().cloned().fold(f32::MAX, f32::min);
        assert!(spread(&dark) < 0.4 && spread(&bright) < 0.4, "texture {} {}", spread(&dark), spread(&bright));
        assert!((dark.iter().sum::<f32>() / 20.0 + 6.0).abs() < 0.3);
        assert!((bright.iter().sum::<f32>() / 20.0 + 1.0).abs() < 0.3);
        // a few pixels from the edge each side keeps its own level (within 1 EV)
        assert!(at(w / 2 - 4) < -5.0, "dark next to the edge: {}", at(w / 2 - 4));
        assert!(at(w / 2 + 4) > -2.0, "bright next to the edge: {}", at(w / 2 + 4));
    }

    /// Crops of the mask see the same values as the whole image, and a mask analysed at a quarter of the size gives
    /// nearly the same values at full size.
    #[test]
    fn crops_and_scales_agree() {
        let (w, h) = (320usize, 240usize);
        let data: Vec<f32> = (0..w * h).flat_map(|k| {
            let (x, y) = ((k % w) as f32, (k / w) as f32);
            let v = (-7.0 + 6.0 * (x / w as f32) + 0.5 * (y / 20.0).sin()).exp2();
            [v, v * 0.9, v * 1.1]
        }).collect();
        let t = ToneEq::default();
        let full = Mask::full(Arc::new(Grid::analyze(&data, w, h, 1.0, &t)));
        let crop = full.crop(100, 50, 80, 60);
        let px = |x: usize, y: usize| { let i = (y * w + x) * 3; [data[i], data[i + 1], data[i + 2]] };
        for (x, y) in [(0, 0), (10, 20), (79, 59)] {
            assert_eq!(crop.ev(x, y, px(100 + x, 50 + y)), full.ev(100 + x, 50 + y, px(100 + x, 50 + y)));
        }
        // quarter-size analysis (block means), applied at full size
        let (sw, sh) = (w / 4, h / 4);
        let small: Vec<f32> = (0..sw * sh).flat_map(|k| {
            let (x, y) = (k % sw, k / sw);
            let mut s = [0f32; 3];
            for yy in y * 4..y * 4 + 4 { for xx in x * 4..x * 4 + 4 { let p = px(xx, yy); for c in 0..3 { s[c] += p[c] / 16.0; } } }
            s
        }).collect();
        let grid = Arc::new(Grid::analyze(&small, sw, sh, 1.0, &t));
        let up = Mask::resample(grid, w, h, [0, 0, w, h]);
        let mut worst = 0f32;
        for y in (10..h - 10).step_by(17) {
            for x in (10..w - 10).step_by(13) {
                worst = worst.max((up.ev(x, y, px(x, y)) - full.ev(x, y, px(x, y))).abs());
            }
        }
        assert!(worst < 0.35, "scale difference {worst} EV");
    }

    /// Synthetic image: a horizontal ramp of brightness from `lo` to `hi` EV (relative to white = 1).
    fn ramp(w: usize, h: usize, lo: f32, hi: f32) -> Vec<f32> {
        let mut data = vec![0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let v = (lo + (hi - lo) * x as f32 / (w - 1) as f32).exp2();
                data[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&[v, v, v]);
            }
        }
        data
    }

    fn zone_hist(data: &[f32], w: usize, h: usize, t: &ToneEq) -> Vec<u32> {
        let m = Mask::full(Arc::new(Grid::analyze(data, w, h, 1.0, t)));
        let a = Apply::new(t, &m, 0.0, false);
        let sink = HistSink::new();
        sink.add_image(&a, w, h, |x, y| {
            let i = (y * w + x) * 3;
            [data[i], data[i + 1], data[i + 2]]
        });
        sink.take().unwrap()
    }

    /// "Fit mask": dark, bright, high-contrast and flat photos all fill the nine zones afterwards (5 % / 95 % near
    /// −7.5 / −0.5 EV), in one step; fitting again changes (almost) nothing.
    #[test]
    fn fit_mask_fills_the_zones() {
        let (w, h) = (300usize, 60usize);
        for (name, lo, hi) in [("dark", -13.0f32, -8.0f32), ("bright", -2.5, 0.0), ("contrasty", -15.0, 2.0), ("flat mid", -5.0, -3.5)] {
            let data = ramp(w, h, lo, hi);
            let t0 = ToneEq::default();
            let (e, c) = fit_mask(&zone_hist(&data, w, h, &t0), &t0).unwrap();
            let t = ToneEq { mask_exposure: e, mask_contrast: c, ..ToneEq::default() };
            let hist = zone_hist(&data, w, h, &t);
            let p5 = hist_percentile(&hist, 0.05).unwrap();
            let p95 = hist_percentile(&hist, 0.95).unwrap();
            if c >= MASK_CONTRAST_MAX {
                // too flat to fill all zones within the contrast limit: spread as far as allowed, centred
                assert!(((p5 + p95) / 2.0 - MASK_PIVOT_EV).abs() < 0.3 && p95 - p5 > 5.0, "{name}: e {e} c {c} → {p5} … {p95}");
            } else {
                assert!((p5 - FIT_LOW.1).abs() < 0.5 && (p95 - FIT_HIGH.1).abs() < 0.5, "{name}: e {e} c {c} → {p5} … {p95}");
            }
            let (e2, c2) = fit_mask(&hist, &t).unwrap();
            assert!((e2 - e).abs() < 0.2 && (c2 - c).abs() < 0.1, "{name}: refit {e2} {c2} vs {e} {c}");
        }
    }

    /// Old edits without the new keys read as neutral compensation, and the keys survive a round trip.
    #[test]
    fn mask_compensation_serde() {
        let old: ToneEq = serde_json::from_str(r#"{"amount":0.5,"zones":[0,0,0,0,0,0,0,0,0],"smoothing":5.0,"edges":0.5}"#).unwrap();
        assert!(old.mask_neutral());
        let t = ToneEq { mask_exposure: -1.25, mask_contrast: 1.6, ..ToneEq::default() };
        let json = serde_json::to_string(&t).unwrap();
        assert!(json.contains("maskExposure") && json.contains("maskContrast"));
        let back: ToneEq = serde_json::from_str(&json).unwrap();
        assert_eq!(back, t);
        // compensation alone does not switch the equalizer on (image unchanged)
        assert!(!t.is_default() && !t.active());
    }

    /// Neutral compensation leaves the zone brightness bit-identical.
    /// Extreme or broken mask values from a file: the zone brightness and a fit stay finite.
    #[test]
    fn broken_mask_values_stay_finite() {
        let (w, h) = (64usize, 32usize);
        let data = ramp(w, h, -9.0, 0.0);
        for (e, c) in [(f32::NAN, 1.0), (0.0, f32::NAN), (f32::INFINITY, f32::NEG_INFINITY), (1e30, 0.0), (-1e30, 1e30), (f32::NAN, f32::NAN)] {
            let t = ToneEq { amount: 1.0, mask_exposure: e, mask_contrast: c, ..ToneEq::default() };
            let m = Mask::full(Arc::new(Grid::analyze(&data, w, h, 1.0, &t)));
            let a = Apply::new(&t, &m, 0.0, false);
            for x in 0..w {
                let i = (5 * w + x) * 3;
                assert!(a.zone_ev(x, 5, [data[i], data[i + 1], data[i + 2]]).is_finite(), "{e} {c}");
            }
            let (fe, fc) = fit_mask(&zone_hist(&data, w, h, &ToneEq::default()), &t).unwrap();
            assert!(fe.is_finite() && fc.is_finite(), "{e} {c} → {fe} {fc}");
        }
    }

    #[test]
    fn neutral_compensation_is_identity() {
        let (w, h) = (64usize, 32usize);
        let data = ramp(w, h, -9.0, 0.0);
        let t = ToneEq { amount: 1.0, ..ToneEq::default() };
        let m = Mask::full(Arc::new(Grid::analyze(&data, w, h, 1.0, &t)));
        let a = Apply::new(&t, &m, 0.3, false);
        for x in 0..w {
            let i = (5 * w + x) * 3;
            let p = [data[i], data[i + 1], data[i + 2]];
            assert_eq!(a.zone_ev(x, 5, p).to_bits(), (m.ev(x, 5, p) + 0.3).to_bits());
        }
    }
}
