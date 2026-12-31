//! `graineo-dev big-export …`: export of very large finished images in strips (`rawdev::strip_export`) against the
//! whole-image path – memory, time and equality.
//!
//! - `big-export gen <out.jpg|out.tif> <width> <height>`: synthetic test image (gradients, fine and coarse texture,
//!   hard edges, noise; 8-bit JPEG or 16-bit TIFF)
//! - `big-export run <image> <out> [--whole] [--look] [--crop]`: export the way the app does (`--whole`: the
//!   previous whole-image path); prints the time and the peak resident memory. Measure the peak footprint with
//!   `/usr/bin/time -l` around it.
//! - `big-export check <image> <out-dir> [--look] [--crop]`: the strip rendering (forced, whatever the size) against
//!   the whole image: share of identical pixels, largest difference, the criterion "visually indistinguishable", and
//!   crops across strip boundaries at 1:1 and 3× (PNG) for looking at them
//!
//! - `big-export app <image> <out.jpg> [--settings=<file.json>]`: the export job of the app for one photo (open for
//!   output, sRGB JPEG q92, HDR gain map when the photo has HDR on), with the times of its parts as in `timings.log`
//!   and where it computed (card/cpu and why, `pools::compute_path`). `--settings`: develop settings as JSON (fields
//!   as `graineo:DevelopSettings`) over the start values of a finished image. Budget of a small card:
//!   `GRAINEO_GPU_BUDGET_MB` (with `GRAINEO_DATA_DIR`). `--laps`: the stage times collected on the way
//!   (`rawdev::timings`), summed per stage.
//!
//! - `big-export preview <image> [--settings=<file.json>]`: what a tile of the filmstrip or grid costs after an edit
//!   (open for the preview, editable preview, geometry), with the times of its parts and where it computed.
//!
//! - `big-export compare <a.tif> <b.tif>`: two 16-bit TIFFs of the same size (e.g. `run --whole` with and without
//!   `GRAINEO_GPU_BUDGET_MB`): share of identical pixels, largest difference, ΔE00 and the verdict. `--at=x,y --out=<dir>`:
//!   crops around that point (a tile corner) at 1:1 (256 px) and 3× (96 px), a | b | difference × 64, as PNG.
//!
//! `--settings=<file.json>` (run, check): develop settings as for `app` instead of the switches below.
//! `--look` (or `--look=cdtm`, a choice): clarity, dehaze, tone equalizer, a radial mask with exposure (the stages with the widest reach).
//! `--crop`: in addition a straightened crop (geometry with resampling).
//! `--sharpen=screen|matte|glossy`: output sharpening (standard amount).
//! `--space=p3|adobe|prophoto`: output colour space instead of sRGB.
//! `--tiff=lzw|deflate`: compressed 16-bit TIFF. The format follows the output name (`.jpg`, `.png`, `.tif`); `check`
//! takes it from `--format=jpg|png|tif` (default `tif`), writes the file through the strip path as well and compares
//! the decoded PNG/TIFF with the whole image.

use std::path::Path;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use develop::export::Format;
use develop::{Rgb16, Settings};
use rayon::prelude::*;

pub fn run(args: &[String]) -> Result<()> {
    match args.get(1).map(String::as_str) {
        Some("gen") => gen(args.get(2).context("output missing")?, args.get(3).context("width")?.parse()?, args.get(4).context("height")?.parse()?),
        Some("run") => export(args.get(2).context("image missing")?, args.get(3).context("output missing")?, &args[4..]),
        Some("compare") => compare(args.get(2).context("first TIFF missing")?, args.get(3).context("second TIFF missing")?, &args[4..]),
        Some("preview") => preview(args.get(2).context("image missing")?, &args[3..]),
        Some("app") => app(args.get(2).context("image missing")?, args.get(3).context("output missing")?, &args[4..]),
        Some("check") => check(args.get(2).context("image missing")?, args.get(3).context("output folder missing")?, &args[4..]),
        _ => bail!("big-export gen|run|app|check …"),
    }
}

