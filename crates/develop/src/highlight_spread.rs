//! Reconstruction of clipped samples in an image with three full layers per pixel (bottom, middle, top; the top layer
//! clips first in most light). Measured samples stay as they are; a clipped one is estimated from what the surroundings show
//! of the *relation of the layers* to each other, and from the layers of the same pixel that still measure. The one
//! exception are the rims of small lights and glints, whose colour fringe is taken away at the end
//! ([`crate::highlight_fringe`]).
//!
//! In logarithms the colour of a pixel is `x = ln(middle / bottom)` and `y = ln(top / middle)`. Across most surfaces and
//! lights the two move together, so what is spread is `x` and the rest `r = y − CROSS · x`:
//!
//! 1. **Evidence.** The image is reduced to cells of [`CELL`] pixels. Every pixel without a clipped sample adds its `x`
//!    and `r` to its cell, weighted towards bright, flat places ([`Evidence::weight`]). Pixels where only the top layer
//!    is clipped add their measured `x` in a second set, with the `r` the first one gives there.
//! 2. **Spread.** The sums run outwards over all distances by recursive filters along rows and columns, near evidence
//!    counting most ([`spread`]). A step in brightness or colour between two cells stops them, so a cloud does not take
//!    the colour of the twig before it.
//! 3. **Estimate.** A clipped sample takes the `x` and `r` of the cells around it. Little evidence, evidence from much
//!    darker places and evidence that contradicts itself pull the estimate to neutral ([`Second::relation`]). No
//!    estimate falls below the level at which its layer clips.
//!
//! Three rules keep the `r` of one surface from colouring another:
//! - Where a pixel still measures its own `x`, that decides whose `r` it takes. The same strong colour vouches for the
//!   evidence however bright the pixel is ([`First::relation`]); another colour rules it out for the second set
//!   ([`First::carried`]).
//! - On steep edges the layers differ because the lens draws them at different sizes. The `r` of such pixels counts only
//!   within narrow limits around the usual one ([`Evidence::weight`], [`told`]).
//! - Without evidence a strong colour takes the `r` that surfaces of this colour usually have ([`usual`]).
//!
//! The estimate of the top layer uses the same formula on both sides of the border where the middle layer begins to clip
//! ([`Second::top`]) and moves over to it shortly before ([`APPROACH`]): no contour appears there.
//!
//! The grid of cells ([`Cells`]) and the spread over it ([`spread`]) know nothing of an order in which the layers clip;
//! the reconstruction for sensors with a fine top layer over two coarse ones ([`crate::quattro_highlights`]) uses them,
//! too.

use rayon::prelude::*;

/// Bits of the clip marks: bottom, middle, top layer.
pub(crate) const BOTTOM: u8 = 1;
pub(crate) const MIDDLE: u8 = 2;
pub(crate) const TOP: u8 = 4;

