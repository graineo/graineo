//! Shooting data (lens, aperture, focal length, ISO, time) for files that do not come from the
//! Lightroom catalog: only the file header is read (ImageIO or the embedded JPEG
//! of an X3F). Runs in the background; each file is tried once (`file.exif = 1`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, OptionalExtension};

use crate::db::Db;
pub use raw::header::Capture;
use raw::header::{capture_of, rawler_properties, read_own};

pub fn read(path: &Path, format: &str) -> Option<Capture> {
    #[cfg(target_os = "macos")]
    if format != "X3F" && format != "X3I" {
        return read_from(crate::imageio::properties(path), path, format);
    }
    read_own(path, format)
}

/// [`read`] from properties already taken from the file header (`crate::header_pass`: one look per file). X3F and
/// formats without ImageIO use their own readers.
pub fn read_from(properties: Option<crate::imageio::Properties>, path: &Path, format: &str) -> Option<Capture> {
    #[cfg(target_os = "macos")]
    if format != "X3F" && format != "X3I" {
        let mut properties = properties;
        // a RAW Apple's decoder does not know: ImageIO may describe its embedded preview instead of the picture
        if let Some(p) = properties.as_mut().filter(|_| crate::is_raw(format)) {
            if let (Some(w), Some(h), Ok(m)) = (p.width, p.height, std::fs::metadata(path)) {
                if !plausible_raw_size((w, h), m.len()) {
                    (p.width, p.height) = (None, None);
                }
            }
        }
        // the pixel size ImageIO reports (a RAW pair is judged by it, `pair_version::camera_jpeg_fits`); the size the
        // preview brings stays what wins when it comes first (the update only fills empty fields)
        let size = properties.as_ref().map(|p| (p.width, p.height));
        let mut c = capture_of(complete_from_header(properties, path, format)?, path, format);
        if let Some((w, h)) = size {
            (c.width, c.height) = (w, h);
        }
        return Some(c);
    }
    let _ = properties;
    read_own(path, format)
}

/// Can this be the pixel size of a RAW file of `file_len` bytes? A RAW holds at most a few bytes per pixel (16 bit
/// uncompressed is 2, three linear channels 6): a size whose pixels would need more than 8 bytes each is the size of an
/// embedded preview (160×120, 1616×1080 …), not of the picture. Such a size would stay in the library and split the
/// RAW from its camera JPEG (`pair_version::camera_jpeg_fits`); left empty, the size the preview brings fills it.
pub(crate) fn plausible_raw_size(size: (u32, u32), file_len: u64) -> bool {
    u64::from(size.0) * u64::from(size.1) * 8 >= file_len
}

/// ImageIO leaves fields empty for some RAWs (CR3: no ISO; Kodak KDC of the P880: nothing at all). Only then the
/// own header reader (and for RAWs the decoder's metadata) fills the gaps; what ImageIO found stays.
#[cfg(target_os = "macos")]
fn complete_from_header(e: Option<crate::imageio::Properties>, path: &Path, format: &str) -> Option<crate::imageio::Properties> {
    // (the make too: ImageIO leaves it out for Samsung SRW, and the fixed-lens table asks for it)
    if e.as_ref().is_some_and(|e| e.camera.is_some() && e.maker.is_some() && e.capture.is_some() && e.iso.is_some()) {
        return e;
    }
    let Some(h) = photo_meta::exif_header::properties(path).or_else(|| crate::is_raw(format).then(|| rawler_properties(path)).flatten()) else { return e };
    let Some(mut e) = e else { return Some(h) };
    macro_rules! fill {
        ($($f:ident),*) => { $( if e.$f.is_none() { e.$f = h.$f; } )* };
    }
    // fraction and zone only beside the time they describe
    if e.capture.is_none() || e.capture == h.capture {
        e.capture_detail = e.capture_detail.or(h.capture_detail);
    }
    fill!(width, height, orientation, capture, camera, maker, lens, aperture, focal, iso, time);
    Some(e)
}

