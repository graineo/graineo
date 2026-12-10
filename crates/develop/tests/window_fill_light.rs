//! A part of Sigma's Merrill base on a weak computer with Fill Light (decision of 10.12.2026, step 4): the part
//! carries the Fill Light map of the whole image from the preview (`SppBase::with_view_fill`) and serves crops with
//! Fill Light, where before only the whole base could. A view stage: reported is ΔE00 of the crop from the part against
//! the crop from the whole base (`GRAINEO_TEST_SCRATCH`: comparison image part | exact). Without Fill Light the crop
//! from the part stays bit-identical; the whole base never uses the preview's map.
//!
//! Runs only with `GRAINEO_TEST_WINDOW_X3F=<Merrill X3F>[,…]` (copies).

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn files() -> Vec<PathBuf> {
    std::env::var("GRAINEO_TEST_WINDOW_X3F").map(|v| v.split(',').map(PathBuf::from).filter(|p| p.is_file()).collect()).unwrap_or_default()
}

fn de(a: &develop::Rgb16, b: &develop::Rgb16) -> (f64, f64) {
    let mut d: Vec<f64> = a.data.chunks_exact(3).zip(b.data.chunks_exact(3)).map(|(p, q)| develop::visual_equivalence::de00_srgb16(p, q)).collect();
    d.sort_by(|x, y| x.total_cmp(y));
    (d.iter().sum::<f64>() / d.len() as f64, d[d.len() * 99 / 100])
}

#[test]
fn a_part_with_fill_light_from_the_preview() {
    let files = files();
    if files.is_empty() {
        eprintln!("GRAINEO_TEST_WINDOW_X3F not set, skipped");
        return;
    }
    pools::set_gpu_allowed(false);
    let cancel = AtomicBool::new(false);
    let scratch = std::env::var_os("GRAINEO_TEST_SCRATCH").map(PathBuf::from);
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let s0 = develop::Settings::default();
        let key = s0.spp_key(path);
        let whole = develop::spp::working_key(path, &key, &cancel).unwrap();
        let (w, h) = (whole.width, whole.height);
        let rect = [w / 3, h / 3, 1400.min(w / 2), 1000.min(h / 2)];
        let (part, at) = develop::spp::window_key(path, &key, rect, &cancel).unwrap();
        let session = develop::Session::open(path).unwrap();
        let window = develop::session::SppBase::window_of(key.clone(), part, path, [at[0], at[1]]).with_view_fill(session.view_fill());
        session.add_window(Arc::new(window));
        let base = Arc::new(develop::session::SppBase::new(key.clone(), whole, path));
        for fill in [0.0f32, 0.5, 1.0] {
            let s = develop::Settings { fill_light: fill, ..s0.clone() };
            let m = develop::region::margin(&s, [w, h]) + 1;
            let crop = [at[0] + m, at[1] + m, at[2] - 2 * m, at[3] - 2 * m];
            assert!(session.spp_ready_for(&s, crop), "{name} fill {fill}: the part serves the crop");
            let from_part = session.spp_for_region(&s, crop).unwrap();
            assert!(!from_part.is_whole());
            let a = develop::session::region_from_base(&session.cal, &from_part, &s, crop).unwrap();
            let b = develop::session::region_from_base(&session.cal, &base, &s, crop).unwrap();
            if fill == 0.0 {
                assert!(a.data == b.data, "{name}: without Fill Light the crop from the part is bit-identical");
                continue;
            }
            let (mean, p99) = de(&a, &b);
            eprintln!("{name} Fill Light {fill}: crop from the part (map from the preview) against the whole base ΔE00 mean {mean:.3} p99 {p99:.3}");
            assert!(mean < 2.0 && p99 < 6.0, "{name} fill {fill}: ΔE00 mean {mean:.3} p99 {p99:.3}");
            if let Some(dir) = &scratch {
                // comparison image part | exact as binary PPM (8 bit)
                let (cw, ch) = (a.width, a.height);
                let ow = cw * 2 + 8;
                let mut ppm = format!("P6\n{ow} {ch}\n255\n").into_bytes();
                for y in 0..ch {
                    let row = |src: &develop::Rgb16| src.data[y * cw * 3..(y + 1) * cw * 3].iter().map(|v| (v >> 8) as u8).collect::<Vec<u8>>();
                    ppm.extend(row(&a));
                    ppm.extend(std::iter::repeat_n(0u8, 8 * 3));
                    ppm.extend(row(&b));
                }
                let _ = std::fs::create_dir_all(dir);
                std::fs::write(dir.join(format!("{name}-fill-{fill}.ppm")), ppm).unwrap();
            }
        }
        // the whole base keeps its own map: a crop of it with Fill Light is not changed by the part
        let s = develop::Settings { fill_light: 1.0, ..s0.clone() };
        let full = develop::session::full_from_base(&session.cal, &base, &s).unwrap();
        let again = develop::session::full_from_base(&session.cal, &Arc::new(develop::session::SppBase::new(key.clone(), base.counts.clone(), path)), &s).unwrap();
        assert!(full.data == again.data);
    }
}
