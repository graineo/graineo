//! The view stage at half resolution of a large JPEG (`RawDoc::render_half`, weak computers below 50 %): against the
//! full resolution reduced to the same size (2 × 2 mean of the encoded values) it stays visually the same (ΔE00
//! reported, held to mean < 1 and 99th percentile < 3); computing it leaves a crop at 100 % bit-identical.
//!
//! Runs only with `GRAINEO_TEST_REDUCED_FILES=<file>[,…]` (large JPEG copies; no photos with people).

use std::path::PathBuf;

fn files() -> Vec<PathBuf> {
    std::env::var("GRAINEO_TEST_REDUCED_FILES").map(|v| v.split(',').map(PathBuf::from).filter(|p| p.is_file()).collect()).unwrap_or_default()
}

/// 2 × 2 mean of a 16-bit RGB image.
fn halve(img: &develop::Rgb16) -> Vec<u16> {
    let (w, h) = (img.width / 2, img.height / 2);
    let mut out = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let at = |xx: usize, yy: usize| img.data[(yy * img.width + xx) * 3 + c] as u32;
                out.push(((at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1) + 2) / 4) as u16);
            }
        }
    }
    out
}

#[test]
fn half_view_matches_the_reduced_full_resolution() {
    let files = files();
    if files.is_empty() {
        eprintln!("GRAINEO_TEST_REDUCED_FILES not set, skipped");
        return;
    }
    for p in &files {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let doc = rawdev::RawDoc::open_preview_for(p, &develop::Settings::default(), &|| true).unwrap().unwrap();
        if !doc.half_possible() {
            eprintln!("{name}: no half stage (not reduced), skipped");
            continue;
        }
        let mut plain = develop::Settings::default();
        (plain.raw.nr_luma, plain.raw.nr_color) = (0.0, 0.0);
        let [w, h] = doc.full_size;
        let region = [w / 3, h / 3, 900.min(w / 2), 700.min(h / 2)];
        let before = doc.render_region(&plain, region).unwrap();
        for (label, s) in [("default", develop::Settings::default()), ("noise reduction off", plain.clone())] {
            let t = std::time::Instant::now();
            let half = doc.render_half(&s).unwrap();
            let t_half = t.elapsed();
            let t = std::time::Instant::now();
            let full = doc.render_full(&s).unwrap();
            let t_full = t.elapsed();
            assert_eq!((half.width, half.height), (w / 2, h / 2), "{name}: size of the half stage");
            let reduced = halve(&full);
            let mut de: Vec<f64> = half.data.chunks_exact(3).zip(reduced.chunks_exact(3)).map(|(a, b)| develop::visual_equivalence::de00_srgb16(a, b)).collect();
            de.sort_by(|x, y| x.total_cmp(y));
            let mean = de.iter().sum::<f64>() / de.len() as f64;
            let p99 = de[de.len() * 99 / 100];
            eprintln!("{name} ({label}): half {}×{} in {t_half:.0?}, full in {t_full:.0?}; ΔE00 against full reduced: mean {mean:.3} p99 {p99:.3} max {:.2}", half.width, half.height, de[de.len() - 1]);
            assert!(mean < 1.0 && p99 < 3.0, "{name} ({label}): ΔE00 mean {mean:.3} p99 {p99:.3}");
        }
        // the crop at 100 % is the same as before the half stage was computed
        assert!(doc.render_region(&plain, region).unwrap().data == before.data, "{name}: crop at 100 % changed");
    }
}
