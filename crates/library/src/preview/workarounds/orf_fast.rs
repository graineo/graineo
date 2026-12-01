//! Workaround `orf_fast`: preview JPEG of an Olympus / OM System ORF from the maker note.
//!
//! - **Gap in rawler:** rawler's ORF decoder offers no embedded image at all (`preview_image`, `full_image` and
//!   `thumbnail_image` return nothing), so ORF thumbnails stayed empty or had to be developed from the sensor data.
//! - **Affected files:** ORF and ORI (high-resolution frame) of Olympus and OM System cameras with a preview in the
//!   maker note (CameraSettings 0x2020, PreviewImageStart 0x0101, PreviewImageLength 0x0102).
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler returns the maker note preview for ORF (same size, mean difference ≤ 1 code).
//! - **Expiry test:** `upstream_gap_orf_fast` (below; `cargo test -p library upstream_gap_`).

use std::path::Path;

use image::RgbImage;

use crate::preview::{jpeg_downscaled, read_header, tiff_finish, Meta, Tiff};

/// ORF (Olympus, OM System): the preview JPEG lies in the maker note (CameraSettings 0x2020, PreviewImageStart 0x0101
/// and PreviewImageLength 0x0102), which the RAW reader does not offer, so ORF thumbnails stayed empty. The file starts
/// with its own TIFF magic ("IIRO", "IIRS", "MMOR"). Maker note headers: "OLYMPUS\0II" and "OM SYSTEM\0\0\0II" (IFD
/// after 12 or 16 bytes, offsets relative to the maker note), old "OLYMP\0" (IFD after 8 bytes, offsets relative to the
/// TIFF header). The preview is returned even if it is smaller than `min`: there is no larger embedded image.
pub(in crate::preview) fn orf_fast(path: &Path, min: u32) -> Option<(RgbImage, Meta)> {
    use std::io::{Read, Seek, SeekFrom};
    let (header, _) = read_header(path, 1 << 20)?;
    let le = match header.get(0..4)? {
        b"IIRO" | b"IIRS" | b"II*\0" => true,
        b"MMOR" | b"MM\0*" => false,
        _ => return None,
    };
    let t = Tiff { b: &header, le, base: 0 };
    // entry of an IFD: position of its 4-byte value field (offset or inline value), for any type
    let field = |t: &Tiff, ifd: usize, tag: u16| -> Option<usize> { (0..t.u16_(ifd)? as usize).map(|i| ifd + 2 + i * 12).find(|&e| t.u16_(e) == Some(tag)).map(|e| e + 8) };
    let ifd0 = t.u32_(4)? as usize;
    let exif = t.number(ifd0, 0x8769)? as usize;
    let note = t.u32_(field(&t, exif, 0x927C)?)? as usize;
    let head = header.get(note..note + 16)?;
    let (ifd, base) = if head.starts_with(b"OM SYSTEM") {
        (note + 16, note)
    } else if head.starts_with(b"OLYMPUS") {
        (note + 12, note)
    } else if head.starts_with(b"OLYMP") {
        (note + 8, 0)
    } else {
        return None;
    };
    // byte order of the maker note: its own marker in the new headers, otherwise that of the file
    let le_note = match head.get(if base == 0 { 0..0 } else { ifd - note - 4..ifd - note - 2 }) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => le,
    };
    let n = Tiff { b: &header, le: le_note, base: 0 };
    let settings = base + n.u32_(field(&n, ifd, 0x2020)?)? as usize;
    if n.number(settings, 0x0100) == Some(0) {
        return None;
    }
    let (start, len) = (base as u64 + n.number(settings, 0x0101)? as u64, n.number(settings, 0x0102)? as usize);
    if len < 1000 || len > 40 << 20 {
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut jpeg = vec![0u8; len];
    f.read_exact(&mut jpeg).ok()?;
    let img = jpeg_downscaled(&jpeg, min)?;
    Some(tiff_finish(&t, ifd0, img))
}

#[cfg(test)]
mod tests {
    use super::super::test_files::*;

    /// Synthetic ORF ("IIRO", camera E-M10 so that rawler accepts it): EXIF IFD with an "OLYMPUS\0II" maker note whose
    /// CameraSettings (0x2020) point to the preview JPEG; offsets relative to the maker note as in camera files.
    fn orf(preview: &image::RgbImage) -> Vec<u8> {
        let jpeg = jpeg(preview);
        // maker note on its own (offsets relative to its start)
        let mut note = Writer { buf: b"OLYMPUS\0II\x03\0".to_vec() };
        let settings_at = note.buf.len() as u32 + 2 + 12 + 4;
        let main = note.ifd(vec![long(0x2020, settings_at)], 0);
        assert_eq!(main, 12);
        let jpeg_at = settings_at + 2 + 3 * 12 + 4;
        assert_eq!(note.ifd(vec![long(0x0100, 1), long(0x0101, jpeg_at), long(0x0102, jpeg.len() as u32)], 0), settings_at);
        assert_eq!(note.blob(&jpeg), jpeg_at);
        let layout = |exif: u32| {
            let mut w = Writer::new(b"IIRO");
            let ifd0 = w.ifd(vec![ascii(271, "OLYMPUS IMAGING CORP."), ascii(272, "E-M10"), short(274, 1), long(0x8769, exif)], 0);
            w.set_ifd0(ifd0);
            w
        };
        let exif_at = layout(0).buf.len().next_multiple_of(2) as u32;
        let mut w = layout(exif_at);
        assert_eq!(w.ifd(vec![bytes(0x927C, &note.buf)], 0), exif_at);
        w.buf
    }

    /// Expiry test: rawler against [`super::orf_fast`] on a synthetic ORF. Fails with "workaround obsolete" once rawler
    /// delivers the same preview.
    #[test]
    fn upstream_gap_orf_fast() {
        let preview = picture(640, 480);
        let dir = scratch("gap-orf-fast");
        let path = dir.join("synthetic.orf");
        std::fs::write(&path, orf(&preview)).unwrap();
        let (ours, meta) = super::orf_fast(&path, 640).expect("own path finds the preview");
        assert_eq!(ours.dimensions(), (640, 480));
        assert_eq!(meta.camera.as_deref(), Some("E-M10"));
        assert!(mean_difference(&ours, &preview).is_some_and(|d| d < 4.0), "own preview differs from the source picture");
        // rawler must at least recognise the file, otherwise the test would not notice a fixed gap
        let src = rawler::rawsource::RawSource::new(&path).unwrap();
        rawler::get_decoder(&src).expect("rawler accepts the synthetic ORF");
        let theirs = rawler_preview(&path, 640);
        std::fs::remove_dir_all(&dir).ok();
        expect_gap("crates/library/src/preview/workarounds/orf_fast.rs", &ours, theirs);
    }
}
