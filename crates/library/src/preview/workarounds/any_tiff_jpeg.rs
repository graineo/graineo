//! Workaround `any_tiff_jpeg`: any embedded JPEG when rawler refuses a TIFF-based RAW.
//!
//! - **Gap in rawler:** when rawler refuses a file (camera newer than its list, a file cut short), it returns no preview at all, although the
//!   TIFF structure with its JPEGs is intact.
//! - **Affected files:** TIFF-based RAWs of cameras rawler does not know yet, damaged files (Sony ARW keeps IFD0 at the end of the file).
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler returns the embedded previews of files it cannot decode (or knows all cameras in use).
//! - **Expiry test:** manual: open an ARW/NEF of a camera missing in rawler's list (or a truncated copy) in a test library; the thumbnail must
//!   come from this reader (`GRAINEO_PREVIEW_LOG=1`).

use std::path::Path;

use image::RgbImage;

use crate::preview::{jpeg_downscaled, smallest_jpeg, tiff_finish, tiff_jpegs, Meta, Tiff};

/// Last resort of [`raw_preview`] for a TIFF-based RAW the RAW reader refuses: the smallest embedded JPEG that
/// reaches `min`, else the largest one, with the whole file read (Sony ARW keeps IFD0 at the end of the file, out of
/// reach of the header that [`nef_fast`] reads). Rare, so the full read does not matter.
pub(in crate::preview) fn any_tiff_jpeg(path: &Path, min: u32) -> Option<(RgbImage, Meta)> {
    let b = std::fs::read(path).ok()?;
    let t = Tiff::new(&b)?;
    let ifd0 = t.u32_(4)? as usize;
    let jpegs = tiff_jpegs(&t, ifd0);
    smallest_jpeg(path, &t, ifd0, jpegs.clone(), min).or_else(|| {
        // none reaches `min`: the largest, as large as it is
        let (o, l) = jpegs.into_iter().filter(|&(_, l)| l > 1000).max_by_key(|&(_, l)| l)?;
        let img = jpeg_downscaled(b.get(o as usize..(o as usize).checked_add(l)?)?, min)?;
        Some(tiff_finish(&t, ifd0, img))
    })
}
