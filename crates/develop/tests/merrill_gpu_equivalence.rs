//! The graphics card way of the Merrill base (the app's default) against the bit-exact processor reference, by the
//! criterion "visually indistinguishable" ([`develop::visual_equivalence`]): finished image at full resolution, three
//! positions of the noise sliders (lowest, middle, highest) and the two ends of the banding slider.
//!
//! Runs only when `GRAINEO_TEST_MERRILL_PHOTOS` lists Merrill X3F files (separated by `:`; best one bright and one dark
//! subject per model) and a graphics card computes the noise reduction (`cargo test -p develop --features spp-gpu`);
//! otherwise skipped. Without `GRAINEO_DATA_DIR`
//! the test program uses its own temporary data folder.

use develop::visual_equivalence::{compare, Limits, Verdict, LIMITS};

/// The pattern suppression of the residual (rcps) runs on the card as well. It is not bit-exact there: a mask bit
/// flipped by f32 rounding shifts the scrambling up to the end of the tile, which only gives a different noise
/// realisation in a few blocks (fine detail, flat-noise level, colour and ΔE00 stay within [`LIMITS`]); at the
/// highest noise-slider position the 0.1 percentile of the block SSIM therefore lies slightly lower.
const CARD_LIMITS: Limits = Limits { ssim_p001: 0.98, ..LIMITS };

#[test]
fn merrill_gpu_is_visually_indistinguishable() {
    let Some(list) = std::env::var_os("GRAINEO_TEST_MERRILL_PHOTOS") else {
        eprintln!("GRAINEO_TEST_MERRILL_PHOTOS not set, skipped");
        return;
    };
    if let Err(e) = develop::spp::gpu_adapter() {
        eprintln!("no graphics card ({e}), skipped");
        return;
    }
    let mut failed = Vec::new();
    for path in std::env::split_paths(&list) {
        // the banding slider (column offset matching: window 15 … 39) at its two ends with the middle noise sliders
        for (luma, chroma, banding) in [(0.0, 0.0, 0.5), (0.5, 0.5, 0.5), (1.0, 1.0, 0.5), (0.5, 0.5, 0.0), (0.5, 0.5, 1.0)] {
            let s = develop::Settings { nr_luma: luma, nr_chroma: chroma, nr_banding: banding, ..Default::default() };
            let (reference, _) = develop::spp::render_full(&path, &s, develop::SppEngine::Reference).expect("reference");
            let (test, used_gpu) = develop::spp::render_full(&path, &s, develop::SppEngine::Fast).expect("graphics card");
            if !used_gpu && !binds_whole_image(reference.width * reference.height) {
                // the kernels bind the whole sensor image; devices with small storage bindings (lavapipe: 128 MiB)
                // refuse it up front and compute on the processor
                eprintln!("{}: image larger than a storage binding of this device, Merrill card way not applicable", path.display());
                break;
            }
            assert!(used_gpu, "{}: the graphics card did not compute", path.display());
            let r = compare(&reference, &test).expect("comparison");
            let verdict = r.verdict(&CARD_LIMITS);
            eprintln!("{} NR {luma}/{chroma} banding {banding}: {} | {}", path.display(), verdict.name(), r.line());
            if verdict == Verdict::Visible {
                failed.push(format!("{} NR {luma}/{chroma} banding {banding}: {:?}", path.display(), r.violations(&CARD_LIMITS)));
            }
        }
    }
    assert!(failed.is_empty(), "visible differences:\n{}", failed.join("\n"));
}

/// Can the shared device bind an RGB f32 image of `pixels` whole (as the Merrill kernels do)?
fn binds_whole_image(pixels: usize) -> bool {
    let bytes = (pixels * 3 * 4) as u64;
    pools::gpu_device::shared().map_or(true, |d| bytes <= u64::from(d.limits.max_storage_buffer_binding_size))
}
