//! `graineo-dev classic-gpu <X3F…> [--runs n] [--crops <dir>]`: the Classic chain's card steps
//! (`develop::classic_new::chain_gpu`) and Sigma's output stage with its Classic part (`develop::sigma_out_gpu`) against
//! the processor, on whole Classic photos (SD9 … DP2x).
//!
//! Per photo: opening up to the base (chain included; median of `--runs`, fresh preparation each run) and the full
//! picture at default settings (8 bit and 16 bit fine) with both on the processor and both on the card, ΔE00
//! mean/p99/max of the card's picture against the processor's. Then output-stage times per slider set. `--crops`: 1:1
//! crops (512 px, centre) of both pictures as PNG. Run with `GRAINEO_DATA_DIR` and `GRAINEO_NO_DISK_CACHE=1`.

use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use develop::{Rgb16, Settings};

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn crop_png(img: &Rgb16, path: &Path, at: (f64, f64)) -> Result<()> {
    let side = 512.min(img.width).min(img.height);
    let x0 = ((img.width - side) as f64 * at.0) as usize;
    let y0 = ((img.height - side) as f64 * at.1) as usize;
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

/// Both card paths on (`true`) or both on the processor.
fn card(on: bool) {
    develop::classic_new::chain_gpu::suspend(!on);
    develop::sigma_out_gpu::suspend(!on);
}

/// Opens the photo afresh and computes the base; time in ms.
fn open(path: &Path) -> Result<(develop::Session, f64)> {
    develop::quattro_cache::clear();
    let t = Instant::now();
    let session = develop::Session::open(path).map_err(|e| anyhow::anyhow!("{e}"))?;
    session.ensure_spp(&Settings::default()).map_err(anyhow::Error::msg)?;
    Ok((session, t.elapsed().as_secs_f64() * 1e3))
}

pub fn run(args: &[String]) -> Result<()> {
    let mut runs = 3usize;
    let mut crops: Option<String> = None;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--runs" => {
                runs = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(3);
                i += 1;
            }
            "--crops" => {
                crops = args.get(i + 1).cloned();
                i += 1;
            }
            f => files.push(f.to_string()),
        }
        i += 1;
    }
    println!("photo;size;open_cpu_ms;open_card_ms;full8_cpu_ms;full8_card_ms;fine16_cpu_ms;fine16_card_ms;de_mean;de_p99;de_max;fine_de_p99;fine_de_max");
    for f in &files {
        let path = Path::new(f);
        let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let s = Settings::default();
        let mut result = Vec::new();
        for on in [false, true] {
            card(on);
            // one run not counted (shaders, tables), then the median
            let _ = open(path)?;
            let mut times = Vec::new();
            let mut session = None;
            for _ in 0..runs {
                let (sess, t) = open(path)?;
                times.push(t);
                session = Some(sess);
            }
            let mut session = session.expect("runs ≥ 1");
            let full = session.render_full(&s).expect("exact base");
            let t8 = median((0..runs).map(|_| {
                let t = Instant::now();
                drop(session.render_full(&s).expect("exact base"));
                t.elapsed().as_secs_f64() * 1e3
            }).collect());
            let fine = session.render_full_fine(&s).expect("exact base");
            let t16 = median((0..runs).map(|_| {
                let t = Instant::now();
                drop(session.render_full_fine(&s).expect("exact base"));
                t.elapsed().as_secs_f64() * 1e3
            }).collect());
            result.push((median(times), full, t8, fine, t16));
        }
        card(true);
        let (cpu, gpu) = (&result[0], &result[1]);
        let r = develop::visual_equivalence::compare(&cpu.1, &gpu.1).map_err(anyhow::Error::msg)?;
        let rf = develop::visual_equivalence::compare(&cpu.3, &gpu.3).map_err(anyhow::Error::msg)?;
        println!(
            "{name};{}x{};{:.0};{:.0};{:.0};{:.0};{:.0};{:.0};{:.5};{:.4};{:.4};{:.4};{:.4}",
            cpu.1.width, cpu.1.height, cpu.0, gpu.0, cpu.2, gpu.2, cpu.4, gpu.4, r.de_mean, r.de_p99, r.de_max, rf.de_p99, rf.de_max
        );
        if let Some(dir) = &crops {
            for (tag, at) in [("centre", (0.5, 0.5)), ("top", (0.3, 0.15))] {
                crop_png(&cpu.1, &Path::new(dir).join(format!("{name}-{tag}-cpu.png")), at)?;
                crop_png(&gpu.1, &Path::new(dir).join(format!("{name}-{tag}-gpu.png")), at)?;
            }
        }
    }
    Ok(())
}
