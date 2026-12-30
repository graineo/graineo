//! `preview-delta <file.x3f> <out-dir> [--plain] [--nr] [--exposure <ev>]`: how far the fitted view of a Sigma photo from the own preview chain
//! (`Session::preview_linear` with its own noise reduction, what a weak computer shows before zooming) is from the
//! fitted view of the exact base (`Preview::from_spp`), both at the app's preview size and with the default settings.
//! Prints ΔE00 mean / p99 / p99.9 / max with the place of the largest deviation and of the worst 48 px block, and
//! writes `<name>-fit.png` (preview | exact) and `<name>-worst3x.png` (the worst block's surroundings, 3× nearest).
//! `--plain`: the preview without its noise reduction (as opened while the exact base is coming). `--nr`: noise sliders
//! at their maximum (strong noise reduction); `--exposure <ev>`: exposure raised (blown highlights). The case is part
//! of the file names (`<name>[-nr][-ev<ev>]`).

use anyhow::{Context, Result};
use develop::session::{Preview, Session};
use develop::{Rgb16, Settings};
use rayon::prelude::*;

/// Longest edge of the app's preview (`jobs::PREVIEW_EDGE`).
const EDGE: usize = develop::detail_stats::MEASURE_EDGE;
/// Block for the worst place (mean ΔE00 over the block).
const BLOCK: usize = 48;
/// Side of the enlarged crop around the worst block (source pixels).
const CROP: usize = 160;

fn resize(img: &Rgb16, w: usize, h: usize) -> Rgb16 {
    if (img.width, img.height) == (w, h) {
        return Rgb16 { width: w, height: h, data: img.data.clone() };
    }
    let buf = image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_raw(img.width as u32, img.height as u32, img.data.clone()).expect("size");
    let r = image::imageops::resize(&buf, w as u32, h as u32, image::imageops::FilterType::Triangle);
    Rgb16 { width: w, height: h, data: r.into_raw() }
}

fn to8(img: &Rgb16) -> Vec<u8> {
    img.data.iter().map(|v| (v >> 8) as u8).collect()
}

fn side_by_side(a: &[u8], b: &[u8], w: usize, h: usize, gap: usize) -> image::RgbImage {
    let mut out = image::RgbImage::from_pixel((2 * w + gap) as u32, h as u32, image::Rgb([128, 128, 128]));
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            out.put_pixel(x as u32, y as u32, image::Rgb([a[i], a[i + 1], a[i + 2]]));
            out.put_pixel((w + gap + x) as u32, y as u32, image::Rgb([b[i], b[i + 1], b[i + 2]]));
        }
    }
    out
}

fn crop3(src: &[u8], w: usize, x0: usize, y0: usize, side: usize) -> Vec<u8> {
    let n = side * 3;
    let mut out = vec![0u8; n * n * 3];
    for y in 0..n {
        for x in 0..n {
            let i = ((y0 + y / 3) * w + x0 + x / 3) * 3;
            let o = (y * n + x) * 3;
            out[o..o + 3].copy_from_slice(&src[i..i + 3]);
        }
    }
    out
}

