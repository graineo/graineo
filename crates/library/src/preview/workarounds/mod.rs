//! Workarounds for gaps in rawler on the preview path (embedded JPEGs of RAW files). One file per workaround, each
//! with the same header: the gap, the affected files, the rawler version it was added with, the upstream report, the
//! condition for removing it and its expiry test. The expiry tests share the name prefix `upstream_gap_`
//! (`cargo test -p library upstream_gap_`) and fail with "workaround obsolete: remove …" once rawler handles the case.
//!
//! The list of all workarounds, including the decoding ones in `crates/raw/src/workarounds/`, is
//! `crates/raw/UPSTREAM-GAPS.md`. Shared TIFF helpers (`Tiff`, `tiff_jpegs`,
//! `smallest_jpeg`, `tiff_finish`) stay in `preview.rs`.

mod any_tiff_jpeg;
mod cr3_fast;
mod dng_fast;
mod iiq_fast;
mod nef_fast;
mod orf_fast;
mod srw_fast;

pub(super) use any_tiff_jpeg::any_tiff_jpeg;
pub(super) use cr3_fast::cr3_fast;
pub(super) use dng_fast::dng_fast;
#[cfg(test)]
pub(super) use iiq_fast::iiq_preview_bytes;
pub(super) use iiq_fast::iiq_fast;
pub(super) use nef_fast::nef_fast;
pub(super) use orf_fast::orf_fast;
pub(super) use srw_fast::srw_fast;

#[cfg(test)]
mod test_files;
