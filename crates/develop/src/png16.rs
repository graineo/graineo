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

/// Deflate `data` in parallel pieces of [`PIECE`] bytes: every piece on its own (raw deflate), ending with a sync flush
/// (byte aligned, not final), the last one with the final block when `last`. Returns the deflate bytes and the Adler-32
/// of `data`. Readers see one ordinary stream (the pieces only lose the 32 KiB history at their start).
fn deflate_pieces(data: &[u8], last: bool) -> (Vec<u8>, u32) {
    // `GRAINEO_PNG_SERIAL=1`: one thread (measurements)
    let serial = std::env::var_os("GRAINEO_PNG_SERIAL").is_some();
    let pieces: Vec<&[u8]> = if data.is_empty() { vec![data] } else { data.chunks(PIECE).collect() };
    let n = pieces.len();
    let one = |(i, p): (usize, &&[u8])| {
        let mut c = flate2::Compress::new(flate2::Compression::new(6), false);
        let flush = if last && i + 1 == n { flate2::FlushCompress::Finish } else { flate2::FlushCompress::Sync };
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
        (out, adler32(p), p.len())
    };
    let parts: Vec<(Vec<u8>, u32, usize)> = if serial { pieces.iter().enumerate().map(one).collect() } else { pieces.par_iter().enumerate().map(one).collect() };
    let mut out = Vec::with_capacity(parts.iter().map(|p| p.0.len()).sum::<usize>());
    let mut adler = 1u32;
    for (bytes, a, len) in &parts {
        out.extend_from_slice(bytes);
        adler = adler32_combine(adler, *a, *len);
    }
    (out, adler)
}

/// One zlib stream compressed in parallel pieces ([`deflate_pieces`]).
#[cfg(test)]
fn zlib_parallel(data: &[u8]) -> Vec<u8> {
    let (body, adler) = deflate_pieces(data, true);
    let mut out = vec![0x78, 0x9C];
    out.extend_from_slice(&body);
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

/// A 16-bit RGB PNG written band by band (the streaming export of very large images; [`write`] is one band): the
/// filtered rows of each band are deflated in parallel pieces and go out as IDAT chunks of one zlib stream.
pub struct Stream<W: Write> {
    w: W,
    width: usize,
    rows_left: usize,
    adler: u32,
}

impl<W: Write> Stream<W> {
    /// Signature, IHDR and the ICC profile (`icc` = name, profile, as an iCCP chunk).
    pub fn new(mut w: W, width: usize, height: usize, icc: Option<(&str, &[u8])>) -> io::Result<Self> {
        let (Some(wi), Some(hi)) = (u32::try_from(width).ok().filter(|&n| n > 0), u32::try_from(height).ok().filter(|&n| n > 0)) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "PNG: invalid image size"));
        };
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&wi.to_be_bytes());
        ihdr.extend_from_slice(&hi.to_be_bytes());
        ihdr.extend_from_slice(&[16, 2, 0, 0, 0]); // 16 bit, truecolour, deflate, adaptive filter, no interlace
        chunk(&mut out, b"IHDR", &ihdr);
        if let Some((name, profile)) = icc {
            let mut d = name.as_bytes().iter().copied().filter(|b| (32..127).contains(b)).take(79).collect::<Vec<u8>>();
            d.extend_from_slice(&[0, 0]);
            d.extend_from_slice(&zlib(profile));
            chunk(&mut out, b"iCCP", &d);
        }
        // zlib header of the IDAT stream
        chunk(&mut out, b"IDAT", &[0x78, 0x9C]);
        w.write_all(&out)?;
        Ok(Self { w, width, rows_left: height, adler: 1 })
    }

    /// The next rows (16-bit RGB samples, `width` × 3 per row, from the top). After the last row the stream is closed.
    pub fn rows(&mut self, data: &[u16]) -> io::Result<()> {
        let n = data.len() / (self.width * 3).max(1);
        if n * self.width * 3 != data.len() || n > self.rows_left {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "PNG: image data does not match the size"));
        }
        // filtered scanlines: filter 1 (Sub), 6 bytes per pixel, big-endian samples
        let row = self.width * 6;
        let mut raw = vec![0u8; (row + 1) * n];
        raw.par_chunks_mut(row + 1).zip(data.par_chunks(self.width * 3)).for_each(|(o, src)| {
            o[0] = 1;
            let line = &mut o[1..];
            for (i, v) in src.iter().enumerate() {
                line[2 * i..2 * i + 2].copy_from_slice(&v.to_be_bytes());
            }
            for i in (6..row).rev() {
                line[i] = line[i].wrapping_sub(line[i - 6]);
            }
        });
        self.rows_left -= n;
        let last = self.rows_left == 0;
        let (body, adler) = deflate_pieces(&raw, last);
        drop(raw);
        self.adler = adler32_combine(self.adler, adler, (row + 1) * n);
        let mut out = Vec::with_capacity(body.len() + 32);
        chunk(&mut out, b"IDAT", &body);
        if last {
            chunk(&mut out, b"IDAT", &self.adler.to_be_bytes());
            chunk(&mut out, b"IEND", &[]);
        }
        self.w.write_all(&out)
    }

    /// Check that every row came and hand back the writer (flushed).
    pub fn finish(mut self) -> io::Result<W> {
        if self.rows_left > 0 {
            return Err(io::Error::other("PNG: image incomplete"));
        }
        self.w.flush()?;
        Ok(self.w)
    }
}

/// Writes `img` as 16-bit RGB PNG; `icc` (name, profile) goes into an iCCP chunk.
pub fn write(img: &Rgb16, path: &std::path::Path, icc: Option<(&str, &[u8])>) -> io::Result<()> {
    if img.data.len() != img.width * img.height * 3 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "PNG: image data does not match the size"));
    }
    let mut png = Stream::new(io::BufWriter::new(sysdirs::vfs::File::create(path)?), img.width, img.height, icc)?;
    png.rows(&img.data)?;
    crate::export::finish_file(png.finish()?)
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

    /// Written in bands of different heights (more than one deflate piece per band), the PNG decodes to the image.
    #[test]
    fn stream_in_bands_decodes() {
        let (w, h) = (700usize, 1300usize);
        let data: Vec<u16> = (0..w * h * 3).map(|i| ((i * 2654435761usize) >> 7) as u16 ^ (i as u16)).collect();
        let dir = sysdirs::temp_dir().join(format!("png16-stream-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        let mut png = Stream::new(io::BufWriter::new(sysdirs::vfs::File::create(&path).unwrap()), w, h, None).unwrap();
        let mut y = 0;
        for rows in [1usize, 600, 0, 699] {
            png.rows(&data[y * w * 3..(y + rows) * w * 3]).unwrap();
            y += rows;
        }
        png.finish().unwrap();
        let img = image::open(&path).unwrap().into_rgb16();
        assert_eq!((img.width() as usize, img.height() as usize), (w, h));
        assert!(img.into_raw() == data);
        sysdirs::vfs::remove_dir_all(&dir).ok();
    }
}
