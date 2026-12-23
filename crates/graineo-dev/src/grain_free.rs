//! `graineo-dev grain-free <in.png|jpg> <out.png> [--amount a] [--size s] [--even] [--digital] [--width px]
//!                          [--crop x,y,w,h] [--stats]`: the grain without a film (Edit → Effects → Grain, kind
//! "Film" or "Digital") on an sRGB picture, without the app. `--width` scales the picture to that width first (the grain
//! stays the same size relative to the picture, like at another export size), `--crop` cuts the result at full
//! resolution out of the whole picture's grain, `--stats` prints σ of L* (green channel) of the result in the
//! given crop or the whole picture, and the time of the grain.

use anyhow::{Context, Result};
use develop::look::Geo;
use develop::settings::{GrainKind, Settings};
use develop::Rgb16;

pub fn run(args: &[String]) -> Result<()> {
    let input = args.first().context("usage: graineo-dev grain-free <in> <out.png> [--amount a] [--size s] [--even] [--digital] [--width px] [--crop x,y,w,h] [--stats]")?;
    let output = args.get(1).context("output file missing")?;
    let text = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    let value = |n: &str, std: f32| text(n).and_then(|v| v.parse().ok()).unwrap_or(std);
    let flag = |n: &str| args.iter().any(|a| a == n);
    let mut photo = image::open(input).with_context(|| format!("open {input}"))?.to_rgb8();
    if let Some(w) = text("--width").and_then(|v| v.parse::<u32>().ok()) {
        let h = (photo.height() as f64 * w as f64 / photo.width() as f64).round() as u32;
        photo = image::imageops::resize(&photo, w, h, image::imageops::FilterType::Lanczos3);
    }
    let (w, h) = (photo.width() as usize, photo.height() as usize);
    let mut img = Rgb16 { width: w, height: h, data: photo.as_raw().iter().map(|&v| v as u16 * 257).collect() };
    let s = Settings {
        grain_kind: if flag("--digital") { GrainKind::Digital } else { GrainKind::Film },
        grain_amount: value("--amount", 0.6),
        grain_size: value("--size", 1.0),
        grain_model_free: if flag("--even") { develop::film::GRAIN_EVEN.into() } else { String::new() },
        ..Settings::default()
    };
    let started = std::time::Instant::now();
    develop::look::apply(&mut img, &s, Geo::full(w, h));
    let took = started.elapsed();
    let (cx, cy, cw, ch) = match text("--crop").map(|c| c.split(',').filter_map(|v| v.parse::<usize>().ok()).collect::<Vec<_>>()) {
        Some(c) if c.len() == 4 => (c[0].min(w - 1), c[1].min(h - 1), c[2].min(w - c[0].min(w - 1)), c[3].min(h - c[1].min(h - 1))),
        _ => (0, 0, w, h),
    };
    let mut crop = Rgb16 { width: cw, height: ch, data: Vec::with_capacity(cw * ch * 3) };
    for y in cy..cy + ch {
        crop.data.extend_from_slice(&img.data[(y * w + cx) * 3..(y * w + cx + cw) * 3]);
    }
    if flag("--stats") {
        let lstar = |v: u16| {
            let y = graineo_color::srgb_decode(v as f32 / 65535.0);
            let f = if y > 216.0 / 24389.0 { y.cbrt() } else { (24389.0 / 27.0 * y + 16.0) / 116.0 };
            116.0 * f - 16.0
        };
        let l: Vec<f32> = crop.data.chunks_exact(3).map(|p| lstar(p[1])).collect();
        let mean = l.iter().sum::<f32>() / l.len() as f32;
        let sigma = (l.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / l.len() as f32).sqrt();
        println!("GRAIN {w}x{h} crop {cw}x{ch} mean_L* {mean:.2} sigma_L* {sigma:.3} grain_time_ms {}", took.as_millis());
    }
    image::RgbImage::from_raw(cw as u32, ch as u32, crop.to_rgb8()).context("image size")?.save(output)?;
    Ok(())
}
