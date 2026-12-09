//! `graineo-dev wide-card <file> [--runs n] [--reference]`: times of the wide-gamut display (extended sRGB, P3/HDR)
//! for the paths the app takes: the whole image and a 100 % crop from Sigma's base (`wide_from_base`), the fitted
//! preview after a slider move (`Preview::render_wide`); for Bayer/X-Trans the preview, the whole image and a crop
//! (`rawdev::color::render_*_encoded`) and the 16-bit crop of the zoomed view (`RawDoc::render_region`). Median of
//! `--runs`, in milliseconds, as CSV. The whole image and the crops are timed with the detail stage already computed
//! (as after the first rendering of a photo).
//!
//! Before/after: `GRAINEO_RAW_WIDE_CARD=0` (wide output stage on the processor) and `GRAINEO_RAW_REGION_CARD=0`
//! (crops on the processor) give the paths before 1.9.
//!
//! `--reference` also compares each result against the processor path (output stage
//! and look on the processor): ΔE00 p99 / max over extended values (Lab relative to sRGB white, so values above 1
//! count as L* above 100) and the share of values above 1. `--crops DIR` (with `--reference`) writes for each full
//! image and preview a 400×300 crop around the worst pixel: processor left, card right, below the same one stop darker
//! (values above 1 visible), as 8-bit PNG.
//!
//! Uses only interfaces that existed before the wide look moved to the card, so the same file measures the build
//! before and after.

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use develop::Settings;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn time<T>(runs: usize, mut f: impl FnMut() -> T) -> (f64, T) {
    let first = f();
    let t = median(
        (0..runs)
            .map(|_| {
                let t = Instant::now();
                drop(f());
                t.elapsed().as_secs_f64() * 1e3
            })
            .collect(),
    );
    (t, first)
}

fn looks() -> Vec<(&'static str, Settings)> {
    let curve = develop::ToneCurve { rgb: vec![[0.0, 0.03], [0.3, 0.26], [0.7, 0.78], [1.0, 1.0]], red: vec![], green: vec![], blue: vec![] };
    let mut hsl = [[0.0f32; 3]; 8];
    hsl[1] = [0.2, 0.3, 0.1];
    hsl[5] = [-0.2, 0.4, -0.2];
    vec![
        ("exposure +0.3", Settings { exposure: 0.3, ..Default::default() }),
        ("typical look", Settings { exposure: 0.3, clarity: 0.3, sharpen: 0.8, tone_curve: curve, hsl, vignette: -0.3, ..Default::default() }),
        ("saturation +0.4 dehaze +0.3", Settings { saturation: 0.4, dehaze: 0.3, ..Default::default() }),
        ("colour grading", grading()),
        ("exposure +2 HDR values", Settings { exposure: 2.0, saturation: 0.3, ..Default::default() }),
    ]
}

/// Strong colour grading (wheels, global, balance, fine saturation and brilliance) with clarity and a stronger
/// saturation, so many colours leave the grading table (below 0, above 1).
fn grading() -> Settings {
    let mut s = Settings { clarity: 0.3, saturation: 0.3, exposure: 0.4, ..Default::default() };
    s.grade_shadows = [200.0, 0.8];
    s.grade_midtones = [40.0, 0.6];
    s.grade_highlights = [320.0, 0.8];
    s.grade_global = [90.0, 0.5];
    s.grade_balance = 0.3;
    s.grade_fine.saturation = [0.0, 0.5, 0.5];
    s.grade_fine.brilliance = [0.3, 0.0, 0.3];
    s
}

