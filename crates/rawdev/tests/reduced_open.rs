//! A finished image opened at a reduced size (`RawDoc::open_image`: a JPEG decoded with DCT scaling for the preview,
//! the whole image only when asked for, from the file read once) against opening it whole as before
//! (`GRAINEO_JPEG_FULL_OPEN=1`): the developed preview stays visually the same (ΔE00 reported, held to mean < 0.5 and
//! 99th percentile < 2), the full resolution and a crop of it are bit-identical, the size, orientation and HDR map are
//! the same. Formats the decoder cannot reduce (HEIC, TIFF, PNG, sizes not divisible by the scale, small images) open
//! as before.
//!
//! Runs only with `GRAINEO_TEST_REDUCED_FILES=<file>[,…]` (copies; no photos with people).

use std::path::PathBuf;

fn files() -> Vec<PathBuf> {
    std::env::var("GRAINEO_TEST_REDUCED_FILES").map(|v| v.split(',').map(PathBuf::from).filter(|p| p.is_file()).collect()).unwrap_or_default()
}

fn open(p: &std::path::Path, whole: bool) -> rawdev::RawDoc {
    // the comparison switch is read on opening (one test, opened one after the other)
    if whole {
        std::env::set_var("GRAINEO_JPEG_FULL_OPEN", "1");
    } else {
        std::env::remove_var("GRAINEO_JPEG_FULL_OPEN");
    }
    let d = rawdev::RawDoc::open_preview_for(p, &develop::Settings::default(), &|| true).unwrap().unwrap();
    std::env::remove_var("GRAINEO_JPEG_FULL_OPEN");
    d
}

#[test]
fn reduced_open_keeps_preview_and_full_resolution() {
    let files = files();
    if files.is_empty() {
        eprintln!("GRAINEO_TEST_REDUCED_FILES not set, skipped");
        return;
    }
    for p in &files {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let t = std::time::Instant::now();
        let new = open(p, false);
        let t_new = t.elapsed();
        let t = std::time::Instant::now();
        let old = open(p, true);
        let t_old = t.elapsed();
        assert_eq!(new.full_size, old.full_size, "{name}: size");
        assert_eq!(new.orientation, old.orientation, "{name}: orientation");
        assert_eq!(new.hdr().is_some(), old.hdr().is_some(), "{name}: HDR map");
        assert_eq!((new.preview.w, new.preview.h), (old.preview.w, old.preview.h), "{name}: preview size");
        let reduced = !new.holds_decoded_full();
        // the developed preview, with the default noise reduction and without
        let mut plain = develop::Settings::default();
        (plain.raw.nr_luma, plain.raw.nr_color) = (0.0, 0.0);
        let mut worst = (0.0f64, 0.0f64);
        for (label, s) in [("default", develop::Settings::default()), ("noise reduction off", plain)] {
            let (a, b) = (new.render_preview(&s), old.render_preview(&s));
            let mut de: Vec<f64> = a.data.chunks_exact(3).zip(b.data.chunks_exact(3)).map(|(p, q)| develop::visual_equivalence::de00_srgb16(p, q)).collect();
            de.sort_by(|x, y| x.total_cmp(y));
            let mean = de.iter().sum::<f64>() / de.len() as f64;
            let p99 = de[de.len() * 99 / 100];
            let max = de[de.len() - 1];
            eprintln!("{name}: opened {} in {t_new:.0?} (whole: {t_old:.0?}); preview ({label}) ΔE00 mean {mean:.3} p99 {p99:.3} max {max:.2}", if reduced { "reduced" } else { "whole (not reducible)" });
            worst = (worst.0.max(mean), worst.1.max(p99));
        }
        let s = develop::Settings::default();
        assert!(worst.0 < 0.5 && worst.1 < 2.0, "{name}: the preview changed visibly (ΔE00 mean {:.3}, p99 {:.3})", worst.0, worst.1);
        // the full resolution: bit-identical
        let [w, h] = new.full_size;
        let region = [w / 3, h / 3, 900.min(w / 2), 700.min(h / 2)];
        let (x, y) = (new.render_region(&s, region).unwrap(), old.render_region(&s, region).unwrap());
        assert!(x.data == y.data, "{name}: crop at full resolution differs");
        let (fa, fb) = (new.full_base().unwrap(), old.full_base().unwrap());
        assert!(fa.px.len() == fb.px.len() && fa.px.iter().zip(fb.px.iter()).all(|(p, q)| p.map(f32::to_bits) == q.map(f32::to_bits)), "{name}: full resolution differs");
    }
}
