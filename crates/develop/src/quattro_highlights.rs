//! Quattro: reconstruction of clipped highlights. The sensor has a top layer at full resolution over a bottom and a
//! middle layer at half of it, and in white light the three clip almost together; which one clips first depends on the
//! colour alone.
//!
//! **Estimate** ([`estimate`]), on the grid of the coarse layers with the top layer as the mean of its 2 × 2 pixels,
//! every layer in units in which grey has three equal values. The colour of a cell is `x = ln(middle / bottom)`,
//! `y = ln(top / middle)`; its evidence is collected and spread as for sensors with full layers
//! ([`crate::highlight_spread`]), in three steps, each on the result of the one before:
//! 1. One layer clipped: the two others give one relation; what is missing comes from the colour around it.
//! 2. Two layers clipped: the colour around it, made stronger where the clipped layers demand it ([`STRONGER`]).
//! 3. All clipped: only a colour that reaches the clip level *gradually* is carried on ([`Collect::rising`]). A white
//!    surface beside a coloured one has no such border and stays white, and a colour ends within a short distance.
//!
//! Where the evidence is weak or contradicts the layers that still measure, the cell turns neutral at the level of its
//! highest layer ([`sure`]): white is a plausible highlight, a wrong colour is not.
//! The brightness of an entirely clipped area goes on rising from a gradual border ([`domed`]).
//!
//! **Output** ([`Rescue::apply`]). The development of the photo keeps its way for everything that is not bright. Its
//! bright cells glide to grey there from about half of the range on; from [`BRIGHT`] on they are developed here instead,
//! linearly from the estimated layers. The finished colour is held against that of the measured surroundings
//! ([`Rescue::believable`]): what they do not show is left to the development. The fine detail of measured areas stays
//! that of the development. A photo without clipped highlights is not touched at all.

use crate::highlight_spread::{BOTTOM, CELL, Cells, Frame, MIDDLE, Sums, TOP, blend, enough, passes, spread, within};
use crate::quattro_grid::RawGrid;
use crate::quattro_nr::Px;
use rayon::prelude::*;

/// Slope of `y` over `x` across surfaces and lights, and the spread of `y` around it as a share of that of `x`.
const CROSS: f32 = 0.9;
const REST: f32 = 0.33;
/// Counts of a full layer (the estimate works on logarithms of counts).
const FULL: f32 = 14335.0;
/// Share of the clip level below which a cell is no evidence of colour.
const DARK: f32 = 0.01;
/// Exponent of the brightness in the weight of a cell as evidence, and of the rise towards the clip level in step 3.
const BRIGHT_POWER: f32 = 4.0;
const RISE_POWER: f32 = 25.0;
/// Step (logarithm) over two cells at which a place no longer counts as flat.
const FLAT: f32 = 0.15;
/// Step (logarithm) that stops the spread at the border of an entirely clipped area.
const EDGE_FULL: f32 = 0.05;
const EDGE_FULL_MAX: f32 = 25.0;
/// Evidence at which an estimate reaches half its strength (one, two layers clipped; all clipped).
const HALF_ONE: f32 = 3e-6;
const HALF_TWO: f32 = 1e-5;
const HALF_ALL: f32 = 1e-3;
/// All clipped, with [`Doubt::Measured`]: more is asked for there, since the frame of a window would tint a white wall.
const HALF_ALL_MEASURED: f32 = 1e-2;
/// The same for the brightness of an entirely clipped area, and how far (logarithm) it may lie above the clip level.
const HALF_LEVEL: f32 = 1e-5;
const HIGHEST: f32 = 1.5;
/// Distance in brightness from the evidence at which an estimate is halved.
const REACH: f32 = 0.8;
/// Scatter of the evidence (variance) at which it contradicts itself. Lower where a single layer measures: nothing in
/// the cell itself tells the colour then, and a doubtful one becomes blotches on an even surface.
const SCATTER: f32 = 0.02;
const SCATTER_TWO: f32 = 0.005;
/// The same where the measured layer decides in doubt ([`Doubt::Measured`]): doubt costs less there.
const SCATTER_MEASURED: f32 = 0.002;
/// Difference to the relation measured in the cell at which the colour around it is another one.
const OTHER_COLOUR: f32 = 0.25;
/// How much stronger than the colour around it a cell may be, and the excess beyond at which it counts as unknown.
const STRONGER: f32 = 1.5;
const TOO_STRONG: f32 = 0.3;
/// Tolerance of that comparison (logarithm).
const SLACK: f32 = 0.05;
/// Difference (logarithm) to the layer still measuring at which a colour begins to count as confirmed by it.
const CONFIRMS: f32 = 0.2;
/// How far (logarithm) the layer still measuring must lie below the clip level of the others to confirm it fully
/// ([`Doubt::Measured`]).
const APART: f32 = 0.05;
/// Fall (logarithm, over two cells) of the layer still measuring from which it confirms a colour less, and the further
/// fall at which it no longer does: the last cell of white letters on blue also has just that layer below its clip level.
const FALL: (f32, f32) = (0.2, 0.3);
/// How far (logarithm) that layer may lie below its clip level for white to be possible at all, and the further distance
/// over which that ends: a petal has it far below.
const NEAR_WHITE: (f32, f32) = (0.15, 0.2);
/// Share of [`State::alike`] up to which the cell lies on a narrow border, and the further share at which it does not.
const NARROW: (f32, f32) = (0.4, 0.2);
/// How far (logarithm) below the clip level each layer of a cell beside may lie for a mixture with white: the dark green
/// around a petal is none.
const BESIDE: f32 = 0.7;
/// Missing share of the expected colour from which such a cell contradicts it, and the further share at which it does fully.
const LOST: (f32, f32) = (0.5, 0.3);
/// As [`FALL`], for the sum of the steps around an estimated cell as evidence for an entirely clipped area.
const STEEP: (f32, f32) = (0.3, 0.3);
/// Radius (cells) over which [`State::follow_doubt`] looks, the mean confidence there from which it begins to and does
/// leave a cell alone, and the strength of a colour (logarithm) that is half exempt.
const DOUBT_REACH: usize = 20;
const DOUBTED: (f32, f32) = (0.5, 0.95);
const PALE_SPAN: f32 = 0.35;
/// Confidence up to which a cell is neutral, and from which it has the estimated colour.
const DOUBT: f32 = 0.1;
const SURE: f32 = 0.6;
/// Radius (cells) over which the estimated colours are averaged, and the difference (logarithm) of similar cells.
const SETTLE: usize = 7;
const SIMILAR: f32 = 0.16;
const SIMILAR_FULL: f32 = 0.45;
/// Share of an estimated cell as evidence for the next step.
const ESTIMATED: f32 = 0.3;

/// Share of the clip level from which a stored value counts as clipped, and what a repaired one must keep of it (less:
/// a defective pixel, not a light).
const CLIPPED: f32 = 0.999;
const REPAIRED: f32 = 0.85;
/// Fewest places that tell the response of the less sensitive cells.
const FEWEST_RESPONSES: usize = 200;
/// Parts of the image along each side in which that response is measured.
const TILES: usize = 6;
/// Fewest clipped cells of a photo that are worth a reconstruction.
const FEWEST: usize = 12;

/// Brightest layer (share of the clip level) at which the development starts to give way, and from which on the output
/// is the one made here.
const BRIGHT: (f32, f32) = (0.42, 0.55);
/// Step to a neighbouring cell (ratio) that makes a border of a clipped white one.
const BORDER: f32 = 0.35;
/// Brightness (white = 1) from which [`pale`] sets in and up to which it grows, and how far towards white it goes.
const PALE: (f32, f32) = (1.0, 2.5);
const PALER: f32 = 0.15;
/// Brightness over the clip level from which such a border belongs to a light and is developed here all the same.
const GLOW: f32 = 1.2;
/// Pink (logarithm) up to which a measured middle layer is raised, and from which on it stays.
const PINK: (f32, f32) = (0.15, 0.35);
/// The same for a clipped middle layer, whose estimate would have to be raised.
const RAISED: (f32, f32) = (0.2, 0.4);
/// Difference (logarithm) of the outer layers from which a colour begins to count as strong, and from which it does.
const STRONG: (f32, f32) = (0.3, 0.6);
/// Radius (cells) in which measured cells speak for the colour of a clipped one ([`Rescue::believable`]), and how many
/// it takes.
const WITNESS: usize = 5;
const WITNESSES: f32 = 8.0;
/// Share of the brightness above white that stays: enough to keep the shape of a light, little enough that the
/// highlight slider still reaches it.
const ABOVE: f32 = 0.8;
/// Brightness (share of white) from which a measured cell counts for [`Rescue::believable`], and the largest logarithm
/// of a colour ratio there.
const WITNESSED: f32 = 0.5;
const HUE: f32 = 4.0;
/// Share of the brightest channel below which a channel counts as that much: in strong colours one is near zero, and its
/// ratio would be mere noise.
const FAINT: f32 = 0.02;
/// Confidence from which an estimated cell counts like a measured one there.
const TRUSTED: f32 = 0.9;
/// Brightness of a cell against the area around it below which it is a thin dark structure, and the share of the clip
/// level from which the development already fades to white.
const THIN: f32 = 0.6;
const FADES: f32 = 0.7;
/// Excess (logarithm) over the measured colours around at which most of the development stays.
const CONTRADICTS: f32 = 0.3;
/// Difference (logarithm) of the two developments up to which a measured area stays with the old one, and from which
/// it is developed here.
const SAME: (f32, f32) = (0.08, 0.25);
/// End of the range of the development, the share of it at which the output is the one made here at the latest, and
/// how far beyond it lights reach.
const CEILING: f32 = 65535.0;
const ROOM: f32 = 0.8;
const OVER: f32 = 0.1;
/// Ratio of the brightness of neighbouring cells from which an edge begins, and from which it is a full one.
const EDGE: (f32, f32) = (1.5, 2.5);
/// Share of the brightness of the development below which a reconstructed pixel is not used.
const DARKER: f32 = 0.6;
/// Share of the brightness of a cell from which a neighbour counts in [`without_specks`].
const SPECK: f32 = 0.5;
/// Half width (cells) from which a bright area is no fine structure any more.
const WIDE: usize = 2;
/// Radius (cells) of [`softened`] and the share of the clip level from which a cell takes part.
const SOFT: usize = 4;
const SOFT_FROM: f32 = 0.5;
/// Radius of the mean that fine detail is measured against, and the limit of the factor (pixels, ratio).
const DETAIL_RADIUS: usize = 3;
const DETAIL_LIMIT: f32 = 1.5;
/// Width of the seam around the reconstructed cells over which the highlight sliders fade out (cells).
const SEAM: usize = 3;
/// Depth (cells) of [`domed`], the share of the clip level all layers of a gradual border reach, and the steepest rise
/// per cell (logarithm).
const DOME: usize = 8;
/// Share of that rise that goes on.
const GOES_ON: f32 = 0.7;
const GRADUAL: f32 = 0.3;
const STEEPEST: f32 = 0.1;
/// Share of gradual cells in the wider surroundings of a border from which on, and over which span, they count.
const FEW: (f32, f32) = (0.1, 0.15);
/// Rise per cell from which on a border counts as rising, and the share of the whole border of an area that has to rise:
/// a light glows on all sides, a wall beside a shadow or a leaf does not.
const RISES: f32 = 0.005;
const ALL_ROUND: (f32, f32) = (0.6, 0.85);
/// Tiles of the output ([`Rescue::tile`], width and height in pixels), the seam around each that its means and
/// comparisons look at (even), and the rows of tiles computed at a time.
const TILE: (usize, usize) = (512, 256);
const MARGIN: usize = 32;
const GROUP: usize = 4;
/// Pictures up to this many pixels are done in one go.
const PREVIEW: usize = 5_000_000;
/// Pixels of a tile one thread takes at a time.
const SHARED_OUT: usize = 2048;
/// Codes per full layer of the kept top layer.
const CODE: f32 = 16384.0;

/// The clipped values of the stored grid: marks per cell (bit = layer) and per pixel of the top layer. Taken before the
/// defect repair, which moves values.
pub(crate) struct Marks {
    cells: Vec<u8>,
    top: Vec<bool>,
    sparse: Option<Sparse>,
}

impl Marks {
    /// `clip`: level at which each layer clips, in the units of the grid. `None` without clipped values.
    pub(crate) fn of(r: &RawGrid, clip: [f32; 3]) -> Option<Marks> {
        if r.tw != 2 * r.gw || r.th != 2 * r.gh {
            return None;
        }
        let from = clip.map(|c| c * CLIPPED);
        let top: Vec<bool> = r.top.par_iter().map(|v| *v >= from[2]).collect();
        let cells: Vec<u8> = (0..r.gw * r.gh)
            .into_par_iter()
            .map(|i| {
                let p = &r.grid[i];
                u8::from(p[0] >= from[0]) * BOTTOM | u8::from(p[1] >= from[1]) * MIDDLE | u8::from(pixels(i, r.gw).iter().any(|j| top[*j])) * TOP
            })
            .collect();
        cells.par_iter().any(|m| *m != 0).then_some(Marks { cells, top, sparse: None })
    }

