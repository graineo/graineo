//! `graineo-dev detail-stats <file> [--json '<settings>'] [--dng <scratch.dng>]`: checks the shared sharpening
//! statistics ([`develop::detail_stats`]) on one photo, before (every rendering measures on itself) and after (one
//! measurement on the canonical preview, carried to each scale):
//! - preview against the export reduced to the preview size (RMS of the luminance, ΔE00 mean),
//! - two crops at full resolution against the same region of the export (inner part, RMS, ΔE00 mean / max),
//! - the export after against before (how much the shared values change an export),
//! - the statistics carried to full resolution against the ones measured on the full image (sharpening off), and the
//!   time of one measurement and of the canonical preview that produces it.
//!
//! X3F photos go through the Sigma session (Sigma's exact base when the settings use it), other files through the RAW
//! document. `--dng <path>` additionally writes the X3F as linear DNG to `path` and runs the RAW document path on it
//! (a noisy Foveon photo as a test of the RAW path). Default settings: sharpening 1, halo-free, noise threshold Auto;
//! `--classic` checks the classic method with the threshold.

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use develop::detail_stats::{self as ds, DetailStats};
use develop::{Rgb16, Settings};

use crate::look_kernels::de_stats;

/// The renderings one photo needs for the comparison.
trait Photo {
    /// Canonical preview (whole image at the measuring size).
    fn preview(&mut self, s: &Settings) -> Result<Rgb16>;
    fn export(&mut self, s: &Settings) -> Result<Rgb16>;
    fn region(&mut self, s: &Settings, r: [usize; 4]) -> Result<Rgb16>;
    fn size(&self) -> [usize; 2];
    fn source(&self, s: &Settings) -> u64;
}

struct Sigma {
    session: develop::Session,
}

impl Sigma {
    fn spp(&mut self, s: &Settings) -> Option<std::sync::Arc<develop::session::SppBase>> {
        let s = s.effective();
        develop::Session::uses_spp(&s).then(|| self.session.ensure_spp(&s).ok()).flatten()
    }
}

impl Photo for Sigma {
    fn preview(&mut self, s: &Settings) -> Result<Rgb16> {
        let cal = self.session.cal.clone();
        Ok(match self.spp(s) {
            Some(b) => develop::session::Preview::from_spp(&b, b.matrix(&cal), ds::MEASURE_EDGE).render(&cal, s),
            None => {
                let (lin, f) = self.session.preview_linear(ds::MEASURE_EDGE);
                develop::session::Preview::developed_at(lin, f, &cal, s, &self.session.path.clone()).render(&cal, s)
            }
        })
    }
    fn export(&mut self, s: &Settings) -> Result<Rgb16> {
        Ok(self.session.render_full(s).expect("exact base"))
    }
    fn region(&mut self, s: &Settings, r: [usize; 4]) -> Result<Rgb16> {
        Ok(self.session.render_region(s, r).expect("exact base"))
    }
    fn size(&self) -> [usize; 2] {
        self.session.size()
    }
    fn source(&self, s: &Settings) -> u64 {
        let spp = develop::Session::uses_spp(&s.effective());
        ds::source_id(&self.session.path, u8::from(spp))
    }
}

struct Raw {
    doc: rawdev::RawDoc,
}

impl Photo for Raw {
    fn preview(&mut self, s: &Settings) -> Result<Rgb16> {
        Ok(self.doc.render_preview(s))
    }
    fn export(&mut self, s: &Settings) -> Result<Rgb16> {
        self.doc.render_full(s).map_err(anyhow::Error::msg)
    }
    fn region(&mut self, s: &Settings, r: [usize; 4]) -> Result<Rgb16> {
        self.doc.render_region(s, r).map_err(anyhow::Error::msg)
    }
    fn size(&self) -> [usize; 2] {
        self.doc.full_size
    }
    fn source(&self, _: &Settings) -> u64 {
        ds::source_id(&self.doc.path, 0)
    }
}

