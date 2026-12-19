//! Fog as a physical medium on scene-linear light ("Atmosphäre", [`crate::atmosphere`]).
//!
//! Method modelled on CalibRaw (github.com/Duecki1/CalibRaw, commit d1fc60f, GPL-3.0-or-later): a Beer-Lambert medium
//! over the relative distance, the scattered light tied to the median brightness of the photo, fog banks as an
//! integral along the line of sight, lamps of the photo found through a threshold over the median and the
//! surroundings. Own code, no port.
//!
//! The mix is `out = rgb · T + A · (1 − T) + H · glow · (1 − T)` with the transmission `T = exp(−k · L · |ray|)`,
//! the fog light `A = colour · median brightness · 1.15` and the glow `H` of the lamps. Both sides are linear in the
//! exposure, so the stage may sit before the exposure (Sigma: the exposure is in the tone table) or after it (other
//! cameras), as long as `A` is given in the units of the place: [`FogPx::new`] takes the pixel space as a parameter.
//!
//! Two kinds of numbers:
//! - [`FogField`]: everything that belongs to the photo and not to the sliders – distance raster with the brightness
//!   of the picture behind it (the guide of the upsampling), the glow of its lamps, the median brightness. Computed
//!   once per photo and depth map from the whole picture, shared by every preview, crop and export.
//! - [`FogPx`]: everything the sliders say, plus where the pixel stream lies in the whole photo ([`Place`]).
//!
//! [`shade`] is the reference: one pixel from itself and the field, in whole-photo coordinates. It needs no margin;
//! a crop equals the same crop of the whole picture by construction. The card computes the same through
//! `fog_medium.wgsl` ([`GPU_WGSL`], [`pack`]); this module stays the reference and the fall back.

use rayon::prelude::*;
use std::sync::Arc;

use crate::atmosphere::Atmosphere;

/// Ratio far / near of the distances (without a depth estimate the same), `D(i) = 1 / (s·i + t)`.
pub const FAR_NEAR: f32 = 10.0;
/// The distance of a veil without depth (the fog of equal density)
pub const VEIL_DISTANCE: f32 = 0.5;
/// The distance of the sky: far, but not as far as the horizon, so a sky does not drown in fog
pub const SKY_DISTANCE: f32 = 0.8;
/// How much of the banks' variation the sky loses (the stripes of the banks look like rays there)
const SKY_BANK_DAMPING: f32 = 0.85;
/// Cells along the line of sight for the banks
const CELLS: usize = 12;
/// Cells of the long edge of the grid of the lamps
pub const LIGHT_GRID: usize = 192;
/// Spatial and range width of the upsampling of the distance (raster pixels; EV of the picture)
const SIGMA_SPATIAL: f32 = 1.0;
const SIGMA_RANGE_EV: f32 = 0.5;
/// One-stop bands of the brightest channel: from `BAND_LOW` to `BAND_LOW + BANDS` EV relative to the median
const BANDS: usize = 16;
const BAND_LOW: f32 = -6.0;
/// Luminance of Rec. 2020 (the space of the fog colour)
const REC2020_Y: [f32; 3] = [0.2627, 0.6780, 0.0593];
/// Linear Rec. 2020 → linear sRGB
pub const SRGB_FROM_REC2020: [[f32; 3]; 3] = [[1.6605, -0.5876, -0.0728], [-0.1246, 1.1329, -0.0083], [-0.0182, -0.1006, 1.1187]];

/// The pixel space the stage sits in: where the fog colour (albedo in linear Rec. 2020) lands, and the luminance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Space {
    /// linear Rec. 2020 → the pixel space
    pub from_rec2020: [[f32; 3]; 3],
    /// luminance weights of the pixel space
    pub lum: [f32; 3],
}

impl Space {
    /// Pixels in linear sRGB primaries (Sigma's counts, the working space of a finished picture).
    pub fn srgb() -> Space {
        Space { from_rec2020: SRGB_FROM_REC2020, lum: [0.2126, 0.7152, 0.0722] }
    }
    /// Pixels in linear Rec. 2020.
    pub fn rec2020() -> Space {
        Space { from_rec2020: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], lum: REC2020_Y }
    }
    /// A pixel space reached from linear Rec. 2020 by `from_rec2020` (e.g. the inverse of the camera matrix).
    pub fn new(from_rec2020: [[f32; 3]; 3], lum: [f32; 3]) -> Space {
        Space { from_rec2020, lum }
    }
    fn lum_of(&self, p: [f32; 3]) -> f32 {
        self.lum[0] * p[0] + self.lum[1] * p[1] + self.lum[2] * p[2]
    }
}

/// Where a stream of pixels lies in the whole photo: pixel units of its own resolution.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// size of the whole photo at this resolution
    pub full: [f32; 2],
    /// position of the first pixel in it
    pub offset: [f32; 2],
}

impl Place {
    pub fn whole(w: usize, h: usize) -> Place {
        Place { full: [w as f32, h as f32], offset: [0.0, 0.0] }
    }
    /// The crop whose first pixel is `(x, y)` of this one.
    pub fn crop(self, x: usize, y: usize) -> Place {
        Place { full: self.full, offset: [self.offset[0] + x as f32, self.offset[1] + y as f32] }
    }
    /// The same place at `1 / factor` of the resolution.
    pub fn downsampled(self, factor: usize) -> Place {
        let f = factor.max(1) as f32;
        Place { full: [self.full[0] / f, self.full[1] / f], offset: [self.offset[0] / f, self.offset[1] / f] }
    }
}

/// A sky mask read from the masks (0 … 1, row-major).
#[derive(Clone, Debug)]
pub struct SkyMask {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

/// Where the sky of the field came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkySource {
    /// no depth, no sky
    None,
    /// estimated from distance and brightness
    Estimated,
    /// the sky mask of the photo
    Mask,
}

struct DepthGrid {
    w: usize,
    h: usize,
    /// relative distance 0 (near) … 1 (far), the sky included
    dist: Vec<f32>,
    /// log2 of the mean luminance of the picture in the cell
    guide: Vec<f32>,
    /// sky share 0 … 1 per cell
    sky: Vec<f32>,
}

struct LightGrid {
    w: usize,
    h: usize,
    /// glow of the lamps per cell, relative to the median brightness (so exposure does not matter)
    rgb: Vec<[f32; 3]>,
}