/// Peak resident memory of this process so far, in MB (0 on Windows: no `getrusage`).
#[cfg(not(unix))]
fn peak_mb() -> f64 {
    0.0
}

/// Peak resident memory of this process so far, in MB.
#[cfg(unix)]
fn peak_mb() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    // bytes on macOS, kilobytes elsewhere
    let bytes = if cfg!(target_os = "macos") { u.ru_maxrss as f64 } else { u.ru_maxrss as f64 * 1024.0 };
    bytes / 1e6
}

fn gen(out: &str, w: usize, h: usize) -> Result<()> {
    let t = Instant::now();
    let mut data = vec![0u16; w * h * 3];
    data.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        let mut seed = (y as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        for x in 0..w {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let noise = (seed % 2001) as f32 / 1000.0 - 1.0;
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            // sky-like gradient at the top, darker "ground" with fine texture below, hard edges (blocks)
            let block = ((x / 1500 + y / 1500) % 2) as f32;
            let fine = ((x as f32 * 0.9).sin() * (y as f32 * 0.7).cos()) * 0.06;
            let coarse = ((u * 23.0).sin() * (v * 17.0).cos()) * 0.15;
            let base = if v < 0.4 { 0.75 - v * 0.6 } else { 0.25 + 0.2 * block + fine };
            let l = (base + coarse + 0.02 * noise).clamp(0.0, 1.0);
            let c = [l * (0.85 + 0.3 * u), l, l * (1.15 - 0.3 * u)];
            for k in 0..3 {
                row[x * 3 + k] = (c[k].clamp(0.0, 1.0) * 65535.0) as u16;
            }
        }
    });
    let img = Rgb16 { width: w, height: h, data };
    if out.ends_with(".tif") || out.ends_with(".tiff") {
        develop::export::write_tiff16(&img, Path::new(out))?;
    } else {
        develop::export::write_jpeg(&img, Path::new(out), 92)?;
    }
    println!("{out}: {w}×{h} in {:.1?}", t.elapsed());
    Ok(())
}

fn settings(opts: &[String]) -> Settings {
    if opt(opts, "--settings").is_some() {
        return settings_json(opts).unwrap_or_else(|e| panic!("--settings: {e}"));
    }
    let mut s = Settings::default();
    // `--look` = all four, `--look=cdtm` a choice (clarity, dehaze, tone equalizer, mask)
    let look = opts.iter().find_map(|a| if a == "--look" { Some("cdtm") } else { a.strip_prefix("--look=") }).unwrap_or("");
    if look.contains('c') {
        s.clarity = 40.0;
    }
    if look.contains('d') {
        s.dehaze = 30.0;
    }
    if look.contains('t') {
        s.tone_eq.amount = 0.7;
    }
    if look.contains('m') {
        let a = masks::Adjustments { exposure: 0.6, ..Default::default() };
        let l = masks::Layer::new(masks::Mask::Radial { center: [0.5, 0.5], radii: [0.35, 0.25], angle: 0.3, feather: 0.6 }, a);
        s.local = Some(masks::Document { version: 4, layers: vec![l] });
    }
    if let Some(t) = opt(opts, "--sharpen") {
        use develop::output_sharpen::{OutputSharpen, Target};
        let target = match t {
            "matte" => Target::PrintMatte,
            "glossy" => Target::PrintGlossy,
            _ => Target::Screen,
        };
        s.output_sharpen = OutputSharpen { target, ..Default::default() };
    }
    if opts.iter().any(|a| a == "--crop") {
        s.crop = [0.5, 0.48, 0.9, 0.88];
        s.crop_angle = 1.3;
    }
    s
}

fn open(path: &str) -> Result<rawdev::RawDoc> {
    rawdev::RawDoc::open(Path::new(path), &|| true).map_err(anyhow::Error::msg)?.context("not opened")
}

fn opt<'a>(opts: &'a [String], name: &str) -> Option<&'a str> {
    opts.iter().find_map(|a| a.strip_prefix(name)?.strip_prefix('='))
}

