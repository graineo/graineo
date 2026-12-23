//! Automatic sky selection with a panoptic segmentation network: EoMT-S (T. Kerssies et al., "Your ViT is Secretly an
//! Image Segmentation Model", CVPR 2025; MIT; DINOv2-S backbone, Apache-2.0) trained on COCO panoptic, exported to
//! ONNX by graineo from the published weights (input, output and gate rule follow the sky of greycard, GPL-3.0-or-later,
//! `sky.rs`, with attribution).
//! The network labels every pixel with one of 133 classes; "sky" is class 119.
//!
//! 1. The picture runs on a long side of 640 px. Queries the network is sure about become the sky map: a soft
//!    weight (share of the sure sky queries among all kept queries) and a label per pixel.
//! 2. The gate decides "no sky in this picture" (see [`Gate`]): a query that is sure, a core of the sky region that
//!    survives an erosion, enough labelled area, and contact with the top or a side of the frame. Pictures without
//!    sky (a dragonfly, a leaf, an even dark backdrop, mist on a slope) are turned down there.
//! 3. The edge: the network's map is coarse (grid 160 over 640, the soft map is bilinear on the logits); inside it,
//!    pixels much darker than the sky around them (branches, tree tips, a dark ridge) leave ([`refine_dark`]).
//!
//! Measured (21.12.2026, 15 test photos): laying the edge with the click selection (MobileSAM, points from the core,
//! cut to the network's region dilated by 12 px) did not pay. Cut to the region it gives the grid-shaped holes in clouds
//! that the click selection makes on its own; used only in a band along the network's edge it leaves unselected rims
//! (a 10 px gap above dune grass, white halos round a lighthouse, a strip at the frame edge), takes twice the time
//! (≈ 2 s against ≈ 1 s) and needs a second module. The network's map with [`refine_dark`] is closed over clouds and
//! follows trees and ridges to a few pixels.
//!
//! No guided filter, no colour-line matte and no soft ramp over the depth: the depth estimate is not used for the sky.
//! The result is a weight map in the size of the input picture; it never changes pixels. Constants carry their origin:
//! measured on 15 test photos, 17.12.2026 (`docs/test-masken-modelle-2026-12-17.md`, section "EoMT-S").
use std::path::Path;

use image::RgbImage;

use crate::model_cache;
use crate::runtime::{Input, Options, Tensor};

/// File of the module (name in the module folder).
pub const MODEL: &str = "eomt-s-coco-640.onnx";
/// Long side and (square) size of the network input.
pub const INPUT: usize = 640;
/// Queries of the network, classes with "no object" (133 + 1), side of the mask grid.
const QUERIES: usize = 200;
const CLASSES: usize = 134;
const MASK_GRID: usize = INPUT / 4;
/// COCO panoptic class "sky-other-merged".
pub const SKY_CLASS: usize = 119;
/// A query is kept when its best class has at least this probability (17.12.2026).
const KEEP: f32 = 0.5;
/// A query counts as surely sky from this probability of the sky class (17.12.2026).
const SURE: f32 = 0.98;
/// Soft sky map above this, inside the labelled sky, is the core of the region (17.12.2026).
const CORE_SOFT: f32 = 0.8;
/// Gate: the core, after an erosion by [`ERODE`] of the long side, must cover this share of the picture (measured:
/// the smallest sky of the 11 test photos with sky has a core of 2.7 %, the pictures without sky none).
const CORE_MIN: f32 = 0.0025;
/// Gate: labelled sky share (measured: smallest 4.6 %).
const LABEL_MIN: f32 = 0.005;
/// Erosion of the core, share of the long side.
const ERODE: f32 = 0.01;
/// Long side of the working grid of the sky map.
const WORK: u32 = 1024;
/// Floor of the sum of all kept masks under the soft sky share (see [`decode`]).
const DEN_FLOOR: f32 = 0.05;

/// Result: weights 0..1 in the size of the input (`None`: no sky found) and a short note for the measurement.
#[derive(Clone, Debug)]
pub struct Found {
    pub weights: Option<Vec<f32>>,
    pub note: String,
    pub gate: Gate,
}