/// What belongs to the photo: see the module head.
pub struct FogField {
    /// median luminance of the picture the field was made from (pixel space of that picture)
    pub m_in: f32,
    pub sky: SkySource,
    depth: Option<DepthGrid>,
    light: LightGrid,
}

/// The picture a field is made from: interleaved RGB of the whole photo.
#[derive(Clone, Copy)]
pub struct Input<'a> {
    pub data: &'a [f32],
    pub width: usize,
    pub height: usize,
    /// luminance weights of this pixel space
    pub lum: [f32; 3],
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Relative distance 0 … 1 of the disparity `i` (1 = nearest): `D = 1 / (s·i + t)` with `D(1) = 1`, `D(0) = FAR_NEAR`.
pub fn distance_of(i: f32) -> f32 {
    let t = 1.0 / FAR_NEAR;
    let s = 1.0 - t;
    let d = 1.0 / (s * i.clamp(0.0, 1.0) + t);
    ((d - 1.0) / (FAR_NEAR - 1.0)).clamp(0.0, 1.0)
}

/// The distance the sliders steer: even in the logarithm, `d(c) = (Q^c − 1) / (Q − 1)`.
pub fn steered_distance(c: f32) -> f32 {
    (FAR_NEAR.powf(c.clamp(0.0, 1.0)) - 1.0) / (FAR_NEAR - 1.0)
}

impl FogField {
    /// The field of a whole picture. `depth`: raw disparity (65535 = nearest); `sky`: the sky mask of the photo, if
    /// there is one (otherwise the sky is estimated where there is depth).
    pub fn build(input: Input<'_>, depth: Option<&masks::DepthData>, sky: Option<&SkyMask>) -> FogField {
        let (w, h) = (input.width, input.height);
        assert!(w > 0 && h > 0 && input.data.len() >= w * h * 3, "fog field of an empty picture");
        let lum = input.lum;
        let l_of = |i: usize| (lum[0] * input.data[i * 3] + lum[1] * input.data[i * 3 + 1] + lum[2] * input.data[i * 3 + 2]).max(0.0);
        // at most about 4 million visits, however large the picture
        let step = ((w * h) as f32 / 4.0e6).sqrt().ceil().max(1.0) as usize;
        // median luminance
        let mut samples: Vec<f32> = Vec::with_capacity((w / step + 1) * (h / step + 1));
        for y in (0..h).step_by(step) {
            for x in (0..w).step_by(step) {
                samples.push(l_of(y * w + x));
            }
        }
        let mid = samples.len() / 2;
        samples.select_nth_unstable_by(mid, f32::total_cmp);
        let m_in = samples[mid].max(1e-6);

        let valid_depth = depth.filter(|d| d.valid());
        let mut depth_grid = valid_depth.map(|d| {
            let (dw, dh) = (d.width as usize, d.height as usize);
            let mut sum = vec![0f64; dw * dh];
            let mut n = vec![0u32; dw * dh];
            for y in (0..h).step_by(step) {
                let cy = (y * dh / h).min(dh - 1);
                for x in (0..w).step_by(step) {
                    let c = cy * dw + (x * dw / w).min(dw - 1);
                    sum[c] += f64::from(l_of(y * w + x));
                    n[c] += 1;
                }
            }
            let guide: Vec<f32> = (0..dw * dh).map(|c| if n[c] > 0 { ((sum[c] / f64::from(n[c])) as f32).max(1e-9).log2() } else { m_in.log2() }).collect();
            let dist: Vec<f32> = d.data.iter().map(|&v| distance_of(f32::from(v) / 65535.0)).collect();
            let sky = vec![0.0; dw * dh];
            DepthGrid { w: dw, h: dh, dist, guide, sky }
        });

        // the sky is at the greatest distance
        let mut sky_source = SkySource::None;
        if let (Some(g), Some(d)) = (depth_grid.as_mut(), valid_depth) {
            let mask = sky.filter(|m| m.width > 0 && m.height > 0 && m.data.len() == m.width * m.height).map(|m| resample_nearest(m, g.w, g.h));
            let (found, source) = match mask {
                Some(m) => (m, SkySource::Mask),
                None => (estimate_sky(d, &g.guide), SkySource::Estimated),
            };
            sky_source = source;
            for (dist, s) in g.dist.iter_mut().zip(&found) {
                *dist = dist.max(*s * SKY_DISTANCE);
            }
            g.sky = found;
        }

        FogField { m_in, sky: sky_source, depth: depth_grid, light: light_grid(&input, m_in, step) }
    }

    /// Relative distance 0 … 1 at the point `(u, v)` (0 … 1 over the whole photo) of a pixel of brightness `lum_in`:
    /// joint bilateral upsampling of the small raster (Kopf, Cohen, Lischinski, Uyttendaele, SIGGRAPH 2007), guided by
    /// the brightness of the picture behind each raster pixel, so a thin object in front of a far background keeps its
    /// own distance. `None` without depth.
    fn distance_at(&self, lum_in: f32, u: f32, v: f32) -> Option<f32> {
        let g = self.depth.as_ref()?;
        let (fx, fy) = (u * g.w as f32 - 0.5, v * g.h as f32 - 0.5);
        let (x0, y0) = (fx.floor() as i32, fy.floor() as i32);
        let lg = lum_in.max(1e-9).log2();
        let mut cost = [0.0f32; 16];
        let mut val = [0.0f32; 16];
        let mut k = 0;
        for oy in -1..=2i32 {
            for ox in -1..=2i32 {
                let qx = (x0 + ox).clamp(0, g.w as i32 - 1) as usize;
                let qy = (y0 + oy).clamp(0, g.h as i32 - 1) as usize;
                let ds = ((x0 + ox) as f32 - fx).powi(2) + ((y0 + oy) as f32 - fy).powi(2);
                let dr = (lg - g.guide[qy * g.w + qx]).powi(2);
                cost[k] = ds / (2.0 * SIGMA_SPATIAL * SIGMA_SPATIAL) + dr / (2.0 * SIGMA_RANGE_EV * SIGMA_RANGE_EV);
                val[k] = g.dist[qy * g.w + qx];
                k += 1;
            }
        }
        // weights relative to the best sample: never all zero, however far the brightness lies apart
        let best = cost.iter().copied().fold(f32::INFINITY, f32::min);
        let (mut num, mut den) = (0.0f32, 0.0f32);
        for i in 0..16 {
            let w = (-(cost[i] - best)).exp();
            num += w * val[i];
            den += w;
        }
        Some((num / den).clamp(0.0, 1.0))
    }

