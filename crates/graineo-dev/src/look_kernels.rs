//! `graineo-dev look-kernels <in.png|jpg|tif> <out-prefix> --json '<settings>' [--width W] [--runs N]`: runs one
//! (already developed) picture through the look stage with the given sliders in process 1 and process 2 and compares:
//! - times of the look stage per process (median of `--runs`, default 3),
//! - ΔE00 process 1 ↔ 2 and the strength of each against the input (mean, 95th percentile),
//! - neutral settings: both processes give the input bytes,
//! - crop consistency of process 2: a centre crop rendered alone (as the 100 % view does) against the same region of
//!   the full rendering (ΔE00 mean / max).
//!
//! Writes `<prefix>-in.png`, `<prefix>-p1.png`, `<prefix>-p2.png`. `--width` resizes first (e.g. 6000 for 24 MP).
//! `--full-width F` renders as a preview of an image F pixels wide (geometry scale F / width, as the app's 2.8 MP
//! preview does). `--ref-out <png>` saves the process 2 result as 16-bit PNG; `--ref <png>` compares the process 2
//! result with such a file (ΔE00 mean, p99, max), to check that a faster kernel gives the same picture. `--only-p2`
//! skips process 1, the neutral and the crop checks (timing runs). `GRAINEO_LOOK_FRESH=1` times every run on a
//! slightly changed input after one untimed run (no per-image cache, as an export).

use std::time::Instant;

use anyhow::{Context, Result};
use develop::look::Geo;
use develop::{Rgb16, Settings};
use rayon::prelude::*;

fn lab16(p: &[u16]) -> [f32; 3] {
    let rgb = [0, 1, 2].map(|c| graineo_color::srgb_decode(p[c] as f32 / 65535.0));
    let xyz = develop::ucs::mulv(&develop::ucs::SRGB_TO_XYZ, rgb);
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(xyz[0] / 0.95047), f(xyz[1]), f(xyz[2] / 1.08883));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Mean and 95th percentile of ΔE00 between two images of the same size.
pub fn de_stats(a: &[u16], b: &[u16]) -> (f32, f32, f32) {
    let (m, p, _, x) = de_stats_q(a, b, 0.95);
    (m, p, x)
}

/// Mean, the `q` quantile, `q` again and the maximum of ΔE00 between two images of the same size.
pub fn de_stats_q(a: &[u16], b: &[u16], q: f32) -> (f32, f32, f32, f32) {
    let mut d: Vec<f32> = a.par_chunks(3).zip(b.par_chunks(3)).map(|(p, q)| raw::learn_look::de2000(lab16(p), lab16(q))).collect();
    let mean = d.iter().sum::<f32>() / d.len().max(1) as f32;
    d.par_sort_unstable_by(f32::total_cmp);
    let pq = d.get((d.len() as f32 * q) as usize).copied().unwrap_or(0.0);
    (mean, pq, q, d.last().copied().unwrap_or(0.0))
}

fn save(img: &Rgb16, path: &str) -> Result<()> {
    let b = image::ImageBuffer::<image::Rgb<u16>, _>::from_raw(img.width as u32, img.height as u32, img.data.clone()).context("buffer")?;
    image::DynamicImage::ImageRgb16(b).to_rgb8().save(path)?;
    Ok(())
}

fn dup(i: &Rgb16) -> Rgb16 {
    Rgb16 { width: i.width, height: i.height, data: i.data.clone() }
}

/// CPU time of the process (all threads) in milliseconds: with a busy machine the wall time of a parallel stage says
/// little, the CPU time it costs stays comparable.
#[cfg(unix)]
fn cpu_ms() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let t = |v: libc::timeval| v.tv_sec as f64 * 1000.0 + v.tv_usec as f64 / 1000.0;
    t(u.ru_utime) + t(u.ru_stime)
}

#[cfg(not(unix))]
fn cpu_ms() -> f64 {
    f64::NAN
}

