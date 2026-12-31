//! The way of computing: one value for every stage that has a fast graphics-card path next to its processor
//! reference.
//!
//! [`mode`] is `Fast` by default and `Reference` with `GRAINEO_EXEC=reference` (`scripts/check.sh`): every stage below
//! then computes on the processor, bit-exact across machines. Each stage asks [`stage`] at one place; whether the card
//! is usable at all (setting "use graphics card", device lost, software rendering) stays the stage's own question
//! ([`crate::gpu_allowed`]).
//!
//! The per-stage switches remain as measuring aids only: when set, they override the mode for their stage.
//!
//! | Stage | Fast default | Override (measuring aid) |
//! |---|---|---|
//! | [`Stage::SigmaOut`] | card (since 1.9.3) | `GRAINEO_SIGMA_OUT_GPU=0`/`1` |
//! | [`Stage::ClassicChain`] | processor | `GRAINEO_CLASSIC_GPU=1`/`0` |
//! | [`Stage::Geometry`] | card | `GRAINEO_GEOMETRY_GPU=0`/`1` |
//! | [`Stage::Analysis`] | card | `GRAINEO_ANALYSIS_GPU=0`/`1` |
//! | [`Stage::QuattroHi`] | card | `GRAINEO_QUATTRO_GPU=0`/`1` |
//! | [`Stage::QuattroGrid`] | processor | `GRAINEO_QUATTRO_GRID_GPU=1`/`0` |
//! | [`Stage::Look`] | card | `GRAINEO_LOOK_GPU=0`/`1` |
//! | [`Stage::Resize`] | processor | `GRAINEO_RESIZE_GPU=1`, `GRAINEO_RESIZE_CPU` (processor, wins) |
//! | [`Stage::Film`] | card | `GRAINEO_FILM_CPU` (set: processor) |
//! | [`Stage::RawDemosaic`] | card | `GRAINEO_GPU_DEMOSAIC=0`/`1` |
//! | [`Stage::RawFusion`] | card | `GRAINEO_GPU_FUSION=0`/`1` |
//! | [`Stage::Aesthetic`] | card | `GRAINEO_AESTHETIC_GPU=0`/`1` |
//! | [`Stage::AiDenoise`] | card | `GRAINEO_AI_DENOISE_GPU=0`/`1` |
//! | [`Stage::SceneClasses`] | card | `GRAINEO_SCENE_CLASSES_GPU=0`/`1` |
//! | [`Stage::Depth`] | card | `GRAINEO_DEPTH_GPU=0`/`1` |
//! | [`Stage::Masks`] | card: the whole stage on the image that stays there ([`masks::resident`], inside the look chain); a picture the processor holds: only layers with a spatial filter (`masks::gpu::card_pays`) | `GRAINEO_MASKS_GPU=0`/`1` (`1` = every layer on the card also for a picture from the processor, as before 1.12) |
//! | [`Stage::FocusStack`] | card: both passes of a focus stack – the sums behind the alignment (`focus::compare_card`), then warp, pyramids and weighted sums (`focus::card`); reading, demosaic and measuring on the processor | `GRAINEO_FOCUS_GPU=0`/`1` |
//! | [`Stage::Retouch`] | card: the image stays, only the boxes of the spots (their own and their source's) are read back, solved on the processor (memo) and written into a copy | `GRAINEO_RETOUCH_GPU=0`/`1` |
//! | [`Stage::SigmaNoise`], [`Stage::RawDetail`] | card | none: listed for [`crate::compute_path`] only |
//!
//! The Sigma base itself follows the mode through `develop::spp::preferred_engine` (`Reference` = the bit-exact way).
//! Not part of this value: `GRAINEO_GPU=0` (no card at all), switches that only log or time, and switches that force
//! the card beyond its cost decision (`GRAINEO_LOOK_PIXEL_GPU=1`). Values are read on every call (tests change them).

/// The way of computing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Exec {
    /// every stage on the processor: the bit-exact reference
    Reference,
    /// the graphics card where a stage is meant to use it (visually indistinguishable)
    Fast,
}

/// A stage with a graphics-card path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Sigma output (tone table, matrix, gamma)
    SigmaOut,
    /// Classic (DP Merrill predecessors) chain
    ClassicChain,
    /// crop/rotation and lens correction
    Geometry,
    /// image analyses (statistics for auto values)
    Analysis,
    /// Quattro full chain from ISO 400 (range filter, reconstruction)
    QuattroHi,
    /// Quattro colour grid on the card (off by default)
    QuattroGrid,
    /// look stage
    Look,
    /// export scaling (off by default: the processor is faster)
    Resize,
    /// film simulation
    Film,
    /// Bayer/X-Trans demosaic
    RawDemosaic,
    /// Bayer/X-Trans fused output
    RawFusion,
    /// the aesthetic network on the pixels (TOPIQ-IAA, library::aesthetic::topiq_gpu)
    Aesthetic,
    /// the neural denoising (RawNIND U-Net, rawdev::ai_denoise_gpu)
    AiDenoise,
    /// the scene class network for masks (OneFormer, library::oneformer_gpu)
    SceneClasses,
    /// the depth network (Depth Anything V2, segment::depth_gpu)
    Depth,
    /// the local adjustments of the masks: the resident stage in the look chain (`masks::resident`); for a picture the processor holds (`masks::gpu`) the card pays only with spatial filters, see there
    Masks,
    /// retouching (spots, removed objects, red eyes) on the image that stays on the card (`develop::spots_card`): only the boxes the spots read travel to the processor and back
    Retouch,
    /// a focus stack: the sums behind the alignment (`focus::compare_card`), warp, pyramids and weighted sums (`focus::card`)
    FocusStack,
    /// noise reduction of Sigma's base and of the fast preview (follows the chosen way of the base, `develop::spp`)
    SigmaNoise,
    /// Bayer/X-Trans detail stage: noise reduction, base sharpening, lens correction (`rawdev::gpu::detail`)
    RawDetail,
}