    /// The sky share at `(u, v)` (nearest raster cell); 0 without depth.
    fn sky_at(&self, u: f32, v: f32) -> f32 {
        match &self.depth {
            Some(g) => {
                let (x, y) = (((u * g.w as f32) as usize).min(g.w - 1), ((v * g.h as f32) as usize).min(g.h - 1));
                g.sky[y * g.w + x]
            }
            None => 0.0,
        }
    }

    /// The glow of the lamps at `(u, v)`, bilinear, relative to the median brightness.
    fn glow_at(&self, u: f32, v: f32) -> [f32; 3] {
        let g = &self.light;
        let (fx, fy) = (u * g.w as f32 - 0.5, v * g.h as f32 - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let at = |x: i32, y: i32| g.rgb[(y.clamp(0, g.h as i32 - 1) as usize) * g.w + x.clamp(0, g.w as i32 - 1) as usize];
        let (x0, y0) = (x0 as i32, y0 as i32);
        let (a, b, c, d) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
        std::array::from_fn(|k| mix(mix(a[k], b[k], tx), mix(c[k], d[k], tx), ty))
    }

    /// Does the field carry a distance (a depth map was there)?
    pub fn has_depth(&self) -> bool {
        self.depth.is_some()
    }

    /// The distance raster `(width, height, values 0 … 1)`, for tests and measurements.
    pub fn distance_raster(&self) -> Option<(usize, usize, &[f32])> {
        self.depth.as_ref().map(|g| (g.w, g.h, g.dist.as_slice()))
    }

    /// The sum of the glow grid per channel, for tests.
    pub fn glow_total(&self) -> [f32; 3] {
        let mut t = [0.0f32; 3];
        for p in &self.light.rgb {
            for k in 0..3 {
                t[k] += p[k];
            }
        }
        t
    }
}

fn resample_nearest(m: &SkyMask, w: usize, h: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let sy = ((y as f32 + 0.5) / h as f32 * m.height as f32) as usize;
        for x in 0..w {
            let sx = ((x as f32 + 0.5) / w as f32 * m.width as f32) as usize;
            out.push(m.data[sy.min(m.height - 1) * m.width + sx.min(m.width - 1)].clamp(0.0, 1.0));
        }
    }
    out
}

/// Sky from distance and brightness where no sky mask is there: the farthest disparity, brighter than most of the
/// picture, and connected to the top edge (flood fill on the small raster).
fn estimate_sky(d: &masks::DepthData, guide: &[f32]) -> Vec<f32> {
    let (w, h) = (d.width as usize, d.height as usize);
    // brightness rank of the cells: 0 = darkest, 1 = brightest
    let mut order: Vec<usize> = (0..w * h).collect();
    order.sort_unstable_by(|&a, &b| guide[a].total_cmp(&guide[b]));
    let mut rank = vec![0f32; w * h];
    for (r, &c) in order.iter().enumerate() {
        rank[c] = r as f32 / (w * h).max(2) as f32;
    }
    let candidate: Vec<f32> = (0..w * h).map(|c| smoothstep(0.04, 0.0, f32::from(d.data[c]) / 65535.0) * smoothstep(0.5, 0.7, rank[c])).collect();
    // connected to the top edge through cells with weight above one half
    let mut sky = vec![0f32; w * h];
    let mut stack: Vec<usize> = (0..w).filter(|&x| candidate[x] > 0.5).collect();
    let mut seen = vec![false; w * h];
    for &c in &stack {
        seen[c] = true;
    }
    while let Some(c) = stack.pop() {
        sky[c] = candidate[c];
        let (x, y) = (c % w, c / w);
        let mut push = |nx: usize, ny: usize| {
            let n = ny * w + nx;
            if !seen[n] && candidate[n] > 0.5 {
                seen[n] = true;
                stack.push(n);
            }
        };
        if x > 0 {
            push(x - 1, y);
        }
        if x + 1 < w {
            push(x + 1, y);
        }
        if y > 0 {
            push(x, y - 1);
        }
        if y + 1 < h {
            push(x, y + 1);
        }
    }
    // the edge of the flood fill follows no edge of the picture: soften it, so that it leaves no contour in a smooth sky
    for _ in 0..3 {
        sky = box_blur(&sky, w, h, 2);
    }
    sky
}

/// Box blur of radius `r` of a raster (edges clamped).
fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let n = (2 * r + 1) as f32;
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            tmp[y * w + x] = (0..=2 * r).map(|i| src[y * w + (x + i).saturating_sub(r).min(w - 1)]).sum::<f32>() / n;
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            out[y * w + x] = (0..=2 * r).map(|i| tmp[((y + i).saturating_sub(r)).min(h - 1) * w + x]).sum::<f32>() / n;
        }
    }
    out
}

