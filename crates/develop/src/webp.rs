//! WebP output with libwebp (BSD-3-Clause, compiled from the vendored sources of `libwebp-sys`).
//!
//! - Lossy: VP8 at `quality` 1–100 (libwebp's scale), method 4, "sharp YUV" RGB→YUV conversion (keeps saturated
//!   edges and thin coloured lines crisp in the 4:2:0 chroma).
//! - Lossless: VP8L at the encoder's preset level 2, the 8-bit samples exactly as given.
//! - Always 8 bit per sample (the format has nothing else). The 16-bit image is rounded like for JPEG.
//! - Colour: the ICC profile of the chosen space, from `graineo_color` (the same bytes on every platform), in an
//!   `ICCP` chunk of the extended format (`VP8X`).
//! - Metadata (EXIF, XMP) are added afterwards as `EXIF`/`XMP ` chunks by the export path (`library::export_meta`),
//!   like for JPEG/TIFF/PNG/JPEG XL.
//! - libwebp's output is the same on every platform: its SIMD paths are bit-exact with the plain C code, and the
//!   encoder runs single-threaded here (`thread_level` 0).

use std::path::Path;

use graineo_color::Space;
#[cfg(not(target_arch = "wasm32"))]
use libwebp_sys as sys;

use crate::Rgb16;

/// Largest side of a WebP image (14-bit dimensions in the bitstream).
pub const MAX_SIDE: usize = 16383;

/// Lossless preset level (libwebp 0–9). Level 2 is ~3× faster than level 6 at 4–6 % larger files on 12–26 MP photos;
/// levels 6–9 gain < 0.5 % for 2–8× the time, level 3 is ~2× faster at ±1 % size (bench below).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const LOSSLESS_LEVEL: i32 = 2;
/// Lossy method (libwebp 0–6).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const LOSSY_METHOD: i32 = 4;
/// Let libwebp use its helper thread: measured no gain for lossless or lossy (same bytes, same time), so off.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const THREADS: bool = false;

/// Settings of a WebP file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params {
    /// 1–100 (lossy only)
    pub quality: u8,
    pub lossless: bool,
}

/// The libwebp encoder (C); WebAssembly builds (probe of a browser version) have no C compiler for it.
#[cfg(not(target_arch = "wasm32"))]
mod libwebp_encoder {
    use super::*;

    /// Owns a `WebPPicture` and frees it on every path.
    struct Picture(sys::WebPPicture);

    impl Drop for Picture {
        fn drop(&mut self) {
            // SAFETY: the picture was initialised by `WebPPictureInitInternal`; freeing an empty picture is allowed.
            unsafe { sys::WebPPictureFree(&mut self.0) }
        }
    }

    /// Owns a `WebPMemoryWriter` and frees its buffer.
    struct Writer(sys::WebPMemoryWriter);

    impl Drop for Writer {
        fn drop(&mut self) {
            // SAFETY: the writer was initialised by `WebPMemoryWriterInit`.
            unsafe { sys::WebPMemoryWriterClear(&mut self.0) }
        }
    }

