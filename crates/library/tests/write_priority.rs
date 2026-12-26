//! A write of the user gets in between the blocks of background jobs (`library::write_priority`, `library::conn`).
//! The tests share one global counter of announced user writes, so they run one after the other.

use library::db::Db;
use library::conn::as_user;
use library::write_priority as wp;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn library_file(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("graineo-wp-{name}-{}-{}.sqlite", std::process::id(), Instant::now().elapsed().as_nanos() ^ rand_tag()));
    drop(Db::open(&p).unwrap());
    p
}

fn rand_tag() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
}

fn remove(p: &std::path::Path) {
    for x in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{x}", p.display()));
    }
}

/// Two background threads write blocks of about 50 ms one after the other; the user's write (announced, on a thread
/// with the quick wait) never waits long, and the background keeps going.
#[test]
fn a_user_write_gets_in_between_background_blocks() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (longest, blocks) = background_against_user();
    assert!(longest < Duration::from_millis(300), "a write waited {longest:?}");
    assert!(blocks > 20, "the background made {blocks} blocks only");
}

fn background_against_user() -> (Duration, usize) {
    let p = library_file("user");
    let stop = Arc::new(AtomicBool::new(false));
    let blocks = Arc::new(AtomicUsize::new(0));
    let jobs: Vec<_> = (0..2)
        .map(|_| {
            let (q, s, n) = (p.clone(), stop.clone(), blocks.clone());
            std::thread::spawn(move || {
                let _piece = library::upkeep::wait_for(library::upkeep::Chore::Care, &|| false).unwrap();
                let db = Db::open(&q).unwrap();
                while !s.load(Ordering::Relaxed) {
                    db.write_block(|tx, _| -> Result<(), String> {
                        let t = Instant::now();
                        while t.elapsed() < Duration::from_millis(50) {
                            tx.execute("INSERT OR REPLACE INTO info(name, value) VALUES('block', '1')", []).map_err(|e| e.to_string())?;
                        }
                        Ok(())
                    })
                    .unwrap();
                    n.fetch_add(1, Ordering::Relaxed);
                }
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(200));
    let q = p.clone();
    let longest = std::thread::spawn(move || {
        let _user = as_user();
        let db = Db::open(&q).unwrap();
        let mut longest = Duration::ZERO;
        for i in 0..50 {
            let t = Instant::now();
            let announced = wp::user_write();
            db.set_info("user", &i.to_string()).unwrap();
            longest = longest.max(t.elapsed());
            drop(announced);
            std::thread::sleep(Duration::from_millis(40));
        }
        longest
    })
    .join()
    .unwrap();
    let before_stop = blocks.load(Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);
    for j in jobs {
        j.join().unwrap();
    }
    remove(&p);
    (longest, before_stop)
}

/// The thread of the user's writes does not wait for itself (a job of the writer thread that calls code written for
/// the background, such as the search index).
#[test]
fn the_writer_thread_does_not_give_way_to_itself() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let p = library_file("self");
    let q = p.clone();
    let took = std::thread::spawn(move || {
        let _user = as_user();
        let db = Db::open(&q).unwrap();
        let _announced = wp::user_write();
        let t = Instant::now();
        db.write_block(|_, _| Ok::<(), String>(())).unwrap();
        t.elapsed()
    })
    .join()
    .unwrap();
    remove(&p);
    assert!(took < Duration::from_millis(200), "waited {took:?}");
}

/// A user write that stays announced for long does not hold the background back for ever.
#[test]
fn a_long_announcement_does_not_starve_the_background() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let guard = wp::user_write();
    let t = Instant::now();
    let waited = std::thread::spawn(move || {
        wp::yield_to_user(Duration::from_millis(400));
        t.elapsed()
    })
    .join()
    .unwrap();
    assert!(waited >= Duration::from_millis(350) && waited < Duration::from_millis(1500), "{waited:?}");
    // the guard held for 5 s in all: the background goes on after the cap and is released when it ends
    let t = Instant::now();
    let h = std::thread::spawn(|| {
        let t = Instant::now();
        wp::yield_to_user(Duration::from_secs(10));
        t.elapsed()
    });
    std::thread::sleep(Duration::from_millis(300));
    drop(guard);
    let released = h.join().unwrap();
    assert!(released < Duration::from_secs(2), "{released:?} (total {:?})", t.elapsed());
    assert!(!wp::user_waiting());
}

/// The block timer ends blocks of the background by time; the user's own blocks have no limit.
#[test]
fn block_timer_by_time() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let p = library_file("timer");
    for (class, ends) in [(library::conn::Class::Background, true), (library::conn::Class::User, false)] {
        let _piece = library::upkeep::wait_for(library::upkeep::Chore::Care, &|| false).unwrap();
        let db = Db::open_as(&p, class).unwrap();
        let (early, late) = db
            .write_block(|_, t| -> Result<(bool, bool), String> {
                let early = t.expired();
                std::thread::sleep(wp::BLOCK_BUDGET + Duration::from_millis(10));
                Ok((early, t.expired()))
            })
            .unwrap();
        assert_eq!((early, late), (false, ends), "{class:?}");
    }
    remove(&p);
}

