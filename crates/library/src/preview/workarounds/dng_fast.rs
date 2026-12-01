//! Workaround `dng_fast`: embedded preview JPEG of a DNG read straight from the file.
//!
//! - **Gap in rawler:** rawler has no way to read only part of a file. `RawSource::new` maps the whole file with
//!   `populate` and `WillNeed`/`Sequential`, so every thumbnail reads all of it (20-80 MB), and a source built from the
//!   start of the file alone cannot reach a preview stored behind the raw data. (Decoding the preview itself works:
//!   from the whole file rawler gives the same image.)
//! - **Affected files:** DNG from cameras and converters with a JPEG preview in IFD0 or a SubIFD (NewSubFileType 1,
//!   Compression 6 or 7, 8 bit, one strip), usually at the end of the file. Matters most on memory cards and NAS.
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler can deliver such a preview from a source that holds only the start of the file (reading
//!   the rest on demand through the path), with the same image (same size, mean difference ≤ 1 code). Measure
//!   thumbnail times on a memory card before removing.
//! - **Expiry test:** `upstream_gap_dng_fast` (below; `cargo test -p library upstream_gap_`).

use std::path::Path;

use image::RgbImage;

use crate::preview::{jpeg_downscaled, read_header, tiff_finish, Meta, Tiff};

/// DNG: the preview JPEGs often sit behind the raw data at the end of the file. The directory at the
/// start gives their location; only the start and the block of the best-fitting preview
/// (the smallest that reaches `min`) are read instead of the whole file (~30 MB).
pub(in crate::preview) fn dng_fast(path: &Path, min: u32) -> Option<(RgbImage, Meta)> {
    use std::io::{Read, Seek, SeekFrom};
    let (header, _) = read_header(path, 1 << 20)?;
    let t = Tiff::new(&header)?;
    let ifd0 = t.u32_(4)? as usize;
    // candidates: IFD0 and its SubIFDs with a reduced image (NewSubFileType 1) as JPEG (Compression 6/7, 8 bit)
    let mut ifds = vec![ifd0];
    ifds.extend(t.numbers(ifd0, 330).unwrap_or_default().into_iter().map(|o| o as usize));
    let mut best: Option<(u32, u64, usize)> = None;
    for ifd in ifds {
        let kind = t.number(ifd, 254).unwrap_or(0);
        let compression = t.number(ifd, 259).unwrap_or(0);
        let bits = t.number(ifd, 258).unwrap_or(8);
        let (Some(off), Some(len)) = (t.numbers(ifd, 273), t.numbers(ifd, 279)) else { continue };
        if kind & 1 == 0 || !matches!(compression, 6 | 7) || bits != 8 || off.len() != 1 || len.len() != 1 {
            continue;
        }
        let w = t.number(ifd, 256).unwrap_or(0).max(t.number(ifd, 257).unwrap_or(0));
        let better = match best {
            None => true,
            Some((bw, _, _)) => (w >= min && (bw < min || w < bw)) || (bw < min && w > bw),
        };
        if better {
            best = Some((w, off[0] as u64, len[0] as usize));
        }
    }
    let (w, off, len) = best?;
    if w < min || len > 40 << 20 {
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(off)).ok()?;
    let mut jpeg = vec![0u8; len];
    f.read_exact(&mut jpeg).ok()?;
    let img = jpeg_downscaled(&jpeg, min)?;
    Some(tiff_finish(&t, ifd0, img))
}

#[cfg(test)]
mod tests {
    use super::super::test_files::*;

    /// Synthetic DNG: IFD0 = 64 × 48 uncompressed thumbnail, SubIFD 1 = 64 × 48 LinearRaw (16 bit), SubIFD 2 = baseline
    /// JPEG preview (Compression 7) behind 1.5 MB of padding, i.e. outside the first megabyte as in camera files.
    fn dng(preview: &image::RgbImage) -> Vec<u8> {
        let jpeg = jpeg(preview);
        let thumb = image::imageops::thumbnail(preview, 64, 48);
        let raw: Vec<u8> = (0..64 * 48 * 3).flat_map(|i| ((i * 97 % 4096) as u16).to_le_bytes()).collect();
        let layout = |offs: [u32; 3]| {
            let mut w = Writer::new(b"II*\0");
            let raw_ifd = w.ifd(
                vec![
                    long(254, 0),
                    long(256, 64),
                    long(257, 48),
                    shorts(258, &[16, 16, 16]),
                    short(259, 1),
                    short(262, 34892),
                    long(273, offs[1]),
                    short(277, 3),
                    long(278, 48),
                    long(279, raw.len() as u32),
                ],
                0,
            );
            let preview_ifd = w.ifd(
                vec![
                    long(254, 1),
                    long(256, preview.width()),
                    long(257, preview.height()),
                    shorts(258, &[8, 8, 8]),
                    short(259, 7),
                    short(262, 6),
                    long(273, offs[2]),
                    short(277, 3),
                    long(278, preview.height()),
                    long(279, jpeg.len() as u32),
                ],
                0,
            );
            let sub = [raw_ifd, preview_ifd].iter().flat_map(|o| o.to_le_bytes()).collect::<Vec<u8>>();
            let ifd0 = w.ifd(
                vec![
                    long(254, 1),
                    long(256, 64),
                    long(257, 48),
                    shorts(258, &[8, 8, 8]),
                    short(259, 1),
                    short(262, 2),
                    ascii(271, "graineo"),
                    ascii(272, "Synthetic DNG"),
                    long(273, offs[0]),
                    short(274, 1),
                    short(277, 3),
                    long(278, 48),
                    long(279, thumb.as_raw().len() as u32),
                    Entry { tag: 330, kind: LONG, count: 2, data: sub },
                    bytes(50706, &[1, 4, 0, 0]),
                    ascii(50708, "Synthetic DNG"),
                ],
                0,
            );
            w.set_ifd0(ifd0);
            w
        };
        let head = layout([0; 3]).buf.len() as u32;
        let thumb_at = head.next_multiple_of(2);
        let raw_at = (thumb_at + thumb.as_raw().len() as u32).next_multiple_of(2);
        let jpeg_at = (raw_at + raw.len() as u32 + (3 << 19)).next_multiple_of(2);
        let mut w = layout([thumb_at, raw_at, jpeg_at]);
        assert_eq!(w.blob(thumb.as_raw()), thumb_at);
        assert_eq!(w.blob(&raw), raw_at);
        w.buf.resize(jpeg_at as usize, 0);
        assert_eq!(w.blob(&jpeg), jpeg_at);
        w.buf
    }

    /// Expiry test: rawler against [`super::dng_fast`] on a synthetic DNG. Fails with "workaround obsolete" once rawler
    /// delivers the same preview from the start of the file alone.
    #[test]
    fn upstream_gap_dng_fast() {
        let preview = picture(1024, 683);
        let dir = scratch("gap-dng-fast");
        let path = dir.join("synthetic.dng");
        std::fs::write(&path, dng(&preview)).unwrap();
        let (ours, meta) = super::dng_fast(&path, 1024).expect("own path finds the preview");
        assert_eq!(ours.dimensions(), (1024, 683));
        assert_eq!(meta.camera.as_deref(), Some("Synthetic DNG"));
        assert!(mean_difference(&ours, &preview).is_some_and(|d| d < 4.0), "own preview differs from the source picture");
        // correctness is not the gap: from the whole file rawler finds the same preview
        let whole = rawler_preview(&path, 1024).expect("rawler reads the preview from the whole file");
        assert!(mean_difference(&ours, &whole).is_some_and(|d| d <= 1.0));
        // the gap: from the first megabyte (what the library hands rawler before reading the whole file) it cannot
        let theirs = rawler_preview_from_start(&path, 1 << 20, 1024);
        std::fs::remove_dir_all(&dir).ok();
        expect_gap("crates/library/src/preview/workarounds/dng_fast.rs", &ours, theirs);
    }
}