/// Highest value a layer still measures, as a share of the value of its saturated samples.
pub(crate) const ONSET: [f32; 3] = [0.8825, 0.9375, 1.0];
/// Slope of `y` over `x` that the spread rest is free of.
const CROSS: f32 = 0.9;
/// Edge length of a cell (pixels).
pub(crate) const CELL: usize = 4;
/// Middle of the logarithmic range of the layers; brightness is kept relative to it.
const LOG_MID: f32 = 8.0;
/// Samples below these counts are no evidence of colour.
const EVIDENCE_FLOOR: [f32; 3] = [100.0, 100.0, 50.0];
/// Exponent of the brightness in the weight of a pixel as evidence.
const BRIGHT_POWER: f32 = 4.0;
/// Step (logarithm) over two pixels at which a place no longer counts as flat.
const FLAT: f32 = 0.15;
/// Step (logarithm) between two cells that stops the spread, and the largest exponent of its cost.
const EDGE: f32 = 0.16;
const EDGE_MAX: f32 = 10.0;
/// Share a distance keeps against the next shorter one, first distance (cells) and the factor between them.
const FALL: f32 = 0.3;
const FIRST_DISTANCE: f32 = 1.5;
const DISTANCE_STEP: f32 = 2.5;
/// Evidence at which an estimate reaches half its strength (one layer, two layers clipped), and the softness.
const HALF_ONE: f32 = 3e-6;
const HALF_TWO: f32 = 1e-5;
const HALF_POWER: f32 = 0.7;
/// Evidence of the first set at which the `r` of a pixel with a clipped top layer counts half in the second set.
const HALF_CARRIED: f32 = 1e-3;
/// Distance in brightness (logarithm) from the evidence at which an estimate is halved (one layer, two layers).
const REACH_ONE: f32 = 0.6;
const REACH_TWO: f32 = 0.8;
/// Scatter (standard deviation) of the evidence at which it contradicts itself and the estimate is halved.
const SCATTER: f32 = 0.1;
/// Range below the clip level of the middle layer over which the top layer moves over to the formula used beyond it.
const APPROACH: f32 = 0.05;
/// Below this colour strength a surface counts as nearly neutral.
const NEAR_NEUTRAL: f32 = 0.06;
/// Evidence of the first set below which it no longer vouches for a nearly neutral surface.
const HALF_VOUCHED: f32 = 1e-4;
/// Colour (`x`) below which the trend over the brightness says nothing.
const TREND_FLOOR: f32 = 0.02;
/// Colour (`x`) from which a pixel is told apart from its surroundings by its own colour (half the effect).
const DISTINCT: f32 = 0.2;
/// Difference in `x` at which evidence counts half as that of the same colour, and at which it is no longer carried on.
const SAME_COLOUR: f32 = 0.2;
const OTHER_COLOUR: f32 = 0.3;
/// `r` that pixels on steep edges may at least differ from the usual one, and the sum of the steps (logarithm) that
/// makes a place steep.
const STEEP_REST: f32 = 0.07;
const STEEP: f32 = 0.45;
/// Usual `r` of strongly blue colours: none up to this `x`, then falling with this slope to this lowest value (medians of
/// the unclipped pixels of 38 Merrill photos; towards red, `r` stays near 0).
const USUAL_FROM: f32 = 0.25;
const USUAL_SLOPE: f32 = -0.5;
const USUAL_LEAST: f32 = -0.3;
/// Regularisation of the slope over the brightness.
const TREND_DAMPING: f32 = 0.003;

/// The layers of an image, `width × height` pixels from `offset` on, rows `stride` samples apart.
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub data: &'a [f32],
    pub stride: usize,
    pub offset: usize,
    pub width: usize,
    pub height: usize,
    /// every pixel is the mean of `scale × scale` pixels of the sensor
    pub scale: usize,
}

impl Frame<'_> {
    #[inline]
    pub(crate) fn at(&self, x: usize, y: usize) -> [f32; 3] {
        let p = self.offset + y * self.stride + 3 * x;
        [self.data[p], self.data[p + 1], self.data[p + 2]]
    }

    /// `n` pixels of the sensor in pixels of this frame, at least one.
    pub(crate) fn scaled(&self, n: usize) -> usize {
        n.div_ceil(self.scale)
    }

    #[inline]
    pub(crate) fn logs(&self, x: usize, y: usize) -> [f32; 3] {
        self.at(x, y).map(ln)
    }
}

/// Estimates every sample marked in `marks` (bit c = layer c, one byte per pixel). `interpolated` pixels carry values
/// that were not measured: they are no evidence. Returns the pixels that change with their new layers; everything else
/// stays as it is. Empty when nothing is marked.
pub fn estimate(frame: Frame<'_>, marks: &[u8], interpolated: impl Fn(usize, usize) -> bool + Sync) -> Vec<(u32, [f32; 3])> {
    let (w, h) = (frame.width, frame.height);
    if w < 8 || h < 8 || marks.par_iter().all(|m| *m == 0) {
        return Vec::new();
    }
    let level: [f32; 3] = std::array::from_fn(|c| ONSET[c] * saturated(&frame, marks, c));
    let mut clock = crate::quattro_hi::Clock::start();
    let cells = Cells::new(&frame);
    clock.lap("highlights: cells");
    let evidence = Evidence { frame: &frame, marks, cells: &cells, interpolated: &interpolated };
    let one = spread(evidence.first(level[2]), &cells);
    clock.lap("highlights: first evidence");
    let two = spread(evidence.second(level[1], &one), &cells);
    clock.lap("highlights: second evidence");
    let fields = Fields { frame: &frame, marks, cells: &cells, one: &one, two: &two, middle_level: level[1] };
    let mut estimated: Vec<(u32, [f32; 3])> = (0..h)
        .into_par_iter()
        .flat_map_iter(|y| {
            let fields = &fields;
            (0..w).filter(move |x| marks[y * w + x] != 0).map(move |x| ((y * w + x) as u32, fields.pixel(x, y)))
        })
        .collect();
    clock.lap("highlights: clipped pixels");
    crate::highlight_fringe::settle(&frame, marks, level, &mut estimated, |x, y, q| fields.light(x, y, q));
    clock.lap("highlights: rims");
    estimated
}

