//! Workarounds for gaps in rawler (decoding). One file per workaround, each with the same header: the gap, the
//! affected files, the rawler version it was added with, the upstream report, the condition for removing it and its
//! expiry test (automatic, or "manual: <check>" where a synthetic test file would be too costly). The automatic ones share the name prefix `upstream_gap_` (`cargo test -p raw -p library upstream_gap_`)
//! and fail with "workaround obsolete: remove …" once rawler handles the case itself.
//!
//! The list of all workarounds, including those on the preview path in `crates/library/src/preview/workarounds/`, is
//! `crates/raw/UPSTREAM-GAPS.md`. Our own corrections of rawler data that are plain fixes (e.g. an unknown calibration
//! illuminant in `make_info`) are not workarounds and stay where they are.

pub(crate) mod canon_sraw_black;
pub(crate) mod decoder_guard;
pub mod fuji;
pub mod lossy_dng;
pub(crate) mod nikon_he;
pub(crate) mod panasonic_zeros;
pub(crate) mod value_maps;
