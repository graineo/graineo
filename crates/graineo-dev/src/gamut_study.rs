//! `gamut-study FILE… [--sat X] [--vib X] [--exp EV] [--out DIR]`: what the output gamut boundary does to saturated
//! colours of non-Sigma photos (Bayer/X-Trans/JPEG via crates/rawdev).
//!
//! The reference is the unclipped wide preview (extended linear sRGB, `rawdev::color::render_preview_wide`). For each
//! output space (sRGB, Display P3, Adobe RGB) the out-of-gamut pixels are brought inside in two ways and compared
//! with the reference in CIELab / Oklab:
//! - `clip`: the production behaviour – sRGB: negative components desaturated towards the luminance, then each
//!   channel clamped to [0, 1] (`rawdev::render::Params::pixel`); wide spaces: each channel clamped
//!   (`graineo_color::Space::encode`);
//! - `map`: hue-preserving prototype – chroma reduced at constant Oklab lightness and hue until the colour fits
//!   (bisection), lightness above white limited to white;
//! - `cam16` (sRGB only): the CAM16-UCS output gamut compressor of the film simulation
//!   (`spektrafilm_core::gamut_compression`), soft knee from 0.8 of the boundary, no lightness compression.
//!
//! `--out DIR` writes, for the sRGB target, both versions as PNG and a side-by-side crop of the region where they
//! differ most (left clip, middle map, right cam16). Measurement only; nothing in the app uses this.

use anyhow::{Context, Result};
use graineo_color::Space;
use rayon::prelude::*;

const SRGB_TO_XYZ: [[f64; 3]; 3] = [[0.4124564, 0.3575761, 0.1804375], [0.2126729, 0.7151522, 0.0721750], [0.0193339, 0.1191920, 0.9503041]];

fn mul(m: &[[f64; 3]; 3], p: [f64; 3]) -> [f64; 3] {
    m.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2])
}

