//! Scene classes for masks: the 150 ADE20K classes of [`crate::oneformer`] grouped into parts a photographer selects
//! (vegetation, water, mountains, natural and built ground, buildings, vehicles, clothing), as soft weights 0..1 (the
//! share of the group in the class scores, no hard label). The sky is not a group here: the sky mask has its own way
//! (`segment::sky`, the module "Himmel") and stays the one tool for it.
//!
//! Small parts (a lighthouse, a car in a landscape) are found coarsely at the working size; when a group covers only a
//! small box of the picture, that box is computed a second time on its own, enlarged to the working size, and the finer
//! result replaces the coarse one inside it (idea of the "select" module of vkdt).
//!
//! No file access: the caller loads the network and develops the picture.

use std::sync::Mutex;

use image::RgbImage;

use crate::oneformer::{OneFormer, Scores, CLASSES, STRIDE};

/// A part of the scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Vegetation,
    Water,
    Mountains,
    GroundNatural,
    GroundBuilt,
    Buildings,
    Vehicles,
    Clothing,
}

impl Group {
    pub const ALL: [Group; 8] = [Group::Vegetation, Group::Water, Group::Mountains, Group::GroundNatural, Group::GroundBuilt, Group::Buildings, Group::Vehicles, Group::Clothing];

    /// Stored name (`masks::RasterSource::Scene { part }`), English, never changed.
    pub fn key(self) -> &'static str {
        match self {
            Group::Vegetation => "vegetation",
            Group::Water => "water",
            Group::Mountains => "mountains",
            Group::GroundNatural => "ground_natural",
            Group::GroundBuilt => "ground_built",
            Group::Buildings => "buildings",
            Group::Vehicles => "vehicles",
            Group::Clothing => "clothing",
        }
    }

    pub fn from_key(k: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.key() == k)
    }

    /// The ADE20K classes (0-based indices of the 150) of the group.
    pub fn classes(self) -> &'static [usize] {
        match self {
            // tree, grass, plant, field, flower, palm
            Group::Vegetation => &[4, 9, 17, 29, 66, 72],
            // water, sea, river, fountain, swimming pool, waterfall, lake
            Group::Water => &[21, 26, 60, 104, 109, 113, 128],
            // mountain, rock, hill
            Group::Mountains => &[16, 34, 68],
            // earth, sand, dirt track, land
            Group::GroundNatural => &[13, 46, 91, 94],
            // floor, road, sidewalk, path, runway, pier
            Group::GroundBuilt => &[3, 6, 11, 52, 54, 140],
            // wall, building, ceiling, windowpane, door, house, fence, railing, column, skyscraper, stairs, stairway,
            // bridge, hovel, tower, awning
            Group::Buildings => &[0, 1, 5, 8, 14, 25, 32, 38, 42, 48, 53, 59, 61, 79, 84, 86],
            // car, boat, bus, truck, airplane, van, ship, minibike, bicycle
            Group::Vehicles => &[20, 76, 80, 83, 90, 102, 103, 116, 127],
            // apparel
            Group::Clothing => &[92],
        }
    }
}

/// Short side of the working size (the training crops of the network were 512).
pub const SHORT_SIDE: u32 = 512;
/// A group covering less than this share of the picture (its box) is computed a second time in its box.
const SMALL_BOX: f32 = 0.2;

/// Longest side of the working size (very wide pictures and boxes get a shorter short side).
pub const LONG_SIDE_MAX: u32 = 1024;

/// Working size of a picture of `w × h`: short side `short` (the long side at most [`LONG_SIDE_MAX`]), both sides
/// multiples of [`STRIDE`] and at least 7 of them (the coarsest stage of the backbone holds one window).
pub fn input_size(w: u32, h: u32, short: u32) -> (u32, u32) {
    let s = (short as f32 / w.min(h).max(1) as f32).min(LONG_SIDE_MAX as f32 / w.max(h).max(1) as f32);
    let round = |v: f32| ((v / STRIDE as f32).round() as u32).max(7) * STRIDE as u32;
    (round(w as f32 * s), round(h as f32 * s))
}

/// Rows of the group matrix: one per group, then one for all classes (the total).
fn group_matrix() -> Vec<f32> {
    let rows = Group::ALL.len() + 1;
    let mut m = vec![0f32; rows * CLASSES];
    for (r, g) in Group::ALL.iter().enumerate() {
        for &c in g.classes() {
            m[r * CLASSES + c] = 1.0;
        }
    }
    m[Group::ALL.len() * CLASSES..].iter_mut().for_each(|v| *v = 1.0);
    m
}

/// The scene class network: on the graphics card when it can (`crate::oneformer_gpu`, one recording for the working
/// size in use), otherwise and after any failure on the card on the processor (`crate::oneformer`, the reference).
pub struct SceneNet {
    cpu: OneFormer,
    gpu: Mutex<Card>,
}

