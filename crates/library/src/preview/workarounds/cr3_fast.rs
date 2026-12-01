//! Workaround `cr3_fast`: CR3 preview (PRVW) and metadata from the first megabyte.
//!
//! - **Gap in rawler:** to return the preview of a CR3, rawler maps the whole file (`RawSource::new` with `populate`) and decodes the
//!   large full-size JPEG instead of the 1620 px PRVW image (about 10× slower; on a memory card every megabyte counts).
//! - **Affected files:** Canon CR3 (and CRM frames with PRVW).
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler returns the PRVW preview from a source holding only the start of the file, in comparable time.
//! - **Expiry test:** manual: with a CR3 (e.g. a free file of raw.pixls.us, only if it is on disk), time `raw_preview` with and without this
//!   reader and compare the images (same size, mean difference ≤ 1 code).

use std::path::Path;

use image::RgbImage;

use crate::preview::{crate_exif_date, jpeg_or_full, orient, tiff_value, Meta};

/// CR3: take the preview JPEG (PRVW, usually 1620 × 1080) directly from the start of the file, without
/// decoding the whole ISO BMFF structure (rawler decodes the large JPEG for this, ~10× slower).
/// Layout: box size (4 bytes), `PRVW`, 12-byte header (incl. width/height), JPEG length (4 bytes), JPEG.
pub(in crate::preview) fn cr3_header(path: &Path) -> Option<(Vec<u8>, std::ops::Range<usize>)> {
    use std::io::Read;
    // PRVW usually sits at ~90 KB: read 768 KB first, continue up to 4 MB only if needed
    // (on a memory card every megabyte read counts)
    let mut f = std::fs::File::open(path).ok()?;
    let mut header: Vec<u8> = Vec::new();
    for limit in [768usize << 10, 4 << 20] {
        let old = header.len();
        header.resize(limit, 0);
        let mut read_result = old;
        while read_result < header.len() {
            match f.read(&mut header[read_result..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => read_result += k,
            }
        }
        header.truncate(read_result);
        let found = (|| {
            let pos = header.windows(4).position(|w| w == b"PRVW")?;
            let soi = pos + header[pos..].windows(3).position(|w| w == [0xff, 0xd8, 0xff])?;
            let length = u32::from_be_bytes(header.get(soi - 4..soi)?.try_into().ok()?) as usize;
            Some((soi, length, soi.checked_add(length)?))
        })();
        if let Some((soi, length, end)) = found {
            if length > 1000 && end <= header.len() {
                return Some((header, soi..end));
            }
        }
        if read_result < limit {
            break;
        }
    }
    None
}

/// CR3 without the RAW reader: preview JPEG (PRVW), orientation, camera and capture time are all
/// in the first scant megabyte (CMT1 = IFD0, CMT2 = EXIF). The RAW reader, in contrast, maps the whole
/// file (~25 MB) into memory and lets the system read ahead – on a memory card
/// that cost many times more per thumbnail.
pub(in crate::preview) fn cr3_fast(path: &Path, min: u32) -> Option<(RgbImage, Meta)> {
    let (header, jpeg) = cr3_header(path)?;
    let img = jpeg_or_full(&header[jpeg], min).ok()?;
    if img.width().max(img.height()) < min {
        return None;
    }
    let block = |name: &[u8]| header.windows(4).position(|w| w == name).map(|p| &header[p + 4..]);
    let cmt1 = block(b"CMT1");
    let o = cmt1.and_then(|t| tiff_value(t, 0x0112)).and_then(|v| v.ok()).unwrap_or(1);
    let camera = cmt1.and_then(|t| tiff_value(t, 0x0110)).and_then(|v| v.err()).filter(|s| !s.is_empty());
    let capture = block(b"CMT2").and_then(|t| tiff_value(t, 0x9003)).and_then(|v| v.err()).and_then(|d| crate_exif_date(&d));
    Some((orient(img, o as u16), Meta { width: None, height: None, capture, camera }))
}