fn format_of(out: &str) -> Format {
    if out.ends_with(".tif") || out.ends_with(".tiff") {
        Format::Tiff16
    } else if out.ends_with(".png") {
        Format::Png16
    } else {
        Format::Jpeg { quality: 90 }
    }
}

fn space_of(opts: &[String]) -> graineo_color::Space {
    use graineo_color::Space;
    match opt(opts, "--space") {
        Some("p3") => Space::DisplayP3,
        Some("adobe") => Space::AdobeRgb,
        Some("prophoto") => Space::ProPhotoRgb,
        _ => Space::Srgb,
    }
}

fn options_of(opts: &[String]) -> develop::export::Options {
    use develop::tiffw::Compression;
    let tiff_compression = match opt(opts, "--tiff") {
        Some("lzw") => Compression::Lzw,
        Some("deflate") => Compression::Deflate,
        _ => Compression::None,
    };
    develop::export::Options { tiff_compression, ..Default::default() }
}

fn export(input: &str, out: &str, opts: &[String]) -> Result<()> {
    let t = Instant::now();
    let doc = open(input)?;
    let t_open = t.elapsed();
    let s = settings(opts);
    let format = format_of(out);
    let (space, eo) = (space_of(opts), options_of(opts));
    if opts.iter().any(|a| a == "--trace") {
        let plan = rawdev::strip_export::plan(&doc, &s, format, space, 0).context("no plan")?;
        println!("open: peak {:.0} MB", peak_mb());
        let n: usize = std::env::var("BIG_STRIPS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
        for (i, rows) in plan.strips().into_iter().take(n).enumerate() {
            let t = Instant::now();
            plan.render_rows(&doc, &s, rows).map_err(anyhow::Error::msg)?;
            println!("strip {i}: {:.1?}, peak {:.0} MB", t.elapsed(), peak_mb());
        }
        return Ok(());
    }
    let t = Instant::now();
    let whole = opts.iter().any(|a| a == "--whole");
    if whole {
        let img = rawdev::export::render_color(&doc, &s, space).map_err(anyhow::Error::msg)?;
        develop::export::write_finished(&img, Path::new(out), format, space, &eo)?;
    } else {
        rawdev::export::export_color_opts(&doc, &s, format, Path::new(out), space, &eo).map_err(anyhow::Error::msg)?;
    }
    let strips = !whole && rawdev::strip_export::plan(&doc, &s, format, space, rawdev::strip_export::FROM_PIXELS).is_some();
    println!("{} {}×{}: open {:.1?}, export {:.1?} ({}), peak resident {:.0} MB", out, doc.full_size[0], doc.full_size[1], t_open, t.elapsed(), if strips { "strips" } else { "whole" }, peak_mb());
    Ok(())
}

fn check(input: &str, dir: &str, opts: &[String]) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let doc = open(input)?;
    let s = settings(opts);
    let (space, eo) = (space_of(opts), options_of(opts));
    let ext = opt(opts, "--format").unwrap_or("tif");
    let format = format_of(&format!("x.{ext}"));
    let t = Instant::now();
    // the whole-image path of the export (crop, rotation, border, output size and sharpening, colour space)
    let whole = rawdev::export::render_color(&doc, &s, space).map_err(anyhow::Error::msg)?;
    let t_whole = t.elapsed();
    let plan = rawdev::strip_export::plan(&doc, &s, format, space, 0).context("no strip plan for these settings")?;
    let (w, h) = plan.size();
    // strips of a fixed height so that there are many boundaries to look at
    let step = (h / 7).max(16);
    let t = Instant::now();
    let mut data = Vec::with_capacity(w * h * 3);
    let mut bounds = Vec::new();
    let mut y = 0;
    while y < h {
        let end = (y + step).min(h);
        data.extend_from_slice(&plan.render_rows(&doc, &s, y..end).map_err(anyhow::Error::msg)?.data);
        if end < h {
            bounds.push(end);
        }
        y = end;
    }
    let strips = Rgb16 { width: w, height: h, data };
    let t_strips = t.elapsed();
    if (whole.width, whole.height) != (w, h) {
        bail!("sizes differ: whole {}×{}, strips {w}×{h}", whole.width, whole.height);
    }
    let same = whole.data.chunks_exact(3).zip(strips.data.chunks_exact(3)).filter(|(a, b)| a == b).count();
    let (mut max, mut at) = (0u16, 0usize);
    for (i, (a, b)) in whole.data.iter().zip(&strips.data).enumerate() {
        let d = a.abs_diff(*b);
        if d > max {
            (max, at) = (d, i / 3);
        }
    }
    println!("{w}×{h}, {} strips: whole {t_whole:.1?}, strips {t_strips:.1?}", bounds.len() + 1);
    println!("identical pixels {:.6} %, largest difference {max} of 65535 at ({}, {})", 100.0 * same as f64 / (w * h) as f64, at % w, at / w);
    let r = develop::visual_equivalence::compare(&whole, &strips).map_err(anyhow::Error::msg)?;
    println!("verdict: {:?}, ΔE00 mean {:.4}", r.verdict(&develop::visual_equivalence::LIMITS), r.de_mean);
    // crops across the first two boundaries, 1:1 (256 px) and 3× (96 px enlarged), whole | strips side by side
    for (n, &b) in bounds.iter().take(2).enumerate() {
        for (size, zoom) in [(256usize, 1usize), (96, 3)] {
            let centre = (w / 3, b);
            let (_, _, a) = develop::visual_equivalence::crop8(&whole, centre, size);
            let (cw, ch) = (size, size);
            let (_, _, c) = develop::visual_equivalence::crop8(&strips, centre, size);
            let mut out = image::RgbImage::new((2 * cw * zoom + 4) as u32, (ch * zoom) as u32);
            for y in 0..ch * zoom {
                for x in 0..cw * zoom {
                    let i = ((y / zoom) * cw + x / zoom) * 3;
                    out.put_pixel(x as u32, y as u32, image::Rgb([a[i], a[i + 1], a[i + 2]]));
                    out.put_pixel((cw * zoom + 4 + x) as u32, y as u32, image::Rgb([c[i], c[i + 1], c[i + 2]]));
                }
            }
            let p = Path::new(dir).join(format!("boundary{n}-{zoom}x.png"));
            out.save(&p)?;
            println!("{}", p.display());
        }
    }
    // the file written through the strip path, decoded again (lossless formats)
    let file = Path::new(dir).join(format!("strips.{ext}"));
    let t = Instant::now();
    plan.write(format, eo.tiff_compression, &file, &|rows| plan.render_rows(&doc, &s, rows)).map_err(anyhow::Error::msg)?;
    let t_file = t.elapsed();
    let decoded = match format {
        Format::Png16 => Some(image::open(&file)?.into_rgb16().into_raw()),
        Format::Tiff16 => Some(read_tiff16(&file)?),
        _ => None,
    };
    match decoded {
        Some(d) => println!("file {} ({t_file:.1?}): decoded equals the whole image: {}", file.display(), d == whole.data),
        None => println!("file {} ({t_file:.1?})", file.display()),
    }
    Ok(())
}