#[derive(Default)]
struct Card {
    /// the card failed (or is not offered): the processor computes from now on
    off: bool,
    model: Option<crate::oneformer_gpu::OneFormerGpu>,
}

impl SceneNet {
    pub fn load(file: &std::path::Path) -> Result<SceneNet, String> {
        Ok(SceneNet { cpu: OneFormer::load(file)?, gpu: Mutex::new(Card::default()) })
    }

    /// Score sums `[cells × (groups + 1)]` of a picture of a working size, and whether the card computed them.
    fn sums(&self, img: &RgbImage) -> Result<(Vec<f32>, bool), String> {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let mut card = self.gpu.lock().unwrap_or_else(|e| e.into_inner());
        if !card.off {
            if card.model.as_ref().is_none_or(|m| (m.w, m.h) != (w, h)) {
                // one recording at a time (its card memory is given back first)
                card.model = None;
                match crate::oneformer_gpu::OneFormerGpu::new(&self.cpu, w, h, &group_matrix()) {
                    Ok(m) => card.model = Some(m),
                    Err(pools::GpuError::Unavailable) | Err(pools::GpuError::TooLarge) => card.off = true,
                    Err(e) => {
                        eprintln!("scene classes: card not used ({e:?}), processor from now on");
                        card.off = true;
                    }
                }
            }
            if let Some(m) = &card.model {
                let mut failed = None;
                match pools::compute_path::on_card(pools::Stage::SceneClasses, || m.run(img).map_err(|e| failed = Some(e)).ok()).ok_or(failed) {
                    Ok(v) => return Ok((v, true)),
                    Err(e) => {
                        eprintln!("scene classes: the graphics card failed, the processor computes from now on: {e:?}");
                        card.off = true;
                        card.model = None;
                    }
                }
            }
        }
        drop(card);
        let _step = pools::compute_path::on_processor(pools::Stage::SceneClasses, None);
        let s = self.cpu.run(img)?;
        Ok((cpu_sums(&s), false))
    }
}

/// [`SceneNet::sums`] on the processor: the class scores summed by the group matrix.
fn cpu_sums(s: &Scores) -> Vec<f32> {
    let cells = s.w * s.h;
    let m = group_matrix();
    let rows = m.len() / CLASSES;
    let mut out = vec![0f32; cells * rows];
    for r in 0..rows {
        for c in 0..CLASSES {
            if m[r * CLASSES + c] == 0.0 {
                continue;
            }
            let row = &s.classes[c * cells..(c + 1) * cells];
            for (p, v) in row.iter().enumerate() {
                out[p * rows + r] += v;
            }
        }
    }
    out
}

/// The share of every group per cell of a picture at its working size.
pub struct Analysis {
    /// grid of the shares (stride 4 of the working size)
    w: usize,
    h: usize,
    /// `[groups × cells]`
    shares: Vec<f32>,
    /// computed on the card
    pub card: bool,
}

/// Compute the group shares of an upright 8-bit sRGB picture.
pub fn analyse(net: &SceneNet, img: &RgbImage) -> Result<Analysis, String> {
    let (w, h) = input_size(img.width(), img.height(), SHORT_SIDE);
    let small = image::imageops::resize(img, w, h, image::imageops::FilterType::Triangle);
    let (sums, card) = net.sums(&small)?;
    Ok(Analysis::from_sums(&sums, w as usize / 4, h as usize / 4, card))
}

impl Analysis {
    /// From score sums `[cells × (groups + 1)]` (the last column: all classes).
    fn from_sums(sums: &[f32], w: usize, h: usize, card: bool) -> Analysis {
        let rows = Group::ALL.len() + 1;
        let cells = w * h;
        let mut shares = vec![0f32; Group::ALL.len() * cells];
        for p in 0..cells {
            let t = sums[p * rows + rows - 1];
            for g in 0..Group::ALL.len() {
                shares[g * cells + p] = if t > 1e-6 { (sums[p * rows + g] / t).clamp(0.0, 1.0) } else { 0.0 };
            }
        }
        Analysis { w, h, shares, card }
    }

    fn share(&self, group: Group) -> &[f32] {
        let i = Group::ALL.iter().position(|g| *g == group).unwrap_or(0);
        let cells = self.w * self.h;
        &self.shares[i * cells..(i + 1) * cells]
    }

    /// Weights of `group` in the size `w × h` (bilinear from the score grid).
    pub fn weights(&self, group: Group, w: usize, h: usize) -> Vec<f32> {
        segment_resize(self.share(group), self.w, self.h, w, h)
    }