    fn error_text(e: sys::WebPEncodingError) -> &'static str {
        use sys::WebPEncodingError as E;
        match e {
            E::VP8_ENC_ERROR_OUT_OF_MEMORY | E::VP8_ENC_ERROR_BITSTREAM_OUT_OF_MEMORY => "out of memory",
            E::VP8_ENC_ERROR_BAD_DIMENSION => "image too large (at most 16383 × 16383 pixels)",
            E::VP8_ENC_ERROR_PARTITION0_OVERFLOW | E::VP8_ENC_ERROR_PARTITION_OVERFLOW => "partition overflow",
            E::VP8_ENC_ERROR_FILE_TOO_BIG => "file too large (4 GB)",
            _ => "encoder failed",
        }
    }

    /// The bare bitstream (a plain RIFF file with one `VP8 ` or `VP8L` chunk) of `rgb` (8-bit RGB).
    pub(super) fn encode_bitstream(rgb: &[u8], width: usize, height: usize, p: Params) -> std::io::Result<Vec<u8>> {
        encode_bitstream_tuned(rgb, width, height, p, Tuning::DEFAULT)
    }

    /// Encoder effort: the lossless preset level (0–9), the lossy method (0–6) and whether libwebp may use a second thread.
    #[derive(Clone, Copy, Debug)]
    pub(super) struct Tuning {
        pub(super) lossless_level: i32,
        pub(super) lossy_method: i32,
        pub(super) threads: bool,
    }

    impl Tuning {
        const DEFAULT: Tuning = Tuning { lossless_level: LOSSLESS_LEVEL, lossy_method: LOSSY_METHOD, threads: THREADS };
    }

    pub(super) fn encode_bitstream_tuned(rgb: &[u8], width: usize, height: usize, p: Params, t: Tuning) -> std::io::Result<Vec<u8>> {
        let err = |t: &str| std::io::Error::other(format!("WebP: {t}"));
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || rgb.len() != width * height * 3 {
            return Err(err("bad buffer size"));
        }
        // SAFETY: all libwebp structs are initialised by their init functions before use; `rgb` holds width × height × 3
        // bytes (checked by the caller) and outlives the import, which copies it; the memory writer's buffer is copied
        // out before the writer is dropped.
        unsafe {
            let mut config = std::mem::MaybeUninit::<sys::WebPConfig>::uninit();
            if sys::WebPConfigInitInternal(config.as_mut_ptr(), sys::WebPPreset::WEBP_PRESET_DEFAULT, 75.0, sys::WEBP_ENCODER_ABI_VERSION as _) == 0 {
                return Err(err("encoder version mismatch"));
            }
            let mut config = config.assume_init();
            if p.lossless {
                if sys::WebPConfigLosslessPreset(&mut config, t.lossless_level) == 0 {
                    return Err(err("lossless preset"));
                }
                // keep the RGB values exactly (no near-lossless preprocessing)
                config.exact = 1;
            } else {
                config.quality = p.quality.clamp(1, 100) as f32;
                config.method = t.lossy_method;
                config.use_sharp_yuv = 1;
            }
            config.thread_level = t.threads as _;
            if sys::WebPValidateConfig(&config) == 0 {
                return Err(err("invalid settings"));
            }
            let mut pic = std::mem::MaybeUninit::<sys::WebPPicture>::uninit();
            if sys::WebPPictureInitInternal(pic.as_mut_ptr(), sys::WEBP_ENCODER_ABI_VERSION as _) == 0 {
                return Err(err("encoder version mismatch"));
            }
            let mut pic = Picture(pic.assume_init());
            // ARGB input for both modes: libwebp applies `use_sharp_yuv` only when it converts ARGB to YUV itself
            // (with YUV input the setting was silently ignored, measured: same bytes with and without it)
            pic.0.use_argb = 1;
            pic.0.width = width as _;
            pic.0.height = height as _;
            let mut writer = std::mem::MaybeUninit::<sys::WebPMemoryWriter>::uninit();
            sys::WebPMemoryWriterInit(writer.as_mut_ptr());
            let mut writer = Writer(writer.assume_init());
            pic.0.writer = Some(sys::WebPMemoryWrite);
            pic.0.custom_ptr = (&mut writer.0 as *mut sys::WebPMemoryWriter).cast();
            if sys::WebPPictureImportRGB(&mut pic.0, rgb.as_ptr(), (width * 3) as _) == 0 {
                return Err(err(error_text(pic.0.error_code)));
            }
            if sys::WebPEncode(&config, &mut pic.0) == 0 {
                return Err(err(error_text(pic.0.error_code)));
            }
            if writer.0.mem.is_null() || writer.0.size == 0 {
                return Err(err("empty output"));
            }
            Ok(std::slice::from_raw_parts(writer.0.mem, writer.0.size).to_vec())
        }
    }
}
#[cfg(not(target_arch = "wasm32"))]
use libwebp_encoder::*;

/// WebAssembly: no WebP export yet (libwebp is C).
#[cfg(target_arch = "wasm32")]
fn encode_bitstream(_rgb: &[u8], _width: usize, _height: usize, _p: Params) -> std::io::Result<Vec<u8>> {
    Err(std::io::Error::other("WebP: not available in this build"))
}

/// One RIFF chunk: FourCC, little-endian size, body, padding to an even length.
pub fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 9);
    out.extend_from_slice(kind);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// The chunks of a WebP file (FourCC, body) after the 12-byte RIFF header.
