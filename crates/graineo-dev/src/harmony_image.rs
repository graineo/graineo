//! `graineo-dev harmony-image <in.png|jpg> <out.png> [--kind complementary|analogous|triad|split|square] [--rotation R|auto]
//! [--strength S] [--width W] [--no-skin] [--size PX]`: runs one picture through the look stage with the colour harmony
//! and writes the result; prints the rotation used and the time of the stage (median of 5 runs).

use std::time::Instant;

use anyhow::{bail, Context, Result};
use develop::harmony::{Harmony, Kind};
use develop::look::Geo;
use develop::{Rgb16, Settings};

pub fn run(file: &str, args: &[String]) -> Result<()> {
    let out = args.first().context("output file missing")?;
    let opt = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    let num = |n: &str| opt(n).and_then(|v| v.parse::<f32>().ok());
    let kind = match opt("--kind").as_deref().unwrap_or("complementary") {
        "complementary" => Kind::Complementary,
        "analogous" => Kind::Analogous,
        "triad" => Kind::Triad,
        "split" => Kind::SplitComplementary,
        "square" => Kind::Square,
        k => bail!("unknown kind {k}"),
    };
    let mut im = image::open(file).with_context(|| format!("opening {file}"))?.to_rgb16();
    if let Some(px) = num("--size") {
        let f = px / im.width().max(im.height()) as f32;
        im = image::imageops::resize(&im, (im.width() as f32 * f).round() as u32, (im.height() as f32 * f).round() as u32, image::imageops::FilterType::Triangle);
    }
    let (w, h) = (im.width() as usize, im.height() as usize);
    let src = Rgb16 { width: w, height: h, data: im.into_raw() };
    let rotation = match opt("--rotation").as_deref() {
        Some("auto") | None => {
            let rgb8: Vec<u8> = src.data.iter().map(|v| (v >> 8) as u8).collect();
            develop::harmony::auto_rotation(kind, &develop::harmony::hue_histogram(&rgb8, 72, 40_000))
        }
        Some(r) => r.parse().context("rotation")?,
    };
    let hm = Harmony { kind, rotation, strength: num("--strength").unwrap_or(develop::harmony::STRENGTH_DEFAULT), width: num("--width").unwrap_or(develop::harmony::WIDTH_DEFAULT), protect_skin: !args.iter().any(|a| a == "--no-skin") };
    let s = Settings { harmony: hm, ..Default::default() };
    let geo = Geo::full(w, h);
    let mut times = Vec::new();
    let mut img = Rgb16 { width: w, height: h, data: Vec::new() };
    for _ in 0..5 {
        img.data = src.data.clone();
        let t = Instant::now();
        develop::look::apply(&mut img, &s, geo);
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    // mean ΔE00 before/after
    let de: f64 = {
        use rayon::prelude::*;
        let sum: f64 = src.data.par_chunks(3).zip(img.data.par_chunks(3)).map(|(a, b)| if a == b { 0.0 } else { crate::raw_compare::de2000(crate::gpu_compare::lab16(a), crate::gpu_compare::lab16(b)) as f64 }).sum();
        sum / (w * h) as f64
    };
    println!("{w}×{h} {kind:?} rotation {rotation}° strength {} width {}° skin {}: look stage {:.1} ms (median of 5), mean ΔE00 {de:.2}", hm.strength, hm.width, hm.protect_skin, times[2]);
    image::RgbImage::from_raw(w as u32, h as u32, img.to_rgb8()).context("image")?.save(out)?;
    Ok(())
}
