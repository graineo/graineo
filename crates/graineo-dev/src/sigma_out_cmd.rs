//! `graineo-dev sigma-out <X3F> [--runs n] [--crops <dir>]`: Sigma's output stage on the graphics card
//! (`develop::gpu_output`) against the processor, and the time of the paths that use it.
//!
//! Equivalence per slider set (whole image, tables and fine 16 bit): share of identical pixels, ΔE00 mean/p99/max,
//! largest 16-bit difference. Times (median of `--runs`): fitted view from the base (`Preview::from_spp`), preview
//! render with output and look (a slider move), full image with look (8-bit export) and fine (16-bit export), card
//! against processor. `--crops`: 1:1 crops (512 px, centre) of processor and card result as PNG for a visual check.

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use develop::session::Preview;
use develop::{Rgb16, Settings};

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn time(runs: usize, mut f: impl FnMut()) -> f64 {
    f();
    median((0..runs).map(|_| {
        let t = Instant::now();
        f();
        t.elapsed().as_secs_f64() * 1e3
    }).collect())
}

fn max_diff(a: &Rgb16, b: &Rgb16) -> i32 {
    a.data.iter().zip(&b.data).map(|(&x, &y)| (i32::from(x) - i32::from(y)).abs()).max().unwrap_or(0)
}

fn crop_png(img: &Rgb16, path: &Path) -> Result<()> {
    let side = 512.min(img.width).min(img.height);
    let (x0, y0) = ((img.width - side) / 2, (img.height - side) / 2);
    let mut out = image::RgbImage::new(side as u32, side as u32);
    for y in 0..side {
        for x in 0..side {
            let i = ((y0 + y) * img.width + x0 + x) * 3;
            out.put_pixel(x as u32, y as u32, image::Rgb([0, 1, 2].map(|c| (img.data[i + c] >> 8) as u8)));
        }
    }
    out.save(path)?;
    Ok(())
}

fn tone_eq_set() -> Settings {
    let mut s = Settings::default();
    s.tone_eq.amount = 0.6;
    s.tone_eq.zones = [0.8, 0.6, 0.3, 0.0, 0.0, -0.2, -0.4, -0.6, -0.3];
    s
}

/// Crop, fine angle and perspective of the export timings.
fn cropped(s: Settings) -> Settings {
    Settings { crop: [0.5, 0.5, 0.9, 0.85], crop_angle: 1.5, perspective_v: 0.2, ..s }
}

