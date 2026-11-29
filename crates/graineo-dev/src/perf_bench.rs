//! Before/after measurements of the non-Sigma paths (film, Bayer/X-Trans, export writers) and the image comparison
//! that goes with them. Measurement only, changes nothing in the app.
//!
//! * `perf film-bench <out> <RAW …> [--edge N] [--stocks a,b,…] [--runs N] [--no-grain]`: film simulation alone on
//!   the scene-linear image of the RAW (full resolution or `--edge` long edge), per film: median time and the image
//!   `<name>-<film>-<edge>.png` (16 bit). The grain is fixed in place (position hash), so two runs give the same image.
//! * `perf raw-bench <out> <RAW …> [--runs N]`: open, first full resolution (fresh document each run), full resolution
//!   after a slider change, preview after a slider change, writers JPEG/TIFF/PNG on the full image; writes
//!   `<name>-full.png`.
//! * `perf de00 <dir_a> <dir_b>`: ΔE00 of all equally named 16-bit PNGs (mean, 99.9 % quantile, maximum, pixels > 0.5),
//!   a map per image (`<dir_b>/<name>-de.png`, white = ΔE00 ≥ 0.5).
//!
//! The old paths of the optimisations stay reachable for alternating runs: `GRAINEO_JPEG_SERIAL=1`,
//! `GRAINEO_PNG_SERIAL=1`, `GRAINEO_FILM_BLUR_EXACT=1`, `GRAINEO_FILM_SUBMIT_EACH=1`, `GRAINEO_RAW_PREP_CACHE=0`.

use std::path::Path;
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use develop::film::FilmSettings;
use develop::{Rgb16, Settings};
use rayon::prelude::*;

use crate::perf::{median, ms};

pub fn film_bench(out: &Path, args: &[&str]) -> Result<()> {
    let (files, opts) = split(args);
    let edge = opt(&opts, "--edge").map(|v| v.parse::<usize>()).transpose()?;
    let runs = opt(&opts, "--runs").map(|v| v.parse::<usize>()).transpose()?.unwrap_or(3);
    let stocks: Vec<String> = opt(&opts, "--stocks")
        .map(|v| v.split(',').map(str::to_string).collect())
        .unwrap_or_else(|| ["kodak_portra_400", "kodak_trix_400", "cinestill_800t", "fujifilm_velvia_100", "ilford_hp5_plus"].map(String::from).to_vec());
    let no_grain = opts.iter().any(|o| o == "--no-grain");
    for file in files {
        let doc = rawdev::RawDoc::open(Path::new(file), &|| true).map_err(|e| anyhow!(e))?.context("cancelled")?;
        let s = Settings::default();
        let st = doc.full_stage(&s).map_err(|e| anyhow!(e))?;
        let (mut scene, mut geo) = doc.film_scene(&st, &s);
        if let Some(e) = edge.filter(|&e| e < scene.width.max(scene.height)) {
            let f = e as f32 / scene.width.max(scene.height) as f32;
            let (nw, nh) = (((scene.width as f32 * f).round() as usize).max(1), ((scene.height as f32 * f).round() as usize).max(1));
            let px: Vec<[f32; 3]> = scene.data.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
            let small = raw::development::downscale(&px, scene.width, scene.height, nw, nh);
            scene.data = small.into_iter().flatten().collect();
            geo.scale *= scene.width as f32 / nw as f32;
            (scene.width, scene.height) = (nw, nh);
        }
        let label = edge.map_or("full".to_string(), |e| e.to_string());
        for stock in &stocks {
            let mut fs = FilmSettings { active: true, stock: stock.clone(), ..FilmSettings::default() };
            if no_grain {
                fs.grain = 0.0;
            }
            // warm up: calibration, neutral balance, pipelines
            let img = develop::film::develop(&scene, &fs, geo).map_err(|e| anyhow!(e))?;
            let mut t = Vec::new();
            for _ in 0..runs {
                let t0 = Instant::now();
                let _ = develop::film::develop(&scene, &fs, geo).map_err(|e| anyhow!(e))?;
                t.push(ms(t0));
            }
            let name = format!("{}-{stock}-{label}.png", stem(file));
            develop::png16::write(&img, &out.join(&name), None)?;
            println!("film\t{}\t{stock}\t{}×{}\t{:.1} ms\truns {:?}", stem(file), scene.width, scene.height, median(t.clone()), t.iter().map(|v| v.round() as i64).collect::<Vec<_>>());
        }
    }
    Ok(())
}

