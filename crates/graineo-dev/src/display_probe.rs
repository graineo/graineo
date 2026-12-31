//! `display-probe <file.x3f> <out-prefix> <x,y,w,h> [mode]`: renders one crop of a Sigma photo on each way the app
//! shows or writes it – the export (`render_full_fine`, cut), the 16-bit crop of the zoomed view (`render_region`) and
//! the wide-gamut crop (`wide_from_base`, clipped to 0 … 1) – writes them as PNGs and prints how far each lies from the
//! export (mean and maximum of the 8-bit difference, share of pixels more than 24 steps off).

use anyhow::{Context, Result};
use develop::session::Session;

fn save(path: &str, w: usize, h: usize, rgb: Vec<u8>) -> Result<()> {
    image::RgbImage::from_raw(w as u32, h as u32, rgb).context("size")?.save(path)?;
    Ok(())
}

fn diff(a: &[u8], b: &[u8]) -> (f64, u8, f64) {
    let d: Vec<u8> = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).collect();
    let mean = d.iter().map(|&v| v as f64).sum::<f64>() / d.len().max(1) as f64;
    let far = d.chunks(3).filter(|p| p.iter().any(|&v| v > 24)).count() as f64 / (d.len() / 3).max(1) as f64;
    (mean, d.iter().copied().max().unwrap_or(0), far)
}

pub fn run(args: &[String]) -> Result<()> {
    let file = args.first().context("file missing")?;
    let out = args.get(1).context("output prefix missing")?;
    let r: Vec<usize> = args.get(2).context("region missing")?.split(',').map(|v| v.parse()).collect::<Result<_, _>>()?;
    let region = [r[0], r[1], r[2], r[3]];
    let mut s = develop::Settings { color_mode: args.get(3).cloned(), ..Default::default() };
    s.exposure = 0.1;
    s.contrast = -0.18;
    s.highlight = -0.1;
    s.shadow = -0.11;
    let mut session = Session::open(file).map_err(|e| anyhow::anyhow!("{e}"))?;
    let base = session.ensure_spp(&s).map_err(anyhow::Error::msg)?;
    let full = session.render_full_fine(&s).expect("exact base");
    std::fs::write(format!("{out}-export.u16"), {let v: Vec<u16> = {
        let mut v = Vec::with_capacity(region[2] * region[3] * 3);
        for y in region[1]..region[1] + region[3] {
            v.extend_from_slice(&full.data[(y * full.width + region[0]) * 3..(y * full.width + region[0] + region[2]) * 3]);
        }
        v
    }; v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>()})?;
    let fw = full.width;
    let mut export = Vec::with_capacity(region[2] * region[3] * 3);
    let rgb = full.to_rgb8();
    for y in region[1]..region[1] + region[3] {
        export.extend_from_slice(&rgb[(y * fw + region[0]) * 3..(y * fw + region[0] + region[2]) * 3]);
    }
    save(&format!("{out}-export.png"), region[2], region[3], export.clone())?;
    let crop = session.render_region(&s, region).expect("exact base").to_rgb8();
    let (m, x, f) = diff(&export, &crop);
    println!("region 16-bit: mean {m:.2} max {x} far {:.3} %", f * 100.0);
    save(&format!("{out}-region.png"), region[2], region[3], crop)?;
    let own = session.render_full_own_fine(&s).to_rgb8();
    let mut o = Vec::with_capacity(region[2] * region[3] * 3);
    for y in region[1]..region[1] + region[3] {
        o.extend_from_slice(&own[(y * fw + region[0]) * 3..(y * fw + region[0] + region[2]) * 3]);
    }
    let (m, x, f) = diff(&export, &o);
    println!("own pipeline export: mean {m:.2} max {x} far {:.3} %", f * 100.0);
    save(&format!("{out}-own.png"), region[2], region[3], o)?;
    if let Some(w) = develop::session::wide_from_base(&session.cal, &base, &s, Some(region)) {
        let rgb: Vec<u8> = w.data.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
        let (m, x, f) = diff(&export, &rgb);
        let neg = w.data.iter().filter(|&&v| v < -0.02).count() as f64 / w.data.len() as f64;
        let above = w.data.iter().filter(|&&v| v > 1.02).count() as f64 / w.data.len() as f64;
        println!("region wide: mean {m:.2} max {x} far {:.3} %, values < 0: {:.2} %, > 1: {:.2} %", f * 100.0, neg * 100.0, above * 100.0);
        save(&format!("{out}-wide.png"), w.width, w.height, rgb)?;
        // the extended values themselves (little-endian f32, three per pixel) for numeric checks
        std::fs::write(format!("{out}-wide.f32"), w.data.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>())?;
    } else {
        println!("region wide: none");
    }
    Ok(())
}

/// `display-gamut <file> [saturation]`: the wide preview as the app shows it (Sigma: from the exact base; other raw
/// formats: the wide output stage) – share of pixels beyond Display P3, the lowest P3 component, and the same after
/// [`graineo_color::gamut::Limit`] (what reaches the texture).
pub fn gamut(args: &[String]) -> Result<()> {
    use graineo_color::Space;
    let file = args.first().context("file missing")?;
    let s = develop::Settings { saturation: args.get(1).and_then(|v| v.parse().ok()).unwrap_or(0.0), ..Default::default() };
    let data = if file.to_lowercase().ends_with(".x3f") {
        let session = Session::open(file).map_err(|e| anyhow::anyhow!("{e}"))?;
        let base = session.ensure_spp(&s).map_err(anyhow::Error::msg)?;
        let prev = develop::session::Preview::from_spp(&base, base.matrix(&session.cal), 2400);
        prev.render_wide(&session.cal, &s).map_err(anyhow::Error::msg)?.context("no wide output")?.data
    } else {
        let doc = rawdev::RawDoc::open(std::path::Path::new(file), &|| true).map_err(anyhow::Error::msg)?.context("not a raw file")?;
        rawdev::color::render_preview_encoded(&doc, &s).map_err(anyhow::Error::msg)?.context("no wide output")?.rgb
    };
    let m = graineo_color::matrix(Space::Srgb, Space::DisplayP3).map_err(anyhow::Error::msg)?;
    let limit = graineo_color::gamut::Limit::new(Space::DisplayP3);
    // what the display receives: before 1.9.2 the encoded values as they were, read by the surface with the mirrored
    // curve; now the texture conversion of the app (limit to P3 in linear light, mirrored encoding)
    let stat = |f: &dyn Fn([f32; 3]) -> [f32; 3]| {
        let (mut out, mut low) = (0usize, 0f32);
        for p in data.chunks_exact(3) {
            let q = graineo_color::pixel(m, f([p[0], p[1], p[2]]));
            let mn = q[0].min(q[1]).min(q[2]);
            out += (mn < -0.01) as usize;
            low = low.min(mn);
        }
        (out as f64 / (data.len() / 3) as f64 * 100.0, low)
    };
    let (o, l) = stat(&|p| p.map(graineo_color::srgb_decode_mirrored));
    let (o2, l2) = stat(&|p| limit.linear(p.map(graineo_color::srgb_decode)));
    let (o3, l3) = stat(&|p| p.map(graineo_color::srgb_decode));
    println!("{file}: on the surface before: beyond P3 {o:.2} % (lowest linear P3 component {l:.3}); colours computed: {o3:.2} % ({l3:.3}); now {o2:.2} % ({l2:.4})");
    Ok(())
}
