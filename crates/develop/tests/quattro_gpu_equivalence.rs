//! The graphics card way of the Quattro chain (the app's default: from capture ISO 400 on the range filter of the
//! first stage and the reconstruction of the full resolution on the card, below that the range filter of the
//! preparation's first stage) against the bit-exact processor reference, by the
//! criterion "visually indistinguishable" ([`develop::visual_equivalence`]): finished image at full resolution, three
//! positions of the noise sliders (lowest, middle, highest).
//!
//! Runs only when `GRAINEO_TEST_QUATTRO_PHOTOS` lists Quattro X3F files (separated by `:`, any capture ISO) and a graphics card is there; otherwise skipped. Without `GRAINEO_DATA_DIR` the
//! test program uses its own temporary data folder.

use develop::visual_equivalence::{compare, Verdict, LIMITS};

#[test]
fn quattro_gpu_is_visually_indistinguishable() {
    let Some(list) = std::env::var_os("GRAINEO_TEST_QUATTRO_PHOTOS") else {
        eprintln!("GRAINEO_TEST_QUATTRO_PHOTOS not set, skipped");
        return;
    };
    if !develop::quattro_hi::gpu::available_for_test() {
        eprintln!("no graphics card, skipped");
        return;
    }
    let mut failed = Vec::new();
    for path in std::env::split_paths(&list) {
        assert!(develop::quattro::is_prepared(&path), "{}: not a Quattro file", path.display());
        for (luma, chroma) in [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)] {
            let s = develop::Settings { nr_luma: luma, nr_chroma: chroma, ..Default::default() };
            let (reference, _) = develop::spp::render_full(&path, &s, develop::SppEngine::Reference).expect("reference");
            let (test, used_gpu) = develop::spp::render_full(&path, &s, develop::SppEngine::Fast).expect("graphics card");
            assert!(used_gpu, "{}: the graphics card did not compute", path.display());
            let r = compare(&reference, &test).expect("comparison");
            let verdict = r.verdict(&LIMITS);
            eprintln!("{} NR {luma}/{chroma}: {} | {}", path.display(), verdict.name(), r.line());
            if verdict == Verdict::Visible {
                failed.push(format!("{} NR {luma}/{chroma}: {:?}", path.display(), r.violations(&LIMITS)));
            }
        }
    }
    assert!(failed.is_empty(), "visible differences:\n{}", failed.join("\n"));
}