pub fn raw_bench(out: &Path, args: &[&str]) -> Result<()> {
    let (files, opts) = split(args);
    let runs = opt(&opts, "--runs").map(|v| v.parse::<usize>()).transpose()?.unwrap_or(3);
    for file in files {
        let (mut t_open, mut t_first, mut t_again, mut t_preview) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut t_jpeg, mut t_tiff, mut t_png, mut t_gain) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut last = None;
        for run in 0..runs {
            let t0 = Instant::now();
            let doc = rawdev::RawDoc::open(Path::new(file), &|| true).map_err(|e| anyhow!(e))?.context("cancelled")?;
            t_open.push(ms(t0));
            let s = Settings::default();
            let _ = doc.render_preview(&s);
            let t0 = Instant::now();
            let img = doc.render_full(&s).map_err(|e| anyhow!(e))?;
            t_first.push(ms(t0));
            let s2 = Settings { exposure: 0.3 + 0.01 * run as f64, ..s.clone() };
            // stage times of this rendering (with `GRAINEO_GPU_PROFILE=1` also per GPU kernel) on the last run
            let stages = run + 1 == runs && std::env::var_os("GRAINEO_BENCH_STAGES").is_some();
            rawdev::timings::collect(stages);
            let t0 = Instant::now();
            let again = doc.render_full(&s2).map_err(|e| anyhow!(e))?;
            t_again.push(ms(t0));
            // `GRAINEO_BENCH_VERIFY=1`: the rendering after the slider (detail stage kept on the GPU) equals a fresh one
            if run == 0 && std::env::var_os("GRAINEO_BENCH_VERIFY").is_some() {
                let fresh = rawdev::RawDoc::open(Path::new(file), &|| true).map_err(|e| anyhow!(e))?.context("cancelled")?;
                let f = fresh.render_full(&s2).map_err(|e| anyhow!(e))?;
                println!("verify\t{}\tafter slider == fresh: {}", stem(file), f.data == again.data);
            }
            if stages {
                let mut sum: Vec<(String, f64)> = Vec::new();
                for (n, v) in rawdev::timings::take_all() {
                    match sum.iter_mut().find(|(m, _)| *m == n) {
                        Some(e) => e.1 += v,
                        None => sum.push((n, v)),
                    }
                }
                for (n, v) in sum {
                    println!("stage\t{}\t{n}\t{v:.1} ms", stem(file));
                }
                rawdev::timings::collect(false);
            }
            let s3 = Settings { exposure: -0.2 - 0.01 * run as f64, ..s.clone() };
            let t0 = Instant::now();
            let _ = doc.render_preview(&s3);
            t_preview.push(ms(t0));
            let dir = out.join("writers");
            std::fs::create_dir_all(&dir)?;
            let t0 = Instant::now();
            develop::export::write_jpeg(&img, &dir.join("a.jpg"), 90)?;
            t_jpeg.push(ms(t0));
            // gain map on the written JPEG (export with HDR): decode, map, assemble; scene = SDR luminance × 4
            let jpeg = std::fs::read(dir.join("a.jpg"))?;
            let lum: Vec<f32> = img.data.chunks_exact(3).map(|p| 4.0 * (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 65535.0).collect();
            let (lw, lh) = (img.width, img.height);
            let sample = |mw: usize, mh: usize| Some(gainmap::resample(&lum, lw, lh, mw, mh));
            let t0 = Instant::now();
            let _ = gainmap::add_to_jpeg(&jpeg, &sample, 2.0, 90);
            t_gain.push(ms(t0));
            let t0 = Instant::now();
            develop::export::write_tiff16(&img, &dir.join("a.tif"))?;
            t_tiff.push(ms(t0));
            let t0 = Instant::now();
            develop::png16::write(&img, &dir.join("a.png"), None)?;
            t_png.push(ms(t0));
            last = Some(img);
        }
        if let Some(img) = last {
            develop::png16::write(&img, &out.join(format!("{}-full.png", stem(file))), None)?;
            println!(
                "raw\t{}\t{}×{}\topen {:.0}\tfirst full {:.0}\tfull after slider {:.0}\tpreview after slider {:.1}\tjpeg {:.0}\tgain map {:.0}\ttiff {:.0}\tpng {:.0}\tms (median of {runs})",
                stem(file),
                img.width,
                img.height,
                median(t_open),
                median(t_first),
                median(t_again),
                median(t_preview),
                median(t_jpeg),
                median(t_gain),
                median(t_tiff),
                median(t_png)
            );
        }
    }
    Ok(())
}