pub(crate) fn ln(v: f32) -> f32 {
    v.max(1.0).ln()
}

/// Median of the marked samples of layer `c`; far above every value when none is marked.
fn saturated(frame: &Frame<'_>, marks: &[u8], c: usize) -> f32 {
    let w = frame.width;
    let mut v: Vec<f32> = marks.par_iter().enumerate().filter(|(_, m)| **m >> c & 1 == 1).map(|(i, _)| frame.at(i % w, i / w)[c]).collect();
    if v.is_empty() {
        return 1e9;
    }
    let mid = v.len() / 2;
    *v.select_nth_unstable_by(mid, f32::total_cmp).1
}

/// 1 at 0, a half at `half`, falling steeply: confidence over a distance.
pub(crate) fn within(distance: f32, half: f32) -> f32 {
    1.0 / (1.0 + (distance.max(0.0) / half).powi(4))
}

/// 0 without evidence, a half at `half`, towards 1 with much.
pub(crate) fn enough(evidence: f32, half: f32) -> f32 {
    let t = (evidence.max(1e-30) / half).powf(HALF_POWER);
    t / (1.0 + t)
}

/// The `r` a surface of colour `x` usually has.
fn usual(x: f32) -> f32 {
    (USUAL_SLOPE * (x - USUAL_FROM).max(0.0)).max(USUAL_LEAST)
}

/// What a pixel tells about `r`: its own, `rest`, within `limit` of the usual one.
fn told(x: f32, rest: f32, limit: f32) -> f32 {
    let usual = usual(x);
    usual + (rest - usual).clamp(-limit, limit)
}

/// Share of the evidence that passes between two places with these logarithms.
pub(crate) fn passes(a: [f32; 3], b: [f32; 3]) -> f32 {
    let e = (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max) / EDGE;
    (-(e * e).min(EDGE_MAX)).exp()
}

/// The grid of cells: the mean logarithms of each (weighted towards its bright pixels) and what passes between them.
pub(crate) struct Cells {
    /// edge length of a cell in pixels of the frame ([`CELL`] pixels of the sensor), and in [`CELL`]s
    side: usize,
    length: f32,
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) mean: Vec<[f32; 3]>,
    /// from the left neighbour, in rows
    across: Vec<f32>,
    /// from the upper neighbour, in columns
    down: Vec<f32>,
}

impl Cells {
    pub(crate) fn new(frame: &Frame<'_>) -> Self {
        Self::with(frame, |mean, a, b| passes(mean[a], mean[b]))
    }

    /// [`Self::new`] with the caller's rule for what passes between two neighbouring cells (their mean logarithms and
    /// both indices).
    pub(crate) fn with(frame: &Frame<'_>, pass: impl Fn(&[[f32; 3]], usize, usize) -> f32 + Sync) -> Self {
        let side = frame.scaled(CELL);
        let (width, height) = (frame.width.div_ceil(side), frame.height.div_ceil(side));
        let mut mean = vec![[0f32; 3]; width * height];
        mean.par_chunks_mut(width).enumerate().for_each(|(cy, row)| {
            let mut total = vec![0f32; width];
            for y in cy * side..((cy + 1) * side).min(frame.height) {
                for x in 0..frame.width {
                    let v = frame.at(x, y);
                    let k = (v[1].max(1.0) / 1000.0).powi(4);
                    total[x / side] += k;
                    for (m, v) in row[x / side].iter_mut().zip(v) {
                        *m += k * ln(v);
                    }
                }
            }
            for (m, t) in row.iter_mut().zip(total) {
                *m = m.map(|v| v / t);
            }
        });
        let across = (0..width * height).into_par_iter().map(|i| if i % width == 0 { 1.0 } else { pass(&mean, i, i - 1) }).collect();
        let down = (0..width * height)
            .into_par_iter()
            .map(|j| {
                let (x, y) = (j / height, j % height);
                if y == 0 { 1.0 } else { pass(&mean, y * width + x, (y - 1) * width + x) }
            })
            .collect();
        Self { side, length: (side * frame.scale) as f32 / CELL as f32, width, height, mean, across, down }
    }

