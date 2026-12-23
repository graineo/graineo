//! `masks-bench <photo.jpg|png> [options]`: time of the local stage (retouching + local adjustments,
//! `develop::local::apply_view`) per slider step, on a real photo, for a document of N masks and M heal spots.
//!
//! Options (all optional):
//! - `--long <px>`: long side of the picture the stage sees (default 2048 = the preview; 6000 ≈ 24 MP, scaled up)
//! - `--crop <w>x<h>`: the stage runs on the centre crop of that size of the `--long` picture, as a 100 % view does
//!   (`View` = the whole picture, offset = the crop); default: the whole picture
//! - `--masks <n,n,…>`: numbers of masks to measure (default `0,1,5,15`); the masks cycle through a long brush stroke
//!   (600 points), a linear gradient, a radial gradient, a raster (bitmap like an AI mask) and brightness ∩ radial
//! - `--spots <n,n,…>`: numbers of heal spots (default `0`)
//! - `--clarity`: every mask also has clarity (a spatial filter; the card path only gains with those)
//! - `--reps <n>`: steps per scenario (default 5; the first, cold one is reported apart)
//! - `--scenario <list>`: which steps (default `mask,global,same`):
//!   `mask` = a slider of one mask changes (the picture the stage sees is unchanged),
//!   `global` = a slider before the stage changes (the stage sees another picture, same document),
//!   `same` = nothing changes (a repeated render),
//!   `paint` = a brush stroke grows by one point per step (painting)
//! - `--out <file.png>`: writes the result of the last step of the first scenario (for visual comparison)
//! - `--digest`: prints a checksum of the output of every scenario (before/after comparison of code versions)
//! - `--card`: the stage as the look chain runs it on the card (`develop::local::on_card`, the 16-bit input image is on the
//!   card already, as the output stage leaves it): the time is the stage up to its last submit; the result is read back
//!   afterwards for the checksum and `--out`. A document the card does not take (retouching, too large) is reported
//!   with `path=processor` and the processor's time.
//!
//! Compute path: `GRAINEO_GPU=0` (processor only), `GRAINEO_MASKS_GPU=0|1` (force processor / card for the masks),
//! `GRAINEO_EXEC=reference`. The output lines are tab separated:
//! `masks-bench size=<w>x<h> masks=<n> spots=<n> clarity=<0|1> step=<s> cold_ms=<x> median_ms=<x> min_ms=<x> max_ms=<x> digest=<h>`.
//! Own data folder required (`GRAINEO_DATA_DIR`): the tool touches no library, but the stage reads settings.

use anyhow::{bail, Context, Result};
use develop::{Rgb16, Settings};
use rayon::prelude::*;
use std::time::Instant;

fn opt<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn list(args: &[String], name: &str, default: &[usize]) -> Result<Vec<usize>> {
    match opt(args, name) {
        None => Ok(default.to_vec()),
        Some(v) => v.split(',').map(|x| x.trim().parse::<usize>().with_context(|| format!("{name}: {x}"))).collect(),
    }
}

/// Deterministic walk of a stroke: `n` points near `start`, small steps.
fn walk(n: usize, start: [f32; 2], seed: u64) -> Vec<[f32; 2]> {
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = move || {
        s ^= s >> 12;
        s ^= s << 25;
        s ^= s >> 27;
        (s.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f32 / (1u64 << 53) as f32
    };
    let mut p = start;
    let mut dir = next() * 6.283;
    (0..n)
        .map(|_| {
            dir += (next() - 0.5) * 0.8;
            p = [(p[0] + 0.004 * dir.cos()).clamp(0.05, 0.95), (p[1] + 0.004 * dir.sin()).clamp(0.05, 0.95)];
            p
        })
        .collect()
}

fn mask_kind(i: usize, raster_id: &str) -> masks::Mask {
    use masks::Mask;
    let f = |k: usize| ((i * 7 + k * 13) % 17) as f32 / 17.0;
    match i % 5 {
        0 => Mask::Brush { points: walk(600, [0.25 + 0.5 * f(1), 0.3 + 0.4 * f(2)], i as u64 + 1), radius: 0.03, hardness: 0.5, flow: 0.4, density: 1.0, auto: None },
        1 => Mask::Linear { start: [0.5, 0.1 + 0.2 * f(1)], end: [0.5, 0.6 + 0.3 * f(2)] },
        2 => Mask::Radial { center: [0.3 + 0.4 * f(1), 0.3 + 0.4 * f(2)], radii: [0.3, 0.2], angle: 0.3, feather: 0.6 },
        3 => Mask::Raster {
            raster: raster_id.to_owned(),
            source: masks::raster::RasterSource::Painted,
            feather: 0.0,
            range: None,
            edge: 0.0,
        },
        _ => Mask::Combine {
            operation: masks::Operation::Intersect,
            left: Box::new(Mask::Radial { center: [0.5, 0.5], radii: [0.6, 0.45], angle: 0.2, feather: 0.7 }),
            right: Box::new(Mask::Luminance { low: 0.0, high: 0.6, feather: 0.2 }),
        },
    }
}

fn document(n: usize, clarity: bool, raster_id: &str) -> masks::Document {
    let layers = (0..n)
        .map(|i| {
            let a = masks::Adjustments {
                exposure: 0.2 + 0.05 * (i % 4) as f32,
                contrast: 0.1,
                saturation: 0.1,
                clarity: if clarity { 0.3 } else { 0.0 },
                ..Default::default()
            };
            masks::Layer::new(mask_kind(i, raster_id), a)
        })
        .collect();
    let mut d = masks::Document { version: 4, layers };
    d.settle_version();
    d
}

fn spots(n: usize) -> Vec<develop::spots::Spot> {
    (0..n)
        .map(|i| {
            let (cx, cy) = (0.1 + 0.8 * ((i * 37 % 100) as f32 / 100.0), 0.1 + 0.8 * ((i * 53 % 100) as f32 / 100.0));
            develop::spots::Spot { clone: false, center: [cx, cy], source: [(cx + 0.06).min(0.95), cy], radius: 0.012, opacity: 1.0 }
        })
        .collect()
}

fn load(path: &str, long: usize) -> Result<Rgb16> {
    let img = image::open(path)?.to_rgb16();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let f = long as f64 / w.max(h) as f64;
    let (nw, nh) = (((w as f64 * f).round() as u32).max(16), ((h as f64 * f).round() as u32).max(16));
    let img = if (nw as usize, nh as usize) == (w, h) { img } else { image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle) };
    Ok(Rgb16 { width: img.width() as usize, height: img.height() as usize, data: img.into_raw() })
}

