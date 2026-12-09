//! Cheap structural check of a TIFF file before it is handed to ImageIO: every strip and tile (offset + length)
//! must lie inside the file. A truncated TIFF (strip offsets beyond the end of the file) made ImageIO's subsampled
//! TIFF decoder spin forever instead of failing (tester logs 1.8.0: five cores busy, the grid took 47 minutes).
//!
//! Reads only the header, the first IFD (the page ImageIO previews) and the offset/length arrays (classic TIFF and BigTIFF, both byte orders);
//! never the image data. Anything the check does not understand passes (ImageIO decides), only proven damage fails.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// At most this many entries per offset array are read (huge tiled images have many; beyond this the check passes).
const MAX_VALUES: u64 = 1 << 20;

const STRIP_OFFSETS: u16 = 273;
const STRIP_BYTE_COUNTS: u16 = 279;
const TILE_OFFSETS: u16 = 324;
const TILE_BYTE_COUNTS: u16 = 325;

struct Reader {
    f: File,
    le: bool,
    big: bool,
    len: u64,
}

impl Reader {
    fn bytes<const N: usize>(&mut self, at: u64) -> Option<[u8; N]> {
        if at.checked_add(N as u64)? > self.len {
            return None;
        }
        self.f.seek(SeekFrom::Start(at)).ok()?;
        let mut b = [0u8; N];
        self.f.read_exact(&mut b).ok()?;
        Some(b)
    }
    fn u16(&mut self, at: u64) -> Option<u16> {
        let b = self.bytes::<2>(at)?;
        Some(if self.le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }
    fn u32(&mut self, at: u64) -> Option<u32> {
        let b = self.bytes::<4>(at)?;
        Some(if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }
    fn u64(&mut self, at: u64) -> Option<u64> {
        let b = self.bytes::<8>(at)?;
        Some(if self.le { u64::from_le_bytes(b) } else { u64::from_be_bytes(b) })
    }
    /// An offset field (4 bytes classic, 8 bytes BigTIFF).
    fn offset(&mut self, at: u64) -> Option<u64> {
        if self.big { self.u64(at) } else { self.u32(at).map(u64::from) }
    }
    /// Values of one entry (SHORT, LONG or LONG8), `None` for other types or unreadable arrays.
    fn values(&mut self, entry: u64) -> Option<Vec<u64>> {
        let kind = self.u16(entry + 2)?;
        let count = if self.big { self.u64(entry + 4)? } else { u64::from(self.u32(entry + 4)?) };
        let size: u64 = match kind {
            3 => 2,
            4 | 13 => 4,
            16 | 17 => 8,
            _ => return None,
        };
        if count == 0 || count > MAX_VALUES {
            return None;
        }
        let inline = if self.big { 8 } else { 4 };
        let value_at = entry + if self.big { 12 } else { 8 };
        let start = if count * size <= inline { value_at } else { self.offset(value_at)? };
        // the array itself lies outside the file: damaged
        if start.checked_add(count * size).is_none_or(|end| end > self.len) {
            return Some(Vec::new());
        }
        self.f.seek(SeekFrom::Start(start)).ok()?;
        let mut raw = vec![0u8; (count * size) as usize];
        self.f.read_exact(&mut raw).ok()?;
        let read = |c: &[u8]| -> u64 {
            match (c.len(), self.le) {
                (2, true) => u64::from(u16::from_le_bytes([c[0], c[1]])),
                (2, false) => u64::from(u16::from_be_bytes([c[0], c[1]])),
                (4, true) => u64::from(u32::from_le_bytes([c[0], c[1], c[2], c[3]])),
                (4, false) => u64::from(u32::from_be_bytes([c[0], c[1], c[2], c[3]])),
                (_, true) => u64::from_le_bytes(c.try_into().unwrap_or_default()),
                (_, false) => u64::from_be_bytes(c.try_into().unwrap_or_default()),
            }
        };
        Some(raw.chunks_exact(size as usize).map(read).collect())
    }
}

/// `Err(reason)` when the TIFF at `path` is provably damaged (an IFD, a strip or a tile beyond the end of the file);
/// `Ok(())` otherwise, also for files that are not TIFF or that the check does not understand.
pub fn check(path: &Path) -> Result<(), String> {
    let Ok(f) = File::open(path) else { return Ok(()) };
    let Some(len) = f.metadata().ok().map(|m| m.len()) else { return Ok(()) };
    let mut r = Reader { f, le: true, big: false, len };
    let Some(head) = r.bytes::<4>(0) else { return Ok(()) };
    r.le = match &head[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return Ok(()),
    };
    let magic = r.u16(2).unwrap_or(0);
    r.big = match magic {
        42 => false,
        43 => true,
        _ => return Ok(()),
    };
    let first = if r.big { r.u64(8) } else { r.u32(4).map(u64::from) };
    let Some(ifd) = first else { return Err("TIFF-Kopf abgeschnitten".into()) };
    // only the first page counts: ImageIO previews page 0 (index 0 in `imageio::thumb`), further pages (reduced
    // images, a broken thumbnail page) are never decoded for it; damage there must not cost a readable image
    let count = if r.big { r.u64(ifd) } else { r.u16(ifd).map(u64::from) };
    let Some(count) = count else { return Err("TIFF-Verzeichnis hinter dem Dateiende".into()) };
    let (entry_size, head_size) = if r.big { (20u64, 8u64) } else { (12, 2) };
    let entries = ifd + head_size;
    if count > 4096 || entries + count * entry_size > len {
        return Err("TIFF-Verzeichnis abgeschnitten".into());
    }
    let mut found: [Option<Vec<u64>>; 4] = Default::default();
    for i in 0..count {
        let e = entries + i * entry_size;
        let slot = match r.u16(e) {
            Some(STRIP_OFFSETS) => 0,
            Some(STRIP_BYTE_COUNTS) => 1,
            Some(TILE_OFFSETS) => 2,
            Some(TILE_BYTE_COUNTS) => 3,
            _ => continue,
        };
        found[slot] = r.values(e);
    }
    for (offs, lens) in [(&found[0], &found[1]), (&found[2], &found[3])] {
        if let (Some(o), Some(l)) = (offs, lens) {
            if o.is_empty() || l.is_empty() {
                return Err("TIFF-Streifentabelle hinter dem Dateiende".into());
            }
            if o.iter().zip(l.iter()).any(|(&o, &l)| o.checked_add(l).is_none_or(|end| end > len)) {
                return Err("TIFF-Bilddaten hinter dem Dateiende (Datei abgeschnitten)".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small classic little-endian TIFF: 8×8 grey, `strips` strips of 8 bytes each.
    pub(crate) fn tiff(strips: u32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"II");
        b.extend_from_slice(&42u16.to_le_bytes());
        b.extend_from_slice(&8u32.to_le_bytes());
        let n_entries = 8u16;
        let ifd_len = 2 + 12 * n_entries as u32 + 4;
        let arrays = 8 + ifd_len;
        let data = arrays + 8 * strips;
        let entry = |tag: u16, kind: u16, count: u32, value: u32, b: &mut Vec<u8>| {
            b.extend_from_slice(&tag.to_le_bytes());
            b.extend_from_slice(&kind.to_le_bytes());
            b.extend_from_slice(&count.to_le_bytes());
            b.extend_from_slice(&value.to_le_bytes());
        };
        b.extend_from_slice(&n_entries.to_le_bytes());
        entry(256, 4, 1, 8, &mut b);
        entry(257, 4, 1, 8, &mut b);
        entry(258, 3, 1, 8, &mut b);
        entry(259, 3, 1, 1, &mut b);
        entry(262, 3, 1, 1, &mut b);
        entry(STRIP_OFFSETS, 4, strips, if strips == 1 { data } else { arrays }, &mut b);
        entry(278, 4, 1, 8 / strips, &mut b);
        entry(STRIP_BYTE_COUNTS, 4, strips, if strips == 1 { 64 } else { arrays + 4 * strips }, &mut b);
        b.extend_from_slice(&0u32.to_le_bytes());
        if strips > 1 {
            for i in 0..strips {
                b.extend_from_slice(&(data + i * 64 / strips).to_le_bytes());
            }
            for _ in 0..strips {
                b.extend_from_slice(&(64 / strips).to_le_bytes());
            }
        }
        while b.len() < data as usize {
            b.push(0);
        }
        b.extend(std::iter::repeat_n(128u8, 64));
        b
    }

    struct DirGuard(std::path::PathBuf);
    impl DirGuard {
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for DirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write(dir: &Path, name: &str, b: &[u8]) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, b).unwrap();
        p
    }

    #[test]
    fn intact_tiff_passes_and_truncated_ones_fail() {
        let dir = std::env::temp_dir().join(format!("graineo-tiff-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = DirGuard(dir);
        for strips in [1, 2] {
            let good = tiff(strips);
            assert_eq!(check(&write(dir.path(), "ok.tif", &good)), Ok(()));
            // the image data cut off: strip beyond the end of the file
            let cut = &good[..good.len() - 10];
            assert!(check(&write(dir.path(), "cut.tif", cut)).is_err(), "strips {strips}");
        }
        // cut inside the IFD
        assert!(check(&write(dir.path(), "ifd.tif", &tiff(2)[..40])).is_err());
        // only the header
        assert!(check(&write(dir.path(), "head.tif", &tiff(1)[..8])).is_err());
        // a second page (thumbnail) cut off: the first page is intact and previews, the file passes
        let mut two = tiff(1);
        let second = two.len() as u32;
        two.extend_from_slice(&tiff(1)[8..]);
        let link = 8 + 2 + 12 * 8;
        two[link..link + 4].copy_from_slice(&second.to_le_bytes());
        // the second page's strip offset still points into its own copy, now shifted: point it beyond the end
        let so = second as usize + 2 + 12 * 5 + 8;
        let beyond = two.len() as u32 + 1000;
        two[so..so + 4].copy_from_slice(&beyond.to_le_bytes());
        assert_eq!(check(&write(dir.path(), "two.tif", &two)), Ok(()));
        // the same damage on the first page fails
        let mut first = tiff(1);
        let so = 8 + 2 + 12 * 5 + 8;
        let beyond = first.len() as u32 + 1000;
        first[so..so + 4].copy_from_slice(&beyond.to_le_bytes());
        assert!(check(&write(dir.path(), "first.tif", &first)).is_err());
        // not a TIFF: passes (ImageIO decides)
        assert_eq!(check(&write(dir.path(), "x.jpg", b"\xff\xd8\xff\xe0 not a tiff")), Ok(()));
    }
}
