//! Who gives way at the library's write lock (`library::conn`): the background never keeps the user or a job waiting,
//! however slow its statement is, stops at once when the user pauses it, gets its work done all the same, and leaves
//! nothing half written.
//!
//! The classes are shared by the whole process: the tests run one after the other.

mod slow_disk;

use library::conn::{as_user, Class};
use library::db::Db;
use library::upkeep;
use slow_disk::{slow_reads, LockProbe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    slow_disk::install();
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// A library of `photos` photos; removed at the end.
struct Lib(PathBuf);

impl Lib {
    fn new(name: &str, photos: i64) -> Lib {
        let p = std::env::temp_dir().join(format!("graineo-classes-{name}-{}.sqlite", std::process::id()));
        let l = Lib(p);
        l.remove();
        let db = l.open(Class::User);
        db.conn
            .execute_batch(&format!(
                "BEGIN;
                 INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/none/', 'none', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < {photos})
                 INSERT INTO file(id, folder, name, format, status, camera) SELECT i, 1, 'photo' || i || '.jpg', 'JPEG', 0, 'Camera ' || (i % 7) FROM n;
                 INSERT INTO image(id, file) SELECT id, id FROM file;
                 COMMIT;
                 PRAGMA wal_checkpoint(TRUNCATE);"
            ))
            .unwrap();
        l
    }

    fn open(&self, class: Class) -> Db {
        Db::open_as(&self.0, class).unwrap()
    }

    fn remove(&self) {
        for x in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{x}", self.0.display()));
        }
    }
}

impl Drop for Lib {
    fn drop(&mut self) {
        self.remove();
    }
}

/// One statement that looks at every pair of photos (minutes) and writes before and while it does.
const ENDLESS: &str = "UPDATE file SET lens = (SELECT count(*) FROM file a WHERE a.camera > file.camera AND length(a.name) > length(file.name) + 100)";
/// One pass over the whole table.
const WHOLE_TABLE: &str = "UPDATE file SET lens = 'x' WHERE lower(camera) || name = 'nothing'";

/// Waits (median, longest) of `n` writes of `class`, one every 20 ms.
fn waits(p: &Path, class: Class, n: usize) -> (Duration, Duration) {
    let p = p.to_path_buf();
    std::thread::spawn(move || {
        let db = Db::open_as(&p, class).unwrap();
        let mut v: Vec<Duration> = (0..n)
            .map(|i| {
                let t = Instant::now();
                db.set_info("test", &i.to_string()).unwrap();
                let w = t.elapsed();
                std::thread::sleep(Duration::from_millis(20));
                w
            })
            .collect();
        v.sort();
        (v[n / 2], v[n - 1])
    })
    .join()
    .unwrap()
}