    /// The four cells around pixel (x, y) and their shares: bilinear.
    fn beside(&self, x: usize, y: usize) -> [(usize, f32); 4] {
        let place = |p: usize, n: usize| {
            let g = ((p as f32 + 0.5) / self.side as f32 - 0.5).max(0.0);
            let i = (g as usize).min(n - 1);
            (i, (i + 1).min(n - 1), g - i as f32)
        };
        let ((x0, x1, tx), (y0, y1, ty)) = (place(x, self.width), place(y, self.height));
        [(y0, x0, (1.0 - ty) * (1.0 - tx)), (y0, x1, (1.0 - ty) * tx), (y1, x0, ty * (1.0 - tx)), (y1, x1, ty * tx)].map(|(cy, cx, k)| (cy * self.width + cx, k))
    }

    /// Like [`Self::beside`], with less for a cell of another brightness or colour than the pixel's own logarithms `own`.
    pub(crate) fn around(&self, x: usize, y: usize, own: [f32; 3]) -> [(usize, f32); 4] {
        let mut out = self.beside(x, y).map(|(i, k)| (i, (k + 1e-3) * (passes(self.mean[i], own) + 1e-6)));
        let total: f32 = out.iter().map(|o| o.1).sum();
        out.iter_mut().for_each(|o| o.1 /= total);
        out
    }
}

/// Weighted sums of `N` quantities per cell.
pub(crate) type Sums<const N: usize> = Vec<[f32; N]>;

/// Spreads the sums over all distances: per distance a recursive exponential filter forwards and backwards along the
/// rows, then along the columns; each distance starts from the result of the one before and counts [`FALL`] of it.
pub(crate) fn spread<const N: usize>(mut sums: Sums<N>, cells: &Cells) -> Sums<N> {
    let (w, h) = (cells.width, cells.height);
    let mut out = vec![[0f32; N]; w * h];
    let (mut share, mut distance) = (1.0, FIRST_DISTANCE / cells.length);
    while distance < w.max(h) as f32 {
        run_along(&mut sums, w, &cells.across, distance);
        let mut columns = transposed(&sums, w, h);
        run_along(&mut columns, h, &cells.down, distance);
        sums = transposed(&columns, h, w);
        out.par_iter_mut().zip(&sums).for_each(|(o, v)| o.iter_mut().zip(v).for_each(|(o, v)| *o += share * v));
        share *= FALL;
        distance *= DISTANCE_STEP;
    }
    out
}

fn transposed<const N: usize>(g: &[[f32; N]], w: usize, h: usize) -> Sums<N> {
    let mut out = vec![[0f32; N]; w * h];
    out.par_chunks_mut(h).enumerate().for_each(|(x, column)| column.iter_mut().enumerate().for_each(|(y, o)| *o = g[y * w + x]));
    out
}

/// Exponential filter of the given distance along lines of `n` cells; `pass[i]`: what passes between i − 1 and i.
fn run_along<const N: usize>(g: &mut [[f32; N]], n: usize, pass: &[f32], distance: f32) {
    let keep = (-1.0 / distance).exp();
    let norm = (1.0 - keep) / (1.0 + keep);
    g.par_chunks_mut(n).zip(pass.par_chunks(n)).for_each_init(Vec::new, |source, (line, pass)| {
        source.clear();
        source.extend_from_slice(line);
        let mut run = [0f32; N];
        for (x, (o, s)) in line.iter_mut().zip(source.iter()).enumerate() {
            let k = keep * pass[x];
            for c in 0..N {
                run[c] = run[c] * k + s[c];
                o[c] = run[c];
            }
        }
        run = [0f32; N];
        for x in (0..line.len()).rev() {
            let k = keep * pass[x];
            for c in 0..N {
                line[x][c] = (line[x][c] + run[c]) * norm;
                run[c] = (run[c] + source[x][c]) * k;
            }
        }
    });
}

/// Sums of the first set (pixels without a clipped sample), as means: weight, r, brightness of the middle layer, x.
struct First {
    weight: f32,
    rest: f32,
    middle: f32,
    x: f32,
}

impl First {
    fn new(s: [f32; 4]) -> Self {
        let t = s[0].max(1e-30);
        Self { weight: s[0], rest: s[1] / t, middle: s[2] / t, x: s[3] / t }
    }

