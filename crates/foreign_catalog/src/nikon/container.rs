//! Finding XMP packets inside image files without reading the whole file: TIFF/NEF IFD0 tag 700, JPEG APP1, and the
//! "NIKON APP" trailer.
//!
//! Trailer layout (as ExifTool describes it, used as facts only): the last 20 bytes are a big-endian u32 total length,
//! six zero bytes and `/NIKON APP`; the block starts `total` bytes before the end with `NIKON APP\0` in a 0x40-byte
//! header, followed by records `id:u32be, len:u32be, payload` (id 1 = XMP) up to a `(0, 0)` record. ExifTool
//! confirms the trailer in JPEG files; whether NX Studio writes it into NEF files is **[unconfirmed]**.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Embedded packets above this size are ignored.
pub const MAX_XMP: u64 = 16 * 1024 * 1024;

fn read_at(f: &mut File, offset: u64, len: u64) -> std::io::Result<Vec<u8>> {
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0; len as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

/// XMP payload of a "NIKON APP" trailer, if the file ends with one. `Err` = trailer present but broken.
pub fn trailer_xmp(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    if size < 20 + 0x40 {
        return Ok(None);
    }
    let tail = read_at(&mut f, size - 20, 20)?;
    if &tail[10..20] != b"/NIKON APP" {
        return Ok(None);
    }
    let total = u32::from_be_bytes([tail[0], tail[1], tail[2], tail[3]]) as u64;
    let broken = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("NIKON APP trailer: {what}"));
    if total < 20 + 0x40 || total > size || total > MAX_XMP + 0x1000 {
        return Err(broken("bad length"));
    }
    let block = read_at(&mut f, size - total, total)?;
    if !block.starts_with(b"NIKON APP\0") {
        return Err(broken("no header"));
    }
    let end = block.len() - 20;
    let mut pos = 0x40;
    while pos + 8 <= end {
        let id = u32::from_be_bytes(block[pos..pos + 4].try_into().unwrap_or_default());
        let len = u32::from_be_bytes(block[pos + 4..pos + 8].try_into().unwrap_or_default()) as usize;
        if id == 0 && len == 0 {
            break;
        }
        let start = pos + 8;
        let stop = start.checked_add(len).filter(|s| *s <= end).ok_or_else(|| broken("record runs past the end"))?;
        if id == 1 {
            return Ok(Some(block[start..stop].to_vec()));
        }
        pos = stop;
    }
    Ok(None)
}

/// XMP of IFD0 tag 700 in a TIFF-based file (NEF, NRW, TIFF).
pub fn tiff_xmp(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    if size < 8 {
        return Ok(None);
    }
    let head = read_at(&mut f, 0, 8)?;
    let le = match &head[0..4] {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return Ok(None),
    };
    let u16_ = |b: &[u8]| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) };
    let u32_ = |b: &[u8]| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) };
    let ifd = u32_(&head[4..8]) as u64;
    if ifd + 2 > size {
        return Ok(None);
    }
    let count = u16_(&read_at(&mut f, ifd, 2)?) as u64;
    if count == 0 || ifd + 2 + count * 12 > size {
        return Ok(None);
    }
    let entries = read_at(&mut f, ifd + 2, count * 12)?;
    for e in entries.chunks_exact(12) {
        if u16_(&e[0..2]) != 700 {
            continue;
        }
        let n = u32_(&e[4..8]) as u64;
        if n == 0 || n > MAX_XMP {
            return Ok(None);
        }
        if n <= 4 {
            return Ok(Some(e[8..8 + n as usize].to_vec()));
        }
        let off = u32_(&e[8..12]) as u64;
        if off + n > size {
            return Ok(None);
        }
        return read_at(&mut f, off, n).map(Some);
    }
    Ok(None)
}

/// XMP of the APP1 segment of a JPEG file.
pub fn jpeg_xmp(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    const SIG: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let mut pos = 2u64;
    if size < 4 || read_at(&mut f, 0, 2)? != [0xFF, 0xD8] {
        return Ok(None);
    }
    while pos + 4 <= size {
        let h = read_at(&mut f, pos, 4)?;
        if h[0] != 0xFF {
            return Ok(None);
        }
        let marker = h[1];
        if marker == 0xDA || marker == 0xD9 {
            return Ok(None); // image data starts: no more metadata segments
        }
        let len = u16::from_be_bytes([h[2], h[3]]) as u64;
        if len < 2 || pos + 2 + len > size {
            return Ok(None);
        }
        if marker == 0xE1 && len - 2 > SIG.len() as u64 {
            let seg = read_at(&mut f, pos + 4, len - 2)?;
            if let Some(x) = seg.strip_prefix(SIG) {
                return Ok(Some(x.to_vec()));
            }
        }
        pos += 2 + len;
    }
    Ok(None)
}
