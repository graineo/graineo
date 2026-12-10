//! The Bayer/X-Trans detail stage computed for a part of the image: the one executor for "a rectangle of the detail
//! stage" – the app's zoomed view on weak computers (`rawdev`), memory-saving bands of very large images
//! (`noise::apply_banded`), and the tests that hold a part to the same pixels as the whole image.
//!
//! The chain is the CPU path of the app in the same order and with the same calls:
//! `RawFile::base_inner` (demosaic of the whole sensor mosaic, then the crop), then `rawdev`'s `RawDoc::detail`
//! (noise reduction → capture sharpening → lens correction). What happens before the demosaic (normalising, white
//! balance, noise estimate, highlight reconstruction: `RawFile::prepared`) is computed once per file on the whole
//! mosaic and is the input here.
//!
//! A part is a rectangle (x, y, w, h) of the cropped image. Each stage computes on the box the next stage reads, with
//! its margin around it in both directions ([`Margins`], the lens correction's box from its geometry), and the margin is
//! cut off; the demosaic's box starts on its raster ([`demosaic_grid`]) in both directions. A part computed this way
//! equals the same part of the whole stage bit for bit (`tests/bands.rs`).

use crate::development::{demosaic_mosaic, Demosaic};
use crate::lens::Correction;
use crate::noise::{self, NoiseReduction, Profile};
use crate::sharpness::{self, Sharpness};
use crate::{Region, Sensor};

/// Pattern period of every mosaic: a slice of the mosaic starts on a multiple of it, so that the colour pattern
/// (`pat[y % 6][x % 6]`, relative to the slice) stays the same.
pub const PERIOD: usize = 6;

/// A white-balanced mosaic with its highlights reconstructed (the input of the demosaic, `RawFile::base_mosaic`).
pub struct Mosaic<'a> {
    pub norm: &'a [f32],
    pub w: usize,
    pub h: usize,
    pub pat: [[u8; 6]; 6],
    pub sensor: Sensor,
    /// `Rcd` (Bayer) or `Markesteijn3` (X-Trans), as `Demosaic::Auto` chooses
    pub demosaic: Demosaic,
    /// crop of the developed image within the mosaic
    pub crop: Region,
}

/// The steps of the detail stage that are on.
pub struct Detail<'a> {
    /// noise profile, sliders, luminance weights (`RawDoc::keep_luminance`)
    pub noise: Option<(&'a Profile, NoiseReduction, Option<[f32; 3]>)>,
    /// capture sharpening and its clip (`RawDoc::sharpen_clip`)
    pub sharpen: Option<(Sharpness, f32)>,
    /// lens correction for the size of the crop
    pub lens: Option<&'a Correction>,
}

/// Margins (rows) per stage around the rows a band needs from the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Margins {
    /// demosaic (the slice start then rounded down to [`demosaic_grid`])
    pub demosaic: usize,
    /// noise reduction
    pub noise: usize,
    /// capture sharpening
    pub sharpen: usize,
}

impl Margins {
    /// Margins with room: RCD tile border 9, Markesteijn tile padding 17 → 24; the à-trous noise reduction
    /// [`noise::REACH`]; capture sharpening 6 iterations × 2 Gaussian blurs × radius 3 + 1 (contrast mask) = 37 → 40.
    /// The lens correction has no fixed margin: its source rows come from the geometry ([`Correction::source_rows`]).
    pub const SAFE: Margins = Margins { demosaic: 24, noise: noise::REACH, sharpen: 40 };

    /// The exact reaches: noise reduction 2·(2⁶ − 1) (smoothing up to the last level) + 2·2⁵ (its local energy) = 190,
    /// sharpening 6 · 2 · 3 + 1 = 37 (the tests measure 189–190 and 14–16 on synthetic data).
    pub const TIGHT: Margins = Margins { demosaic: 24, noise: 190, sharpen: 37 };
}

