//! The fast way of the Merrill base on the processor alone (no graphics card: Windows without a card, the browser) –
//! row offset fits over moments and the bilateral filter in f32 – against the bit-exact reference, by the criterion
//! "visually indistinguishable" ([`develop::visual_equivalence`]): finished image at full resolution, three positions
//! of the noise sliders.
//!
//! Runs only without the feature `spp-gpu` (`cargo test -p develop --test merrill_cpu_fast_equivalence`; with the
//! feature the graphics card computes the fast way, see `merrill_gpu_equivalence`) and when
//! `GRAINEO_TEST_MERRILL_PHOTOS` lists Merrill X3F files (separated by `,` or `:`); otherwise skipped. With
//! `X3F_SPP_TIMING=1` the stage times of both ways are printed.

use develop::visual_equivalence::{compare, Verdict, LIMITS};

#[test]
fn merrill_cpu_fast_is_visually_indistinguishable() {
    if cfg!(feature = "spp-gpu") {
        eprintln!("feature spp-gpu on (the graphics card computes the fast way), skipped");
        return;
    }
    let Ok(list) = std::env::var("GRAINEO_TEST_MERRILL_PHOTOS") else {
        eprintln!("GRAINEO_TEST_MERRILL_PHOTOS not set, skipped");
        return;
    };
    let mut failed = Vec::new();
    for path in list.split([',', ':']).filter(|p| !p.is_empty()).map(std::path::PathBuf::from) {
        for (luma, chroma) in [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)] {
            let s = develop::Settings { nr_luma: luma, nr_chroma: chroma, ..Default::default() };
            let clock = sysdirs::clock::Instant::now();
            let (reference, _) = develop::spp::render_full(&path, &s, develop::SppEngine::Reference).expect("reference");
            let reference_time = clock.elapsed();
            let clock = sysdirs::clock::Instant::now();
            let (test, used_gpu) = develop::spp::render_full(&path, &s, develop::SppEngine::Fast).expect("fast way");
            let fast_time = clock.elapsed();
            assert!(!used_gpu, "{}: the graphics card computed", path.display());
            let r = compare(&reference, &test).expect("comparison");
            let verdict = r.verdict(&LIMITS);
            eprintln!(
                "{} NR {luma}/{chroma}: {} | {} | render reference {:.0?}, fast {:.0?}",
                path.display(),
                verdict.name(),
                r.line(),
                reference_time,
                fast_time
            );
            if verdict == Verdict::Visible {
                failed.push(format!("{} NR {luma}/{chroma}: {:?}", path.display(), r.violations(&LIMITS)));
            }
        }
    }
    assert!(failed.is_empty(), "visible differences:\n{}", failed.join("\n"));
}
