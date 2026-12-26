//! Audit 1.10 (N4): does `Db::standard()` (96 call sites in the UI) wait for a writer? Opening a connection and reading
//! with a long write transaction open elsewhere must stay fast (WAL: readers never wait for writers). One test per
//! process: it sets the data folder.

use std::time::{Duration, Instant};

#[test]
fn opening_and_reading_does_not_wait_for_a_writer() {
    let dir = std::env::temp_dir().join(format!("graineo-audit-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("GRAINEO_DATA_DIR", &dir);
    {
        let db = library::db::Db::standard().unwrap();
        db.set_info("audit", "1").unwrap();
    }
    // a writer holding the write lock for a second (a background import, say)
    let writer = std::thread::spawn(|| {
        let db = library::db::Db::standard_as(library::conn::Class::User).unwrap();
        let tx = db.conn.unchecked_transaction().unwrap();
        tx.execute("INSERT OR REPLACE INTO info(name, value) VALUES('audit', '2')", []).unwrap();
        std::thread::sleep(Duration::from_millis(1200));
        tx.commit().unwrap();
    });
    std::thread::sleep(Duration::from_millis(200));
    let mut worst = Duration::ZERO;
    for _ in 0..50 {
        let t = Instant::now();
        let db = library::db::Db::standard().unwrap();
        let _ = db.image_count();
        worst = worst.max(t.elapsed());
    }
    writer.join().unwrap();
    eprintln!("Db::standard() + one read while a writer holds the lock: worst of 50 = {worst:?}");
    assert!(worst < Duration::from_millis(100), "worst {worst:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