    /// `r` where one layer is clipped, the middle layer stands at `middle` and the colour is `x`: that of the evidence as
    /// far as its amount and brightness or the same distinct colour vouch for it, else the usual one.
    fn relation(&self, middle: f32, x: f32) -> f32 {
        let same = x * x / (x * x + DISTINCT * DISTINCT) * within((x - self.x).abs(), SAME_COLOUR);
        let either = |k: f32| k + (1.0 - k) * same;
        let trust = either(enough(self.weight, HALF_ONE)) * either(within(middle - self.middle, REACH_ONE));
        let usual = usual(x);
        usual + trust * (self.rest - usual)
    }

    /// `r` for a pixel of colour `x` whose top layer is clipped, as evidence of the second set.
    fn carried(&self, x: f32) -> f32 {
        self.rest * within((x - self.x).abs(), OTHER_COLOUR)
    }
}

/// Sums of the second set (pixels with bottom and middle layer measured), as means, with the slope of `x` over the
/// brightness of the bottom layer and the scatter that slope leaves.
struct Second {
    weight: f32,
    x: f32,
    rest: f32,
    bottom: f32,
    slope: f32,
    scatter: f32,
}

impl Second {
    /// `s`: weight, x, r, brightness b of the bottom layer, b², b·x, x², r².
    fn new(s: [f32; 8]) -> Self {
        let t = s[0].max(1e-30);
        let [_, x, rest, bottom, bb, bx, xx, rr] = s.map(|v| v / t);
        let (var, cov) = ((bb - bottom * bottom).max(0.0) + TREND_DAMPING, bx - bottom * x);
        let scatter = (xx - x * x - cov * cov / var).max(0.0) + (rr - rest * rest).max(0.0);
        Self { weight: s[0], x, rest, bottom, slope: cov / var, scatter }
    }

    /// Share of the colour that is left at brightness `b` where the evidence pales towards the light.
    fn paling(&self, b: f32) -> f32 {
        if self.x * self.slope < 0.0 { (1.0 + self.slope / self.x * (b - self.bottom).max(0.0)).clamp(0.0, 1.0) } else { 1.0 }
    }

    fn trust(&self, b: f32) -> f32 {
        enough(self.weight, HALF_TWO) * within(b - self.bottom, REACH_TWO)
    }

    /// `x` and `r` where both lower layers do not measure together; `pales`: the bottom layer measures, so its
    /// brightness tells how far the colour has paled.
    fn relation(&self, b: f32, pales: bool) -> (f32, f32) {
        let agree = 1.0 / (1.0 + (self.scatter / (SCATTER * SCATTER)).powi(2));
        let k = self.trust(b) * agree * if pales { self.paling(b) } else { 1.0 };
        (self.x * k, self.rest * k)
    }

    /// `r` of the clipped top layer at and beyond the level where the middle layer clips; `middle` its value. A colour
    /// that is hardly there has no trend of its own (`x` passes zero): it is taken as pale, and without evidence of the
    /// first set at this brightness it is not carried on.
    fn top(&self, first: &First, b: f32, middle: f32) -> f32 {
        let strength = (self.rest * self.rest + self.x * self.x) / (NEAR_NEUTRAL * NEAR_NEUTRAL);
        let faint = 1.0 / (1.0 + strength * strength);
        let trend = self.x * self.x / (self.x * self.x + TREND_FLOOR * TREND_FLOOR);
        let paling = self.paling(b);
        let coloured = 1.0 - trend * (1.0 - paling);
        let left = coloured + faint * (trend * paling - coloured);
        let unvouched = faint * HALF_VOUCHED / (first.weight + HALF_VOUCHED);
        self.rest * self.trust(b) * left * (1.0 + unvouched * (within(middle - first.middle, REACH_ONE) - 1.0))
    }
}

/// The logarithms of the pixels of some rows of a frame: a pixel is asked for them once itself and four times by others.
#[derive(Default)]
struct Rows {
    first: usize,
    width: usize,
    logs: Vec<[f32; 3]>,
}

impl Rows {
    fn read(&mut self, frame: &Frame<'_>, rows: std::ops::Range<usize>) {
        (self.first, self.width) = (rows.start, frame.width);
        self.logs.clear();
        self.logs.extend(rows.flat_map(|y| (0..frame.width).map(move |x| frame.logs(x, y))));
    }