/// The picture "before the stage" for step `k`: a global slider moves every value a little (exposure ±).
fn shifted(base: &Rgb16, k: usize) -> Rgb16 {
    let gain = 1.0 + 0.01 * ((k % 7) as f32 + 1.0);
    Rgb16 { width: base.width, height: base.height, data: base.data.par_iter().map(|&v| (v as f32 * gain).min(65535.0) as u16).collect() }
}

fn digest(d: &[u16]) -> u64 {
    d.iter().fold(0xcbf29ce484222325u64, |h, v| (h ^ *v as u64).wrapping_mul(0x100000001b3))
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

struct Scenario<'a> {
    base: &'a Rgb16,
    view: Option<masks::View>,
    settings: Settings,
    doc: masks::Document,
    card: bool,
    /// where the last step ran
    path: &'static str,
}

/// A 16-bit picture as an image on the card, as the output stage leaves it.
fn to_card(img: &Rgb16) -> Result<pools::GpuImage> {
    let dev = pools::shared_gpu().map_err(|e| anyhow::anyhow!("no card: {e:?}"))?;
    let image = pools::GpuImage::new(dev, img.width as u32, img.height as u32, 3, pools::GpuFormat::U16, 0).map_err(|e| anyhow::anyhow!("image on the card: {e:?}"))?;
    let mut bytes: Vec<u8> = img.data.iter().flat_map(|v| v.to_le_bytes()).collect();
    bytes.resize(bytes.len().div_ceil(4) * 4, 0);
    dev.queue.write_buffer(&image.buffer, 0, &bytes);
    // the upload is done before the clock starts
    let index = pools::gpu_queue::submit(&dev.queue, [], "masks-bench upload").map_err(|e| anyhow::anyhow!("{e:?}"))?;
    pools::gpu_queue::wait_for(&dev.device, &index, pools::gpu_stage::PATIENCE, "masks-bench upload").map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(image)
}

