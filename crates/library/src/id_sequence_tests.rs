//! Schema step 23 (`crate::id_sequence`): libraries of schema 22 are rebuilt with `AUTOINCREMENT` for `file` and
//! `image`, nothing else changes, and an id is never given twice afterwards.

use super::*;
use std::hash::{Hash, Hasher};

fn tmp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("graineo-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn one(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// A library as graineo with schema 22 left it: the current schema without `AUTOINCREMENT`.
fn schema_22(p: &Path) -> Connection {
    let c = Connection::open(p).unwrap();
    let schema = SCHEMA.replace("PRIMARY KEY AUTOINCREMENT", "PRIMARY KEY");
    assert!(!schema.contains("AUTOINCREMENT"));
    c.execute_batch(&schema).unwrap();
    c.pragma_update(None, "user_version", 22).unwrap();
    c.execute("INSERT INTO info(name, value) VALUES('schema_compatible', '20')", []).unwrap();
    c
}

/// Rows in every table that hangs on a file or image (and the rest of the library), `n` photos.
fn fill(c: &Connection, n: i64) {
    let folders = (n / 500).max(1);
    c.execute_batch(&format!(
        "PRAGMA foreign_keys = ON;
         BEGIN;
         INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/photos/', 'photos', 'own'), (2, '/lr/', 'lr', 'lightroom');
         WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < {folders})
           INSERT INTO folder(id, root, path) SELECT i, 1 + (i % 2), 'f' || i || '/' FROM s;
         INSERT INTO run(id, kind, source, started, added) VALUES(1, 'import', 'card', 1700000000, {n});
         WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < {n})
           INSERT INTO file(id, folder, name, format, size, mtime, camera, capture_time, width, height, orientation, status, lr_id, lens, iso, exif, partial_hash, xmp_read)
           SELECT i, 1 + (i % {folders}), 'IMG_' || i || '.CR3', 'CR3', 20000000 + i, 1700000000 + i, 'Canon EOS RP', '2024-05-01T10:00:00', 6000, 4000, 1, 0,
                  CASE WHEN i % 3 = 0 THEN i END, 'RF35mm F1.8', 100 * (1 + i % 8), 1, printf('%016x', i * 2654435761), CASE WHEN i % 7 = 0 THEN NULL ELSE 1 END FROM s;
         WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < {n})
           INSERT INTO image(id, file, copy, stars, flag, label, lr_id, run, changed) SELECT 10 * i, i, NULL, i % 6, (i % 3) - 1, i % 6, CASE WHEN i % 3 = 0 THEN i END, 1, 1700000000 + i FROM s;
         INSERT INTO image(id, file, copy, stars) SELECT 10 * file + 1, file, 'Kopie 1', 3 FROM image WHERE file % 10 = 0;
         INSERT INTO image_meta(image, title, latitude, longitude) SELECT id, 'title ' || id, 52.5, 13.4 FROM image WHERE id % 4 = 0;
         INSERT INTO place(file, state, latitude, longitude, city, country, name) SELECT id, 1, 52.5, 13.4, 'Berlin', 'Germany', 'Berlin, Germany' FROM file WHERE id % 4 = 0;
         WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 200)
           INSERT INTO keyword(id, name, parent, person) SELECT i, 'kw' || i, CASE WHEN i > 20 THEN 1 + i % 20 END, CASE WHEN i > 190 THEN 1 ELSE 0 END FROM s;
         INSERT INTO keyword_option(keyword, export, synonyms) VALUES(3, 0, 'x'), (4, 1, 'y');
         INSERT INTO person_info(keyword, hidden, preview) VALUES(191, 0, 10), (192, 1, NULL);
         INSERT INTO image_keyword(image, keyword) SELECT id, 1 + id % 200 FROM image;
         INSERT INTO image_keyword(image, keyword) SELECT id, 1 + (id / 7) % 200 FROM image WHERE 1 + (id / 7) % 200 != 1 + id % 200;
         INSERT INTO content_term_rejected(image, term, time) SELECT id, 'dog', 1 FROM image WHERE id % 50 = 0;
         WITH RECURSIVE s(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 50)
           INSERT INTO collection(id, name, parent, kind, search) SELECT i, 'c' || i, CASE WHEN i > 1 THEN 1 END, CASE WHEN i = 1 THEN 1 WHEN i = 50 THEN 2 ELSE 0 END, CASE WHEN i = 50 THEN 'stars:3' END FROM s;
         INSERT INTO collection_order(collection, parent, position) SELECT id, parent, id FROM collection WHERE parent IS NOT NULL;
         INSERT INTO collection_image(collection, image, position) SELECT 2 + id % 47, id, id FROM image WHERE id % 3 = 0;
         INSERT INTO ai(file, source, model, keywords, quality) SELECT id, 'imported', 'm', '[\"a\"]', id % 3 FROM file WHERE id % 5 = 0;
         INSERT INTO image_vector(file, model, source, vec) SELECT id, 'clip', 'preview', randomblob(256) FROM file;
         INSERT INTO text_vector(file, model, source, vec) SELECT id, 'clip', 'text', randomblob(128) FROM file WHERE id % 2 = 0;
         INSERT INTO image_vector_model(file, model, vec) SELECT id, 'siglip2', randomblob(128) FROM file WHERE id % 3 = 0;
         INSERT INTO text_vector_model(file, model, vec) SELECT id, 'xlmr', randomblob(64) FROM file WHERE id % 9 = 0;
         INSERT INTO aesthetic_score(file, scorer, version, raw, source, computed) SELECT id, 'own', '1', (id % 100) / 10.0, 'preview', 1 FROM file;
         INSERT INTO image_quality(file, version, signature, sharpness, computed) SELECT id, 3, randomblob(200), id % 17, 1 FROM file WHERE id % 2 = 1;
         INSERT INTO face(id, image, x, y, w, h, embedding, model, source, person, status, cluster) SELECT id / 10, id, 0.1, 0.1, 0.2, 0.2, randomblob(512), 'sface', 'graineo', CASE WHEN id % 30 = 0 THEN 191 + id % 10 END, CASE WHEN id % 30 = 0 THEN 'confirmed' ELSE 'unknown' END, id % 40 FROM image WHERE id % 50 = 0;
         INSERT INTO face_never(face, person) SELECT id, 195 FROM face WHERE id % 7 = 0;
         INSERT INTO pending_sidecar_write(file, since, baseline) SELECT id, 1, '{{}}' FROM file WHERE id % 1000 = 0;
         INSERT INTO develop_state(file, copy, settings, settings_time) SELECT id, '', '{{\"exposure\":0.5}}', 1 FROM file WHERE id % 2 = 0;
         INSERT INTO develop_state(file, copy, settings) SELECT file, copy, '{{\"exposure\":1}}' FROM image WHERE copy IS NOT NULL;
         INSERT INTO develop_step(file, copy, seq, time, kind, patch) SELECT file, copy, 0, 1, 'start', settings FROM develop_state;
         INSERT INTO develop_step(file, copy, seq, time, kind, patch) SELECT file, copy, 1, 2, 'slider', '{{}}' FROM develop_state WHERE file % 4 = 0;
         INSERT INTO develop_cursor(file, copy, seq) SELECT file, copy, 0 FROM develop_step WHERE seq = 1 AND file % 8 = 0;
         INSERT INTO excluded_path(root, rel, time) VALUES(1, 'f9/x.jpg', 1);
         INSERT INTO import_origin(volume, rel, size, mtime, file) SELECT 'card', 'DCIM/' || name, size, mtime, id FROM file WHERE id % 3 = 1;
         INSERT INTO moved_files(file, job, old_path, moved_at) SELECT id, 'j', '/old/' || name, 1 FROM file WHERE id % 500 = 0;
         INSERT INTO folder_scan(root, rel, mtime_ns, entries) SELECT root, path, 1, 500 FROM folder;
         INSERT INTO stack(id, kind, origin, cover, created, day) SELECT id / 50, 'series', 'auto', id * 10, 1, '2024-05-01' FROM file WHERE id % 50 = 0;
         INSERT INTO stack_image(image, stack, position) SELECT 10 * f.id, s.id, f.id - 50 * s.id FROM file f JOIN stack s ON f.id BETWEEN 50 * s.id AND 50 * s.id + 4;
         INSERT INTO stack_never(a, b) SELECT id, id + 10 FROM image WHERE id % 1000 = 0 AND id + 10 IN (SELECT id FROM image);
         INSERT INTO stack_day_state(day, fingerprint, algo) VALUES('2024-05-01', 1, 1);
         INSERT INTO exported_file(file, image, created) SELECT id, 10 * (id - 1), 1 FROM file WHERE id % 997 = 0;
         INSERT INTO export_link(path, image, created) VALUES('/photos/f1/export.jpg', 20, 1);
         INSERT INTO pair_shown(image, time) SELECT id, 1 FROM image WHERE id % 900 = 0;
         INSERT INTO mask_raster(id, width, height, format, data, created, last_used) VALUES('sha256:1', 2, 2, 'u8-zstd', x'00', 1, 1);
         INSERT INTO removed_lr_file(lr_id, path, time) VALUES(999999, '/lr/x.CR3', 1);
         COMMIT;"
    ))
    .unwrap();
    // a merged photo that had higher ids than any photo now (removed later): its ids must never come back
    c.execute_batch(&format!(
        "INSERT INTO info(name, value) VALUES('merge_last_file_id', '{}'), ('merge_last_image_id', '{}');
         INSERT INTO merge(file, kind, sources, settings, algo, state, created) VALUES(5, 'hdr', '[]', '{{}}', 1, 'virtual', 1);",
        n + 40,
        10 * n + 400
    ))
    .unwrap();
}

