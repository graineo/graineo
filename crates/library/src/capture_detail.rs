//! Fraction of the second and time zone of the capture times (table `capture_detail`), one row per file looked at.
//!
//! `file.capture_time` stays what the library shows, groups and filters by: the local camera time to the second. What
//! the file says beyond it is only *beside* it and carries the camera time it belongs to. It counts as long as the
//! library holds that very time (`capture_time_original` where it was corrected). Whoever writes `capture_time`
//! (Lightroom, Apple Photos, an older version) therefore needs to know nothing about this table, and a time set by hand
//! is never touched.
//!
//! After a correction the fraction stays (a correction moves whole seconds, a burst keeps its order); the zone is left
//! out, since the corrected clock time may well belong to another one. Restoring the camera time brings it back.
//!
//! Old libraries are filled by the header pass ([`crate::header_pass`]), which looks at every file without a row once.

use std::cmp::Ordering;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

pub use photo_meta::capture_detail::CaptureDetail;

use crate::db::{Db, Row};

/// Files still to be looked at (SQL condition on `file d LEFT JOIN capture_detail t`). X3F are left out: no camera
/// writing them names a fraction or a zone.
pub(crate) const OPEN_CONDITION: &str = "(t.file IS NULL AND d.format NOT IN ('X3F', 'X3I'))";

/// Columns (fraction, zone) and join for a query on `file d`; without the table (a backup of an older version opened
/// read-only) both are NULL.
pub(crate) fn sql(c: &Connection) -> (&'static str, &'static str) {
    if !has_table(c) {
        return ("NULL, NULL", "");
    }
    (
        "t.nanos, CASE WHEN d.capture_time_original IS NULL THEN t.utc_offset END",
        "LEFT JOIN capture_detail t ON t.file = d.id AND t.time = coalesce(d.capture_time_original, d.capture_time)",
    )
}

fn has_table(c: &Connection) -> bool {
    c.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type='table' AND name='capture_detail')", [], |r| r.get(0)).unwrap_or(false)
}

/// The two columns of [`sql`] at `at`.
pub(crate) fn of_row(r: &rusqlite::Row, at: usize) -> rusqlite::Result<CaptureDetail> {
    Ok(CaptureDetail { nanos: r.get(at)?, utc_offset: r.get(at + 1)? })
}

/// Fraction (and zone) of one file, as [`Row`] has them.
pub(crate) fn of_file(c: &Connection, file: i64) -> CaptureDetail {
    let (columns, join) = sql(c);
    c.query_row(&format!("SELECT {columns} FROM file d {join} WHERE d.id = ?1"), [file], |r| of_row(r, 0)).unwrap_or_default()
}

/// What a file says about its capture time.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Found {
    pub time: Option<String>,
    pub detail: CaptureDetail,
}

/// Read only the capture time of a file, by the own header reader (for RAWs it does not know, the decoder). Far less
/// than the whole shooting data: files whose shooting data the library already has.
pub(crate) fn read(path: &Path, format: &str) -> Found {
    let p = photo_meta::exif_header::properties(path).filter(|p| p.capture.is_some());
    let p = p.or_else(|| crate::is_raw(format).then(|| raw::header::rawler_properties(path)).flatten()).unwrap_or_default();
    Found { time: p.capture, detail: p.capture_detail }
}

/// Store what a file says; `None`: it could not be opened (tried again, [`retry_unreadable`]). A file removed from the
/// library meanwhile is skipped. Returns: is there anything beyond the second now that was not there before?
pub(crate) fn store(c: &Connection, file: i64, found: Option<&Found>) -> rusqlite::Result<bool> {
    let detail = found.map(|f| f.detail).unwrap_or_default();
    // an empty detail belongs to no time
    let time = found.and_then(|f| f.time.as_deref()).filter(|_| !detail.is_empty());
    let before: Option<(Option<String>, CaptureDetail)> =
        c.prepare_cached("SELECT time, nanos, utc_offset FROM capture_detail WHERE file = ?1")?.query_row([file], |r| Ok((r.get(0)?, of_row(r, 1)?))).optional()?;
    c.prepare_cached(
        "INSERT OR REPLACE INTO capture_detail(file, state, time, nanos, utc_offset) SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM file WHERE id = ?1)",
    )?
    .execute(params![file, if found.is_some() { 1 } else { -1 }, time, detail.nanos, detail.utc_offset])?;
    let before = before.unwrap_or_default();
    Ok((before.0.as_deref(), before.1) != (time, detail))
}