/// Body serial number (EXIF BodySerialNumber) from the file header; only read when the import's folder pattern uses
/// `{Serial}` ([`crate::folder_pattern::uses_serial`]).
pub fn serial(path: &Path, format: &str) -> Option<String> {
    let s = if format == "X3F" || format == "X3I" {
        [true, false].into_iter().find_map(|large| x3f::exif::parse_jpeg_exif(&x3f::read_embedded_jpeg_up_to(path, large, 128 * 1024).ok()?)?.serial)
    } else {
        crate::exif_header::read(path)?.texts.body_serial
    };
    s.map(|s| s.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string()).filter(|s| !s.is_empty())
}

/// [`read`] with the platform-independent header reader also on the Mac (comparison with ImageIO, tests).
pub fn read_portable(path: &Path, format: &str) -> Option<Capture> {
    if format == "X3F" || format == "X3I" {
        return read(path, format);
    }
    let e = photo_meta::exif_header::properties(path).or_else(|| crate::is_raw(format).then(|| rawler_properties(path)).flatten())?;
    Some(capture_of(e, path, format))
}

/// The header data of a photo of a viewed folder (see [`raw::header::read_header`]).
pub use raw::header::read_header;

// cameras with a fixed lens: shared with the engine (export metadata without a library), `photo_meta::fixed_lens`
pub use photo_meta::fixed_lens::{fixed_lens, fixed_lens_of};
use photo_meta::fixed_lens::FIXED_LENSES;

/// The lens of one file whose camera has a fixed lens and whose shooting data name none ([`store`]). The library keeps
/// no make: only model names that name their maker count (short names get their lens when read, see `capture_of`).
fn add_fixed_lens(c: &rusqlite::Connection, id: i64) -> rusqlite::Result<()> {
    let camera: Option<String> = c.prepare_cached("SELECT camera FROM file WHERE id = ?1 AND lens IS NULL")?.query_row([id], |r| r.get(0)).optional()?.flatten();
    if let Some(lens) = camera.and_then(|k| fixed_lens(&k)) {
        c.execute("UPDATE file SET lens = ?2 WHERE id = ?1", params![id, lens])?;
    }
    Ok(())
}

/// Add the lens for cameras with a fixed lens to every file of the library that lacks it: only when the list of
/// cameras is new to this library (files read since then got theirs in [`store`]). The search for them only reads.
/// Returns: changed files.
pub fn add_fixed_lenses_once(db: &Db) -> Result<usize, String> {
    let f = |e: rusqlite::Error| e.to_string();
    let list = format!("{}", FIXED_LENSES.len());
    if db.info(FIXED_LENS_PASS).as_deref() == Some(list.as_str()) {
        return Ok(0);
    }
    let found: Vec<(i64, &'static str)> = {
        let mut st = db.conn.prepare("SELECT id, camera FROM file WHERE lens IS NULL AND camera IS NOT NULL").map_err(f)?;
        let r = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map_err(f)?.flatten().filter_map(|(id, k)| Some((id, fixed_lens(&k)?))).collect();
        r
    };
    for part in found.chunks(200) {
        db.write_block(|tx, _| -> Result<(), String> {
            for (id, lens) in part {
                tx.execute("UPDATE file SET lens = ?2 WHERE id = ?1 AND lens IS NULL", params![id, lens]).map_err(f)?;
            }
            Ok(())
        })?;
    }
    db.set_info(FIXED_LENS_PASS, &list).map_err(f)?;
    Ok(found.len())
}

/// `info` key: the list of cameras ([`FIXED_LENSES`], its length) the whole library was last searched for.
const FIXED_LENS_PASS: &str = "fixed_lens_pass";

/// `file.exif` of a file that could not be opened: read again at the next program start.
const UNREADABLE: i64 = -1;

/// [`read`] with the pixel size from the image header where the shooting data have none (CR2 and other RAWs), as
/// "Metadaten neu einlesen" fills it ([`crate::metadata_reread::read_file`]). Before, a CR2 imported stayed without
/// width and height until it was read again by hand.
fn read_with_size(path: &Path, format: &str) -> Option<Capture> {
    let mut a = read(path, format);
    if format != "X3F" && format != "X3I" && a.as_ref().is_none_or(|a| a.width.is_none()) {
        if let Some(p) = crate::imageio::properties(path) {
            let c = a.get_or_insert_with(Capture::default);
            // (a RAW's size only if it can be the picture's, see `plausible_raw_size`)
            let size = p.width.zip(p.height).filter(|&s| !crate::is_raw(format) || std::fs::metadata(path).is_ok_and(|m| plausible_raw_size(s, m.len())));
            (c.width, c.height) = (size.map(|s| s.0), size.map(|s| s.1));
            c.orientation = c.orientation.or(p.orientation.filter(|o| (1..=8).contains(o)));
        }
    }
    a
}