pub fn run(args: &[String]) -> Result<()> {
    let path = Path::new(args.first().context("file missing")?);
    let mut runs = 5usize;
    let mut crops: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--runs" => runs = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(5),
            "--crops" => crops = args.get(i + 1).cloned(),
            _ => {}
        }
        i += 2;
    }
    let session = develop::Session::open(path).map_err(|e| anyhow::anyhow!("{e}"))?;
    let cal = &session.cal;
    let base = session.ensure_spp(&Settings::default()).map_err(anyhow::Error::msg)?;
    let m = base.matrix(cal);
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    println!("{name}: {} × {}, {}", base.counts.width, base.counts.height, cal.camera);
    let sets: Vec<(&str, Settings)> = vec![
        ("default", Settings::default()),
        ("exposure +0.7 contrast +0.5", Settings { exposure: 0.7, contrast: 0.5, ..Default::default() }),
        ("shadows +1 highlights -1", Settings { shadow: 1.0, highlight: -1.0, ..Default::default() }),
        ("fill light +1", Settings { fill_light: 1.0, ..Default::default() }),
        ("saturation +0.3 vibrance +0.4", Settings { saturation: 0.3, vibrance: 0.4, ..Default::default() }),
        ("white balance warmer 0.5", Settings { wb_temp: 0.5, ..Default::default() }),
        ("sharpness +1", Settings { sigma_sharpness: 1.0, ..Default::default() }),
        ("sharpness -1 exposure +0.5", Settings { sigma_sharpness: -1.0, exposure: 0.5, ..Default::default() }),
        ("monochrome", Settings { monochrome: true, ..Default::default() }),
        ("dehaze +0.6", Settings { dehaze: 0.6, ..Default::default() }),
        ("dehaze -0.4 sky 0.5", Settings { dehaze: -0.4, sky_protect: 0.5, ..Default::default() }),
        ("tone-eq zones and amount", tone_eq_set()),
        ("neutralize highlights 0.8 exposure +1", Settings { highlight_neutralize: 0.8, exposure: 1.0, ..Default::default() }),
        ("combined dehaze tone-eq fill neutralize", Settings { dehaze: 0.4, fill_light: 0.6, highlight_neutralize: 0.5, saturation: 0.2, ..tone_eq_set() }),
    ];
    println!("set;fine;on_card;identical_%;de_mean;de_p99;de_max;max16");
    for (label, s) in &sets {
        let s = &*s.effective();
        let fill = (s.fill_light != 0.0).then(|| base.fill_map());
        for fine in [false, true] {
            let cpu = if fine {
                develop::render_counts_fine_with_haze(&base.counts, cal, s, &m, fill, None, None)
            } else {
                develop::render_counts_with_haze(&base.counts, cal, s, &m, fill, None, None)
            };
            let Some(gpu) = develop::gpu_output(&base.counts, None, cal, s, &m, fill, fine, true).and_then(|o| o.read()) else {
                println!("{label};{fine};no;;;;;");
                continue;
            };
            let r = develop::visual_equivalence::compare(&cpu, &gpu).map_err(anyhow::Error::msg)?;
            println!("{label};{fine};yes;{:.4};{:.5};{:.4};{:.4};{}", r.identical * 100.0, r.de_mean, r.de_p99, r.de_max, max_diff(&cpu, &gpu));
            if std::env::var_os("GRAINEO_SIGMA_OUT_WORST").is_some() {
                // the pixel with the largest difference: position, both results and the counts it came from
                if let Some(i) = (0..cpu.data.len()).max_by_key(|&i| (i32::from(cpu.data[i]) - i32::from(gpu.data[i])).abs()) {
                    let px = i / 3;
                    let q = px * 3;
                    println!("  worst at x {} y {}: cpu {:?} card {:?} counts {:?}", px % cpu.width, px / cpu.width, &cpu.data[q..q + 3], &gpu.data[q..q + 3], &base.counts.data[q..q + 3]);
                }
            }
            if let (Some(dir), false) = (&crops, fine) {
                let tag = label.split_whitespace().next().unwrap_or("x");
                crop_png(&cpu, &Path::new(dir).join(format!("{name}-{tag}-cpu.png")))?;
                crop_png(&gpu, &Path::new(dir).join(format!("{name}-{tag}-gpu.png")))?;
            }
        }
    }
    // times: this stage on the card against the processor (the rest unchanged)
    let edge = 2400;
    let t_fit = time(runs, || drop(Preview::from_spp(&base, m, edge)));
    let preview = Preview::from_spp(&base, m, edge);
    println!("fitted view from the base (from_spp, {edge} px): {t_fit:.1} ms, preview {} × {}", preview.lin.width, preview.lin.height);
    let looks: Vec<(&str, Settings)> = vec![
        ("output only (exposure +0.3)", Settings { exposure: 0.3, ..Default::default() }),
        ("output + look (exposure, clarity, curve-free vignette)", Settings { exposure: 0.3, clarity: 0.3, vignette: -0.3, ..Default::default() }),
    ];
    println!("path;settings;processor_ms;card_ms");
    for (label, s) in &looks {
        let mut row = |what: &str, f: &mut dyn FnMut()| {
            develop::sigma_out_gpu::suspend(true);
            let cpu = time(runs, &mut *f);
            develop::sigma_out_gpu::suspend(false);
            let gpu = time(runs, &mut *f);
            println!("{what};{label};{cpu:.1};{gpu:.1}");
        };
        row("preview render (slider)", &mut || drop(preview.render(cal, s)));
        row("full image + look (8 bit)", &mut || drop(develop::session::full_from_base(cal, &base, s)));
        row("crop 1600×1000 + look (100 %)", &mut || drop(develop::session::region_from_base(cal, &base, s, [800, 600, 1600, 1000])));
    }
    let mut session = session;
    for (label, s) in &looks[..1] {
        develop::sigma_out_gpu::suspend(true);
        let cpu = time(runs.min(3), || drop(session.render_full_fine(s).expect("exact base")));
        develop::sigma_out_gpu::suspend(false);
        let gpu = time(runs.min(3), || drop(session.render_full_fine(s).expect("exact base")));
        println!("export fine 16 bit (render_full_fine);{label};{cpu:.1};{gpu:.1}");
    }
    // whole chain with the geometry: card chain base → output → look → crop (one read back) against step 3 (output and
    // look on the card, crop separately) and the processor
    println!("export;settings;identical_%;de_p99;de_max;processor_ms;step3_ms;chain_ms");
    let exports: Vec<(&str, Settings)> = vec![
        ("output + look, cropped", cropped(Settings { exposure: 0.3, clarity: 0.3, vignette: -0.3, ..Default::default() })),
        ("dehaze + tone-eq, cropped", cropped(Settings { dehaze: 0.4, ..tone_eq_set() })),
    ];
    for (label, s) in &exports {
        for fine in [false, true] {
            let what = if fine { "16 bit fine" } else { "8 bit" };
            let orient = session.cal.orientation;
            let mut step3 = |session: &mut develop::Session| {
                let img = if fine { session.render_full_fine(s).expect("exact base") } else { session.render_full(s).expect("exact base") };
                develop::geometry::apply(img, s, orient)
            };
            develop::sigma_out_gpu::suspend(true);
            let reference = step3(&mut session);
            let cpu = time(runs.min(3), || drop(step3(&mut session)));
            develop::sigma_out_gpu::suspend(false);
            let t3 = time(runs.min(3), || drop(step3(&mut session)));
            let chain = |session: &mut develop::Session| if fine { session.render_full_fine_cropped(s).expect("exact base") } else { session.render_full_cropped(s).expect("exact base") };
            let card = chain(&mut session);
            let tc = time(runs.min(3), || drop(chain(&mut session)));
            let r = develop::visual_equivalence::compare(&reference, &card).map_err(anyhow::Error::msg)?;
            println!("{what};{label};{:.4};{:.4};{:.4};{cpu:.1};{t3:.1};{tc:.1}", r.identical * 100.0, r.de_p99, r.de_max);
            if let (Some(dir), false) = (&crops, fine) {
                let tag = label.split_whitespace().next().unwrap_or("x");
                crop_png(&reference, &Path::new(dir).join(format!("{name}-crop-{tag}-cpu.png")))?;
                crop_png(&card, &Path::new(dir).join(format!("{name}-crop-{tag}-gpu.png")))?;
            }
        }
    }
    println!("resident on the card: {} MB", develop::sigma_out_gpu::resident_bytes() >> 20);
    Ok(())
}
