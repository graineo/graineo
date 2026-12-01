//! Workaround `srw_fast`: Samsung SRW previews (full-size JPEG and maker note preview).
//!
//! - **Gap in rawler:** rawler offers neither preview of an SRW (full-size JPEG in a SubIFD without Compression entry, medium JPEG behind
//!   the maker note PreviewIFD), so tiles were developed from the sensor data (0.4-1.4 s).
//! - **Affected files:** Samsung SRW (NX series, EX1).
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler returns the SRW previews (same size, mean difference ≤ 1 code).
//! - **Expiry test:** manual: `GRAINEO_TEST_FORMATS_DIR=<folder with SRW> cargo test -p library srw_and_iiq_fast_find_the_preview` (only with
//!   files already on disk) and check rawler's `preview_image` on the same files.

use std::path::Path;

use image::RgbImage;

use crate::preview::{read_header, smallest_jpeg, tiff_jpegs, Meta, Tiff};

/// Samsung SRW: IFD0 has the full-size JPEG in its first SubIFD (without a Compression entry) and, in the maker note,
/// a medium one (1616 px on the NX series, 640 px on the EX1) that PreviewIFD (maker note tag 0x0035, offset relative
/// to the maker note) points to. The RAW reader offers neither. A 400 px tile takes the medium one (about 0.8 MB)
/// instead of developing the sensor data (0.4-1.4 s); the large level decodes the full-size JPEG downscaled.
pub(in crate::preview) fn srw_fast(path: &Path, min: u32) -> Option<(RgbImage, Meta)> {
    let (header, _) = read_header(path, 1 << 20)?;
    let t = Tiff::new(&header)?;
    let ifd0 = t.u32_(4)? as usize;
    let mut jpegs = tiff_jpegs(&t, ifd0);
    let note = (|| {
        let exif = t.number(ifd0, 0x8769)? as usize;
        let note = t.u32_(t.field(exif, 0x927C)?)? as usize;
        let preview = note + t.number(note, 0x0035)? as usize;
        Some((note as u64 + t.number(preview, 0x0201)? as u64, t.number(preview, 0x0202)? as usize))
    })();
    jpegs.extend(note);
    smallest_jpeg(path, &t, ifd0, jpegs, min)
}
