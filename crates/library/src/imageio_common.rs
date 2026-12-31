//! Parts of image I/O that do not depend on macOS: the plain types and conversions live in `photo_meta::image`
//! (shared with the engine); what goes into an exported file is described here.

pub use photo_meta::image::*;

pub use photo_meta::export_meta::ExportFields;

/// Largest finished image decoded without ImageIO, in pixels (a damaged header above it allocates nothing).
pub const MAX_DECODE_PIXELS: u64 = 400_000_000;

/// Gain map of a JPEG read with the own reader (`gainmap`: ISO 21496-1 or Adobe XMP in an MPF container); HEIC/AVIF
/// maps need the system (macOS). The reader without ImageIO, and on macOS where ImageIO names a map but hands out no
/// pixels (Ultra HDR JPEGs with a colour gain map in 4:4:4 YCbCr).
fn own_map(path: &std::path::Path) -> Option<gainmap::Map> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "jpg" | "jpeg") {
        return None;
    }
    gainmap::read(&std::fs::read(path).ok()?)
}

/// [`HdrInfo`] of a JPEG's gain map read with the own reader ([`own_map`]).
pub fn own_hdr_info(path: &std::path::Path) -> Option<HdrInfo> {
    let m = own_map(path)?;
    Some(HdrInfo { headroom: m.meta.alternate_headroom.exp2(), iso: m.iso }).filter(|e| e.headroom > 1.01)
}

/// [`GainMap`] of a JPEG read with the own reader ([`own_map`]).
pub fn own_gain_map(path: &std::path::Path) -> Option<GainMap> {
    let m = own_map(path)?;
    // one value per pixel: the mean of the channels of a colour map
    let log2 = m.log2.chunks(m.channels).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    Some(GainMap { w: m.w, h: m.h, log2, base_headroom: m.meta.base_headroom, alternate_headroom: m.meta.alternate_headroom, base_offset: m.meta.offset_sdr[0], alternate_offset: m.meta.offset_hdr[0] })
}