    /// Reads the less sensitive cells of `lattice` ([`Sparse`]) and gives them the marks of their neighbours.
    pub(crate) fn follow(&mut self, r: &RawGrid, lattice: &crate::quattro_hi::lattice::Lattice, clip: [f32; 3]) {
        let (gw, gh) = (r.gw, r.gh);
        let Some([x0, y0, dx, dy, nx, ny]) = lattice.card_cells(gw, gh).map(|c| c.map(|v| v as usize)) else { return };
        if nx < 3 || ny < 3 {
            return;
        }
        let near = |i: usize| [i - 1, i + 1, i - gw, i + gw];
        let inside: Vec<usize> = (0..nx * ny).map(|k| (x0 + k % nx * dx, y0 + k / nx * dy)).filter(|(x, y)| *x > 0 && *y > 0 && x + 1 < gw && y + 1 < gh).map(|(x, y)| y * gw + x).collect();
        // share of the light they measure, from flat places where nothing is clipped: of the whole image, and around
        // each tile (it varies by a few percent over the image)
        let samples: [Vec<(usize, f32)>; 2] = std::array::from_fn(|c| {
            inside
                .iter()
                .filter_map(|&i| {
                    let n = near(i).map(|j| r.grid[j][c]);
                    let (low, high) = (n.iter().copied().fold(f32::MAX, f32::min), n.iter().copied().fold(f32::MIN, f32::max));
                    let mean = n.iter().sum::<f32>() / 4.0;
                    (mean > 0.15 * clip[c] && high < clip[c] * CLIPPED && high - low < 0.06 * mean).then(|| (i, r.grid[i][c] / mean))
                })
                .collect()
        });
        let median = |mut v: Vec<f32>| {
            let half = v.len() / 2;
            *v.select_nth_unstable_by(half, f32::total_cmp).1
        };
        let enough = samples.iter().all(|v| v.len() >= FEWEST_RESPONSES);
        let whole = if enough { [0, 1].map(|c| median(samples[c].iter().map(|v| v.1).collect())) } else { [0.0; 2] };
        let response: Vec<[f32; 2]> = (0..TILES * TILES)
            .into_par_iter()
            .map(|t| {
                let (cx, cy) = ((t % TILES) as f32 + 0.5, (t / TILES) as f32 + 0.5);
                [0, 1].map(|c| {
                    let near: Vec<f32> = samples[c]
                        .iter()
                        .filter(|(i, _)| ((i % gw * TILES) as f32 / gw as f32 - cx).abs() < 1.0 && ((i / gw * TILES) as f32 / gh as f32 - cy).abs() < 1.0)
                        .map(|v| v.1)
                        .collect();
                    if near.is_empty() {
                        return whole[c];
                    }
                    let k = near.len() as f32 / (near.len() + FEWEST_RESPONSES / 4) as f32;
                    whole[c] + k * (median(near) - whole[c])
                })
            })
            .collect();
        for &i in &inside {
            let m = near(i).iter().fold(0, |m, j| m | self.cells[*j]);
            self.cells[i] = m;
            if self.cells[i] & TOP != 0 {
                for j in pixels(i, gw) {
                    self.top[j] = true;
                }
            }
        }
        if whole.iter().all(|v| (0.1..0.7).contains(v)) {
            let values = (0..nx * ny).map(|k| r.grid[(y0 + k / nx * dy) * gw + x0 + k % nx * dx]).map(|p| [p[0], p[1]]).collect();
            self.sparse = Some(Sparse { x0, y0, dx, dy, nx, ny, values, response });
        }
    }

    /// Drops the marks of values the defect repair replaced and of single cells; `false` when hardly any is left.
    fn settle(&mut self, r: &RawGrid, clip: [f32; 3]) -> bool {
        let (gw, gh) = (r.gw, r.gh);
        let from = clip.map(|c| c * REPAIRED);
        self.top.par_iter_mut().zip(&r.top).for_each(|(m, v)| *m &= *v >= from[2]);
        let top = &self.top;
        self.cells.par_iter_mut().enumerate().for_each(|(i, m)| {
            let p = &r.grid[i];
            *m &= u8::from(p[0] >= from[0]) * BOTTOM | u8::from(p[1] >= from[1]) * MIDDLE | u8::from(pixels(i, gw).iter().any(|j| top[*j])) * TOP;
        });
        let marks = &self.cells;
        let alone = |i: usize| {
            let (x, y) = (i % gw, i / gw);
            let block = (y.saturating_sub(1)..(y + 2).min(gh)).flat_map(|yy| (x.saturating_sub(1)..(x + 2).min(gw)).map(move |xx| yy * gw + xx));
            block.filter(|j| marks[*j] != 0).count() < 2
        };
        let single: Vec<usize> = (0..gw * gh).into_par_iter().filter(|i| marks[*i] != 0 && alone(*i)).collect();
        for i in single {
            self.cells[i] = 0;
            for j in pixels(i, gw) {
                self.top[j] = false;
            }
        }
        // a value that still measures while everything around it is clipped belongs to a less sensitive pixel (the
        // sensors have some for focusing)
        let holes: Vec<(usize, u8)> = (gw..gw * (gh - 1))
            .into_par_iter()
            .filter(|i| i % gw > 0 && i % gw < gw - 1)
            .filter_map(|i| {
                let m = [i - 1, i + 1, i - gw, i + gw].iter().fold(7, |m, j| m & self.cells[*j]) & !self.cells[i];
                (m != 0).then_some((i, m))
            })
            .collect();
        for (i, m) in holes {
            self.cells[i] |= m;
        }
        let tw = 2 * gw;
        let holes: Vec<usize> = (2 * tw..tw * (2 * gh - 2))
            .into_par_iter()
            .filter(|i| i % tw > 1 && i % tw < tw - 2 && !self.top[*i] && [i - 2, i + 2, i - 2 * tw, i + 2 * tw].iter().all(|j| self.top[*j]))
            .collect();
        for i in holes {
            self.top[i] = true;
            self.cells[i / tw / 2 * gw + i % tw / 2] |= TOP;
        }
        self.cells.par_iter().filter(|m| **m != 0).count() >= FEWEST
    }
}

/// The less sensitive cells of the dp Quattro: one in `dx × dy` cells measures the bottom and the middle layer with about
/// a quarter of the light, so it still tells their values where everything around it is clipped, almost two stops
/// further.
struct Sparse {
    x0: usize,
    y0: usize,
    dx: usize,
    dy: usize,
    nx: usize,
    ny: usize,
    /// stored values of bottom and middle
    values: Vec<[f32; 2]>,
    /// share of the light that arrives in them, in `TILES × TILES` parts of the image
    response: Vec<[f32; 2]>,
}

impl Sparse {
    /// Replaces the clipped values of bottom and middle in `layers` (`even`: stored value → their unit) and drops
    /// their marks. Relative to a layer that still measures in the cell, so its detail stays; without one
    /// the cell stays marked.
    fn fill(&self, layers: &mut [Px], marks: &mut [u8], gw: usize, gh: usize, clip: [f32; 3], even: [f32; 3]) {
        // the cells themselves: calmer from their neighbours where nothing is clipped, otherwise what they measure
        let points: Vec<(u8, [f32; 3])> = (0..self.nx * self.ny)
            .map(|k| {
                let i = (self.y0 + k / self.nx * self.dy) * gw + self.x0 + k % self.nx * self.dx;
                let place = |p: usize, n: usize| {
                    let t = ((p * TILES) as f32 / n as f32 - 0.5).clamp(0.0, (TILES - 1) as f32);
                    let a = (t as usize).min(TILES - 2);
                    (a, t - a as f32)
                };
                let ((a, tx), (b, ty)) = (place(i % gw, gw), place(i / gw, gh));
                let response = [0, 1].map(|c| {
                    let at = |a: usize, b: usize| self.response[b * TILES + a][c];
                    (1.0 - ty) * ((1.0 - tx) * at(a, b) + tx * at(a + 1, b)) + ty * ((1.0 - tx) * at(a, b + 1) + tx * at(a + 1, b + 1))
                });
                let limit = [0, 1].map(|c| clip[c] * CLIPPED / response[c] * even[c]);
                let mut v: [f32; 2] = std::array::from_fn(|c| self.values[k][c] / response[c] * even[c]);
                // clipped as well: at least this bright, colour unknown
                if (0..2).any(|c| self.values[k][c] >= clip[c] * CLIPPED) {
                    v = [v[0].max(v[1]).max(limit[0].min(limit[1])); 2];
                }
                (marks[i], [v[0], v[1], layers[i][2]].map(|v| v.max(1.0).ln()))
            })
            .collect();
        for (k, (m, v)) in points.iter().enumerate() {
            let i = (self.y0 + k / self.nx * self.dy) * gw + self.x0 + k % self.nx * self.dx;
            for c in 0..2 {
                layers[i][c] = if m >> c & 1 == 0 && i > 0 && i + 1 < layers.len() { 0.5 * (layers[i - 1][c] + layers[i + 1][c]) } else { v[c].exp() };
            }
        }
        layers.par_iter_mut().zip(marks.par_iter_mut()).enumerate().for_each(|(i, (p, m))| {
            let own = *m & (BOTTOM | MIDDLE);
            if own == 0 {
                return;
            }
            // a layer that still measures: without one the points are too far apart to tell the shape of a light
            let o = if *m & TOP == 0 { 2 } else if own == BOTTOM { 1 } else if own == MIDDLE { 0 } else { return };
            let (u, v) = ((i % gw) as f32 - self.x0 as f32, (i / gw) as f32 - self.y0 as f32);
            let (u, v) = (u / self.dx as f32, v / self.dy as f32);
            let (mut sum, mut total) = ([0f32; 2], 0f32);
            for b in (v.floor() as isize - 2).max(0)..(v.floor() as isize + 4).min(self.ny as isize) {
                for a in (u.floor() as isize - 1).max(0)..(u.floor() as isize + 3).min(self.nx as isize) {
                    let (pm, pv) = points[b as usize * self.nx + a as usize];
                    if pm >> o & 1 == 1 || pm & own == 0 {
                        continue;
                    }
                    let (du, dv) = ((u - a as f32) / 0.6, (v - b as f32) / 1.2);
                    let k = (-0.5 * (du * du + dv * dv)).exp();
                    for c in 0..2 {
                        sum[c] += k * (pv[c] - pv[o]);
                    }
                    total += k;
                }
            }
            if total < 0.02 {
                return;
            }
            let base = p[o].max(1.0).ln();
            let v = sum.map(|s| s / total + base);
            for c in (0..2).filter(|c| own >> c & 1 == 1) {
                p[c] = v[c].exp().max(clip[c] * even[c]);
            }
            *m &= !own;
        });
    }
}

/// The four pixels of the top layer over cell `i`.
fn pixels(i: usize, gw: usize) -> [usize; 4] {
    let p = 2 * (i / gw) * 2 * gw + 2 * (i % gw);
    [p, p + 1, p + 2 * gw, p + 2 * gw + 1]
}

/// A tile of the output with its seam: the development in it, its place in the image, its size.
struct Tile<'a> {
    rgb: &'a [f32],
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
    bin: usize,
}

/// What the reconstruction knows of a photo beside its stored values. The quick and the full preparation go through the
/// same three steps: marks, repair of the defects, reconstruction.
pub(crate) struct Source<'a> {
    pub(crate) on: bool,
    /// level at which each layer clips, in the units of the grid
    pub(crate) clip: [f32; 3],
    /// value of a full layer in the units of the grid
    pub(crate) unit: [f32; 3],
    /// highlight pixels of the dp Quattro, and whether their cells are calibrated
    pub(crate) lattice: Option<&'a crate::quattro_hi::lattice::Lattice>,
    pub(crate) calibrated: bool,
    /// layer values of grey per value of the top layer
    pub(crate) neutral: [f32; 3],
}

impl Source<'_> {
    /// The clipped values of the stored grid, before [`Self::repair`]. `None`: nothing clipped (or switched off).
    pub(crate) fn marks(&self, r: &RawGrid) -> Option<Marks> {
        let mut marks = Marks::of(r, self.clip).filter(|_| self.on)?;
        if let Some(l) = self.lattice {
            marks.follow(r, l, self.clip);
        }
        Some(marks)
    }

    /// Repairs the defects of `r` against the prepared layers (`grid`, `top`), then calibrates the highlight pixels
    /// (the outlier repair of the chain would take them for outliers).
    pub(crate) fn repair(&self, r: &mut RawGrid, grid: &[Px], top: &[f32]) {
        crate::quattro_grid::repair(r, grid, top);
        if let Some(l) = self.lattice.filter(|_| self.calibrated && r.tw == 2 * r.gw && r.th == 2 * r.gh) {
            crate::quattro_hi::lattice::calibrate_cells(&mut r.grid, &mut r.top, r.gw, r.gh, l);
        }
    }

    pub(crate) fn rescue(&self, r: &RawGrid, marks: Marks) -> Option<std::sync::Arc<Rescue>> {
        Rescue::new(r, marks, self.clip, self.unit, self.neutral).map(std::sync::Arc::new)
    }
}

