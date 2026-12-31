//! The series detection works on the days that changed, not on the library: a few new photos among many cost little,
//! and the result is the one of a complete run.

mod slow_disk;

use library::db::Db;
use library::series::{self, Stats};
use library::series_days::{self, Open};
use slow_disk::take_reads;

const DAYS: i64 = 4_100;
const PER_DAY: i64 = 16;

fn path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("graineo-series-days-{}-{name}.sqlite", std::process::id()))
}

/// `PER_DAY` photos on each day: bursts of four, complete (shooting data, signature).
fn library(name: &str, days: i64) -> std::path::PathBuf {
    let p = path(name);
    let _ = std::fs::remove_file(&p);
    let db = Db::open(&p).unwrap();
    db.conn
        .execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/none/', 'none', 'own'); INSERT INTO folder(id, root, path) VALUES(1, 1, '');")
        .unwrap();
    db.write_block(|c, _| add(c, 1, days * PER_DAY, 0, days)).unwrap();
    p
}

/// `n` photos from id `from` on, spread over `days` days from day `first` on.
fn add(c: &rusqlite::Connection, from: i64, n: i64, first: i64, days: i64) -> rusqlite::Result<()> {
    let list = format!("WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i < {n} - 1)");
    c.execute_batch(&format!(
        "{list} INSERT INTO file(id, folder, name, format, camera, capture_time, exif)
           SELECT {from} + i, 1, 'IMG_' || ({from} + i) || '.JPG', 'JPG', 'Cam',
                  strftime('%Y-%m-%dT%H:%M:%S', '2010-01-01', '+' || ({first} + i % {days}) || ' days', '+' || (36000 + (i / {days}) / 4 * 1800 + (i / {days}) % 4 + ({from} > 1) * 7200) || ' seconds'), 1 FROM n;
         INSERT INTO image(id, file) SELECT id, id FROM file WHERE id >= {from};
         INSERT INTO image_quality(file, version, signature, computed) SELECT id, 1, zeroblob(200), 0 FROM file WHERE id >= {from};"
    ))
}

fn group(db: &Db, open: &Open) -> Stats {
    series::regroup_days(db, open, false, &|| false, &|_, _| {}, true).unwrap()
}

fn all() -> Open {
    Open { all: true, stacks: true, ..Open::default() }
}

fn stacks(db: &Db) -> Vec<Vec<i64>> {
    let mut v: Vec<Vec<i64>> = series::load(&db.conn).unwrap().into_iter().map(|s| s.images).collect();
    v.sort();
    v
}

fn remove(p: &std::path::Path) {
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{end}", p.display()));
    }
}

#[test]
fn a_few_new_photos_group_their_days_only() {
    slow_disk::install();
    let p = library("many", DAYS);
    let db = Db::open(&p).unwrap();
    let first = series_days::open(&db.conn).unwrap();
    assert!(first.all, "a new library is looked at once as a whole");
    assert_eq!(group(&db, &first).regrouped_days, DAYS as usize);
    assert!(series_days::open(&db.conn).unwrap().is_empty());
    drop(db);

    // 141 photos arrive on two days
    let db = Db::open(&p).unwrap();
    db.write_block(|c, _| add(c, 1_000_000, 141, 2_000, 2)).unwrap();
    drop(db);
    let db = Db::open(&p).unwrap();
    let open = series_days::open(&db.conn).unwrap();
    assert_eq!((open.all, open.days.len()), (false, 2));
    take_reads();
    let t = std::time::Instant::now();
    let few = group(&db, &open);
    let (few_ms, few_reads) = (t.elapsed(), take_reads());
    assert_eq!((few.days, few.regrouped_days, few.waiting_days), (2, 2, 0), "only these days are read and grouped");
    assert!(series_days::open(&db.conn).unwrap().is_empty());
    let by_days = stacks(&db);

    // a complete look finds nothing left to do, and grouping everything anew gives the same
    drop(db);
    let db = Db::open(&p).unwrap();
    take_reads();
    let t = std::time::Instant::now();
    assert_eq!(group(&db, &all()).regrouped_days, 0);
    eprintln!("{} photos: 2 changed days {few_ms:?}, {few_reads} pages read; every day {:?}, {} pages", DAYS * PER_DAY + 141, t.elapsed(), take_reads());
    series::regroup(&db, true, &|| false).unwrap();
    assert_eq!(stacks(&db), by_days);

    // nothing changed: no photo is read
    take_reads();
    let s = series::regroup(&db, false, &|| false).unwrap();
    assert_eq!((s.days, s.regrouped_days), (0, 0));
    drop(db);
    remove(&p);
}

