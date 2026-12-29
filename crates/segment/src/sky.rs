//! Automatic sky selection: weights 0..1 for the sky of a photo, or the answer that there is none.
//!
//! **Model**: EoMT-S, panoptic segmentation of the COCO classes at 640 px (weights MIT,
//! `tue-mps/coco_panoptic_eomt_small_640_2x`; backbone DINOv2-S, Apache-2.0; Kerssies et al., "Your ViT is Secretly an
//! Image Segmentation Model", CVPR 2025), an unchanged ONNX export run by `tract`. The preparation of the picture
//! (long side 640, black at the right and bottom, ImageNet normalisation) is that of the published model. The file is a
//! downloadable module; this crate only reads it.
//!
//! **Method**, in three steps:
//! 1. [`Evidence`]: the semantic inference of MaskFormer (class probability × mask, summed over the queries) for "sky"
//!    and for all classes together. Their quotient, the *share* of the sky, is a soft map of 160 × 160 cells without
//!    the gaps a hard choice of one query per pixel leaves.
//! 2. [`Gate`]: is that a sky at all? Decided by its area, its strength and by how sure the network is in the surest
//!    quarter of it. A network that has to name a featureless picture often says "sky", but never surely.
//! 3. [`refine`]: a cell covers 6 pixels of a 1024 px picture. Around the border of the map each pixel is therefore
//!    compared with the colours of the sky and of the land *near it*; where these two do not differ enough (fog, snow
//!    under clouds) the map of the network stays. Thin dark things (branches, wires) are looked for inside the sky, and
//!    the sky behind trees from its border inwards, but not where the network sees something else behind them.
//!
//! **Measured** (December 2026, M1 Pro, 6 threads, 1024 px long side; 366 pictures, sky found in 216; 66 of the others
//! were chosen for having none: crops of land and fog, blurred pictures, walls and plain gradients): strength of the
//! skies 0.88 to 1.18; certainty 0.83 to 1.00 for skies over a fifth of the picture and 0.60 to 1.00 for smaller ones;
//! most pictures without sky have no cell above one half, the plain or nearly plain ones (grey, gradient, sand) reach
//! 0.53 to 0.84 over the whole picture. One forest with gaps of 0.1 % sky counts as none. Time 0.35 to 0.6 s for the
//! network (more on a busy machine) and 0.15 to 0.6 s for the edges, the most with large trees.
//!
//! **Known limits**: fog filling a valley under a sky is taken for sky; parts of the middle of
//! a very large crown stay land with the sky behind them (see `ROUNDS`), and pale leaves before a white sky pass for it in
//! part; the dark side of the moon and pale things on a pale sky follow the network.
use std::path::Path;

use image::RgbImage;
use rayon::prelude::*;

use crate::model_cache;
use crate::runtime::{Input, Options, Tensor};

/// File of the module (name in the module folder).
pub const MODEL: &str = "eomt-s-coco-640.onnx";
/// Side of the square model input.
pub const INPUT: usize = 640;

/// Columns of the class logits: the 133 classes of COCO panoptic and "no object".
const CLASSES: usize = 134;
/// Column "no object".
const NOTHING: usize = 133;
/// Column of the class "sky-other-merged".
const SKY: usize = 119;
/// Columns of the classes the sky is seen through: flower, net, tree, fence.
const VEIL: [usize; 4] = [88, 94, 116, 117];
/// Columns of the ground, which takes on the colours of the sky (haze, snow, reflections, glare): gravel, playing field,
/// railway, river, road, sand, sea, snow, water, floor, pavement, mountain, grass, dirt, rock.
const GROUND: [usize; 15] = [90, 97, 98, 99, 100, 102, 103, 105, 113, 122, 123, 124, 125, 126, 130];
/// Side of the mask logits.
const GRID: usize = 160;
/// Input pixels per mask cell.
const CELL: f32 = (INPUT / GRID) as f32;

/// Smallest sky, as a share of the picture (measured: gaps of a forest 0.003 are found, 0.001 is not worth a mask).
const MIN_AREA: f32 = 0.002;
/// Smallest mean strength of the sky (measured: skies from 0.94).
const MIN_STRENGTH: f32 = 0.8;
/// Certainty needed by a tiny sky, whose cells all lie at its border (measured: from 0.61) …
const CERTAINTY_SMALL: f32 = 0.58;
/// … and by one of [`LARGE`] and more; in between the limit rises evenly. False skies are plain pictures, taken for
/// sky as a whole (measured: up to 0.84 at 100 %). A sky beside other things may be less sure: blurred, burnt out or
/// black skies of 24 to 32 % reach 0.83 to 0.87, the limit is 0.73 to 0.77 there.
const CERTAINTY_LARGE: f32 = 0.88;
/// Share of the picture of a large sky.
const LARGE: f32 = 0.5;

/// What decides whether the picture has a sky at all.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gate {
    /// share of the picture where "sky" outweighs all other classes together
    pub area: f32,
    /// mean strength of "sky" there (1: one query is sure of class and mask)
    pub strength: f32,
    /// mean share of "sky" among all classes in the surest quarter of that area
    pub certainty: f32,
}

impl Gate {
    /// Is there a sky?
    pub fn passes(&self) -> bool {
        let needed = CERTAINTY_SMALL + (CERTAINTY_LARGE - CERTAINTY_SMALL) * (self.area / LARGE).min(1.0);
        self.area >= MIN_AREA && self.strength >= MIN_STRENGTH && self.certainty >= needed
    }
}

/// Result of [`find`].
#[derive(Clone, Debug)]
pub struct Found {
    /// weights 0..1 in the size of the picture, row-major; `None`: no sky
    pub weights: Option<Vec<f32>>,
    /// where the colours of the picture may decide, 0..1, same size (for [`crate::sky_edges`]); empty without a sky
    pub open: Vec<f32>,
    /// measured values for the log
    pub note: String,
    pub gate: Gate,
}