fn render(src: &Rgb16, s: &Settings, geo: Geo, runs: usize) -> (Rgb16, f64) {
    let mut times = Vec::new();
    let mut cpu = Vec::new();
    let mut out = dup(src);
    // GRAINEO_LOOK_FRESH=1: every run on a slightly different input (one value changed), so no per-image cache helps
    // (as an export, which computes each picture once); one untimed run first (GPU device and buffers ready, as in a
    // running app)
    let fresh = std::env::var_os("GRAINEO_LOOK_FRESH").is_some();
    if fresh {
        let mut warm = dup(src);
        warm.data[0] ^= 0x100;
        develop::look::apply(&mut warm, s, geo);
    }
    for run in 0..runs.max(1) {
        out = dup(src);
        if fresh {
            out.data[3 * (run + 1)] ^= 1;
        }
        let c = cpu_ms();
        let t = Instant::now();
        // texture of process 1 lives in the RAW output stage, in front of the look stage (as in rawdev)
        if s.raw.texture != 0.0 && !develop::process::modern(s) {
            rawdev::render::structure(&mut out, s.raw.texture, geo.scale);
        }
        develop::look::apply(&mut out, s, geo);
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        cpu.push(cpu_ms() - c);
    }
    times.sort_by(f64::total_cmp);
    cpu.sort_by(f64::total_cmp);
    if std::env::var_os("GRAINEO_LOOK_CPU").is_some() {
        println!("cpu {:.1} ms (median), runs {:?}", cpu[cpu.len() / 2], cpu.iter().map(|v| *v as i64).collect::<Vec<_>>());
    }
    (out, times[times.len() / 2])
}

