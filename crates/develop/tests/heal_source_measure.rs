//! Measurement (ignored by default): the automatic source of a heal spot, the simple choice beside the spot (up to
//! 1.9.3-test.1) against `develop::spots::suggest_source`. On clean places of real photos, each spot is healed from
//! the chosen source; the result should look like the place itself, so the error inside the circle (RMS, linear light)
//! measures how much foreign structure the source carries in (a cloud edge in blue sky).
//!
//! `GRAINEO_HEAL_PHOTOS=<folder with 32-bit BMP views of personless photos>`
//! `cargo test --release -p develop --test heal_source_measure -- --ignored --nocapture`
use std::path::Path;

fn read_bmp(p: &Path) -> (usize, usize, Vec<u8>) {
    let b = std::fs::read(p).unwrap();
    let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let (off, w, h, bpp) = (u32_at(10) as usize, u32_at(18) as usize, u32_at(22) as i32, u16::from_le_bytes([b[28], b[29]]) as usize);
    assert_eq!(bpp, 32, "32-bit BMP (sips -s format bmp)");
    let (rows, down) = (h.unsigned_abs() as usize, h < 0);
    let mut rgb = vec![0u8; w * rows * 3];
    for y in 0..rows {
        let src = if down { y } else { rows - 1 - y };
        for x in 0..w {
            let i = off + (src * w + x) * 4;
            rgb[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&[b[i + 2], b[i + 1], b[i]]);
        }
    }
    (w, rows, rgb)
}

fn lin(v: u8) -> f32 {
    let v = v as f32 / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// RMS error inside the circle after healing it from `source` (normalised coordinates).
fn heal_error(w: usize, h: usize, data: &[f32], c: [f32; 2], radius: f32, source: [f32; 2]) -> Option<f64> {
    let img = retouch::Image::new(w, h, data).ok()?;
    let r = radius * w as f32;
    let mask = retouch::Mask::circle([c[0] * w as f32, c[1] * h as f32], r, 0.6).ok()?;
    let s = retouch::Source { dx: ((source[0] - c[0]) * w as f32).round() as i32, dy: ((source[1] - c[1]) * h as f32).round() as i32 };
    let p = retouch::compute(img, &mask, s, retouch::Options::default()).ok()?;
    let out = p.apply(img).ok()?;
    let [x0, y0, bw, bh] = mask.bounds();
    let (mut sum, mut n) = (0.0f64, 0usize);
    for y in y0..y0 + bh {
        for x in x0..x0 + bw {
            if mask.weights()[(y - y0) * bw + x - x0] > 0.0 {
                for k in 0..3 {
                    let i = (y * w + x) * 3 + k;
                    sum += ((out[i] - data[i]) as f64).powi(2);
                    n += 1;
                }
            }
        }
    }
    Some((sum / n.max(1) as f64).sqrt())
}

#[test]
#[ignore = "measurement on real photos, GRAINEO_HEAL_PHOTOS"]
fn simple_against_suggested_source() {
    let Some(dir) = std::env::var_os("GRAINEO_HEAL_PHOTOS") else { return };
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "bmp")).collect();
    files.sort();
    let radius = 0.015;
    for f in files {
        let (w, h, rgb) = read_bmp(&f);
        let data: Vec<f32> = rgb.iter().map(|&v| lin(v)).collect();
        let (mut old, mut new, mut worse, mut n, mut worst_old, mut worst_new) = (0.0, 0.0, 0, 0, 0.0f64, 0.0f64);
        let t = std::time::Instant::now();
        for j in 1..8 {
            for i in 1..12 {
                let c = [i as f32 / 12.0, j as f32 / 8.0];
                let beside = { let d = 3.0 * radius; [if c[0] + d < 0.97 { c[0] + d } else { c[0] - d }, c[1]] };
                let Some(suggested) = develop::spots::suggest_source(&rgb, w, h, c, radius) else { continue };
                let (Some(a), Some(b)) = (heal_error(w, h, &data, c, radius, beside), heal_error(w, h, &data, c, radius, suggested)) else { continue };
                old += a;
                new += b;
                worst_old = worst_old.max(a);
                worst_new = worst_new.max(b);
                worse += (b > a * 1.25 + 1e-4) as usize;
                n += 1;
            }
        }
        println!(
            "{}: {n} spots, RMS mean beside {:.4} / suggested {:.4}, worst {:.4} / {:.4}, suggested clearly worse at {worse}, {:.0} ms per suggestion",
            f.file_name().unwrap().to_string_lossy(),
            old / n as f64,
            new / n as f64,
            worst_old,
            worst_new,
            t.elapsed().as_secs_f64() * 1000.0 / n.max(1) as f64 / 3.0
        );
    }
}
