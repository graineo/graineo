//! Parts of image I/O that do not depend on macOS: the plain types and conversions live in `photo_meta::image`
//! (shared with the engine); what goes into an exported file is described here.

pub use photo_meta::image::*;

pub use photo_meta::export_meta::ExportFields;

/// Largest finished image decoded without ImageIO, in pixels (a damaged header above it allocates nothing).
pub const MAX_DECODE_PIXELS: u64 = 400_000_000;

/// Decode a JPEG/PNG/TIFF/… with the `image` crate without its default allocation limit (512 MiB: a 200 MP
/// 8-bit RGB image needs 600 MB, a 16-bit TIFF of 90 MP already more, and `image::open` then failed – tester
/// report 1.8, 16320×12256 px). The size is checked from the header first, up to [`MAX_DECODE_PIXELS`].
pub fn decode_unlimited(path: &std::path::Path) -> Result<image::DynamicImage, String> {
    let reader = || image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string());
    let (w, h) = reader()?.into_dimensions().map_err(|e| e.to_string())?;
    if u64::from(w) * u64::from(h) > MAX_DECODE_PIXELS {
        return Err(format!("image of {w}×{h} pixels is too large (at most {MAX_DECODE_PIXELS} pixels)"));
    }
    let mut r = reader()?;
    let mut limits = image::Limits::no_limits();
    limits.max_alloc = Some(MAX_DECODE_PIXELS * 8 + (64 << 20)); // up to 16-bit RGBA at the pixel limit
    r.limits(limits);
    r.decode().map_err(|e| e.to_string())
}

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

#[cfg(test)]
mod decode_tests {
    #[test]
    fn decodes_above_the_default_allocation_limit() {
        // 16-bit RGB PNG of 12000×8000 = 576 MB decoded: above image's 512 MiB default (image::open fails)
        let dir = std::env::temp_dir().join(format!("graineo-decode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("big.png");
        let (w, h) = (12_000u32, 8_000u32);
        image::ImageBuffer::<image::Rgb<u16>, _>::from_pixel(w, h, image::Rgb([1000, 2000, 3000])).save(&p).unwrap();
        assert!(image::open(&p).is_err(), "default limit should refuse it");
        let img = super::decode_unlimited(&p).unwrap();
        assert_eq!((img.width(), img.height()), (w, h));
        std::fs::remove_dir_all(&dir).ok();
    }
}

