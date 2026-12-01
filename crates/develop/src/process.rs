//! Process version of an edit: which set of computation kernels renders it.
//!
//! Every stored edit carries the number of the kernels it was made with (field `process` of [`crate::Settings`]). An
//! edit stored before the field existed has none and is read as [`LEGACY`], so it renders exactly as before: the old
//! kernels stay in the code. New edits start at [`CURRENT`]. "Update to current process" moves an edit forward on
//! request (undoable in the app).
//!
//! Kernels that differ between the versions (all only act when their sliders are set, so a neutral edit renders the
//! same bytes in both):
//! - 1: colour mixer on the sRGB hue with linear crossfades, colour grading as a hue offset, clarity as a box-filter
//!   unsharp mask on the sRGB luminance, texture as a radius-3 filter, sigmoid without primaries handling.
//! - 2: colour mixer in a perceptual space with guided-filter smoothing ([`crate::color_eq`]), colour grading with
//!   luminance masks and lift/gain/power ([`crate::color_balance`]), clarity and texture as a multi-scale edge-aware
//!   decomposition in log space ([`crate::local_contrast`]), sigmoid with inset primaries (non-Sigma RAWs).

/// Kernels up to graineo 1.6.
pub const LEGACY: u8 = 1;
/// Current kernels (since 1.7).
pub const CURRENT: u8 = 2;

/// Value of a stored edit without the field (serde default).
pub fn legacy() -> u8 {
    LEGACY
}

/// Leave the field out of the stored JSON for legacy edits, so their stored bytes never change.
pub fn is_legacy(v: &u8) -> bool {
    *v <= LEGACY
}

/// Does this edit use the current kernels (version 2 or later)?
#[inline]
pub fn modern(s: &crate::Settings) -> bool {
    s.process >= CURRENT
}

/// Is there something to update ("Update to current process" only acts then)?
pub fn outdated(s: &crate::Settings) -> bool {
    s.process < CURRENT
}