/// The reconstructed layers of a photo.
pub struct Rescue {
    gw: usize,
    gh: usize,
    /// per cell: logarithm of bottom and middle over top, grey = 0
    colour: Vec<[f32; 2]>,
    /// top layer of the cells (grey = 1 at a full layer)
    level: Vec<f32>,
    /// top layer at full resolution, [`CODE`] codes per full layer
    top: Vec<u16>,
    /// cells with a clipped value
    clipped: Vec<bool>,
    /// clipped cells with a trustworthy colour
    sure: Vec<bool>,
    /// share of the development at borders between clipped white and something darker ([`borders`])
    border: Vec<u8>,
    /// layer values of grey, in shares of a full layer
    neutral: [f32; 3],
    /// clip level of the first layer that clips in grey light
    white: f32,
}

impl Rescue {
    /// Reconstructs the clipped values of the repaired grid `r`. `unit`: value of a full layer in the units of `r`;
    /// `neutral`: layer values of grey per value of the top layer. `None`: nothing to reconstruct.
    pub(crate) fn new(r: &RawGrid, mut marks: Marks, clip: [f32; 3], unit: [f32; 3], neutral: [f32; 3]) -> Option<Rescue> {
        if !marks.settle(r, clip) {
            return None;
        }
        let _running = crate::highlight_rebuild::Running::start();
        let (gw, gh) = (r.gw, r.gh);
        let mut clock = crate::quattro_hi::Clock::start();
        // counts in which grey has three equal values
        let even: [f32; 3] = std::array::from_fn(|c| 1.0 / (unit[c] * neutral[c]));
        let least: [f32; 3] = std::array::from_fn(|c| clip[c] * even[c]);
        let mut layers: Vec<Px> = r.grid.par_iter().map(|p| std::array::from_fn(|c| p[c] * even[c] * FULL)).collect();
        let clipped: Vec<bool> = marks.cells.par_iter().map(|m| *m != 0).collect();
        layers = (0..gw * gh).into_par_iter().map(|i| if marks.cells[i] == 7 { layers[i] } else { std::array::from_fn(|c| even_out(i, gw, gh, 1, |j| layers[j][c])) }).collect();
        let seen = marks.cells.clone();
        if let Some(s) = marks.sparse.take() {
            s.fill(&mut layers, &mut marks.cells, gw, gh, clip, even.map(|e| e * FULL));
        }
        clock.lap("clipped highlights: layers");
        let (mut cells, sure) = estimate(&layers, gw, gh, &marks.cells, Least::Even(least.map(|v| v * FULL)), Doubt::Neutral);
        clock.lap("clipped highlights: estimate");
        cells.par_iter_mut().zip(&seen).zip(&sure).filter(|((_, m), s)| **m != 0 && !**s).for_each(|((p, m), _)| p[1] *= between(p, *m));
        let inside = wide(&cells, gw, gh, least.map(|v| v * FULL));
        cells = without_specks(&cells, gw, gh, 0.6 * BRIGHT.0 * FULL * least.into_iter().fold(f32::MAX, f32::min));
        clock.lap("clipped highlights: specks");
        cells = softened(&cells, &seen, gw, gh, Least::Even(least.map(|v| v * FULL)));
        clock.lap("clipped highlights: softened");
        domed(&mut cells, &seen, gw, gh, least.map(|v| v * FULL));
        clock.lap("clipped highlights: domed");
        let level: Vec<f32> = cells.par_iter().map(|p| p[2] / FULL).collect();
        let gain: Vec<f32> = cells.par_iter().zip(&layers).map(|(p, q)| if p[2] == q[2] { 1.0 } else { p[2].max(1.0) / q[2].max(1.0) }).collect();
        let mut top = vec![0u16; 4 * gw * gh];
        let measured = |j: usize| even_out(j, 2 * gw, 2 * gh, 2, |j| r.top[j]);
        top.par_chunks_mut(2 * gw).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let j = y * 2 * gw + x;
                let v = if marks.top[j] {
                    let (near, _) = around(x, y, gw, gh);
                    near.iter().map(|(i, k)| k * level[*i]).sum::<f32>().max(least[2])
                } else {
                    // a cell turned neutral is brighter than measured
                    let (near, _) = around(x, y, gw, gh);
                    let gain = if near.iter().any(|(i, _)| gain[*i] != 1.0) { near.iter().map(|(i, k)| k * gain[*i]).sum::<f32>() } else { 1.0 };
                    measured(j) * even[2] * gain
                };
                *o = (v * CODE).round().clamp(0.0, 65535.0) as u16;
            }
        });
        clock.lap("clipped highlights: top layer");
        let mut border = borders(&cells, &clipped, &inside, gw, gh, least.map(|v| v * FULL));
        // fine measured structures away from clipped cells: the development draws them sharper and calmer
        let marks: Vec<f32> = clipped.par_iter().map(|c| f32::from(u8::from(*c))).collect();
        let near = crate::quattro::max_filter(&marks, gw, gh, WIDE);
        border.par_iter_mut().enumerate().filter(|(i, _)| near[*i] == 0.0 && !inside[*i] && (0..3).all(|c| cells[*i][c] < FADES * FULL * least[c])).for_each(|(_, b)| *b = 255);
        // thin dark structures before a clipped area (grass, twigs): their colour in the coarse layers is that of both
        let light: Vec<f32> = cells.par_iter().map(|p| p[0].max(p[1]).max(p[2])).collect();
        let around: Vec<f32> = crate::quattro::max_filter(&light, gw, gh, WIDE).into_iter().map(|v| 1.0 / v.max(1.0)).collect();
        let around = crate::quattro::max_filter(&around, gw, gh, WIDE);
        border.par_iter_mut().enumerate().filter(|(i, _)| near[*i] > 0.0 && light[*i] * around[*i] < THIN).for_each(|(_, b)| *b = 255);
        clock.lap("clipped highlights: borders");
        let colour = cells.par_iter().map(|p| [(p[0].max(1.0) / p[2].max(1.0)).ln(), (p[1].max(1.0) / p[2].max(1.0)).ln()]).collect();
        Some(Rescue { gw, gh, colour, level, top, clipped, sure, border, neutral, white: least.into_iter().fold(f32::MAX, f32::min) })
    }

    /// Memory held.
    pub(crate) fn bytes(&self) -> usize {
        self.colour.len() * 15 + self.top.len() * 2
    }

    /// The layers of pixel (x, y) in shares of a full layer, and how far it is developed here; `None`: not at all.
    fn pixel(&self, x: usize, y: usize, bright: (f32, f32)) -> Option<([f32; 3], f32, f32)> {
        let t = f32::from(self.top[y * 2 * self.gw + x]) / CODE;
        let own = self.colour[y / 2 * self.gw + x / 2];
        // dark even with the strongest colour of its cell
        if t * own[0].max(own[1]).max(0.0).exp() < 0.6 * bright.0 * self.white {
            return None;
        }
        let (near, _) = around(x, y, self.gw, self.gh);
        let (mut a, mut b, mut total) = (0f32, 0f32, 0f32);
        let (mut range, mut border, mut highest, mut lowest) = ([0f32; 2], 0f32, 1e-4f32, f32::MAX);
        let q = t.max(1e-4).ln();
        for (i, k) in near {
            border += k * f32::from(self.border[i]) / 255.0;
            highest = highest.max(self.level[i]);
            lowest = lowest.min(self.level[i]);
            let e = (self.level[i].max(1e-4).ln() - q) / 0.16;
            let k = (k + 1e-3) * ((-(e * e).min(10.0)).exp() + 1e-6);
            a += k * self.colour[i][0];
            b += k * self.colour[i][1];
            total += k;
            for (c, r) in range.iter_mut().enumerate() {
                *r = r.max(self.level[i] * self.colour[i][c].exp());
            }
        }
        // the coarse layers do not exceed what the cells around hold: the fine edge of the top layer would otherwise
        // carry the colour of a dark cell into a bright pixel. Without such an edge a pixel above its cells takes them
        // along, the top layer alone would make it purple
        let edge = if self.clipped[y / 2 * self.gw + x / 2] { 0.0 } else { ((highest / lowest.max(1e-4) - EDGE.0) / (EDGE.1 - EDGE.0)).clamp(0.0, 1.0) };
        range = range.map(|r| r * (1.0 + (1.0 - edge) * (t / highest - 1.0).max(0.0)));
        let v = [(t * (a / total).exp()).min(range[0]), (t * (b / total).exp()).min(range[1]), t];
        let most = v[0].max(v[1]).max(v[2]) / self.white;
        let s = ((most - bright.0) / (bright.1 - bright.0)).clamp(0.0, 1.0);
        let rise = ((most - PALE.0) / (PALE.1 - PALE.0)).clamp(0.0, 1.0);
        let shoulder = if most > 1.0 { (1.0 + ABOVE * (most - 1.0)) / most } else { 1.0 };
        let v = v.map(|c| c * shoulder);
        (s > 0.0).then(|| (std::array::from_fn(|c| v[c] * self.neutral[c]), rise, s * s * (3.0 - 2.0 * s) * (1.0 - border)))
    }

    /// Replaces the bright parts of the developed image `rgb` (`w × h`, every pixel the mean of `bin × bin`).
    /// `colour`: layers in shares of a full layer → values of `rgb`.
    pub(crate) fn apply(&self, rgb: &mut [f32], w: usize, h: usize, bin: usize, colour: impl Fn([f32; 3]) -> [f32; 3] + Sync) {
        if w * bin > 2 * self.gw || h * bin > 2 * self.gh || rgb.len() != w * h * 3 {
            return;
        }
        // a photo of high sensitivity reaches the end of the development's range long before the sensor's: there the
        // development has only a flat grey left, and lights far beyond are drawn together to stay within reach
        let grey = colour(self.neutral.map(|n| n * self.white))[1].max(1.0);
        let room = CEILING / grey;
        let bright = { let k = (ROOM * room / BRIGHT.1).min(1.0); (BRIGHT.0 * k, BRIGHT.1 * k) };
        let within = |v: [f32; 3]| {
            let most = v[0].max(v[1]).max(v[2]) / CEILING;
            if most <= 1.0 {
                return v;
            }
            // and pale, as light beyond the film's reach is
            let (white, k) = (1.0 + OVER * (1.0 - ((1.0 - most) / OVER).exp()), 1.0 / (most * most));
            v.map(|c| white * (CEILING * (1.0 - k) + k * c / most))
        };
        let shift = |(v, rise): ([f32; 3], f32)| within(pale(colour(v), rise));
        let columns = w.div_ceil(TILE.0);
        let done = |rgb: &mut [f32], tiles: Vec<Option<Vec<f32>>>, first: usize| {
            rgb.par_chunks_mut(3 * w * TILE.1).skip(first).zip(tiles.par_chunks(columns)).for_each(|(rows, tiles)| {
                for (x0, tile) in tiles.iter().enumerate().filter_map(|(i, t)| Some((i * TILE.0, t.as_ref()?))) {
                    let n = 3 * (w - x0).min(TILE.0);
                    rows.chunks_mut(3 * w).zip(tile.chunks(n)).for_each(|(o, v)| o[3 * x0..3 * x0 + n].copy_from_slice(v));
                }
            });
        };
        // a tile looks at the development around it: each group of rows is written once the next one is finished
        let rows = h.div_ceil(TILE.1);
        let mut waiting = None;
        // (groups only bound the memory; a preview is one)
        let group = if w * h <= PREVIEW { rows } else { GROUP };
        for first in (0..rows).step_by(group.max(1)) {
            let last = (first + group).min(rows);
            let shown: &[f32] = rgb;
            let tiles: Vec<_> = (first * columns..last * columns).into_par_iter().map(|i| self.tile(shown, w, h, bin, (i % columns * TILE.0, i / columns * TILE.1), bright, grey, &shift)).collect();
            if let Some((tiles, first)) = waiting.replace((tiles, first)) {
                done(rgb, tiles, first);
            }
        }
        if let Some((tiles, first)) = waiting {
            done(rgb, tiles, first);
        }
    }

    /// The tile of the image from pixel `at` on, developed here as far as its pixels are bright; `None`: unchanged.
    /// `shift`: layers and rise of a pixel → values of `rgb`; `grey`: white in these.
    #[allow(clippy::too_many_arguments)]
    fn tile(&self, rgb: &[f32], iw: usize, ih: usize, bin: usize, at: (usize, usize), bright: (f32, f32), grey: f32, shift: &(impl Fn(([f32; 3], f32)) -> [f32; 3] + Sync)) -> Option<Vec<f32>> {
        let (x0, y0) = (at.0.saturating_sub(MARGIN), at.1.saturating_sub(MARGIN));
        let end = ((at.0 + TILE.0).min(iw), (at.1 + TILE.1).min(ih));
        let (w, h) = ((end.0 + MARGIN).min(iw) - x0, (end.1 + MARGIN).min(ih) - y0);
        // developed here: colour and share; shares below 1 are filled up with the development
        // (a preview has few tiles: the pixels of each are shared out too, or the last one keeps everything waiting)
        let some = std::sync::atomic::AtomicBool::new(false);
        let mut own: Vec<[f32; 4]> = (0..w * h)
            .into_par_iter()
            .with_min_len(SHARED_OUT)
            .map(|i| {
                let (px, py) = (x0 + i % w, y0 + i / w);
                let (mut sum, mut share) = ([0f32; 3], 0f32);
                for y in py * bin..(py + 1) * bin {
                    for x in px * bin..(px + 1) * bin {
                        if let Some((v, rise, s)) = self.pixel(x, y, bright) {
                            sum.iter_mut().zip(shift((v, rise))).for_each(|(o, v)| *o += s * v);
                            share += s;
                        }
                    }
                }
                if share > 0.0 && (at.0..end.0).contains(&px) && (at.1..end.1).contains(&py) {
                    some.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                [sum[0], sum[1], sum[2], share].map(|v| v / (bin * bin) as f32)
            })
            .collect();
        if !some.into_inner() {
            return None;
        }
        let rgb: Vec<f32> = (y0..y0 + h).flat_map(|y| &rgb[3 * (y * iw + x0)..3 * (y * iw + x0 + w)]).copied().collect();
        let t = Tile { rgb: &rgb, x0, y0, w, h, bin };
        self.believable(&t, &mut own, WITNESSED * grey);
        self.measured(&t, &mut own);
        let luma = |p: &[f32]| (0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]).max(0.0);
        // fine detail: that of the development where nothing is clipped nearby
        let developed: Vec<f32> = rgb.chunks(3).map(luma).collect();
        let here: Vec<f32> = own.iter().zip(&developed).map(|(o, d)| luma(&o[..3]) + (1.0 - o[3]) * d).collect();
        let mean = |v: &[f32]| crate::quattro::serial::box_blur(v, w, h, DETAIL_RADIUS);
        let (dm, hm, cm) = (mean(&developed), mean(&here), mean(&self.clipped_in(&t)));
        let detail = |i: usize| {
            if own[i][3] <= 0.0 || here[i] <= 0.0 || dm[i] <= 0.0 {
                return 1.0;
            }
            let f = (developed[i] * hm[i] / (here[i] * dm[i])).clamp(1.0 / DETAIL_LIMIT, DETAIL_LIMIT);
            1.0 + (1.0 - 4.0 * cm[i]).max(0.0) * (f - 1.0)
        };
        let inner = (at.1 - y0..end.1 - y0).flat_map(|y| (at.0 - x0..end.0 - x0).map(move |x| y * w + x));
        Some(
            inner
                .flat_map(|i| {
                    let (p, o) = (&rgb[3 * i..3 * i + 3], &own[i]);
                    // light that comes back is never darker than the development, which stops at white: a defective pixel is
                    let use_it = o[3] > 0.0 && luma(o) >= DARKER * o[3] * developed[i];
                    let d = if use_it { detail(i) } else { 1.0 };
                    std::array::from_fn::<f32, 3, _>(|c| if use_it { (1.0 - o[3]) * p[c] + o[c] * d } else { p[c] })
                })
                .collect(),
        )
    }

    /// 1 for the pixels of the tile in a clipped cell.
    fn clipped_in(&self, t: &Tile) -> Vec<f32> {
        (0..t.w * t.h).map(|i| f32::from(u8::from(self.clipped[((t.y0 + i / t.w) * t.bin / 2) * self.gw + (t.x0 + i % t.w) * t.bin / 2]))).collect()
    }

    /// Limits the colour of the pixels `own` (colour × share, share) in and beside clipped cells to what the measured
    /// ones around show in the finished colours, or to less. A small error of an estimated layer becomes a bright
    /// yellow or pink there. Far inside an area nothing measured is near, and the estimate stays.
    fn believable(&self, t: &Tile, own: &mut [[f32; 4]], from: f32) {
        let Tile { rgb, w, h, bin, .. } = *t;
        // on the grid of the coarse layers
        let n = if bin == 1 { 2 } else { 1 };
        let (cw, ch) = (w.div_ceil(n), h.div_ceil(n));
        let cell = |i: usize| ((t.y0 + i / cw * n) * bin / 2).min(self.gh - 1) * self.gw + ((t.x0 + i % cw * n) * bin / 2).min(self.gw - 1);
        let marks: Vec<f32> = (0..cw * ch).map(|i| f32::from(u8::from(self.clipped[cell(i)]))).collect();
        let near = crate::quattro::serial::max_filter(&marks, cw, ch, 2);
        if near.iter().all(|v| *v == 0.0) {
            return;
        }
        let hue = |p: [f32; 3]| {
            let least = (p[0].max(p[1]).max(p[2]) * FAINT).max(1.0);
            [0, 2].map(|c| (p[c].max(least) / p[1].max(least)).ln().clamp(-HUE, HUE))
        };
        let shown: Vec<[f32; 2]> = (0..cw * ch)
            .into_par_iter()
            .with_min_len(SHARED_OUT)
            .map(|i| {
                let mut sum = [0f32; 3];
                for y in (i / cw * n..(i / cw + 1) * n).filter(|y| *y < h) {
                    for x in (i % cw * n..(i % cw + 1) * n).filter(|x| *x < w) {
                        let j = y * w + x;
                        (0..3).for_each(|c| sum[c] += (own[j][c] + (1.0 - own[j][3]) * rgb[3 * j + c]) / (n * n) as f32);
                    }
                }
                if marks[i] > 0.0 && !self.sure[cell(i)] || sum[0].max(sum[1]).max(sum[2]) < from { [f32::NAN; 2] } else { hue(sum) }
            })
            .collect();
        let limits: Vec<[f32; 4]> = (0..cw * ch)
            .into_par_iter()
            .with_min_len(SHARED_OUT)
            .map_init(|| [Vec::new(), Vec::new()], |found, i| {
                const FREE: [f32; 4] = [-HUE, HUE, -HUE, HUE];
                if near[i] == 0.0 {
                    return FREE;
                }
                let (x, y) = (i % cw, i / cw);
                found.iter_mut().for_each(Vec::clear);
                for yy in y.saturating_sub(WITNESS)..(y + WITNESS + 1).min(ch) {
                    for xx in x.saturating_sub(WITNESS)..(x + WITNESS + 1).min(cw) {
                        let q = shown[yy * cw + xx];
                        if !q[0].is_nan() {
                            found[0].push(q[0]);
                            found[1].push(q[1]);
                        }
                    }
                }
                let count = found[0].len();
                if count == 0 {
                    return FREE;
                }
                let doubt = (1.0 - count as f32 / WITNESSES).max(0.0) * HUE;
                let mut o = FREE;
                for (c, v) in found.iter_mut().enumerate() {
                    let low = *v.select_nth_unstable_by(count / 6, f32::total_cmp).1;
                    let high = *v.select_nth_unstable_by(count - 1 - count / 6, f32::total_cmp).1;
                    (o[2 * c], o[2 * c + 1]) = (low.min(0.0) - doubt, high.max(0.0) + doubt);
                }
                o
            })
            .collect();
        own.par_iter_mut().with_min_len(SHARED_OUT).enumerate().for_each(|(i, p)| {
            let (x, y) = (i % w, i / w);
            if p[3] <= 0.0 || near[y / n * cw + x / n] == 0.0 {
                return;
            }
            let l = if n == 1 {
                limits[i]
            } else {
                let (around, _) = around(x, y, cw, ch);
                std::array::from_fn(|c| around.iter().map(|(j, k)| k * limits[*j][c]).sum())
            };
            let q = [p[0], p[1], p[2]].map(|v| v / p[3]);
            let is = hue(q);
            let to = [is[0].clamp(l[0], l[1]), is[1].clamp(l[2], l[3])];
            if to == is {
                return;
            }
            // the more it contradicts, the more of the development stays instead
            let off = (to[0] - is[0]).abs().max((to[1] - is[1]).abs()) / CONTRADICTS;
            let share = p[3] * (-off * off).exp();
            let v = [to[0].exp(), 1.0, to[1].exp()];
            let k = q[0].max(q[1]).max(q[2]) / v[0].max(v[1]).max(v[2]) * share;
            *p = [v[0] * k, v[1] * k, v[2] * k, share];
        });
    }

    /// Takes back `own` (colour × share, share) away from clipped cells where the development still shows the same: it
    /// is calmer. Both are compared as means, so noise does not count as a difference.
    fn measured(&self, t: &Tile, own: &mut [[f32; 4]]) {
        let Tile { rgb, w, h, bin, .. } = *t;
        let radius = (2 * SEAM).div_ceil(bin);
        let marks = self.clipped_in(t);
        let near = crate::quattro::serial::box_blur(&crate::quattro::serial::max_filter(&marks, w, h, radius), w, h, radius);
        let mut off = vec![0f32; w * h];
        for c in 0..3 {
            let mean = |v: Vec<f32>| crate::quattro::serial::box_blur(&v, w, h, radius);
            let here = mean(own.iter().map(|p| p[c]).collect());
            let there = mean(own.iter().enumerate().map(|(i, p)| p[3] * rgb[3 * i + c]).collect());
            off.iter_mut().enumerate().for_each(|(i, o)| *o = o.max((here[i].max(1.0) / there[i].max(1.0)).ln().abs()));
        }
        own.iter_mut().enumerate().filter(|(_, p)| p[3] > 0.0).for_each(|(i, p)| {
            let k = ((off[i] - SAME.0) / (SAME.1 - SAME.0)).clamp(0.0, 1.0).max(near[i]);
            *p = p.map(|v| v * k);
        });
    }

    /// Weight of the reconstructed areas for the highlight sliders, for an image of `bin × bin` pixels each.
    pub(crate) fn weight(&self, w: usize, h: usize, bin: usize) -> crate::highlight_post::Weight {
        let mut cells: Vec<f32> = self.clipped.par_iter().map(|c| f32::from(u8::from(*c))).collect();
        cells = crate::quattro::box_blur(&crate::quattro::max_filter(&cells, self.gw, self.gh, SEAM), self.gw, self.gh, SEAM);
        let data = (0..w * h).into_par_iter().map(|i| cells[(i / w * bin / 2).min(self.gh - 1) * self.gw + (i % w * bin / 2).min(self.gw - 1)]).collect();
        crate::highlight_post::Weight::new(w, h, data)
    }
}

