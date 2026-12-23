//! The option "Metadaten in JPEG-Dateien schreiben" through the public paths of the library, in a process of its own (the
//! option is switched on for the whole process): a change queues the JPEG once, the writer writes after the quiet, the
//! JPEG gets no sidecar, a RAW still does, switching off stops everything, and nothing is made again afterwards.

use std::path::{Path, PathBuf};

use library::db::Db;
use library::embed_writer::{self, Round};
use library::safe_replace::Flush;

fn jpeg(seed: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(40, 30, |x, y| image::Rgb([((x + seed) * 7 % 251) as u8, (y * 5 % 241) as u8, ((x ^ y) * 3 % 239) as u8]));
    let mut v = Vec::new();
    img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut v, 85)).unwrap();
    v
}

fn setup(n: usize) -> (PathBuf, Db) {
    let dir = std::env::temp_dir().join(format!("graineo-embed-option-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("photos")).unwrap();
    // the option is on for this process; writes are allowed in the own data folder and the temporary one
    std::env::set_var("GRAINEO_DATA_DIR", &dir);
    std::env::set_var("GRAINEO_EMBED_META", "1");
    std::env::set_var("GRAINEO_LIBRARY_SIDECARS", "1");
    for i in 0..n {
        std::fs::write(dir.join("photos").join(format!("p{i:03}.jpg")), jpeg(i as u32)).unwrap();
    }
    std::fs::write(dir.join("photos").join("r.cr3"), vec![5u8; 4000]).unwrap();
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    library::reconcile::add_folder(&db, &dir.join("photos"), &|_| {}).unwrap();
    db.conn.execute("UPDATE file SET xmp_read = 1", []).unwrap();
    (dir, db)
}

fn files(db: &Db, format: &str) -> Vec<(i64, PathBuf)> {
    let mut st = db.conn.prepare("SELECT id FROM file WHERE format = ?1 ORDER BY name").unwrap();
    let ids: Vec<i64> = st.query_map([format], |r| r.get(0)).unwrap().flatten().collect();
    ids.into_iter().map(|i| (i, db.file_path(i).unwrap())).collect()
}

fn xmp_stars(p: &Path) -> Option<u8> {
    let e = photo_meta::jpeg_embed::read(&std::fs::read(p).unwrap()).unwrap();
    library::xmp::read_text(e.xmp.as_deref()?).map(|v| v.stars)
}

#[test]
fn changes_queue_once_write_after_the_quiet_and_leave_no_sidecar() {
    let (dir, db) = setup(40);
    let jpgs = files(&db, "JPG");
    let raw = files(&db, "CR3");
    assert_eq!((jpgs.len(), raw.len()), (40, 1));
    // every star click of a series: queued, one entry per photo with the latest time
    for (file, _) in &jpgs {
        let image: i64 = db.conn.query_row("SELECT id FROM image WHERE file = ?1 AND copy IS NULL", [file], |r| r.get(0)).unwrap();
        for stars in 1..=5u8 {
            db.set_rating(&[image], Some(stars), None, None).unwrap();
            library::sync::write_sidecar(&db, *file).unwrap();
        }
    }
    let rimage: i64 = db.conn.query_row("SELECT id FROM image WHERE file = ?1", [raw[0].0], |r| r.get(0)).unwrap();
    db.set_rating(&[rimage], Some(2), None, None).unwrap();
    library::sync::write_sidecar(&db, raw[0].0).unwrap();
    let rows: i64 = db.conn.query_row("SELECT count(*) FROM pending_embed_write", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 40, "200 clicks are 40 entries");
    // the quiet has not come yet: nothing is written
    assert_eq!(embed_writer::write_queued(&db, 100, 3600, Flush::Drive, &|| {}, &|| false).unwrap(), Round::default());
    let before: Vec<Vec<u8>> = jpgs.iter().map(|(_, p)| std::fs::read(p).unwrap()).collect();
    assert!(before.iter().all(|b| photo_meta::jpeg_embed::read(b).unwrap().xmp.is_none()));
    // after it: one write per photo, every file says 5 stars, the pixels are the same
    let r = embed_writer::write_queued(&db, 100, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!((r.written, r.failed), (40, 0));
    for ((_, p), b) in jpgs.iter().zip(&before) {
        assert_eq!(xmp_stars(p), Some(5));
        let a = std::fs::read(p).unwrap();
        assert_eq!(image::load_from_memory(&a).unwrap().to_rgb8().into_raw(), image::load_from_memory(b).unwrap().to_rgb8().into_raw());
    }
    // no sidecar for a JPEG with the option on, the RAW has its own
    library::store::write_queued(&db, 100, true, &|| {}).unwrap();
    let sidecars: Vec<String> = std::fs::read_dir(dir.join("photos")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".xmp")).collect();
    assert_eq!(sidecars, vec!["r.xmp".to_string()], "{sidecars:?}");
    // the sync after our own writes finds nothing to do: sizes and times in the library are those of the files
    library::reconcile::reconcile(&db, None, &|_| {}).unwrap();
    for (file, p) in &jpgs {
        let (size, mtime): (i64, i64) = db.conn.query_row("SELECT size, mtime FROM file WHERE id = ?1", [file], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let m = std::fs::metadata(p).unwrap();
        assert_eq!((size, mtime), (m.len() as i64, m.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64));
    }
    let stale: i64 = db.conn.query_row("SELECT count(*) FROM file WHERE format = 'JPG' AND (partial_hash IS NULL OR exif <> (SELECT exif FROM file f2 WHERE f2.id = file.id))", [], |r| r.get(0)).unwrap();
    assert_eq!(stale, 0);
    // a second pass over everything changes no file
    for (file, _) in &jpgs {
        embed_writer::queue_now(&db.conn, *file).unwrap();
    }
    let mtimes: Vec<_> = jpgs.iter().map(|(_, p)| std::fs::metadata(p).unwrap().modified().unwrap()).collect();
    let r = embed_writer::write_queued(&db, 100, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!((r.written, r.unchanged), (0, 40));
    assert_eq!(mtimes, jpgs.iter().map(|(_, p)| std::fs::metadata(p).unwrap().modified().unwrap()).collect::<Vec<_>>());
    // option off: nothing is queued any more
    std::env::set_var("GRAINEO_EMBED_META", "0");
    let image: i64 = db.conn.query_row("SELECT id FROM image WHERE file = ?1 AND copy IS NULL", [jpgs[0].0], |r| r.get(0)).unwrap();
    db.set_rating(&[image], Some(1), None, None).unwrap();
    library::sync::write_sidecar(&db, jpgs[0].0).unwrap();
    let rows: i64 = db.conn.query_row("SELECT count(*) FROM pending_embed_write", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0);
    assert_eq!(xmp_stars(&jpgs[0].1), Some(5), "the file keeps what it says");
    let _ = std::fs::remove_dir_all(&dir);
}