    /// Classes present: the groups with at least `min` of the picture above one half.
    pub fn present(&self, min: f32) -> Vec<Group> {
        Group::ALL
            .into_iter()
            .filter(|g| {
                let s = self.share(*g);
                s.iter().filter(|v| **v > 0.5).count() as f32 >= min * s.len() as f32
            })
            .collect()
    }
}

/// Bounding box (x0, y0, x1, y1, as shares 0..1) of the cells above one half; `None`: no such cell.
fn bounds(v: &[f32], w: usize, h: usize) -> Option<[f32; 4]> {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if v[y * w + x] > 0.5 {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
    }
    (x1 >= x0 && y1 >= y0 && x0 < w).then(|| [x0 as f32 / w as f32, y0 as f32 / h as f32, (x1 + 1) as f32 / w as f32, (y1 + 1) as f32 / h as f32])
}

/// The box of a small group, widened by half its size on every side and to at least a quarter of the short side
/// of the picture; `None` when the group is large (or absent).
pub fn zoom_box(v: &[f32], w: usize, h: usize) -> Option<[f32; 4]> {
    let b = bounds(v, w, h)?;
    let (bw, bh) = (b[2] - b[0], b[3] - b[1]);
    if bw * bh >= SMALL_BOX {
        return None;
    }
    let aspect = w as f32 / h as f32;
    // at least a quarter of the short side, in shares of each axis
    let (min_w, min_h) = if aspect >= 1.0 { (0.25 / aspect, 0.25) } else { (0.25, 0.25 * aspect) };
    let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
    let (hw, hh) = ((bw * 2.0).max(min_w) / 2.0, (bh * 2.0).max(min_h) / 2.0);
    // the box gets the aspect of the picture (the second computation then has the working size of the first, the
    // network on the card is reused): the shorter side of the box grows, then the box is moved into the picture
    // in shares of each axis the same aspect as the picture means equal halves
    let half = hw.max(hh).min(0.5);
    let (hw, hh) = (half, half);
    let x0 = (cx - hw).clamp(0.0, 1.0 - 2.0 * hw);
    let y0 = (cy - hh).clamp(0.0, 1.0 - 2.0 * hh);
    Some([x0, y0, x0 + 2.0 * hw, y0 + 2.0 * hh])
}

/// Weights of `group` for the picture `img` (its size), with the second, enlarged computation of a small group.
/// `step` is asked before the second computation (`false`: stop there with the coarse result).
pub fn group_weights(net: &SceneNet, img: &RgbImage, a: &Analysis, group: Group, step: &mut dyn FnMut() -> bool) -> Result<Vec<f32>, String> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut out = a.weights(group, w, h);
    let Some(b) = zoom_box(a.share(group), a.w, a.h) else { return Ok(out) };
    if !step() {
        return Ok(out);
    }
    let (px0, py0) = ((b[0] * w as f32) as u32, (b[1] * h as f32) as u32);
    let (px1, py1) = (((b[2] * w as f32).ceil() as u32).min(w as u32), ((b[3] * h as f32).ceil() as u32).min(h as u32));
    let (cw, ch) = (px1.saturating_sub(px0), py1.saturating_sub(py0));
    if cw < 16 || ch < 16 {
        return Ok(out);
    }
    // the crop at the working size of the whole picture (same aspect, see [`zoom_box`])
    let crop = image::imageops::crop_imm(img, px0, py0, cw, ch).to_image();
    let (iw, ih) = input_size(img.width(), img.height(), SHORT_SIDE);
    let small = image::imageops::resize(&crop, iw, ih, image::imageops::FilterType::Triangle);
    let (sums, card) = net.sums(&small)?;
    let fine = Analysis::from_sums(&sums, iw as usize / 4, ih as usize / 4, card);
    let fw = fine.weights(group, cw as usize, ch as usize);
    // the finer result inside the box, blended into the coarse one over a border of 1/16 of the box; sides of the
    // box on the edge of the picture need no blending
    let border = (cw.min(ch) as f32 / 16.0).max(1.0);
    let (cwu, chu) = (cw as usize, ch as usize);
    let open = [px0 == 0, py0 == 0, px1 as usize == w, py1 as usize == h];
    for y in 0..chu {
        for x in 0..cwu {
            let mut d = f32::MAX;
            for (side, dist) in [x, y, cwu - 1 - x, chu - 1 - y].into_iter().enumerate() {
                if !open[side] {
                    d = d.min(dist as f32);
                }
            }
            let t = (d / border).min(1.0);
            let o = &mut out[(py0 as usize + y) * w + px0 as usize + x];
            *o = *o * (1.0 - t) + fw[y * cwu + x] * t;
        }
    }
    Ok(out)
}

