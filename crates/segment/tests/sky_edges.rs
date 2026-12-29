//! Measuring the edges of the sky selection on whole photos, through the way a mask really takes (`masks::apply_view`).
//! `GRAINEO_TEST_SKY_MODEL=<module folder>`, `GRAINEO_TEST_SKY_FULL=<folder of PNG files>`, `GRAINEO_TEST_SKY_OUT=<folder>`,
//! `GRAINEO_TEST_SKY_SIDES=2048,3072` (long sides of the raster; 0: that of the photo). Skipped without them.
//!
//! - `crops.txt` in the folder, lines `<name> <x> <y>`: writes `<name>-<x>-<y>-<way>.png`, 480 × 360 pixels of the photo
//!   with the sky 2 EV darker (`plain`: the photo itself, `small`: the raster of 1024 px and its soft edge).
//! - `<name>.true/light.png` (share of the sky in the light of each pixel) and `<name>.true/dark.png` (the right result
//!   2 EV darker): prints the mean errors in the zone around the edges.
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use image::{imageops, RgbImage};
use masks::{Adjustments, Document, Image, Layer, Mask, RasterData, RasterSource, View};

fn folder(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(Into::into)
}

fn linear(v: u8) -> f32 {
    let v = v as f32 / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn encoded(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    ((if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0).round() as u8
}

fn long_side(img: &RgbImage, side: u32) -> RgbImage {
    let (w, h) = img.dimensions();
    if side == 0 || side >= w.max(h) {
        return img.clone();
    }
    let scale = |v: u32| ((v as f32 * side as f32 / w.max(h) as f32).round() as u32).max(1);
    imageops::resize(img, scale(w), scale(h), imageops::FilterType::Triangle)
}

/// A layer with this raster, 2 EV darker.
fn darker(raster: RasterData, feather: f32) -> Document {
    let raster = masks::raster::remember(Arc::new(raster));
    let mask = Mask::Raster { raster, source: RasterSource::Scene { part: "sky".into() }, feather, range: None, edge: 0.0 };
    Document { version: 4, layers: vec![Layer::new(mask, Adjustments { exposure: -2.0, ..Default::default() })] }
}

/// The weights and the picture of a part of the photo.
fn part(img: &RgbImage, d: &Document, [x, y, w, h]: [u32; 4]) -> (Vec<f32>, RgbImage) {
    let crop = imageops::crop_imm(img, x, y, w, h).to_image();
    let data: Vec<f32> = crop.as_raw().iter().map(|&v| linear(v)).collect();
    let view = View { full: [img.width() as usize, img.height() as usize], offset: [x as usize, y as usize] };
    let image = || Image::new(w as usize, h as usize, &data).unwrap();
    let weights = masks::rasterize_view(image(), &d.layers[0].mask, view).unwrap();
    let out = masks::apply_view(image(), d, view).unwrap();
    (weights, RgbImage::from_raw(w, h, out.iter().map(|&v| encoded(v)).collect()).unwrap())
}

#[test]
fn whole_photos_of_a_folder() {
    let (Some(models), Some(from), Some(to)) = (folder("GRAINEO_TEST_SKY_MODEL"), folder("GRAINEO_TEST_SKY_FULL"), folder("GRAINEO_TEST_SKY_OUT")) else { return };
    let sides: Vec<u32> = std::env::var("GRAINEO_TEST_SKY_SIDES").map_or(vec![0], |s| s.split(',').map(|v| v.parse().unwrap()).collect());
    segment::runtime::set_threads(6);
    std::fs::create_dir_all(&to).unwrap();
    let crops = std::fs::read_to_string(from.join("crops.txt")).unwrap_or_default();
    let mut files: Vec<_> = std::fs::read_dir(&from).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "png")).collect();
    files.sort();
    for p in files {
        let name = p.file_stem().unwrap().to_string_lossy().to_string();
        let photo = image::open(&p).unwrap().to_rgb8();
        let small = long_side(&photo, 1024);
        let f = segment::sky::find(&models, &small, &mut |_| true).unwrap();
        println!("{name}\t{}×{}\t{}", photo.width(), photo.height(), f.note);
        let Some(w) = f.weights else { continue };
        let grey = |v: &[f32], what: &str| image::GrayImage::from_raw(small.width(), small.height(), v.iter().map(|v| (v * 255.0).round() as u8).collect()).unwrap().save(to.join(format!("{name}-{what}.png"))).unwrap();
        grey(&w, "small");
        grey(&f.open, "open");
        small.save(to.join(format!("{name}-picture.png"))).unwrap();
        let mut ways = vec![("small".to_string(), darker(RasterData::from_weights(small.width(), small.height(), &w), 0.002))];
        for side in &sides {
            let t = Instant::now();
            let big = long_side(&photo, *side);
            let scaled = t.elapsed();
            let t = Instant::now();
            let data = segment::sky_edges::draw(&big, &small, &w, &f.open);
            println!("\tside {side}: scale {} ms, draw {} ms", scaled.as_millis(), t.elapsed().as_millis());
            image::GrayImage::from_raw(big.width(), big.height(), data.clone()).unwrap().save(to.join(format!("{name}-raster-{side}.png"))).unwrap();
            ways.push((side.to_string(), darker(RasterData { width: big.width(), height: big.height(), data }, 0.0)));
        }
        for c in crops.lines() {
            let c: Vec<&str> = c.split_whitespace().collect();
            if c[0] != name {
                continue;
            }
            let area = [c[1].parse().unwrap(), c[2].parse().unwrap(), 480, 360];
            let file = |way: &str| to.join(format!("{name}-{}-{}-{way}.png", c[1], c[2]));
            imageops::crop_imm(&photo, area[0], area[1], 480, 360).to_image().save(file("plain")).unwrap();
            for (way, d) in &ways {
                part(&photo, d, area).1.save(file(way)).unwrap();
            }
        }
        let truth = from.join(format!("{name}.true"));
        let Ok(light) = image::open(truth.join("light.png")) else { continue };
        let (light, dark) = (light.to_luma8(), image::open(truth.join("dark.png")).unwrap().to_rgb8());
        let zone = zone(&light, 6);
        for (way, d) in &ways {
            let (weights, out) = part(&photo, d, [0, 0, photo.width(), photo.height()]);
            let (mut n, mut e, mut tone, mut bright, mut deep) = (0.0f64, 0.0, 0.0, 0.0, 0.0);
            for i in (0..weights.len()).filter(|&i| zone[i]) {
                n += 1.0;
                e += (weights[i] - light.as_raw()[i] as f32 / 255.0).abs() as f64;
                let v = |img: &RgbImage| img.as_raw()[i * 3..i * 3 + 3].iter().map(|&v| v as f64).sum::<f64>() / 3.0;
                let d = v(&out) - v(&dark);
                tone += d.abs();
                bright += (d > 20.0) as u8 as f64;
                deep += (d < -20.0) as u8 as f64;
            }
            println!("\t{way}: weight error {:.4}, tone error {:.2} of 255, too bright {:.2} %, too dark {:.2} %", e / n, tone / n, 100.0 * bright / n, 100.0 * deep / n);
        }
    }
}

/// Pixels within `r` of one that is neither all sky nor all land.
fn zone(light: &image::GrayImage, r: usize) -> Vec<bool> {
    let (w, h) = (light.width() as usize, light.height() as usize);
    let mixed: Vec<bool> = light.as_raw().iter().map(|&v| v > 2 && v < 253).collect();
    let mut rows = vec![false; w * h];
    for i in (0..w * h).filter(|&i| mixed[i]) {
        let (x, y) = (i % w, i / w);
        rows[y * w + x.saturating_sub(r)..=y * w + (x + r).min(w - 1)].fill(true);
    }
    let mut out = vec![false; w * h];
    for i in (0..w * h).filter(|&i| rows[i]) {
        for y in (i / w).saturating_sub(r)..=(i / w + r).min(h - 1) {
            out[y * w + i % w] = true;
        }
    }
    out
}