/// Finds the sky of an upright 8-bit sRGB picture (any size; the app passes 1024 px). `models` is the folder of the
/// module. `step` is told each [`crate::Step`] before it begins ([`crate::Step::Load`] only when the model is not kept
/// from an earlier call); its answer `false` stops with [`crate::CANCELLED`].
pub fn find(models: &Path, img: &RgbImage, step: &mut dyn FnMut(crate::Step) -> bool) -> Result<Found, String> {
    if img.width() == 0 || img.height() == 0 {
        return Err("empty image".into());
    }
    let file = models.join(MODEL);
    let (inputs, options) = ([Input::Shape(vec![1, 3, INPUT, INPUT])], Options::default());
    if !model_cache::contains(&file, &inputs, options) && !step(crate::Step::Load) {
        return Err(crate::CANCELLED.into());
    }
    let model = model_cache::get(&file, &inputs, options)?;
    if !step(crate::Step::Run) {
        return Err(crate::CANCELLED.into());
    }
    let t = std::time::Instant::now();
    let content = content_size(img.width(), img.height());
    let out = model.run(vec![Tensor::new([1, 3, INPUT, INPUT], network_input(img, content))?])?;
    let network = t.elapsed();
    let [classes, masks] = out.as_slice() else { return Err(format!("sky model with {} outputs", out.len())) };
    let evidence = Evidence::read(classes, masks, content)?;
    let gate = evidence.gate();
    let (weights, open) = match gate.passes().then(|| refine_open(img, &evidence)) {
        Some((w, o)) => (Some(w), o),
        None => (None, Vec::new()),
    };
    let note = format!(
        "sky {}, area {:.1} %, strength {:.2}, certainty {:.2}, network {} ms, edges {} ms",
        if weights.is_some() { "found" } else { "none" },
        gate.area * 100.0,
        gate.strength,
        gate.certainty,
        network.as_millis(),
        (t.elapsed() - network).as_millis()
    );
    Ok(Found { weights, open, note, gate })
}

/// Size of the picture inside the model input: long side [`INPUT`], aspect kept.
fn content_size(w: u32, h: u32) -> (usize, usize) {
    let scale = INPUT as f64 / w.max(h).max(1) as f64;
    let side = |v: u32| ((v as f64 * scale).round() as usize).clamp(1, INPUT);
    (side(w), side(h))
}

/// Model input: the picture at the top left, the rest black, normalised with the ImageNet mean and deviation.
fn network_input(img: &RgbImage, (cw, ch): (usize, usize)) -> Vec<f32> {
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const STD: [f32; 3] = [0.229, 0.224, 0.225];
    let small = image::imageops::resize(img, cw as u32, ch as u32, image::imageops::FilterType::Triangle);
    let mut data = Vec::with_capacity(3 * INPUT * INPUT);
    for c in 0..3 {
        data.resize((c + 1) * INPUT * INPUT, -MEAN[c] / STD[c]);
        let plane = &mut data[c * INPUT * INPUT..];
        for (x, y, p) in small.enumerate_pixels() {
            plane[y as usize * INPUT + x as usize] = (p[c] as f32 / 255.0 - MEAN[c]) / STD[c];
        }
    }
    data
}

/// The network's opinion on "sky" per mask cell of the picture (padding left out).
struct Evidence {
    /// cells
    w: usize,
    h: usize,
    /// size of the picture in cells (not whole)
    extent: (f32, f32),
    /// Σ over the queries: probability of "sky" × mask
    strength: Vec<f32>,
    /// `strength` as a share of the same sum over all classes, 0..1
    share: Vec<f32>,
    /// the same for the classes of [`VEIL`]
    veil: Vec<f32>,
    /// the same for the classes of [`GROUND`]
    ground: Vec<f32>,
}

impl Evidence {
    fn read(classes: &Tensor, masks: &Tensor, (cw, ch): (usize, usize)) -> Result<Evidence, String> {
        let queries = classes.data.len() / CLASSES;
        if queries == 0 || classes.shape != [1, queries, CLASSES] || masks.shape != [1, queries, GRID, GRID] {
            return Err(format!("unexpected sky model output {:?} {:?}", classes.shape, masks.shape));
        }
        if classes.data.iter().chain(&masks.data).any(|v| !v.is_finite()) {
            return Err("sky model output not finite".into());
        }
        let extent = (cw as f32 / CELL, ch as f32 / CELL);
        // a last cell mostly filled with padding says nothing about the picture
        let cells = |e: f32| (e.round() as usize).clamp(1, GRID);
        let (w, h) = (cells(extent.0), cells(extent.1));
        let mut strength = vec![0.0f32; w * h];
        let mut veil = vec![0.0f32; w * h];
        let mut ground = vec![0.0f32; w * h];
        let mut total = vec![0.0f32; w * h];
        for (logits, mask) in classes.data.chunks_exact(CLASSES).zip(masks.data.chunks_exact(GRID * GRID)) {
            let top = logits.iter().copied().fold(f32::MIN, f32::max);
            let sum: f32 = logits.iter().map(|v| (v - top).exp()).sum();
            let of = |classes: &[usize]| classes.iter().map(|&c| (logits[c] - top).exp()).sum::<f32>() / sum;
            let (sky, through, below) = (of(&[SKY]), of(&VEIL), of(&GROUND));
            let any = 1.0 - (logits[NOTHING] - top).exp() / sum;
            if any < 1e-4 {
                continue;
            }
            for y in 0..h {
                for x in 0..w {
                    let m = 1.0 / (1.0 + (-mask[y * GRID + x]).exp());
                    strength[y * w + x] += sky * m;
                    veil[y * w + x] += through * m;
                    ground[y * w + x] += below * m;
                    total[y * w + x] += any * m;
                }
            }
        }
        // cells no query claims stay near 0 instead of dividing two tiny numbers
        let part = |v: &[f32]| v.iter().zip(&total).map(|(v, t)| (v / t.max(0.1)).min(1.0)).collect();
        let (share, veil, ground) = (part(&strength), part(&veil), part(&ground));
        Ok(Evidence { w, h, extent, strength, share, veil, ground })
    }

