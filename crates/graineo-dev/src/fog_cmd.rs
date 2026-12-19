//! Measuring the fog (`develop::fog`) on test pictures: `graineo-dev fog <out_folder> <depth_model_folder> <picture>…
//! [--amount=0.5] [--density=0.55] [--start=0.23] [--onset=0.7] [--variation=0.3] [--bank=0.65] [--glow=0.5]
//! [--ground=0] [--color=r,g,b] [--no-depth] [--exposure=0]`.
//!
//! Per picture: the developed preview without fog (`<name>_orig.jpg`), with fog (`<name>_fog.jpg`), the depth that was
//! used (`<name>_depth.png`, white = far) and the two side by side (`<name>_pair.jpg`); the times of the preview.
//! Pictures: copies of non-Sigma RAWs and finished images (the depth is estimated on the developed preview, so it
//! lies in the same orientation as the stage). Work on copies only.

use anyhow::{Context, Result};
use image::{GrayImage, RgbImage};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

fn opt<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().find_map(|a| a.strip_prefix(&format!("{name}=")))
}

fn rgb8(img: &develop::Rgb16) -> RgbImage {
    RgbImage::from_fn(img.width as u32, img.height as u32, |x, y| {
        let i = (y as usize * img.width + x as usize) * 3;
        image::Rgb([(img.data[i] >> 8) as u8, (img.data[i + 1] >> 8) as u8, (img.data[i + 2] >> 8) as u8])
    })
}

/// The raw disparity as the 16-bit raster of the app (65535 = nearest, 1 %/99 % quantiles), long side 1024.
fn raster(e: &segment::depth::Estimate) -> masks::DepthData {
    let (w, h) = (e.width as usize, e.height as usize);
    let (mw, mh) = if w >= h { (1024usize, (1024 * h / w).max(1)) } else { ((1024 * w / h).max(1), 1024) };
    let v = segment::resize(&e.disparity, w, h, mw, mh);
    let mut sorted: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).collect();
    sorted.sort_unstable_by(f32::total_cmp);
    let q = |p: f32| sorted[((sorted.len() - 1) as f32 * p) as usize];
    let (lo, hi) = (q(0.01), q(0.99));
    let span = (hi - lo).max(1e-6);
    masks::DepthData { width: mw as u32, height: mh as u32, data: v.iter().map(|&x| (((x - lo) / span).clamp(0.0, 1.0) * 65535.0).round() as u16).collect() }
}