/// Every way a photo changes for the grouping marks its day, whoever writes; what does not matter for it does not.
#[test]
fn changes_mark_their_days() {
    let p = library("marks", 6);
    let db = Db::open(&p).unwrap();
    group(&db, &series_days::open(&db.conn).unwrap());
    let marked = |sql: &str| -> Vec<String> {
        db.conn.execute_batch(sql).unwrap();
        let open = series_days::open(&db.conn).unwrap();
        group(&db, &open);
        assert!(series_days::open(&db.conn).unwrap().is_empty(), "{sql}: done after one pass");
        // whatever was marked: the same as a complete run
        let v = stacks(&db);
        series::regroup(&db, true, &|| false).unwrap();
        assert_eq!(stacks(&db), v, "{sql}");
        open.days
    };
    let none: [&str; 0] = [];
    assert_eq!(marked("UPDATE file SET size = 5, lens = 'x', sha256 = 'y'; UPDATE image SET stars = 3"), none);
    assert_eq!(marked("UPDATE file SET status = 2; UPDATE file SET status = 0"), none, "a volume comes and goes");
    assert_eq!(marked("UPDATE file SET capture_time = '2010-01-04T10:00:01' WHERE id = 1"), ["2010-01-01", "2010-01-04"], "both days");
    assert_eq!(marked("UPDATE file SET camera = 'Other' WHERE id = 2"), ["2010-01-02"]);
    assert_eq!(marked("UPDATE file SET mtime = 6 WHERE id = 1"), ["2010-01-04"], "decides which of two photos of the same second is the newer one");
    assert_eq!(marked("UPDATE file SET status = 4 WHERE id = 3"), ["2010-01-03"]);
    assert_eq!(marked("DELETE FROM file WHERE id = 5"), ["2010-01-05"]);
    assert_eq!(marked("DELETE FROM file WHERE capture_time LIKE '2010-01-06%'"), ["2010-01-06"], "a day without photos");
    // the user's own stacks
    series::take_out(&db, 14).unwrap();
    assert_eq!(series_days::open(&db.conn).unwrap().days, ["2010-01-02"]);
    drop(db);
    remove(&p);
}

/// A day whose photos lack something waits; given up it is grouped, and again when the missing part comes.
#[test]
fn an_incomplete_day_is_looked_at_again() {
    let p = library("incomplete", 3);
    let db = Db::open(&p).unwrap();
    db.conn.execute("UPDATE image_quality SET signature = NULL WHERE file = 2", []).unwrap();
    let s = group(&db, &series_days::open(&db.conn).unwrap());
    assert_eq!((s.regrouped_days, s.waiting_days), (2, 1));
    let left = series_days::open(&db.conn).unwrap();
    assert_eq!((left.all, left.days.as_slice()), (false, &["2010-01-02".to_string()][..]), "only the waiting day is left");
    assert_eq!(series::files_without_signature(&db, &left).iter().map(|t| t.file).collect::<Vec<_>>(), [2]);
    let given_up = |open: &Open| series::regroup_days(&db, open, false, &|| false, &|_, _| {}, false).unwrap();
    assert_eq!(given_up(&left).regrouped_days, 1);
    let left = series_days::open(&db.conn).unwrap();
    assert_eq!(left.days, ["2010-01-02"]);
    assert_eq!((given_up(&left).regrouped_days, group(&db, &left).waiting_days), (0, 0), "nothing new: neither grouped nor waited for");
    series::save_signature(&db, 2, &[0u8; 200]).unwrap();
    assert_eq!(group(&db, &series_days::open(&db.conn).unwrap()).regrouped_days, 1);
    assert!(series_days::open(&db.conn).unwrap().is_empty());
    drop(db);
    remove(&p);
}