impl Rescue {
    /// Trust in the colour for [`crate::highlight_return`]: 1 where nothing was clipped or the colour is sure, 0 where it is
    /// a guess. For an image of `bin × bin` pixels each.
    pub(crate) fn trust(&self, w: usize, h: usize, bin: usize) -> Vec<f32> {
        let cell = |i: usize| (i / w * bin / 2).min(self.gh - 1) * self.gw + (i % w * bin / 2).min(self.gw - 1);
        (0..w * h).into_par_iter().map(|i| if self.clipped[cell(i)] && !self.sure[cell(i)] { 0.0 } else { 1.0 }).collect()
    }
}

/// `value(i)` of an image `w × h`, or the mean of its four neighbours at distance `d` where these agree and it lies
/// clearly below them (less sensitive pixels, whose defect repair leaves small steps).
fn even_out(i: usize, w: usize, h: usize, d: usize, value: impl Fn(usize) -> f32) -> f32 {
    let v = value(i);
    let (x, y) = (i % w, i / w);
    if x < d || y < d || x + d >= w || y + d >= h {
        return v;
    }
    let near = [value(i - d), value(i + d), value(i - d * w), value(i + d * w)];
    let (low, high) = (near.iter().copied().fold(f32::MAX, f32::min), near.iter().copied().fold(f32::MIN, f32::max));
    if high - low < 0.12 * high && v < 0.97 * low { near.iter().sum::<f32>() / 4.0 } else { v }
}

/// The colour a light beyond white has on film and to the eye: paler the brighter it is (`rise` 0 … 1). Straight towards
/// white, so that the hue stays; the highest of the three values does too.
fn pale(v: [f32; 3], rise: f32) -> [f32; 3] {
    let most = v[0].max(v[1]).max(v[2]);
    v.map(|c| c + PALER * rise * (most - c))
}

/// 0 for no colour, a half at a strength of `half`, towards 1 for strong ones.
fn distinct(strength: f32, half: f32) -> f32 {
    let q = (strength / half).powi(4);
    q / (1.0 + q)
}

/// 1 up to a step of `limit.0`, falling to 0 over a further `limit.1`.
fn gentle(step: f32, limit: (f32, f32)) -> f32 {
    1.0 - ((step - limit.0) / limit.1).clamp(0.0, 1.0)
}

/// Factor for the middle layer of a cell with clipped layers `mark`. Warm and cool light have it between the two others;
/// below that it makes pink, above that green, which hardly any bright light is but which small errors of the estimate
/// give. Pale colours go to the middle, strong ones (a red petal) only to the nearer of the others; measured values
/// move only when little is missing.
pub(crate) fn between(p: &Px, mark: u8) -> f32 {
    let [b, m, t] = p.map(|v| v.max(1.0).ln());
    let apart = (b - t).abs();
    let strong = ((apart - STRONG.0) / (STRONG.1 - STRONG.0)).clamp(0.0, 1.0);
    let (low, high) = ((b + t - strong * apart) / 2.0, b.max(t));
    let wrong = m.clamp(low, high) - m;
    let ramp = ((wrong.abs() - PINK.0) / (PINK.1 - PINK.0)).clamp(0.0, 1.0);
    let keep = if mark & MIDDLE != 0 && wrong > 0.0 { ((wrong - RAISED.0) / (RAISED.1 - RAISED.0)).clamp(0.0, 1.0) } else { ramp };
    ((1.0 - keep) * wrong).exp()
}