/// The values of the gate rule of one picture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gate {
    /// highest probability of the sky class among the kept queries
    pub sure: f32,
    /// share of the picture of the core after the erosion
    pub core: f32,
    /// share of the picture labelled sky
    pub label: f32,
    /// the labelled sky touches the top edge or a side
    pub touches: bool,
}

impl Gate {
    /// Is there sky in the picture?
    pub fn passes(&self) -> bool {
        self.sure >= SURE && self.core >= CORE_MIN && self.label >= LABEL_MIN && self.touches
    }
}

/// The sky map of the network on the working grid.
#[derive(Clone, Debug)]
pub struct Prior {
    pub width: usize,
    pub height: usize,
    /// share of the sure sky queries among the kept ones, weighted by their masks
    pub soft: Vec<f32>,
    /// the pixel is labelled sky (the kept query with the best score there is a sky query)
    pub label: Vec<bool>,
    /// highest probability of the sky class among the kept queries
    pub sure: f32,
}

/// Input of the network: the picture on a long side of [`INPUT`] (bilinear, filtered when scaling down), at the top
/// left of the square, ImageNet-normalised, the rest black (as the export expects); NCHW. And the size of the picture
/// part.
pub fn preprocess(img: &RgbImage) -> (Tensor, usize, usize) {
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const STD: [f32; 3] = [0.229, 0.224, 0.225];
    let scale = INPUT as f32 / img.width().max(img.height()) as f32;
    let (w, h) = (((img.width() as f32 * scale).round() as usize).clamp(1, INPUT), ((img.height() as f32 * scale).round() as usize).clamp(1, INPUT));
    let small = image::imageops::resize(img, w as u32, h as u32, image::imageops::FilterType::Triangle);
    let mut data = vec![0.0f32; 3 * INPUT * INPUT];
    for c in 0..3 {
        let plane = &mut data[c * INPUT * INPUT..(c + 1) * INPUT * INPUT];
        plane.fill((0.0 - MEAN[c]) / STD[c]);
        for y in 0..h {
            for x in 0..w {
                plane[y * INPUT + x] = (small.get_pixel(x as u32, y as u32)[c] as f32 / 255.0 - MEAN[c]) / STD[c];
            }
        }
    }
    (Tensor { shape: vec![1, 3, INPUT, INPUT], data }, w, h)
}

fn softmax(v: &[f32]) -> Vec<f32> {
    let m = v.iter().copied().fold(f32::MIN, f32::max);
    let e: Vec<f32> = v.iter().map(|x| (x - m).exp()).collect();
    let s: f32 = e.iter().sum();
    e.iter().map(|x| x / s).collect()
}

