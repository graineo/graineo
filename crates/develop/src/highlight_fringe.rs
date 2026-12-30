//! Colour fringes of small lights and glints. Where a clipped spot of a few pixels meets a dark surround, the layers of
//! the pixels on its rim differ because the lens draws each of them at a slightly different size, not because the light
//! or the surface has that colour. The reconstruction ([`crate::highlight_spread`]) reads the colour of a clipped pixel
//! from the layers it still measures and so carries such a fringe on into the light.
//!
//! On the rim of a small spot a pixel is a mixture of the light and of what lies on the dark side of the edge. Its
//! relation of the layers is therefore moved to the nearest point between those two colours ([`between`]); a real
//! coloured edge already lies there and stays. This is the one place where samples that were measured change: up to
//! [`RIM`] pixels beside a small clipped spot, at a steep edge, not far below the clip level. The bottom layer of a pixel
//! always stays as it is.

use crate::highlight_spread::{BOTTOM, Frame, MIDDLE, ONSET, TOP, ln};
use rayon::prelude::*;

/// Distance from a clipped pixel (rows plus columns) up to which its fringe is taken away.
const RIM: usize = 2;
/// Edge length of the cells (pixels) in which clipped pixels are counted and the colour of the rims is averaged.
const CELL: usize = 4;
/// Cells to each side that count as the surround of a pixel.
const SURROUND: usize = 10;
/// Share of clipped pixels in the surround up to which a spot is small, and from which it is a surface.
const SMALL: f32 = 0.08;
const SURFACE: f32 = 0.16;
/// Reach (pixels) and height (logarithm) of the step in brightness that makes an edge steep.
const STEP_REACH: usize = 3;
const STEP: f32 = 0.5;
/// Reach (pixels) in which the dark side of the edge is looked for.
const DARK_REACH: usize = 7;
/// Share of the clip level above which a measured pixel is treated, and from which it is so fully.
const DIM: f32 = 0.16;
const BRIGHT: f32 = 0.4;
/// Cells to each side over which the colour of the rims is averaged: the fringes of opposite sides cancel out.
const RIM_MEAN: usize = 4;
/// Colour strength of that average at which it counts half: a flame is coloured on all sides, a glint is not.
const COLOURED: f32 = 0.3;

/// Relation of the layers of a pixel: ln(middle / bottom), ln(top / middle).
pub(crate) type Relation = [f32; 2];

/// Takes the fringe from the rims of small clipped spots. `estimated`: the pixels of the reconstruction in image order;
/// they are changed in place, and the measured pixels that change are appended. `level`: last measured values of the
/// layers. `light(x, y, logs)`: the light at a pixel according to the evidence around it.
pub(crate) fn settle(frame: &Frame<'_>, marks: &[u8], level: [f32; 3], estimated: &mut Vec<(u32, [f32; 3])>, light: impl Fn(usize, usize, [f32; 3]) -> Relation + Sync) {
    let dark_reach = frame.scaled(DARK_REACH);
    if frame.width <= 2 * dark_reach || frame.height <= 2 * dark_reach {
        return;
    }
    let changed = Rims::new(frame, marks, level, estimated).settled(light);
    let clipped = estimated.len();
    for (i, v) in changed {
        match estimated[..clipped].binary_search_by_key(&i, |e| e.0) {
            Ok(e) => estimated[e].1 = v,
            Err(_) => estimated.push((i, v)),
        }
    }
}

/// The rims of the clipped spots and what lies around them.
struct Rims<'a> {
    frame: &'a Frame<'a>,
    marks: &'a [u8],
    level: [f32; 3],
    estimated: &'a [(u32, [f32; 3])],
    /// edge length of a cell, reach of the rims, of the step and of the dark side in pixels of the frame
    cell: usize,
    rim: usize,
    step_reach: usize,
    dark_reach: usize,
    /// width of the grid of cells
    cells: usize,
    /// per cell: share of clipped pixels in its surround
    clipped: Vec<[f32; 1]>,
    /// per pixel: 0 away from every spot, else 1 + [`RIM`] − distance
    near: Vec<u8>,
    /// per cell: weight and weighted sums of the relation of the rim pixels around
    colour: Vec<[f32; 3]>,
}