/// Cells in or beside a bright area that is no fine structure.
fn wide(cells: &[Px], w: usize, h: usize, least: [f32; 3]) -> Vec<bool> {
    let near = |i: usize, r: usize| {
        let (x, y) = (i % w, i / w);
        (y.saturating_sub(r)..(y + r + 1).min(h)).flat_map(move |yy| (x.saturating_sub(r)..(x + r + 1).min(w)).map(move |xx| yy * w + xx))
    };
    let bright: Vec<bool> = cells.par_iter().map(|p| (0..3).all(|c| p[c] >= BORDER * least[c])).collect();
    let core: Vec<bool> = (0..w * h).into_par_iter().map(|i| bright[i] && near(i, WIDE).all(|j| bright[j])).collect();
    (0..w * h).into_par_iter().map(|i| bright[i] && near(i, WIDE + 2).any(|j| core[j])).collect()
}

/// The cells brighter than `from` with a colour that neighbours of similar brightness have too: tiny glints give the
/// estimate little to go by, some pixels of the sensors measure less than others, and a single cell of another colour
/// shows as a green or purple dot.
pub(crate) fn without_specks(cells: &[Px], w: usize, h: usize, from: f32) -> Vec<Px> {
    let most = |p: &Px| p[0].max(p[1]).max(p[2]).max(1.0);
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let own = cells[i];
            if most(&own) < from {
                return own;
            }
            let (x, y) = (i % w, i / w);
            let (mut near, mut n) = ([[0f32; 2]; 8], 0);
            for yy in y.saturating_sub(1)..(y + 2).min(h) {
                for xx in x.saturating_sub(1)..(x + 2).min(w) {
                    let p = &cells[yy * w + xx];
                    if (xx, yy) != (x, y) && most(p) > SPECK * most(&own) {
                        near[n] = [(p[0].max(1.0) / p[1].max(1.0)).ln(), (p[2].max(1.0) / p[1].max(1.0)).ln()];
                        n += 1;
                    }
                }
            }
            if n < 4 {
                return own;
            }
            let mut to = [0f32; 2];
            for (c, o) in to.iter_mut().enumerate() {
                let mut v: [f32; 8] = std::array::from_fn(|k| if k < n { near[k][c] } else { f32::MAX });
                v.sort_unstable_by(f32::total_cmp);
                *o = (own[2 * c].max(1.0) / own[1].max(1.0)).ln().clamp(v[1], v[n - 2]);
            }
            let p = [own[1].max(1.0) * to[0].exp(), own[1].max(1.0), own[1].max(1.0) * to[1].exp()];
            let k = most(&own) / most(&p);
            p.map(|v| v * k)
        })
        .collect()
}

/// The cells with a soft change of colour at the borders of entirely clipped areas: their colour is known on one side
/// only, and a step there would draw a line around every light. Brightness stays. Only
/// neighbours whose lowest layer comes near its clip level count: the glow of the light, not another surface beside it.
pub(crate) fn softened(cells: &[Px], marks: &[u8], w: usize, h: usize, least: Least<'_>) -> Vec<Px> {
    let full = |i: usize| marks[i] == BOTTOM | MIDDLE | TOP;
    let share = |i: usize| {
        let l = least.at(i);
        (0..3).map(|c| cells[i][c] / l[c]).fold(f32::MAX, f32::min)
    };
    let edge: Vec<bool> = (0..w * h)
        .into_par_iter()
        .map(|i| full(i) && (i % w > 0 && !full(i - 1) || i % w + 1 < w && !full(i + 1) || i >= w && !full(i - w) || i + w < w * h && !full(i + w)))
        .collect();
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let own = share(i);
            if own < SOFT_FROM {
                return cells[i];
            }
            let block = |r: usize| (y.saturating_sub(r)..(y + r + 1).min(h)).flat_map(move |yy| (x.saturating_sub(r)..(x + r + 1).min(w)).map(move |xx| (yy * w + xx, (xx as f32 - x as f32).powi(2) + (yy as f32 - y as f32).powi(2))));
            let Some(near) = block(SOFT).filter(|(j, _)| edge[*j]).map(|(_, d)| d.sqrt()).reduce(f32::min) else { return cells[i] };
            let amount = (1.0 - near / (SOFT + 1) as f32).clamp(0.0, 1.0);
            let (mut sum, mut total) = ([0f32; 3], 0f32);
            for (j, d) in block(SOFT) {
                let k = ((share(j) - SOFT_FROM) / (1.0 - SOFT_FROM)).clamp(0.0, 1.0) * (-d / (SOFT * SOFT) as f32 * 1.5).exp();
                if k <= 0.0 {
                    continue;
                }
                let q = cells[j].map(|v| v.max(1.0).ln());
                let most = q[0].max(q[1]).max(q[2]);
                sum.iter_mut().zip(q).for_each(|(s, v)| *s += k * (v - most));
                total += k;
            }
            if total <= 0.0 {
                return cells[i];
            }
            let q = cells[i].map(|v| v.max(1.0).ln());
            let most = q[0].max(q[1]).max(q[2]);
            let peak = sum[0].max(sum[1]).max(sum[2]) / total;
            std::array::from_fn(|c| (most + (1.0 - amount) * (q[c] - most) + amount * (sum[c] / total - peak)).exp())
        })
        .collect()
}

/// Lets the brightness of entirely clipped areas go on rising from their border as it rises towards it, over the first
/// [`DOME`] cells: their estimate is an even level, and beside a border that still rises that would be a ring. Only a
/// gradual border tells anything, an edge between two surfaces does not. That holds for the glow of a light, which rises
/// from far away and on all sides; beside the blurred edge of a window or a shadow a wall would get bright seams.
fn domed(cells: &mut [Px], marks: &[u8], w: usize, h: usize, least: [f32; 3]) {
    let mean = |v: &[f32], r: usize| crate::quattro::box_blur(v, w, h, r);
    let full: Vec<f32> = marks.par_iter().map(|m| f32::from(u8::from(*m == BOTTOM | MIDDLE | TOP))).collect();
    let gradual: Vec<f32> = cells.par_iter().zip(&full).map(|(p, f)| if *f == 0.0 && (0..3).all(|c| p[c] > GRADUAL * least[c]) { 1.0 } else { 0.0 }).collect();
    let light: Vec<f32> = cells.par_iter().zip(&gradual).map(|(p, g)| g * p[0].max(p[1]).max(p[2]).max(1.0).ln()).collect();
    // rise per cell at the border: the cells close to it against those a little further out
    let (g1, l1, g2, l2, f1) = (mean(&gradual, 1), mean(&light, 1), mean(&gradual, 4), mean(&light, 4), mean(&full, 1));
    let (g3, l3) = (mean(&gradual, 9), mean(&light, 9));
    let rise: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            if gradual[i] == 0.0 || f1[i] == 0.0 {
                return 0.0;
            }
            let (close, wider) = ((l1[i] / g1[i] - l2[i] / g2[i]) / 2.0, (l2[i] / g2[i] - l3[i] / g3[i]) / 2.5);
            close.min(wider * ((g3[i] - FEW.0) / FEW.1).clamp(0.0, 1.0)).clamp(0.0, STEEPEST)
        })
        .collect();
    let glows = glowing(&full, &rise, w, h);
    let edge: Vec<f32> = (0..w * h).into_par_iter().map(|i| if full[i] == 0.0 && f1[i] > 0.0 { 1.0 } else { 0.0 }).collect();
    // the nearest border counts most, but the middle of a wide area hears of all of them
    let (cw, ch) = (w.div_ceil(DOME), h.div_ceil(DOME));
    let wide = |v: &[f32]| {
        let mut near: Vec<f32> = (0..cw * ch).into_par_iter().map(|i| (i / cw * DOME..((i / cw + 1) * DOME).min(h)).map(|y| v[y * w + i % cw * DOME..y * w + ((i % cw + 1) * DOME).min(w)].iter().sum::<f32>()).sum()).collect();
        let (mut sum, mut radius, mut share) = (vec![0f32; cw * ch], 1, 1f32);
        while radius < cw.max(ch) {
            let mean = |v: &[f32]| crate::quattro::box_blur(v, cw, ch, radius);
            near = mean(&mean(&near));
            sum.iter_mut().zip(&near).for_each(|(s, v)| *s += share * v);
            (radius, share) = (3 * radius, 0.1 * share);
        }
        (0..w * h)
            .into_par_iter()
            .map(|i| {
                let place = |p: usize, n: usize| {
                    let t = ((p as f32 + 0.5) / DOME as f32 - 0.5).clamp(0.0, (n - 1) as f32);
                    (t as usize, (t as usize + 1).min(n - 1), t.fract())
                };
                let ((x0, x1, tx), (y0, y1, ty)) = (place(i % w, cw), place(i / w, ch));
                let row = |y: usize| (1.0 - tx) * sum[y * cw + x0] + tx * sum[y * cw + x1];
                (1.0 - ty) * row(y0) + ty * row(y1)
            })
            .collect::<Vec<f32>>()
    };
    let (rise, edge) = (wide(&rise), wide(&edge));
    let soft = |v: &[f32]| mean(&mean(&mean(v, DOME / 2), DOME / 2), DOME / 2);
    let (inside, glows) = (soft(&full), soft(&glows));
    cells.par_iter_mut().enumerate().filter(|(i, _)| inside[*i] > 0.5 && edge[*i] > 0.0).for_each(|(i, p)| {
        let k = (GOES_ON * DOME as f32 * rise[i] / edge[i] * ((inside[i] - 0.5) * 2.0).clamp(0.0, 1.0) * glows[i] / inside[i]).exp();
        *p = p.map(|v| v * k);
    });
}

/// How far each entirely clipped cell belongs to an area whose border rises towards it all round (0..=1).
fn glowing(full: &[f32], rise: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mask: Vec<bool> = full.par_iter().map(|f| *f > 0.0).collect();
    let mut out = vec![0f32; w * h];
    for area in crate::highlight_rebuild::components(&mask, w, h) {
        let (mut rising, mut border) = (0u32, 0u32);
        for &p in &area.pixels {
            let (x, y) = (p % w, p / w);
            // the edge of the photo is a border that tells nothing
            for i in [(x > 0).then(|| p - 1), (x + 1 < w).then(|| p + 1), (y > 0).then(|| p - w), (y + 1 < h).then(|| p + w)] {
                border += u32::from(i.is_none_or(|i| !mask[i]));
                rising += u32::from(i.is_some_and(|i| !mask[i] && rise[i] > RISES));
            }
        }
        let share = rising as f32 / border.max(1) as f32;
        let glows = ((share - ALL_ROUND.0) / (ALL_ROUND.1 - ALL_ROUND.0)).clamp(0.0, 1.0);
        area.pixels.iter().for_each(|i| out[*i] = glows);
    }
    out
}

/// Where a clipped white cell meets something much darker within one cell, the colour of the coarse layers belongs to
/// both; the development draws such borders better. Share per cell (255 = all of it).
fn borders(cells: &[Px], clipped: &[bool], inside: &[bool], w: usize, h: usize, least: [f32; 3]) -> Vec<u8> {
    let most = |p: &Px| p[0].max(p[1]).max(p[2]).max(1.0);
    // lights and surfaces have a soft rim of their own; only fine structures (stripes, writing) need the development
    let found: Vec<bool> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let p = &cells[i];
            if !clipped[i] || inside[i] || p[0].min(p[1]).min(p[2]) < 0.93 * most(p) {
                return false;
            }
            let (x, y) = (i % w, i / w);
            let limit = GLOW * least[0].max(least[1]).max(least[2]);
            if (y.saturating_sub(3)..(y + 4).min(h)).any(|yy| cells[yy * w + x.saturating_sub(3)..yy * w + (x + 4).min(w)].iter().any(|p| most(p) > limit)) {
                return false;
            }
            (y.saturating_sub(1)..(y + 2).min(h)).any(|yy| (x.saturating_sub(1)..(x + 2).min(w)).any(|xx| (0..3).any(|c| cells[yy * w + xx][c] < BORDER * p[c].min(least[c]))))
        })
        .collect();
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let near = |d: usize| (y.saturating_sub(d)..(y + d + 1).min(h)).any(|yy| found[yy * w + x.saturating_sub(d)..yy * w + (x + d + 1).min(w)].iter().any(|v| *v));
            if near(1) { 255 } else if near(2) { 128 } else { 0 }
        })
        .collect()
}

/// The four cells around pixel (x, y) of the top layer with their bilinear shares, and the nearest of them.
fn around(x: usize, y: usize, gw: usize, gh: usize) -> ([(usize, f32); 4], usize) {
    let place = |p: usize, n: usize| {
        let g = ((p as f32 + 0.5) * 0.5 - 0.5).max(0.0);
        let i = (g as usize).min(n - 1);
        (i, (i + 1).min(n - 1), g - i as f32)
    };
    let ((x0, x1, tx), (y0, y1, ty)) = (place(x, gw), place(y, gh));
    ([(y0 * gw + x0, (1.0 - ty) * (1.0 - tx)), (y0 * gw + x1, (1.0 - ty) * tx), (y1 * gw + x0, ty * (1.0 - tx)), (y1 * gw + x1, ty * tx)], y / 2 * gw + x / 2)
}

/// Last measured value of each layer: the same for every cell, or one per cell (where a gain that varies over the image
/// has moved the clip levels).
#[derive(Clone, Copy)]
pub(crate) enum Least<'a> {
    Even([f32; 3]),
    Each(&'a [[f32; 3]]),
}

