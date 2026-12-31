//! The look "Foveon 2003" ([`develop::RenderVariant`]) on the older Foveon cameras (Classic, e.g. SD15) must change the
//! finished picture measurably, for every noise slider state: the chain with the sliders (the base is computed again
//! with the noise steps away from the middle) is the same variant of the chain as the one without them.
//!
//! Runs only when `GRAINEO_TEST_CLASSIC_PHOTOS` lists Classic X3F files (separated by `:`); otherwise skipped.
//! Without `GRAINEO_DATA_DIR` the test program uses its own temporary data folder.

use develop::visual_equivalence::compare;
use develop::{RenderVariant, Settings};

/// Noise steps (luminance, colour) of Sigma's sliders: the middle (no chain with sliders) and others.
const NOISE: [(f64, f64); 3] = [(0.5, 0.5), (0.75, 0.5), (0.25, 0.25)];

/// ΔE00 mean between the standard and the variant of a photo at `nr`.
fn effect(path: &std::path::Path, nr: (f64, f64)) -> f64 {
    let standard = Settings { nr_luma: nr.0, nr_chroma: nr.1, sigma_engine: Some(develop::spp::SppEngine::Reference), ..Default::default() };
    let variant = Settings { variant: RenderVariant::Foveon2003, ..standard.clone() };
    let render = |s: &Settings| {
        let mut session = develop::Session::open_for(path, s).expect("open");
        session.ensure_spp(s).expect("base");
        session.render_full(s).expect("exact base")
    };
    let (a, b) = (render(&standard), render(&variant));
    compare(&a, &b).expect("comparison").de_mean
}

#[test]
fn the_variant_changes_classic_photos_at_every_noise_state() {
    let Some(list) = std::env::var_os("GRAINEO_TEST_CLASSIC_PHOTOS") else {
        eprintln!("GRAINEO_TEST_CLASSIC_PHOTOS not set, skipped");
        return;
    };
    let mut low = Vec::new();
    for path in std::env::split_paths(&list) {
        assert!(develop::quattro::is_classic(&path), "{}: not a Classic file", path.display());
        // the effect at the middle noise state is what the variant does without the chain with sliders
        let middle = effect(&path, NOISE[0]);
        for nr in NOISE {
            let de = effect(&path, nr);
            eprintln!("{} nr {nr:?}: ΔE00 mean {de:.3} (middle {middle:.3})", path.display());
            // the chain with sliders must not drop the variant's chain steps: about the effect of the middle state
            if de < 0.5 * middle {
                low.push(format!("{} nr {nr:?}: {de:.3} against {middle:.3}", path.display()));
            }
        }
    }
    assert!(low.is_empty(), "the variant lost its effect with the noise sliders:\n{}", low.join("\n"));
}

/// The intensity of the look acts on the older cameras: at 100 the picture differs from the one at 0 (the chain of the
/// variant without the added warmth and colour separation) by ΔE00 1.5 or more on cameras that keep a stored colour
/// calibration (SD15, DP1, DP1s, DP2, DP2x) - SD9/SD10/SD14 with automatic white balance take the stored neutral point
/// instead and get the colour separation only, so list those separately (`GRAINEO_TEST_CLASSIC_PHOTOS` is for the
/// first kind here).
#[test]
fn the_intensity_makes_the_look_visible_on_classic_photos() {
    let Some(list) = std::env::var_os("GRAINEO_TEST_CLASSIC_PHOTOS") else {
        eprintln!("GRAINEO_TEST_CLASSIC_PHOTOS not set, skipped");
        return;
    };
    let mut weak = Vec::new();
    for path in std::env::split_paths(&list) {
        let at = |amount: f32| {
            let s = Settings { variant: RenderVariant::Foveon2003, profile_amount: amount, sigma_engine: Some(develop::spp::SppEngine::Reference), ..Default::default() };
            let mut session = develop::Session::open_for(&path, &s).expect("open");
            session.ensure_spp(&s).expect("base");
            session.render_full(&s).expect("exact base")
        };
        let (zero, full) = (at(0.0), at(1.0));
        let de = compare(&zero, &full).expect("comparison").de_mean;
        eprintln!("{}: intensity 100 against 0: ΔE00 mean {de:.2}", path.display());
        if de < 1.5 {
            weak.push(format!("{}: {de:.2}", path.display()));
        }
    }
    assert!(weak.is_empty(), "the intensity changed too little:\n{}", weak.join("\n"));
}