/// 16-bit RGB samples of a TIFF (any compression the `tiff` crate reads).
fn read_tiff16(path: &Path) -> Result<Vec<u16>> {
    let mut d = tiff::decoder::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?))?.with_limits(tiff::decoder::Limits::unlimited());
    match d.read_image()? {
        tiff::decoder::DecodingResult::U16(v) => Ok(v),
        _ => bail!("not a 16-bit TIFF"),
    }
}

/// Develop settings of `--settings=<file.json>` over the start values of a finished image (missing fields keep them).
fn settings_json(opts: &[String]) -> Result<Settings> {
    let start = Settings::default().finished_start();
    let Some(file) = opt(opts, "--settings") else { return Ok(start) };
    fn merge(base: &mut serde_json::Value, over: serde_json::Value) {
        match (base, over) {
            (serde_json::Value::Object(b), serde_json::Value::Object(o)) => {
                for (k, v) in o {
                    merge(b.entry(k).or_insert(serde_json::Value::Null), v);
                }
            }
            (b, o) => *b = o,
        }
    }
    let mut v = serde_json::to_value(&start)?;
    merge(&mut v, serde_json::from_str(&std::fs::read_to_string(file)?)?);
    Ok(serde_json::from_value(v)?)
}

/// The app's export job for one photo (see the module text).
fn app(input: &str, out: &str, opts: &[String]) -> Result<()> {
    let s = settings_json(opts)?;
    let laps = opts.iter().any(|a| a == "--laps");
    rawdev::timings::collect(laps);
    pools::card::with_purpose(pools::card::Purpose::Export, || -> Result<()> {
        let watch = pools::compute_path::Watch::start();
        let t = Instant::now();
        let mut doc = rawdev::RawDoc::open_for_output(Path::new(input), &s, &|| true).map_err(anyhow::Error::msg)?.context("not opened")?;
        rawdev::lightroom::apply_orientation(&mut doc);
        let t_open = t.elapsed();
        let t = Instant::now();
        let format = Format::Jpeg { quality: 92 };
        let sdr = rawdev::export::export_color_sdr(&doc, &s, format, Path::new(out), graineo_color::Space::Srgb, &Default::default()).map_err(anyhow::Error::msg)?;
        let t_develop = t.elapsed();
        let t = Instant::now();
        let headroom = s.hdr.effective(rawdev::export::hdr_auto(&doc), s.film.is_active());
        let mut map = "off".to_string();
        if let Some(h) = headroom.filter(|_| rawdev::export::hdr_source(&doc)) {
            let plan = rawdev::export::hdr_plan(&doc, &s).map_err(anyhow::Error::msg)?;
            let kind = if matches!(plan, rawdev::export::HdrPlan::Original(_)) { "original" } else { "scene" };
            let t_plan = t.elapsed();
            let w = rawdev::export::write_gain_map_with(Path::new(out), &plan, h, sdr).map_err(anyhow::Error::msg)?;
            map = format!("{kind} (plan {:.0} ms, {})", t_plan.as_secs_f64() * 1e3, w.map_or("nothing above white".into(), |w| format!("{}×{}", w.w, w.h)));
        }
        let t_gain = t.elapsed();
        let o = watch.finish();
        println!(
            "{out}: {}×{} open_ms={:.0} develop_encode_ms={:.0} gain_map_ms={:.0} path={} reason={} gain_map={map} peak={:.0} MB",
            doc.full_size[0],
            doc.full_size[1],
            t_open.as_secs_f64() * 1e3,
            t_develop.as_secs_f64() * 1e3,
            t_gain.as_secs_f64() * 1e3,
            o.path(),
            o.reason_keys(),
            peak_mb()
        );
        if laps {
            print_laps();
        }
        Ok(())
    })
}

