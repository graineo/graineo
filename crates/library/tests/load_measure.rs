//! Measurements under heavy background load (ignored; `GRAINEO_LOAD_N=25000 cargo test --release -p library --test
//! load_measure -- --ignored --nocapture`). Artificial library: N tiny JPEG files in folders of 1000 plus the rows.
//! `A` = write volume and speed of the search index, `B` = waiting time of the user's writes under constant load.
//! Lines marked `//WP` are removed when the test is run against a tree without `library::write_priority`.

use library::db::Db;
use library::metadata_copy::{self, Choice, Part, Scope};
use rusqlite::params;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn n() -> usize {
    std::env::var("GRAINEO_LOAD_N").ok().and_then(|s| s.parse().ok()).unwrap_or(25_000)
}

fn jpeg() -> Vec<u8> {
    let mut v = Vec::new();
    image::RgbImage::from_pixel(64, 64, image::Rgb([120, 90, 40])).write_to(&mut std::io::Cursor::new(&mut v), image::ImageFormat::Jpeg).unwrap();
    v
}

fn make_files(dir: &Path, folders: usize, per: usize, tag: &str) {
    let j = jpeg();
    for f in 0..folders {
        let d = dir.join(format!("{tag}{f:03}"));
        std::fs::create_dir_all(&d).unwrap();
        for i in 0..per {
            let mut b = j.clone();
            b.extend_from_slice(format!("{tag}-{f}-{i}").as_bytes());
            std::fs::write(d.join(format!("IMG_{i:05}.JPG")), b).unwrap();
        }
    }
}

fn scratch(name: &str) -> PathBuf {
    let base = std::env::var("GRAINEO_LOAD_DIR").unwrap_or_else(|_| std::env::temp_dir().display().to_string());
    let d = PathBuf::from(base).join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// library with n rows (files exist on disk under `root`), 20 keywords, 3 keywords each
fn build(dir: &Path, n: usize) -> (PathBuf, PathBuf) {
    let root = dir.join("photos");
    let per = 1000;
    make_files(&root, n.div_ceil(per), per, "f");
    let dbp = dir.join("library.sqlite");
    let db = Db::open(&dbp).unwrap();
    let tx = db.conn.unchecked_transaction().unwrap();
    tx.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, ?1, 'photos', 'own')", [format!("{}/", root.display())]).unwrap();
    for k in 1..=20i64 {
        tx.execute("INSERT INTO keyword(id, name) VALUES(?1, ?2)", params![k, format!("keyword{k} alpha{}", k % 7)]).unwrap();
    }
    {
        let mut folder = tx.prepare("INSERT INTO folder(id, root, path) VALUES(?1, 1, ?2)").unwrap();
        let mut file = tx.prepare("INSERT INTO file(id, folder, name, format, status) VALUES(?1, ?2, ?3, 'JPG', 0)").unwrap();
        let mut image = tx.prepare("INSERT INTO image(file) VALUES(?1)").unwrap();
        let mut ik = tx.prepare("INSERT INTO image_keyword(image, keyword) VALUES(?1, ?2)").unwrap();
        for f in 0..n.div_ceil(per) {
            folder.execute(params![f as i64 + 1, format!("f{f:03}/")]).unwrap();
        }
        // captions of ~40 words from a vocabulary of 8000 (a realistic term dictionary)
        let mut rng: u64 = 88172645463325252;
        let mut word = move || { rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17; format!("w{:x}ing", rng % 8000) };
        for i in 1..=n as i64 {
            let f = (i - 1) as usize / per;
            file.execute(params![i, f as i64 + 1, format!("IMG_{:05}.JPG", (i - 1) as usize % per)]).unwrap();
            image.execute([i]).unwrap();
            let cap: Vec<String> = (0..40).map(|_| word()).collect();
            tx.execute("UPDATE image SET caption=?2 WHERE id=?1", params![i, cap.join(" ")]).unwrap();
            for k in 0..3 {
                ik.execute(params![i, (i + k * 5) % 20 + 1]).unwrap();
            }
        }
    }
    tx.commit().unwrap();
    (dbp, root)
}

/// bytes the process has written to disk (macOS `proc_pid_rusage`)
fn oublock() -> i64 {
    let mut r: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, &mut r as *mut _ as *mut _) };
    assert_eq!(rc, 0);
    r.ri_diskio_byteswritten as i64
}

fn size_of(p: &Path) -> u64 {
    ["", "-wal"].iter().map(|x| std::fs::metadata(format!("{}{x}", p.display())).map(|m| m.len()).unwrap_or(0)).sum()
}