/// Fixed band boundaries: rows `0..band`, `band..2·band`, … of an image of `h` rows.
pub fn bands(h: usize, band: usize) -> Vec<(usize, usize)> {
    let band = band.max(1);
    (0..h.div_ceil(band)).map(|i| (i * band, ((i + 1) * band).min(h))).collect()
}

/// Fixed parts of `size` (w × h) pixels covering an image `w × h`: rectangles (x, y, w, h), row by row.
pub fn parts(w: usize, h: usize, size: [usize; 2]) -> Vec<[usize; 4]> {
    bands(h, size[1]).into_iter().flat_map(|(y0, y1)| bands(w, size[0]).into_iter().map(move |(x0, x1)| [x0, y0, x1 - x0, y1 - y0])).collect()
}

/// The indices `0..n` in a reproducible shuffled order (parts computed out of order).
pub fn shuffled(n: usize, seed: u64) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let mut s = seed | 1;
    for i in (1..n).rev() {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let j = ((s >> 33) as usize) % (i + 1);
        v.swap(i, j);
    }
    v
}

/// `r` (x, y, w, h) grown by `margin` on every side and clamped to `w × h`.
pub fn grow(r: [usize; 4], margin: usize, w: usize, h: usize) -> [usize; 4] {
    let (x0, y0) = (r[0].saturating_sub(margin), r[1].saturating_sub(margin));
    let (x1, y1) = ((r[0] + r[2] + margin).min(w), (r[1] + r[3] + margin).min(h));
    [x0, y0, x1 - x0, y1 - y0]
}

/// The pixels of `r` out of an image `w` wide whose box starts at (`ox`, `oy`).
pub fn cut<T: Copy>(px: &[T], w: usize, ox: usize, oy: usize, r: [usize; 4]) -> Vec<T> {
    let mut out = Vec::with_capacity(r[2] * r[3]);
    for y in r[1]..r[1] + r[3] {
        let s = (y - oy) * w + r[0] - ox;
        out.extend_from_slice(&px[s..s + r[2]]);
    }
    out
}

/// Row and column raster a box of the mosaic must start on for the CPU demosaic. RCD (Bayer): its tile step from
/// the image origin – the value of a pixel depends on where its tile starts (measured: on the pattern period alone the
/// bands differ by up to 3e-4) – and the Bayer period 2. Markesteijn (X-Trans): the pattern period 6 (measured:
/// independent of its tiles).
pub fn demosaic_grid(m: &Mosaic) -> usize {
    match (m.demosaic, m.sensor) {
        (Demosaic::Rcd, Sensor::Bayer) => lcm(2, crate::rcd::TSN),
        _ => PERIOD,
    }
}

fn lcm(a: usize, b: usize) -> usize {
    let (mut x, mut y) = (a, b);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    a / x * b
}

/// The demosaic of the whole mosaic (`RawFile::base_inner`, CPU).
pub fn demosaic_whole(m: &Mosaic) -> Vec<[f32; 3]> {
    demosaic_mosaic(m.norm, m.w, m.h, m.pat, m.demosaic, m.sensor)
}

/// The part `r` (x, y, w, h in mosaic pixels) of [`demosaic_whole`], computed with `dm` on a box of the mosaic with
/// `margin` around it, the box starting on a multiple of `grid` in both directions ([`demosaic_grid`] for the CPU,
/// [`PERIOD`] for a demosaic without tiles).
pub fn demosaic_part_with(m: &Mosaic, r: [usize; 4], margin: usize, grid: usize, dm: &dyn Fn(&[f32], usize, usize) -> Vec<[f32; 3]>) -> Vec<[f32; 3]> {
    let b = grow(r, margin, m.w, m.h);
    let (x0, y0) = (b[0] - b[0] % grid, b[1] - b[1] % grid);
    let b = [x0, y0, b[0] + b[2] - x0, b[1] + b[3] - y0];
    let sub = cut(m.norm, m.w, 0, 0, b);
    let rgb = dm(&sub, b[2], b[3]);
    cut(&rgb, b[2], b[0], b[1], r)
}