/// The stage times collected since `rawdev::timings::collect(true)`, summed per stage in the order they first came.
fn print_laps() {
    let mut sums: Vec<(String, f64, usize)> = Vec::new();
    for (name, ms) in rawdev::timings::take_all() {
        match sums.iter_mut().find(|(n, ..)| *n == name) {
            Some(e) => {
                e.1 += ms;
                e.2 += 1;
            }
            None => sums.push((name, ms, 1)),
        }
    }
    for (name, ms, n) in sums {
        println!("  {ms:>9.0} ms  {name}{}", if n > 1 { format!(" (×{n})") } else { String::new() });
    }
}

/// The preview of an edited photo as the filmstrip's tile is made (see the module text).
fn preview(input: &str, opts: &[String]) -> Result<()> {
    let s = settings_json(opts)?;
    let watch = pools::compute_path::Watch::start();
    let t = Instant::now();
    let doc = rawdev::RawDoc::open_preview_for(Path::new(input), &s, &|| true).map_err(anyhow::Error::msg)?.context("not opened")?;
    let t_open = t.elapsed();
    let t = Instant::now();
    let img = doc.render_preview(&s);
    let t_render = t.elapsed();
    let t = Instant::now();
    let (w, h) = (img.width, img.height);
    let img = develop::geometry::apply(img, &s, doc.orientation);
    let t_geo = t.elapsed();
    let o = watch.finish();
    println!(
        "{input}: preview {w}×{h} → {}×{} open_ms={:.0} render_ms={:.0} geometry_ms={:.0} path={} reason={} peak={:.0} MB",
        img.width,
        img.height,
        t_open.as_secs_f64() * 1e3,
        t_render.as_secs_f64() * 1e3,
        t_geo.as_secs_f64() * 1e3,
        o.path(),
        o.reason_keys(),
        peak_mb()
    );
    Ok(())
}

