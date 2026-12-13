//! A finished image opened fresh starts neutral (`Settings::finished_start`, decision of 10.12.2026): view and export
//! show the file – up to the colour conversion and rounding. The source is a synthetic JPEG (gradients, fine noise,
//! saturated patches), plus `GRAINEO_TEST_NEUTRAL_FILES` where set (sRGB JPEG copies – the comparison decodes the
//! file without its profile; no photos with people).
//! Measured against the file as the app decodes it: the view is held to ΔE00 mean < 0.05 and p99 < 0.1 (measured 0.000
//! to 0.001 – rounding only); the export to mean < 0.5 and p99 < 2 (it passes a JPEG encoding at quality 95 and, for a
//! Display P3 file, the conversion to sRGB with its gamut clipping; measured mean 0.03–0.43, p99 0.41–1.54).

use std::path::{Path, PathBuf};

fn synthetic(dir: &Path) -> PathBuf {
    let (w, h) = (640u32, 420u32);
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let n = (seed >> 60) as i32 - 8;
        let c = |v: i32| (v + n).clamp(0, 255) as u8;
        if y < h / 3 {
            image::Rgb([c((x * 255 / w) as i32), c((y * 3 * 255 / h) as i32), c(128)])
        } else if y < 2 * h / 3 {
            let k = (x / 80) as usize % 6;
            let p = [[220, 30, 30], [30, 200, 40], [30, 40, 220], [240, 220, 30], [200, 40, 200], [250, 250, 250]][k];
            image::Rgb([c(p[0]), c(p[1]), c(p[2])])
        } else {
            let v = (x * 255 / w) as i32;
            image::Rgb([c(v), c(v), c(v)])
        }
    });
    let p = dir.join("synthetic.jpg");
    let mut out = std::fs::File::create(&p).unwrap();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95).encode_image(&img).unwrap();
    p
}

fn de(a: &[u16], b: &[u16]) -> (f64, f64) {
    let mut d: Vec<f64> = a.chunks_exact(3).zip(b.chunks_exact(3)).map(|(p, q)| develop::visual_equivalence::de00_srgb16(p, q)).collect();
    d.sort_by(|x, y| x.total_cmp(y));
    (d.iter().sum::<f64>() / d.len() as f64, d[d.len() * 99 / 100])
}

/// The file as the app decodes it (the system's decoder, its profile converted to sRGB), sRGB-encoded in 16 bit – the
/// reference both sides are measured against (two JPEG decoders differ in chroma upsampling by more than the
/// development does).
fn decoded16(p: &Path) -> (usize, usize, Vec<u16>, u32) {
    let (w, h, px, o) = library::imageio::linear_full(p).unwrap();
    let enc = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let e = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (e * 65535.0).round() as u16
    };
    (w, h, px.iter().flat_map(|p| p.map(enc)).collect(), o)
}

/// The decoded file turned upright by its EXIF orientation (1, 3, 6, 8), as the export writes it.
fn upright(w: usize, h: usize, d: &[u16], o: u32) -> (usize, usize, Vec<u16>) {
    let (ow, oh) = if matches!(o, 6 | 8) { (h, w) } else { (w, h) };
    let mut out = vec![0u16; d.len()];
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match o {
                3 => (w - 1 - x, h - 1 - y),
                6 => (y, h - 1 - x),
                8 => (w - 1 - y, x),
                _ => (x, y),
            };
            out[(y * ow + x) * 3..(y * ow + x) * 3 + 3].copy_from_slice(&d[(sy * w + sx) * 3..(sy * w + sx) * 3 + 3]);
        }
    }
    (ow, oh, out)
}

#[test]
fn a_fresh_finished_image_shows_the_file() {
    // decoded as the program does (the library's host; without it the engine's own decoder of the browser)
    rawdev::host::set(std::sync::Arc::new(library::engine_host::LibraryHost));
    let dir = std::env::temp_dir().join(format!("graineo-finished-neutral-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = vec![synthetic(&dir)];
    files.extend(std::env::var("GRAINEO_TEST_NEUTRAL_FILES").map(|v| v.split(',').map(PathBuf::from).filter(|p| p.is_file()).collect::<Vec<_>>()).unwrap_or_default());
    let s = develop::Settings::default().finished_start();
    for p in &files {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let (w, h, src, o) = decoded16(p);
        let doc = rawdev::RawDoc::open_for(p, &s, &|| true).unwrap().unwrap();
        let view = doc.render_full(&s).unwrap();
        assert_eq!((view.width, view.height), (w, h), "{name}");
        let (mean, p99) = de(&view.data, &src);
        eprintln!("{name}: view against the file ΔE00 mean {mean:.3} p99 {p99:.3}");
        assert!(mean < 0.05 && p99 < 0.1, "{name}: view ΔE00 mean {mean:.3} p99 {p99:.3}");
        let out = dir.join(format!("{name}-export.jpg"));
        rawdev::export::export_color(&doc, &s, develop::export::Format::Jpeg { quality: 95 }, &out, graineo_color::Space::Srgb).unwrap();
        let (ew, eh, exported, _) = decoded16(&out);
        let (uw, uh, up) = upright(w, h, &src, o);
        assert_eq!((ew, eh), (uw, uh), "{name}: size of the export");
        let (mean, p99) = de(&exported, &up);
        eprintln!("{name}: export (JPEG 95) against the file ΔE00 mean {mean:.3} p99 {p99:.3}");
        assert!(mean < 0.5 && p99 < 2.0, "{name}: export ΔE00 mean {mean:.3} p99 {p99:.3}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