/// [`demosaic_part_with`] with the CPU demosaic.
pub fn demosaic_part(m: &Mosaic, r: [usize; 4], margin: usize) -> Vec<[f32; 3]> {
    demosaic_part_with(m, r, margin, demosaic_grid(m), &|s, w, h| demosaic_mosaic(s, w, h, m.pat, m.demosaic, m.sensor))
}

/// The crop `r` of an image `w` wide whose first row is `row0` (rows `r.y..r.y + r.h` must be in it).
pub fn crop(px: &[[f32; 3]], w: usize, row0: usize, r: Region) -> Vec<[f32; 3]> {
    cut(px, w, 0, row0, [r.x, r.y, r.w, r.h])
}

/// The part `r` of `f` applied to the whole image `src` (`w × h`), computed on the box with `margin` around it. `f`
/// gets the box's pixels and its width and height.
pub fn part_with(src: &[[f32; 3]], w: usize, h: usize, r: [usize; 4], margin: usize, f: &dyn Fn(&mut Vec<[f32; 3]>, usize, usize)) -> Vec<[f32; 3]> {
    let b = grow(r, margin, w, h);
    let mut px = cut(src, w, 0, 0, b);
    f(&mut px, b[2], b[3]);
    cut(&px, b[2], b[0], b[1], r)
}

/// Noise reduction of a box (as `RawDoc::detail`).
pub fn noise_on(px: &mut [[f32; 3]], w: usize, h: usize, d: &Detail) {
    if let Some((p, r, keep)) = &d.noise {
        noise::apply(px, w, h, p, r, *keep);
    }
}

/// Capture sharpening of a box (as `RawDoc::detail`).
pub fn sharpen_on(px: &mut [[f32; 3]], w: usize, h: usize, d: &Detail) {
    if let Some((s, clip)) = &d.sharpen {
        sharpness::apply(px, w, h, s, *clip);
    }
}

/// The whole detail stage at once, as the app computes it on the CPU: demosaic → crop → noise → sharpening → lens.
pub fn stage_whole(m: &Mosaic, d: &Detail) -> Vec<[f32; 3]> {
    let full = demosaic_whole(m);
    let mut px = crop(&full, m.w, 0, m.crop);
    let (w, h) = (m.crop.w, m.crop.h);
    noise_on(&mut px, w, h, d);
    sharpen_on(&mut px, w, h, d);
    if let Some(k) = d.lens {
        k.apply(&mut px, w, h);
    }
    px
}

/// The boxes (x, y, w, h) every stage of one part needs (in cropped image pixels; the demosaic in mosaic pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartBoxes {
    /// the part
    pub out: [usize; 4],
    /// what the lens correction reads (= what the sharpening must deliver)
    pub lens: [usize; 4],
    /// what the noise reduction must deliver
    pub sharpen: [usize; 4],
    /// what the demosaic must deliver
    pub noise: [usize; 4],
    /// what the demosaic reads, in mosaic pixels (start rounded down to [`demosaic_grid`])
    pub mosaic: [usize; 4],
}

impl PartBoxes {
    pub fn new(m: &Mosaic, d: &Detail, r: [usize; 4], mg: Margins) -> Self {
        let (lens, sharpen, noise) = detail_boxes(d, r, m.crop.w, m.crop.h, mg);
        let b = grow([noise[0] + m.crop.x, noise[1] + m.crop.y, noise[2], noise[3]], mg.demosaic, m.w, m.h);
        let g = demosaic_grid(m);
        let (x0, y0) = (b[0] - b[0] % g, b[1] - b[1] % g);
        Self { out: r, lens, sharpen, noise, mosaic: [x0, y0, b[0] + b[2] - x0, b[1] + b[3] - y0] }
    }

    /// Mosaic pixels read per output pixel (the overhead of a part).
    pub fn overhead(&self) -> f32 {
        (self.mosaic[2] * self.mosaic[3]) as f32 / (self.out[2] * self.out[3]).max(1) as f32
    }
}

