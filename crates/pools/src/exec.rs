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
//! | [`Stage::SigmaOut`] | processor | `GRAINEO_SIGMA_OUT_GPU=1`/`0` |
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

/// Measured 08.12.2026 (M1 Pro, release): the Sigma output on the card was slower than the processor for the
/// preview and the exact view (Merrill slider 69/51 → 43/38 ms, exact view 1182 → 747 ms; Quattro ISO 100 slider 39 → 33
/// ms, exact view 2080 → 1925 ms: upload and read back outweigh the small stage), the Classic chain ≈ 8 % slower
/// (opening 1503 → 1382 ms). Both stay on the processor; their card paths remain for measuring.
fn fast_default(s: Stage) -> bool {
    !matches!(s, Stage::QuattroGrid | Stage::Resize | Stage::SigmaOut | Stage::ClassicChain)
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
        assert!(stage(Stage::Geometry) && stage(Stage::QuattroHi) && stage(Stage::RawFusion));
        assert!(!stage(Stage::QuattroGrid) && !stage(Stage::Resize) && !stage(Stage::SigmaOut) && !stage(Stage::ClassicChain));
        assert!(stage(Stage::Look) && stage(Stage::RawDemosaic));
    }
}
