//! Parallel baseline JPEG encoding (8-bit RGB).
//!
//! The image is cut into horizontal strips of whole MCU rows. Every strip is encoded on its own (rayon, in the pool
//! the caller runs in) with the same quality, sampling and standard tables, and the entropy-coded segments are joined
//! with restart markers (ITU-T T.81: DRI in the header, RSTn between the strips). A restart resets the DC predictors
//! exactly as the start of a separate strip does, and every 8×8 block, its DCT and its quantisation are those of the
//! single-threaded encode (strips start on MCU boundaries, chroma subsampling stays inside an MCU). A decoder therefore
//! produces the same pixels as for the single-threaded file; only the bytes differ by the restart markers.

use rayon::prelude::*;

/// Below this many pixels one thread encodes the whole image (the result is then byte-identical to
/// `jpeg_encoder::Encoder` alone).
const PARALLEL_MIN_PIXELS: usize = 1 << 20;

/// Encode `rgb` (8-bit RGB, `width × height`) as baseline JPEG with `quality`, optionally with an ICC profile.
/// Sampling as `jpeg_encoder` chooses it by default (4:2:0 below quality 90, otherwise 4:4:4).
pub fn encode_rgb(rgb: &[u8], width: u16, height: u16, quality: u8, icc: Option<&[u8]>) -> Result<Vec<u8>, jpeg_encoder::EncodingError> {
    let (w, h) = (width as usize, height as usize);
    if rgb.len() < w * h * 3 || w == 0 || h == 0 {
        // let the encoder report the error
        return encode_one(rgb, width, height, quality, icc);
    }
    let sampling = if quality < 90 { jpeg_encoder::SamplingFactor::F_2_2 } else { jpeg_encoder::SamplingFactor::F_1_1 };
    let mcu = if quality < 90 { 16 } else { 8 };
    let mcu_cols = w.div_ceil(mcu);
    let mcu_rows = h.div_ceil(mcu);
    let threads = rayon::current_num_threads().max(1);
    // `GRAINEO_JPEG_SERIAL=1`: one thread as before (measurements)
    if w * h < PARALLEL_MIN_PIXELS || threads == 1 || std::env::var_os("GRAINEO_JPEG_SERIAL").is_some() || mcu_rows < 2 || mcu_cols > u16::MAX as usize {
        return encode_one(rgb, width, height, quality, icc);
    }
    // MCU rows per strip: about three strips per thread (load balance), restart interval ≤ 65535 MCUs
    let max_rows = (u16::MAX as usize / mcu_cols).max(1);
    let rows_per_strip = mcu_rows.div_ceil(threads * 3).clamp(1, max_rows);
    let strips = mcu_rows.div_ceil(rows_per_strip);
    if strips < 2 {
        return encode_one(rgb, width, height, quality, icc);
    }
    let strip_h = rows_per_strip * mcu;
    let interval = (rows_per_strip * mcu_cols) as u16;
    let parts: Vec<Result<Vec<u8>, jpeg_encoder::EncodingError>> = (0..strips)
        .into_par_iter()
        .map(|i| {
            let y0 = i * strip_h;
            let y1 = ((i + 1) * strip_h).min(h);
            let data = &rgb[y0 * w * 3..y1 * w * 3];
            let mut out = Vec::with_capacity(data.len() / 6);
            let mut enc = jpeg_encoder::Encoder::new(&mut out, quality);
            enc.set_sampling_factor(sampling);
            if i == 0 {
                enc.set_restart_interval(interval);
                if let Some(p) = icc {
                    enc.add_icc_profile(p)?;
                }
            }
            enc.encode(data, width, (y1 - y0) as u16, jpeg_encoder::ColorType::Rgb)?;
            Ok(out)
        })
        .collect();
    let mut parts = parts.into_iter().collect::<Result<Vec<_>, _>>()?;
    let first = std::mem::take(&mut parts[0]);
    let mut out = Vec::with_capacity(parts.iter().map(Vec::len).sum::<usize>() + first.len() + 2 * strips);
    let Some(first_scan) = scan_start(&first) else { return encode_one(rgb, width, height, quality, icc) };
    if !first.ends_with(&[0xFF, 0xD9]) {
        return encode_one(rgb, width, height, quality, icc);
    }
    out.extend_from_slice(&first[..first.len() - 2]);
    if !patch_height(&mut out[..first_scan], height) {
        return encode_one(rgb, width, height, quality, icc);
    }
    for (i, p) in parts.iter().enumerate().skip(1) {
        let (Some(s), true) = (scan_start(p), p.ends_with(&[0xFF, 0xD9])) else { return encode_one(rgb, width, height, quality, icc) };
        out.extend_from_slice(&[0xFF, 0xD0 + ((i - 1) % 8) as u8]);
        out.extend_from_slice(&p[s..p.len() - 2]);
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}

fn encode_one(rgb: &[u8], width: u16, height: u16, quality: u8, icc: Option<&[u8]>) -> Result<Vec<u8>, jpeg_encoder::EncodingError> {
    let mut out = Vec::with_capacity(rgb.len() / 6);
    let mut enc = jpeg_encoder::Encoder::new(&mut out, quality);
    if let Some(p) = icc {
        enc.add_icc_profile(p)?;
    }
    enc.encode(rgb, width, height, jpeg_encoder::ColorType::Rgb)?;
    Ok(out)
}

/// Offset of the first entropy-coded byte (just after the SOS segment); `None` if the header is not as expected.
fn scan_start(jpeg: &[u8]) -> Option<usize> {
    let mut i = 2; // after SOI
    while i + 4 <= jpeg.len() {
        if jpeg[i] != 0xFF {
            return None;
        }
        let marker = jpeg[i + 1];
        let len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
        if marker == 0xDA {
            return Some(i + 2 + len).filter(|&s| s <= jpeg.len());
        }
        i += 2 + len;
    }
    None
}

/// Write the full image height into the SOF0 segment of the header.
fn patch_height(header: &mut [u8], height: u16) -> bool {
    let mut i = 2;
    while i + 9 <= header.len() {
        if header[i] != 0xFF {
            return false;
        }
        let marker = header[i + 1];
        let len = u16::from_be_bytes([header[i + 2], header[i + 3]]) as usize;
        if marker == 0xC0 {
            header[i + 5..i + 7].copy_from_slice(&height.to_be_bytes());
            return true;
        }
        i += 2 + len;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_image(w: usize, h: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(w * h * 3);
        let mut s = 0x1234_5678u32;
        for y in 0..h {
            for x in 0..w {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let n = (s & 31) as usize;
                v.push(((x * 255 / w + n) % 256) as u8);
                v.push(((y * 255 / h + 2 * n) % 256) as u8);
                v.push((((x ^ y) & 255) + n).min(255) as u8);
            }
        }
        v
    }

    fn decode(jpeg: &[u8]) -> (Vec<u8>, u16, u16) {
        let mut d = jpeg_decoder::Decoder::new(jpeg);
        let px = d.decode().expect("decodes");
        let info = d.info().unwrap();
        (px, info.width, info.height)
    }

    /// The parallel file decodes to exactly the pixels of the single-threaded file, at 4:4:4 and 4:2:0, also with sizes
    /// that are not a multiple of the MCU, and keeps the ICC profile.
    #[test]
    fn parallel_jpeg_decodes_identically() {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
        for (w, h, q) in [(1501usize, 1003usize, 90u8), (1203, 997, 85), (1024, 1024, 95), (2000, 600, 70)] {
            let img = test_image(w, h);
            let icc = vec![7u8; 600];
            let single = encode_one(&img, w as u16, h as u16, q, Some(&icc)).unwrap();
            let par = pool.install(|| encode_rgb(&img, w as u16, h as u16, q, Some(&icc))).unwrap();
            assert_ne!(single, par, "{w}×{h} q{q}: expected restart markers");
            let (a, aw, ah) = decode(&single);
            let (b, bw, bh) = decode(&par);
            assert_eq!((aw, ah), (bw, bh));
            assert_eq!((bw as usize, bh as usize), (w, h));
            assert!(a == b, "{w}×{h} q{q}: pixels differ");
            let mut d = jpeg_decoder::Decoder::new(&par[..]);
            d.decode().unwrap();
            assert_eq!(d.icc_profile().as_deref(), Some(&icc[..]));
        }
    }

    /// Small images stay byte-identical to the plain encoder.
    #[test]
    fn small_jpeg_unchanged() {
        let img = test_image(300, 200);
        assert_eq!(encode_rgb(&img, 300, 200, 92, None).unwrap(), encode_one(&img, 300, 200, 92, None).unwrap());
    }
}
