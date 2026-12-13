//! Parts of the detail stage on weak computers with edited photos (decision of 10.12.2026, step 4): the whole-image
//! companions of a part come from the preview – the luminance map of shadows/highlights (its smooth part), dehaze and
//! tone equalizer as before – and the noise brake's base layer from the part's own pixels. A view stage: reported is
//! ΔE00 of the crop from a part against the crop from the whole stage (`GRAINEO_TEST_SCRATCH`: a comparison image
//! part | exact per case). The export (the whole image) stays bit-identical, whatever parts were computed before.
//!
//! Runs only with `GRAINEO_TEST_PART_FILES=<file>[,…]` (copies; no photos with people).

use develop::Settings;
use std::path::PathBuf;

fn files() -> Vec<PathBuf> {
    std::env::var("GRAINEO_TEST_PART_FILES").map(|v| v.split(',').map(PathBuf::from).filter(|p| p.is_file()).collect()).unwrap_or_default()
}

fn de(a: &develop::Rgb16, b: &develop::Rgb16) -> (f64, f64) {
    let mut d: Vec<f64> = a.data.chunks_exact(3).zip(b.data.chunks_exact(3)).map(|(p, q)| develop::visual_equivalence::de00_srgb16(p, q)).collect();
    d.sort_by(|x, y| x.total_cmp(y));
    (d.iter().sum::<f64>() / d.len() as f64, d[d.len() * 99 / 100])
}

#[test]
fn parts_with_companions_from_the_preview() {
    let files = files();
    if files.is_empty() {
        eprintln!("GRAINEO_TEST_PART_FILES not set, skipped");
        return;
    }
    pools::set_gpu_allowed(false);
    let scratch = std::env::var_os("GRAINEO_TEST_SCRATCH").map(PathBuf::from);
    let cases: [(&str, fn(&mut Settings)); 8] = [
        ("shadows +60 highlights -60", |s| (s.shadow, s.highlight) = (0.6, -0.6)),
        // older processes: shadows/highlights through the luminance map (its smooth part from the preview)
        ("shadows/highlights, process 1", |s| (s.process, s.shadow, s.highlight) = (develop::process::LEGACY, 0.6, -0.6)),
        ("shadows/highlights, process 2", |s| (s.process, s.shadow, s.highlight) = (develop::process::MODERN, 0.6, -0.6)),
        ("dehaze 40", |s| s.dehaze = 0.4),
        ("fill light +1", |s| s.fill_light = 1.0),
        ("tone equalizer +1 EV", |s| s.tone_eq.amount = 1.0),
        ("noise brake, exposure +1", |s| (s.noise_brake, s.exposure) = (develop::NoiseBrake::ColorGrain, 1.0)),
        ("all together", |s| {
            (s.shadow, s.highlight, s.dehaze) = (0.6, -0.6, 0.4);
            s.tone_eq.amount = 1.0;
            (s.noise_brake, s.exposure) = (develop::NoiseBrake::ColorGrain, 0.5);
        }),
    ];
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        for (label, edit) in cases {
            let mut s = Settings::default();
            edit(&mut s);
            let exact = rawdev::RawDoc::open(path, &|| true).unwrap().unwrap();
            assert!(exact.part_possible(&s), "{name} {label}: a part is possible");
            let [w, h] = exact.full_size;
            let region = [w / 3, h / 3, 1200.min(w / 3), 800.min(h / 3)];
            let part = [region[0] - 150, region[1] - 150, region[2] + 300, region[3] + 300];
            // a weak computer's document: the part with the companions from the preview
            let doc = rawdev::RawDoc::open(path, &|| true).unwrap().unwrap();
            let a = doc.render_region_in(&s, region, Some(part)).unwrap();
            assert!(!doc.full_ready(&s), "{name} {label}: no whole stage for a part");
            let b = exact.render_region(&s, region).unwrap();
            let (mean, p99) = de(&a, &b);
            eprintln!("{name} {label}: crop from a part against the whole stage ΔE00 mean {mean:.3} p99 {p99:.3}");
            assert!(mean < 1.0 && p99 < 4.0, "{name} {label}: ΔE00 mean {mean:.3} p99 {p99:.3}");
            if let Some(dir) = &scratch {
                let (cw, ch) = (a.width, a.height);
                let mut img = image::RgbImage::new((cw * 2 + 8) as u32, ch as u32);
                for (i, src) in [&a, &b].into_iter().enumerate() {
                    for y in 0..ch {
                        for x in 0..cw {
                            let p = &src.data[(y * cw + x) * 3..(y * cw + x) * 3 + 3];
                            img.put_pixel((i * (cw + 8) + x) as u32, y as u32, image::Rgb([(p[0] >> 8) as u8, (p[1] >> 8) as u8, (p[2] >> 8) as u8]));
                        }
                    }
                }
                let _ = std::fs::create_dir_all(dir);
                img.save(dir.join(format!("{name}-{}.png", label.replace([' ', '/', ','], "_")))).unwrap();
            }
            // the export after the parts: bit-identical to a fresh document
            let after = doc.render_full(&s).unwrap();
            let fresh = rawdev::RawDoc::open(path, &|| true).unwrap().unwrap().render_full(&s).unwrap();
            assert!(after.data == fresh.data, "{name} {label}: export changed by the parts");
        }
    }
}