pub fn de00(args: &[&str]) -> Result<()> {
    let [a, b] = args else { bail!("usage: graineo-dev perf de00 <dir_a> <dir_b>") };
    let (a, b) = (Path::new(a), Path::new(b));
    let mut names: Vec<String> = std::fs::read_dir(a)?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".png") && !n.ends_with("-de.png")).collect();
    names.sort();
    println!("| image | mean ΔE00 | 99.9 % | max | px > 0.5 |");
    println!("|---|---:|---:|---:|---:|");
    for n in names {
        let pb = b.join(&n);
        if !pb.exists() {
            continue;
        }
        let (ia, ib) = (read16(&a.join(&n))?, read16(&pb)?);
        if (ia.width, ia.height) != (ib.width, ib.height) {
            println!("| {n} | size differs | | | |");
            continue;
        }
        let de: Vec<f32> = ia.data.par_chunks(3).zip(ib.data.par_chunks(3)).map(|(x, y)| if x == y { 0.0 } else { crate::raw_compare::de2000(crate::gpu_compare::lab16(x), crate::gpu_compare::lab16(y)) }).collect();
        let mean = de.iter().map(|v| *v as f64).sum::<f64>() / de.len().max(1) as f64;
        let max = de.iter().copied().fold(0f32, f32::max);
        let above = de.iter().filter(|v| **v > 0.5).count();
        let mut sorted = de.clone();
        sorted.par_sort_unstable_by(|x, y| x.total_cmp(y));
        let q = sorted[((sorted.len() - 1) as f64 * 0.999) as usize];
        let map: Vec<u8> = de.iter().map(|v| ((v / 0.5).min(1.0) * 255.0) as u8).collect();
        if let Some(img) = image::GrayImage::from_raw(ia.width as u32, ia.height as u32, map) {
            img.save(b.join(n.replace(".png", "-de.png")))?;
        }
        println!("| {n} | {mean:.4} | {q:.3} | {max:.3} | {above} |");
    }
    Ok(())
}

fn read16(p: &Path) -> Result<Rgb16> {
    let img = image::open(p).with_context(|| p.display().to_string())?.to_rgb16();
    Ok(Rgb16 { width: img.width() as usize, height: img.height() as usize, data: img.into_raw() })
}

fn split<'a>(args: &[&'a str]) -> (Vec<&'a str>, Vec<String>) {
    let mut files = Vec::new();
    let mut opts = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i];
        if a.starts_with("--") {
            opts.push(a.to_string());
            if !matches!(a, "--no-grain") {
                if let Some(v) = args.get(i + 1) {
                    opts.push(v.to_string());
                    i += 1;
                }
            }
        } else {
            files.push(a);
        }
        i += 1;
    }
    (files, opts)
}

fn opt(opts: &[String], name: &str) -> Option<String> {
    opts.iter().position(|o| o == name).and_then(|i| opts.get(i + 1)).cloned()
}

fn stem(file: &str) -> String {
    Path::new(file).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}