fn luma(img: &Rgb16) -> Vec<f32> {
    img.data.chunks(3).map(|p| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 65535.0).collect()
}

fn rms(a: &[f32], b: &[f32]) -> f64 {
    (a.iter().zip(b).map(|(x, y)| ((x - y) as f64).powi(2)).sum::<f64>() / a.len().max(1) as f64).sqrt()
}

/// The export reduced to `w` × `h`: mean of whole blocks where the size divides, else a triangle filter.
fn reduce(img: &Rgb16, w: usize, h: usize) -> Rgb16 {
    let f = img.width / w.max(1);
    if f >= 1 && img.width / f == w && img.height / f == h {
        let mut data = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    let mut s = 0u64;
                    for k in 0..f * f {
                        s += img.data[((y * f + k / f) * img.width + x * f + k % f) * 3 + c] as u64;
                    }
                    data[(y * w + x) * 3 + c] = (s / (f * f) as u64) as u16;
                }
            }
        }
        return Rgb16 { width: w, height: h, data };
    }
    let b = image::ImageBuffer::<image::Rgb<u16>, _>::from_raw(img.width as u32, img.height as u32, img.data.clone()).expect("buffer");
    let r = image::imageops::resize(&b, w as u32, h as u32, image::imageops::FilterType::Triangle);
    Rgb16 { width: w, height: h, data: r.into_raw() }
}

fn crop(img: &Rgb16, [x, y, w, h]: [usize; 4]) -> Rgb16 {
    let mut data = Vec::with_capacity(w * h * 3);
    for yy in y..y + h {
        data.extend_from_slice(&img.data[(yy * img.width + x) * 3..(yy * img.width + x + w) * 3]);
    }
    Rgb16 { width: w, height: h, data }
}

struct Run {
    preview: Rgb16,
    export: Rgb16,
    crops: Vec<Rgb16>,
}

fn run_mode(p: &mut dyn Photo, s: &Settings, regions: &[[usize; 4]], local: bool) -> Result<Run> {
    ds::force_local(local);
    let preview = p.preview(s)?;
    let export = p.export(s)?;
    let crops = regions.iter().map(|r| p.region(s, *r)).collect::<Result<Vec<_>>>()?;
    Ok(Run { preview, export, crops })
}

fn report(name: &str, r: &Run, regions: &[[usize; 4]]) {
    let red = reduce(&r.export, r.preview.width, r.preview.height);
    let (m, p95, _) = de_stats(&r.preview.data, &red.data);
    println!("  {name}: preview vs reduced export  RMS {:.5}  ΔE00 mean {m:.3} p95 {p95:.3}", rms(&luma(&r.preview), &luma(&red)));
    const B: usize = 24;
    for (i, (c, reg)) in r.crops.iter().zip(regions).enumerate() {
        let inner = [B, B, c.width - 2 * B, c.height - 2 * B];
        let a = crop(c, inner);
        let e = crop(&r.export, [reg[0] + B, reg[1] + B, inner[2], inner[3]]);
        let (m, _, mx) = de_stats(&a.data, &e.data);
        println!("  {name}: crop {i} {:?} vs export  RMS {:.6}  ΔE00 mean {m:.4} max {mx:.3}", reg, rms(&luma(&a), &luma(&e)));
    }
}