/// Files that could not be opened at an earlier run (network drive asleep) are tried again once per program start.
pub(crate) fn retry_unreadable_once(db: &Db) {
    static RETRY: std::sync::Once = std::sync::Once::new();
    RETRY.call_once(|| {
        let _ = db.conn.execute("UPDATE file SET exif = 0 WHERE exif = ?1", [UNREADABLE]);
    });
}

/// Files whose shooting data are still to be read (SQL condition on `file d`).
pub(crate) const OPEN_CONDITION: &str = "(d.exif = 0 OR (d.exif IN (1, 2) AND d.format = 'X3F' AND (d.camera IS NULL OR d.width IS NULL)))";

/// Store what was read from one file (`readable`: the file could be opened at all).
pub(crate) fn store(c: &rusqlite::Connection, id: i64, x3f: bool, a: Option<Capture>, readable: bool) -> rusqlite::Result<()> {
    if a.is_none() && !readable {
        // not readable right now (network drive, file being copied): not "done with empty data" – before 0.108
        // capture date, camera and lens stayed empty for good
        c.execute("UPDATE file SET exif = ?2 WHERE id = ?1", params![id, UNREADABLE])?;
        crate::capture_detail::store(c, id, None)?;
        return Ok(());
    }
    let a = a.unwrap_or_default();
    crate::capture_detail::store(c, id, Some(&crate::capture_detail::Found { time: a.capture.clone(), detail: a.capture_detail }))?;
    // X3F: 2 = second attempt made (up to 0.39 only the small preview without EXIF data was read),
    // 3 = image size read as well (up to 0.82 X3F had no width/height)
    c.execute(
        "UPDATE file SET exif=?9, lens=coalesce(lens,?2), aperture=coalesce(aperture,?3), focal_length=coalesce(focal_length,?4), iso=coalesce(iso,?5),
         time=coalesce(time,?6), camera=coalesce(camera,?7), capture_time=coalesce(capture_time,?8), width=coalesce(width,?10), height=coalesce(height,?11),
         orientation=coalesce(orientation,?12) WHERE id=?1",
        params![id, a.lens, a.aperture, a.focal, a.iso, a.time, a.camera, a.capture, if x3f { 3 } else { 1 }, a.width, a.height, a.orientation],
    )?;
    add_fixed_lens(c, id)
}

/// Fill in missing shooting data (at most `max` files). Returns: processed.
pub fn backfill(db: &Db, max: usize, cancel: &AtomicBool) -> Result<usize, String> {
    backfill_with(db, max, cancel, &|_| {})
}