/// Every row of every table (not the search index), as one hash per table: contents before = after.
fn contents(c: &Connection) -> Vec<(String, i64, u64)> {
    let tables: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'search_%' AND name != 'info' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .flatten()
        .collect();
    tables
        .into_iter()
        .map(|t| {
            let n: usize = c.prepare(&format!("SELECT * FROM \"{t}\" LIMIT 0")).unwrap().column_count();
            let order: Vec<String> = (1..=n).map(|i| i.to_string()).collect();
            let mut st = c.prepare(&format!("SELECT * FROM \"{t}\" ORDER BY {}", order.join(","))).unwrap();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            let mut rows = 0i64;
            let mut q = st.query([]).unwrap();
            while let Some(r) = q.next().unwrap() {
                rows += 1;
                for i in 0..n {
                    format!("{:?}", r.get::<_, rusqlite::types::Value>(i).unwrap()).hash(&mut h);
                }
            }
            (t, rows, h.finish())
        })
        .collect()
}

fn table_sql(c: &Connection, t: &str) -> String {
    c.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1", [t], |r| r.get(0)).unwrap()
}

fn migrate_and_check(n: i64) -> (PathBuf, u128) {
    let dir = tmp_dir(&format!("schema23-{n}"));
    let p = dir.join("library.sqlite");
    let (before, shape_before) = {
        let c = schema_22(&p);
        fill(&c, n);
        assert_eq!(one(&c, "SELECT count(*) FROM pragma_foreign_key_check"), 0);
        (contents(&c), super::migration_guard_tests::shape(&c))
    };
    assert_eq!(migration_needed(&p), Some(22), "schema 22 opens with the migration window");
    let t = std::time::Instant::now();
    let db = Db::open(&p).unwrap();
    let ms = t.elapsed().as_millis();
    let c = &db.conn;
    assert_eq!(one(c, "PRAGMA user_version"), i64::from(crate::db::VERSION));
    assert_eq!(one(c, "SELECT CAST(value AS INTEGER) FROM info WHERE name = 'schema_compatible'"), 23, "older versions must not open it (they would reuse ids)");
    for t in ["file", "image"] {
        assert!(table_sql(c, t).contains("AUTOINCREMENT"), "{t}: {}", table_sql(c, t));
        assert_eq!(one(c, &format!("SELECT count(*) FROM sqlite_sequence WHERE name = '{t}'")), 1);
    }
    // the highest ids ever given: above every row and every merged photo
    assert_eq!(one(c, "SELECT seq FROM sqlite_sequence WHERE name = 'file'"), n + 40);
    assert_eq!(one(c, "SELECT seq FROM sqlite_sequence WHERE name = 'image'"), 10 * n + 400);
    assert_eq!(contents(c), before, "every row of every table unchanged, same ids");
    assert_eq!(super::migration_guard_tests::shape(c), shape_before, "same columns, keys, foreign keys and indexes");
    assert_eq!(super::migration_guard_tests::shape(c), super::migration_guard_tests::shape(&Db::open(&dir.join("new.sqlite")).unwrap().conn), "same schema as a new library");
    assert_eq!(c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    assert_eq!(one(c, "SELECT count(*) FROM pragma_foreign_key_check"), 0);
    assert_eq!(one(c, "PRAGMA foreign_keys"), 1, "foreign keys on again");
    // the backup is the untouched schema-22 library
    let backup = Connection::open_with_flags(migration_backup_path(&p), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(one(&backup, "PRAGMA user_version"), 22);
    assert!(!table_sql(&backup, "file").contains("AUTOINCREMENT"));
    assert_eq!(contents(&backup), before);
    // cascades still work through the rebuilt tables
    let gone = 10;
    db.conn.execute("DELETE FROM file WHERE id = ?1", [gone]).unwrap();
    assert_eq!(one(c, "SELECT count(*) FROM image WHERE file = 10"), 0);
    assert_eq!(one(c, "SELECT count(*) FROM image_keyword WHERE image IN (100, 101)"), 0);
    assert_eq!(one(c, "SELECT count(*) FROM develop_state WHERE file = 10"), 0);
    // opening again: nothing to do
    drop(db);
    assert_eq!(migration_needed(&p), None);
    let db = Db::open(&p).unwrap();
    assert_eq!(one(&db.conn, "PRAGMA user_version"), i64::from(crate::db::VERSION));
    eprintln!("schema 22 → 23 with {n} photos: {ms} ms including backup ({} rows in image_keyword)", one(&db.conn, "SELECT count(*) FROM image_keyword"));
    drop(db);
    (dir, ms)
}

#[test]
fn schema_22_library_gets_ids_that_are_never_given_twice() {
    let _serial = migration_test_serial();
    let (dir, _) = migrate_and_check(1_200);
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    let c = &db.conn;
    // the newest photo is removed, a new one comes: it never takes the removed one's ids (nor a merged photo's)
    let (top_file, top_image) = (one(c, "SELECT max(id) FROM file"), one(c, "SELECT max(id) FROM image"));
    c.execute("DELETE FROM file WHERE id = ?1", [top_file]).unwrap();
    c.execute("INSERT INTO file(folder, name, format) VALUES(1, 'new.jpg', 'JPG')", []).unwrap();
    let file = c.last_insert_rowid();
    c.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
    let image = c.last_insert_rowid();
    assert_eq!((file, image), (1_200 + 41, 12_000 + 401), "above everything ever given (removed photo {top_file}/{top_image}, merged photo 1240/12400)");
    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}

/// The big synthetic library: 60 000 photos with rows in every dependent table. Prints the time of the migration.
#[test]
fn schema_22_library_of_60000_photos() {
    let _serial = migration_test_serial();
    let (dir, ms) = migrate_and_check(60_000);
    eprintln!("MIGRATION 60000: {ms} ms");
    let _ = std::fs::remove_dir_all(dir);
}

/// A failing step leaves the schema-22 library exactly as it was; the next open migrates.
#[test]
fn interrupted_id_migration_leaves_the_old_library() {
    let _serial = migration_test_serial();
    let dir = tmp_dir("schema23-fail");
    let p = dir.join("library.sqlite");
    let before = {
        let c = schema_22(&p);
        fill(&c, 600);
        contents(&c)
    };
    let sql_before: Vec<String> = Connection::open(&p).unwrap().prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
    FAIL_ID_MIGRATION.with(|f| f.set(true));
    let e = Db::open(&p).err().expect("the interrupted migration must fail");
    FAIL_ID_MIGRATION.with(|f| f.set(false));
    assert!(e.to_string().contains("nichts verändert"), "{e}");
    {
        let c = Connection::open(&p).unwrap();
        assert_eq!(one(&c, "PRAGMA user_version"), 22);
        let now: Vec<String> = c.prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(now, sql_before, "schema unchanged");
        assert_eq!(contents(&c), before);
        assert_eq!(one(&c, "SELECT count(*) FROM info WHERE name = 'merge_last_file_id' AND value = '640'"), 1);
    }
    let db = Db::open(&p).unwrap();
    assert_eq!(one(&db.conn, "PRAGMA user_version"), i64::from(crate::db::VERSION));
    assert_eq!(contents(&db.conn), before);
    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}

/// Schema 21 (graineo 1.8.x) goes through the folder model and the id step in one open.
#[test]
fn schema_21_library_reaches_23() {
    let _serial = migration_test_serial();
    let dir = tmp_dir("schema21-23");
    let p = dir.join("library.sqlite");
    let before = {
        let c = schema_22(&p);
        fill(&c, 300);
        c.execute_batch("DROP TABLE import_origin; PRAGMA user_version = 21;").unwrap();
        contents(&c)
    };
    let db = Db::open(&p).unwrap();
    assert_eq!(one(&db.conn, "PRAGMA user_version"), i64::from(crate::db::VERSION));
    assert!(table_sql(&db.conn, "image").contains("AUTOINCREMENT"));
    let after: Vec<_> = contents(&db.conn).into_iter().filter(|(t, ..)| t != "import_origin").collect();
    assert_eq!(after, before);
    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}

/// D5 (review 1.9.0): a development tool (any process that is not the app) never migrates the real library; the file
/// stays as it was. Another library is migrated as before.
#[test]
fn tools_never_migrate_the_real_library() {
    let _serial = migration_test_serial();
    let dir = tmp_dir("real-library");
    let real = dir.join("library.sqlite");
    {
        let c = schema_22(&real);
        fill(&c, 20);
        // as every library graineo wrote
        c.pragma_update(None, "journal_mode", "WAL").unwrap();
    }
    let before = std::fs::read(&real).unwrap();
    crate::tool_guard::set_test_real_library(Some(real.clone()));
    let r = Db::open(&real);
    crate::tool_guard::set_test_real_library(None);
    let e = r.err().expect("the real library must not be migrated by a tool").to_string();
    assert!(e.contains("only the graineo app migrates"), "{e}");
    let c = Connection::open(&real).unwrap();
    assert_eq!(one(&c, "PRAGMA user_version"), 22);
    drop(c);
    assert_eq!(std::fs::read(&real).unwrap(), before, "unchanged");
    assert!(!dir.join("backups").exists(), "not even a backup was written");
    // the same library elsewhere is migrated
    let other = dir.join("other.sqlite");
    std::fs::copy(&real, &other).unwrap();
    let db = Db::open(&other).unwrap();
    assert_eq!(one(&db.conn, "PRAGMA user_version"), VERSION as i64);
    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}

/// D2 (review 1.9.0): after a failed migration the library is worked on with the older version; the next attempt
/// backs up that newer state (the older backup is kept under its time, never overwritten). A repeated attempt without
/// changes in between keeps the backup as it is. D6: no side file of the backup is left behind.
#[test]
fn backup_before_migration_is_renewed_after_changes() {
    let _serial = migration_test_serial();
    let dir = tmp_dir("schema23-renew");
    let p = dir.join("library.sqlite");
    {
        let c = schema_22(&p);
        fill(&c, 100);
        c.pragma_update(None, "journal_mode", "WAL").unwrap();
    }
    let backup = migration_backup_path(&p);
    let stars_in = |f: &Path| one(&Connection::open_with_flags(f, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap(), "SELECT count(*) FROM image WHERE stars = 5");
    let fail_once = || {
        FAIL_ID_MIGRATION.with(|f| f.set(true));
        let r = Db::open(&p);
        FAIL_ID_MIGRATION.with(|f| f.set(false));
        assert!(r.is_err());
    };
    fail_once();
    let first = std::fs::read(&backup).unwrap();
    // a second failed attempt right away: nothing changed, the backup stays
    fail_once();
    assert_eq!(std::fs::read(&backup).unwrap(), first, "unchanged library: same backup");
    // worked on with the older version (as 1.8 would): every photo gets five stars
    std::thread::sleep(std::time::Duration::from_millis(20));
    Connection::open(&p).unwrap().execute("UPDATE image SET stars = 5", []).unwrap();
    let all = one(&Connection::open(&p).unwrap(), "SELECT count(*) FROM image");
    assert!(stars_in(&backup) < all);
    let db = Db::open(&p).unwrap();
    assert_eq!(one(&db.conn, "PRAGMA user_version"), VERSION as i64);
    drop(db);
    assert_eq!(stars_in(&backup), all, "the backup holds the state right before the migration");
    let names: Vec<String> = std::fs::read_dir(dir.join("backups")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let kept: Vec<&String> = names.iter().filter(|n| n.starts_with(&format!("library-before-schema-{VERSION}-")) && n.ends_with(".sqlite")).collect();
    assert_eq!(kept.len(), 1, "the older backup is kept under its time: {names:?}");
    assert_eq!(std::fs::read(dir.join("backups").join(kept[0])).unwrap(), first);
    assert!(names.iter().all(|n| !n.starts_with('.')), "no side file left: {names:?}");
    let _ = std::fs::remove_dir_all(dir);
}