/// The mode: `GRAINEO_EXEC=reference` (or `ref`) → [`Exec::Reference`], otherwise [`Exec::Fast`].
pub fn mode() -> Exec {
    match std::env::var("GRAINEO_EXEC").as_deref() {
        Ok("reference") | Ok("ref") => Exec::Reference,
        _ => Exec::Fast,
    }
}

/// Is `s` meant to compute on the graphics card (mode and measuring override; not whether the card is usable)?
pub fn stage(s: Stage) -> bool {
    if let Some(on) = override_of(s) {
        return on;
    }
    mode() == Exec::Fast && fast_default(s)
}

/// The Classic chain on the card was ≈ 8 % slower (08.12.2026, M1 Pro, release: opening 1503 → 1382 ms on the
/// processor); it stays there, its card path remains for measuring.
///
/// The Sigma output was on the processor too (08.12.2026: Merrill slider 69/51 → 43/38 ms, when upload and read back
/// outweighed the small stage). Since its output stays on the card for the look chain (no read back between the stages)
/// it is faster on the card, and much faster with the usual sections on (measured 12.12.2026, M1 Pro, release, latency
/// of a slider step to the picture on screen, median, processor → card): Merrill without changes 40 → 34 ms, colour
/// mixer 82 → 45 ms; Merrill with colour mode, clarity, vibrance, tone equalizer 162 → 71…142 ms, colour mixer
/// 193 → 121…142 ms; sd Quattro ISO 100 34 → 16 ms, with those sections 133 → 44 ms.
fn fast_default(s: Stage) -> bool {
    !matches!(s, Stage::QuattroGrid | Stage::Resize | Stage::ClassicChain)
}

fn switch(name: &str) -> Option<bool> {
    std::env::var(name).ok().map(|v| v != "0")
}

fn set(name: &str) -> bool {
    std::env::var_os(name).is_some()
}

fn override_of(s: Stage) -> Option<bool> {
    match s {
        Stage::SigmaOut => switch("GRAINEO_SIGMA_OUT_GPU"),
        Stage::ClassicChain => switch("GRAINEO_CLASSIC_GPU"),
        Stage::Geometry => switch("GRAINEO_GEOMETRY_GPU"),
        Stage::Analysis => switch("GRAINEO_ANALYSIS_GPU"),
        Stage::QuattroHi => switch("GRAINEO_QUATTRO_GPU"),
        Stage::QuattroGrid => std::env::var("GRAINEO_QUATTRO_GRID_GPU").ok().map(|v| v == "1"),
        Stage::Look => switch("GRAINEO_LOOK_GPU"),
        Stage::Resize => {
            if set("GRAINEO_RESIZE_CPU") {
                Some(false)
            } else {
                switch("GRAINEO_RESIZE_GPU")
            }
        }
        Stage::Film => set("GRAINEO_FILM_CPU").then_some(false),
        Stage::RawDemosaic => switch("GRAINEO_GPU_DEMOSAIC"),
        Stage::RawFusion => switch("GRAINEO_GPU_FUSION"),
        Stage::Aesthetic => switch("GRAINEO_AESTHETIC_GPU"),
        Stage::AiDenoise => switch("GRAINEO_AI_DENOISE_GPU"),
        Stage::SceneClasses => switch("GRAINEO_SCENE_CLASSES_GPU"),
        Stage::Depth => switch("GRAINEO_DEPTH_GPU"),
        Stage::Masks => switch("GRAINEO_MASKS_GPU"),
        Stage::Retouch => switch("GRAINEO_RETOUCH_GPU"),
        Stage::FocusStack => switch("GRAINEO_FOCUS_GPU"),
        // no switch of their own
        Stage::SigmaNoise | Stage::RawDetail => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_without_switches() {
        // only meaningful without the variables; the test process normally has none of them
        if std::env::vars().any(|(k, _)| k == "GRAINEO_EXEC" || k.ends_with("_GPU") || k.ends_with("_CPU") || k.starts_with("GRAINEO_GPU_")) {
            return;
        }
        assert_eq!(mode(), Exec::Fast);
        assert!(stage(Stage::Geometry) && stage(Stage::QuattroHi) && stage(Stage::RawFusion) && stage(Stage::SigmaOut));
        assert!(!stage(Stage::QuattroGrid) && !stage(Stage::Resize) && !stage(Stage::ClassicChain));
        assert!(stage(Stage::Look) && stage(Stage::RawDemosaic) && stage(Stage::FocusStack));
    }
}