impl<'a> Rims<'a> {
    fn new(frame: &'a Frame<'a>, marks: &'a [u8], level: [f32; 3], estimated: &'a [(u32, [f32; 3])]) -> Self {
        let (w, h) = (frame.width, frame.height);
        let (cell, rim) = (frame.scaled(CELL), frame.scaled(RIM));
        let (gw, gh) = (w.div_ceil(cell), h.div_ceil(cell));
        let mut count = vec![[0f32; 2]; gw * gh];
        count.iter_mut().for_each(|c| c[1] = 1.0);
        let mut near = vec![0u8; w * h];
        for (i, _) in estimated {
            let (x, y) = (*i as usize % w, *i as usize / w);
            if lone(marks, w, h, x, y) {
                continue;
            }
            count[y / cell * gw + x / cell][0] += 1.0 / (cell * cell) as f32;
            // inside a spot: its border reaches everything around it
            let i = y * w + x;
            if x > 0 && x + 1 < w && y > 0 && y + 1 < h && [i - 1, i + 1, i - w, i + w].iter().all(|j| marks[*j] != 0) {
                near[i] = 1 + rim as u8;
                continue;
            }
            for yy in y.saturating_sub(rim)..(y + rim + 1).min(h) {
                let left = rim - yy.abs_diff(y);
                for xx in x.saturating_sub(left)..(x + left + 1).min(w) {
                    let n = &mut near[yy * w + xx];
                    *n = (*n).max((1 + left - xx.abs_diff(x)) as u8);
                }
            }
        }
        let clipped = around(&count, gw, gh, SURROUND).into_iter().map(|[n, all]| [n / all]).collect();
        let mut rims = Self { frame, marks, level, estimated, cell, rim, step_reach: frame.scaled(STEP_REACH), dark_reach: frame.scaled(DARK_REACH), cells: gw, clipped, near, colour: Vec::new() };
        rims.colour = around(&rims.colours(gh), gw, gh, RIM_MEAN);
        rims
    }

    /// The layers of pixel `i` after the reconstruction.
    fn layers(&self, i: usize) -> [f32; 3] {
        let estimated = if self.marks[i] == 0 { None } else { self.estimated.binary_search_by_key(&(i as u32), |e| e.0).ok() };
        estimated.map_or_else(|| self.frame.at(i % self.frame.width, i / self.frame.width), |e| self.estimated[e].1)
    }

    /// Per cell the relation of its rim pixels whose lower layers measure, weighted towards the bright ones.
    fn colours(&self, rows: usize) -> Vec<[f32; 3]> {
        let (w, h) = (self.frame.width, self.frame.height);
        let mut out = vec![[0f32; 3]; self.cells * rows];
        out.par_chunks_mut(self.cells).enumerate().for_each(|(cy, row)| {
            for i in cy * self.cell * w..((cy + 1) * self.cell).min(h) * w {
                if self.near[i] == 0 || self.marks[i] & (BOTTOM | MIDDLE) != 0 {
                    continue;
                }
                let v = self.layers(i);
                let k = (v[1] / self.level[1]).clamp(0.0, 1.0).powi(2);
                let [x, y] = relation(v.map(ln));
                row[i % w / self.cell].iter_mut().zip([k, k * x, k * y]).for_each(|(o, v)| *o += v);
            }
        });
        out
    }

    /// The rim pixels that change, with their new layers.
    fn settled(&self, light: impl Fn(usize, usize, [f32; 3]) -> Relation + Sync) -> Vec<(u32, [f32; 3])> {
        let (w, reach) = (self.frame.width, self.dark_reach);
        (reach..self.frame.height - reach)
            .into_par_iter()
            .flat_map_iter(|y| {
                let light = &light;
                (reach..w - reach).filter(move |x| self.near[y * w + x] != 0).filter_map(move |x| Some(((y * w + x) as u32, self.pixel(x, y, light)?)))
            })
            .collect()
    }