/// 20 000 images of the search index are brought up to date in blocks of about 60 ms: a write of the user waits for
/// one block at most.
#[test]
fn an_index_update_of_many_images_stays_in_short_blocks() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let p = library_file("fts");
    let db = Db::open(&p).unwrap();
    db.conn.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own')", []).unwrap();
    db.conn.execute("INSERT INTO folder(id, root, path) VALUES(1, 1, '')", []).unwrap();
    let tx = db.conn.unchecked_transaction().unwrap();
    for i in 1..=20000 {
        db.conn.execute("INSERT INTO file(id, folder, name, format, camera) VALUES(?1, 1, ?2, 'JPG', 'Cam')", rusqlite::params![i, format!("Foto{i}.JPG")]).unwrap();
        db.conn.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [i]).unwrap();
    }
    tx.commit().unwrap();
    library::search::build_index(&db).unwrap();
    db.conn.execute("UPDATE file SET camera = 'Zebracam'", []).unwrap();
    let images: Vec<i64> = (1..=20000).collect();
    let stop = Arc::new(AtomicBool::new(false));
    let q = p.clone();
    let s = stop.clone();
    let probe = std::thread::spawn(move || {
        let _user = as_user();
        let db = Db::open(&q).unwrap();
        let mut longest = Duration::ZERO;
        while !s.load(Ordering::Relaxed) {
            let t = Instant::now();
            let _announced = wp::user_write();
            db.set_info("user", "1").unwrap();
            longest = longest.max(t.elapsed());
            drop(_announced);
            std::thread::sleep(Duration::from_millis(20));
        }
        longest
    });
    std::thread::sleep(Duration::from_millis(100));
    let t = Instant::now();
    let q = p.clone();
    let updated = std::thread::spawn(move || {
        let _piece = library::upkeep::wait_for(library::upkeep::Chore::Index, &|| false).unwrap();
        library::search::update_images(&Db::open(&q).unwrap(), &images).unwrap()
    });
    assert_eq!(updated.join().unwrap(), 20000);
    let total = t.elapsed();
    stop.store(true, Ordering::Relaxed);
    let longest = probe.join().unwrap();
    let hits: i64 = db.conn.query_row("SELECT count(*) FROM search_trigram WHERE search_trigram MATCH 'zebracam'", [], |r| r.get(0)).unwrap();
    drop(db);
    remove(&p);
    eprintln!("update of 20000 images {total:?}, longest wait of a user write {longest:?}");
    assert_eq!(hits, 20000);
    assert!(longest < Duration::from_millis(400), "a write waited {longest:?}");
}

/// A user write announced for much longer than the cap (a slow NAS): the background still makes progress, one
/// block per cap at least, and goes on at full speed once the announcement ends.
#[test]
fn a_user_write_longer_than_the_cap_does_not_starve_the_background() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let guard = wp::user_write();
    let blocks = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let (b, s) = (blocks.clone(), stop.clone());
    let bg = std::thread::spawn(move || {
        while !s.load(Ordering::Relaxed) {
            wp::yield_to_user(wp::MAX_YIELD);
            b.fetch_add(1, Ordering::Relaxed);
        }
    });
    std::thread::sleep(Duration::from_millis(4000));
    let during = blocks.load(Ordering::Relaxed);
    drop(guard);
    std::thread::sleep(Duration::from_millis(200));
    let after = blocks.load(Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);
    bg.join().unwrap();
    assert!(during >= 2, "the background made {during} blocks in 4 s of an announced write");
    assert!(after > 10_000, "the background does not run freely after the write ({after} blocks)");
    assert!(!wp::user_waiting());
}

/// A job of the user that panics releases the announcement (the guard is dropped while unwinding); a job that is
/// never carried out (queue dropped) does as well. Otherwise the background would give way to nobody for ever.
#[test]
fn a_panicking_or_dropped_user_job_releases_the_announcement() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let announced = wp::user_write();
    let job: Box<dyn FnOnce() + Send> = Box::new(move || {
        let _announced = announced;
        panic!("job crashed");
    });
    assert!(wp::user_waiting());
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
    assert!(r.is_err());
    assert!(!wp::user_waiting(), "a panic left the announcement standing");
    let announced = wp::user_write();
    let never_run: Box<dyn FnOnce() + Send> = Box::new(move || drop(announced));
    assert!(wp::user_waiting());
    drop(never_run);
    assert!(!wp::user_waiting(), "a dropped job left the announcement standing");
    // many announcements at once count correctly
    let many: Vec<_> = (0..5).map(|_| wp::user_write()).collect();
    drop(many);
    assert!(!wp::user_waiting());
}

/// A large index update turns automatic merging off while it writes and puts it back afterwards (the setting is
/// stored in the index and would otherwise stay off for every later update).
#[test]
fn a_large_index_update_puts_automatic_merging_back() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let p = library_file("automerge");
    let db = Db::open(&p).unwrap();
    db.conn.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own')", []).unwrap();
    db.conn.execute("INSERT INTO folder(id, root, path) VALUES(1, 1, '')", []).unwrap();
    let tx = db.conn.unchecked_transaction().unwrap();
    for i in 1..=2500 {
        db.conn.execute("INSERT INTO file(id, folder, name, format) VALUES(?1, 1, ?2, 'JPG')", rusqlite::params![i, format!("Foto{i}.JPG")]).unwrap();
        db.conn.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [i]).unwrap();
    }
    tx.commit().unwrap();
    library::search::build_index(&db).unwrap();
    let setting = |t: &str| -> Option<i64> { db.conn.query_row(&format!("SELECT v FROM {t}_config WHERE k='automerge'"), [], |r| r.get(0)).ok() };
    // after the build and after an update of more than 1000 images: back to FTS5's default (4) or never changed
    assert!(matches!(setting("search_word"), None | Some(4)), "{:?}", setting("search_word"));
    let images: Vec<i64> = (1..=2500).collect();
    library::search::update_images(&db, &images).unwrap();
    assert!(matches!(setting("search_word"), None | Some(4)), "{:?}", setting("search_word"));
    assert!(matches!(setting("search_trigram"), None | Some(4)));
    let hits: i64 = db.conn.query_row("SELECT count(*) FROM search_trigram WHERE search_trigram MATCH 'foto2500'", [], |r| r.get(0)).unwrap();
    assert_eq!(hits, 1);
    drop(db);
    remove(&p);
}