/// A merged photo stands at the capture time of its reference: the same fraction and zone.
pub(crate) fn copy(c: &Connection, from: i64, to: i64) -> rusqlite::Result<()> {
    c.execute("INSERT OR REPLACE INTO capture_detail(file, state, time, nanos, utc_offset) SELECT ?2, state, time, nanos, utc_offset FROM capture_detail WHERE file = ?1", [from, to])?;
    Ok(())
}

/// Offer files that could not be opened again (see [`crate::places::offer_unreadable_again`]).
pub(crate) fn retry_unreadable(db: &Db, now: u64) -> Result<usize, String> {
    crate::places::offer_unreadable_again(db, "capture_detail", now)
}

impl Row {
    /// Order by capture time: without one at the end, then the time, within the same second the fraction (files that
    /// name none first). What still is equal the caller orders as it likes (name …).
    pub fn cmp_capture(&self, other: &Row) -> Ordering {
        self.capture.is_none().cmp(&other.capture.is_none()).then_with(|| self.capture.cmp(&other.capture)).then_with(|| self.capture_detail.nanos.cmp(&other.capture_detail.nanos))
    }

    /// The grid's order "newest first": the capture times turned round, without one still at the end; the same moment by
    /// name, an original before its copies.
    pub fn cmp_newest_first(&self, other: &Row) -> Ordering {
        let moment = match (&self.capture, &other.capture) {
            (Some(_), Some(_)) => other.cmp_capture(self),
            _ => self.cmp_capture(other),
        };
        moment.then_with(|| self.name.cmp(&other.name)).then_with(|| self.copy.is_some().cmp(&other.copy.is_some()))
    }