    #[inline]
    fn at(&self, x: usize, y: usize) -> [f32; 3] {
        self.logs[(y - self.first) * self.width + x]
    }
}

/// Collects the evidence of the pixels per cell.
struct Evidence<'a, F> {
    frame: &'a Frame<'a>,
    marks: &'a [u8],
    cells: &'a Cells,
    interpolated: &'a F,
}

impl<F: Fn(usize, usize) -> bool + Sync> Evidence<'_, F> {
    /// Weight of pixel (x, y): bright against `level`, flat over two pixels, like its cell; and
    /// the limit for its `r` ([`told`]), wide where it is flat.
    fn weight(&self, rows: &Rows, x: usize, y: usize, value: f32, level: f32) -> (f32, f32) {
        let q = rows.at(x, y);
        let step = |x: usize, y: usize| {
            let v = rows.at(x, y);
            (v[1] - q[1]).abs().max((v[0] - q[0]).abs())
        };
        let (d, side) = (self.frame.scaled(2), self.cells.side);
        let steps = (step(x - d, y) + step(x + d, y) + step(x, y - d) + step(x, y + d)).max(1e-3);
        let cell = self.cells.mean[y / side * self.cells.width + x / side];
        let weight = (value / level).min(1.0).powf(BRIGHT_POWER) / (1.0 + (steps / FLAT).powi(4)) * passes(q, cell) / (side * side) as f32;
        (weight, STEEP_REST * (1.0 + (STEEP / steps).powi(4)))
    }

    /// Sums `add(cell, x, y, values, logarithms of the rows)` over the pixels whose marks lie within `allowed`.
    fn collect<const N: usize>(&self, allowed: u8, add: impl Fn(usize, usize, usize, [f32; 3], &Rows) -> [f32; N] + Sync) -> Sums<N> {
        let (w, h, gw, side) = (self.frame.width, self.frame.height, self.cells.width, self.cells.side);
        let mut out = vec![[0f32; N]; gw * self.cells.height];
        out.par_chunks_mut(gw).enumerate().for_each_init(Rows::default, |rows, (cy, row)| {
            rows.read(self.frame, (cy * side).saturating_sub(2)..((cy + 1) * side + 2).min(h));
            for y in (cy * side).max(2)..((cy + 1) * side).min(h - 2) {
                for x in 2..w - 2 {
                    if self.marks[y * w + x] & !allowed != 0 {
                        continue;
                    }
                    let v = self.frame.at(x, y);
                    if v.iter().zip(EVIDENCE_FLOOR).any(|(v, f)| *v < f) || (self.interpolated)(x, y) {
                        continue;
                    }
                    let s = add(cy * gw + x / side, x, y, v, rows);
                    row[x / side].iter_mut().zip(s).for_each(|(o, s)| *o += s);
                }
            }
        });
        out
    }

    fn first(&self, level: f32) -> Sums<4> {
        self.collect(0, |_, x, y, v, rows| {
            let q = rows.at(x, y);
            let (k, limit) = self.weight(rows, x, y, v[2], level);
            let cx = q[1] - q[0];
            [k, k * told(cx, q[2] - q[1] - CROSS * cx, limit), k * (q[1] - LOG_MID), k * cx]
        })
    }

    fn second(&self, level: f32, first: &Sums<4>) -> Sums<8> {
        self.collect(TOP, |cell, x, y, v, rows| {
            let q = rows.at(x, y);
            let (cx, b) = (q[1] - q[0], q[0] - LOG_MID);
            let (mut k, limit) = self.weight(rows, x, y, v[1], level);
            let r = if self.marks[y * self.frame.width + x] == 0 {
                told(cx, q[2] - q[1] - CROSS * cx, limit)
            } else {
                let f = First::new(first[cell]);
                k *= f.weight / (f.weight + HALF_CARRIED);
                f.carried(cx)
            };
            [k, k * cx, k * r, k * b, k * b * b, k * b * cx, k * cx * cx, k * r * r]
        })
    }
}

/// The spread evidence, read at single pixels.
struct Fields<'a> {
    frame: &'a Frame<'a>,
    marks: &'a [u8],
    cells: &'a Cells,
    one: &'a Sums<4>,
    two: &'a Sums<8>,
    /// last measured value of the middle layer
    middle_level: f32,
}