/// The boxes of the steps after the demosaic for the part `r` of an image `w × h`: (lens, sharpening, noise).
fn detail_boxes(d: &Detail, r: [usize; 4], w: usize, h: usize, mg: Margins) -> ([usize; 4], [usize; 4], [usize; 4]) {
    let lens = d.lens.map_or(r, |k| k.source_box(r));
    let sharpen = if d.sharpen.is_some() { grow(lens, mg.sharpen, w, h) } else { lens };
    let noise = if d.noise.is_some() { grow(sharpen, mg.noise, w, h) } else { sharpen };
    (lens, sharpen, noise)
}

/// The steps after the demosaic (noise reduction → capture sharpening → lens correction) for the part `b.out`, from
/// the pixels `px` of the box `b.noise`.
fn detail_steps(mut px: Vec<[f32; 3]>, d: &Detail, b: &PartBoxes) -> Vec<[f32; 3]> {
    let n = b.noise;
    noise_on(&mut px, n[2], n[3], d);
    let sb = b.sharpen;
    let mut px = cut(&px, n[2], n[0], n[1], sb);
    sharpen_on(&mut px, sb[2], sb[3], d);
    let l = b.lens;
    let px = cut(&px, sb[2], sb[0], sb[1], l);
    match d.lens {
        Some(k) => k.apply_box(&px, l, b.out),
        None => cut(&px, l[2], l[0], l[1], b.out),
    }
}

/// The part `r` (x, y, w, h of the cropped image) of [`stage_whole`], each stage on its box with the margins `mg`.
pub fn stage_part(m: &Mosaic, d: &Detail, r: [usize; 4], mg: Margins) -> Vec<[f32; 3]> {
    let b = PartBoxes::new(m, d, r, mg);
    let mb = b.mosaic;
    let rgb = demosaic_mosaic(&cut(m.norm, m.w, 0, 0, mb), mb[2], mb[3], m.pat, m.demosaic, m.sensor);
    // to cropped image pixels: the box of the noise reduction
    let n = b.noise;
    detail_steps(cut(&rgb, mb[2], mb[0], mb[1], [n[0] + m.crop.x, n[1] + m.crop.y, n[2], n[3]]), d, &b)
}

/// The part `r` (x, y, w, h) of the steps after the demosaic applied to the whole image `src` (`w × h`): a finished
/// image (JPEG, TIFF …), whose decoded pixels take the place of the demosaic.
pub fn detail_part(src: &[[f32; 3]], w: usize, h: usize, d: &Detail, r: [usize; 4], mg: Margins) -> Vec<[f32; 3]> {
    let (lens, sharpen, noise) = detail_boxes(d, r, w, h, mg);
    let b = PartBoxes { out: r, lens, sharpen, noise, mosaic: noise };
    detail_steps(cut(src, w, 0, 0, noise), d, &b)
}

/// Parts of `size` pixels in the order `order` (indices into [`parts`]) put together into the whole stage.
pub fn stage_in_parts(m: &Mosaic, d: &Detail, size: [usize; 2], mg: Margins, order: &[usize]) -> Vec<[f32; 3]> {
    let (w, h) = (m.crop.w, m.crop.h);
    let ps = parts(w, h, size);
    let mut out = vec![[f32::NAN; 3]; w * h];
    for &i in order {
        let r = ps[i];
        let part = stage_part(m, d, r, mg);
        for (yy, row) in part.chunks_exact(r[2]).enumerate() {
            out[(r[1] + yy) * w + r[0]..(r[1] + yy) * w + r[0] + r[2]].copy_from_slice(row);
        }
    }
    out
}

/// Difference of two images (`w` wide): bit equality, largest absolute difference and where (x, y, channel).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Diff {
    pub equal: bool,
    /// pixels (channels) that differ in their bits
    pub count: usize,
    pub max: f32,
    pub at: Option<(usize, usize, usize)>,
}