/// Two 16-bit TIFFs compared (see the module text).
fn compare(a: &str, b: &str, opts: &[String]) -> Result<()> {
    let read = |p: &str| -> Result<Rgb16> {
        let mut d = tiff::decoder::Decoder::new(std::io::BufReader::new(std::fs::File::open(p)?))?.with_limits(tiff::decoder::Limits::unlimited());
        let (w, h) = d.dimensions()?;
        match d.read_image()? {
            tiff::decoder::DecodingResult::U16(v) => Ok(Rgb16 { width: w as usize, height: h as usize, data: v }),
            _ => bail!("{p}: not a 16-bit TIFF"),
        }
    };
    let (a, b) = (read(a)?, read(b)?);
    if (a.width, a.height) != (b.width, b.height) {
        bail!("sizes differ: {}×{} and {}×{}", a.width, a.height, b.width, b.height);
    }
    let same = a.data.chunks_exact(3).zip(b.data.chunks_exact(3)).filter(|(x, y)| x == y).count();
    let max = a.data.iter().zip(&b.data).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
    let mean = a.data.iter().zip(&b.data).map(|(x, y)| x.abs_diff(*y) as f64).sum::<f64>() / a.data.len().max(1) as f64;
    let r = develop::visual_equivalence::compare(&a, &b).map_err(anyhow::Error::msg)?;
    println!(
        "{}×{}: identical pixels {:.4} %, largest difference {max} of 65535, mean {mean:.3}, ΔE00 mean {:.4} p99 {:.4} max {:.3}, verdict {:?}",
        a.width,
        a.height,
        100.0 * same as f64 / (a.width * a.height) as f64,
        r.de_mean,
        r.de_p99,
        r.de_max,
        r.verdict(&develop::visual_equivalence::LIMITS)
    );
    if let (Some(at), Some(dir)) = (opt(opts, "--at"), opt(opts, "--out")) {
        let (x, y) = at.split_once(',').context("--at=x,y")?;
        let centre: (usize, usize) = (x.parse()?, y.parse()?);
        std::fs::create_dir_all(dir)?;
        for (size, zoom) in [(256usize, 1usize), (96, 3)] {
            let (_, _, ca) = develop::visual_equivalence::crop8(&a, centre, size);
            let (_, _, cb) = develop::visual_equivalence::crop8(&b, centre, size);
            let mut out = image::RgbImage::new((3 * size * zoom + 8) as u32, (size * zoom) as u32);
            for yy in 0..size * zoom {
                for xx in 0..size * zoom {
                    let i = ((yy / zoom) * size + xx / zoom) * 3;
                    let d = |k: usize| (ca[i + k].abs_diff(cb[i + k]) as u32 * 64).min(255) as u8;
                    out.put_pixel(xx as u32, yy as u32, image::Rgb([ca[i], ca[i + 1], ca[i + 2]]));
                    out.put_pixel((size * zoom + 4 + xx) as u32, yy as u32, image::Rgb([cb[i], cb[i + 1], cb[i + 2]]));
                    out.put_pixel((2 * size * zoom + 8 + xx) as u32, yy as u32, image::Rgb([d(0), d(1), d(2)]));
                }
            }
            let p = Path::new(dir).join(format!("at-{}-{}-{zoom}x.png", centre.0, centre.1));
            out.save(&p)?;
            println!("{}", p.display());
        }
    }
    Ok(())
}
