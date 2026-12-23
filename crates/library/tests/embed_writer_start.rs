//! The writer thread of the option "Metadaten in JPEG-Dateien schreiben", in a process of its own (it is started once per
//! process and keeps the counts the interface draws): at its start it counts what an earlier run left undone at once, not
//! only after its first pause, and removes old leftovers of an interrupted write from the folders of waiting files.

use std::time::{Duration, Instant};

use library::db::Db;

#[test]
fn the_writer_counts_at_its_start_and_sweeps_old_leftovers() {
    let dir = std::env::temp_dir().join(format!("graineo-embed-start-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("photos")).unwrap();
    std::env::set_var("GRAINEO_DATA_DIR", &dir);
    std::env::set_var("GRAINEO_EMBED_META", "1");
    std::env::set_var("GRAINEO_EMBED_ALLOW_UNPROVEN", "1");
    let img = image::RgbImage::from_fn(16, 16, |x, y| image::Rgb([(x * 9) as u8, (y * 7) as u8, 99]));
    let mut bytes = Vec::new();
    img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 85)).unwrap();
    for n in ["a.jpg", "b.jpg"] {
        std::fs::write(dir.join("photos").join(n), &bytes).unwrap();
    }
    let path = dir.join("library.sqlite");
    let db = Db::open(&path).unwrap();
    library::reconcile::add_folder(&db, &dir.join("photos"), &|_| {}).unwrap();
    let ids: Vec<i64> = db.conn.prepare("SELECT id FROM file ORDER BY name").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
    assert_eq!(ids.len(), 2);
    // one file failed for good in an earlier run, one still waits (far in the future: it is not written during the test)
    db.conn.execute("INSERT INTO pending_embed_write(file, since, tries, error) VALUES(?1, 1, 1000, 'schreibgeschützt')", [ids[0]]).unwrap();
    db.conn.execute("INSERT INTO pending_embed_write(file, since, tries, error) VALUES(?1, 99999999999, 0, NULL)", [ids[1]]).unwrap();
    let orphan = dir.join("photos").join(".a.jpg.graineo-4242-7.tmp");
    std::fs::write(&orphan, [0xFF, 0xD8, 0xFF, 1]).unwrap();
    std::fs::OpenOptions::new().write(true).open(&orphan).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(7200)).unwrap();
    assert_eq!((library::embed_writer::waiting(), library::embed_writer::failed_count()), (0, 0));
    library::embed_writer::start_writer(path, || {});
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(2000) && (library::embed_writer::failed_count() != 1 || library::embed_writer::waiting() != 1 || orphan.exists()) {
        std::thread::sleep(Duration::from_millis(20));
    }
    // the wake-up wait of the loop is 3 s: this was only seen after it before
    assert_eq!((library::embed_writer::waiting(), library::embed_writer::failed_count()), (1, 1), "counted within {:?}", t.elapsed());
    assert!(!orphan.exists(), "old leftover removed at the start");
    let _ = std::fs::remove_dir_all(&dir);
}