pub fn diff(a: &[[f32; 3]], b: &[[f32; 3]], w: usize) -> Diff {
    assert_eq!(a.len(), b.len(), "sizes differ");
    let mut d = Diff { equal: true, count: 0, max: 0.0, at: None };
    for (i, (p, q)) in a.iter().zip(b).enumerate() {
        for c in 0..3 {
            if p[c].to_bits() != q[c].to_bits() {
                d.equal = false;
                d.count += 1;
                let e = if p[c].is_nan() || q[c].is_nan() { f32::INFINITY } else { (p[c] - q[c]).abs() };
                if e > d.max || d.at.is_none() {
                    d.max = d.max.max(e);
                    d.at = Some((i % w, i / w, c));
                }
            }
        }
    }
    d
}

/// The smallest margin of `candidates` (ascending) for which `equal(margin)` holds and every larger candidate too;
/// `None` if the largest fails.
pub fn smallest_margin(candidates: &[usize], equal: &dyn Fn(usize) -> bool) -> Option<usize> {
    let mut best = None;
    for &m in candidates.iter().rev() {
        if equal(m) {
            best = Some(m);
        } else {
            break;
        }
    }
    best
}

/// Colour pattern of a Bayer sensor (RGGB) in the 6×6 form.
pub const BAYER_RGGB: [[u8; 6]; 6] = [[0, 1, 0, 1, 0, 1], [1, 2, 1, 2, 1, 2], [0, 1, 0, 1, 0, 1], [1, 2, 1, 2, 1, 2], [0, 1, 0, 1, 0, 1], [1, 2, 1, 2, 1, 2]];

/// Colour pattern of an X-Trans sensor (as in the X-Trans tests of `rawdev`).
pub const XTRANS: [[u8; 6]; 6] = [[1, 2, 1, 1, 0, 1], [0, 1, 0, 2, 1, 2], [1, 2, 1, 1, 0, 1], [1, 0, 1, 1, 2, 1], [2, 1, 2, 0, 1, 0], [1, 0, 1, 1, 2, 1]];

/// A synthetic white-balanced mosaic `w × h` for the tests: soft gradients, hard edges, fine lines, discs, a patch
/// above white (reconstructed highlights reach up to their gain) and a dark patch whose noise goes below 0, with
/// signal-dependent noise. Reproducible per `seed`.
pub fn synthetic_mosaic(w: usize, h: usize, pat: [[u8; 6]; 6], seed: u64) -> Vec<f32> {
    let mut s = seed | 1;
    let mut rnd = move || {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((s >> 40) as f32 / (1u64 << 24) as f32) - 0.5
    };
    let mut m = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let mut p = [0.05 + 0.5 * fx, 0.1 + 0.4 * fy, 0.45 - 0.3 * fx * fy];
            if (x / 37 + y / 23) % 2 == 0 && fx > 0.55 {
                p = [0.7, 0.18, 0.09];
            }
            if y % 9 < 2 && fx < 0.3 {
                p = [0.85, 0.85, 0.8];
            }
            if x % 5 == 0 && fy > 0.7 {
                p = [0.02, 0.5, 0.6];
            }
            for (cx, cy, r, c) in [(0.25, 0.4, 0.08, [0.1, 0.6, 0.9]), (0.7, 0.75, 0.12, [0.9, 0.7, 0.2]), (0.5, 0.15, 0.05, [1.6, 1.3, 1.1])] {
                if ((fx - cx) * w as f32).hypot((fy - cy) * h as f32) < r * w as f32 {
                    p = c;
                }
            }
            if fx > 0.05 && fx < 0.2 && fy > 0.8 {
                p = [0.002, 0.003, 0.002];
            }
            let c = pat[y % 6][x % 6] as usize;
            let v = p[c];
            m[y * w + x] = v + (0.0004 + 0.004 * v.max(0.0)).sqrt() * 0.2 * rnd();
        }
    }
    m
}