impl Scenario<'_> {
    /// One step of kind `step` number `k`; returns the output and the time in ms.
    fn run(&mut self, step: &str, k: usize) -> (Rgb16, f64) {
        let mut input = match step {
            "global" => shifted(self.base, k),
            _ => Rgb16 { width: self.base.width, height: self.base.height, data: self.base.data.clone() },
        };
        match step {
            "mask" => {
                // a slider of the first mask: exposure
                if let Some(l) = self.doc.layers.first_mut() {
                    l.adjustments.exposure = 0.2 + 0.02 * (k % 9) as f32;
                }
                self.settings.local = Some(self.doc.clone());
            }
            "paint" => {
                // the last stroke of the first brush grows by one point per step
                if let Some(masks::Mask::Brush { points, .. }) = self.doc.layers.first_mut().map(|l| &mut l.mask) {
                    let last = *points.last().unwrap_or(&[0.5, 0.5]);
                    points.push([(last[0] + 0.0015).min(0.95), (last[1] + 0.0007 * ((k % 5) as f32 - 2.0)).clamp(0.05, 0.95)]);
                }
                self.settings.local = Some(self.doc.clone());
            }
            _ => {}
        }
        if self.card {
            if let Ok(image) = to_card(&input) {
                let t = Instant::now();
                let done = develop::local::stage_on_card(&image, &self.settings, self.view);
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                if let Some(out) = done {
                    let dev = pools::shared_gpu().expect("card");
                    let bytes = out.read_back(dev).wait(dev, pools::gpu_stage::PATIENCE).expect("read back");
                    let data: Vec<u16> = bytes[..out.pixels() * 6].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                    return (Rgb16 { width: out.width as usize, height: out.height as usize, data }, ms);
                }
            }
            self.path = "processor";
        }
        let t = Instant::now();
        develop::local::apply_view(&mut input, &self.settings, self.view);
        (input, t.elapsed().as_secs_f64() * 1000.0)
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let path = args.first().context("usage: graineo-dev masks-bench <photo.jpg|png> [--long px] [--masks n,…] [--spots n,…] [--clarity] [--reps n] [--scenario mask,global,same,paint] [--out f.png] [--digest]")?;
    if std::env::var_os("GRAINEO_DATA_DIR").is_none() {
        bail!("masks-bench needs GRAINEO_DATA_DIR (own folder)");
    }
    let long: usize = opt(args, "--long").map_or(Ok(2048), str::parse)?;
    let reps: usize = opt(args, "--reps").map_or(Ok(5), str::parse)?;
    let masks_n = list(args, "--masks", &[0, 1, 5, 15])?;
    let spots_n = list(args, "--spots", &[0])?;
    let clarity = args.iter().any(|a| a == "--clarity");
    let want_digest = args.iter().any(|a| a == "--digest");
    let want_card = args.iter().any(|a| a == "--card");
    let scenarios: Vec<&str> = opt(args, "--scenario").unwrap_or("mask,global,same").split(',').collect();
    let whole = load(path, long)?;
    // 100 % view: the stage sees the crop and knows the whole picture
    let (base, view) = match opt(args, "--crop") {
        None => (whole, None),
        Some(c) => {
            let (cw, ch) = c.split_once('x').context("--crop <w>x<h>")?;
            let (cw, ch) = (cw.parse::<usize>()?.min(whole.width), ch.parse::<usize>()?.min(whole.height));
            let (x0, y0) = ((whole.width - cw) / 2, (whole.height - ch) / 2);
            let mut data = Vec::with_capacity(cw * ch * 3);
            for y in y0..y0 + ch {
                data.extend_from_slice(&whole.data[(y * whole.width + x0) * 3..(y * whole.width + x0 + cw) * 3]);
            }
            (Rgb16 { width: cw, height: ch, data }, Some(masks::View { full: [whole.width, whole.height], offset: [x0, y0] }))
        }
    };
    // the raster of the "AI mask": a soft blob
    let (rw, rh) = (1024u32, (1024.0 * base.height as f64 / base.width as f64).round().max(1.0) as u32);
    let weights: Vec<f32> = (0..rw * rh)
        .map(|i| {
            let (x, y) = ((i % rw) as f32 / rw as f32 - 0.55, (i / rw) as f32 / rh as f32 - 0.5);
            (1.5 - 4.0 * x.hypot(y)).clamp(0.0, 1.0)
        })
        .collect();
    let raster_id = masks::raster::remember(std::sync::Arc::new(masks::raster::RasterData::from_weights(rw, rh, &weights)));
    let mut first_out = None;
    for &m in &masks_n {
        for &sp in &spots_n {
            for step in &scenarios {
                if m == 0 && sp == 0 {
                    continue;
                }
                // retouching has no crop stage (its sources can lie anywhere): the whole picture, never with --crop
                if view.is_some() && sp > 0 {
                    continue;
                }
                if *step == "paint" && m == 0 {
                    continue;
                }
                let doc = document(m, clarity, &raster_id);
                let settings = Settings { local: (m > 0).then(|| doc.clone()), spots: spots(sp), ..Settings::default() };
                let mut sc = Scenario { base: &base, view, settings, doc, card: want_card, path: if want_card { "card" } else { "-" } };
                let mut times = Vec::new();
                let mut last = None;
                for k in 0..reps + 1 {
                    let (out, ms) = sc.run(step, k);
                    times.push(ms);
                    last = Some(out);
                }
                let cold = times[0];
                let mut warm = times[1..].to_vec();
                let (mn, mx) = (warm.iter().cloned().fold(f64::MAX, f64::min), warm.iter().cloned().fold(0.0, f64::max));
                let med = median(&mut warm);
                let out = last.expect("one step ran");
                let dg = if want_digest { format!("{:016x}", digest(&out.data)) } else { "-".into() };
                println!(
                    "masks-bench\tsize={}x{}\tmasks={m}\tspots={sp}\tclarity={}\tstep={step}\tcold_ms={cold:.1}\tmedian_ms={med:.1}\tmin_ms={mn:.1}\tmax_ms={mx:.1}\tdigest={dg}\tpath={}",
                    base.width, base.height, clarity as u8, sc.path
                );
                if first_out.is_none() {
                    first_out = Some(out);
                }
            }
        }
    }
    if let (Some(file), Some(img)) = (opt(args, "--out"), first_out) {
        let rgb8: Vec<u8> = img.data.iter().map(|&v| (v >> 8) as u8).collect();
        image::RgbImage::from_raw(img.width as u32, img.height as u32, rgb8).context("output size")?.save(file)?;
    }
    Ok(())
}
