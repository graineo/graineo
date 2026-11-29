//! 16-bit PNG (RGB, ICC profile in iCCP, Sub filter, zlib). Own minimal writer after the PNG
//! specification; no extra dependency.

use std::io::{self, Write};

use rayon::prelude::*;

use crate::Rgb16;

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut h = crc32fast::Hasher::new();
    h.update(kind);
    h.update(data);
    out.extend_from_slice(&h.finalize().to_be_bytes());
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::with_capacity(data.len() / 2), flate2::Compression::new(6));
    let _ = e.write_all(data);
    e.finish().unwrap_or_default()
}

/// Bytes per piece of the parallel deflate.
const PIECE: usize = 4 << 20;

/// One zlib stream compressed in parallel pieces: every piece is deflated on its own and ends with a sync flush (byte
/// aligned, not final), the last one with the final block; the Adler-32 checksums of the pieces are combined. Readers
/// see one ordinary stream (the pieces only lose the 32 KiB history at their start, a few bytes per piece).
fn zlib_parallel(data: &[u8]) -> Vec<u8> {
    // `GRAINEO_PNG_SERIAL=1`: one stream on one thread as before (measurements)
    if data.len() < 2 * PIECE || rayon::current_num_threads() < 2 || std::env::var_os("GRAINEO_PNG_SERIAL").is_some() {
        return zlib(data);
    }
    let pieces: Vec<&[u8]> = data.chunks(PIECE).collect();
    let n = pieces.len();
    let parts: Vec<(Vec<u8>, u32)> = pieces
        .par_iter()
        .enumerate()
        .map(|(i, p)| {
            let mut c = flate2::Compress::new(flate2::Compression::new(6), false);
            let flush = if i + 1 == n { flate2::FlushCompress::Finish } else { flate2::FlushCompress::Sync };
            let mut out = Vec::with_capacity(p.len() / 2 + 4096);
            loop {
                let done_in = c.total_in() as usize;
                let status = c.compress_vec(&p[done_in..], &mut out, flush).unwrap_or(flate2::Status::BufError);
                let all_in = c.total_in() as usize == p.len();
                let finished = match flush {
                    flate2::FlushCompress::Finish => status == flate2::Status::StreamEnd,
                    _ => all_in && out.len() < out.capacity(),
                };
                if finished {
                    break;
                }
                out.reserve(out.capacity().max(64 << 10));
            }
            (out, adler32(p))
        })
        .collect();
    let mut out = Vec::with_capacity(parts.iter().map(|p| p.0.len()).sum::<usize>() + 6);
    out.extend_from_slice(&[0x78, 0x9C]);
    let mut adler = 1u32;
    for ((bytes, a), p) in parts.iter().zip(&pieces) {
        out.extend_from_slice(bytes);
        adler = adler32_combine(adler, *a, p.len());
    }
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

const ADLER_BASE: u32 = 65521;

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    // 5552: the largest n for which the sums cannot overflow 32 bits before the reduction
    for block in data.chunks(5552) {
        for &v in block {
            a += v as u32;
            b += a;
        }
        a %= ADLER_BASE;
        b %= ADLER_BASE;
    }
    (b << 16) | a
}

/// Adler-32 of the concatenation from the checksums of both parts (`len2` = length of the second part), as zlib's
/// `adler32_combine`.
fn adler32_combine(a1: u32, a2: u32, len2: usize) -> u32 {
    let base = ADLER_BASE as u64;
    let rem = len2 as u64 % base;
    let mut sum1 = (a1 & 0xffff) as u64;
    let mut sum2 = (rem * sum1) % base;
    sum1 += (a2 & 0xffff) as u64 + base - 1;
    sum2 += ((a1 >> 16) & 0xffff) as u64 + ((a2 >> 16) & 0xffff) as u64 + base - rem;
    if sum1 >= base {
        sum1 -= base;
    }
    if sum1 >= base {
        sum1 -= base;
    }
    if sum2 >= base << 1 {
        sum2 -= base << 1;
    }
    if sum2 >= base {
        sum2 -= base;
    }
    ((sum2 << 16) | sum1) as u32
}

/// Writes `img` as 16-bit RGB PNG; `icc` (name, profile) goes into an iCCP chunk.
pub fn write(img: &Rgb16, path: &std::path::Path, icc: Option<(&str, &[u8])>) -> io::Result<()> {
    let (w, h) = (u32::try_from(img.width).ok().filter(|&n| n > 0), u32::try_from(img.height).ok().filter(|&n| n > 0));
    let (Some(w), Some(h)) = (w, h) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "PNG: ungültige Bildmaße"));
    };
    if img.data.len() != img.width * img.height * 3 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "PNG: Bilddaten passen nicht zu den Maßen"));
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[16, 2, 0, 0, 0]); // 16 bit, truecolour, deflate, adaptive filter, no interlace
    chunk(&mut out, b"IHDR", &ihdr);
    if let Some((name, profile)) = icc {
        let mut d = name.as_bytes().iter().copied().filter(|b| (32..127).contains(b)).take(79).collect::<Vec<u8>>();
        d.extend_from_slice(&[0, 0]);
        d.extend_from_slice(&zlib(profile));
        chunk(&mut out, b"iCCP", &d);
    }
    // filtered scanlines: filter 1 (Sub), 6 bytes per pixel, big-endian samples
    let row = img.width * 6;
    let mut raw = vec![0u8; (row + 1) * img.height];
    raw.par_chunks_mut(row + 1).zip(img.data.par_chunks(img.width * 3)).for_each(|(o, src)| {
        o[0] = 1;
        let line = &mut o[1..];
        for (i, v) in src.iter().enumerate() {
            line[2 * i..2 * i + 2].copy_from_slice(&v.to_be_bytes());
        }
        for i in (6..row).rev() {
            line[i] = line[i].wrapping_sub(line[i - 6]);
        }
    });
    chunk(&mut out, b"IDAT", &zlib_parallel(&raw));
    chunk(&mut out, b"IEND", &[]);
    let mut f = io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(&out)?;
    f.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parallel stream inflates to the input, with a correct Adler-32 (checked by the decoder).
    #[test]
    fn parallel_zlib_roundtrip() {
        use std::io::Read;
        let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
        let mut s = 99u32;
        let data: Vec<u8> = (0..3 * PIECE + 12345)
            .map(|i| {
                s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
                if i % 7 == 0 { (s >> 24) as u8 } else { (i / 3 % 251) as u8 }
            })
            .collect();
        let z = pool.install(|| zlib_parallel(&data));
        let mut back = Vec::new();
        flate2::read::ZlibDecoder::new(&z[..]).read_to_end(&mut back).unwrap();
        assert!(back == data);
        assert_eq!(adler32(&data), u32::from_be_bytes(z[z.len() - 4..].try_into().unwrap()));
        let plain = zlib(&data);
        assert!(z.len() < plain.len() + plain.len() / 50, "size {} vs {}", z.len(), plain.len());
    }
}