pub fn run(file: &str, args: &[String]) -> Result<()> {
    let prefix = args.first().context("output prefix missing")?;
    let value = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    let json = value("--json").unwrap_or_else(|| "{}".into());
    let json = if std::path::Path::new(&json).is_file() { std::fs::read_to_string(&json)? } else { json };
    let runs: usize = value("--runs").and_then(|v| v.parse().ok()).unwrap_or(3);
    let mut im = image::open(file).with_context(|| format!("opening {file}"))?.to_rgb16();
    if let Some(w) = value("--width").and_then(|v| v.parse::<u32>().ok()) {
        let h = (im.height() as f32 * w as f32 / im.width() as f32).round() as u32;
        im = image::imageops::resize(&im, w, h, image::imageops::FilterType::Triangle);
    }
    let (w, h) = (im.width() as usize, im.height() as usize);
    let src = Rgb16 { width: w, height: h, data: im.into_raw() };
    let base: Settings = serde_json::from_str(&json).context("settings JSON")?;
    let p1 = Settings { process: develop::process::LEGACY, ..base.clone() };
    let p2 = Settings { process: develop::process::CURRENT, ..base.clone() };
    let mut geo = Geo::full(w, h);
    if let Some(fw) = value("--full-width").and_then(|v| v.parse::<usize>().ok()) {
        geo.full_w = fw;
        geo.full_h = (h as f32 * fw as f32 / w as f32).round() as usize;
        geo.scale = fw as f32 / w as f32;
    }
    let only_p2 = args.iter().any(|a| a == "--only-p2");
    if only_p2 {
        let (o2, t2) = render(&src, &p2, geo, runs);
        println!("{w}×{h} ({:.1} MP, scale {:.2})  look stage process 2: {t2:.1} ms (median of {runs})", (w * h) as f32 / 1e6, geo.scale);
        return reference(&o2, &value("--ref"), &value("--ref-out"));
    }

    // neutral: both processes leave the input untouched
    for (name, p) in [("p1", develop::process::LEGACY), ("p2", develop::process::CURRENT)] {
        let n = Settings { process: p, ..Settings::default() };
        let (o, _) = render(&src, &n, geo, 1);
        println!("neutral {name}: {}", if o.data == src.data { "bytes identical to the input" } else { "DIFFERS" });
    }

    let (o1, t1) = render(&src, &p1, geo, runs);
    let (o2, t2) = render(&src, &p2, geo, runs);
    println!("{w}×{h} ({:.1} MP)  look stage: process 1 {t1:.0} ms, process 2 {t2:.0} ms ({:+.0} %)", (w * h) as f32 / 1e6, (t2 / t1 - 1.0) * 100.0);
    if base.hsl.iter().flatten().any(|v| *v != 0.0) {
        let d: Vec<f32> = src.data.iter().map(|v| *v as f32 / 65535.0).collect();
        let (mut ta, mut tf) = (Vec::new(), Vec::new());
        for _ in 0..runs.max(1) {
            let (a, f) = develop::color_eq::timing(&d, w, h, &base.hsl, geo.scale);
            ta.push(a);
            tf.push(f);
        }
        ta.sort_by(f64::total_cmp);
        tf.sort_by(f64::total_cmp);
        println!("colour mixer kernel: analysis {:.0} ms (cached per image while dragging), slider part {:.0} ms", ta[ta.len() / 2], tf[tf.len() / 2]);
    }
    let (m12, p12, _) = de_stats(&o1.data, &o2.data);
    let (m1, q1, _) = de_stats(&src.data, &o1.data);
    let (m2, q2, _) = de_stats(&src.data, &o2.data);
    println!("ΔE00 process 1 ↔ 2: mean {m12:.2}, p95 {p12:.2}");
    println!("ΔE00 against input: process 1 mean {m1:.2} p95 {q1:.2}; process 2 mean {m2:.2} p95 {q2:.2}");

    // crop consistency (process 2): centre crop of half the size rendered alone with its offset
    let (cw, ch, cx, cy) = (w / 2, h / 2, w / 4, h / 4);
    let mut crop = Rgb16 { width: cw, height: ch, data: vec![0; cw * ch * 3] };
    let mut full_region = vec![0u16; cw * ch * 3];
    for y in 0..ch {
        crop.data[y * cw * 3..(y + 1) * cw * 3].copy_from_slice(&src.data[((cy + y) * w + cx) * 3..((cy + y) * w + cx + cw) * 3]);
        full_region[y * cw * 3..(y + 1) * cw * 3].copy_from_slice(&o2.data[((cy + y) * w + cx) * 3..((cy + y) * w + cx + cw) * 3]);
    }
    let cgeo = Geo { off_x: cx, off_y: cy, ..Geo::full(w, h) };
    develop::look::apply(&mut crop, &p2, cgeo);
    let (cm, cp, cmax) = de_stats(&crop.data, &full_region);
    println!("crop vs full (process 2): ΔE00 mean {cm:.3}, p95 {cp:.3}, max {cmax:.2}");

    save(&src, &format!("{prefix}-in.png"))?;
    save(&o1, &format!("{prefix}-p1.png"))?;
    save(&o2, &format!("{prefix}-p2.png"))?;
    reference(&o2, &value("--ref"), &value("--ref-out"))
}

/// Saves the process 2 result as 16-bit PNG and/or compares it with an earlier one.
fn reference(o2: &Rgb16, cmp: &Option<String>, out: &Option<String>) -> Result<()> {
    if let Some(path) = out {
        let b = image::ImageBuffer::<image::Rgb<u16>, _>::from_raw(o2.width as u32, o2.height as u32, o2.data.clone()).context("buffer")?;
        b.save(path)?;
    }
    if let Some(path) = cmp {
        let r = image::open(path).with_context(|| format!("opening {path}"))?.to_rgb16();
        anyhow::ensure!(r.width() as usize == o2.width && r.height() as usize == o2.height, "reference size differs");
        let (m, p99, _, mx) = de_stats_q(r.as_raw(), &o2.data, 0.99);
        let over: usize = r.as_raw().par_chunks(3).zip(o2.data.par_chunks(3)).filter(|(p, q)| raw::learn_look::de2000(lab16(p), lab16(q)) > 1.0).count();
        println!("ΔE00 against reference: mean {m:.4}, p99 {p99:.4}, max {mx:.3}, above 1: {over} px");
    }
    Ok(())
}
