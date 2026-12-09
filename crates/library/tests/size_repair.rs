//! Dimensions stored from an import thumbnail (before 1.9.0) are read again from the file once.

use library::db::Db;
use library::reconcile::{self, Depth, Options};

fn size(db: &Db, name: &str) -> (Option<i64>, Option<i64>) {
    db.conn.query_row("SELECT width, height FROM file WHERE name=?1", [name], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
}

#[test]
fn thumbnail_sizes_are_read_again_once() {
    let d = std::env::temp_dir().join(format!("graineo-size-repair-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let f = d.join("Photos");
    std::fs::create_dir_all(&f).unwrap();
    image::RgbImage::new(1600, 1200).save(f.join("big.jpg")).unwrap();
    image::RgbImage::new(640, 480).save(f.join("small.jpg")).unwrap();
    std::fs::write(f.join("gone.CR2"), b"x").unwrap();
    let db = Db::open(&d.join("library.sqlite")).unwrap();
    reconcile::add_root(&db, &f, &|_| {}).unwrap();
    reconcile::run(&db, None, &Options { depth: Depth::Full, write_now: Some(false), progress: &|_| {}, count: &|_, _| {}, pause: &|| {}, ask_large: false, stop: None }).unwrap();

    // as an import with "copy" left them: the 512 px thumbnail's size
    db.conn.execute("UPDATE file SET width = 512, height = 384 WHERE name IN ('big.jpg', 'gone.CR2')", []).unwrap();
    db.conn.execute("UPDATE file SET width = 640, height = 480 WHERE name = 'small.jpg'", []).unwrap();
    std::fs::remove_file(f.join("gone.CR2")).unwrap();

    // the sync of this test already marked the library as repaired: nothing happens again
    assert_eq!(library::size_repair::run_once(&db).unwrap(), 0);
    assert_eq!(size(&db, "big.jpg"), (Some(512), Some(384)));

    let n = library::size_repair::repair(&db).unwrap();
    assert_eq!(size(&db, "big.jpg"), (Some(1600), Some(1200)), "read again from the file");
    assert_eq!(size(&db, "small.jpg"), (Some(640), Some(480)), "a really small photo keeps its size");
    assert_eq!(size(&db, "gone.CR2"), (None, None), "unreachable: empty, the next preview fills it");
    assert_eq!(n, 2);
    let _ = std::fs::remove_dir_all(&d);
}