pub fn chunks(data: &[u8]) -> Option<Vec<([u8; 4], &[u8])>> {
    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return None;
    }
    let mut out = Vec::new();
    let mut at = 12;
    while at + 8 <= data.len() {
        let kind: [u8; 4] = data[at..at + 4].try_into().ok()?;
        let len = u32::from_le_bytes(data[at + 4..at + 8].try_into().ok()?) as usize;
        let body = data.get(at + 8..at + 8 + len)?;
        out.push((kind, body));
        at += 8 + len + (len & 1);
    }
    Some(out)
}

/// The `VP8X` header: flags and canvas size.
pub fn vp8x(flags: u8, width: usize, height: usize) -> Vec<u8> {
    let mut body = vec![flags, 0, 0, 0];
    body.extend_from_slice(&((width - 1) as u32).to_le_bytes()[..3]);
    body.extend_from_slice(&((height - 1) as u32).to_le_bytes()[..3]);
    chunk(b"VP8X", &body)
}

/// `VP8X` flag bits.
pub const FLAG_ICC: u8 = 0x20;
pub const FLAG_EXIF: u8 = 0x08;
pub const FLAG_XMP: u8 = 0x04;

/// A RIFF file from its chunks.
pub fn riff(parts: &[Vec<u8>]) -> Vec<u8> {
    let size: usize = 4 + parts.iter().map(Vec::len).sum::<usize>();
    let mut out = Vec::with_capacity(size + 8);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

/// Encodes `img` (samples in `space`) as a WebP file in memory, with the ICC profile of `space`.
pub fn encode(img: &Rgb16, space: Space, p: Params) -> std::io::Result<Vec<u8>> {
    if img.width == 0 || img.height == 0 || img.data.len() != img.width * img.height * 3 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "empty or inconsistent image"));
    }
    if img.width > MAX_SIDE || img.height > MAX_SIDE {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "WebP unterstützt Bildmaße bis 16.383 Pixel; für größere Bilder TIFF wählen"));
    }
    let bare = encode_bitstream(&img.to_rgb8(), img.width, img.height, p)?;
    let image = chunks(&bare).and_then(|c| c.into_iter().find(|(k, _)| k == b"VP8 " || k == b"VP8L")).ok_or_else(|| std::io::Error::other("WebP: no image chunk"))?;
    let icc = space.icc().map_err(std::io::Error::other)?;
    Ok(riff(&[vp8x(FLAG_ICC, img.width, img.height), chunk(b"ICCP", &icc), chunk(&image.0, image.1)]))
}