impl Least<'_> {
    #[inline]
    pub(crate) fn at(&self, i: usize) -> [f32; 3] {
        match self {
            Least::Even(l) => *l,
            Least::Each(l) => l[i],
        }
    }
}

/// What a cell with one or two clipped layers becomes where the evidence is too weak for a colour.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Doubt {
    /// neutral at the level of its highest layer
    Neutral,
    /// the least colourful one that agrees with what it measures: the clipped layers at the level of the highest
    /// measured one, or at the end of their range where that lies above; stronger where the hue around it fits
    Measured,
}

/// Estimates the cells marked in `marks`; `least`: last measured value of each layer. The others stay as they are. Second
/// result: the clipped cells with a trustworthy colour.
pub(crate) fn estimate(layers: &[Px], w: usize, h: usize, marks: &[u8], least: Least<'_>, doubt: Doubt) -> (Vec<Px>, Vec<bool>) {
    if w < 8 || h < 8 {
        return (layers.to_vec(), vec![false; w * h]);
    }
    let ln = crate::highlight_spread::ln;
    // logarithms, and one level of the middle layer that brightness is told relative to
    let each: Vec<[f32; 3]> = if let Least::Each(l) = least { l.par_iter().map(|l| l.map(ln)).collect() } else { Vec::new() };
    let least = match least {
        Least::Even(l) => Least::Even(l.map(ln)),
        Least::Each(_) => Least::Each(&each),
    };
    let middle = least.at(h / 2 * w + w / 2)[1];
    let grid = |layers: &[Px]| {
        let frame = Frame { data: layers.as_flattened(), stride: 3 * w, offset: 0, width: w, height: h, scale: 1 };
        let (gw, gh) = (w.div_ceil(CELL), h.div_ceil(CELL));
        let full: Vec<bool> = (0..gw * gh)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % gw * CELL, i / gw * CELL);
                (y..(y + CELL).min(h)).all(|y| marks[y * w + x..y * w + (x + CELL).min(w)].iter().all(|m| *m == BOTTOM | MIDDLE | TOP))
            })
            .collect();
        Cells::with(&frame, |mean, a, b| {
            if full[a] || full[b] {
                let e = (0..3).map(|c| (mean[a][c] - mean[b][c]).abs()).fold(0.0, f32::max) / EDGE_FULL;
                (-(e * e).min(EDGE_FULL_MAX)).exp()
            } else {
                passes(mean[a], mean[b])
            }
        })
    };
    let mut clock = crate::quattro_hi::Clock::start();
    let logs = layers.par_iter().map(|p| p.map(ln)).collect();
    let mut state = State { w, h, marks, least, middle, doubt, logs, measured: layers, layers: layers.to_vec(), seen: false, sure: vec![0.0; w * h], share: marks.par_iter().map(|m| f32::from(u8::from(*m == 0))).collect() };
    let mut cells = grid(&state.layers);
    let mut field = spread(state.collect(&cells, |s, x, y| s.bright(x, y)), &cells);
    state.step(1, &cells, &field);
    clock.lap("estimate: one layer clipped");
    // from here on with the estimated layers of the cells that are sure
    let known: Vec<Px> = (0..w * h).into_par_iter().map(|i| if marks[i].count_ones() == 1 && state.share[i] > 0.0 { state.layers[i] } else { layers[i] }).collect();
    cells = grid(&known);
    drop(known);
    field = spread(state.collect(&cells, |s, x, y| s.bright(x, y)), &cells);
    state.step(2, &cells, &field);
    state.follow_doubt();
    clock.lap("estimate: two layers clipped");
    // a border counts by what the layers measure there: an estimated layer is as good as clipped
    state.seen = true;
    let known: Vec<Px> = state
        .layers
        .par_iter()
        .enumerate()
        .map(|(i, p)| {
            let l = least.at(i);
            std::array::from_fn(|c| p[c].min(l[c].exp()))
        })
        .collect();
    cells = grid(&known);
    drop(known);
    field = spread(state.collect(&cells, |s, x, y| s.rising(x, y)), &cells);
    state.step(3, &cells, &field);
    clock.lap("estimate: all layers clipped");
    let sure = state.sure.par_iter().map(|s| *s > TRUSTED).collect();
    let settled = state.settled();
    clock.lap("estimate: settled");
    (settled, sure)
}

/// The layers during the estimate. Evidence: weight, x, y, brightness, x², y².
struct State<'a> {
    w: usize,
    h: usize,
    marks: &'a [u8],
    /// last measured value of each layer (logarithm)
    least: Least<'a>,
    /// level the brightness of the evidence is kept relative to (logarithm)
    middle: f32,
    doubt: Doubt,
    /// the cells as measured: only they show a steep border, since an estimate beside it may have closed the step
    measured: &'a [Px],
    layers: Vec<Px>,
    /// their logarithms, which every step reads many times
    logs: Vec<[f32; 3]>,
    /// the values compared with a grid of cells end at `least`
    seen: bool,
    /// share of a cell as evidence: 1 measured, less estimated, 0 not yet known
    share: Vec<f32>,
    /// confidence of the estimated colour of a cell with one or two clipped layers
    sure: Vec<f32>,
}

/// The estimate of a cell: layers (logarithm), the layers it has without evidence, share of the colour, share as
/// evidence for the next step.
struct Estimate {
    colour: [f32; 3],
    high: [f32; 3],
    sure: f32,
    share: f32,
}