pub fn run(file: &str, args: &[String]) -> Result<()> {
    let value = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    let mut s: Settings = match value("--json") {
        Some(j) => serde_json::from_str(&j).context("settings JSON")?,
        None => Settings::default(),
    };
    if value("--json").is_none() {
        s.sharpen = 1.0;
        s.sharpen_noise = develop::detail_sharpen::NOISE_AUTO;
        s.sharpen_method = if args.iter().any(|a| a == "--classic") { develop::detail_sharpen::Method::Classic } else { develop::detail_sharpen::Method::HaloFree };
    }
    let x3f = file.to_ascii_lowercase().ends_with(".x3f");
    let mut photos: Vec<(String, Box<dyn Photo>)> = Vec::new();
    if x3f {
        let mut session = develop::Session::open(file).with_context(|| format!("opening {file}"))?;
        if let Some(dng) = value("--dng") {
            let t = Instant::now();
            develop::export::export_with(&mut session, &s, develop::export::Format::Dng, develop::export::Engine::Spp, Path::new(&dng))?;
            println!("linear DNG written in {:.1} s: {dng}", t.elapsed().as_secs_f64());
        }
        photos.push(("sigma".into(), Box::new(Sigma { session })));
        if let Some(dng) = value("--dng") {
            let doc = rawdev::RawDoc::open(Path::new(&dng), &|| true).map_err(anyhow::Error::msg)?.context("RAW document")?;
            photos.push(("raw path (DNG)".into(), Box::new(Raw { doc })));
        }
    } else {
        let doc = rawdev::RawDoc::open(Path::new(file), &|| true).map_err(anyhow::Error::msg)?.context("RAW document")?;
        photos.push(("raw path".into(), Box::new(Raw { doc })));
    }
    for (name, p) in photos.iter_mut() {
        let [w, h] = p.size();
        println!("{name}: {w}×{h}, method {:?}, threshold {}", s.sharpen_method, s.sharpen_noise);
        let (cw, ch) = (800.min(w / 3), 600.min(h / 3));
        let regions = [[(w - cw) / 2, (h - ch) / 2, cw, ch], [w / 10, h / 8, cw * 3 / 4, ch * 3 / 4]];
        let before = run_mode(p.as_mut(), &s, &regions, true)?;
        // after: nothing stored yet for this state; the first preview measures (timed)
        let t = Instant::now();
        let after_preview = {
            ds::force_local(false);
            p.preview(&s)?
        };
        let t_preview = t.elapsed();
        let mut after = run_mode(p.as_mut(), &s, &regions, false)?;
        after.preview = after_preview;
        report("before", &before, &regions);
        report("after ", &after, &regions);
        let (m, p99, _, mx) = crate::look_kernels::de_stats_q(&before.export.data, &after.export.data, 0.99);
        println!("  export after vs before: ΔE00 mean {m:.4} p99 {p99:.3} max {mx:.3}");
        // statistics: carried to full resolution vs measured on the full image without sharpening
        let eff = s.effective();
        let st = ds::lookup(p.source(&s), &eff).context("no stored statistics after the preview")?;
        let plain = Settings { sharpen: 0.0, ..s.clone() };
        ds::force_local(true);
        let full = p.export(&plain)?;
        ds::force_local(false);
        let fl = luma(&full);
        let t = Instant::now();
        let truth = DetailStats::measure(&fl, full.width, full.height, 1.0);
        let t_full = t.elapsed();
        let pl = luma(&p.preview(&plain)?);
        let t = Instant::now();
        let _ = DetailStats::measure(&pl, after.preview.width, after.preview.height, st.scale);
        let t_measure = t.elapsed();
        let (a, b) = st.noise_at(1.0);
        let sig = |a: f32, b: f32| ((a * 0.35 + b).max(0.0)).sqrt();
        println!(
            "  stats at scale {:.2}: σ(0.35) {:.5}, κ {:.4}, octave steps var {:.3} κ {:.3}",
            st.scale,
            sig(st.a, st.b),
            st.kappa,
            st.var_step,
            st.kappa_step
        );
        println!(
            "  carried to full res: σ(0.35) {:.5}, κ {:.4};  measured on the full image: σ(0.35) {:.5}, κ {:.4}",
            sig(a, b),
            st.kappa_at(1.0),
            sig(truth.a, truth.b),
            truth.kappa
        );
        println!(
            "  time: measurement on the preview {:.1} ms (on the full image {:.1} ms), first preview incl. measurement {:.0} ms",
            t_measure.as_secs_f64() * 1e3,
            t_full.as_secs_f64() * 1e3,
            t_preview.as_secs_f64() * 1e3
        );
    }
    Ok(())
}
