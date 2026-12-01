//! Workaround `nef_fast`: smallest embedded JPEG of a NEF (and other TIFF-based RAWs) that reaches the wanted size.
//!
//! - **Gap in rawler:** rawler offers only the full-size JPEG (up to 45 MP) for NEF, decoding it took seconds per thumbnail; it cannot
//!   decode Nikon High Efficiency NEF at all, whose previews this reader still finds. The same search serves 3FR, MOS,
//!   ERF, DCR, KDC, MEF, PEF and ARW, whose JPEGs rawler does not offer or offers only in full size.
//! - **Affected files:** NEF/NRW (all Nikon cameras, also HE/HE*), 3FR, MOS, ERF, DCR, KDC, MEF, PEF, ARW.
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler offers the medium preview JPEGs (IFD0, SubIFDs, chained IFDs) and decodes HE NEF; then compare times.
//! - **Expiry test:** manual: `GRAINEO_TEST_NEF_DIR=<folder with NEF> cargo test -p library nef_fast_matches_the_raw_reader` (free files of
//!   raw.pixls.us only if they are on disk) and compare thumbnail times with and without this reader.

use std::path::Path;

use image::RgbImage;

use crate::preview::{read_header, smallest_jpeg, tiff_jpegs, Meta, Tiff};

/// NEF/NRW: the previews are JPEGs (JPEGInterchangeFormat 0x0201/0x0202) in IFD0 and its SubIFDs: a full-size one
/// and, on newer cameras, a medium one (about 1 MB). The RAW reader decodes the full-size JPEG (up to 45 MP) for every
/// thumbnail, which took seconds per photo. Here only the smallest JPEG that reaches `min` is read and decoded
/// downscaled. This also works for NEF compressions the RAW reader cannot decode (High Efficiency).
pub(in crate::preview) fn nef_fast(path: &Path, min: u32) -> Option<(RgbImage, Meta)> {
    let (header, _) = read_header(path, 1 << 20)?;
    let t = Tiff::new(&header)?;
    let ifd0 = t.u32_(4)? as usize;
    let jpegs = tiff_jpegs(&t, ifd0);
    smallest_jpeg(path, &t, ifd0, jpegs, min)
}
