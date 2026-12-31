//! Non-Sigma RAWs (CR2/CR3/RAF/DNG/ARW …) in the Develop module: preview with caches,
//! sliders on the linear chain, export, starting values from Lightroom.
//!
//! Image quality (demosaicing, highlights, color, noise, lens, looks) comes from `crates/raw`;
//! the look stage (curve, color mixer, clarity, color grading, effects), film and cropping
//! from `crates/develop` – this crate only holds the glue and the sliders that exist only for RAWs.

pub mod ai_denoise;
pub mod ai_denoise_gpu;
/// What rawdev takes from the photo library (feature `library`), or stand-ins without it
pub mod foveon_focal;
pub mod host;
pub mod doc;
pub mod export;
pub mod facts;
pub mod false_color;
mod full_card;
pub mod blacks;
pub mod calibration;
pub mod gpu;
pub mod lens_shots;
pub mod learn;
pub mod linear_highlights;
pub mod looks;
pub mod look_lut;
pub mod lightroom;
// develop settings as Camera Raw settings for the library's sidecars (native app only: needs the library)
#[cfg(any(feature = "library", test))]
pub mod crs_out;
pub mod merged;
pub mod foveon_frames;
pub mod finished_frames;
pub mod focus_frames;
pub mod focus_merged;
pub mod focus_build;
mod focus_corrected;
mod focus_survey;
pub mod lr_masks;
pub mod render;
pub mod strip_export;
pub mod wb;
pub mod wb_pick;
pub mod timings;

pub use facts::RawFacts;
pub use doc::{apple, is_editable, is_image, is_raw, LensReport, LensStatus, RawDoc, Stage, PREVIEW_EDGE};

pub mod film_profiles;
pub mod fill_light;

pub mod color;

/// Hands this crate's GPU path to the warm-up list ([`pools::gpu_warm`]).
pub fn register_gpu_warm_up() {
    pools::gpu_warm::register(&[&gpu::WARM]);
}