/// Bilinear resampling of a weight map (cell centres, edges repeated).
fn segment_resize(src: &[f32], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<f32> {
    crate::nn::resize_bilinear(src, sh, sw, 1, dh, dw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_classes_are_disjoint() {
        let mut seen = std::collections::HashSet::new();
        for g in Group::ALL {
            assert_eq!(Group::from_key(g.key()), Some(g));
            for &c in g.classes() {
                assert!(c < CLASSES && seen.insert(c), "{g:?} {c}");
            }
        }
        // sky (2) and person (12) belong to no group
        assert!(!seen.contains(&2) && !seen.contains(&12));
    }

    #[test]
    fn input_size_keeps_aspect_in_multiples_of_32() {
        assert_eq!(input_size(6000, 4000, 512), (768, 512));
        assert_eq!(input_size(4000, 6000, 512), (512, 768));
        let (w, h) = input_size(100, 3000, 512);
        assert!(w % 32 == 0 && h % 32 == 0 && w >= 224);
    }

    #[test]
    fn share_is_the_part_of_the_group() {
        let (w, h) = (2, 1);
        let mut classes = vec![0f32; CLASSES * 2];
        // pixel 0: tree 3, sky 1 → 0.75 vegetation; pixel 1: only sky
        classes[4 * 2] = 3.0;
        classes[2 * 2] = 1.0;
        classes[2 * 2 + 1] = 2.0;
        let a = Analysis::from_sums(&cpu_sums(&Scores { w, h, classes }), w, h, false);
        let s = a.share(Group::Vegetation);
        assert!((s[0] - 0.75).abs() < 1e-6 && s[1] == 0.0);
    }

    #[test]
    fn only_small_groups_get_a_zoom_box() {
        let (w, h) = (40, 30);
        let mut v = vec![0f32; w * h];
        for y in 10..13 {
            for x in 20..23 {
                v[y * w + x] = 1.0;
            }
        }
        let b = zoom_box(&v, w, h).expect("small");
        assert!(b[0] <= 0.5 && b[2] >= 0.575 && b[1] <= 10.0 / 30.0 && b[3] >= 13.0 / 30.0);
        assert!(zoom_box(&vec![1.0; w * h], w, h).is_none());
        assert!(zoom_box(&vec![0.0; w * h], w, h).is_none());
    }

    /// Real photos: GRAINEO_TEST_ONEFORMER=<safetensors> GRAINEO_TEST_SCENE_PHOTOS=<folder of JPEG/PNG copies>;
    /// writes `<name>-<group>.png` overlays into GRAINEO_TEST_SCENE_OUT (if set) and prints times and shares.
    #[test]
    fn groups_on_photos() {
        let (Some(file), Some(dir)) = (std::env::var_os("GRAINEO_TEST_ONEFORMER"), std::env::var_os("GRAINEO_TEST_SCENE_PHOTOS")) else { return };
        let mut file = std::path::PathBuf::from(file);
        if file.extension().is_some_and(|e| e == "bin") {
            let out = std::env::temp_dir().join(format!("oneformer-groups-{}.safetensors", std::process::id()));
            crate::pth::to_safetensors(&file, &out, &crate::oneformer::is_needed).unwrap();
            file = out;
        }
        let net = SceneNet::load(&file).unwrap();
        let out = std::env::var_os("GRAINEO_TEST_SCENE_OUT").map(std::path::PathBuf::from);
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        names.sort();
        for p in names {
            let Ok(img) = image::open(&p) else { continue };
            let img = image::imageops::resize(&img.to_rgb8(), 1024, (1024.0 * img.height() as f32 / img.width() as f32) as u32, image::imageops::FilterType::Triangle);
            let t = sysdirs::clock::Instant::now();
            let a = analyse(&net, &img).unwrap();
            let first = t.elapsed();
            for g in a.present(0.005) {
                let t = sysdirs::clock::Instant::now();
                let wts = group_weights(&net, &img, &a, g, &mut || true).unwrap();
                let cover = wts.iter().filter(|v| **v > 0.5).count() as f32 / wts.len() as f32;
                eprintln!("{} {g:?}: {:.1} % (analysis {first:?}, group {:?})", p.display(), cover * 100.0, t.elapsed());
                if let Some(o) = &out {
                    let ov = image::RgbImage::from_fn(img.width(), img.height(), |x, y| {
                        let a = wts[(y * img.width() + x) as usize] * 0.6;
                        let q = img.get_pixel(x, y);
                        image::Rgb([0, 1, 2].map(|c| (q[c] as f32 * (1.0 - a) + [255.0, 60.0, 30.0][c] * a) as u8))
                    });
                    std::fs::create_dir_all(o).unwrap();
                    ov.save(o.join(format!("{}-{}.png", p.file_stem().unwrap().to_string_lossy(), g.key()))).unwrap();
                }
            }
        }
    }
}