    /// Time zone of the capture time as shown behind it ("+02:00").
    pub fn capture_zone(&self) -> Option<String> {
        self.capture.as_ref().and_then(|_| self.capture_detail.offset())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use photo_meta::export_meta::{ExportFields, OwnFields, Shot};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    const SHOT: &str = "2024-05-11T14:03:22";

    /// An empty library with one folder in a directory of its own.
    struct Lib {
        dir: PathBuf,
        db: Db,
    }

    impl Drop for Lib {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Lib {
        fn new(name: &str) -> Lib {
            let dir = std::env::temp_dir().join(format!("graineo-capture-detail-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let db = Db::open(&dir.join("library.sqlite")).unwrap();
            let root = db.create_root(&format!("{}/", dir.display()), "t", "own", None).unwrap();
            db.create_folder(root, "", None).unwrap();
            Lib { dir, db }
        }

        /// A photo in the library; `known`: its shooting data were read by an earlier version.
        fn add(&self, name: &str, nanos: Option<u32>, zone: Option<i16>, known: bool) -> i64 {
            std::fs::write(self.dir.join(name), jpeg(nanos, zone)).unwrap();
            let format = if name.ends_with("X3F") { "X3F" } else { "JPG" };
            let done = i64::from(known);
            self.db
                .conn
                .execute(
                    "INSERT INTO file(folder, name, format, capture_time, camera, lens, iso, width, exif, text_read) VALUES(1, ?1, ?2, ?3, ?4, 'L', 100, 8, ?5, ?6)",
                    params![name, format, known.then_some(SHOT), known.then_some("Test"), if format == "X3F" { 3 } else { done }, done],
                )
                .unwrap();
            let id = self.db.conn.last_insert_rowid();
            if known {
                self.db.conn.execute("INSERT INTO place(file) VALUES(?1)", [id]).unwrap();
            }
            self.db.conn.execute("INSERT INTO image(file) VALUES(?1)", [id]).unwrap();
            id
        }

        fn pass(&self) -> crate::header_pass::Pass {
            let pace = || crate::header_pass::Pace { priority: pools::platform::Priority::Utility, threads: 2 };
            crate::header_pass::run(&self.db, 1000, &AtomicBool::new(false), &pace, &|_, _| {}).unwrap()
        }

        fn row(&self, file: i64) -> Row {
            self.db.rows().unwrap().into_iter().find(|r| r.file == file).unwrap()
        }

        fn names(&self) -> Vec<String> {
            self.db.rows().unwrap().into_iter().map(|r| r.name).collect()
        }
    }

    fn jpeg(nanos: Option<u32>, utc_offset: Option<i16>) -> Vec<u8> {
        let mut plain = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(16, 8, image::Rgb([10, 20, 30])).write_to(&mut plain, image::ImageFormat::Jpeg).unwrap();
        let shot = Shot { model: Some("Test".into()), date: Some("2024:05:11 14:03:22".into()), date_detail: CaptureDetail { nanos, utc_offset }, ..Default::default() };
        let fields = ExportFields { shot: Some(shot), ..Default::default() };
        photo_meta::meta_writer::with_metadata(plain.get_ref(), &OwnFields { fields, width: 16, height: 8 }).unwrap()
    }

    /// A plain RGB TIFF of 16 × 8 pixels.
    fn tiff() -> Vec<u8> {
        let entries: [(u16, u16, u32, u32); 10] =
            [(256, 4, 1, 16), (257, 4, 1, 8), (258, 3, 3, 134), (259, 3, 1, 1), (262, 3, 1, 2), (273, 4, 1, 140), (277, 3, 1, 3), (278, 4, 1, 8), (279, 4, 1, 384), (284, 3, 1, 1)];
        let mut t = b"II*\0\x08\0\0\0\x0A\0".to_vec();
        for (tag, kind, n, v) in entries {
            t.extend([&tag.to_le_bytes()[..], &kind.to_le_bytes(), &n.to_le_bytes(), &v.to_le_bytes()].concat());
        }
        t.extend([0, 0, 0, 0, 8, 0, 8, 0, 8, 0]);
        t.extend([90u8; 384]);
        t
    }

    /// A library as a version with schema 25 leaves it (the table is not there): opening adds it without a version step
    /// or a backup, the header pass reads fraction and zone once and touches nothing else.
    #[test]
    fn a_library_of_schema_25_is_filled_once() {
        let l = Lib::new("old");
        let b = l.add("a.jpg", Some(700_000_000), Some(120), true);
        let a = l.add("b.jpg", Some(50_000_000), None, true);
        let x = l.add("c.X3F", None, None, true);
        l.db.conn.execute_batch("DROP TABLE capture_detail").unwrap();
        // an open library without the table (a backup opened read-only): rows as before
        assert_eq!(l.names(), ["a.jpg", "b.jpg", "c.X3F"]);
        assert!(of_file(&l.db.conn, a).is_empty());
        let path = l.dir.join("library.sqlite");
        let db = Db::open(&path).unwrap();
        assert_eq!(db.conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0)).unwrap(), crate::db::VERSION);
        assert!(!crate::db::migration_backup_path(&path).exists());
        assert_eq!(crate::header_pass::open_count(&db), 2, "X3F are not looked at");
        // (the header pass marks the texts of some files once on its own: not the matter here)
        crate::text_fields::mark_reread_once(&db);
        db.conn.execute("UPDATE file SET text_read = 1", []).unwrap();
        let state = |db: &Db| db.conn.query_row("SELECT group_concat(id || exif || text_read || lens || coalesce(capture_time, '')) FROM file", [], |r| r.get::<_, String>(0)).unwrap();
        let before = state(&db);
        let p = l.pass();
        assert_eq!((p.done, p.exif, p.refined), (2, 0, 2));
        assert_eq!(state(&db), before);
        assert_eq!(l.row(b).capture_detail, CaptureDetail { nanos: Some(700_000_000), utc_offset: Some(120) });
        assert_eq!(l.row(b).capture_zone().as_deref(), Some("+02:00"));
        assert_eq!(l.row(b).capture.as_deref(), Some(SHOT), "the time itself stays to the second");
        assert!(l.row(x).capture_detail.is_empty());
        // within the second the fraction decides, a file without one first
        assert_eq!(l.names(), ["c.X3F", "b.jpg", "a.jpg"]);
        assert_eq!((crate::header_pass::open_count(&db), l.pass().done), (0, 0));
    }

    /// A new photo brings fraction and zone along with its shooting data, in the same look at the file.
    #[test]
    fn a_new_photo_has_them_at_once() {
        let l = Lib::new("new");
        let f = l.add("a.jpg", Some(120_000_000), Some(0), false);
        let p = l.pass();
        assert_eq!((p.done, p.exif, p.refined), (1, 1, 0));
        assert_eq!(l.row(f).capture.as_deref(), Some(SHOT));
        assert_eq!(l.row(f).capture_detail, CaptureDetail { nanos: Some(120_000_000), utc_offset: Some(0) });
        assert_eq!(crate::header_pass::open_count(&l.db), 0);
    }

    /// A time set by hand stays: the fraction follows it, the zone is left out until the camera time is restored. A
    /// time from elsewhere (Lightroom, another version) has neither.
    #[test]
    fn a_corrected_time_is_left_alone() {
        let l = Lib::new("corrected");
        let f = l.add("a.jpg", Some(370_000_000), Some(120), true);
        crate::time_correction::relocate(&l.db, &[f], 3600, true).unwrap();
        l.pass();
        let r = l.row(f);
        assert_eq!((r.capture.as_deref(), r.capture_detail), (Some("2024-05-11T15:03:22"), CaptureDetail { nanos: Some(370_000_000), utc_offset: None }));
        // the sidecar keeps the fraction, and it reads back as the same correction
        crate::store::write_sidecar_from_library(&l.db, f, true).unwrap();
        let xmp = std::fs::read_to_string(l.dir.join("a.xmp")).unwrap();
        assert!(xmp.contains("exif:DateTimeOriginal=\"2024-05-11T15:03:22.37\""), "{xmp}");
        let v = crate::xmp::read_text(&xmp).unwrap();
        assert_eq!(v.time_correction, Some(("2024-05-11T15:03:22".into(), SHOT.into())));
        assert_eq!(v.time_fraction.nanos, Some(370_000_000));
        crate::time_correction::restore(&l.db, &[f], true).unwrap();
        assert_eq!(l.row(f).capture_zone().as_deref(), Some("+02:00"));
        l.db.conn.execute("UPDATE file SET capture_time = '2024-05-11T16:00:00'", []).unwrap();
        assert!(l.row(f).capture_detail.is_empty());
    }

    /// A file that cannot be opened is marked and offered again when its drive is there, not at every pass.
    #[test]
    fn unreadable_files_come_later() {
        let l = Lib::new("away");
        let f = l.add("a.jpg", Some(370_000_000), None, true);
        let bytes = std::fs::read(l.dir.join("a.jpg")).unwrap();
        std::fs::remove_file(l.dir.join("a.jpg")).unwrap();
        l.pass();
        let state = || l.db.conn.query_row("SELECT state FROM capture_detail WHERE file = ?1", [f], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!((state(), crate::header_pass::open_count(&l.db)), (-1, 0));
        std::fs::write(l.dir.join("a.jpg"), bytes).unwrap();
        let later = crate::now() as u64 + 30 * 86_400;
        assert_eq!(retry_unreadable(&l.db, later).unwrap(), 1);
        l.pass();
        assert_eq!((state(), l.row(f).capture_detail.nanos), (1, Some(370_000_000)));
        // a drive that is away (status 2) is not selected at all: no mark, looked at once it is back
        l.db.conn.execute_batch("DELETE FROM capture_detail; UPDATE file SET status = 2").unwrap();
        assert_eq!(l.pass().done, 0);
        l.db.conn.execute("UPDATE file SET status = 0", []).unwrap();
        assert_eq!(l.pass().refined, 1);
    }

    /// "Metadaten neu einlesen" and a changed file bring the new values.
    #[test]
    fn a_changed_file_is_read_again() {
        let l = Lib::new("again");
        let f = l.add("a.jpg", None, None, true);
        l.pass();
        assert!(l.row(f).capture_detail.is_empty());
        std::fs::write(l.dir.join("a.jpg"), jpeg(Some(10_000_000), Some(-210))).unwrap();
        let o = crate::metadata_reread::run(&l.db, &[f], false, Default::default(), &AtomicBool::new(false), &|_, _| {}).unwrap();
        assert_eq!(o.changed, 1);
        assert_eq!(l.row(f).capture_detail, CaptureDetail { nanos: Some(10_000_000), utc_offset: Some(-210) });
    }

    /// Time of the one-time look at a large old library, and what the additional join costs `Db::rows`:
    /// `cargo test -p library --release -- --ignored --nocapture measure_backfill`
    #[test]
    #[ignore]
    fn measure_backfill() {
        const N: usize = 50_000;
        let l = Lib::new("measure");
        let bytes = jpeg(Some(370_000_000), Some(120));
        crate::text_fields::mark_reread_once(&l.db);
        let tx = l.db.conn.unchecked_transaction().unwrap();
        for i in 0..N {
            let name = format!("{i:05}.jpg");
            std::fs::write(l.dir.join(&name), &bytes).unwrap();
            tx.execute("INSERT INTO file(id, folder, name, format, capture_time, camera, lens, width, exif, text_read) VALUES(?1, 1, ?2, 'JPG', ?3, 'Test', 'L', 16, 1, 1)", params![i as i64 + 1, name, SHOT]).unwrap();
            tx.execute("INSERT INTO place(file) VALUES(?1)", [i as i64 + 1]).unwrap();
            tx.execute("INSERT INTO image(file) VALUES(?1)", [i as i64 + 1]).unwrap();
        }
        tx.commit().unwrap();
        let ms = |t: std::time::Instant| t.elapsed().as_millis();
        let rows = |what: &str| {
            for _ in 0..3 {
                let t = std::time::Instant::now();
                assert_eq!(l.db.rows().unwrap().len(), N);
                eprintln!("rows {what}: {} ms", ms(t));
            }
        };
        rows("before");
        let t = std::time::Instant::now();
        assert_eq!(crate::header_pass::open_count(&l.db), N);
        eprintln!("open_count: {} ms", ms(t));
        for (threads, priority) in [(2, pools::platform::Priority::Background), (8, pools::platform::Priority::Utility)] {
            l.db.conn.execute("DELETE FROM capture_detail", []).unwrap();
            let t = std::time::Instant::now();
            let (mut done, mut longest) = (0, 0);
            loop {
                // in pieces, as the upkeep thread does
                let piece = std::time::Instant::now();
                let p = crate::header_pass::run(&l.db, crate::upkeep::PIECE, &AtomicBool::new(false), &|| crate::header_pass::Pace { priority, threads }, &|_, _| {}).unwrap();
                if p.done == 0 {
                    break;
                }
                done += p.done;
                longest = longest.max(ms(piece));
            }
            eprintln!("{done} files, {threads} thread(s): {} ms, longest piece {longest} ms", ms(t));
        }
        // the pass leaves its own class on this thread
        pools::platform::set_priority(pools::platform::Priority::UserInitiated);
        rows("after");
    }

    /// Cost of the join in `Db::rows`: the same library with and without filled rows, in turns (no photo files needed).
    #[test]
    #[ignore = "measurement"]
    fn measure_rows() {
        const N: i64 = 50_000;
        let l = Lib::new("measure-rows");
        let tx = l.db.conn.unchecked_transaction().unwrap();
        for i in 1..=N {
            tx.execute("INSERT INTO file(id, folder, name, format, capture_time, camera, lens, width, exif, text_read) VALUES(?1, 1, ?2, 'JPG', ?3, 'Test', 'L', 16, 1, 1)", params![i, format!("{i:05}.jpg"), SHOT]).unwrap();
            tx.execute("INSERT INTO place(file) VALUES(?1)", [i]).unwrap();
            tx.execute("INSERT INTO image(file) VALUES(?1)", [i]).unwrap();
        }
        tx.commit().unwrap();
        for _ in 0..5 {
            for filled in [false, true] {
                l.db.conn.execute("DELETE FROM capture_detail", []).unwrap();
                if filled {
                    l.db.conn.execute("INSERT INTO capture_detail(file, time, nanos, utc_offset) SELECT id, capture_time, 370000000, 120 FROM file", []).unwrap();
                }
                l.db.rows().unwrap();
                let t = std::time::Instant::now();
                assert_eq!(l.db.rows().unwrap().len(), N as usize);
                eprintln!("rows, filled {filled}: {} ms", t.elapsed().as_millis());
            }
        }
    }

    /// The exported file names the same moment as the original, in the EXIF block of every format.
    #[test]
    fn export_keeps_fraction_and_zone() {
        let l = Lib::new("export");
        for (name, d) in [("both", CaptureDetail { nanos: Some(370_000_000), utc_offset: Some(120) }), ("zone", CaptureDetail { nanos: None, utc_offset: Some(-210) }), ("none", CaptureDetail::default())] {
            let original = l.dir.join(format!("{name}.jpg"));
            std::fs::write(&original, jpeg(d.nanos, d.utc_offset)).unwrap();
            for ext in ["jpg", "png", "tif"] {
                let out = l.dir.join(format!("{name}-out.{ext}"));
                if ext == "tif" {
                    std::fs::write(&out, tiff()).unwrap();
                } else {
                    image::RgbImage::from_pixel(16, 8, image::Rgb([10, 20, 30])).save(&out).unwrap();
                }
                crate::export_meta::write(&out, &original, &ExportFields::default()).unwrap();
                if let Some(keep) = std::env::var_os("GRAINEO_TEST_EXPORT_KEEP") {
                    std::fs::copy(&out, Path::new(&keep).join(out.file_name().unwrap())).unwrap();
                }
                let h = photo_meta::exif_header::read(&out).unwrap();
                assert_eq!((h.props.capture.as_deref(), h.props.capture_detail), (Some(SHOT), d), "{name}.{ext}");
                let p = crate::imageio::properties(&out).unwrap();
                assert_eq!((p.capture.as_deref(), p.capture_detail), (Some(SHOT), d), "{name}.{ext} as the system reads it");
            }
        }
    }
}
