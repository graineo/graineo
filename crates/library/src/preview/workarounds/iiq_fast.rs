//! Workaround `iiq_fast`: uncompressed thumbnail of a Phase One / Leaf IIQ from the end of the file.
//!
//! - **Gap in rawler:** the IIQ directory sits at the end of the file; rawler maps the whole file (60-150 MB) to reach the thumbnail.
//! - **Affected files:** Phase One and Leaf IIQ (P65+, Credo …).
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler returns the IIQ thumbnail from a partial read (same image), measured on a NAS.
//! - **Expiry test:** manual: `GRAINEO_TEST_FORMATS_DIR=<folder with IIQ> cargo test -p library srw_and_iiq_fast_find_the_preview` (only with
//!   files already on disk) and compare with rawler's `thumbnail_image`.

use std::path::Path;

use image::RgbImage;

use crate::preview::{downscale, tiff_finish, Meta, Tiff};

/// Bytes of an uncompressed 8-bit RGB thumbnail of `w × h` in a file of `len` bytes; `None` when the size is empty,
/// overflows, is larger than a thumbnail ever is ([`IIQ_PREVIEW_MAX_EDGE`]) or than the file itself.
pub(in crate::preview) fn iiq_preview_bytes(w: usize, h: usize, len: u64) -> Option<usize> {
    if w == 0 || h == 0 || w > IIQ_PREVIEW_MAX_EDGE || h > IIQ_PREVIEW_MAX_EDGE {
        return None;
    }
    let bytes = w.checked_mul(h)?.checked_mul(3)?;
    (bytes as u64 <= len).then_some(bytes)
}

/// Longest edge accepted for the thumbnail of an IIQ file (the cameras write a few hundred pixels).
const IIQ_PREVIEW_MAX_EDGE: usize = 8192;

/// Phase One / Leaf IIQ: the TIFF directory sits at the end of the file (pointer in the header). IFD0 holds an
/// uncompressed 8-bit RGB thumbnail (296 px on the P65+, 608 px on the Credo 40), already upright, with tone curve and
/// white balance applied. Only that end piece is read. A thumbnail shorter than 70 % of `min` is not used (the large
/// level is developed from the sensor data).
pub(in crate::preview) fn iiq_fast(path: &Path, min: u32) -> Option<(RgbImage, Meta)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 8];
    f.read_exact(&mut head).ok()?;
    if &head[..4] != b"II*\0" {
        return None;
    }
    let ifd0 = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as u64;
    let len = f.metadata().ok()?.len();
    if ifd0 < 8 || ifd0 >= len || len - ifd0 > 1 << 20 {
        return None;
    }
    f.seek(SeekFrom::Start(ifd0)).ok()?;
    let mut tail = Vec::with_capacity((len - ifd0) as usize);
    f.read_to_end(&mut tail).ok()?;
    let t = Tiff { b: &tail, le: true, base: ifd0 as usize };
    let ifd0 = ifd0 as usize;
    let (w, h) = (t.number(ifd0, 0x0100)? as usize, t.number(ifd0, 0x0101)? as usize);
    let bytes = iiq_preview_bytes(w, h, len)?;
    let uncompressed_rgb = t.number(ifd0, 0x0103) == Some(1)
        && t.number(ifd0, 0x0106) == Some(2)
        && t.numbers(ifd0, 0x0102).as_deref() == Some(&[8, 8, 8])
        && t.number(ifd0, 0x011c).unwrap_or(1) == 1
        && t.number(ifd0, 0x0117).map(|n| n as usize) == Some(bytes);
    if !uncompressed_rgb || (w.max(h) as u32) * 10 < min * 7 {
        return None;
    }
    let off = t.number(ifd0, 0x0111)? as u64;
    if off.checked_add(bytes as u64).is_none_or(|end| end > len) {
        return None;
    }
    f.seek(SeekFrom::Start(off)).ok()?;
    let mut px = vec![0u8; bytes];
    f.read_exact(&mut px).ok()?;
    let img = RgbImage::from_raw(w as u32, h as u32, px)?;
    Some(tiff_finish(&t, ifd0, downscale(img, min)))
}