    fn gate(&self) -> Gate {
        let mut sky: Vec<(f32, f32)> = self.share.iter().copied().zip(self.strength.iter().copied()).filter(|c| c.0 > 0.5).collect();
        if sky.is_empty() {
            return Gate::default();
        }
        sky.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let n = sky.len() as f32;
        let surest = &sky[..sky.len().div_ceil(4)];
        Gate {
            area: n / self.share.len() as f32,
            strength: sky.iter().map(|c| c.1).sum::<f32>() / n,
            certainty: surest.iter().map(|c| c.0).sum::<f32>() / surest.len() as f32,
        }
    }
}

/// Rise from 0 at `lo` to 1 at `hi` without corners.
pub(crate) fn ramp(v: f32, lo: f32, hi: f32) -> f32 {
    let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A coarse map over the picture, read between its cells.
pub(crate) struct Coarse<'a, const N: usize> {
    pub w: usize,
    pub h: usize,
    /// cells per pixel
    pub step: (f32, f32),
    pub data: &'a [[f32; N]],
}

impl<const N: usize> Coarse<'_, N> {
    pub fn at(&self, x: usize, y: usize) -> [f32; N] {
        let place = |p: usize, step: f32, n: usize| {
            let f = ((p as f32 + 0.5) * step - 0.5).clamp(0.0, (n - 1) as f32);
            let i = f as usize;
            (i, (i + 1).min(n - 1), f - i as f32)
        };
        let (x0, x1, tx) = place(x, self.step.0, self.w);
        let (y0, y1, ty) = place(y, self.step.1, self.h);
        let (a, b) = (&self.data[y0 * self.w + x0], &self.data[y0 * self.w + x1]);
        let (c, d) = (&self.data[y1 * self.w + x0], &self.data[y1 * self.w + x1]);
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * tx;
            let bottom = c[i] + (d[i] - c[i]) * tx;
            top + (bottom - top) * ty
        })
    }
}

/// Smallest (`f32::min`) or largest (`f32::max`) value within `r` cells in each direction.
pub(crate) fn extreme(src: &[f32], w: usize, h: usize, r: usize, pick: fn(f32, f32) -> f32) -> Vec<f32> {
    let mut rows = vec![0.0; w * h];
    for y in 0..h {
        let line = &src[y * w..(y + 1) * w];
        for x in 0..w {
            rows[y * w + x] = line[x.saturating_sub(r)..(x + r + 1).min(w)].iter().copied().fold(line[x], pick);
        }
    }
    let mut out = rows.clone();
    for y in 0..h {
        for k in y.saturating_sub(r)..(y + r + 1).min(h) {
            for (o, v) in out[y * w..(y + 1) * w].iter_mut().zip(&rows[k * w..(k + 1) * w]) {
                *o = pick(*o, *v);
            }
        }
    }
    out
}

/// Pixels per block side of the colour statistics.
pub(crate) const BLOCK: usize = 4;
/// Weighted sums of a block: weight, r, g, b, |rgb|².
pub(crate) type Sums = [f32; 5];

/// Sums over windows of `2r + 1` blocks.
fn window_sums(src: &[Sums], w: usize, h: usize, r: usize) -> Vec<Sums> {
    let pass = |src: &[Sums], n: usize, lines: usize, at: &dyn Fn(usize, usize) -> usize| {
        let mut out = vec![[0.0f32; 5]; src.len()];
        for l in 0..lines {
            // f64: a running sum must come back to zero after a bright part
            let mut sum = [0.0f64; 5];
            for i in 0..r.min(n) {
                (0..5).for_each(|c| sum[c] += src[at(l, i)][c] as f64);
            }
            for i in 0..n {
                if i + r < n {
                    (0..5).for_each(|c| sum[c] += src[at(l, i + r)][c] as f64);
                }
                if i > r {
                    (0..5).for_each(|c| sum[c] -= src[at(l, i - r - 1)][c] as f64);
                }
                out[at(l, i)] = sum.map(|v| v as f32);
            }
        }
        out
    };
    let rows = pass(src, w, h, &|l, i| l * w + i);
    pass(&rows, h, w, &|l, i| i * w + l)
}

/// Local mean colour and spread (r, g, b, deviation) of the weighted pixels: the narrowest window with enough of them
/// counts most, wider ones fill in where there are few.
pub(crate) fn local_colour(sums: &[Sums], w: usize, h: usize) -> Vec<[f32; 4]> {
    let long = w.max(h);
    let whole = sums.iter().fold([0.0f64; 5], |mut a, s| {
        (0..5).for_each(|c| a[c] += s[c] as f64);
        a
    });
    let n = whole[0].max(1e-6);
    let mut mean = vec![whole.map(|v| (v / n) as f32); w * h];
    for r in [long / 5, long / 16, long / 50] {
        let r = r.max(1);
        // as many pixels as this share of the window outweigh the wider window
        let enough = 0.05 * ((2 * r + 1) * (2 * r + 1) * BLOCK * BLOCK) as f32;
        for (m, s) in mean.iter_mut().zip(window_sums(sums, w, h, r)) {
            *m = std::array::from_fn(|c| (s[c].max(0.0) + enough * m[c]) / (s[0].max(0.0) + enough));
        }
    }
    mean.iter()
        .map(|m| {
            let var = m[4] - m[1] * m[1] - m[2] * m[2] - m[3] * m[3];
            [m[1], m[2], m[3], var.max(0.0).sqrt()]
        })
        .collect()
}

