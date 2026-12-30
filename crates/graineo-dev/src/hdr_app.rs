//! `graineo-dev hdr-app FRAME... --out PREFIX`: merge a bracket exactly the way the app does when it merges photos
//! (measurement helper, nothing of its own): `rawdev::merged::compute_with` – frames through `rawdev::foveon_frames`
//! (or `hdr::frames::load` for mosaic RAWs), shared clip level, alignment, ghost handling, `hdr::merge` – with the
//! settings of a new merge and linear delivery. Writes
//! - `PREFIX.lin.tif`: the merged result as the app holds it (white-balanced camera RGB of the reference, float TIFF)
//! - `PREFIX.geometry.json`: alignment (warps), exposure factors, white balance, reference and summary of the merge
//! - for an X3F reference also `PREFIX.counts.tif` (the result in the units of the Foveon linearisation of the
//!   reference: white balance undone, × saturation count) and `PREFIX.srgb.tif` (that developed with the standard
//!   Foveon rendering of the reference, as `hdr-foveon --render` does).
//! Needs `GRAINEO_DATA_DIR` (the merge cache goes there).

use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

fn write_rgb32(path: &str, w: usize, h: usize, data: &[f32]) -> Result<()> {
    let f = std::io::BufWriter::new(std::fs::File::create(path)?);
    tiff::encoder::TiffEncoder::new(f)?.write_image::<tiff::encoder::colortype::RGB32Float>(w as u32, h as u32, data)?;
    Ok(())
}

pub fn run(args: &[String]) -> Result<()> {
    if std::env::var_os("GRAINEO_DATA_DIR").is_none() {
        bail!("GRAINEO_DATA_DIR must be set (the merge cache is written there)");
    }
    let mut frames: Vec<PathBuf> = Vec::new();
    let mut out: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = it.next().cloned(),
            _ => frames.push(PathBuf::from(a)),
        }
    }
    let out = out.context("--out PREFIX needed")?;
    if frames.len() < 2 {
        bail!("at least two frames needed");
    }
    // the settings of a new merge, delivered linear (no fusion), no areas
    let settings = hdr::Settings { output: hdr::fusion::Output::Linear, ..hdr::Settings::new_merge() };
    let file = 990_000_001i64;
    let src = rawdev::merged::MergedSource::new(file, frames.clone(), settings, format!("f{file}-{:016x}", 1), format!("f{file}-{:016x}", 2));
    let cancel = AtomicBool::new(false);
    let progress = |_: rawdev::merged::Phase, _: f32| {};
    let mut full: Option<hdr::Merged> = None;
    let t0 = std::time::Instant::now();
    rawdev::merged::compute_with(&src, &cancel, &progress, &mut |_, _| {}, &mut |m, _| full = Some(hdr::Merged { px: m.px.clone(), w: m.w, h: m.h, noise: m.noise })).map_err(|e| anyhow::anyhow!("{e}"))?;
    while rawdev::merged::cache_busy() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let m = full.context("no result")?;
    let base = rawdev::merged::read_base_meta(&src.base_key).context("base meta not written")?;
    eprintln!("hdr-app: {}x{} in {:.1} s, reference {}", m.w, m.h, t0.elapsed().as_secs_f64(), base.geometry.reference);
    write_rgb32(&format!("{out}.lin.tif"), m.w, m.h, &m.px.iter().flatten().copied().collect::<Vec<f32>>())?;
    let g = &base.geometry;
    let j = serde_json::json!({
        "reference": g.reference, "k": g.k, "layer": g.layer, "wb": g.wb, "crop": g.crop, "w": g.w, "h": g.h,
        "warps": g.warps.iter().map(|w| w.p.to_vec()).collect::<Vec<_>>(),
        "summary": serde_json::to_value(&base.summary)?, "headroom": base.headroom, "motion": base.motion,
        "frames": frames.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
    });
    std::fs::write(format!("{out}.geometry.json"), serde_json::to_string_pretty(&j)?)?;
    let reference = &frames[g.reference];
    if rawdev::foveon_frames::is_foveon(reference) {
        // units of the Foveon linearisation of the reference: the merge holds white-balanced values with 1.0 = the
        // saturation count in the middle of the frame (rawdev::foveon_frames); the saturation count after the
        // linearisation is read from the linearisation of a raw image that holds it everywhere
        let s = develop::Session::open(reference).map_err(|e| anyhow::anyhow!("{e}"))?;
        let cm = crate::hdr_foveon::clip_map(&s);
        let (w, h) = (m.w, m.h);
        anyhow::ensure!(cm.len() == w * h * 3, "size differs from the reference");
        let i = (h / 2 * w + w / 2) * 3;
        let sat: [f32; 3] = std::array::from_fn(|c| cm[i + c]);
        let wb = g.wb;
        let counts: Vec<f32> = m.px.iter().flat_map(|p| [p[0] / wb[0] * sat[0], p[1] / wb[1] * sat[1], p[2] / wb[2] * sat[2]]).collect();
        write_rgb32(&format!("{out}.counts.tif"), w, h, &counts)?;
        let lin = develop::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w, height: h, data: counts, detail: None };
        let img = develop::render(&lin, &s.cal, &develop::Settings::default(), None);
        let f = std::io::BufWriter::new(std::fs::File::create(format!("{out}.srgb.tif"))?);
        tiff::encoder::TiffEncoder::new(f)?.write_image::<tiff::encoder::colortype::RGB16>(img.width as u32, img.height as u32, &img.data)?;
        eprintln!("hdr-app: saturation count (centre) {sat:?}, white balance {wb:?}");
    }
    Ok(())
}