/// `work` again and again on a background thread until dropped.
struct Busy {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Busy {
    fn start(p: &Path, read_delay: Duration, work: impl Fn(&Db, &AtomicBool) + Send + 'static) -> Busy {
        let (stop, p) = (Arc::new(AtomicBool::new(false)), p.to_path_buf());
        let s = stop.clone();
        let thread = std::thread::spawn(move || {
            let _piece = library::upkeep::wait_for(library::upkeep::Chore::Care, &|| false).unwrap();
            let db = Db::open_as(&p, Class::Background).unwrap();
            slow_reads(read_delay);
            while !s.load(Ordering::Relaxed) {
                work(&db, &s);
            }
        });
        std::thread::sleep(Duration::from_millis(100));
        Busy { stop, thread: Some(thread) }
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A statement that would hold the lock for minutes, ended by the flag of the test (a block sees `stop` when it starts
/// over).
fn endless(db: &Db, stop: &AtomicBool) {
    let _ = db.write_block(|c, _| -> Result<(), String> {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        c.execute(ENDLESS, []).map(|_| ()).map_err(|e| e.to_string())
    });
}

/// A write someone forgot to put into a block fails in the background, loudly, and holds no lock.
#[test]
fn a_forgotten_write_of_the_background_fails() {
    let _one = alone();
    let l = Lib::new("forgotten", 10);
    let _piece = library::upkeep::wait_for(library::upkeep::Chore::Care, &|| false).unwrap();
    let db = l.open(Class::Background);
    let raw: &rusqlite::Connection = &db.conn;
    let e = raw.execute("UPDATE file SET lens = 'x'", []).unwrap_err().to_string();
    assert!(e.contains("readonly"), "{e}");
    raw.execute_batch("BEGIN IMMEDIATE; UPDATE file SET lens = 'x'; COMMIT;").unwrap_err();
    let _ = raw.execute_batch("ROLLBACK");
    assert!(db.conn.unchecked_transaction().is_err());
    assert!(db.begin_write().is_err());
    let lenses = || -> i64 { db.conn.query_row("SELECT count(*) FROM file WHERE lens = 'x'", [], |r| r.get(0)).unwrap() };
    assert_eq!(lenses(), 0);
    // a single statement of the library's own connection is a block by itself; a block may write
    assert_eq!(db.conn.execute("UPDATE file SET lens = 'x' WHERE id = 1", []).unwrap(), 1);
    db.write_block(|c, _| c.execute("UPDATE file SET lens = 'x' WHERE id = 2", [])).unwrap();
    assert_eq!(lenses(), 2);
    raw.execute("UPDATE file SET lens = 'x'", []).unwrap_err();
    // a thread that says nothing is background
    let p = l.0.clone();
    std::thread::spawn(move || {
        assert_eq!(Db::open(&p).unwrap().conn.class(), Class::Background);
        let _user = as_user();
        assert_eq!(Db::open(&p).unwrap().conn.class(), Class::User);
    })
    .join()
    .unwrap();
}

/// 60 000 photos, the background in a statement over the whole table: how long the user and an export wait, up to
/// 1.12.0 (a plain transaction) and now, on a normal and on a slow disk.
#[test]
fn a_slow_statement_of_the_background_keeps_nobody_waiting() {
    let _one = alone();
    let l = Lib::new("slow", 60_000);
    for delay in [Duration::ZERO, Duration::from_millis(1)] {
        let old = {
            let p = l.0.clone();
            let _busy = Busy::start(&l.0, delay, move |_, _| {
                let c = rusqlite::Connection::open(&p).unwrap();
                c.busy_timeout(Duration::from_secs(60)).unwrap();
                let tx = c.unchecked_transaction().unwrap();
                tx.execute("UPDATE file SET lens = 'y' WHERE id = 1", []).unwrap();
                tx.execute(WHOLE_TABLE, []).unwrap();
                tx.commit().unwrap();
            });
            waits(&l.0, Class::User, 10)
        };
        for class in [Class::User, Class::Job] {
            let _busy = Busy::start(&l.0, delay, |db, _| {
                db.write_block(|c, _| -> rusqlite::Result<usize> {
                    c.execute("UPDATE file SET lens = 'y' WHERE id = 1", [])?;
                    c.execute(WHOLE_TABLE, [])
                })
                .unwrap();
            });
            let new = waits(&l.0, class, 50);
            eprintln!("read delay {delay:?}, {class:?}: median and longest wait up to 1.12.0 {old:?}, now {new:?}");
            assert!(new.1 < Duration::from_millis(400), "{class:?} waited {new:?}");
        }
    }
    // a statement of minutes: broken off
    let busy = Busy::start(&l.0, Duration::ZERO, endless);
    let new = waits(&l.0, Class::User, 5);
    end_endless(busy);
    eprintln!("statement of minutes: median and longest wait {new:?}");
    assert!(new.1 < Duration::from_millis(400), "{new:?}");
}

/// The user's pause frees the lock in the middle of a statement, also on a slow disk, and nothing is written until
/// "Fortsetzen"; then the work goes on by itself.
#[test]
fn a_pause_frees_the_lock_in_the_middle_of_a_statement() {
    let _one = alone();
    let l = Lib::new("pause", 60_000);
    for delay in [Duration::ZERO, Duration::from_millis(5)] {
        let busy = Busy::start(&l.0, delay, endless);
        let c = rusqlite::Connection::open(&l.0).unwrap();
        c.busy_timeout(Duration::ZERO).unwrap();
        let free = || c.execute_batch("BEGIN IMMEDIATE; ROLLBACK;").is_ok();
        assert!(!free(), "the statement holds the lock");
        let t = Instant::now();
        upkeep::set_paused(true);
        while !free() && t.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let took = t.elapsed();
        eprintln!("read delay {delay:?}: lock free {took:?} after the pause");
        let probe = LockProbe::start(&l.0);
        std::thread::sleep(Duration::from_millis(500));
        let held = probe.longest();
        upkeep::set_paused(false);
        std::thread::sleep(Duration::from_millis(500));
        let again = !free();
        end_endless(busy);
        assert!(took < Duration::from_secs(1), "{took:?}");
        assert_eq!(held, Duration::ZERO, "no writing during the pause");
        assert!(again, "the work goes on after the pause");
    }
}

/// Ends the endless statement: the flag first, then somebody who waits breaks it off.
fn end_endless(b: Busy) {
    b.stop.store(true, Ordering::Relaxed);
    upkeep::set_paused(true);
    std::thread::sleep(Duration::from_millis(100));
    upkeep::set_paused(false);
}

/// Somebody writes all the time: the background is interrupted again and again and still gets through, in one block
/// that cannot be divided and in blocks that can.
#[test]
fn the_background_gets_there_although_somebody_writes_all_the_time() {
    let _one = alone();
    let l = Lib::new("progress", 60_000);
    let stop = Arc::new(AtomicBool::new(false));
    let writers: Vec<_> = [Class::User, Class::Job]
        .into_iter()
        .map(|class| {
            let (p, s) = (l.0.clone(), stop.clone());
            std::thread::spawn(move || {
                let db = Db::open_as(&p, class).unwrap();
                while !s.load(Ordering::Relaxed) {
                    db.set_info("test", "1").unwrap();
                    std::thread::sleep(Duration::from_millis(3));
                }
            })
        })
        .collect();
    let p = l.0.clone();
    let took = std::thread::spawn(move || {
        let _piece = library::upkeep::wait_for(library::upkeep::Chore::Care, &|| false).unwrap();
        let db = Db::open_as(&p, Class::Background).unwrap();
        let t = Instant::now();
        db.write_block(|c, _| c.execute("UPDATE file SET lens = lower(camera) || name", [])).unwrap();
        let whole = t.elapsed();
        let mut at = 0i64;
        while at < 20_000 {
            at += db
                .write_block(|c, timer| -> rusqlite::Result<i64> {
                    let mut n = 0;
                    while at + n < 20_000 && !(n > 0 && timer.expired()) {
                        n += 1;
                        c.execute("UPDATE file SET lens = 'done' WHERE id = ?1", [at + n])?;
                    }
                    Ok(n)
                })
                .unwrap();
        }
        (whole, t.elapsed() - whole)
    })
    .join()
    .unwrap();
    stop.store(true, Ordering::Relaxed);
    for w in writers {
        w.join().unwrap();
    }
    eprintln!("while two others write every 3 ms: one block over 60 000 rows {:?}, 20 000 rows in blocks {:?}", took.0, took.1);
    let c = rusqlite::Connection::open(&l.0).unwrap();
    let count = |sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT count(*) FROM file WHERE lens = 'done'"), 20_000);
    assert_eq!(count("SELECT count(*) FROM file WHERE lens IS NULL"), 0);
}

/// An interrupted block leaves nothing behind, also when its code swallows the error and writes on, also through the
/// library's own connection.
#[test]
fn an_interrupted_block_leaves_nothing_behind() {
    let _one = alone();
    let l = Lib::new("half", 5_000);
    let _piece = library::upkeep::wait_for(library::upkeep::Chore::Care, &|| false).unwrap();
    let db = l.open(Class::Background);
    let runs = AtomicUsize::new(0);
    let p = l.0.clone();
    let user = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        let db = Db::open_as(&p, Class::User).unwrap();
        db.set_info("user", "1").unwrap();
        // what the others see now: nothing of the interrupted block
        db.conn.query_row("SELECT (SELECT count(*) FROM file WHERE lens IS NOT NULL) + (SELECT count(*) FROM info WHERE name = 'swallowed')", [], |r| r.get::<_, i64>(0)).unwrap()
    });
    db.write_block(|c, _| -> Result<(), String> {
        let first = runs.fetch_add(1, Ordering::Relaxed) == 0;
        c.execute("UPDATE file SET lens = 'x' WHERE id = 7", []).map_err(|e| e.to_string())?;
        if first {
            assert!(c.execute(ENDLESS, []).is_err(), "interrupted");
            // SQLite has ended the transaction: neither of these may be written on its own
            let _ = c.execute("INSERT OR REPLACE INTO info(name, value) VALUES('swallowed', '1')", []);
            let _ = db.conn.execute("INSERT OR REPLACE INTO info(name, value) VALUES('swallowed', '1')", []);
            let _ = db.write_block(|c, _| c.execute("INSERT OR REPLACE INTO info(name, value) VALUES('swallowed', '1')", []));
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(user.join().unwrap(), 0);
    assert!(runs.load(Ordering::Relaxed) >= 2);
    assert_eq!(db.info("swallowed"), None);
    let n: i64 = db.conn.query_row("SELECT count(*) FROM file WHERE lens = 'x'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
}