impl State<'_> {
    fn logs(&self, x: usize, y: usize) -> [f32; 3] {
        self.logs[y * self.w + x]
    }

    fn measured(&self, x: usize, y: usize) -> [f32; 3] {
        self.measured[y * self.w + x].map(crate::highlight_spread::ln)
    }

    fn flat(steps: f32) -> f32 {
        1.0 / (1.0 + (steps / FLAT).powi(4))
    }

    /// Steps 1 and 2: weight of a cell by its brightness, on flat places.
    fn bright(&self, x: usize, y: usize) -> f32 {
        let q = self.logs(x, y);
        let least = self.least.at(y * self.w + x);
        let floor = (least[0] + least[1] + least[2]) / 3.0 + DARK.ln();
        if q.iter().any(|v| *v < floor) {
            return 0.0;
        }
        let step = |x: usize, y: usize| {
            let v = self.logs(x, y);
            (0..3).map(|c| (v[c] - q[c]).abs()).fold(0.0, f32::max)
        };
        let steps = step(x - 2, y) + step(x + 2, y) + step(x, y - 2) + step(x, y + 2);
        let below = (0..3).map(|c| q[c] - least[c]).fold(f32::MIN, f32::max).min(0.0);
        self.share[y * self.w + x] * (BRIGHT_POWER * below).exp() * Self::flat(steps)
    }

    /// Share of the cells around (x, y) with the same layers clipped: small on a border, large within a coloured area.
    fn alike(&self, x: usize, y: usize) -> f32 {
        let m = self.marks[y * self.w + x];
        let (x0, x1, y0, y1) = (x.saturating_sub(2), (x + 3).min(self.w), y.saturating_sub(2), (y + 3).min(self.h));
        let n: usize = (y0..y1).map(|y| self.marks[y * self.w + x0..y * self.w + x1].iter().filter(|v| **v == m).count()).sum();
        n as f32 / ((x1 - x0) * (y1 - y0)) as f32
    }

    /// How far the cells beside (x, y), where only layer `c0` still measures, do not contradict the colour `o` expected
    /// for it: beside a bright blue light they measure blue as well, beside white letters on blue the pale mixture.
    fn same_beside(&self, x: usize, y: usize, c0: usize, o: &[f32; 3]) -> f32 {
        let mut same = 1f32;
        for yy in y.saturating_sub(2)..(y + 3).min(self.h) {
            for xx in x.saturating_sub(2)..(x + 3).min(self.w) {
                let i = yy * self.w + xx;
                let (mark, least) = (self.marks[i], self.least.at(i));
                if mark >> c0 & 1 == 1 {
                    continue;
                }
                let v = self.measured(xx, yy);
                if (0..3).any(|c| v[c] < least[c] - BESIDE) {
                    continue;
                }
                for c in (0..3).filter(|c| *c != c0 && mark >> c & 1 == 0) {
                    let (wanted, seen) = (o[c] - o[c0], v[c] - v[c0]);
                    if wanted > CONFIRMS {
                        same = same.min(gentle(1.0 - seen / wanted, LOST));
                    }
                }
            }
        }
        same
    }

    /// Step 3: only cells whose *lowest* layer is near its clip level and gets there gradually tell the colour of an
    /// entirely clipped area.
    fn rising(&self, x: usize, y: usize) -> f32 {
        let i = y * self.w + x;
        if self.marks[i] == BOTTOM | MIDDLE | TOP {
            return 0.0;
        }
        let under = |x: usize, y: usize| {
            let (v, least) = (self.measured(x, y), self.least.at(y * self.w + x));
            [0, 1, 2].map(|c| (v[c] - least[c]).min(0.0))
        };
        let q = under(x, y);
        let lowest = q[0].min(q[1]).min(q[2]);
        if lowest < -1.2 {
            return 0.0;
        }
        let step = |x: usize, y: usize| {
            let v = under(x, y);
            (0..3).map(|c| (v[c] - q[c]).abs()).fold(0.0, f32::max)
        };
        let steps = step(x - 2, y) + step(x + 2, y) + step(x, y - 2) + step(x, y + 2);
        // an estimated cell counts by its confidence, and not at all at a steep border: a single such cell would colour
        // and brighten the whole area
        let sure = if self.marks[i] == 0 { 1.0 } else { (self.share[i] / ESTIMATED).min(1.0) * gentle(steps, STEEP) };
        sure * (RISE_POWER * lowest).exp() * Self::flat(steps)
    }

    fn collect(&self, cells: &Cells, weight: impl Fn(&Self, usize, usize) -> f32 + Sync) -> Sums<6> {
        let mut out = vec![[0f32; 6]; cells.width * cells.height];
        out.par_chunks_mut(cells.width).enumerate().for_each(|(cy, row)| {
            for y in (cy * CELL).max(2)..((cy + 1) * CELL).min(self.h - 2) {
                for x in 2..self.w - 2 {
                    if self.share[y * self.w + x] <= 0.0 {
                        continue;
                    }
                    let q = self.logs(x, y);
                    let least = self.least.at(y * self.w + x);
                    let k = weight(self, x, y) * passes(if self.seen { [0, 1, 2].map(|c| q[c].min(least[c])) } else { q }, cells.mean[cy * cells.width + x / CELL]) / (CELL * CELL) as f32;
                    if k <= 0.0 {
                        continue;
                    }
                    let (a, b, l) = (q[1] - q[0], q[2] - q[1], (q[0] + q[1] + q[2]) / 3.0 - self.middle);
                    row[x / CELL].iter_mut().zip([k, k * a, k * b, k * l, k * a * a, k * b * b]).for_each(|(o, v)| *o += v);
                }
            }
        });
        out
    }

    /// Estimates the cells with `count` clipped layers.
    fn step(&mut self, count: u32, cells: &Cells, field: &Sums<6>) {
        let s = &*self;
        let done: Vec<(usize, Estimate)> =
            (0..s.w * s.h).into_par_iter().filter(|i| s.marks[*i].count_ones() == count).map(|i| (i, s.cell(i, count, cells, field))).collect();
        // where the confidence changes at once, the colour would end in a line across an even surface
        let mut sure = vec![0f32; s.w * s.h];
        let mut some = sure.clone();
        for (i, e) in &done {
            (sure[*i], some[*i]) = (e.sure, 1.0);
        }
        let [sure, some] = [sure, some].map(|v| crate::quattro::box_blur(&crate::quattro::box_blur(&v, s.w, s.h, SOFT), s.w, s.h, SOFT));
        for (i, e) in done {
            let k = sure[i] / some[i].max(1e-6);
            self.layers[i] = std::array::from_fn(|c| (e.high[c] + k * (e.colour[c] - e.high[c])).exp());
            self.logs[i] = self.layers[i].map(crate::highlight_spread::ln);
            self.share[i] = e.share;
            self.sure[i] = if count < 3 { k } else { 0.0 };
        }
    }

    /// Pale colours beside or in an area with two clipped layers whose colour is mostly unknown (and therefore neutral)
    /// become neutral as well: a known rim around an unknown middle would be a coloured blotch on an even surface.
    fn follow_doubt(&mut self) {
        let (w, h) = (self.w, self.h);
        let mean = |v: Vec<f32>| crate::quattro::box_blur(&crate::quattro::box_blur(&v, w, h, DOUBT_REACH), w, h, DOUBT_REACH);
        let two = |i: usize| self.marks[i].count_ones() == 2;
        let part = |of: &(dyn Fn(usize) -> f32 + Sync)| mean((0..w * h).into_par_iter().map(of).collect());
        let known = part(&|i| if two(i) { self.sure[i] } else { 0.0 });
        let area = part(&|i| f32::from(u8::from(two(i))));
        let clipped = part(&|i| f32::from(u8::from((1..3).contains(&self.marks[i].count_ones()))));
        let least = self.least;
        let marks = self.marks;
        self.layers.par_iter_mut().zip(&mut self.logs).zip(&mut self.share).zip(&mut self.sure).enumerate().for_each(|(i, (((p, q), share), sure))| {
            if !(1..3).contains(&marks[i].count_ones()) || area[i] <= 0.0 {
                return;
            }
            let ramp = ((known[i] / area[i] - DOUBTED.0) / (DOUBTED.1 - DOUBTED.0)).clamp(0.0, 1.0);
            let doubt = (1.0 - ramp) * (3.0 * area[i] / clipped[i]).min(1.0);
            let span = q[0].max(q[1]).max(q[2]) - q[0].min(q[1]).min(q[2]);
            let k = 1.0 - doubt * (1.0 - distinct(span, PALE_SPAN));
            if k >= 1.0 {
                return;
            }
            // neutral at the brightest known level, as where nothing is known
            let least = least.at(i);
            let high = (0..3).map(|c| if marks[i] >> c & 1 == 1 { least[c] } else { q[c] }).fold(f32::MIN, f32::max);
            *p = q.map(|v| (high + k * (v - high)).exp());
            *q = p.map(crate::highlight_spread::ln);
            *share *= k;
            *sure *= k;
        });
    }

    fn cell(&self, i: usize, count: u32, cells: &Cells, field: &Sums<6>) -> Estimate {
        let (x, y) = (i % self.w, i / self.w);
        let (m, q, least) = (self.marks[i], self.logs(x, y), self.least.at(i));
        let clipped = |c: usize| m >> c & 1 == 1;
        let s = blend(field, &cells.around(x, y, q));
        let t = s[0].max(1e-30);
        let (a, b, light) = (s[1] / t, s[2] / t, s[3] / t + self.middle);
        let scatter = (s[4] / t - a * a).max(0.0) + (s[5] / t - b * b).max(0.0);
        let v = self.calm(x, y);
        // brightest known level
        let high = (0..3).map(|c| if clipped(c) { least[c] } else { v[c] }).fold(f32::MIN, f32::max);
        let far = within(high - light - 0.1, REACH);
        let agree = 1.0 / (1.0 + (scatter / match (count, self.doubt) {
            (2, Doubt::Neutral) => SCATTER_TWO,
            (2, Doubt::Measured) => SCATTER_MEASURED,
            _ => SCATTER,
        }).powi(2));
        // logarithms relative to the bottom layer, the level of the bottom layer, confidence, share as evidence
        let (r, base, sure, share) = match count {
            1 => {
                // the measured layers give one combination of a and b; the rest is what is expected with it
                let (k0, k1, seen) = if clipped(1) { (1.0, 1.0, v[2] - v[0]) } else if clipped(2) { (1.0, 0.0, v[1] - v[0]) } else { (0.0, 1.0, v[2] - v[1]) };
                let same = within((seen - k0 * a - k1 * b).abs(), OTHER_COLOUR);
                // little evidence is enough for a strong colour (as with two clipped layers)
                let shown = k0 * a + k1 * b;
                let trust = enough(s[0], HALF_ONE);
                let trust = trust + (1.0 - trust) * distinct(shown.abs(), CONFIRMS);
                let k = trust * same * (far + (1.0 - far) * seen * seen / (seen * seen + 0.04));
                let (ea, eb) = (k * a, k * b);
                let (s01, s11) = (CROSS, CROSS * CROSS + REST * REST);
                let d = (seen - k0 * ea - k1 * eb) / (k0 * k0 + 2.0 * k0 * k1 * s01 + k1 * k1 * s11);
                let (a, b) = (ea + d * (k0 + k1 * s01), eb + d * (k0 * s01 + k1 * s11));
                let r = [0.0, a, a + b];
                let known: [usize; 2] = [usize::from(clipped(0)), if clipped(2) { 1 } else { 2 }];
                let sure = sure(trust * same);
                (r, known.iter().map(|c| v[*c] - r[*c]).sum::<f32>() / 2.0, sure, ESTIMATED * k * sure)
            }
            2 => {
                let o = [0.0, a, a + b];
                let c0 = (0..3).find(|c| !clipped(*c)).unwrap_or(0);
                let needed = (0..3).filter(|c| clipped(*c)).map(|c| (least[c] - q[c0] + SLACK) / (o[c] - o[c0] + SLACK).max(1e-3)).fold(1.0, f32::max);
                // little or mixed evidence is enough for a strong colour that the layer still measuring confirms
                let gap = (0..3).filter(|c| clipped(*c)).map(|c| o[c] - o[c0]).fold(0.0, f32::max);
                let confirmed = distinct(gap, CONFIRMS) * within(needed - 1.0, TOO_STRONG);
                // white that just clips measures no difference: beside a strong colour it must not take that one
                let confirmed = if self.doubt == Doubt::Measured {
                    let apart = (0..3).filter(|c| clipped(*c)).map(|c| least[c] - q[c0]).fold(0.0, f32::max);
                    confirmed * (apart / APART).min(1.0)
                } else {
                    confirmed
                };
                let last = |v: usize, n: usize| (v + 2).min(n - 1);
                let beside = [(x.saturating_sub(2), y), (last(x, self.w), y), (x, y.saturating_sub(2)), (x, last(y, self.h))];
                let fall = beside.iter().map(|(x, y)| q[c0] - self.measured(*x, *y)[c0]).fold(0.0, f32::max);
                // only near its clip level and on a narrow border could the cell be white as well
                let white = gentle(least[c0] - q[c0], NEAR_WHITE);
                let white = if white > 0.0 { white * gentle(self.alike(x, y), NARROW) } else { white };
                let confirmed = confirmed * (1.0 - white * (1.0 - gentle(fall, FALL)));
                let trust = enough(s[0], HALF_TWO);
                let either = |k: f32| k + (1.0 - k) * confirmed;
                let sure = sure(either(trust) * either(agree) * within(needed - STRONGER, TOO_STRONG));
                let sure = if white > 0.0 { sure * (1.0 - white * (1.0 - self.same_beside(x, y, c0, &o))) } else { sure };
                let r = o.map(|v| v * needed.min(STRONGER));
                (r, q[c0] - r[c0], sure, ESTIMATED * sure)
            }
            _ => {
                // white at the level of the brightest layer around it, coloured near a border that rises gradually
                let o = [0.0, a, a + b];
                let most = o[0].max(o[1]).max(o[2]);
                let around = light + most - (o[0] + o[1] + o[2]) / 3.0;
                let level = high + s[0] / (s[0] + HALF_LEVEL) * (around - high).clamp(0.0, HIGHEST);
                let half = if self.doubt == Doubt::Measured { HALF_ALL_MEASURED } else { HALF_ALL };
                let k = s[0] / (s[0] + half) * agree;
                return Estimate { colour: std::array::from_fn(|c| least[c].max(level + k * (o[c] - most))), high: [high; 3], sure: 1.0, share: 0.0 };
            }
        };
        let high = match self.doubt {
            Doubt::Neutral => [high; 3],
            Doubt::Measured => {
                let measured = (0..3).filter(|c| !clipped(*c)).map(|c| v[c]).fold(f32::MIN, f32::max);
                let bound = q.map(|v| v.max(measured));
                let c0 = (0..3).find(|c| !clipped(*c)).unwrap_or(0);
                // the hue around it, only as strong as the clipped layers demand
                let (mut strength, mut fits) = (0f32, if count == 2 { 1f32 } else { 0.0 });
                let o = [0.0, a, a + b];
                for c in (0..3).filter(|c| clipped(*c)) {
                    let (needed, there) = (q[c].max(least[c]) - q[c0], o[c] - o[c0]);
                    if needed > 0.0 && there > 0.02 {
                        strength = strength.max(needed / there);
                    } else if needed > 0.0 {
                        fits = 0.0;
                    }
                }
                fits *= enough(s[0], HALF_TWO) * within((strength - 1.0).max(0.0), STRONGER - 1.0);
                let strength = strength.min(STRONGER);
                std::array::from_fn(|c| {
                    if !clipped(c) {
                        return q[c];
                    }
                    let bound = bound[c].max(least[c]);
                    bound + fits * (q[c0] + strength * (o[c] - o[c0]) - bound).max(0.0)
                })
            }
        };
        Estimate { colour: std::array::from_fn(|c| if clipped(c) { least[c].max(base + r[c]) } else { q[c] }), high, sure, share }
    }

    /// The layers with the colour of the marked cells averaged over similar cells around them: no steps where the
    /// number of clipped layers changes, no patches where the confidence does. Similar are cells that measure nearly
    /// the same, a clipped layer counting as its clip level. The brightest layer of a cell keeps its value.
    fn settled(&self) -> Vec<Px> {
        let (w, h) = (self.w, self.h);
        let seen = |q: &[f32; 3], least: [f32; 3]| [0, 1, 2].map(|c| q[c].min(least[c]));
        (0..w * h)
            .into_par_iter()
            .map(|i| {
                if self.marks[i] == 0 {
                    return self.layers[i];
                }
                let (x, y) = (i % w, i / w);
                let (q, least) = (self.logs(x, y), self.least.at(i));
                let own = seen(&q, least);
                // an entirely clipped cell measures nothing itself: it takes the colour of a border that rises gradually
                let similar = (if self.marks[i] == 7 { SIMILAR_FULL } else { SIMILAR }).powi(2);
                let (mut sum, mut total) = ([0f32; 3], 0f32);
                for yy in (y.saturating_sub(SETTLE)..(y + SETTLE + 1).min(h)).step_by(2) {
                    for xx in (x.saturating_sub(SETTLE)..(x + SETTLE + 1).min(w)).step_by(2) {
                        let p = self.logs(xx, yy);
                        let v = seen(&p, self.least.at(yy * w + xx));
                        let d = (0..3).map(|c| (v[c] - own[c]).powi(2)).sum::<f32>() / similar;
                        if d > 1.0 {
                            continue;
                        }
                        let r = ((xx as f32 - x as f32).powi(2) + (yy as f32 - y as f32).powi(2)) / (SETTLE * SETTLE) as f32;
                        let k = (1.0 - d).powi(2) / (1.0 + 3.0 * r);
                        let most = p[0].max(p[1]).max(p[2]);
                        sum.iter_mut().zip(p).for_each(|(s, v)| *s += k * (v - most));
                        total += k;
                    }
                }
                if total <= 0.0 {
                    return self.layers[i];
                }
                let c = sum.map(|s| s / total);
                let most = c[0].max(c[1]).max(c[2]);
                let level = q[0].max(q[1]).max(q[2]);
                let v: [f32; 3] = std::array::from_fn(|k| (level + c[k] - most).max(if self.marks[i] >> k & 1 == 1 { least[k] } else { f32::MIN }));
                v.map(f32::exp)
            })
            .collect()
    }

    /// Mean logarithms of the 3 × 3 cells around (x, y) with the same marks and nearly the same measured layers.
    fn calm(&self, x: usize, y: usize) -> [f32; 3] {
        let m = self.marks[y * self.w + x];
        let q = self.logs(x, y);
        let (mut sum, mut total) = ([0f32; 3], 0f32);
        for yy in y.saturating_sub(1)..(y + 2).min(self.h) {
            for xx in x.saturating_sub(1)..(x + 2).min(self.w) {
                if self.marks[yy * self.w + xx] != m {
                    continue;
                }
                let v = self.logs(xx, yy);
                let d = (0..3).filter(|c| m >> c & 1 == 0).map(|c| (v[c] - q[c]).abs()).fold(0.0, f32::max);
                let k = 1.0 / (1.0 + (d / 0.04).powi(2));
                sum.iter_mut().zip(v).for_each(|(s, v)| *s += k * v);
                total += k;
            }
        }
        sum.map(|s| s / total)
    }
}