/// CIELab (D65) of a linear sRGB value (extended values allowed).
fn lab(srgb: [f64; 3]) -> [f64; 3] {
    let xyz = mul(&SRGB_TO_XYZ, srgb);
    // white point = sRGB white (D65), as in color_chart::lab
    let wp = SRGB_TO_XYZ.map(|r| r[0] + r[1] + r[2]);
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(xyz[0] / wp[0]), f(xyz[1] / wp[1]), f(xyz[2] / wp[2]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Oklab of a linear sRGB value (Ottosson 2020).
fn oklab(c: [f64; 3]) -> [f64; 3] {
    let l = 0.4122214708 * c[0] + 0.5363325363 * c[1] + 0.0514459929 * c[2];
    let m = 0.2119034982 * c[0] + 0.6806995451 * c[1] + 0.1073969566 * c[2];
    let s = 0.0883024619 * c[0] + 0.2817188376 * c[1] + 0.6299787005 * c[2];
    let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

fn oklab_to_srgb(o: [f64; 3]) -> [f64; 3] {
    let l = o[0] + 0.3963377774 * o[1] + 0.2158037573 * o[2];
    let m = o[0] - 0.1055613458 * o[1] - 0.0638541728 * o[2];
    let s = o[0] - 0.0894841775 * o[1] - 1.2914855480 * o[2];
    let (l, m, s) = (l * l * l, m * m * m, s * s * s);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ]
}

fn inside(p: [f64; 3], eps: f64) -> bool {
    p.iter().all(|&v| v >= -eps && v <= 1.0 + eps)
}

fn hue(a: f64, b: f64) -> f64 {
    b.atan2(a).to_degrees()
}

fn dhue(h1: f64, h2: f64) -> f64 {
    let d = (h1 - h2).rem_euclid(360.0);
    if d > 180.0 { 360.0 - d } else { d }
}

/// Production clip in the target space `t` (linear values of that space).
fn clip(t: [f64; 3], desaturate_negative: bool) -> [f64; 3] {
    let mut s = t;
    if desaturate_negative {
        let y = 0.2126 * s[0] + 0.7152 * s[1] + 0.0722 * s[2];
        let mn = s[0].min(s[1]).min(s[2]);
        if mn < 0.0 && y > 0.0 {
            let f = y / (y - mn);
            s = s.map(|v| y + f * (v - y));
        }
    }
    s.map(|v| v.clamp(0.0, 1.0))
}

/// Hue-preserving prototype: constant Oklab L and hue, chroma reduced until the colour fits the target space.
fn map(srgb: [f64; 3], to_t: &[[f64; 3]; 3]) -> [f64; 3] {
    let t = mul(to_t, srgb);
    if inside(t, 0.0) {
        return t;
    }
    let o = oklab(srgb);
    // above white (or below black) even without chroma: white (black)
    let l = o[0].clamp(0.0, 1.0);
    let at = |k: f64| mul(to_t, oklab_to_srgb([l, k * o[1], k * o[2]]));
    if !inside(at(0.0), 1e-6) {
        return at(0.0).map(|v| v.clamp(0.0, 1.0));
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..24 {
        let k = 0.5 * (lo + hi);
        if inside(at(k), 0.0) { lo = k } else { hi = k }
    }
    at(lo).map(|v| v.clamp(0.0, 1.0))
}

/// The film simulation's CAM16-UCS compressor for sRGB, knee from 0.8 of the boundary, no lightness compression.
fn cam16() -> spektrafilm_core::gamut_compression::OutputGamutCompress {
    let p = spektrafilm_core::params::OutputGamutCompressParams { algorithm: "cam16ucs".into(), knee: [0.8, 1.0, 1.2], lightness_compression: None };
    spektrafilm_core::gamut_compression::OutputGamutCompress::build(&p, "sRGB")
}

#[derive(Default)]
struct Stats {
    n: usize,
    oog: usize,
    strong: usize,
    dh_lab: Vec<f64>,
    dh_ok: Vec<f64>,
    de: Vec<f64>,
}

impl Stats {
    fn line(&mut self, name: &str) -> String {
        let q = |v: &mut Vec<f64>, p: f64| {
            if v.is_empty() {
                return 0.0;
            }
            v.sort_by(|a, b| a.total_cmp(b));
            v[((v.len() - 1) as f64 * p).round() as usize]
        };
        let mean = |v: &Vec<f64>| if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 };
        let over5 = self.dh_lab.iter().filter(|&&d| d > 5.0).count() as f64 * 100.0 / self.dh_lab.len().max(1) as f64;
        format!(
            "{name:<5} Δh_Lab mean {:5.2}° p95 {:6.2}° max {:6.1}° (>5°: {over5:5.1} %) | Δh_Oklab mean {:5.2}° p95 {:6.2}° | ΔE00 to unclipped mean {:5.2} p95 {:5.2}",
            mean(&self.dh_lab),
            q(&mut self.dh_lab, 0.95),
            q(&mut self.dh_lab, 1.0),
            mean(&self.dh_ok),
            q(&mut self.dh_ok, 0.95),
            mean(&self.de),
            q(&mut self.de, 0.95),
        )
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let mut files = Vec::new();
    let (mut sat, mut vib, mut exp, mut out) = (0f32, 0f32, 0f64, None::<std::path::PathBuf>);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sat" => sat = it.next().context("--sat value")?.parse()?,
            "--vib" => vib = it.next().context("--vib value")?.parse()?,
            "--exp" => exp = it.next().context("--exp value")?.parse()?,
            "--out" => out = Some(it.next().context("--out folder")?.into()),
            f => files.push(f.to_string()),
        }
    }
    for f in &files {
        let Some(doc) = rawdev::RawDoc::open(std::path::Path::new(f), &|| true).map_err(|e| anyhow::anyhow!("{f}: {e}"))? else { continue };
        let mut s = develop::Settings::default();
        s.raw.lens = false;
        s.saturation = sat;
        s.vibrance = vib;
        s.exposure = exp;
        let Some(wide) = rawdev::color::render_preview_wide(&doc, &s, Space::Srgb).map_err(|e| anyhow::anyhow!("{f}: {e}"))? else {
            println!("{f}: no wide path");
            continue;
        };
        let (w, h) = (wide.width, wide.height);
        let px: Vec<[f64; 3]> = wide.rgb.chunks_exact(3).map(|p| [p[0] as f64, p[1] as f64, p[2] as f64]).collect();
        // check of the emulation: production sRGB preview against our clip of the wide version
        let prod = doc.render_preview(&s);
        let emu_diff = if prod.width == w && prod.height == h {
            let d: f64 = prod
                .data
                .par_chunks_exact(3)
                .zip(px.par_iter())
                .map(|(q, p)| {
                    let c = clip(*p, true);
                    (0..3).map(|i| (q[i] as f64 / 65535.0 - graineo_color::srgb_encode(c[i] as f32) as f64).abs()).fold(0.0, f64::max)
                })
                .sum();
            format!("{:.4}", d / px.len() as f64)
        } else {
            format!("sizes differ ({}×{})", prod.width, prod.height)
        };
        println!("{f}: {w}×{h}, sat {sat} vib {vib} exp {exp}; production sRGB vs. emulated clip, mean max-channel difference {emu_diff}");
        for space in [Space::Srgb, Space::DisplayP3, Space::AdobeRgb] {
            let to_t = graineo_color::matrix(Space::Srgb, space).map_err(|e| anyhow::anyhow!("{e}"))?;
            let from_t = graineo_color::matrix(space, Space::Srgb).map_err(|e| anyhow::anyhow!("{e}"))?;
            let res: Vec<Option<([f64; 3], [f64; 3], [f64; 3], [f64; 3], bool)>> = px
                .par_iter()
                .map(|&p| {
                    let t = mul(&to_t, p);
                    if inside(t, 0.001) {
                        return None;
                    }
                    let strong = !inside(t, 0.05);
                    let c = mul(&from_t, clip(t, space == Space::Srgb));
                    let m = mul(&from_t, map(p, &to_t));
                    Some((lab(p), lab(c), lab(m), m, strong))
                })
                .collect();
            let (mut sc, mut sm, mut sk) = (Stats { n: px.len(), ..Default::default() }, Stats::default(), Stats::default());
            let cam = (space == Space::Srgb).then(cam16);
            for (i, r) in res.iter().enumerate() {
                let Some((lr, lc, lm, m, strong)) = r else { continue };
                sc.oog += 1;
                if *strong {
                    sc.strong += 1;
                }
                let or = oklab(px[i]);
                let (oc, om) = (oklab(mul(&from_t, clip(mul(&to_t, px[i]), space == Space::Srgb))), oklab(*m));
                // hue only where the reference is clearly coloured
                if lr[1].hypot(lr[2]) > 10.0 {
                    sc.dh_lab.push(dhue(hue(lr[1], lr[2]), hue(lc[1], lc[2])));
                    sm.dh_lab.push(dhue(hue(lr[1], lr[2]), hue(lm[1], lm[2])));
                    sc.dh_ok.push(dhue(hue(or[1], or[2]), hue(oc[1], oc[2])));
                    sm.dh_ok.push(dhue(hue(or[1], or[2]), hue(om[1], om[2])));
                }
                sc.de.push(crate::color_chart::de00(*lr, *lc));
                sm.de.push(crate::color_chart::de00(*lr, *lm));
                if let Some(cam) = &cam {
                    let k = cam.compress(px[i]).map(|v| v.clamp(0.0, 1.0));
                    let (lk, ok) = (lab(k), oklab(k));
                    if lr[1].hypot(lr[2]) > 10.0 {
                        sk.dh_lab.push(dhue(hue(lr[1], lr[2]), hue(lk[1], lk[2])));
                        sk.dh_ok.push(dhue(hue(or[1], or[2]), hue(ok[1], ok[2])));
                    }
                    sk.de.push(crate::color_chart::de00(*lr, lk));
                }
            }
            println!(
                "  {:<16} outside: {:5.2} % of pixels (clearly, >5 %: {:5.2} %)",
                space.name(),
                sc.oog as f64 * 100.0 / sc.n as f64,
                sc.strong as f64 * 100.0 / sc.n as f64
            );
            if sc.oog > 0 {
                println!("    {}", sc.line("clip"));
                println!("    {}", sm.line("map"));
                if cam.is_some() {
                    println!("    {}", sk.line("cam16"));
                }
            }
            if let Some(cam) = &cam {
                // how much the whole picture changes against today's output (also inside the gamut: the soft knee)
                let whole = |f: &(dyn Fn([f64; 3]) -> [f64; 3] + Sync)| -> String {
                    let d: Vec<f64> = px.par_iter().map(|&p| crate::color_chart::de00(lab(clip(p, true)), lab(f(p)))).collect();
                    let n = d.len() as f64;
                    format!(
                        "mean ΔE00 {:.3}, pixels ΔE00 > 1: {:.2} %, > 3: {:.2} %, max {:.1}",
                        d.iter().sum::<f64>() / n,
                        d.iter().filter(|&&v| v > 1.0).count() as f64 * 100.0 / n,
                        d.iter().filter(|&&v| v > 3.0).count() as f64 * 100.0 / n,
                        d.iter().cloned().fold(0.0, f64::max)
                    )
                };
                println!("    whole picture vs. today: map   {}", whole(&|p| map(p, &to_t)));
                println!("    whole picture vs. today: cam16 {}", whole(&|p| cam.compress(p).map(|v| v.clamp(0.0, 1.0))));
            }
            if space == Space::Srgb {
                if let Some(dir) = &out {
                    write_images(dir, f, w, h, &px, &to_t)?;
                }
            }
        }
    }
    Ok(())
}

fn write_images(dir: &std::path::Path, f: &str, w: usize, h: usize, px: &[[f64; 3]], to_t: &[[f64; 3]; 3]) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let stem = std::path::Path::new(f).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let enc = |c: [f64; 3]| c.map(|v| (graineo_color::srgb_encode(v.clamp(0.0, 1.0) as f32) * 255.0).round() as u8);
    let a: Vec<[u8; 3]> = px.par_iter().map(|&p| enc(clip(p, true))).collect();
    let b: Vec<[u8; 3]> = px.par_iter().map(|&p| enc(map(p, to_t))).collect();
    let cam = cam16();
    let k: Vec<[u8; 3]> = px.par_iter().map(|&p| enc(cam.compress(p))).collect();
    let save = |name: &str, d: &[[u8; 3]], ww: usize, hh: usize| -> Result<()> {
        let flat: Vec<u8> = d.iter().flatten().copied().collect();
        image::RgbImage::from_raw(ww as u32, hh as u32, flat).context("image")?.save(dir.join(name))?;
        Ok(())
    };
    save(&format!("{stem}-clip.png"), &a, w, h)?;
    save(&format!("{stem}-map.png"), &b, w, h)?;
    save(&format!("{stem}-cam16.png"), &k, w, h)?;
    // crop where both differ most (sum of channel differences in 64-px blocks), 320 px around it
    let c = 320.min(w).min(h);
    let mut best = (0usize, 0usize, 0u64);
    for by in (0..h.saturating_sub(c) + 1).step_by(32) {
        for bx in (0..w.saturating_sub(c) + 1).step_by(32) {
            let mut sum = 0u64;
            for y in (by..by + c).step_by(4) {
                for x in (bx..bx + c).step_by(4) {
                    let (p, q) = (a[y * w + x], b[y * w + x]);
                    sum += (0..3).map(|i| (p[i] as i32 - q[i] as i32).unsigned_abs() as u64).sum::<u64>();
                }
            }
            if sum > best.2 {
                best = (bx, by, sum);
            }
        }
    }
    let mut crop = Vec::with_capacity(3 * c * c + 16 * c);
    for y in best.1..best.1 + c {
        crop.extend_from_slice(&a[y * w + best.0..y * w + best.0 + c]);
        crop.extend(std::iter::repeat_n([128u8; 3], 8));
        crop.extend_from_slice(&b[y * w + best.0..y * w + best.0 + c]);
        crop.extend(std::iter::repeat_n([128u8; 3], 8));
        crop.extend_from_slice(&k[y * w + best.0..y * w + best.0 + c]);
    }
    save(&format!("{stem}-crop-clip-map-cam16.png"), &crop, 3 * c + 16, c)?;
    println!("    images: {}/{stem}-*.png (crop at {}, {})", dir.display(), best.0, best.1);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The prototype leaves colours inside the target alone, brings the others inside and keeps their Oklab hue.
    #[test]
    fn map_keeps_inside_colours_and_oklab_hue() {
        let id = graineo_color::matrix(Space::Srgb, Space::Srgb).unwrap();
        assert_eq!(map([0.2, 0.5, 0.7], &id), [0.2, 0.5, 0.7]);
        for c in [[1.4, 0.9, -0.1], [0.1, 0.2, 1.3], [-0.05, 0.8, 0.1], [2.0, 2.0, 2.0]] {
            let m = map(c, &id);
            assert!(inside(m, 1e-9), "{c:?} → {m:?}");
            let (a, b) = (oklab(c), oklab(m));
            if b[1].hypot(b[2]) > 1e-3 {
                assert!(dhue(hue(a[1], a[2]), hue(b[1], b[2])) < 0.5, "{c:?}: hue kept");
            }
        }
        // per-channel clipping turns a bright yellow towards orange (the effect this tool measures)
        let y = [1.3, 1.05, 0.0];
        let (r, c) = (oklab(y), oklab(clip(y, true)));
        assert!(dhue(hue(r[1], r[2]), hue(c[1], c[2])) > 3.0);
    }
}