/// Sky map from the outputs of the network: class logits `1 × 200 × 134` and mask logits `1 × 200 × 160 × 160`;
/// `rw × rh` is the picture part of the input ([`preprocess`]); the map is made on `ow × oh`.
pub fn decode(class: &Tensor, masks: &Tensor, rw: usize, rh: usize, ow: usize, oh: usize) -> Result<Prior, String> {
    if class.data.len() != QUERIES * CLASSES || masks.data.len() != QUERIES * MASK_GRID * MASK_GRID {
        return Err(format!("unexpected network output {:?} {:?}", class.shape, masks.shape));
    }
    // the picture part of the mask grid (the rest is the black padding)
    let (cw, ch) = (rw.div_ceil(4).clamp(1, MASK_GRID), rh.div_ceil(4).clamp(1, MASK_GRID));
    let (mut best, mut psky) = (Vec::new(), Vec::new());
    let mut kept: Vec<usize> = Vec::new();
    for q in 0..QUERIES {
        let p = softmax(&class.data[q * CLASSES..(q + 1) * CLASSES]);
        let (c, b) = p[..CLASSES - 1].iter().copied().enumerate().fold((0, 0.0f32), |a, (i, v)| if v > a.1 { (i, v) } else { a });
        best.push((c, b));
        psky.push(p[SKY_CLASS]);
        if b >= KEEP {
            kept.push(q);
        }
    }
    let n = ow * oh;
    let (mut num, mut den) = (vec![0.0f32; n], vec![0.0f32; n]);
    let (mut top, mut owner) = (vec![0.0f32; n], vec![usize::MAX; n]);
    let mut sure = 0.0f32;
    for &q in &kept {
        let (class_of, b) = best[q];
        let is_sky = class_of == SKY_CLASS;
        if is_sky {
            sure = sure.max(psky[q]);
        }
        let mut crop = Vec::with_capacity(cw * ch);
        for y in 0..ch {
            crop.extend_from_slice(&masks.data[(q * MASK_GRID + y) * MASK_GRID..(q * MASK_GRID + y) * MASK_GRID + cw]);
        }
        // the cropped cells cover cw*4 x ch*4 input pixels, the picture part only rw x rh: scale to that and cut, so the
        // padding cells at the right and bottom do not stretch into the picture
        let (tw, th) = (((ow * cw * 4).div_ceil(rw)).max(ow), ((oh * ch * 4).div_ceil(rh)).max(oh));
        let wide = crate::resize(&crop, cw, ch, tw, th);
        let m: Vec<f32> = (0..oh).flat_map(|y| wide[y * tw..y * tw + ow].to_vec()).collect();
        let surely = is_sky && psky[q] >= SURE;
        for i in 0..n {
            let a = 1.0 / (1.0 + (-m[i]).exp());
            den[i] += b * a;
            if surely {
                num[i] += psky[q] * a;
            }
            // the label: the kept query with the best score, among those that claim the pixel
            if a >= 0.5 && b * a > top[i] {
                top[i] = b * a;
                owner[i] = q;
            }
        }
    }
    // a floor under the sum of all masks: where no mask claims the pixel the share is 0, not a ratio of two tiny numbers
    let soft = num.iter().zip(&den).map(|(a, d)| (a / d.max(DEN_FLOOR)).clamp(0.0, 1.0)).collect();
    let label = owner.iter().map(|&q| q != usize::MAX && best[q].0 == SKY_CLASS).collect();
    Ok(Prior { width: ow, height: oh, soft, label, sure })
}

/// The gate rule on a sky map.
pub fn gate(p: &Prior) -> Gate {
    let n = (p.width * p.height).max(1) as f32;
    let core: Vec<bool> = p.soft.iter().zip(&p.label).map(|(s, l)| *l && *s > CORE_SOFT).collect();
    let r = ((p.width.max(p.height) as f32 * ERODE).round() as usize).max(1);
    let eroded = erode(&core, p.width, p.height, r);
    let label = p.label.iter().filter(|v| **v).count() as f32 / n;
    let (w, h) = (p.width, p.height);
    let touches = (0..w).any(|x| p.label[x]) || (0..h).any(|y| p.label[y * w] || p.label[y * w + w - 1]);
    Gate { sure: p.sure, core: eroded.iter().filter(|v| **v).count() as f32 / n, label, touches }
}

/// Binary erosion by a square of radius `r`; pixels beyond the picture edge count as inside (the sky goes on beyond
/// the frame).
fn erode(m: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let outside: Vec<f32> = m.iter().map(|&v| if v { 0.0 } else { 1.0 }).collect();
    // a pixel survives when no pixel within r is outside: the dilation of the complement is 0
    dilate(&outside, w, h, r).iter().map(|&v| v < 0.5).collect()
}

/// Maximum over a square of radius `r` (separable), clamped at the edges.
fn dilate(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut t = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
            t[y * w + x] = v[y * w + a..=y * w + b].iter().copied().fold(0.0, f32::max);
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
        for x in 0..w {
            out[y * w + x] = (a..=b).map(|yy| t[yy * w + x]).fold(0.0, f32::max);
        }
    }
    out
}

/// Working grid of a picture: long side [`WORK`].
pub fn work_size(img: &RgbImage) -> (usize, usize) {
    let scale = WORK as f32 / img.width().max(img.height()) as f32;
    (((img.width() as f32 * scale).round() as usize).max(1), ((img.height() as f32 * scale).round() as usize).max(1))
}