    fn pixel(&self, x: usize, y: usize, light: impl Fn(usize, usize, [f32; 3]) -> Relation) -> Option<[f32; 3]> {
        let (w, h) = (self.frame.width, self.frame.height);
        let i = y * w + x;
        let marks = self.marks[i];
        // where the middle layer is clipped, too, no measured relation carries a fringe; a lone clipped pixel has no rim
        if marks & (BOTTOM | MIDDLE) != 0 || marks != 0 && lone(self.marks, w, h, x, y) {
            return None;
        }
        let cell = y / self.cell * self.cells + x / self.cell;
        let small = ((SURFACE - self.clipped[cell][0]) / (SURFACE - SMALL)).clamp(0.0, 1.0);
        if small == 0.0 {
            return None;
        }
        let v = self.layers(i);
        let (dark, bright) = cross(i, w, self.step_reach).map(|j| self.layers(j)[0].max(1.0)).fold((f32::MAX, 0f32), |(a, b), v| (a.min(v), b.max(v)));
        let step = ((bright / dark).ln() / STEP).powi(4);
        let mut amount = small * step / (1.0 + step) * (self.near[i] as f32 / self.rim as f32).min(1.0);
        if marks == 0 {
            amount *= (((v[1] / self.level[1]).max(v[2] / self.level[2]) - DIM) / (BRIGHT - DIM)).clamp(0.0, 1.0);
        }
        if amount < 0.01 {
            return None;
        }
        let q = v.map(ln);
        let own = relation(q);
        let light = self.light(cell, light(x, y, q));
        let target = self.dark_side(i).map_or(light, |dark| between(own, light, dark));
        let [middle, top]: Relation = std::array::from_fn(|k| (own[k] + amount * (target[k] - own[k])).exp());
        let m = v[0] * middle;
        // a clipped layer has at least the value from which it clips
        let least = if marks & TOP != 0 { self.frame.at(x, y)[2] * ONSET[2] } else { 0.0 };
        Some([v[0], m, (m * top).max(least)])
    }

    /// The light of the spot at `cell`: what the evidence says, or the mean of its rims where that is clearly coloured.
    fn light(&self, cell: usize, evidence: Relation) -> Relation {
        let [n, x, y] = self.colour[cell];
        let mean = [x, y].map(|v| v / (n + 1e-6));
        let strength = ((mean[0] * mean[0] + mean[1] * mean[1]) / (COLOURED * COLOURED)).powi(2);
        let k = strength / (1.0 + strength);
        std::array::from_fn(|c| evidence[c] + k * (mean[c] - evidence[c]))
    }

    /// Relation of the darkest measured pixels near pixel `i`.
    fn dark_side(&self, i: usize) -> Option<Relation> {
        let w = self.frame.width;
        let bottom = |j: usize| self.frame.at(j % w, j / w)[0].max(1.0);
        let least = cross(i, w, self.dark_reach).map(bottom).fold(f32::MAX, f32::min);
        let mut sum = [0f32; 3];
        for j in cross(i, w, self.dark_reach).filter(|j| self.marks[*j] == 0) {
            let k = (least / bottom(j)).powi(4);
            let [x, y] = relation(self.frame.at(j % w, j / w).map(ln));
            sum.iter_mut().zip([k, k * x, k * y]).for_each(|(o, v)| *o += v);
        }
        (sum[0] > 0.0).then(|| [sum[1] / sum[0], sum[2] / sum[0]])
    }
}

fn relation(q: [f32; 3]) -> Relation {
    [q[1] - q[0], q[2] - q[1]]
}

/// The point between `a` and `b` that is nearest to `own`.
fn between(own: Relation, a: Relation, b: Relation) -> Relation {
    let d = [b[0] - a[0], b[1] - a[1]];
    let t = (((own[0] - a[0]) * d[0] + (own[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-6)).clamp(0.0, 1.0);
    [a[0] + t * d[0], a[1] + t * d[1]]
}

/// The pixels up to `reach` left, right, above and below pixel `i`, itself included.
fn cross(i: usize, width: usize, reach: usize) -> impl Iterator<Item = usize> {
    (0..=2 * reach).flat_map(move |t| [i + t - reach, i + t * width - reach * width])
}

/// Whether none of the pixels around (x, y) is clipped.
fn lone(marks: &[u8], w: usize, h: usize, x: usize, y: usize) -> bool {
    (y.saturating_sub(1)..(y + 2).min(h)).all(|yy| (x.saturating_sub(1)..(x + 2).min(w)).all(|xx| (xx, yy) == (x, y) || marks[yy * w + xx] == 0))
}

/// Sums over the `2 · reach + 1` cells squared around every cell (fewer at the border).
fn around<const N: usize>(grid: &[[f32; N]], w: usize, h: usize, reach: usize) -> Vec<[f32; N]> {
    let add = |cells: &mut dyn Iterator<Item = [f32; N]>| {
        let mut sum = [0f32; N];
        cells.for_each(|v| sum.iter_mut().zip(v).for_each(|(s, v)| *s += v));
        sum
    };
    let rows: Vec<[f32; N]> = (0..w * h).into_par_iter().map(|i| add(&mut ((i % w).saturating_sub(reach)..=(i % w + reach).min(w - 1)).map(|x| grid[i / w * w + x]))).collect();
    (0..w * h).into_par_iter().map(|i| add(&mut ((i / w).saturating_sub(reach)..=(i / w + reach).min(h - 1)).map(|y| rows[y * w + i % w]))).collect()
}