fn distance(a: [f32; 3], b: [f32; 4]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Radius of [`thin_dark`]: things up to twice as wide count as thin (share of the long side; 6 px of 1024).
const THIN_RADIUS: f32 = 0.006;
/// How much darker than the sky around it a thin thing starts, and how far it is followed (share of the brightness).
const THIN_START: f32 = 0.18;
const THIN_FOLLOW: f32 = 0.08;
/// Length from which a thin thing counts without touching the land (share of the long side: wires, not birds or the
/// dark gaps between small clouds).
const THIN_LENGTH: f32 = 1.0 / 16.0;

/// Thin dark things in front of the sky: branches, wires, masts. They stand out against a closing of the brightness
/// (which fills everything dark and narrow; clouds are wider than that) and must reach the land or be long. The pixels
/// around them are marked too: their edges are mixed with the sky.
fn thin_dark(luma: &[f32], share: &[f32], w: usize, h: usize) -> Vec<bool> {
    let long = w.max(h) as f32;
    let r = ((long * THIN_RADIUS).round() as usize).max(2);
    // without bright points first: the dark between two stars is no thing
    let calm = extreme(&extreme(luma, w, h, 2, f32::min), w, h, 2, f32::max);
    let closed = extreme(&extreme(&calm, w, h, r, f32::max), w, h, r, f32::min);
    // relative to the brightness, except in a night sky: its noise is no thing
    let depth: Vec<f32> = closed.iter().zip(luma).map(|(c, l)| (c - l) / c.max(0.35)).collect();
    let around = |i: usize| {
        let (x, y) = (i % w, i / w);
        (y.saturating_sub(1)..(y + 2).min(h)).flat_map(move |y| (x.saturating_sub(1)..(x + 2).min(w)).map(move |x| y * w + x))
    };
    let mut out = vec![false; w * h];
    let mut seen = vec![false; w * h];
    for start in 0..w * h {
        if seen[start] || depth[start] < THIN_START || share[start] < 0.5 {
            continue;
        }
        seen[start] = true;
        let mut thing = vec![start];
        let (mut left, mut right, mut top, mut bottom) = (w, 0, h, 0);
        let mut grounded = false;
        let mut next = 0;
        while next < thing.len() {
            let i = thing[next];
            next += 1;
            (left, right) = (left.min(i % w), right.max(i % w));
            (top, bottom) = (top.min(i / w), bottom.max(i / w));
            if share[i] < 0.5 {
                grounded = true;
                continue;
            }
            for k in around(i) {
                if !seen[k] && depth[k] >= THIN_FOLLOW {
                    seen[k] = true;
                    thing.push(k);
                }
            }
        }
        if grounded || (right - left).max(bottom - top) as f32 >= long * THIN_LENGTH {
            thing.into_iter().flat_map(around).for_each(|k| out[k] = true);
        }
    }
    out
}

/// Rounds of [`refine`] at most: after each one the sky found so far gives the colours for the next, [`GROWTH`] blocks
/// further (together half of a 1024 px picture). After the first [`SETTLED`] ones only crowns go on ([`CROWN`]) and all
/// other weights stay: there every further round of colours made more of a valley of fog and of a dark blurred
/// background sky, although nothing grew.
const ROUNDS: usize = 24;
const SETTLED: usize = 9;
/// Share of [`VEIL`] from which on a pixel belongs to a crown, 0.2 more: fully.
const CROWN: f32 = 0.7;
/// Weight that counts as a gap deep in a crown: sunlit leaves before a white sky reach half weights everywhere.
const GAP: f32 = 0.7;
const GROWTH: usize = 5;
/// Beyond the border of the map the colours decide only where the network has doubts (a share of the sky above this)
/// or sees something with gaps ([`VEIL`]): the sky behind a bare tree is part of the "tree" for it. A facade, snow or
/// water in the colour of the sky stays land.
const DOUBT: f32 = 0.03;
/// Share of sky around a block (5 × 5 blocks) from which on it grows further: scattered bright twigs are no way to the
/// bright ground behind the same tree.
const DENSE: f32 = 0.05;

/// The share of the sky at a pixel, its smallest and largest value in the cells around, and the shares of the things
/// with gaps and of the ground.
#[derive(Clone, Copy)]
struct Prior {
    share: f32,
    inner: f32,
    outer: f32,
    veil: f32,
    ground: f32,
}

impl Prior {
    /// 1 well inside the sky of the network
    fn inside(self) -> f32 {
        ramp(self.inner, 0.7, 0.95)
    }
    /// 1 inside and next to it, 0 from two cells on
    fn near(self) -> f32 {
        ramp(self.outer, 0.05, 0.4)
    }
    /// May the colours call this sky? 1 beside the sky of the network and where it sees nothing against it; 0 where that
    /// outweighs the sky. Against it is the ground: a mountain in the fog (0.8 against 0.2). Openings of buildings stay
    /// free, what looks like the sky in them mostly is the sky. Behind things with gaps everything else is against it:
    /// a bright path behind a bare tree (0.35 against 0.05), the sky there leaves less than 0.1 for others.
    fn free(self) -> f32 {
        let other = (1.0 - self.share - self.veil).max(0.0);
        let against = self.ground + (other - self.ground).max(0.0) * ramp(self.veil, 0.3, 0.6);
        ramp(self.outer, 0.2, 0.3).max(1.0 - ramp(against - self.share, 0.1, 0.3))
    }
}

/// The picture during [`refine`]: per pixel, and blocks of [`BLOCK`] pixels.
struct Picture {
    w: usize,
    bw: usize,
    bh: usize,
    colour: Vec<[f32; 3]>,
    prior: Vec<Prior>,
    thin: Vec<bool>,
}

impl Picture {
    fn block(&self, i: usize) -> usize {
        i / self.w / BLOCK * self.bw + i % self.w / BLOCK
    }

    /// Reads a map of the blocks at pixel `i`.
    fn between<const N: usize>(&self, map: &[[f32; N]], i: usize) -> [f32; N] {
        let step = 1.0 / BLOCK as f32;
        Coarse { w: self.bw, h: self.bh, step: (step, step), data: map }.at(i % self.w, i / self.w)
    }

    /// [`local_colour`] of the pixels `keep` names; `None`: there are none.
    fn colours(&self, keep: impl Fn(usize) -> bool + Sync) -> Option<Vec<[f32; 4]>> {
        let mut sums = vec![[0.0f32; 5]; self.bw * self.bh];
        // a row of blocks per task
        sums.par_chunks_mut(self.bw).zip(self.colour.par_chunks(self.w * BLOCK)).enumerate().for_each(|(row, (sums, colour))| {
            for (k, c) in colour.iter().enumerate().filter(|(k, _)| keep(row * self.w * BLOCK + *k)) {
                add(&mut sums[k % self.w / BLOCK], [1.0, c[0], c[1], c[2], c[0] * c[0] + c[1] * c[1] + c[2] * c[2]]);
            }
        });
        sums.iter().any(|s| s[0] > 0.0).then(|| local_colour(&sums, self.bw, self.bh))
    }

    /// The first colours of the sky: well inside it. A sky in small gaps has no inside; there the brighter half of what
    /// the network calls sky counts, the darker one being the twigs in front.
    fn first_sky(&self, luma: &[f32]) -> Option<Vec<[f32; 4]>> {
        let likely = |i: usize| self.prior[i].share > 0.5 && !self.thin[i];
        let inside = |i: usize| self.prior[i].inside() > 0.9 && !self.thin[i];
        let (mut n, mut sum, mut core) = (0usize, 0.0f64, 0usize);
        for i in (0..luma.len()).filter(|&i| likely(i)) {
            (n, sum, core) = (n + 1, sum + luma[i] as f64, core + inside(i) as usize);
        }
        if core * 10 >= n {
            return self.colours(inside);
        }
        let middle = (sum / n.max(1) as f64) as f32;
        self.colours(|i| likely(i) && luma[i] >= middle)
    }
}

fn add(sums: &mut Sums, v: Sums) {
    sums.iter_mut().zip(v).for_each(|(s, v)| *s += v);
}

/// Weights in the size of the picture: the map of the network, its border drawn by the colours of the picture.
#[cfg(test)]
fn refine(img: &RgbImage, e: &Evidence) -> Vec<f32> {
    refine_open(img, e).0
}

/// The weights, and where the colours had a say in them (1: fully).
fn refine_open(img: &RgbImage, e: &Evidence) -> (Vec<f32>, Vec<f32>) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let (inner, outer) = (extreme(&e.share, e.w, e.h, 1, f32::min), extreme(&e.share, e.w, e.h, 2, f32::max));
    let cells: Vec<[f32; 5]> = (0..e.share.len()).map(|i| [e.share[i], inner[i], outer[i], e.veil[i], e.ground[i]]).collect();
    let cells = Coarse { w: e.w, h: e.h, step: (e.extent.0 / w as f32, e.extent.1 / h as f32), data: &cells };
    let prior: Vec<Prior> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let [share, inner, outer, veil, ground] = cells.at(i % w, i / w);
            Prior { share, inner, outer, veil, ground }
        })
        .collect();
    let colour: Vec<[f32; 3]> = img.pixels().map(|p| p.0.map(|v| v as f32 / 255.0)).collect();
    let luma: Vec<f32> = colour.iter().map(|c| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]).collect();
    let share: Vec<f32> = prior.iter().map(|p| p.share).collect();
    let thin = thin_dark(&luma, &share, w, h);
    let pic = Picture { w, bw: w.div_ceil(BLOCK), bh: h.div_ceil(BLOCK), colour, prior, thin };

    let blocks = pic.bw * pic.bh;
    // blocks the colours decide in, and those they may decide in once the sky has come near:
    // early, and late
    let (mut open, mut doubt, mut crown) = (vec![false; blocks], vec![false; blocks], vec![false; blocks]);
    for (i, p) in pic.prior.iter().enumerate() {
        let k = pic.block(i);
        let free = p.free() > 0.5;
        open[k] |= free && p.near() > 0.0;
        doubt[k] |= free && (p.share > DOUBT || p.veil > 0.5);
        crown[k] |= free && p.veil > CROWN;
    }
    let mut weights: Vec<f32> = pic.prior.iter().map(|p| p.inside()).collect();
    let Some(mut sky) = pic.first_sky(&luma) else { return (weights, vec![0.0; w * h]) };
    let mut may = vec![0.0f32; w * h];
    let mut settled: Option<(Vec<f32>, Vec<f32>)> = None;
    for round in 1..=ROUNDS {
        // the land without the sky seen through it
        let land = pic.colours(|i| {
            pic.prior[i].share < 0.2 && {
                let s = pic.between(&sky, i);
                distance(pic.colour[i], s) > 0.06 + 2.0 * s[3]
            }
        });
        // the weights fade out where the growth stopped instead of ending at a block
        let counts: Vec<Sums> = open.iter().map(|&o| [o as u8 as f32, 1.0, 0.0, 0.0, 0.0]).collect();
        let reach: Vec<[f32; 1]> = window_sums(&counts, pic.bw, pic.bh, GROWTH)
            .iter()
            .map(|s| [(2.0 * s[0] / s[1].max(1.0) - 1.0).clamp(0.0, 1.0)])
            .collect();
        weights.par_iter_mut().zip(&mut may).enumerate().for_each(|(i, (weight, may))| {
            let p = pic.prior[i];
            let known = ramp(p.share.max(p.veil), 0.0, 0.1) * p.free();
            let here = p.near().max(pic.between(&reach, i)[0]);
            *may = if open[pic.block(i)] { known * here } else { 0.0 };
            *weight = if !open[pic.block(i)] {
                0.0
            } else if p.inside() >= 1.0 && !pic.thin[i] {
                1.0
            } else {
                let by_network = ramp(p.share, 0.2, 0.8);
                let w = match &land {
                    Some(land) => by_colours(pic.colour[i], pic.between(&sky, i), pic.between(land, i), by_network),
                    None => by_network,
                };
                // snow or a facade like the sky, right beside it: the network is sure of these. Half a cell beyond a
                // sharp border the share is still 0.1, there the colours decide
                let w = w.min(ramp(p.share.max(p.veil), 0.0, 0.1)) * p.free();
                let inside = if pic.thin[i] { 0.0 } else { p.inside() };
                (w + (1.0 - w) * inside) * here
            };
        });
        if round == SETTLED {
            settled = Some((weights.clone(), may.clone()));
        } else if let Some((w, m)) = &settled {
            for (i, p) in pic.prior.iter().enumerate() {
                let t = ramp(p.veil, CROWN, CROWN + 0.2);
                weights[i] = w[i] + (weights[i] - w[i]) * t;
                may[i] = m[i] + (may[i] - m[i]) * t;
            }
        }
        if round == ROUNDS {
            break;
        }
        let mut found: Vec<Sums> = vec![[0.0; 5]; blocks];
        weights.iter().enumerate().for_each(|(i, &w)| add(&mut found[pic.block(i)], [if round < SETTLED { w } else { (w > GAP) as u8 as f32 }, 1.0, 0.0, 0.0, 0.0]));
        let found: Vec<f32> = window_sums(&found, pic.bw, pic.bh, 2).iter().map(|s| (s[0] > DENSE * s[1]) as u8 as f32).collect();
        let mut grown = false;
        for ((o, d), beside) in open.iter_mut().zip(if round < SETTLED { &doubt } else { &crown }).zip(extreme(&found, pic.bw, pic.bh, GROWTH, f32::max)) {
            if !*o && *d && beside > 0.0 {
                (*o, grown) = (true, true);
            }
        }
        if !grown && round > 2 {
            break;
        }
        sky = pic.colours(|i| weights[i] > 0.9).unwrap_or(sky);
    }
    (weights, may)
}