/// The lamps of the picture and their glow, on a grid of `LIGHT_GRID` cells along the long edge: per cell the
/// brightest channel in one-stop bands relative to the median; light is what lies above `median + 2.5 EV` and above
/// `median of the 7×7 surroundings + 3 EV`, softly over 2 EV, so a lamp counts and a bright sky or a white wall does
/// not. The light of every cell is spread by two Gaussians (1.2 % and 6 % of the long edge, 45 % in the wide one).
fn light_grid(input: &Input<'_>, m_in: f32, step: usize) -> LightGrid {
    let (w, h) = (input.width, input.height);
    let gw = if w >= h { LIGHT_GRID } else { (LIGHT_GRID * w / h).max(1) };
    let gh = if w >= h { (LIGHT_GRID * h / w).max(1) } else { LIGHT_GRID };
    let cells = gw * gh;
    let mut band_n = vec![0u32; cells * BANDS];
    let mut band_rgb = vec![[0f32; 3]; cells * BANDS];
    let mut n_cell = vec![0u32; cells];
    let inv = 1.0 / m_in;
    for y in (0..h).step_by(step) {
        let cy = (y * gh / h).min(gh - 1);
        for x in (0..w).step_by(step) {
            let i = (y * w + x) * 3;
            let c = cy * gw + (x * gw / w).min(gw - 1);
            let rgb = [input.data[i].max(0.0) * inv, input.data[i + 1].max(0.0) * inv, input.data[i + 2].max(0.0) * inv];
            let top = rgb[0].max(rgb[1]).max(rgb[2]).max(1e-9);
            let band = ((top.log2() - BAND_LOW).floor().max(0.0) as usize).min(BANDS - 1);
            band_n[c * BANDS + band] += 1;
            let slot = &mut band_rgb[c * BANDS + band];
            for k in 0..3 {
                slot[k] += rgb[k];
            }
            n_cell[c] += 1;
        }
    }
    // threshold per cell from the brightness bands of its 7×7 surroundings
    let mut light = vec![[0f32; 3]; cells];
    for cy in 0..gh {
        for cx in 0..gw {
            let mut hist = [0u32; BANDS];
            for yy in cy.saturating_sub(3)..(cy + 4).min(gh) {
                for xx in cx.saturating_sub(3)..(cx + 4).min(gw) {
                    for b in 0..BANDS {
                        hist[b] += band_n[(yy * gw + xx) * BANDS + b];
                    }
                }
            }
            let total: u32 = hist.iter().sum();
            let mut acc = 0;
            let mut median_band = 0;
            for b in 0..BANDS {
                acc += hist[b];
                if acc * 2 >= total {
                    median_band = b;
                    break;
                }
            }
            let threshold = (2.5f32).max(BAND_LOW + median_band as f32 + 0.5 + 3.0);
            let c = cy * gw + cx;
            if n_cell[c] == 0 {
                continue;
            }
            let mut acc = [0f32; 3];
            for b in 0..BANDS {
                let weight = smoothstep(threshold, threshold + 2.0, BAND_LOW + b as f32 + 0.5);
                if weight > 0.0 {
                    for k in 0..3 {
                        acc[k] += weight * band_rgb[c * BANDS + b][k];
                    }
                }
            }
            light[c] = acc.map(|v| v / n_cell[c] as f32);
        }
    }
    let narrow = gauss_grid(&light, gw, gh, (0.012 * gw.max(gh) as f32).max(0.5));
    let wide = gauss_grid(&light, gw, gh, 0.06 * gw.max(gh) as f32);
    let rgb = narrow.iter().zip(&wide).map(|(a, b)| std::array::from_fn(|k| 0.55 * a[k] + 0.45 * b[k])).collect();
    LightGrid { w: gw, h: gh, rgb }
}

/// Separable Gaussian of a grid, edges clamped, weights summing to 1.
fn gauss_grid(src: &[[f32; 3]], w: usize, h: usize, sigma: f32) -> Vec<[f32; 3]> {
    let radius = (3.0 * sigma).ceil() as i32;
    let kernel: Vec<f32> = (-radius..=radius).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let norm: f32 = kernel.iter().sum();
    let mut tmp = vec![[0f32; 3]; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let mut a = [0f32; 3];
            for (i, k) in kernel.iter().enumerate() {
                let sx = (x as i32 + i as i32 - radius).clamp(0, w as i32 - 1) as usize;
                let p = src[y * w + sx];
                for c in 0..3 {
                    a[c] += k * p[c];
                }
            }
            row[x] = a.map(|v| v / norm);
        }
    });
    let mut out = vec![[0f32; 3]; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let mut a = [0f32; 3];
            for (i, k) in kernel.iter().enumerate() {
                let sy = (y as i32 + i as i32 - radius).clamp(0, h as i32 - 1) as usize;
                let p = tmp[sy * w + x];
                for c in 0..3 {
                    a[c] += k * p[c];
                }
            }
            row[x] = a.map(|v| v / norm);
        }
    });
    out
}

/// Everything the sliders say, for one pixel stream.
#[derive(Clone, Debug, PartialEq)]
pub struct FogPx {
    /// `6 · density² · amount`
    pub k: f32,
    /// where the fog begins (relative distance) and the width of the ramp
    pub start: f32,
    pub ramp: f32,
    /// strength of the banks in stops, their frequency, the ground fog and the seed
    pub bank_amp: f32,
    pub bank_freq: f32,
    pub ground: f32,
    pub seed: u32,
    /// with the distance of the scene (off: a veil)
    pub depth_on: bool,
    /// the fog light in the pixel space, and the luminance weights of that space
    pub light: [f32; 3],
    pub lum: [f32; 3],
    /// glow of the lamps: `glow · 4 · luminance of the colour · median brightness`
    pub glow_gain: f32,
    pub place: Place,
}

impl FogPx {
    /// The numbers for settings `a` on pixels of `space` (their place in the whole photo: `place`). `field` supplies
    /// the median brightness the fog light is tied to.
    pub fn new(a: &Atmosphere, field: &FogField, space: &Space, place: Place) -> FogPx {
        let amount = a.amount.clamp(0.0, 1.0);
        let density = a.density.clamp(0.0, 1.0);
        let onset = a.onset.clamp(0.0, 1.0);
        let depth_on = a.depth && field.has_depth();
        // the colour in the pixel space, scaled to the luminance the colour has in Rec. 2020
        let c = a.color.map(|v| v.max(0.0));
        let y_colour = REC2020_Y[0] * c[0] + REC2020_Y[1] * c[1] + REC2020_Y[2] * c[2];
        let m = space.from_rec2020;
        let px: [f32; 3] = std::array::from_fn(|r| m[r][0] * c[0] + m[r][1] * c[1] + m[r][2] * c[2]);
        let y_px = space.lum_of(px).max(1e-6);
        let scale = y_colour / y_px;
        let light = px.map(|v| (v * scale).max(0.0) * field.m_in * 1.15);
        FogPx {
            k: 6.0 * density * density * amount,
            // a veil of equal density has no start: it sits at one distance, from the camera on
            start: if depth_on { steered_distance(a.start.clamp(0.0, 0.95)) } else { 0.0 },
            ramp: mix(0.025, 0.18, onset),
            bank_amp: a.variation.clamp(0.0, 1.0) * mix(5.0, 2.5, onset),
            bank_freq: mix(7.0, 1.6, a.bank_size.clamp(0.0, 1.0)),
            ground: a.ground.clamp(0.0, 1.0),
            seed: a.bank_seed(),
            depth_on,
            light,
            lum: space.lum,
            glow_gain: a.glow.clamp(0.0, 1.0) * 4.0 * y_colour * field.m_in,
            place,
        }
    }
}

/// Integral of the ramp `3u² − 2u³` (over `ramp` after `start`, then 1) from 0 to `d`.
fn onset_integral(d: f32, start: f32, ramp: f32) -> f32 {
    if d <= start {
        0.0
    } else if d < start + ramp {
        let u = (d - start) / ramp;
        ramp * (u * u * u - 0.5 * u * u * u * u)
    } else {
        0.5 * ramp + (d - start - ramp)
    }
}