pub fn run(file: &str, out: &str, flags: &[String]) -> Result<()> {
    let plain = flags.iter().any(|f| f == "--plain");
    let mut s = Settings::default();
    let mut name = std::path::Path::new(file).file_stem().context("name")?.to_string_lossy().to_string();
    if flags.iter().any(|f| f == "--nr") {
        s.nr_luma = 1.0;
        s.nr_chroma = 1.0;
        name.push_str("-nr");
    }
    if let Some(ev) = flags.iter().position(|f| f == "--exposure").and_then(|i| flags.get(i + 1)).and_then(|v| v.parse::<f64>().ok()) {
        s.exposure = ev;
        name.push_str(&format!("-ev{ev}"));
    }
    std::fs::create_dir_all(out)?;
    let clock = std::time::Instant::now();
    let session = Session::open(file).map_err(|e| anyhow::anyhow!("{e}"))?;
    let path = std::path::PathBuf::from(file);
    let mut steps = vec![("open", clock.elapsed())];
    let t = std::time::Instant::now();
    let mut last = t;
    let mut step = |name| {
        steps.push((name, last.elapsed()));
        last = std::time::Instant::now();
    };
    let (small, factor) = session.preview_linear(EDGE);
    step("layers");
    let small = session.with_highlights(small, factor);
    step("highlights");
    let own = if plain { Settings { denoise: false, ..s.clone() } } else { s.clone() };
    let preview = Preview::developed_at(small, factor, &session.cal, &own, &path);
    step("noise reduction, lens");
    let fast = preview.render(&session.cal, &s);
    step("first render");
    // a slider moves
    for i in 1..=5 {
        std::hint::black_box(preview.render(&session.cal, &Settings { exposure: s.exposure - 0.1 * f64::from(i), ..s.clone() }));
    }
    step("five more renders");
    println!("{name}: {}", steps.iter().map(|(n, d)| format!("{n} {:.0} ms", d.as_secs_f64() * 1e3)).collect::<Vec<_>>().join(", "));
    let t_fast = t.elapsed().as_secs_f64();
    let t = std::time::Instant::now();
    let base = session.ensure_spp(&s).map_err(anyhow::Error::msg)?;
    let exact = Preview::from_spp(&base, base.matrix(&session.cal), EDGE).render(&session.cal, &s);
    let t_exact = t.elapsed().as_secs_f64();
    let (w, h) = (fast.width.min(exact.width), fast.height.min(exact.height));
    let (fast, exact_r) = (resize(&fast, w, h), resize(&exact, w, h));
    let de: Vec<f32> = fast.data.par_chunks(3).zip(exact_r.data.par_chunks(3)).map(|(p, q)| develop::visual_equivalence::de00_srgb16(p, q) as f32).collect();
    let mut sorted = de.clone();
    sorted.par_sort_unstable_by(f32::total_cmp);
    let q = |p: f64| sorted[((sorted.len() - 1) as f64 * p) as usize];
    let mean = de.iter().map(|v| *v as f64).sum::<f64>() / de.len() as f64;
    let (imax, max) = de.iter().enumerate().fold((0, 0f32), |(bi, bv), (i, v)| if *v > bv { (i, *v) } else { (bi, bv) });
    // worst block
    let (bw, bh) = (w / BLOCK, h / BLOCK);
    let mut worst = (0usize, 0usize, 0f64);
    for by in 0..bh {
        for bx in 0..bw {
            let mut sum = 0f64;
            for y in by * BLOCK..(by + 1) * BLOCK {
                sum += de[y * w + bx * BLOCK..y * w + (bx + 1) * BLOCK].iter().map(|v| *v as f64).sum::<f64>();
            }
            let m = sum / (BLOCK * BLOCK) as f64;
            if m > worst.2 {
                worst = (bx * BLOCK, by * BLOCK, m);
            }
        }
    }
    println!(
        "{name}: {w}×{h} (preview {}×{} factor {factor}, exact {}×{}), fast {t_fast:.2} s, base+preview {t_exact:.2} s{}",
        fast.width,
        fast.height,
        exact.width,
        exact.height,
        if plain { ", preview without noise reduction" } else { "" }
    );
    println!(
        "{name}: ΔE00 mean {mean:.2}, p99 {:.2}, p99.9 {:.2}, max {max:.2} at ({}, {}); worst {BLOCK}px block mean {:.2} at ({}, {}); share > 2: {:.2} %, > 3: {:.2} %",
        q(0.99),
        q(0.999),
        imax % w,
        imax / w,
        worst.2,
        worst.0,
        worst.1,
        100.0 * de.iter().filter(|v| **v > 2.0).count() as f64 / de.len() as f64,
        100.0 * de.iter().filter(|v| **v > 3.0).count() as f64 / de.len() as f64,
    );
    let (a8, b8) = (to8(&fast), to8(&exact_r));
    side_by_side(&a8, &b8, w, h, 16).save(format!("{out}/{name}-fit.png"))?;
    let side = CROP.min(w).min(h);
    let x0 = (worst.0 + BLOCK / 2).saturating_sub(side / 2).min(w - side);
    let y0 = (worst.1 + BLOCK / 2).saturating_sub(side / 2).min(h - side);
    side_by_side(&crop3(&a8, w, x0, y0, side), &crop3(&b8, w, x0, y0, side), side * 3, side * 3, 12).save(format!("{out}/{name}-worst3x.png"))?;
    let map: Vec<u8> = de.iter().map(|v| ((v / 4.0).min(1.0) * 255.0) as u8).collect();
    image::GrayImage::from_raw(w as u32, h as u32, map).context("map")?.save(format!("{out}/{name}-de.png"))?;
    Ok(())
}
