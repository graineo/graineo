//! One read for both levels of a file that can only be decoded whole.
//!
//! A compressed TIFF (LZW, ZIP) has no cheap downscaled decode: ImageIO inflates every strip whatever the size asked
//! (a 24 MP 8-bit LZW TIFF costs about 230 ms for the grid level, a JPEG of the same size 80 ms through DCT scaling),
//! and the whole file is read – 60 to 330 MB from a NAS. A photo on another drive needs both levels (grid preview
//! and offline copy); made one after the other, the file was read and inflated twice. A background grid job of such a
//! format whose offline copy is still open is therefore made at the large level: one decode, the small level is
//! scaled from it ([`super::store`]) and the offline copy leaves the open work as well.
//!
//! Shown jobs are not widened (a visible tile must not wait for the larger level), nor formats with a cheap
//! downscaled decode (JPEG/HEIC: DCT scaling or an embedded thumbnail, RAW: embedded preview) or a development of
//! their own (RAW/X3F offline copies are developed, see [`super::develops`]).

/// Formats decoded whole whatever the level asked (no DCT scaling, no embedded preview used by [`super::load`]).
pub(super) fn decodes_whole(format: &str) -> bool {
    matches!(format, "TIFF")
}

/// The level to decode for a job: `Some(large)` when a background grid job (`level` small, not `visible`) of a format
/// decoded whole still has its offline copy open (`large_open`) and nothing is making that copy right now
/// (`large_busy`); `None` = the job's own level.
pub(super) fn widened_level(format: &str, level: u32, large: u32, visible: bool, large_open: bool, large_busy: bool) -> Option<u32> {
    (!visible && level < large && !super::is_heavy(level) && super::is_heavy(large) && decodes_whole(format) && large_open && !large_busy).then_some(large)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_background_grid_jobs_of_whole_decoded_formats_are_widened() {
        assert_eq!(widened_level("TIFF", 512, 2560, false, true, false), Some(2560));
        // shown tile, offline copy not wanted or made elsewhere, being made right now
        assert_eq!(widened_level("TIFF", 512, 2560, true, true, false), None);
        assert_eq!(widened_level("TIFF", 512, 2560, false, false, false), None);
        assert_eq!(widened_level("TIFF", 512, 2560, false, true, true), None);
        // formats with a cheap downscaled decode or a development of their own
        for f in ["JPG", "HEIC", "CR2", "X3F", "PNG"] {
            assert_eq!(widened_level(f, 512, 2560, false, true, false), None, "{f}");
        }
        // already the large level
        assert_eq!(widened_level("TIFF", 2560, 2560, false, true, false), None);
    }
}