fn hash3(ix: i32, iy: i32, iz: i32, seed: u32) -> f32 {
    let mut h = (ix as u32).wrapping_mul(0x27d4_eb2d) ^ (iy as u32).wrapping_mul(0x1656_67b1) ^ (iz as u32).wrapping_mul(0x9e37_79b1) ^ seed;
    h ^= h >> 15;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    (h >> 8) as f32 / 16_777_216.0
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Value noise 0 … 1 in three dimensions.
pub fn noise3(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let (x0, y0, z0) = (x.floor(), y.floor(), z.floor());
    let (fx, fy, fz) = (fade(x - x0), fade(y - y0), fade(z - z0));
    let (ix, iy, iz) = (x0 as i32, y0 as i32, z0 as i32);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let c = |dx: i32, dy: i32, dz: i32| hash3(ix + dx, iy + dy, iz + dz, seed);
    let x00 = lerp(c(0, 0, 0), c(1, 0, 0), fx);
    let x10 = lerp(c(0, 1, 0), c(1, 1, 0), fx);
    let x01 = lerp(c(0, 0, 1), c(1, 0, 1), fx);
    let x11 = lerp(c(0, 1, 1), c(1, 1, 1), fx);
    lerp(lerp(x00, x10, fy), lerp(x01, x11, fy), fz)
}

/// Fractal noise 0 … 1 with two octaves.
pub fn fbm3(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    (noise3(x, y, z, seed) + 0.5 * noise3(x * 2.0, y * 2.0, z * 2.0, seed.wrapping_add(0x9e37_79b9))) / 1.5
}

/// Optical length of the line of sight to the distance `dist`: the integral of the density, which rises from `start`
/// over a ramp; with banks or ground fog over 12 cells of the line of sight, each with its own density factor.
/// `(ul, vl)`: the ray in coordinates of the long edge, −1 … 1.
fn optical_length(dist: f32, ul: f32, vl: f32, bank_gain: f32, p: &FogPx) -> f32 {
    if p.bank_amp == 0.0 && p.ground == 0.0 {
        return onset_integral(dist, p.start, p.ramp);
    }
    let mut total = 0.0;
    for j in 0..CELLS {
        let a = dist * j as f32 / CELLS as f32;
        let b = dist * (j + 1) as f32 / CELLS as f32;
        let seg = onset_integral(b, p.start, p.ramp) - onset_integral(a, p.start, p.ramp);
        if seg <= 0.0 {
            continue;
        }
        let mid = 0.5 * (a + b);
        let (px, py, pz) = (ul * 1.25 * mid, vl * 1.25 * mid, mid);
        let mut rho = 1.0;
        if p.bank_amp > 0.0 {
            let n = fbm3(px * p.bank_freq, py * p.bank_freq, pz * p.bank_freq, p.seed);
            rho = ((n - 0.5) * p.bank_amp * bank_gain).exp2();
        }
        if p.ground > 0.0 {
            // low in the picture and not in the foreground: py is the height of the cell below the horizon
            rho *= 1.0 + p.ground * 3.0 * smoothstep(0.0, 0.4, py);
        }
        total += seg * rho;
    }
    total
}

/// The transmission of the fog at a pixel: 1 = clear, towards 0 = fog. `(u, v)` 0 … 1 over the photo.
fn transmission(lum_in: f32, u: f32, v: f32, ul: f32, vl: f32, f: &FogField, p: &FogPx) -> f32 {
    let dist = if p.depth_on { f.distance_at(lum_in, u, v).unwrap_or(VEIL_DISTANCE) } else { VEIL_DISTANCE };
    let ray = ((ul * 1.25).powi(2) + (vl * 1.25).powi(2) + 1.0).sqrt();
    let bank_gain = 1.0 - SKY_BANK_DAMPING * f.sky_at(u, v);
    (-p.k * optical_length(dist, ul, vl, bank_gain, p) * ray).exp()
}

/// One pixel of the fog: `rgb` of luminance `lum_in` at `(x, y)` of the stream (of place `p.place` in the photo).
/// The reference; nothing outside the pixel and the field is read, so a crop equals the whole picture.
#[inline]
pub fn shade(rgb: [f32; 3], lum_in: f32, x: usize, y: usize, f: &FogField, p: &FogPx) -> [f32; 3] {
    if p.k == 0.0 {
        return rgb;
    }
    let (fx, fy) = (x as f32 + p.place.offset[0] + 0.5, y as f32 + p.place.offset[1] + 0.5);
    let (u, v) = (fx / p.place.full[0], fy / p.place.full[1]);
    let long = 0.5 * p.place.full[0].max(p.place.full[1]);
    let (ul, vl) = ((fx - 0.5 * p.place.full[0]) / long, (fy - 0.5 * p.place.full[1]) / long);
    let t = transmission(lum_in, u, v, ul, vl, f, p);
    let fog = 1.0 - t;
    let glow = if p.glow_gain > 0.0 { f.glow_at(u, v) } else { [0.0; 3] };
    // the fog in front of the sky is as bright as the sky: the sky keeps its brightness and loses its colour towards
    // the fog colour (it would otherwise be pulled down to the median grey)
    let sky = f.sky_at(u, v);
    let light: [f32; 3] = if sky > 0.0 {
        let y_light = (p.light[0] * p.lum[0] + p.light[1] * p.lum[1] + p.light[2] * p.lum[2]).max(1e-9);
        std::array::from_fn(|c| {
            let at_sky = p.light[c] / y_light * lum_in;
            p.light[c] + sky * (at_sky.max(p.light[c]) - p.light[c])
        })
    } else {
        p.light
    };
    std::array::from_fn(|c| rgb[c] * t + (light[c] + glow[c] * p.glow_gain) * fog)
}

/// The card's version of [`shade`]: a WGSL library (functions `fog_shade` …) that the output kernels put in front of
/// themselves and that reads the pack of [`pack`] through their `fn fgv(i: u32) -> f32`.
pub const GPU_WGSL: &str = include_str!("fog_medium.wgsl");

/// The data of one rendering for the card: header, distance raster, guide, sky share and the grid of the lamps (the
/// layout is described at the head of `fog_medium.wgsl`). Words are f32; the seed travels as two 16-bit halves.
pub fn pack(f: &FogField, p: &FogPx) -> Vec<f32> {
    let (dw, dh) = f.depth.as_ref().map_or((0, 0), |g| (g.w, g.h));
    let lg = &f.light;
    let mut v = vec![0f32; 32];
    v[0] = dw as f32;
    v[1] = dh as f32;
    v[2] = lg.w as f32;
    v[3] = lg.h as f32;
    v[4] = p.k;
    v[5] = p.start;
    v[6] = p.ramp;
    v[7] = p.bank_amp;
    v[8] = p.bank_freq;
    v[9] = p.ground;
    v[10] = (p.seed & 0xffff) as f32;
    v[11] = (p.seed >> 16) as f32;
    v[12] = f32::from(p.depth_on);
    v[13] = p.glow_gain;
    v[14] = p.place.full[0];
    v[15] = p.place.full[1];
    v[16] = p.place.offset[0];
    v[17] = p.place.offset[1];
    v[18..21].copy_from_slice(&p.light);
    v[21..24].copy_from_slice(&p.lum);
    if let Some(g) = &f.depth {
        v.extend_from_slice(&g.dist);
        v.extend_from_slice(&g.guide);
        v.extend_from_slice(&g.sky);
    }
    v.extend(lg.rgb.iter().flatten());
    v
}

/// The fog on a whole stream of pixels (interleaved RGB, `w × h`, luminance weights `lum`), in place.
pub fn apply(data: &mut [f32], w: usize, lum: [f32; 3], f: &FogField, p: &FogPx) {
    data.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        for (x, px) in row.chunks_exact_mut(3).enumerate() {
            let l = (lum[0] * px[0] + lum[1] * px[1] + lum[2] * px[2]).max(0.0);
            let o = shade([px[0], px[1], px[2]], l, x, y, f, p);
            px.copy_from_slice(&o);
        }
    });
}