pub fn run(args: &[String]) -> Result<()> {
    // the fog is hidden in 1.11 (`develop::experimental`): this tool exists to look at it
    develop::experimental::set_from_settings(&serde_json::json!([develop::atmosphere::EXPERIMENT]));
    let out = PathBuf::from(args.first().context("output folder missing")?);
    let model = PathBuf::from(args.get(1).context("depth model folder missing")?);
    let num = |name: &str, d: f32| opt(args, name).map_or(Ok(d), str::parse::<f32>);
    let mut atm = develop::atmosphere::Atmosphere {
        amount: num("--amount", 0.5)?,
        density: num("--density", 0.55)?,
        start: num("--start", 0.23)?,
        onset: num("--onset", 0.70)?,
        variation: num("--variation", 0.30)?,
        bank_size: num("--bank", 0.65)?,
        glow: num("--glow", 0.50)?,
        ground: num("--ground", 0.0)?,
        depth: !args.iter().any(|a| a == "--no-depth"),
        ..Default::default()
    };
    if let Some(c) = opt(args, "--color") {
        let v: Vec<f32> = c.split(',').map(str::parse).collect::<Result<_, _>>()?;
        atm.color = [v[0], v[1], v[2]];
    }
    let exposure = num("--exposure", 0.0)? as f64;
    std::fs::create_dir_all(&out)?;
    for p in args[2..].iter().filter(|a| !a.starts_with("--")) {
        let p = Path::new(p);
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("photo").to_string();
        let plain = develop::Settings { exposure, ..Default::default() };
        let sigma = p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("x3f"));
        // one way to render a state: the app's stage for other formats, Sigma's base with a preview for X3F
        let render: Box<dyn Fn(&develop::Settings) -> develop::Rgb16> = if sigma {
            let mut session = develop::Session::open(p).map_err(|e| anyhow::anyhow!("{e}"))?;
            session.ensure_spp(&plain).map_err(anyhow::Error::msg)?;
            let (base, matrix) = (session.spp_base().context("SPP base")?, session.spp_matrix().context("matrix")?);
            let prev = develop::session::Preview::from_spp(&base, matrix, 2400);
            let cal = session.cal.clone();
            Box::new(move |s| prev.render(&cal, s))
        } else {
            let doc = rawdev::RawDoc::open_for(p, &plain, &|| true).map_err(anyhow::Error::msg)?.context("cancelled")?;
            Box::new(move |s| doc.render_preview(s))
        };
        let t = Instant::now();
        let orig = render(&plain);
        let t_orig = t.elapsed().as_secs_f64();
        let img = rgb8(&orig);
        let mut s = plain.clone();
        s.atmosphere = atm.clone();
        if atm.depth {
            let t = Instant::now();
            let e = segment::depth::estimate_steps(&model, &img, segment::depth::SHORT_SIDE, &mut |_| true).map_err(anyhow::Error::msg)?;
            let d = raster(&e);
            println!("{stem}\tdepth {:.2} s ({}×{})", t.elapsed().as_secs_f64(), d.width, d.height);
            let gray = GrayImage::from_fn(d.width, d.height, |x, y| image::Luma([255 - (d.data[(y * d.width + x) as usize] >> 8) as u8]));
            gray.save(out.join(format!("{stem}_depth.png")))?;
            s.atmosphere.depth_map = masks::raster::remember_depth(Arc::new(d));
        }
        let t = Instant::now();
        let fogged = render(&s);
        let t_fog = t.elapsed().as_secs_f64();
        let fog_img = rgb8(&fogged);
        img.save(out.join(format!("{stem}_orig.jpg")))?;
        fog_img.save(out.join(format!("{stem}_fog.jpg")))?;
        let mut pair = RgbImage::new(img.width() * 2, img.height());
        image::imageops::replace(&mut pair, &img, 0, 0);
        image::imageops::replace(&mut pair, &fog_img, img.width() as i64, 0);
        pair.save(out.join(format!("{stem}_pair.jpg")))?;
        println!("{stem}\t{}×{}\tpreview {t_orig:.2} s without fog, {t_fog:.2} s with fog (field included, first time)", img.width(), img.height());
        if args.iter().any(|a| a == "--compare-card") {
            // the same state on the card and on the processor (rawdev: `pools::set_gpu_allowed`; Sigma: `suspend`)
            let card_runs = develop::sigma_out_gpu::card_runs();
            let on_card = render(&s);
            let ran = develop::sigma_out_gpu::card_runs() - card_runs;
            pools::set_gpu_allowed(false);
            develop::sigma_out_gpu::suspend(true);
            let on_cpu = render(&s);
            pools::set_gpu_allowed(true);
            develop::sigma_out_gpu::suspend(false);
            let r = develop::visual_equivalence::compare(&on_card, &on_cpu).map_err(anyhow::Error::msg)?;
            println!("{stem}\tcard against processor: {} | {} (Sigma card runs: {ran}; other formats: see GRAINEO_GPU_TIMING=1)", r.verdict(&develop::visual_equivalence::LIMITS).name(), r.line());
        }
        let t = Instant::now();
        let _ = render(&develop::Settings { atmosphere: develop::atmosphere::Atmosphere { amount: s.atmosphere.amount * 0.8, ..s.atmosphere.clone() }, ..plain.clone() });
        println!("{stem}\tsecond render with another amount {:.2} s", t.elapsed().as_secs_f64());
    }
    Ok(())
}