/// Writes `img` (samples in `space`) as a WebP file.
pub fn write(img: &Rgb16, path: &Path, space: Space, p: Params) -> std::io::Result<()> {
    let bytes = encode(img, space, p)?;
    let mut file = std::io::BufWriter::new(sysdirs::vfs::File::create(path)?);
    std::io::Write::write_all(&mut file, &bytes)?;
    crate::export::finish_file(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Smooth gradients, saturated patches and fine detail (16 bit).
    pub(crate) fn test_image(w: usize, h: usize) -> Rgb16 {
        let data = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let g = (x * 65535 / (w - 1)) as u16;
                match (y * 4 / h, x * 4 / w) {
                    (0, 0) => [62000, 4000, 3000],
                    (0, 1) => [3000, 60000, 5000],
                    (0, 2) => [2500, 3500, 61000],
                    (1, _) => [g, g, g],
                    _ => [g, (y * 65535 / (h - 1)) as u16, ((x * 7 + y * 13) % 65536) as u16],
                }
            })
            .collect();
        Rgb16 { width: w, height: h, data }
    }

    fn decode(bytes: &[u8]) -> (usize, usize, Vec<u8>, Option<Vec<u8>>, bool) {
        let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).expect("image-webp reads the file");
        let (w, h) = d.dimensions();
        let icc = d.icc_profile().unwrap();
        let lossy = d.is_lossy();
        let mut buf = vec![0u8; d.output_buffer_size().unwrap()];
        d.read_image(&mut buf).unwrap();
        (w as usize, h as usize, buf, icc, lossy)
    }

    #[test]
    fn lossless_round_trip_is_exact_with_profile() {
        let img = test_image(203, 117);
        for space in [Space::Srgb, Space::DisplayP3, Space::AdobeRgb, Space::ProPhotoRgb] {
            let bytes = encode(&img, space, Params { quality: 90, lossless: true }).unwrap();
            let (w, h, rgb, icc, lossy) = decode(&bytes);
            assert_eq!((w, h), (203, 117));
            assert!(!lossy);
            assert_eq!(rgb, img.to_rgb8(), "{space:?}: lossless samples change");
            assert_eq!(icc.as_deref(), Some(&space.icc().unwrap()[..]), "{space:?}: ICC profile");
        }
    }

    #[test]
    fn lossy_is_close_and_quality_orders_size() {
        let img = test_image(256, 192);
        let rgb = img.to_rgb8();
        let mut last = 0;
        for q in [40u8, 75, 92] {
            let bytes = encode(&img, Space::Srgb, Params { quality: q, lossless: false }).unwrap();
            let (w, h, out, icc, lossy) = decode(&bytes);
            assert_eq!((w, h), (256, 192));
            assert!(lossy);
            assert!(icc.is_some());
            let mean = rgb.iter().zip(&out).map(|(&a, &b)| (a as f64 - b as f64).abs()).sum::<f64>() / rgb.len() as f64;
            assert!(mean < 6.0, "q {q}: mean error {mean}");
            assert!(bytes.len() > last, "q {q}: higher quality must not get smaller");
            last = bytes.len();
        }
    }

    #[test]
    fn same_bytes_every_time_and_odd_sizes() {
        let img = test_image(17, 3);
        for lossless in [false, true] {
            let a = encode(&img, Space::Srgb, Params { quality: 92, lossless }).unwrap();
            let b = encode(&img, Space::Srgb, Params { quality: 92, lossless }).unwrap();
            assert_eq!(a, b);
            // RIFF size matches the file
            assert_eq!(u32::from_le_bytes(a[4..8].try_into().unwrap()) as usize + 8, a.len());
        }
    }

    #[test]
    /// Speed/size table of the encoder settings on real photos: `GRAINEO_WEBP_BENCH="a.png b.png"` (8-bit RGB PNG),
    /// `cargo test --release -p develop webp::tests::bench -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench() {
        let Ok(list) = std::env::var("GRAINEO_WEBP_BENCH") else { return };
        for path in list.split_whitespace() {
            let img = image::open(path).expect("PNG").to_rgb8();
            let (w, h) = (img.width() as usize, img.height() as usize);
            let rgb = img.into_raw();
            println!("{path} {w}x{h}");
            let run = |p: Params, t: Tuning| {
                let start = sysdirs::clock::Instant::now();
                let bytes = encode_bitstream_tuned(&rgb, w, h, p, t).unwrap();
                (start.elapsed().as_secs_f64(), bytes)
            };
            let lossless = Params { quality: 90, lossless: true };
            for level in 0..=9 {
                let (t0, b0) = run(lossless, Tuning { lossless_level: level, lossy_method: 4, threads: false });
                let (t1, b1) = run(lossless, Tuning { lossless_level: level, lossy_method: 4, threads: true });
                let (_, _, dec, _, _) = decode(&b1);
                assert_eq!(dec, rgb, "level {level}: not lossless");
                println!("lossless level {level}: {t0:.2} s / threads {t1:.2} s, {} bytes, same bytes with threads: {}", b0.len(), b0 == b1);
            }
            for method in [2, 3, 4, 5, 6] {
                let p = Params { quality: 90, lossless: false };
                let (t0, b0) = run(p, Tuning { lossless_level: 6, lossy_method: method, threads: false });
                let (t1, b1) = run(p, Tuning { lossless_level: 6, lossy_method: method, threads: true });
                println!("lossy q90 method {method}: {t0:.2} s / threads {t1:.2} s, {} bytes, same bytes with threads: {}", b0.len(), b0 == b1);
            }
        }
    }

    #[test]
    fn rejects_too_large_and_empty_images() {
        let too_wide = Rgb16 { width: MAX_SIDE + 1, height: 1, data: vec![0; (MAX_SIDE + 1) * 3] };
        assert!(encode(&too_wide, Space::Srgb, Params { quality: 90, lossless: false }).is_err());
        let empty = Rgb16 { width: 0, height: 0, data: vec![] };
        assert!(encode(&empty, Space::Srgb, Params { quality: 90, lossless: true }).is_err());
    }
}