/// Weight of a pixel between the colours of the sky and of the land near it. The less these two differ, measured by
/// the spread of the sky, the more `by_network` counts.
fn by_colours(pixel: [f32; 3], sky: [f32; 4], land: [f32; 4], by_network: f32) -> f32 {
    let apart = distance([land[0], land[1], land[2]], sky);
    let near = 0.02 + 1.5 * sky[3];
    // a pixel mostly land counts as land: no bright rim along dark things
    let far = (0.6 * apart).max(near + 0.03);
    let by_colour = 1.0 - ((distance(pixel, sky) - near) / (far - near)).clamp(0.0, 1.0);
    let mut trust = ramp(apart / (sky[3] + 0.02), 2.0, 5.0);
    if by_colour < by_network {
        // a cloud differs from the blue around it too, but not towards the land
        let towards: f32 = (0..3).map(|c| (pixel[c] - sky[c]) * (land[c] - sky[c])).sum::<f32>() / (apart * apart).max(1e-6);
        trust *= ramp(towards, 0.0, 0.2);
    }
    by_network + (by_colour - by_network) * trust
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Class and mask logits of a network with these queries: (class, its probability, mask per cell x, y).
    type Query<'a> = (usize, f32, &'a dyn Fn(usize, usize) -> bool);

    fn output(queries: &[Query]) -> (Tensor, Tensor) {
        let (mut classes, mut masks) = (Vec::new(), Vec::new());
        for (class, p, mask) in queries {
            let mut l = vec![-20.0f32; CLASSES];
            l[NOTHING] = (1.0 - p).max(1e-9).ln();
            l[*class] = p.ln();
            classes.extend(l);
            masks.extend((0..GRID * GRID).map(|i| if mask(i % GRID, i / GRID) { 8.0 } else { -8.0 }));
        }
        (Tensor::new([1, queries.len(), CLASSES], classes).unwrap(), Tensor::new([1, queries.len(), GRID, GRID], masks).unwrap())
    }

    fn evidence(img: &RgbImage, queries: &[Query]) -> Evidence {
        let (c, m) = output(queries);
        Evidence::read(&c, &m, content_size(img.width(), img.height())).unwrap()
    }

    /// Sky getting brighter downwards over dark land from row `ground` on.
    fn landscape(w: u32, h: u32, ground: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |_, y| if y < ground { image::Rgb([60 + (y / 3) as u8, 110 + (y / 4) as u8, 200]) } else { image::Rgb([50, 60, 30]) })
    }

    const GRASS: usize = 125;

    #[test]
    fn input_keeps_the_aspect_and_pads_black() {
        assert_eq!(content_size(1024, 683), (640, 427));
        assert_eq!(content_size(300, 600), (320, 640));
        assert_eq!(content_size(4000, 1), (640, 1));
        let img = RgbImage::from_pixel(64, 32, image::Rgb([255; 3]));
        let d = network_input(&img, content_size(64, 32));
        assert_eq!(d.len(), 3 * INPUT * INPUT);
        assert!((d[0] - (1.0 - 0.485) / 0.229).abs() < 1e-5);
        assert!((d[INPUT * INPUT - 1] + 0.485 / 0.229).abs() < 1e-5);
    }

    #[test]
    fn a_sky_passes_and_ends_at_the_land() {
        let img = landscape(640, 480, 243);
        let e = evidence(&img, &[(SKY, 0.99, &|_, y| y < 60), (GRASS, 0.99, &|_, y| y >= 60)]);
        let g = e.gate();
        assert!(g.passes(), "{g:?}");
        assert!((g.area - 0.5).abs() < 0.01);
        let w = refine(&img, &e);
        // closed up to the border of the picture and to the skyline, which lies beside the border of the cells
        for x in [0, 1, 320, 638, 639] {
            assert!((0..242).all(|y| w[y * 640 + x] > 0.95), "gap in column {x}");
            assert!((244..480).all(|y| w[y * 640 + x] < 0.05), "land in column {x}");
        }
    }

    #[test]
    fn wires_and_branches_are_left_out_and_dark_clouds_stay() {
        let mut img = landscape(640, 480, 240);
        // a wire across, a branch from the land, a bird, a wide dark cloud
        (0..640).for_each(|x| img.put_pixel(x, 60, image::Rgb([20, 20, 20])));
        (100..240).for_each(|y| (300..303).for_each(|x| img.put_pixel(x, y, image::Rgb([25, 20, 15]))));
        (0..4).for_each(|x| img.put_pixel(500 + x, 150, image::Rgb([20, 20, 20])));
        for (x, y) in (100..200).flat_map(|x| (90..140).map(move |y| (x, y))) {
            img.put_pixel(x, y, image::Rgb([70, 80, 100]));
        }
        let w = refine(&img, &evidence(&img, &[(SKY, 0.99, &|_, y| y < 60), (GRASS, 0.99, &|_, y| y >= 60)]));
        let at = |x: usize, y: usize| w[y * 640 + x];
        assert!(at(10, 60) < 0.2 && at(400, 60) < 0.2 && at(639, 60) < 0.2, "wire");
        assert!(at(10, 57) > 0.95 && at(10, 63) > 0.95, "beside the wire");
        assert!(at(301, 110) < 0.2 && at(301, 200) < 0.2, "branch");
        assert!(at(297, 150) > 0.95 && at(306, 150) > 0.95, "beside the branch");
        assert!(at(501, 150) > 0.95, "bird");
        assert!(at(150, 115) > 0.95 && at(101, 91) > 0.95, "cloud");
    }

    #[test]
    fn a_starry_sky_has_no_holes() {
        let mut img = RgbImage::from_fn(640, 480, |_, y| if y < 240 { image::Rgb([22, 24, 34]) } else { image::Rgb([4, 4, 4]) });
        for (x, y) in (0..80).flat_map(|x| (0..28).map(move |y| (x * 8, y * 8))) {
            let v = 90 + ((x * 7 + y * 13) % 160) as u8;
            [(0, 0), (1, 0), (0, 1)].into_iter().for_each(|(a, b)| img.put_pixel(x + a, y + b, image::Rgb([v; 3])));
        }
        let w = refine(&img, &evidence(&img, &[(SKY, 0.99, &|_, y| y < 60), (GRASS, 0.99, &|_, y| y >= 60)]));
        assert!(w[..640 * 215].iter().all(|v| *v > 0.95));
    }

    #[test]
    fn sky_behind_a_tree_is_found_and_a_wall_of_its_colour_is_not() {
        // twigs every 12 px over the right half of the sky; the network sees one closed thing there
        let mut img = landscape(640, 480, 240);
        for (x, y) in (320..640).flat_map(|x| (0..240).map(move |y| (x, y))) {
            if x % 12 < 4 {
                img.put_pixel(x, y, image::Rgb([40, 30, 20]));
            }
        }
        let gap = |class: usize| {
            let w = refine(&img, &evidence(&img, &[(SKY, 0.99, &|x, y| x < 80 && y < 60), (class, 0.99, &|x, y| x >= 80 && y < 60), (GRASS, 0.99, &|_, y| y >= 60)]));
            assert!(w[100 * 640 + 385] < 0.2, "twig");
            w[100 * 640 + 392]
        };
        const TREE: usize = 116;
        const HOUSE: usize = 91;
        assert!(gap(TREE) > 0.9);
        assert!(gap(HOUSE) < 0.05);
    }

    #[test]
    fn fog_on_a_mountain_is_no_sky_and_an_opening_is() {
        // a patch in the colour of the sky, away from it; the network has its doubts there
        let patch = |x: u32, y: u32| (200..440).contains(&x) && (220..320).contains(&y);
        let img = RgbImage::from_fn(640, 480, |x, y| if y < 120 || patch(x, y) { image::Rgb([150, 155, 170]) } else { image::Rgb([40, 45, 60]) });
        let doubt = |x: usize, y: usize| (50..110).contains(&x) && (55..80).contains(&y);
        let seen_as = |class: usize| {
            let w = refine(&img, &evidence(&img, &[(SKY, 0.99, &|_, y| y < 30), (SKY, 0.17, &doubt), (class, 0.99, &|x, y| y >= 30 && !doubt(x, y)), (class, 0.83, &doubt)]));
            assert!(w[60 * 640 + 320] > 0.95);
            w[270 * 640 + 320]
        };
        const MOUNTAIN: usize = 124;
        const HOUSE: usize = 129;
        assert!(seen_as(MOUNTAIN) < 0.1, "fog {}", seen_as(MOUNTAIN));
        assert!(seen_as(HOUSE) > 0.5, "opening {}", seen_as(HOUSE));
    }

    #[test]
    fn bright_ground_behind_a_tree_is_no_sky() {
        // twigs all over; behind them the sky down to row 110, dark wood with bright specks, a bright path
        let img = RgbImage::from_fn(640, 480, |x, y| {
            let bright = y < 110 || (170..250).contains(&y) || (x % 16 >= 13 && y % 16 >= 13);
            if x % 16 >= 6 && bright { image::Rgb([215, 220, 228]) } else { image::Rgb([50, 45, 35]) }
        });
        let w = refine(&img, &evidence(&img, &[(SKY, 0.99, &|_, y| y < 20), (116, 0.99, &|_, y| y >= 20)]));
        let mean = |rows: std::ops::Range<usize>| rows.clone().map(|y| w[y * 640 + 332]).sum::<f32>() / rows.len() as f32;
        assert!(mean(85..105) > 0.8, "gaps below the sky {}", mean(85..105));
        assert!(mean(180..240) < 0.05, "path {}", mean(180..240));
    }

    #[test]
    fn land_like_the_sky_follows_the_network() {
        // fog: the colours say nothing
        let img = RgbImage::from_pixel(640, 480, image::Rgb([190, 192, 195]));
        let w = refine(&img, &evidence(&img, &[(SKY, 0.99, &|_, y| y < 60), (GRASS, 0.99, &|_, y| y >= 60)]));
        assert!(w[200 * 640 + 320] > 0.95 && w[280 * 640 + 320] < 0.05);
    }

    #[test]
    fn no_sky_is_no_sky() {
        let img = landscape(640, 480, 240);
        // nothing named sky
        assert!(!evidence(&img, &[(GRASS, 0.99, &|_, _| true)]).gate().passes());
        // no query sure of anything
        assert!(!evidence(&img, &[(SKY, 0.05, &|_, _| true)]).gate().passes());
        // sky and something else claim the same plain picture (measured on a grey area)
        let g = evidence(&img, &[(SKY, 0.88, &|_, _| true), (GRASS, 0.7, &|_, _| true)]).gate();
        assert!(g.area > 0.99 && !g.passes(), "{g:?}");
        // a few cells
        assert!(!evidence(&img, &[(SKY, 0.99, &|x, y| x < 4 && y < 4), (GRASS, 0.99, &|_, y| y >= 4)]).gate().passes());
    }

    #[test]
    fn certainty_grows_with_the_area() {
        let gate = |area, certainty| Gate { area, strength: 1.0, certainty }.passes();
        assert!(gate(0.005, 0.62) && !gate(0.005, 0.55));
        // a blurred or black sky beside other things; a plain picture is not one
        assert!(gate(0.3, 0.84) && !gate(0.3, 0.7) && gate(1.0, 0.92) && !gate(1.0, 0.84));
        assert!(!Gate { area: 0.3, strength: 0.6, certainty: 1.0 }.passes());
    }

    #[test]
    fn unexpected_outputs_are_errors() {
        let (c, m) = output(&[(SKY, 0.9, &|_, _| true)]);
        assert!(Evidence::read(&m, &c, (640, 480)).is_err());
        let mut broken = m.clone();
        broken.data[7] = f32::NAN;
        assert!(Evidence::read(&c, &broken, (640, 480)).is_err());
    }

    #[test]
    fn tiny_pictures_work() {
        for (w, h) in [(1, 1), (3, 200), (200, 2)] {
            let img = landscape(w, h, h / 2 + 1);
            let e = evidence(&img, &[(SKY, 0.99, &|_, _| true)]);
            let out = refine(&img, &e);
            assert_eq!(out.len(), (w * h) as usize);
            assert!(out.iter().all(|v| (0.0..=1.0).contains(v)));
        }
    }

    #[test]
    fn stops_before_loading() {
        let mut asked = Vec::new();
        let r = find(Path::new("/nowhere"), &landscape(32, 32, 16), &mut |s| {
            asked.push(s);
            false
        });
        assert_eq!(r.unwrap_err(), crate::CANCELLED);
        assert_eq!(asked, [crate::Step::Load]);
    }

    fn folder(name: &str) -> Option<std::path::PathBuf> {
        std::env::var_os(name).map(Into::into)
    }

    /// The real model on a drawn landscape and on a dark plain picture: `GRAINEO_TEST_SKY_MODEL=<module folder>`;
    /// skipped otherwise.
    #[test]
    fn model_on_drawn_pictures() {
        let Some(models) = folder("GRAINEO_TEST_SKY_MODEL") else { return };
        let img = landscape(960, 640, 400);
        let f = find(&models, &img, &mut |_| true).unwrap();
        let w = f.weights.expect("sky");
        assert!(f.gate.passes() && w[100 * 960 + 480] > 0.95 && w[600 * 960 + 480] < 0.05, "{}", f.note);
        let dark = RgbImage::from_fn(960, 640, |_, y| image::Rgb([20 + (y / 60) as u8; 3]));
        let f = find(&models, &dark, &mut |_| true).unwrap();
        assert!(f.weights.is_none(), "{}", f.note);
    }

    /// Measuring: all PNG files of `GRAINEO_TEST_SKY_IN` with the model of `GRAINEO_TEST_SKY_MODEL`; prints a line per
    /// picture and writes `<name>-weights.png` and `<name>-overlay.png` to `GRAINEO_TEST_SKY_OUT`. Skipped otherwise.
    #[test]
    fn pictures_of_a_folder() {
        let (Some(models), Some(from), Some(to)) = (folder("GRAINEO_TEST_SKY_MODEL"), folder("GRAINEO_TEST_SKY_IN"), folder("GRAINEO_TEST_SKY_OUT")) else { return };
        crate::runtime::set_threads(6);
        let mut files: Vec<_> = std::fs::read_dir(from).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "png")).collect();
        files.sort();
        for p in files {
            let img = image::open(&p).unwrap().to_rgb8();
            let t = std::time::Instant::now();
            let f = find(&models, &img, &mut |_| true).unwrap();
            let name = p.file_stem().unwrap().to_string_lossy();
            println!("{name}\t{:.2} s\t{}", t.elapsed().as_secs_f32(), f.note);
            let Some(w) = f.weights else { continue };
            let at = |x: u32, y: u32| w[(y * img.width() + x) as usize];
            let grey = image::GrayImage::from_fn(img.width(), img.height(), |x, y| image::Luma([(at(x, y) * 255.0).round() as u8]));
            grey.save(to.join(format!("{name}-weights.png"))).unwrap();
            let over = RgbImage::from_fn(img.width(), img.height(), |x, y| {
                let (a, p) = (at(x, y) * 0.6, img.get_pixel(x, y));
                image::Rgb([0, 1, 2].map(|c| (p[c] as f32 * (1.0 - a) + [255.0, 0.0, 60.0][c] * a) as u8))
            });
            over.save(to.join(format!("{name}-overlay.png"))).unwrap();
        }
    }
}
