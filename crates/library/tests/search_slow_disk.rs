//! Looking for photos the search index lacks, or has too many of, never keeps others from writing to the library, also
//! on a very slow disk.

mod slow_disk;

use library::db::Db;
use slow_disk::{slow_reads, take_reads, LockProbe};
use std::time::Duration;

const PHOTOS: i64 = 20_000;
const ROUNDS: i64 = 3;

fn library() -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("graineo-search-slow-{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let db = Db::open(&p).unwrap();
    db.conn
        .execute_batch(&format!(
            "BEGIN;
             INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/none/', 'none', 'own');
             INSERT INTO folder(id, root, path) VALUES(1, 1, '');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < {PHOTOS})
             INSERT INTO file(id, folder, name, format, status, camera) SELECT i, 1, 'photo' || i || '.jpg', 'JPEG', 0, 'Camera ' || (i % 7) FROM n;
             INSERT INTO image(id, file, caption) SELECT id, id, 'harbour evening light number ' || id || ' with boats, ropes and gulls ' || (id * 7919 % 10007) FROM file;
             COMMIT;"
        ))
        .unwrap();
    library::search::build_index(&db).unwrap();
    db.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    p
}

/// Longest time the library was locked, and pages read, while `work` ran on a slow disk with an empty page cache.
fn locked_during(p: &std::path::Path, work: impl FnOnce(&Db) + Send + 'static) -> (Duration, u64) {
    let probe = LockProbe::start(p);
    let q = p.to_path_buf();
    let reads = std::thread::spawn(move || {
        let _piece = library::upkeep::wait_for(library::upkeep::Chore::Care, &|| false).unwrap();
        let db = Db::open(&q).unwrap();
        take_reads();
        slow_reads(Duration::from_millis(1));
        work(&db);
        take_reads()
    })
    .join()
    .unwrap();
    (probe.longest(), reads)
}

#[test]
fn the_search_index_never_holds_the_library_while_it_looks() {
    slow_disk::install();
    let p = library();
    let edit = |sql: &str| Db::open(&p).unwrap().conn.execute_batch(sql).unwrap();
    let entries = || -> i64 { Db::open(&p).unwrap().conn.query_row("SELECT count(*) FROM search_trigram_docsize", [], |r| r.get(0)).unwrap() };
    let new_photos = |from: i64| {
        format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 10)
             INSERT INTO file(id, folder, name, format, status) SELECT {from} + i, 1, 'new' || ({from} + i) || '.jpg', 'JPEG', 0 FROM n;
             INSERT INTO image(id, file) SELECT id, id FROM file WHERE id > {from};"
        )
    };
    // the old way and the new one in turn, so that a busy machine treats them alike; the best round of the old way
    // against the worst of the new one
    let (mut before, mut after, mut usual) = ((Duration::MAX, u64::MAX), (Duration::ZERO, 0), (Duration::ZERO, 0));
    let least = |a: (Duration, u64), b: (Duration, u64)| (a.0.min(b.0), a.1.min(b.1));
    let most = |a: (Duration, u64), b: (Duration, u64)| (a.0.max(b.0), a.1.max(b.1));
    for round in 0..ROUNDS {
        // up to 1.12.0: one statement over the whole index, with the write lock
        edit(&format!("DELETE FROM file WHERE id BETWEEN {} AND {}", round * 10 + 1, round * 10 + 3));
        before = least(before, locked_during(&p, |db| {
            db.conn.execute("DELETE FROM search_word WHERE rowid NOT IN (SELECT id FROM image)", []).unwrap();
            db.conn.execute("DELETE FROM search_trigram WHERE rowid NOT IN (SELECT id FROM image)", []).unwrap();
        }));
        assert_eq!(entries(), PHOTOS - 3 + round * 14);
        // now, with the same work and ten new photos (the daily comparison)
        edit(&format!("DELETE FROM file WHERE id BETWEEN {} AND {}; DELETE FROM info WHERE name = 'search_compared'; {}", round * 10 + 5, round * 10 + 7, new_photos(100_000 + round * 1000)));
        after = most(after, locked_during(&p, |db| assert_eq!(library::search::update_missing(db).unwrap(), 10)));
        assert_eq!(entries(), PHOTOS + 4 + round * 14);
        // and with nothing but ten more photos (the usual case after an import)
        edit(&new_photos(100_500 + round * 1000));
        usual = most(usual, locked_during(&p, |db| assert_eq!(library::search::update_missing(db).unwrap(), 10)));
    }
    eprintln!("locked (pages read): up to 1.12.0 {before:?}, now {after:?}, ten new photos {usual:?}");
    for x in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{x}", p.display()));
    }
    assert!(after.0 * 5 < before.0, "{after:?} against {before:?}");
    assert!(usual.1 * 5 < before.1, "ten new photos read {} pages", usual.1);
}