/// Writes the crop around the worst pixel of `a` (processor) against `b` (card), see the module comment.
fn save_crops(dir: &str, tag: &str, w: usize, a: &[f32], b: &[f32]) -> Result<()> {
    let h = a.len() / 3 / w;
    let lab = |p: &[f32]| develop::color_checker::lab_from_linear_srgb([0, 1, 2].map(|k| graineo_color::srgb_decode(p[k]) as f64));
    let worst = (0..w * h).max_by(|&i, &j| develop::color_checker::de00(lab(&a[i * 3..i * 3 + 3]), lab(&b[i * 3..i * 3 + 3])).total_cmp(&develop::color_checker::de00(lab(&a[j * 3..j * 3 + 3]), lab(&b[j * 3..j * 3 + 3])))).unwrap_or(0);
    let (cw, ch) = (400.min(w), 300.min(h));
    let x0 = (worst % w).saturating_sub(cw / 2).min(w - cw);
    let y0 = (worst / w).saturating_sub(ch / 2).min(h - ch);
    let mut out = image::RgbImage::new(2 * cw as u32, 2 * ch as u32);
    for (col, img) in [a, b].iter().enumerate() {
        for (row, k) in [1.0f32, 0.5].iter().enumerate() {
            for y in 0..ch {
                for x in 0..cw {
                    let i = ((y0 + y) * w + x0 + x) * 3;
                    let px = [0, 1, 2].map(|c| (graineo_color::srgb_encode(graineo_color::srgb_decode(img[i + c]) * k).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
                    out.put_pixel((col * cw + x) as u32, (row * ch + y) as u32, image::Rgb(px));
                }
            }
        }
    }
    out.save(format!("{dir}/{tag}.png"))?;
    Ok(())
}

fn reference<T>(f: impl FnOnce() -> T) -> T {
    develop::sigma_out_gpu::suspend(true);
    rawdev::doc::output_on_processor(true);
    let r = develop::look_gpu::cpu_only(f);
    rawdev::doc::output_on_processor(false);
    develop::sigma_out_gpu::suspend(false);
    r
}

/// A 16-bit image as encoded floats (for [`compare`]).
fn floats(img: &develop::Rgb16) -> Vec<f32> {
    img.data.iter().map(|&v| v as f32 / 65535.0).collect()
}

/// ΔE00 p99, max and share of values above 1 of two extended encoded images.
fn compare(a: &[f32], b: &[f32]) -> (f64, f64, f64) {
    use rayon::prelude::*;
    if a.len() != b.len() || a.is_empty() {
        return (f64::NAN, f64::NAN, 0.0);
    }
    let lab = |p: &[f32]| develop::color_checker::lab_from_linear_srgb([0, 1, 2].map(|k| graineo_color::srgb_decode(p[k]) as f64));
    let mut d: Vec<f64> = a.par_chunks(3).zip(b.par_chunks(3)).map(|(p, q)| if p == q { 0.0 } else { develop::color_checker::de00(lab(p), lab(q)) }).collect();
    d.sort_by(f64::total_cmp);
    let above = a.iter().filter(|&&v| v > 1.0).count() as f64 / a.len() as f64;
    (d[((d.len() - 1) as f64 * 0.99) as usize], d[d.len() - 1], above)
}

pub fn run(args: &[String]) -> Result<()> {
    let path = Path::new(args.first().context("file missing")?);
    let runs = args.iter().position(|a| a == "--runs").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(5usize);
    let check = args.iter().any(|a| a == "--reference");
    let crops = args.iter().position(|a| a == "--crops").and_then(|i| args.get(i + 1)).cloned();
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    println!("file;path;settings;ms;de_p99;de_max;above1_%");
    let mut row = |what: &str, label: &str, ms: f64, cmp: Option<(f64, f64, f64)>| match cmp {
        Some((p, m, a)) => println!("{name};{what};{label};{ms:.1};{p:.4};{m:.3};{:.2}", a * 100.0),
        None => println!("{name};{what};{label};{ms:.1};;;"),
    };
    let is_x3f = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f"));
    if is_x3f {
        let session = develop::Session::open(path).map_err(|e| anyhow::anyhow!("{e}"))?;
        let cal = session.cal.clone();
        let base = session.ensure_spp(&Settings::default()).map_err(anyhow::Error::msg)?;
        let m = base.matrix(&cal);
        let preview = develop::session::Preview::from_spp(&base, m, 2400);
        let [w, h] = [base.counts.width, base.counts.height];
        let crop = [w / 3, h / 3, 1600.min(w / 2), 1000.min(h / 2)];
        for (label, s) in looks() {
            let (t, full) = time(runs, || develop::session::wide_from_base(&cal, &base, &s, None));
            let r = check.then(|| reference(|| develop::session::wide_from_base(&cal, &base, &s, None))).flatten();
            if let (Some(dir), Some(r), Some(f)) = (&crops, &r, &full) {
                save_crops(dir, &format!("{name}-full-{}", label.replace([' ', '.', '+'], "_")), r.width, &r.data, &f.data)?;
            }
            let c = r.zip(full.as_ref()).map(|(r, f)| compare(&r.data, &f.data));
            row("full image", label, t, c);
            let (t, part) = time(runs, || develop::session::wide_from_base(&cal, &base, &s, Some(crop)));
            let c = check.then(|| reference(|| develop::session::wide_from_base(&cal, &base, &s, Some(crop)))).flatten().zip(part.as_ref()).map(|(r, f)| compare(&r.data, &f.data));
            row("crop 100 %", label, t, c);
            let (t, pv) = time(runs, || preview.render_wide(&cal, &s).ok().flatten());
            let c = check.then(|| reference(|| preview.render_wide(&cal, &s).ok().flatten())).flatten().zip(pv.as_ref()).map(|(r, f)| compare(&r.data, &f.data));
            row("preview after release", label, t, c);
        }
        return Ok(());
    }
    let doc = rawdev::RawDoc::open(path, &|| true).map_err(anyhow::Error::msg)?.context("not a raw file")?;
    let s0 = Settings::default();
    drop(rawdev::color::render_preview_encoded(&doc, &s0));
    let full = doc.full_stage(&s0).map_err(anyhow::Error::msg)?;
    let crop = [full.w / 3, full.h / 3, 1600.min(full.w / 2), 1000.min(full.h / 2)];
    for (label, s) in looks() {
        let (t, pv) = time(runs, || rawdev::color::render_preview_encoded(&doc, &s).ok().flatten());
        let r = check.then(|| reference(|| rawdev::color::render_preview_encoded(&doc, &s).ok().flatten())).flatten();
        if let (Some(dir), Some(r), Some(f)) = (&crops, &r, &pv) {
            save_crops(dir, &format!("{name}-preview-{}", label.replace([' ', '.', '+'], "_")), r.width, &r.rgb, &f.rgb)?;
        }
        let c = r.zip(pv.as_ref()).map(|(r, f)| compare(&r.rgb, &f.rgb));
        row("preview after release", label, t, c);
        let (t, part) = time(runs, || rawdev::color::render_region_encoded(&doc, &s, crop).ok().flatten());
        let c = check.then(|| reference(|| rawdev::color::render_region_encoded(&doc, &s, crop).ok().flatten())).flatten().zip(part.as_ref()).map(|(r, f)| compare(&r.rgb, &f.rgb));
        row("crop 100 %", label, t, c);
        let (t, whole) = time(runs, || rawdev::color::render_full_encoded(&doc, &s).ok().flatten());
        let c = check.then(|| reference(|| rawdev::color::render_full_encoded(&doc, &s).ok().flatten())).flatten().zip(whole.as_ref()).map(|(r, f)| compare(&r.rgb, &f.rgb));
        row("full image", label, t, c);
        let (t, part) = time(runs, || doc.render_region(&s, crop).ok());
        let c = check.then(|| reference(|| doc.render_region(&s, crop).ok())).flatten().zip(part.as_ref()).map(|(r, f)| compare(&floats(&r), &floats(f)));
        row("crop 100 % 16 bit", label, t, c);
    }
    Ok(())
}