/// Confidence → share of the estimated colour.
fn sure(trust: f32) -> f32 {
    let t = ((trust - DOUBT) / (SURE - DOUBT)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 96;
    const H: usize = 80;

    /// A photo of `W × H` cells from the light `f` (grey = 1, 1, 1 at a full layer), clipped at `clip`.
    fn photo(f: impl Fn(usize, usize) -> [f32; 3], clip: [f32; 3]) -> RawGrid {
        let light = |x: usize, y: usize| {
            let v = f(x, y);
            [0, 1, 2].map(|c| (v[c] * FULL).min(clip[c]))
        };
        let grid = (0..W * H).map(|i| light(i % W, i / W)).collect();
        let top = (0..4 * W * H).map(|i| light(i % (2 * W) / 2, i / (2 * W) / 2)[2]).collect();
        RawGrid { grid, gw: W, gh: H, top, tw: 2 * W, th: 2 * H }
    }

    fn rescue(r: &RawGrid, clip: [f32; 3]) -> Option<Rescue> {
        Rescue::new(r, Marks::of(r, clip)?, clip, [FULL; 3], [1.0; 3])
    }

    /// Estimated layers of cell (x, y).
    fn at(r: &Rescue, x: usize, y: usize) -> [f32; 3] {
        let i = y * W + x;
        [r.level[i] * r.colour[i][0].exp(), r.level[i] * r.colour[i][1].exp(), r.level[i]]
    }

    #[test]
    fn nothing_clipped_is_nothing_to_do() {
        assert!(rescue(&photo(|_, _| [0.9, 0.8, 0.7], [FULL; 3]), [FULL; 3]).is_none());
        // a few hot pixels are no light
        let mut r = photo(|_, _| [0.3; 3], [FULL; 3]);
        for i in 0..40 {
            r.grid[i * 151 + 7][1] = FULL;
        }
        assert!(rescue(&r, [FULL; 3]).is_none());
    }

    #[test]
    fn one_clipped_layer_follows_the_colour_around_it() {
        // an orange surface getting brighter to the right: the bottom layer clips first
        let f = |x: usize, _: usize| [1.6, 1.0, 0.6].map(|v| v * (0.3 + 0.6 * x as f32 / W as f32));
        let r = rescue(&photo(f, [FULL; 3]), [FULL; 3]).unwrap();
        for x in [70, 80, 90] {
            let (v, want) = (at(&r, x, 40), f(x, 40));
            for c in 0..3 {
                assert!((v[c] / want[c]).ln().abs() < 0.12, "{x}: {v:?} instead of {want:?}");
            }
        }
    }

    #[test]
    fn clipped_white_beside_a_colour_stays_white() {
        // the layers of white clip at different levels: taken as they are, the area would be tinted
        let clip = [FULL, 0.8 * FULL, 0.9 * FULL];
        let f = |x: usize, y: usize| if (x as f32 - 48.0).hypot(y as f32 - 40.0) < 15.0 { [0.7, 0.2, 0.15] } else { [1.8; 3] };
        let r = rescue(&photo(f, clip), clip).unwrap();
        for (x, y) in [(20, 40), (48, 10), (67, 40), (80, 70)] {
            let v = at(&r, x, y);
            assert!(v.iter().all(|q| (q / v[2]).ln().abs() < 0.02), "{x}, {y}: {v:?}");
        }
    }

    #[test]
    fn core_of_a_light_is_no_darker_than_its_rim() {
        let f = |x: usize, y: usize| {
            let k = 4.0 * (-(x as f32 - 48.0).hypot(y as f32 - 40.0) / 9.0).exp();
            [1.3 * k, k, 0.7 * k]
        };
        let r = rescue(&photo(f, [FULL; 3]), [FULL; 3]).unwrap();
        let most = |x: usize| at(&r, x, 40).into_iter().fold(0.0, f32::max);
        let core = most(48);
        assert!((48..W).all(|x| most(x) < 1.1 * core), "core {core}, rim {:?}", (48..W).map(most).fold(0.0, f32::max));
    }

    #[test]
    fn less_sensitive_cells_tell_the_clipped_values() {
        let info = [0.0, 0.0, 16.0, 4.0];
        let lattice = crate::quattro_hi::lattice::Lattice::from_camera(&info, &[0.0; 4]).unwrap();
        // a warm area far beyond the clip level of the bottom and the middle layer; the top layer measures it
        let f = |x: usize, _: usize| if x > 40 { [2.6, 1.8, 0.8] } else { [0.5, 0.45, 0.4] };
        let (gw, gh) = (480, 160);
        let grid: Vec<Px> = (0..gw * gh)
            .map(|i| {
                let v = f(i % gw * W / gw, 0);
                let k = if lattice.contains(i % gw, i / gw) { [0.28, 0.25, 1.0] } else { [1.0; 3] };
                [0, 1, 2].map(|c| (v[c] * k[c] * FULL).min(FULL))
            })
            .collect();
        let top = (0..4 * gw * gh).map(|i| f(i % (2 * gw) / 2 * W / gw, 0)[2] * FULL).collect();
        let r = RawGrid { grid, gw, gh, top, tw: 2 * gw, th: 2 * gh };
        let mut m = Marks::of(&r, [FULL; 3]).unwrap();
        m.follow(&r, &lattice, [FULL; 3]);
        let out = Rescue::new(&r, m, [FULL; 3], [FULL; 3], [1.0; 3]).unwrap();
        for (x, y) in [(300, 80), (301, 81), (320, 80), (400, 33)] {
            let i = y * gw + x;
            let v = [out.level[i] * out.colour[i][0].exp(), out.level[i] * out.colour[i][1].exp(), out.level[i]];
            for (c, want) in [2.6, 1.8, 0.8].into_iter().enumerate() {
                assert!((v[c] / want).ln().abs() < 0.03, "{x}, {y}: {v:?}");
            }
        }
    }

    /// Applies the rescue of `f` to a development `dev` (values per cell); `gain`: value of a full layer.
    fn applied(f: impl Fn(usize, usize) -> [f32; 3], dev: impl Fn(usize, usize) -> [f32; 3], gain: f32) -> Vec<f32> {
        let mut rgb: Vec<f32> = (0..4 * W * H).flat_map(|i| dev(i % (2 * W) / 2, i / (2 * W) / 2)).collect();
        rescue(&photo(f, [FULL; 3]), [FULL; 3]).unwrap().apply(&mut rgb, 2 * W, 2 * H, 1, |v| v.map(|c| c * gain));
        rgb
    }

    fn value(rgb: &[f32], x: usize, y: usize) -> [f32; 3] {
        let i = 3 * (2 * y * 2 * W + 2 * x);
        [rgb[i], rgb[i + 1], rgb[i + 2]]
    }

    #[test]
    fn measured_places_stay_with_the_development() {
        // bright, but not clipped, and developed alike: to the last bit
        let f = |x: usize, _: usize| if x < 20 { [1.5; 3] } else { [0.8, 0.75, 0.7] };
        let dev = |x: usize, y: usize| f(x, y).map(|v: f32| 14000.0 * v.min(1.0) * (1.0 + 0.01 * ((x * 7 + y * 3) % 5) as f32));
        let rgb = applied(f, dev, 14000.0);
        for (x, y) in [(50, 40), (70, 20), (90, 70)] {
            assert_eq!(value(&rgb, x, y), dev(x, y), "{x}, {y}");
        }
    }

    #[test]
    fn a_colour_the_surroundings_do_not_show_is_left_to_the_development() {
        let r = rescue(&photo(|x, _| if x < 48 { [1.5; 3] } else { [0.6; 3] }, [FULL; 3]), [FULL; 3]).unwrap();
        let grey = vec![8000.0; 3 * 4 * W * H];
        let mut own = vec![[14000.0, 14000.0, 0.0, 1.0]; 4 * W * H];
        r.believable(&Tile { rgb: &grey, x0: 0, y0: 0, w: 2 * W, h: 2 * H, bin: 1 }, &mut own, 1000.0);
        // the measured half shows the same yellow here, so nothing speaks against it
        assert!(own[80 * 2 * W + 90][3] > 0.99);
        // and now only grey
        let mut own: Vec<[f32; 4]> = (0..4 * W * H).map(|i| if i % (2 * W) < 96 { [14000.0, 14000.0, 0.0, 1.0] } else { [0.0; 4] }).collect();
        r.believable(&Tile { rgb: &grey, x0: 0, y0: 0, w: 2 * W, h: 2 * H, bin: 1 }, &mut own, 1000.0);
        assert!(own[80 * 2 * W + 90][3] < 0.01, "{:?}", own[80 * 2 * W + 90]);
    }

    #[test]
    fn high_sensitivity_leaves_no_grey_patches_in_a_light() {
        // the development ends at 65535, long before the sensor: a light with islands that are clipped in the sensor
        let f = |x: usize, y: usize| if (x as f32 - 48.0).hypot(y as f32 - 40.0) > 25.0 { [0.02; 3] } else if (x / 6 + y / 6) % 3 == 0 { [1.4; 3] } else { [0.6; 3] };
        let rgb = applied(f, |x, y| f(x, y).map(|v: f32| (v * 230_000.0).min(CEILING)), 230_000.0);
        let v: Vec<f32> = (30..66).map(|x| value(&rgb, x, 40)[1]).collect();
        let (low, high) = (v.iter().copied().fold(f32::MAX, f32::min), v.iter().copied().fold(0.0, f32::max));
        assert!(high / low < 1.0 + 1.1 * OVER, "{low} … {high}");
    }

    #[test]
    fn paling_keeps_the_hue() {
        // orange whose blue is below zero, as strong colours are in the finished values
        let v = [60000.0, 30000.0, -4000.0];
        let p = pale(v, 1.0);
        let hue = |v: [f32; 3]| (v[1] - v[2]) / (v[0] - v[2]);
        assert_eq!(p[0], v[0]);
        assert!((hue(p) - hue(v)).abs() < 1e-3 && p[2] > v[2], "{p:?}");
    }

    #[test]
    fn a_light_does_not_get_darker_towards_its_middle() {
        let f = |x: usize, y: usize| {
            let v = 4.0 * (-((x as f32 - 48.0).powi(2) + (y as f32 - 40.0).powi(2)) / 250.0).exp() + 0.02;
            [0.8 * v, v, 0.7 * v]
        };
        let r = rescue(&photo(f, [FULL; 3]), [FULL; 3]).unwrap();
        let most = |x: usize| { let i = 40 * W + x; r.level[i] * r.colour[i][0].max(r.colour[i][1]).max(0.0).exp() };
        let (rim, core) = ((30..36).map(most).fold(0.0, f32::max), most(48));
        assert!(core > rim, "{core} {rim}");
    }

    /// How much [`domed`] brightens an evenly estimated grey scene of 240 × 200 cells (`light` 1 = clipped): the brightest
    /// clipped cell, and the brightest against the darkest of them.
    fn brightened(light: impl Fn(f32, f32) -> f32) -> (f32, f32) {
        let (w, h) = (240, 200);
        let light: Vec<f32> = (0..w * h).map(|i| light((i % w) as f32, (i / w) as f32)).collect();
        let marks: Vec<u8> = light.iter().map(|l| if *l >= 1.0 { BOTTOM | MIDDLE | TOP } else { 0 }).collect();
        let mut cells: Vec<Px> = light.iter().map(|l| [FULL * l.min(1.0); 3]).collect();
        domed(&mut cells, &marks, w, h, [FULL; 3]);
        let v: Vec<f32> = cells.iter().zip(&marks).filter(|(_, m)| **m != 0).map(|(c, _)| c[0] / FULL).collect();
        let (low, high) = (v.iter().copied().fold(f32::MAX, f32::min), v.iter().copied().fold(0.0, f32::max));
        (high, high / low)
    }

    /// From `dark` to a wall far above clipping, blurred over about `blur` cells around `depth` = 0.
    fn blurred(depth: f32, blur: f32, dark: f32) -> f32 {
        dark + (2.6 - dark) / (1.0 + (-4.0 * depth / blur).exp())
    }

    #[test]
    fn a_clipped_wall_gets_no_bright_seams() {
        // the soft border of a shadow across the wall, and a blurred leaf in front of it
        let (seam, _) = brightened(|x, y| blurred(0.2 * x + y - 80.0, 9.0, 0.7));
        assert!(seam < 1.01, "shadow: {seam}");
        let (seam, _) = brightened(|x, y| blurred((((x - 110.0) / 50.0).hypot((y - 100.0) / 14.0) - 1.0) * 14.0, 5.0, 0.2));
        assert!(seam < 1.01, "leaf: {seam}");
    }

    #[test]
    fn a_wall_clipping_here_and_there_gets_no_patches() {
        // plaster close to clipping: the grain leaves cells that still measure scattered over the wall
        let grain = |x: f32, y: f32| ((x * 12.9898 + y * 78.233).sin() * 43758.547).fract().abs();
        let (_, spread) = brightened(|x, y| 0.95 + 0.3 * (grain(x, y) + grain(x + 300.0, y)) + 0.05 * (x / 17.0).sin() * (y / 13.0).cos());
        assert!(spread < 1.01, "{spread}");
    }

    #[test]
    fn the_core_of_a_glow_goes_on_rising() {
        let (core, _) = brightened(|x, y| 3.0 * (-(x - 120.0).hypot(y - 100.0) / 18.0).exp());
        assert!(core > 1.1, "{core}");
    }

    #[test]
    fn a_small_red_petal_on_green_stays_red() {
        // its own colour is only measured at the foot of the petal, but the layer still measuring shows a strong one
        let f = |x: usize, y: usize| if (x as f32 - 48.0).hypot((y as f32 - 40.0) * 2.0) < 24.0 { [1.8, 1.1, 0.66].map(|v| v * (0.02 * x as f32 - 0.18)) } else { [0.15, 0.16, 0.1] };
        let r = rescue(&photo(f, [FULL; 3]), [FULL; 3]).unwrap();
        let v = at(&r, 62, 40);
        assert!((v[0] / v[1]).ln() > 0.2 && (v[1] / v[2]).ln() > 0.2, "{v:?}");
    }

    #[test]
    fn white_letters_on_blue_do_not_glow() {
        // the stroke is clipped in all layers. In a few cells of its border the bottom layer just still measures, which
        // looks like a very bright blue; the mixed cells beside them are taken for white and hide how steep the border is
        let f = |x: usize, y: usize| match x {
            45 if (38..=42).contains(&y) => [0.99, 1.3, 1.3],
            40..=45 => [1.3; 3],
            46..=49 => [0.8, 0.86, 1.3],
            _ => [0.28, 0.6, 1.1].map(|v| v * (0.5 + 0.004 * x as f32)),
        };
        let r = rescue(&photo(f, [FULL; 3]), [FULL; 3]).unwrap();
        for y in 30..=50 {
            let v = at(&r, 43, y);
            assert!(v.iter().all(|q| *q < 1.05), "{y}: {v:?}");
        }
    }
}