/// Like [`backfill`]; `progress` is called after each committed batch with the count so far
/// (the UI can then already show what has been read).
pub fn backfill_with(db: &Db, max: usize, cancel: &AtomicBool, progress: &dyn Fn(usize)) -> Result<usize, String> {
    let f = |e: rusqlite::Error| e.to_string();
    // stopped before it began (owner gone): nothing read, nothing written; the next start reads these files
    if cancel.load(Ordering::Relaxed) {
        return Ok(0);
    }
    retry_unreadable_once(db);
    let open_set: Vec<(i64, String, String)> = {
        let mut st = db
            .conn
            .prepare(&format!(
                "SELECT d.id, s.path || o.path || d.name, d.format FROM file d JOIN folder o ON o.id=d.folder JOIN root_folder s ON s.id=o.root
                 WHERE {OPEN_CONDITION} AND d.status = 0 AND d.format <> 'VIDEO' LIMIT ?1"
            ))
            .map_err(f)?;
        let r = st.query_map([max as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(f)?.collect::<rusqlite::Result<_>>().map_err(f)?;
        r
    };
    let mut n = 0;
    for chunk in open_set.chunks(64) {
        // On network drives the wait per file is the limit, not the CPU: read several files at once
        let read_result: Vec<(i64, bool, Option<Capture>, bool)> = std::thread::scope(|sc| {
            let parts: Vec<_> = chunk
                .chunks(chunk.len().div_ceil(8).max(1))
                .map(|part| sc.spawn(move || part.iter().map(|(id, p, fm)| (*id, (fm == "X3F" || fm == "X3I"), read_with_size(Path::new(p), fm), std::fs::File::open(p).is_ok())).collect::<Vec<_>>()))
                .collect();
            parts.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
        });
        db.write_block(|tx, _| -> Result<(), String> {
            for (id, x3f, a, readable) in &read_result {
                store(tx, *id, *x3f, a.clone(), *readable).map_err(f)?;
            }
            Ok(())
        })?;
        n += read_result.len();
        progress(n);
        if cancel.load(Ordering::Relaxed) {
            // stopped between batches: what is committed stays; the rest comes at the next run
            return Ok(n);
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The size of an embedded preview is never taken for the size of a RAW (it would split the pair from its JPEG);
    /// every real size stays, uncompressed 16 bit and the full sensor of big files included.
    #[test]
    fn a_preview_size_is_no_raw_size() {
        // a 25 MB NEF: its 160×120 thumbnail and a 1616×1080 preview are no picture size
        assert!(!plausible_raw_size((160, 120), 25_000_000));
        assert!(!plausible_raw_size((1616, 1080), 25_000_000));
        // 24 MP compressed (1 byte per pixel), 45 MP lossless, 100 MP 16 bit uncompressed (2 bytes per pixel)
        assert!(plausible_raw_size((6000, 4000), 24_000_000));
        assert!(plausible_raw_size((8192, 5464), 60_000_000));
        assert!(plausible_raw_size((11608, 8708), 202_000_000));
    }

    #[test]
    fn fixed_lenses_need_the_right_maker() {
        assert_eq!(fixed_lens_of("FUJIFILM", "X10"), Some("FUJINON 7.1-28.4mm f/2-2.8 (fixed)"));
        assert_eq!(fixed_lens_of("SomeOther", "X10"), None);
        assert_eq!(fixed_lens("X10"), None, "short name without make");
        assert_eq!(fixed_lens_of("RICOH IMAGING COMPANY, LTD.", "GR"), Some("GR 18.3mm f/2.8 (fixed)"));
        assert_eq!(fixed_lens_of("PENTAX", "GR"), None);
        assert_eq!(fixed_lens("RICOH GR III"), Some("GR 18.3mm f/2.8 (fixed)"));
        assert_eq!(fixed_lens("SIGMA DP2 Merrill"), Some("SIGMA 30mm f/2.8 (fixed)"));
        assert_eq!(fixed_lens_of("OM Digital Solutions", "TG-7"), Some("OM SYSTEM 4.5-18mm f/2-4.9 (fixed)"));
        assert_eq!(fixed_lens_of("OLYMPUS IMAGING CORP.", "STYLUS1,1s"), Some("OLYMPUS 6-64.3mm f/2.8 (fixed)"));
        assert_eq!(fixed_lens_of("Panasonic", "DC-FZ10002"), Some("LEICA DC VARIO-ELMARIT 9.1-146mm f/2.8-4 (fixed)"));
        assert_eq!(fixed_lens_of("SONY", "dsc-rx100m3"), Some("ZEISS Vario-Sonnar T* 8.8-25.7mm f/1.8-2.8 (fixed)"));
    }

    /// A file that cannot be opened (network drive asleep) is not taken as "read, no data": it stays open for the
    /// next start (before 0.108 capture date, camera and lens stayed empty for good). Same for the text fields.
    #[test]
    fn unreadable_file_is_not_done() {
        let d = std::env::temp_dir().join(format!("graineo-exif-unlesbar-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        let db = Db::open(&d.join("library.sqlite")).unwrap();
        let root = db.create_root(&format!("{}/", d.display()), "t", "own", None).unwrap();
        let folder = db.create_folder(root, "", None).unwrap();
        db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, 'weg.jpg', 'JPG')", [folder]).unwrap();
        std::fs::write(d.join("da.jpg"), b"\xFF\xD8 kein echtes JPEG").unwrap();
        db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, 'da.jpg', 'JPG')", [folder]).unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(backfill(&db, 100, &cancel).unwrap(), 2);
        let state = |name: &str, col: &str| db.conn.query_row(&format!("SELECT {col} FROM file WHERE name=?1"), [name], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(state("weg.jpg", "exif"), UNREADABLE);
        assert_eq!(state("da.jpg", "exif"), 1, "readable without data: done");
        crate::textmeta::backfill(&db, 100, &cancel).unwrap();
        assert_eq!(state("weg.jpg", "text_read"), -1);
        assert_eq!(state("da.jpg", "text_read"), 1);
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Stopped before it began (owner of the run gone): no file is read or marked; the next run reads them.
    #[test]
    fn stopped_backfill_reads_nothing() {
        let d = std::env::temp_dir().join(format!("graineo-exif-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let db = Db::open(&d.join("library.sqlite")).unwrap();
        let root = db.create_root(&format!("{}/", d.display()), "t", "own", None).unwrap();
        let folder = db.create_folder(root, "", None).unwrap();
        std::fs::write(d.join("da.jpg"), b"\xFF\xD8 kein echtes JPEG").unwrap();
        db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, 'da.jpg', 'JPG')", [folder]).unwrap();
        let exif = |db: &Db| db.conn.query_row("SELECT exif FROM file WHERE name='da.jpg'", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(backfill(&db, 100, &AtomicBool::new(true)).unwrap(), 0);
        assert_eq!(exif(&db), 0, "untouched");
        assert_eq!(backfill(&db, 100, &AtomicBool::new(false)).unwrap(), 1);
        assert_eq!(exif(&db), 1);
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The RAW decoder on the first megabytes (path outside macOS) finds the same Nikon lens as on the whole file
    /// (`GRAINEO_TEST_EXIF_DIR`, all NEF there; skipped without it).
    #[test]
    fn nikon_lens_from_the_file_start() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_EXIF_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_EXIF_DIR not set, skipped");
            return;
        };
        for p in std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("nef"))) {
            let whole = {
                let src = rawler::rawsource::RawSource::new(&p).unwrap();
                rawler::get_decoder(&src).unwrap().raw_metadata(&src, &rawler::decoders::RawDecodeParams::default()).unwrap().lens.map(|l| l.lens_model)
            };
            let start = raw::header::rawler_metadata(&p).and_then(|m| m.lens).map(|l| l.lens_model);
            assert_eq!(start, whole, "{}", p.display());
        }
    }

    /// NEF samples (`GRAINEO_TEST_NEF_DIR`, skipped without it): F-mount lenses of Nikon DSLRs have no EXIF lens
    /// name; the library gets them from the makernote. Checked on the CC0 sample of a D810 (AF-S 50mm f/1.4G).
    #[cfg(target_os = "macos")]
    #[test]
    fn nikon_dslr_lens_from_the_makernote() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_NEF_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_NEF_DIR not set, skipped");
            return;
        };
        let Some(p) = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).find(|p| p.to_string_lossy().contains("D810")) else {
            eprintln!("no D810 sample, skipped");
            return;
        };
        let c = read(&p, "NEF").expect("readable");
        assert_eq!(c.lens.as_deref(), Some("Nikon AF-S Nikkor 50mm f/1.4G"), "{}", p.display());
    }

    /// A Pentax JPEG straight from the camera has only the lens ID in the makernote: the library names the lens like
    /// the PEF of the same camera (K-mount database of the RAW decoder). A K/M lens, an unknown ID and a file that is
    /// not from Pentax stay without a name.
    #[test]
    fn pentax_jpeg_lens_from_the_makernote() {
        use crate::exif_header::tests::{jpeg_with, sample, sample_pentax, scratch};
        let dir = scratch("pentax-jpeg");
        let lens = |name: &str, bytes: Vec<u8>| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            read_header(&p, "JPG").expect("readable").lens
        };
        for aoc in [false, true] {
            assert_eq!(lens("a.jpg", jpeg_with(Some(&sample_pentax(aoc, 8, 200)))).as_deref(), Some("Pentax HD PENTAX-DA 16-85mm F3.5-5.6 ED DC WR"), "aoc {aoc}");
            assert_eq!(lens("b.jpg", jpeg_with(Some(&sample_pentax(aoc, 1, 0)))), None, "K/M lens");
            assert_eq!(lens("c.jpg", jpeg_with(Some(&sample_pentax(aoc, 99, 99)))), None, "unknown ID");
        }
        assert_eq!(lens("d.jpg", jpeg_with(Some(&sample(false)))).as_deref(), Some("RF24-105mm F4 L IS USM"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Camera JPEGs without an EXIF lens name: the makernote's text (Canon) or numbers (Nikon), else the lens the
    /// embedded XMP of a RAW converter names. The header reader and the library's reader (ImageIO on the Mac) agree.
    #[test]
    fn jpeg_lens_from_makernote_text_or_xmp() {
        use crate::exif_header::tests::{jpeg_with, sample_canon, sample_nikon, sample_with_note, scratch};
        let dir = scratch("maker-lens");
        let lens = |name: &str, bytes: Vec<u8>| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            let (a, b) = (read_header(&p, "JPG").expect("readable").lens, read(&p, "JPG").expect("readable").lens);
            assert_eq!(a, b, "{name}: both readers");
            a
        };
        assert_eq!(lens("canon.jpg", jpeg_with(Some(&sample_canon("EF24-85mm f/3.5-4.5 USM")))).as_deref(), Some("EF24-85mm f/3.5-4.5 USM"));
        assert_eq!(lens("nikon.jpg", jpeg_with(Some(&sample_nikon([(50, 1), (50, 1), (14, 10), (14, 10)], 200)))).as_deref(), Some("50mm f/1.4"));
        // no lens anywhere in the EXIF block, but an XMP packet with aux:Lens behind it
        let bare = jpeg_with(Some(&sample_with_note(true, "Canon", |_| vec![0; 12])));
        let xmp = br#"<x:xmpmeta><rdf:RDF><rdf:Description aux:Lens="EF35mm f/2"/></rdf:RDF></x:xmpmeta>"#;
        let mut seg = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        seg.extend_from_slice(xmp);
        // behind SOI and the EXIF segment
        let exif_end = 4 + u16::from_be_bytes([bare[4], bare[5]]) as usize;
        let mut with_xmp = bare[..exif_end].to_vec();
        with_xmp.extend([0xFF, 0xE1]);
        with_xmp.extend(((seg.len() + 2) as u16).to_be_bytes());
        with_xmp.extend(&seg);
        with_xmp.extend(&bare[exif_end..]);
        assert_eq!(lens("bare.jpg", bare), None);
        assert_eq!(lens("xmp.jpg", with_xmp).as_deref(), Some("EF35mm f/2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SD9 and SD10 embed no JPEG with EXIF: camera, time, exposure and lens come from the property list of the X3F.
    #[test]
    fn x3f_without_embedded_jpeg_reads_its_property_list() {
        let dir = crate::exif_header::tests::scratch("x3f-props");
        let p = dir.join("a.x3f");
        let props = [("CAMMANUF", "SIGMA"), ("CAMMODEL", "SIGMA SD10"), ("TIME", "1088942400"), ("ISO", "100"), ("SHUTTER", "0.008"), ("APERTURE", "8"), ("FLENGTH", "28"), ("LENSFRANGE", "18 to 50"), ("LENSARANGE", "2.8 to 22")];
        std::fs::write(&p, photo_meta::sigma_lens::tests::x3f_with_props(&props)).unwrap();
        let c = read(&p, "X3F").expect("readable");
        assert_eq!((c.maker.as_deref(), c.camera.as_deref()), (Some("SIGMA"), Some("SIGMA SD10")));
        assert_eq!((c.iso, c.time, c.aperture, c.focal), (Some(100), Some(0.008), Some(8.0), Some(28.0)));
        assert_eq!(c.capture.as_deref(), Some("2004-07-04T12:00:00"));
        assert_eq!(c.lens.as_deref(), Some("SIGMA 18-50mm F2.8"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Camera JPEGs of a folder (`GRAINEO_TEST_PENTAX_JPEGS`, skipped without it): every one gets a lens name. Prints
    /// the names; for files a user sent in because the lens stayed empty.
    #[test]
    fn pentax_jpegs_of_a_folder_name_their_lens() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_PENTAX_JPEGS").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_PENTAX_JPEGS not set, skipped");
            return;
        };
        for f in std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("jpg"))) {
            let lens = read_header(&f, "JPG").expect("readable").lens;
            eprintln!("{}: {lens:?}", f.file_name().unwrap().to_string_lossy());
            assert!(lens.is_some(), "{} has no lens name", f.display());
        }
    }

    /// Pentax PEF and DNG of a folder (`GRAINEO_TEST_PENTAX_DIR`, skipped without it; the CC0 samples of raw.pixls.us):
    /// the lens name from the makernote ID, the same for both containers (the DNG keeps the makernote as private
    /// data). Compared with names ExifTool 13.65 shows for the same files.
    #[test]
    fn pentax_raw_lens_from_the_makernote() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_PENTAX_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_PENTAX_DIR not set, skipped");
            return;
        };
        let expect = [
            ("Pentax_K-1_IMGP8550.PEF", "PEF", "Pentax smc PENTAX-DA 35mm F2.4 AL"),
            ("Pentax_K-3_IMGP6917.PEF", "PEF", "Sigma 35mm F1.4 DG HSM"),
            ("Pentax_K-5__MAR0544.PEF", "PEF", "Tamron SP AF 90mm F2.8 (172E)"),
            ("Pentax_KP_IMGP0236.DNG", "DNG", "Pentax HD PENTAX-DA 16-85mm F3.5-5.6 ED DC WR"),
            ("Pentax_K-70_IMGP6855.DNG", "DNG", "Pentax smc PENTAX-DA 18-135mm F3.5-5.6 ED AL [IF] DC WR"),
            ("Pentax_K20D_RAW_Pentax_K20.DNG", "DNG", "Pentax smc PENTAX-DA* 50-135mm F2.8 ED [IF] SDM"),
        ];
        let mut checked = 0;
        for (name, format, lens) in expect {
            let p = dir.join(name);
            if p.exists() {
                assert_eq!(read(&p, format).and_then(|c| c.lens).as_deref(), Some(lens), "{name}");
                checked += 1;
            }
        }
        // no name to give: A series lens (K-01), no lens record at all (MX-1)
        for (name, format) in [("Pentax_K-01__IGP2068.DNG", "DNG"), ("Pentax_MX-1_pentax_mx1_raw2.dng", "DNG")] {
            if dir.join(name).exists() {
                assert_eq!(read(&dir.join(name), format).and_then(|c| c.lens), None, "{name}");
            }
        }
        eprintln!("{checked} Pentax samples checked");
    }

    /// The header reader for viewed folders: the shooting data and the pixel size from the file header.
    #[test]
    fn read_header_with_size() {
        let dir = std::env::temp_dir().join(format!("graineo-read-header-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.jpg");
        std::fs::write(&p, crate::exif_header::tests::jpeg_with(Some(&crate::exif_header::tests::sample(true)))).unwrap();
        let c = read_header(&p, "JPG").expect("readable");
        assert_eq!(c.camera.as_deref(), Some("Canon EOS R5"));
        assert_eq!(c.capture.as_deref(), Some("2024-05-11T14:03:22"));
        assert_eq!((c.aperture, c.focal, c.iso), (Some(5.6), Some(35.0), Some(400)));
        assert_eq!(c.lens.as_deref(), Some("RF24-105mm F4 L IS USM"));
        assert_eq!((c.width, c.height), (Some(8), Some(8)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Measurement (`GRAINEO_HEADER_DIR=<folder>`, ignored by default): time of `read_header` per file.
    #[test]
    #[ignore]
    fn measure_read_header() {
        let Ok(dir) = std::env::var("GRAINEO_HEADER_DIR") else { return };
        let mut entries: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        entries.sort();
        let t0 = sysdirs::clock::Instant::now();
        let mut n = 0;
        for p in &entries {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            let Some(f) = crate::format_from_extension(&name) else { continue };
            let t = sysdirs::clock::Instant::now();
            let c = read_header(p, f);
            n += 1;
            if n <= 12 {
                eprintln!("{name}: {:.2} ms, camera {:?}, {:?}x{:?}", t.elapsed().as_secs_f64() * 1000.0, c.as_ref().and_then(|c| c.camera.clone()), c.as_ref().and_then(|c| c.width), c.as_ref().and_then(|c| c.height));
            }
        }
        eprintln!("{n} files in {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
    }
}
