//! Embedded previews of photo files (camera JPEG of an X3F or RAW, a finished image), read without developing: what
//! the library's grid shows. Shared by the library's preview generator (desktop, with its fast paths for single RAW
//! formats and the system's image I/O) and the engine (the browser's engine worker reads the grid previews for the
//! interface, `Job::PreviewLoad`, [`read`]).

use std::path::Path;

use image::RgbImage;

use crate::rgb8::{jpeg_downscaled, rotate};

/// A preview of the file at `path` (library format name `format`, e.g. `X3F`, `RAF`, `JPG`) with at most `max` px edge,
/// upright by the file: X3F and RAW through their embedded preview, other formats decoded (JPEG downscaled at decode).
/// The library's generator has more (fast paths per RAW format, video, Apple Photos, the system's image I/O).
pub fn read(path: &Path, format: &str, max: u32) -> Result<(RgbImage, Meta), String> {
    match format {
        "X3F" | "X3I" => {
            let size = x3f::read_image_size(path);
            Ok((downscale(x3f(path, max)?, max), Meta { width: size.map(|s| s.0), height: size.map(|s| s.1), ..Meta::default() }))
        }
        f if photo_meta::formats::is_raw(f) => {
            // read into memory (no memory map: the browser's engine worker reads through WASI)
            let bytes = sysdirs::vfs::read(path).map_err(|e| e.to_string())?;
            let src = rawler::rawsource::RawSource::new_from_shared_vec(std::sync::Arc::new(bytes)).with_path(path);
            let (img, m) = from_source(&src, max)?;
            Ok((downscale(img, max), m))
        }
        _ => {
            let b = sysdirs::vfs::read(path).map_err(|e| e.to_string())?;
            let img = match jpeg_downscaled(&b, max) {
                Some(img) => img,
                None => image::load_from_memory(&b).map_err(|e| e.to_string())?.to_rgb8(),
            };
            // upright by the file's EXIF orientation (as the library's readers do)
            Ok((orient(downscale(img, max), exif_orientation(&b)), Meta::default()))
        }
    }
}

/// Extra knowledge from generation (for the database; only empty fields are filled in).
#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub capture: Option<String>,
    pub camera: Option<String>,
}

pub fn downscale(img: RgbImage, max: u32) -> RgbImage {
    if img.width().max(img.height()) <= max {
        return img;
    }
    let k = max as f32 / img.width().max(img.height()) as f32;
    let (w, h) = (((img.width() as f32 * k).round() as u32).max(1), ((img.height() as f32 * k).round() as u32).max(1));
    // intermediate step with a fast box average, then cleanly to the target
    let img = if img.width() > w * 3 { image::imageops::thumbnail(&img, w * 2, h * 2) } else { img };
    image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle)
}

pub fn orient(img: RgbImage, o: u16) -> RgbImage {
    use image::imageops::*;
    match o {
        2 => flip_horizontal(&img),
        3 => rotate180(&img),
        4 => flip_vertical(&img),
        5 => flip_horizontal(&rotate90(&img)),
        6 => rotate90(&img),
        7 => flip_horizontal(&rotate270(&img)),
        8 => rotate270(&img),
        _ => img,
    }
}

pub fn jpeg_or_full(b: &[u8], max: u32) -> Result<RgbImage, String> {
    match jpeg_downscaled(b, max) {
        Some(img) => Ok(img),
        None => Ok(image::load_from_memory_with_format(b, image::ImageFormat::Jpeg).map_err(|e| e.to_string())?.to_rgb8()),
    }
}

/// Embedded preview of an X3F (largest), upright.
pub fn x3f(path: &Path, max: u32) -> Result<RgbImage, String> {
    let img = match x3f::read_embedded_jpeg(path, true) {
        Ok(b) => jpeg_or_full(&b, max)?,
        Err(_) => {
            let (w, h, rgb) = x3f::read_embedded_plain(path, true).ok_or("X3F ohne eingebettete Vorschau")?;
            RgbImage::from_raw(w, h, rgb).ok_or("X3F-Vorschau unlesbar")?
        }
    };
    let q = x3f::read_header_rotation(path).map_or(0, |deg| ((deg / 90) % 4) as u8);
    Ok(rotate(img, q))
}