fn fts_stats(db: &Db) -> String {
    let seg = |t: &str| db.conn.query_row(&format!("SELECT count(*) FROM {t}_idx"), [], |r| r.get::<_, i64>(0)).unwrap_or(-1);
    let sz = |t: &str| db.conn.query_row(&format!("SELECT sum(length(block)) FROM {t}_data"), [], |r| r.get::<_, i64>(0)).unwrap_or(-1);
    format!("segments(word/tri)={}/{} data_bytes={}/{}", seg("search_word"), seg("search_trigram"), sz("search_word"), sz("search_trigram"))
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() { return 0.0 }
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

#[test]
#[ignore]
fn a_search_index_volume() {
    let n = n();
    let dir = scratch("load-a");
    let (dbp, _root) = build(&dir, n);
    let db = Db::open(&dbp).unwrap();
    let ids: Vec<i64> = (1..=n as i64).collect();
    let _ = std::process::Command::new("sync").status();
    // 1. full build (no index yet: stepwise)
    let (b0, t) = (oublock(), Instant::now());
    let (docs, _) = library::search::build_index(&db).unwrap();
    let el = t.elapsed();
    println!("A build_index   docs={docs} wall={:?} MB_written={} dbwal={} MB {}", el, (oublock() - b0) / 1_000_000, size_of(&dbp) / 1_000_000, fts_stats(&db));
    // 2. incremental updates of everything, default blocks
    let (b0, t) = (oublock(), Instant::now());
    library::search::update_images(&db, &ids).unwrap();
    println!("A update all (default)  wall={:?} MB_written={} dbwal={} MB {}", t.elapsed(), (oublock() - b0) / 1_000_000, size_of(&dbp) / 1_000_000, fts_stats(&db));
    // 3. 1000 photos changed (like a pasted batch), 10 times
    let (b0, t) = (oublock(), Instant::now());
    for r in 0..10 {
        let part: Vec<i64> = ids.iter().skip(r * 997).take(200).copied().collect();
        library::search::update_images(&db, &part).unwrap();
    }
    println!("A 10x200 small updates  wall={:?} MB_written={} {}", t.elapsed(), (oublock() - b0) / 1_000_000, fts_stats(&db));
    // 4. search speed
    for q in ["alpha3", "keyword7", "keyw", "img_0042"] {
        let mut v = Vec::new();
        for _ in 0..30 {
            let t = Instant::now();
            let hits = library::search::word_matches(&db, q, false, true);
            v.push((t.elapsed().as_secs_f64() * 1000.0, hits.len()));
        }
        let mut ms: Vec<f64> = v.iter().map(|x| x.0).collect();
        println!("A search '{q}' hits={} median={:.2} ms p95={:.2} ms", v[0].1, pct(&mut ms, 0.5), pct(&mut ms, 0.95));
    }
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

#[derive(Default)]
struct Samples(std::sync::Mutex<Vec<(String, f64)>>);

#[test]
#[ignore]
fn b_user_writes_under_load() {
    let n = n();
    let secs: u64 = std::env::var("GRAINEO_LOAD_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
    let dir = scratch("load-b");
    let (dbp, root) = build(&dir, n);
    // 5000 new files in an unknown folder under the root (reconcile registers them) and 3000 for a second import
    make_files(&root, 5, 1000, "new");
    let src2 = dir.join("src2");
    make_files(&src2, 3, 1000, "imp");
    {
        let db = Db::open(&dbp).unwrap();
        library::search::build_index(&db).unwrap();
        // source photo for the paste: text + keywords
        db.conn.execute("UPDATE image SET caption='Source caption' WHERE id=1", []).unwrap();
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let running = Arc::new(AtomicUsize::new(0));
    let t0 = Instant::now();
    let mut jobs = Vec::new();
    let spawn = |name: &'static str, f: Box<dyn FnOnce() + Send>, jobs: &mut Vec<std::thread::JoinHandle<()>>, running: &Arc<AtomicUsize>| {
        running.fetch_add(1, Ordering::SeqCst);
        let r = running.clone();
        jobs.push(std::thread::Builder::new().name(name.into()).spawn(move || {
            let t = Instant::now();
            f();
            println!("B background {name} finished after {:?}", t.elapsed());
            r.fetch_sub(1, Ordering::SeqCst);
        }).unwrap());
    };
    let p = dbp.clone();
    spawn("reconcile", Box::new(move || { let db = Db::open(&p).unwrap(); for _ in 0..2 { let _ = library::reconcile::reconcile(&db, None, &|_| {}); } }), &mut jobs, &running);
    let (p, c) = (dbp.clone(), cancel.clone());
    spawn("header_pass", Box::new(move || { let db = Db::open(&p).unwrap(); let _ = library::header_pass::run(&db, usize::MAX, &c, &|| library::header_pass::Pace { priority: pools::platform::Priority::Background, threads: 2 }, &|_, _| {}); }), &mut jobs, &running);
    let (p, c) = (dbp.clone(), cancel.clone());
    spawn("exif", Box::new(move || { let db = Db::open(&p).unwrap(); let _ = library::exif::backfill_with(&db, usize::MAX, &c, &|_| {}); }), &mut jobs, &running);
    let (p, c) = (dbp.clone(), cancel.clone());
    spawn("places", Box::new(move || { let db = Db::open(&p).unwrap(); let _ = library::places::backfill_files(&db, usize::MAX, &c, &|_| {}); }), &mut jobs, &running);
    let p = dbp.clone();
    spawn("search_index", Box::new(move || {
        let db = Db::open(&p).unwrap();
        let ids: Vec<i64> = (1..=n as i64).collect();
        for _ in 0..6 { let _ = library::search::update_images(&db, &ids); }
        let _ = library::search::update_missing(&db);
    }), &mut jobs, &running);
    let p = dbp.clone();
    let s2 = src2.clone();
    spawn("import", Box::new(move || {
        let open = || Db::open(&p).map_err(|e| e.to_string());
        let k = library::card_import::scan(&open().unwrap(), &s2);
        let opt = library::card_import::Options { mode: library::card_import::Mode::InPlace, source: Some(s2.clone()), stars: 1, keywords: vec!["imported".into()], ..Default::default() };
        let _ = library::card_import::run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {});
    }), &mut jobs, &running);

    // the user: every 200 ms a write of the kind the app does
    let samples = Arc::new(Samples::default());
    let (p, r, s) = (dbp.clone(), running.clone(), samples.clone());
    let user = std::thread::spawn(move || {
        library::write_priority::mark_user_writer_thread(); //WP
        let mut db = Db::open(&p).unwrap();
        db.wait_for_locks_quickly().unwrap(); //WP
        let scope = Scope::of_choice(&Choice { parts: Part::ALL.into_iter().collect(), keywords: metadata_copy::KeywordMode::Add });
        let mut undo: Option<metadata_copy::Undo> = None;
        let mut i: u64 = 0;
        let deadline = Instant::now() + Duration::from_secs(secs);
        while r.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
            let t = Instant::now();
            let _g = library::write_priority::user_write(); //WP
            let kind = match i % 5 {
                0 | 3 => {
                    let cnt = 20 + (i as usize * 37) % 181;
                    let targets: Vec<i64> = (0..cnt as i64).map(|k| 2 + ((i as i64 * 131 + k * 7) % (n as i64 - 2))).collect();
                    let clip = metadata_copy::capture(&db, 1, &scope).unwrap();
                    undo = metadata_copy::paste(&db, &clip, &targets, false).ok().map(|o| o.undo);
                    "paste 20-200"
                }
                1 => { db.set_rating(&[2 + (i as i64 * 17) % 1000], Some((i % 5) as u8 + 1), None, None).unwrap(); "star" }
                2 => { db.set_rating(&[2 + (i as i64 * 19) % 1000], None, None, Some((i % 5) as u8 + 1)).unwrap(); "label" }
                _ => {
                    if let Some(u) = undo.take() { let _ = metadata_copy::undo(&db, &u, false); }
                    "undo"
                }
            };
            drop(_g); //WP
            s.0.lock().unwrap().push((kind.to_string(), t.elapsed().as_secs_f64() * 1000.0));
            i += 1;
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    user.join().unwrap();
    cancel.store(true, Ordering::Relaxed);
    for j in jobs { j.join().unwrap(); }
    println!("B total {:?}", t0.elapsed());
    let all = samples.0.lock().unwrap().clone();
    let mut kinds: Vec<String> = all.iter().map(|x| x.0.clone()).collect();
    kinds.sort(); kinds.dedup();
    let mut line = |name: &str, mut v: Vec<f64>| {
        println!("B user {name:14} n={:4} median={:8.1} p95={:8.1} p99={:8.1} max={:8.1} ms", v.len(), pct(&mut v, 0.5), pct(&mut v, 0.95), pct(&mut v, 0.99), pct(&mut v, 1.0));
    };
    line("ALL", all.iter().map(|x| x.1).collect());
    for k in kinds { line(&k, all.iter().filter(|x| x.0 == k).map(|x| x.1).collect()); }
    let _ = std::fs::remove_dir_all(&dir);
}

/// D: while a user write is announced, waiting background threads cost no CPU and no wake-ups (condition variable,
/// no polling): 8 threads wait 3 s; the process's context switches and CPU time are counted.
#[test]
#[ignore]
fn d_waiting_does_not_poll() {
    fn usage() -> (i64, i64, f64) {
        let mut r: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut r) };
        let cpu = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        (r.ru_nvcsw as i64, r.ru_nivcsw as i64, cpu(r.ru_utime) + cpu(r.ru_stime))
    }
    let g = library::write_priority::user_write(); //WP
    let hs: Vec<_> = (0..8).map(|_| std::thread::spawn(|| library::write_priority::yield_to_user(Duration::from_millis(1400)))).collect(); //WP
    std::thread::sleep(Duration::from_millis(200));
    let before = usage();
    std::thread::sleep(Duration::from_millis(1000));
    let after = usage();
    drop(g); //WP
    for h in hs { h.join().unwrap(); }
    println!("D 8 waiting threads, 1 s: voluntary switches {} involuntary {} cpu {:.4} s", after.0 - before.0, after.1 - before.1, after.2 - before.2);
}