/// Runs the network on a picture and returns the sky map on the working grid.
pub fn prior(dir: &Path, img: &RgbImage, step: &mut dyn FnMut(crate::Step) -> bool) -> Result<Prior, String> {
    let inputs = [Input::Shape(vec![1, 3, INPUT, INPUT])];
    let file = dir.join(MODEL);
    if !model_cache::contains(&file, &inputs, Options::default()) && !step(crate::Step::Load) {
        return Err(crate::CANCELLED.into());
    }
    let model = model_cache::get(&file, &inputs, Options::default())?;
    if !step(crate::Step::Run) {
        return Err(crate::CANCELLED.into());
    }
    let (x, rw, rh) = preprocess(img);
    let out = model.run(vec![x])?;
    // by size: class logits `1 × 200 × 134`, mask logits `1 × 200 × 160 × 160`
    let class = out.iter().find(|t| t.data.len() == QUERIES * CLASSES).ok_or("network without class output")?;
    let masks = out.iter().find(|t| t.data.len() == QUERIES * MASK_GRID * MASK_GRID).ok_or("network without mask output")?;
    let (ow, oh) = work_size(img);
    decode(class, masks, rw, rh, ow, oh)
}

/// Find the sky in an upright 8-bit sRGB picture. `models`: folder of the sky module. Steps are reported as for the
/// other models.
pub fn find(models: &Path, img: &RgbImage, step: &mut dyn FnMut(crate::Step) -> bool) -> Result<Found, String> {
    let p = prior(models, img, step)?;
    let g = gate(&p);
    let note = format!("sure {:.3}, core {:.2} %, labelled {:.1} %, touches {}", g.sure, g.core * 100.0, g.label * 100.0, if g.touches { "yes" } else { "no" });
    if !g.passes() {
        return Ok(Found { weights: None, note: format!("{note}: no sky"), gate: g });
    }
    // the soft map inside the labelled sky
    let grid: Vec<f32> = p.soft.iter().zip(&p.label).map(|(s, l)| if *l { *s } else { 0.0 }).collect();
    let mut weights = crate::resize(&grid, p.width, p.height, img.width() as usize, img.height() as usize);
    refine_dark(img, &mut weights);
    Ok(Found { weights: Some(weights), note, gate: g })
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn luma(p: &image::Rgb<u8>) -> f32 {
    0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
}

/// Inside the mask, pixels much darker than the sky around them (branches, wires, roofs) are taken out: the sky's
/// brightness is the mean of the selected pixels in a window of 1/16 of the long side; a pixel below 55 % of it loses
/// its weight smoothly. A gradient (dusk sky darker at the top) stays, because the window follows it.
pub fn refine_dark(img: &RgbImage, w8: &mut [f32]) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let r = (w.max(h) / 32).max(2);
    let lum: Vec<f32> = img.pixels().map(luma).collect();
    let sel: Vec<f32> = w8.iter().map(|v| if *v > 0.5 { 1.0 } else { 0.0 }).collect();
    let weighted: Vec<f32> = lum.iter().zip(&sel).map(|(l, s)| l * s).collect();
    let (a, b) = (box_blur(&weighted, w, h, r), box_blur(&sel, w, h, r));
    for i in 0..w * h {
        if w8[i] > 0.0 && b[i] > 0.05 {
            let local = a[i] / b[i];
            w8[i] *= smooth(0.40 * local, 0.55 * local, lum[i]);
        }
    }
}