impl Fields<'_> {
    /// Mean logarithms of the 3 × 3 pixels around (x, y) with the same marks and nearly the same middle layer: the
    /// noise of the measured layers must not double in the estimated one.
    fn calm(&self, x: usize, y: usize) -> [f32; 3] {
        let w = self.frame.width;
        let (own, m0) = (self.marks[y * w + x], ln(self.frame.at(x, y)[1]));
        let (mut sum, mut total) = ([0f32; 3], 0f32);
        for yy in y.saturating_sub(1)..(y + 2).min(self.frame.height) {
            for xx in x.saturating_sub(1)..(x + 2).min(w) {
                if self.marks[yy * w + xx] != own {
                    continue;
                }
                let q = self.frame.logs(xx, yy);
                let k = 1.0 / (1.0 + ((q[1] - m0) / 0.04).powi(2));
                sum.iter_mut().zip(q).for_each(|(s, q)| *s += k * q);
                total += k;
            }
        }
        sum.map(|s| s / total)
    }

    /// `x` and `y` of the light at (x, y) with the logarithms `q`, from the evidence on all sides of it alone.
    fn light(&self, x: usize, y: usize, q: [f32; 3]) -> [f32; 2] {
        let (cx, r) = Second::new(blend(self.two, &self.cells.beside(x, y))).relation(q[0] - LOG_MID, false);
        [cx, CROSS * cx + r]
    }

    /// The layers of the marked pixel (x, y).
    fn pixel(&self, x: usize, y: usize) -> [f32; 3] {
        let v = self.frame.at(x, y);
        let marks = self.marks[y * self.frame.width + x];
        let q = v.map(ln);
        let around = self.cells.around(x, y, q);
        let first = First::new(blend(self.one, &around));
        // a clipped layer has at least the value from which it clips
        let least: [f32; 3] = std::array::from_fn(|c| if marks >> c & 1 == 1 { v[c] * ONSET[c] } else { v[c] });
        if marks == MIDDLE {
            let s = self.calm(x, y);
            // the clipped middle layer only bounds x from below; the other two layers give it together with r
            let x = (s[2] - s[0] - first.rest) / (1.0 + CROSS);
            let r = first.relation(q[1] - LOG_MID, x);
            return [v[0], (v[0] * ((s[2] - s[0] - r) / (1.0 + CROSS)).exp()).max(least[1]), v[2]];
        }
        let second = Second::new(blend(self.two, &around));
        let b = q[0] - LOG_MID;
        if marks == TOP {
            let s = self.calm(x, y);
            let mut r = first.relation(q[1] - LOG_MID, q[1] - q[0]);
            let t = ((v[1] / self.middle_level - (1.0 - APPROACH)) / APPROACH).clamp(0.0, 1.0);
            if t > 0.0 {
                r += t * t * (3.0 - 2.0 * t) * (second.top(&first, b, q[1] - LOG_MID) - r);
            }
            return [v[0], v[1], (v[1] * (CROSS * (s[1] - s[0]) + r).exp()).max(least[2])];
        }
        let (cx, r) = second.relation(b, marks & BOTTOM == 0);
        // factors middle / bottom and top / middle of the estimated colour
        let (up, over) = (cx.exp(), (CROSS * cx + r).exp());
        if marks == MIDDLE | TOP {
            let m = (v[0] * up).max(least[1]);
            let cx = cx.max((least[1] / v[0]).ln());
            let r = second.top(&first, b, q[1] - LOG_MID);
            return [v[0], m, (m * (CROSS * cx + r).exp()).max(least[2])];
        }
        if marks == BOTTOM | MIDDLE | TOP {
            let b = least[0].max(least[1] / up).max(least[2] / (up * over));
            return [b, b * up, b * up * over];
        }
        // the bottom layer is clipped while another one measures: from the lowest measured layer
        let m = if marks & MIDDLE == 0 { v[1] } else { (v[2] / over).max(least[1]) };
        let t = if marks & TOP == 0 { v[2] } else { (m * over).max(least[2]) };
        [(m / up).max(least[0]), m, t]
    }
}

pub(crate) fn blend<const N: usize>(field: &Sums<N>, around: &[(usize, f32); 4]) -> [f32; N] {
    let mut out = [0f32; N];
    for (i, k) in around {
        out.iter_mut().zip(&field[*i]).for_each(|(o, v)| *o += k * v);
    }
    out
}