/// EXIF orientation (1–8) of a finished image held in `b`: the APP1 "Exif" block of a JPEG, IFD0 of a TIFF; 1 when
/// there is none.
pub fn exif_orientation(b: &[u8]) -> u16 {
    let tiff = if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") {
        Some(b)
    } else if b.starts_with(&[0xff, 0xd8]) {
        // JPEG markers up to the image data: the first APP1 with "Exif\0\0"
        let mut i = 2;
        let mut found = None;
        while i + 4 <= b.len() && b[i] == 0xff {
            let marker = b[i + 1];
            let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
            if marker == 0xda || len < 2 {
                break;
            }
            let body = b.get(i + 4..(i + 2 + len).min(b.len())).unwrap_or(&[]);
            if marker == 0xe1 && body.starts_with(b"Exif\0\0") {
                found = Some(&body[6..]);
                break;
            }
            i += 2 + len;
        }
        found
    } else {
        None
    };
    tiff.and_then(|t| tiff_value(t, 0x0112)).and_then(|v| v.ok()).and_then(|o| u16::try_from(o).ok()).filter(|o| (1..=8).contains(o)).unwrap_or(1)
}

/// TIFF block (CMT1/CMT2 of a CR3): value of an entry in the first IFD – number (SHORT/LONG) or text.
pub fn tiff_value(t: &[u8], tag: u16) -> Option<Result<u32, String>> {
    let le = t.get(0..2)? == b"II";
    let u16_ = |o: usize| t.get(o..o + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let u32_ = |o: usize| t.get(o..o + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    let ifd = u32_(4)? as usize;
    for i in 0..u16_(ifd)? as usize {
        let e = ifd + 2 + i * 12;
        if u16_(e)? != tag {
            continue;
        }
        let (type_id, n) = (u16_(e + 2)?, u32_(e + 4)? as usize);
        return Some(match type_id {
            3 => Ok(u16_(e + 8)? as u32),
            4 => Ok(u32_(e + 8)?),
            2 => {
                let o = if n <= 4 { e + 8 } else { u32_(e + 8)? as usize };
                let b = t.get(o..o + n)?;
                Err(String::from_utf8_lossy(b).trim_end_matches('\0').trim().to_string())
            }
            _ => return None,
        });
    }
    None
}

/// Camera model as stored in the EXIF data (TIFF-based RAWs: IFD0 at the start of the file) – the same
/// name the import records. Otherwise the RAW reader returns a cleaned-up name without the manufacturer.
pub fn exif_model(src: &rawler::rawsource::RawSource) -> Option<String> {
    let b = src.buf();
    if !(b.starts_with(b"II*\0") || b.starts_with(b"MM\0*")) {
        return None;
    }
    tiff_value(b, 0x0110)?.err().filter(|s| !s.is_empty())
}

/// Largest sensor raster decoded for a preview (same ceiling as `raw::MAX_RAW_PIXELS`).
pub const MAX_RAW_PIXELS: usize = 400_000_000;

/// The embedded preview of a RAW through the RAW reader (largest of preview, full image, thumbnail that reaches
/// `min`, else the largest), upright, with camera and capture time.
pub fn from_source(src: &rawler::rawsource::RawSource, min: u32) -> Result<(RgbImage, Meta), String> {
    use rawler::decoders::RawDecodeParams;
    let dec = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rawler::get_decoder(src))).map_err(|_| "Leser abgestürzt".to_string())?.map_err(|e| e.to_string())?;
    let p = RawDecodeParams::default();
    // header only (no pixel data): a damaged or hostile size would allocate gigabytes in `full_image`, which is
    // skipped then (embedded previews and thumbnails are still tried)
    // in the browser's core also within its memory (the same bound as opening the photo, `decoder_guard`): a larger
    // sensor decoded for a preview ended the core with "capacity overflow" (32-bit wasm)
    let size_ok = matches!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dec.raw_image(src, &p, true))),
        Ok(Ok(r)) if r.width.checked_mul(r.height).is_some_and(|n| n > 0 && n <= MAX_RAW_PIXELS)
            && crate::workarounds::decoder_guard::within_browser_memory(r.width, r.height));
    let meta = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dec.raw_metadata(&src, &p))).ok().and_then(|m| m.ok());
    let mut best: Option<image::DynamicImage> = None;
    let attempts: [&dyn Fn() -> rawler::Result<Option<image::DynamicImage>>; 3] = [&|| dec.preview_image(&src, &p), &|| if size_ok { dec.full_image(&src, &p) } else { Ok(None) }, &|| dec.thumbnail_image(&src, &p)];
    for v in attempts {
        if best.as_ref().is_some_and(|b| b.width().max(b.height()) >= min) {
            break;
        }
        if let Ok(Ok(Some(img))) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(v)) {
            let large_enough = img.width().max(img.height()) >= min;
            if best.as_ref().is_none_or(|b| img.width() > b.width()) {
                best = Some(img);
            }
            if large_enough {
                break;
            }
        }
    }
    // browser: no system reader behind this one (the desktop has ImageIO and the developed preview), so a RAW whose
    // preview the RAW reader does not find (Olympus ORF, many older formats) gets the largest JPEG stored in the file
    #[cfg(target_arch = "wasm32")]
    if best.is_none() {
        best = largest_embedded_jpeg(src.buf(), min).map(image::DynamicImage::ImageRgb8);
    }
    let mut img = best.ok_or("keine eingebettete Vorschau")?.to_rgb8();
    // far larger than asked (the full-size camera JPEG of a CR2 for a thumbnail): shrink before turning it upright –
    // turning and copying 20 MP took seconds per thumbnail on the background cores (filmstrip of a viewed folder stayed
    // on placeholders). Twice the size stays for the fine downscale of the caller.
    let edge = img.width().max(img.height());
    if min > 0 && edge > 2 * min {
        let k = (2 * min) as f64 / edge as f64;
        let (w, h) = (((img.width() as f64 * k).round() as u32).max(1), ((img.height() as f64 * k).round() as u32).max(1));
        img = image::imageops::thumbnail(&img, w, h);
    }
    let o = meta.as_ref().and_then(|m| m.exif.orientation).unwrap_or(1);
    let m = Meta {
        width: None,
        height: None,
        capture: meta.as_ref().and_then(|m| m.exif.date_time_original.clone().or(m.exif.create_date.clone())).and_then(|d| crate_exif_date(&d)),
        camera: exif_model(src).or_else(|| meta.as_ref().map(|m| if m.model.starts_with(&m.make) { m.model.clone() } else { format!("{} {}", m.make, m.model) })).filter(|s| !s.trim().is_empty()),
    };
    Ok((orient(img, o), m))
}