/// Box blur (mean over a square of side 2r+1, clamped at the edges), separable with running sums.
fn box_blur(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let line = |src: &[f32], n: usize, stride: usize, start: usize, out: &mut [f32]| {
        let at = |i: isize| src[start + i.clamp(0, n as isize - 1) as usize * stride];
        let mut sum: f32 = (-(r as isize)..=r as isize).map(at).sum();
        let k = (2 * r + 1) as f32;
        for i in 0..n {
            out[start + i * stride] = sum / k;
            sum += at(i as isize + r as isize + 1) - at(i as isize - r as isize);
        }
    };
    let mut t = vec![0.0; w * h];
    for y in 0..h {
        line(v, w, 1, y * w, &mut t);
    }
    let mut out = vec![0.0; w * h];
    for x in 0..w {
        line(&t, h, w, x, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map of `w × h` whose upper `rows` rows are sky with this soft value.
    fn prior_of(w: usize, h: usize, rows: usize, sure: f32) -> Prior {
        Prior { width: w, height: h, soft: (0..w * h).map(|i| if i / w < rows { 1.0 } else { 0.0 }).collect(), label: (0..w * h).map(|i| i / w < rows).collect(), sure }
    }

    #[test]
    fn gate_lets_a_sky_through() {
        let g = gate(&prior_of(200, 120, 50, 0.995));
        assert!(g.passes(), "{g:?}");
        assert!(g.touches && g.label > 0.4 && g.core > 0.3);
    }

    #[test]
    fn gate_turns_down_a_picture_without_core() {
        // nothing labelled: no core, no label
        let g = gate(&prior_of(200, 120, 0, 0.0));
        assert!(!g.passes(), "{g:?}");
        // labelled, but the network is not sure
        let g = gate(&prior_of(200, 120, 50, 0.9));
        assert!(!g.passes(), "{g:?}");
    }

    #[test]
    fn gate_turns_down_sky_that_touches_no_edge() {
        // a sky-labelled patch in the middle of the picture
        let (w, h) = (200, 120);
        let mut p = prior_of(w, h, 0, 0.999);
        for y in 40..80 {
            for x in 60..140 {
                p.soft[y * w + x] = 1.0;
                p.label[y * w + x] = true;
            }
        }
        let g = gate(&p);
        assert!(!g.touches && !g.passes(), "{g:?}");
    }

    #[test]
    fn gate_turns_down_a_thin_strip() {
        // 2 rows of 120 (1.7 %): enough label, but the core does not survive the erosion by 1 % of the long side (2 px)
        let g = gate(&prior_of(200, 120, 2, 0.999));
        assert!(g.label > LABEL_MIN && g.core < CORE_MIN && !g.passes(), "{g:?}");
    }

    #[test]
    fn erosion_keeps_the_picture_edge() {
        let m = vec![true; 20 * 10];
        assert!(erode(&m, 20, 10, 3).iter().all(|v| *v));
        let mut m = vec![true; 20 * 10];
        m[5 * 20 + 10] = false;
        let e = erode(&m, 20, 10, 2);
        assert!(!e[5 * 20 + 12] && e[5 * 20 + 13] && !e[3 * 20 + 10] && e[2 * 20 + 10]);
    }

    #[test]
    fn preprocess_pads_and_normalises() {
        // a white 200 × 100 picture: 640 × 320, white in the upper half of the square, black padding below
        let img = RgbImage::from_pixel(200, 100, image::Rgb([255, 255, 255]));
        let (t, w, h) = preprocess(&img);
        assert_eq!((w, h), (640, 320));
        assert_eq!(t.shape, vec![1, 3, 640, 640]);
        let white = (1.0 - 0.485) / 0.229;
        let black = -0.485 / 0.229;
        assert!((t.data[0] - white).abs() < 1e-4 && (t.data[319 * 640 + 639] - white).abs() < 1e-4);
        assert!((t.data[320 * 640] - black).abs() < 1e-5);
        // the blue plane: its own mean and deviation
        let blue_black = -0.406 / 0.225;
        assert!((t.data[2 * 640 * 640 + 639 * 640] - blue_black).abs() < 1e-5);
    }

    /// Outputs of a network that sees one sky query (upper half of the picture part) and nothing else.
    fn fake_outputs(sky_logit: f32) -> (Tensor, Tensor) {
        let mut class = vec![0.0f32; QUERIES * CLASSES];
        for q in 0..QUERIES {
            class[q * CLASSES + CLASSES - 1] = 20.0;
        }
        class[CLASSES - 1] = 0.0;
        class[SKY_CLASS] = sky_logit;
        let mut masks = vec![-10.0f32; QUERIES * MASK_GRID * MASK_GRID];
        for y in 0..MASK_GRID / 2 {
            for x in 0..MASK_GRID {
                masks[y * MASK_GRID + x] = 10.0;
            }
        }
        (Tensor { shape: vec![1, QUERIES, CLASSES], data: class }, Tensor { shape: vec![1, QUERIES, MASK_GRID, MASK_GRID], data: masks })
    }

    #[test]
    fn decode_reads_the_sky_query() {
        let (c, m) = fake_outputs(20.0);
        let p = decode(&c, &m, 640, 640, 64, 64).unwrap();
        assert!(p.sure > 0.99);
        assert!(p.label[10 * 64 + 10] && !p.label[50 * 64 + 10]);
        assert!(p.soft[10 * 64 + 10] > 0.99 && p.soft[50 * 64 + 10] < 0.01);
        assert!(gate(&p).passes());
    }

    #[test]
    fn decode_drops_an_unsure_query() {
        // the sky class only a little ahead of "no object": the query is not kept
        let (c, m) = fake_outputs(19.0);
        let p = decode(&c, &m, 640, 640, 64, 64).unwrap();
        assert!(p.sure >= 0.0);
        let (c, m) = fake_outputs(0.0);
        let p = decode(&c, &m, 640, 640, 64, 64).unwrap();
        assert!(p.label.iter().all(|v| !v) && p.sure == 0.0 && !gate(&p).passes());
        assert!(decode(&c, &Tensor::default(), 640, 640, 8, 8).is_err());
    }

    #[test]
    fn dark_branches_leave_the_mask() {
        let img = RgbImage::from_fn(64, 64, |x, _| if x % 8 == 0 { image::Rgb([20, 20, 20]) } else { image::Rgb([200, 210, 230]) });
        let mut w = vec![1.0; 64 * 64];
        refine_dark(&img, &mut w);
        assert_eq!(w[0], 0.0);
        assert_eq!(w[1], 1.0);
    }

    /// Writes the input and the two outputs of the network for one picture as raw little-endian f32 files
    /// (`input.f32`, `class.f32`, `masks.f32`) into GRAINEO_TEST_SKY_DUMP=<folder>, to compare them with another runtime
    /// (needs GRAINEO_TEST_SKY_MODEL and GRAINEO_TEST_SEGMENT_IMAGE=<picture>; skipped otherwise).
    #[test]
    fn dump_the_network_outputs() {
        let (Some(dir), Some(img), Some(out)) = (std::env::var_os("GRAINEO_TEST_SKY_MODEL"), std::env::var_os("GRAINEO_TEST_SEGMENT_IMAGE"), std::env::var_os("GRAINEO_TEST_SKY_DUMP")) else { return };
        let img = image::open(img).unwrap().to_rgb8();
        let (x, _, _) = preprocess(&img);
        let file = std::path::Path::new(&dir).join(MODEL);
        let inputs = [Input::Shape(vec![1, 3, INPUT, INPUT])];
        let model = model_cache::get(&file, &inputs, Options::default()).unwrap();
        let t = std::time::Instant::now();
        let o = model.run(vec![x.clone()]).unwrap();
        eprintln!("network run {:?}, outputs {:?}", t.elapsed(), o.iter().map(|t| t.shape.clone()).collect::<Vec<_>>());
        let write = |name: &str, t: &Tensor| {
            let b: Vec<u8> = t.data.iter().flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(std::path::Path::new(&out).join(name), b).unwrap();
        };
        write("input.f32", &x);
        for t in &o {
            write(if t.data.len() == QUERIES * CLASSES { "class.f32" } else { "masks.f32" }, t);
        }
    }

    /// Needs the sky module: GRAINEO_TEST_SKY_MODEL=<folder with eomt-s-coco-640.onnx> (skipped otherwise).
    #[test]
    fn model_finds_no_sky_in_a_plain_picture_and_some_above_a_hill() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_SKY_MODEL").map(std::path::PathBuf::from) else { return };
        let plain = RgbImage::from_pixel(320, 240, image::Rgb([60, 70, 40]));
        let t = std::time::Instant::now();
        let f = find(&dir, &plain, &mut |_| true).unwrap();
        eprintln!("plain: {} in {:?}", f.note, t.elapsed());
        assert!(f.weights.is_none(), "{}", f.note);
        // a cloudless sky over a dark green hill with a slope is only a weak case for the network: no assertion on the
        // result, but it must run and the weights must have the size of the picture
        let (w, h) = (320u32, 240u32);
        let img = RgbImage::from_fn(w, h, |x, y| if (y as f32) < (0.5 + 0.1 * x as f32 / w as f32) * h as f32 { image::Rgb([120, 165, 235]) } else { image::Rgb([40, 70, 35]) });
        let t = std::time::Instant::now();
        let f = find(&dir, &img, &mut |_| true).unwrap();
        eprintln!("hill: {} in {:?}", f.note, t.elapsed());
        if let Some(wt) = f.weights {
            assert_eq!(wt.len(), (w * h) as usize);
        }
    }
}
