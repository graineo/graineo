//! What each kind of background work costs when ten photos came to a library of 60 000: time and pages read, with an empty
//! page cache. A measurement (`cargo test --release -p library --test background_cost -- --ignored --nocapture`).
//! `GRAINEO_TEST_KEEP=<file>` only makes the library there, without search index and series: for runs of the app.

mod slow_disk;

use library::db::Db;
use slow_disk::take_reads;

#[test]
#[ignore]
fn ten_new_photos_in_a_large_library() {
    slow_disk::install();
    let keep = std::env::var_os("GRAINEO_TEST_KEEP").map(std::path::PathBuf::from);
    let p = keep.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("graineo-background-cost-{}.sqlite", std::process::id())));
    let _ = std::fs::remove_file(&p);
    {
        let db = Db::open(&p).unwrap();
        // 60 000 photos on 4000 days, a third as RAW+JPEG pairs, a fifth edited, all looked at
        db.conn
            .execute_batch(
                "BEGIN;
                 INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/none/', 'none', 'own');
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 400) INSERT INTO folder(id, root, path) SELECT i, 1, 'folder ' || i || '/' FROM n;
                 WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i < 59999)
                 INSERT INTO file(id, folder, name, format, size, mtime, status, camera, lens, aperture, focal_length, iso, time, width, height, orientation, exif, text_read, textmeta, xmp_read, capture_time)
                   SELECT i + 1, i / 150 + 1, 'IMG_' || (i / 3 * 3 + CASE i % 3 WHEN 1 THEN 0 ELSE i % 3 END) || CASE i % 3 WHEN 1 THEN '.CR3' ELSE '.JPG' END, CASE i % 3 WHEN 1 THEN 'CR3' ELSE 'JPG' END,
                          4000000 + i, 1500000000 + i, 0, 'Camera ' || (i / 15 % 5), 'EF 50mm f/1.8', 2.8, 50, 100, 0.01, 6000, 4000, 1, 1, 1, '{\"title\":\"' || i || '\"}', 1,
                          strftime('%Y-%m-%dT%H:%M:%S', '2012-01-01', '+' || (i / 15) || ' days', '+' || (36000 + i % 15 / 3 * 2) || ' seconds') FROM n;
                 INSERT INTO image(id, file, caption, stars) SELECT id, id, 'harbour evening light ' || id, id % 6 FROM file;
                 INSERT INTO develop_state(file, copy, settings, settings_time) SELECT id, '', '{\"exposure\":0.5,\"history\":\"' || hex(zeroblob(1500)) || '\"}', 1 FROM file WHERE id % 5 = 0;
                 INSERT INTO image_quality(file, version, signature, computed) SELECT id, 1, zeroblob(200), 0 FROM file;
                 COMMIT;",
            )
            .unwrap();
        if keep.is_some() {
            return;
        }
        library::search::build_index(&db).unwrap();
        library::search::update_missing(&db).unwrap();
        library::series::regroup(&db, false, &|| false).unwrap();
        db.conn
            .execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 10)
                 INSERT INTO file(id, folder, name, format, size, status, camera, exif, text_read, capture_time) SELECT 100000 + i, 400, 'NEW_' || i || '.JPG', 'JPG', 5, 0, 'Camera 1', 1, 1, '2025-03-01T10:00:0' || (i / 2) FROM n;
                 INSERT INTO image(id, file) SELECT id, id FROM file WHERE id > 100000;
                 PRAGMA wal_checkpoint(TRUNCATE);",
            )
            .unwrap();
        let plan: Vec<String> = db.conn.prepare("EXPLAIN QUERY PLAN SELECT 1 FROM file WHERE xmp_read IS NULL AND format = 'VIDEO'").unwrap().query_map([], |r| r.get(3)).unwrap().flatten().collect();
        eprintln!("sidecars: {plan:?}");
    }
    let measure = |what: &str, work: &mut dyn FnMut(&Db) -> String| {
        let db = Db::open(&p).unwrap();
        take_reads();
        let t = std::time::Instant::now();
        let out = work(&db);
        eprintln!("{what:<44} {:>8.1} ms {:>7} pages  {out}", t.elapsed().as_secs_f64() * 1e3, take_reads());
    };
    use library::*;
    measure("series: days changed", &mut |db| format!("{:?}", series_days::open(&db.conn).unwrap().days));
    measure("series: photos without signature", &mut |db| series::files_without_signature(db, &series_days::open(&db.conn).unwrap()).len().to_string());
    let every = || series_days::Open { all: true, stacks: true, ..Default::default() };
    measure("  up to 1.12.0: of every day", &mut |db| series::files_without_signature(db, &every()).len().to_string());
    measure("  up to 1.12.0: grouping, every day read", &mut |db| format!("{:?}", series::regroup_days(db, &every(), false, &|| true, &|_, _| {}, false).unwrap().days));
    measure("series: grouping", &mut |db| format!("{:?}", series::regroup(db, false, &|| false).unwrap().regrouped_days));
    measure("series: photos in stacks without quality", &mut |db| series_quality::stack_files_without_quality(db).len().to_string());
    measure("search index: new photos", &mut |db| search::update_missing(db).unwrap().to_string());
    measure("shooting data: open files", &mut |db| header_pass::open_count(db).to_string());
    measure("metadata to reread", &mut |db| metadata_reread::count_stale(db).unwrap().to_string());
    measure("places", &mut |db| places::backfill_known(db, 100_000, &Default::default(), &|_| {}).unwrap().named.len().to_string());
    measure("sidecars: open", &mut |db| sidecar_import::unread_count(&db.conn).to_string());
    measure("sidecars: a step", &mut |db| format!("{:?}", sidecar_import::import_unread(db, 500, &|| ()).unwrap().files));
    measure("pairs", &mut |db| pairs::find(db).unwrap().len().to_string());
    measure("edited photos", &mut |db| store::edited_in(&db.conn).len().to_string());
    measure("not in the catalog", &mut |db| not_in_catalog::search_report(db, &|_| {}, true).unwrap().entries.len().to_string());
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{end}", p.display()));
    }
}