/// Smallest edge of an embedded JPEG taken as a preview by [`largest_embedded_jpeg`] (smaller ones are icons).
const EMBEDDED_JPEG_MIN_EDGE: u32 = 160;
/// JPEG starts looked at by [`largest_embedded_jpeg`] (a RAW holds a handful; random matches in pixel data are cheap
/// to reject, but not unbounded).
const EMBEDDED_JPEG_MAX_CANDIDATES: usize = 256;

/// The largest baseline or progressive JPEG stored anywhere in the bytes of a RAW file (at least
/// [`EMBEDDED_JPEG_MIN_EDGE`] on its long edge), decoded towards `max`: the preview of formats whose embedded preview
/// the RAW reader does not extract. Lossless JPEG (the raw data of DNG/CR2) is never taken.
pub fn largest_embedded_jpeg(b: &[u8], max: u32) -> Option<RgbImage> {
    let mut best: Option<(usize, u64)> = None;
    let mut candidates = 0;
    let mut i = 0;
    while i + 4 <= b.len() && candidates < EMBEDDED_JPEG_MAX_CANDIDATES {
        if b[i] == 0xff && b[i + 1] == 0xd8 && b[i + 2] == 0xff {
            candidates += 1;
            if let Some((w, h)) = jpeg_frame_size(&b[i..]) {
                let px = w as u64 * h as u64;
                if w.max(h) >= EMBEDDED_JPEG_MIN_EDGE && best.is_none_or(|(_, p)| px > p) {
                    best = Some((i, px));
                }
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    let (at, _) = best?;
    jpeg_or_full(&b[at..], max).ok()
}

/// Width and height from the frame header of a baseline or progressive JPEG starting at `b[0]` (SOI); `None` for
/// anything else (lossless or arithmetic frames, truncated or not a JPEG).
fn jpeg_frame_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xff {
            return None;
        }
        let marker = b[i + 1];
        if marker == 0xff {
            i += 1;
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        match marker {
            0xc0..=0xc2 => {
                let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
                let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
                return (w > 0 && h > 0).then_some((w, h));
            }
            0xc3..=0xcf if marker != 0xc4 && marker != 0xc8 && marker != 0xcc => return None,
            0xd9 | 0xda => return None,
            _ if len < 2 => return None,
            _ => i += 2 + len,
        }
    }
    None
}

pub fn crate_exif_date(s: &str) -> Option<String> {
    photo_meta::image::exif_date(s)
}

#[cfg(test)]
mod tests {
    /// The shared reader gives a grid preview for each kind of test photo (`GRAINEO_TEST_AUTO_DIR`: DP3M0454.X3F,
    /// DSCF7106.RAF; skipped without it).
    #[test]
    fn reads_embedded_previews() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_AUTO_DIR").map(std::path::PathBuf::from) else { return };
        for (name, format) in [("DP3M0454.X3F", "X3F"), ("DSCF7106.RAF", "RAF")] {
            let (img, _) = super::read(&dir.join(name), format, 256).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(img.width().max(img.height()), 256, "{name}");
        }
    }

    /// A finished JPEG taken in portrait (EXIF orientation 6) is read upright: the browser's engine reads it here.
    #[test]
    fn finished_jpeg_follows_its_exif_orientation() {
        let img = image::RgbImage::from_fn(60, 40, |x, _| image::Rgb([if x < 30 { 250 } else { 10 }, 100, 100]));
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95).encode_image(&img).unwrap();
        // APP1 "Exif": little-endian TIFF, IFD0 with one entry 0x0112 = 6
        let mut tiff = b"II*\0\x08\0\0\0\x01\0".to_vec();
        tiff.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut with = jpeg[..2].to_vec();
        with.extend_from_slice(&[0xff, 0xe1]);
        with.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        with.extend_from_slice(&app1);
        with.extend_from_slice(&jpeg[2..]);
        assert_eq!(super::exif_orientation(&with), 6);
        assert_eq!(super::exif_orientation(&jpeg), 1);
        let dir = std::env::temp_dir().join(format!("graineo-file-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("portrait.jpg");
        std::fs::write(&p, &with).unwrap();
        let (up, _) = super::read(&p, "JPG", 256).unwrap();
        assert_eq!((up.width(), up.height()), (40, 60), "turned upright");
        // the red left half of the stored image is on top after a quarter turn clockwise
        assert!(up.get_pixel(20, 5)[0] > 200 && up.get_pixel(20, 55)[0] < 60);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The fallback of RAWs without a preview the RAW reader finds: the largest embedded JPEG wins, icons and bytes
    /// that only look like a JPEG start are passed over.
    #[test]
    fn largest_embedded_jpeg_is_found_between_other_bytes() {
        let jpeg = |w: u32, h: u32| {
            let mut out = Vec::new();
            image::RgbImage::from_pixel(w, h, image::Rgb([200, 40, 40])).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg).unwrap();
            out
        };
        let mut raw = vec![0x11u8; 1000];
        raw.extend_from_slice(&[0xff, 0xd8, 0xff, 0x00, 0x13]); // looks like a start, is none
        raw.extend(jpeg(120, 80)); // an icon
        raw.extend(vec![0x22u8; 500]);
        raw.extend(jpeg(640, 480));
        raw.extend(jpeg(320, 240));
        let img = super::downscale(super::largest_embedded_jpeg(&raw, 256).expect("preview"), 256);
        assert_eq!((img.width(), img.height()), (256, 192));
        assert!(img.get_pixel(10, 10)[0] > 150);
        assert!(super::largest_embedded_jpeg(&jpeg(120, 80), 256).is_none(), "an icon is no preview");
        assert!(super::largest_embedded_jpeg(&[0x11; 4000], 256).is_none());
    }
}
