//! A crop of the zoomed view rendered from a part of the detail stage computed on its own
//! (`RawDoc::render_region_in`, the planner's answer for weak computers) equals the crop rendered from the whole stage,
//! bit for bit – for a Bayer RAW and finished images, with and without lens correction, at random places, at the
//! edges and corners, sRGB and preserved gamut. On the processor (the card computes the whole stage; the planner asks
//! for parts only where it does not).
//!
//! Runs only with `GRAINEO_TEST_PART_FILES=<file>[,…]` (copies; no photos with people).

use std::path::PathBuf;

fn files() -> Vec<PathBuf> {
    std::env::var("GRAINEO_TEST_PART_FILES").map(|v| v.split(',').map(PathBuf::from).filter(|p| p.is_file()).collect()).unwrap_or_default()
}

#[test]
fn crops_from_a_part_equal_crops_from_the_whole_stage() {
    let files = files();
    if files.is_empty() {
        eprintln!("GRAINEO_TEST_PART_FILES not set, skipped");
        return;
    }
    // the processor computes (as on a weak computer without a card)
    pools::set_gpu_allowed(false);
    for path in &files {
        for lens in [false, true] {
            let mut s = develop::Settings::default();
            s.raw.lens = lens;
            let whole_doc = rawdev::RawDoc::open(path, &|| true).unwrap().unwrap();
            let [w, h] = whole_doc.full_size;
            let mut seed = 0x0dd5_eed5_u64 ^ (lens as u64);
            let mut rnd = |n: usize| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 11) as usize % n.max(1)
            };
            let mut regions = vec![[0, 0, 900, 600], [w - 700, h - 500, 700, 500], [w - 400, 0, 400, 900], [0, h - 300, 1200, 300]];
            for _ in 0..4 {
                let (rw, rh) = (200 + rnd(1400), 200 + rnd(1000));
                regions.push([rnd(w - rw), rnd(h - rh), rw, rh]);
            }
            assert!(whole_doc.part_possible(&s), "{}: a part is possible with default settings", path.display());
            for region in regions {
                // a fresh document per crop: the part is computed (the whole stage of these settings is not there)
                let doc = rawdev::RawDoc::open(path, &|| true).unwrap().unwrap();
                let part = [region[0].saturating_sub(150), region[1].saturating_sub(150), (region[2] + 300).min(w), (region[3] + 300).min(h)];
                let part = [part[0], part[1], part[2].min(w - part[0]), part[3].min(h - part[1])];
                let a = doc.render_region_in(&s, region, Some(part)).unwrap();
                assert!(!doc.full_ready(&s), "{}: no whole stage computed for a part", path.display());
                let a_wide = rawdev::color::render_region_encoded_in(&doc, &s, region, Some(part)).unwrap();
                let b = whole_doc.render_region(&s, region).unwrap();
                let b_wide = rawdev::color::render_region_encoded(&whole_doc, &s, region).unwrap();
                assert_eq!((a.width, a.height), (b.width, b.height));
                assert!(a.data == b.data, "{} lens {lens} {region:?}: crop from the part differs", path.display());
                match (a_wide, b_wide) {
                    (Some(x), Some(y)) => assert!(x.rgb.iter().zip(&y.rgb).all(|(p, q)| p.to_bits() == q.to_bits()), "{} lens {lens} {region:?}: wide crop differs", path.display()),
                    (None, None) => {}
                    _ => panic!("wide crop only on one side"),
                }
            }
            eprintln!("{} (lens {lens}): crops from parts equal the whole stage", path.display());
        }
    }
}
