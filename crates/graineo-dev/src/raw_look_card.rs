//! `graineo-dev raw-look-card FILE OUTDIR [--runs N] [--plain]`: the output stage of a non-Sigma RAW handing its image
//! to the look chain on the card (`rawdev` `OutputData::keep`) against reading it back first
//! (`GRAINEO_RAW_LOOK_CARD=0`). Per mode: full resolution cropped (first run fused, then from the detail stage kept on
//! the card, exposure nudged per run as when dragging) and the preview; times as median, ΔE00 between the modes.
//! `--plain`: default settings (no look, no crop) instead of the test edit; `--no-grade`: the edit without colour grading;
//! `--settings FILE`: the settings from a JSON file instead.

use std::path::Path;
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use develop::{Rgb16, Settings};
use rayon::prelude::*;

fn edit() -> Settings {
    let mut s = Settings::default();
    s.clarity = 0.25;
    s.vibrance = 0.15;
    s.grade_shadows = [220.0, 0.15];
    s.grade_highlights = [40.0, 0.1];
    s.vignette = -0.15;
    s.hsl[2] = [0.05, 0.1, 0.0];
    s.sharpen = 0.3;
    s.crop = [0.5, 0.5, 0.8, 0.8];
    s.crop_angle = 2.0;
    s
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

struct Mode {
    first: f64,
    resident: f64,
    preview: f64,
    full: Rgb16,
    full_resident: Rgb16,
    preview_img: Rgb16,
}

fn run_mode(file: &str, s: &Settings, runs: usize, card: bool) -> Result<Mode> {
    // SAFETY: single-threaded command; the variable is only read by the rendering called below
    unsafe { std::env::set_var("GRAINEO_RAW_LOOK_CARD", if card { "1" } else { "0" }) };
    let doc = rawdev::RawDoc::open(Path::new(file), &|| true).map_err(|e| anyhow!(e))?.context("cancelled")?;
    let t = Instant::now();
    let full = doc.render_full_cropped(s).map_err(|e| anyhow!(e))?;
    let first = t.elapsed().as_secs_f64() * 1e3;
    let mut times = Vec::new();
    for k in 1..=runs {
        let mut s2 = s.clone();
        s2.exposure += 0.01 * k as f64;
        let t = Instant::now();
        doc.render_full_cropped(&s2).map_err(|e| anyhow!(e))?;
        times.push(t.elapsed().as_secs_f64() * 1e3);
    }
    let full_resident = doc.render_full_cropped(s).map_err(|e| anyhow!(e))?;
    let st = doc.preview_stage(s);
    let mut ptimes = Vec::new();
    for k in 0..runs {
        let mut s2 = s.clone();
        s2.exposure += 0.01 * k as f64;
        let t = Instant::now();
        doc.render_stage_gpu(&st, &s2).context("preview not on the card")?;
        ptimes.push(t.elapsed().as_secs_f64() * 1e3);
    }
    let preview_img = doc.render_stage_gpu(&st, s).context("preview not on the card")?;
    Ok(Mode { first, resident: median(times), preview: median(ptimes), full, full_resident, preview_img })
}

fn compare(name: &str, a: &Rgb16, b: &Rgb16) -> String {
    if (a.width, a.height) != (b.width, b.height) {
        return format!("{name}\tsize differs {}×{} / {}×{}", a.width, a.height, b.width, b.height);
    }
    let mut de: Vec<f32> = a.data.par_chunks(3).zip(b.data.par_chunks(3)).map(|(x, y)| if x == y { 0.0 } else { crate::raw_compare::de2000(crate::gpu_compare::lab16(x), crate::gpu_compare::lab16(y)) }).collect();
    let same = de.iter().filter(|&&d| d == 0.0).count() as f64 / de.len() as f64;
    let mean = de.iter().map(|&d| d as f64).sum::<f64>() / de.len() as f64;
    de.par_sort_unstable_by(|x, y| x.total_cmp(y));
    let p = |q: f64| de[((de.len() - 1) as f64 * q) as usize];
    format!("{name}\t{}×{}\tidentical {:.1} %\tmean {mean:.4}\tp99 {:.4}\tp99.9 {:.4}\tmax {:.3}", a.width, a.height, same * 100.0, p(0.99), p(0.999), de[de.len() - 1])
}

fn save(img: &Rgb16, path: &Path) -> Result<()> {
    let buf = image::ImageBuffer::<image::Rgb<u16>, _>::from_raw(img.width as u32, img.height as u32, img.data.clone()).context("image")?;
    buf.save(path)?;
    Ok(())
}

pub fn run(file: &str, args: &[String]) -> Result<()> {
    let out = Path::new(args.first().context("output folder missing")?);
    std::fs::create_dir_all(out)?;
    let runs = args.iter().position(|a| a == "--runs").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(5);
    let mut s = if args.iter().any(|a| a == "--plain") { Settings::default() } else { edit() };
    if args.iter().any(|a| a == "--no-grade") {
        s.grade_shadows = [0.0, 0.0];
        s.grade_highlights = [0.0, 0.0];
    }
    if let Some(f) = args.iter().position(|a| a == "--settings").and_then(|i| args.get(i + 1)) {
        s = serde_json::from_str(&std::fs::read_to_string(f)?)?;
    }
    let before = run_mode(file, &s, runs, false)?;
    let after = run_mode(file, &s, runs, true)?;
    let stem = Path::new(file).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    println!("TIME\t{stem}\tread back first\tfull first {:.0} ms\tfull resident {:.0} ms\tpreview {:.1} ms", before.first, before.resident, before.preview);
    println!("TIME\t{stem}\ton the card\tfull first {:.0} ms\tfull resident {:.0} ms\tpreview {:.1} ms", after.first, after.resident, after.preview);
    println!("{}", compare("DE full", &before.full, &after.full));
    println!("{}", compare("DE full resident", &before.full_resident, &after.full_resident));
    println!("{}", compare("DE preview", &before.preview_img, &after.preview_img));
    save(&before.full, &out.join(format!("{stem}-before.png")))?;
    save(&after.full, &out.join(format!("{stem}-after.png")))?;
    Ok(())
}