/// A field kept for a photo: the slot lives with the whole picture (`Linear`) and is shared by its crops and
/// previews; the field is made once from the whole picture, for one depth map.
#[derive(Default)]
pub struct FogSlot {
    cell: std::sync::Mutex<Option<(String, Arc<FogField>)>>,
}

impl FogSlot {
    /// The field for the depth map named `key`, made with `make` when the slot holds none for that name.
    pub fn get_or_make(&self, key: &str, make: impl FnOnce() -> FogField) -> Arc<FogField> {
        let mut g = self.cell.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, f)) = g.as_ref() {
            if k == key {
                return f.clone();
            }
        }
        let f = Arc::new(make());
        *g = Some((key.to_string(), f.clone()));
        f
    }

    /// The field, if one was made for `key`.
    pub fn get(&self, key: &str) -> Option<Arc<FogField>> {
        self.cell.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(k, _)| k == key).map(|(_, f)| f.clone())
    }
}

/// The slot of a picture and where the picture lies in the whole photo (crops and downscaled previews keep the slot).
#[derive(Clone)]
pub struct FogRef {
    pub slot: Arc<FogSlot>,
    pub place: Place,
}

impl FogRef {
    /// A new, empty slot for a whole picture of `w × h`.
    pub fn whole(w: usize, h: usize) -> FogRef {
        FogRef { slot: Arc::new(FogSlot::default()), place: Place::whole(w, h) }
    }
    pub fn crop(&self, x: usize, y: usize) -> FogRef {
        FogRef { slot: self.slot.clone(), place: self.place.crop(x, y) }
    }
    pub fn downsampled(&self, factor: usize) -> FogRef {
        FogRef { slot: self.slot.clone(), place: self.place.downsampled(factor) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LUM: [f32; 3] = [0.2126, 0.7152, 0.0722];

    /// A picture of `w × h` with brightness `f(x, y)` (grey).
    fn picture(w: usize, h: usize, f: impl Fn(usize, usize) -> f32) -> Vec<f32> {
        (0..w * h).flat_map(|i| [f(i % w, i / w); 3]).collect()
    }

    fn depth_ramp(w: u32, h: u32) -> masks::DepthData {
        // near at the bottom, far at the top
        let data = (0..w * h).map(|i| (65535.0 * (i / w) as f32 / (h - 1) as f32) as u16).collect();
        masks::DepthData { width: w, height: h, data }
    }

    fn settings(amount: f32) -> Atmosphere {
        Atmosphere { amount, ..Atmosphere::default() }
    }

    fn field_of(data: &[f32], w: usize, h: usize, depth: Option<&masks::DepthData>) -> FogField {
        FogField::build(Input { data, width: w, height: h, lum: LUM }, depth, None)
    }

    #[test]
    fn fog_off_changes_nothing() {
        let (w, h) = (64, 48);
        let data = picture(w, h, |x, y| 0.05 + 0.9 * ((x * 7 + y * 13) % 31) as f32 / 31.0);
        let f = field_of(&data, w, h, Some(&depth_ramp(8, 6)));
        let p = FogPx::new(&settings(0.0), &f, &Space::srgb(), Place::whole(w, h));
        for (i, px) in data.chunks_exact(3).enumerate() {
            let l = LUM[0] * px[0] + LUM[1] * px[1] + LUM[2] * px[2];
            let o = shade([px[0], px[1], px[2]], l, i % w, i / w, &f, &p);
            assert_eq!(o.map(f32::to_bits), [px[0], px[1], px[2]].map(f32::to_bits));
        }
    }

    /// The transmission lies in (0, 1] and falls with the amount, the density and the distance.
    #[test]
    fn transmission_falls_with_amount_density_and_distance() {
        let (w, h) = (64, 48);
        let data = picture(w, h, |_, _| 0.2);
        let f = field_of(&data, w, h, None);
        let at = |a: Atmosphere, d: f32| {
            let mut a = a;
            a.depth = false;
            a.variation = 0.0;
            let p = FogPx::new(&a, &f, &Space::srgb(), Place::whole(w, h));
            let _ = d;
            transmission(0.2, 0.5, 0.5, 0.0, 0.0, &f, &p)
        };
        let t1 = at(settings(0.3), 0.0);
        let t2 = at(settings(0.9), 0.0);
        assert!(t1 > t2 && t2 > 0.0 && t1 <= 1.0, "{t1} {t2}");
        let t3 = at(Atmosphere { density: 0.9, ..settings(0.3) }, 0.0);
        assert!(t3 < t1, "{t3} {t1}");
        // distance: an explicit field with a ramp, same pixel brightness
        let depth = depth_ramp(8, 6);
        let g = field_of(&data, w, h, Some(&depth));
        let p = FogPx::new(&Atmosphere { variation: 0.0, ..settings(0.6) }, &g, &Space::srgb(), Place::whole(w, h));
        let far = transmission(0.2, 0.5, 0.02, 0.0, -1.0, &g, &p);
        let near = transmission(0.2, 0.5, 0.98, 0.0, 1.0, &g, &p);
        assert!(far < near && near <= 1.0, "{far} {near}");
        // start at 0.95: hardly any fog even at the far end
        let p = FogPx::new(&Atmosphere { variation: 0.0, start: 0.95, ..settings(0.6) }, &g, &Space::srgb(), Place::whole(w, h));
        assert!(transmission(0.2, 0.5, 0.02, 0.0, -1.0, &g, &p) > 0.9);
    }

    /// Exposure: a picture twice as bright, with a field made from it, comes out twice as bright (the stage may sit
    /// before or after the exposure).
    #[test]
    fn the_mix_follows_the_exposure() {
        let (w, h) = (64, 48);
        let base = picture(w, h, |x, y| 0.03 + 0.3 * ((x * 3 + y * 5) % 17) as f32 / 17.0);
        let bright: Vec<f32> = base.iter().map(|v| v * 2.0).collect();
        let depth = depth_ramp(8, 6);
        let (f1, f2) = (field_of(&base, w, h, Some(&depth)), field_of(&bright, w, h, Some(&depth)));
        let a = Atmosphere { glow: 0.5, ..settings(0.8) };
        let (p1, p2) = (FogPx::new(&a, &f1, &Space::srgb(), Place::whole(w, h)), FogPx::new(&a, &f2, &Space::srgb(), Place::whole(w, h)));
        for i in (0..w * h).step_by(53) {
            let (x, y) = (i % w, i / w);
            let (a1, a2) = ([base[i * 3]; 3], [bright[i * 3]; 3]);
            let (o1, o2) = (shade(a1, a1[0], x, y, &f1, &p1), shade(a2, a2[0], x, y, &f2, &p2));
            for c in 0..3 {
                assert!((o2[c] - 2.0 * o1[c]).abs() <= 1e-4 * o2[c].abs().max(1e-3), "{o1:?} {o2:?}");
            }
        }
    }

    /// A dark photo gets dark fog: the fog light is tied to the median brightness.
    #[test]
    fn a_dark_photo_stays_dark() {
        let (w, h) = (64, 48);
        let mut data = picture(w, h, |x, y| 0.02 + 0.01 * ((x + y) % 3) as f32);
        for i in (0..w * h).step_by(97) {
            data[i * 3..i * 3 + 3].fill(0.0);
        }
        let f = field_of(&data, w, h, Some(&depth_ramp(8, 6)));
        let mut out = data.clone();
        let p = FogPx::new(&Atmosphere { amount: 1.0, density: 1.0, start: 0.0, ..settings(1.0) }, &f, &Space::srgb(), Place::whole(w, h));
        apply(&mut out, w, LUM, &f, &p);
        let mean: f32 = out.iter().sum::<f32>() / out.len() as f32;
        assert!(mean < 0.05, "mean {mean}");
    }

    /// A crop with its place equals the same crop of the whole picture, bit for bit, without any margin.
    #[test]
    fn a_crop_equals_the_whole_picture() {
        let (w, h) = (90, 60);
        let data = picture(w, h, |x, y| 0.05 + 0.5 * (((x * 37 + y * 11) % 23) as f32 / 23.0));
        let f = field_of(&data, w, h, Some(&depth_ramp(9, 6)));
        let a = Atmosphere { glow: 1.0, ground: 0.5, ..settings(0.9) };
        let whole_place = Place::whole(w, h);
        let mut whole = data.clone();
        apply(&mut whole, w, LUM, &f, &FogPx::new(&a, &f, &Space::srgb(), whole_place));
        let (cx, cy, cw, ch) = (31usize, 17usize, 24usize, 19usize);
        let mut sub: Vec<f32> = Vec::new();
        for y in cy..cy + ch {
            sub.extend_from_slice(&data[(y * w + cx) * 3..(y * w + cx + cw) * 3]);
        }
        apply(&mut sub, cw, LUM, &f, &FogPx::new(&a, &f, &Space::srgb(), whole_place.crop(cx, cy)));
        for y in 0..ch {
            for x in 0..cw {
                let i = ((y + cy) * w + x + cx) * 3;
                assert_eq!(sub[(y * cw + x) * 3..(y * cw + x) * 3 + 3].iter().map(|v| v.to_bits()).collect::<Vec<_>>(), whole[i..i + 3].iter().map(|v| v.to_bits()).collect::<Vec<_>>(), "({x}, {y})");
            }
        }
    }

    /// Without depth the fog is a veil of equal density, and the start has no effect.
    #[test]
    fn without_depth_it_is_an_even_veil() {
        let (w, h) = (32, 32);
        let data = picture(w, h, |_, _| 0.3);
        let f = field_of(&data, w, h, None);
        let run = |start: f32| {
            let a = Atmosphere { depth: false, variation: 0.0, start, ..settings(0.7) };
            let p = FogPx::new(&a, &f, &Space::srgb(), Place::whole(w, h));
            shade([0.05; 3], 0.05, 16, 16, &f, &p)
        };
        assert_eq!(run(0.0).map(f32::to_bits), run(0.9).map(f32::to_bits));
        assert!(run(0.0)[0] > 0.05, "the veil lifts a dark pixel towards the median");
    }

    /// A small lamp (+5 EV) glows in the fog, a big bright wall (+2 EV over the median) does not.
    #[test]
    fn a_lamp_glows_and_a_wall_does_not() {
        let (w, h) = (192, 128);
        // median 0.1; a lamp of 4 px in the left half, a wall (0.4, +2 EV) in the right half
        let data = picture(w, h, |x, y| {
            if (40..44).contains(&x) && (60..64).contains(&y) {
                3.2
            } else if x >= 120 && (20..100).contains(&y) {
                0.4
            } else {
                0.1
            }
        });
        let f = field_of(&data, w, h, None);
        let glow_lamp = f.glow_at(42.0 / w as f32, 62.0 / h as f32)[1];
        let glow_wall = f.glow_at(150.0 / w as f32, 60.0 / h as f32)[1];
        assert!(glow_lamp > 0.0, "{glow_lamp}");
        assert!(glow_wall < 0.01 * glow_lamp.max(1e-6) + 1e-6, "wall {glow_wall} lamp {glow_lamp}");
    }

    /// The sky mask puts the sky at the far end; without a mask it is estimated: far, bright and reaching the top.
    #[test]
    fn the_sky_is_far() {
        let (w, h) = (64, 64);
        // bright top half, dark bottom half; depth: far in the top (disparity 0), near in the bottom
        let data = picture(w, h, |_, y| if y < 32 { 0.8 } else { 0.1 });
        let depth = masks::DepthData { width: 16, height: 16, data: (0..256).map(|i| if i / 16 < 8 { 0 } else { 60000 }).collect() };
        let f = field_of(&data, w, h, Some(&depth));
        assert_eq!(f.sky, SkySource::Estimated);
        let (rw, _, d) = f.distance_raster().unwrap();
        assert!((d[rw * 2 + 8] - 1.0).abs() < 1e-3, "{}", d[rw * 2 + 8]);
        assert!(d[rw * 12 + 8] < 0.2);
        // a mask that says "no sky" anywhere leaves the disparity as it is
        let none = SkyMask { width: 4, height: 4, data: vec![0.0; 16] };
        let g = FogField::build(Input { data: &data, width: w, height: h, lum: LUM }, Some(&depth), Some(&none));
        assert_eq!(g.sky, SkySource::Mask);
    }

    /// The sky keeps its brightness in the fog and loses its colour; the banks do not streak it.
    #[test]
    fn the_sky_keeps_its_brightness() {
        let (w, h) = (64, 64);
        // blue bright sky on top, grey ground below
        let mut data = vec![0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let px: [f32; 3] = if y < 32 { [0.4, 0.6, 1.0] } else { [0.15, 0.15, 0.15] };
                data[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&px);
            }
        }
        let depth = masks::DepthData { width: 16, height: 16, data: (0..256).map(|i| if i / 16 < 8 { 0 } else { 60000 }).collect() };
        let f = field_of(&data, w, h, Some(&depth));
        let p = FogPx::new(&Atmosphere { amount: 1.0, density: 1.0, start: 0.0, variation: 1.0, ..settings(1.0) }, &f, &Space::srgb(), Place::whole(w, h));
        let sky = [0.4, 0.6, 1.0];
        let y_in = LUM[0] * sky[0] + LUM[1] * sky[1] + LUM[2] * sky[2];
        let out = shade(sky, y_in, 32, 8, &f, &p);
        let y_out = LUM[0] * out[0] + LUM[1] * out[1] + LUM[2] * out[2];
        assert!(y_out > 0.9 * y_in, "sky brightness {y_in} -> {y_out}");
        assert!(out[2] / out[0] < sky[2] / sky[0], "less blue than before: {out:?}");
        // bank damping: the fog of two sky pixels far apart differs only a little
        let t = |x: usize| transmission(y_in, (x as f32 + 0.5) / w as f32, 0.15, (x as f32 - 32.0) / 32.0, -0.6, &f, &p);
        assert!((t(4) - t(60)).abs() < 0.2, "{} {}", t(4), t(60));
    }

    #[test]
    fn the_distance_follows_the_edge_of_the_photo() {
        // a bright near half and a dark far half with a sharp edge: a pixel of each keeps its own distance
        let (w, h) = (64, 16);
        let data = picture(w, h, |x, _| if x < 32 { 0.8 } else { 0.05 });
        let depth = masks::DepthData { width: 8, height: 2, data: (0..16).map(|i| if i % 8 < 4 { 65535 } else { 10000 }).collect() };
        let f = field_of(&data, w, h, Some(&depth));
        let near = f.distance_at(0.8, 30.0 / 64.0, 0.5).unwrap();
        let far = f.distance_at(0.05, 34.0 / 64.0, 0.5).unwrap();
        assert!(near < 0.01 && far > 0.2, "{near} {far}");
    }

    #[test]
    fn the_noise_is_deterministic_and_bounded() {
        for i in 0..200 {
            let v = fbm3(i as f32 * 0.37, i as f32 * 0.11, i as f32 * 0.53, 9);
            assert!((0.0..=1.0).contains(&v));
            assert_eq!(v.to_bits(), fbm3(i as f32 * 0.37, i as f32 * 0.11, i as f32 * 0.53, 9).to_bits());
        }
        assert_ne!(fbm3(0.5, 0.5, 0.5, 1), fbm3(0.5, 0.5, 0.5, 2));
    }

    #[test]
    fn banks_change_the_fog_but_not_its_range() {
        let (w, h) = (64, 48);
        let data = picture(w, h, |_, _| 0.2);
        let f = field_of(&data, w, h, Some(&depth_ramp(8, 6)));
        let still = FogPx::new(&Atmosphere { variation: 0.0, ..settings(0.7) }, &f, &Space::srgb(), Place::whole(w, h));
        let banks = FogPx::new(&Atmosphere { variation: 1.0, ..settings(0.7) }, &f, &Space::srgb(), Place::whole(w, h));
        let mut seen = std::collections::BTreeSet::new();
        for i in (0..w * h).step_by(7) {
            let (x, y) = (i % w, i / w);
            let (ul, vl) = ((x as f32 - 32.0) / 32.0, (y as f32 - 24.0) / 32.0);
            let t = transmission(0.2, (x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32, ul, vl, &f, &banks);
            assert!(t > 0.0 && t <= 1.0);
            seen.insert((t * 1000.0) as i32);
            let t0 = transmission(0.2, (x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32, ul, vl, &f, &still);
            assert!(t0 > 0.0 && t0 <= 1.0);
        }
        assert!(seen.len() > 20, "banks vary the fog: {}", seen.len());
    }

    #[test]
    fn the_distance_of_the_disparity_runs_from_near_to_far() {
        assert!(distance_of(1.0).abs() < 1e-6);
        assert!((distance_of(0.0) - 1.0).abs() < 1e-6);
        assert!(distance_of(0.5) < distance_of(0.25));
        assert!(steered_distance(0.0).abs() < 1e-6 && (steered_distance(1.0) - 1.0).abs() < 1e-6);
        // even in the logarithm: the middle of the steering is well below the middle of the distance
        assert!(steered_distance(0.5) < 0.3);
    }
}
