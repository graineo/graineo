//! Tests of the import service: whole orders, every crash point (a journal that stops before each of its lines),
//! resuming, a source that goes and comes back, a full target, quitting, pausing, cancelling, the sync meanwhile.
//! The Trash is a stand-in folder in the test folder, never the real one.

use super::*;
use crate::card_import::CollectionTarget;

struct Fx {
    dir: PathBuf,
    card: PathBuf,
    target: PathBuf,
    backup: PathBuf,
    trash: PathBuf,
    jdir: PathBuf,
    dbp: PathBuf,
    /// every original on the card: (path, content)
    originals: Vec<(PathBuf, Vec<u8>)>,
}

fn content(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

fn fixture(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("graineo-import-service-{name}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let card = dir.join("Karte");
    let d = card.join("DCIM/100TEST");
    std::fs::create_dir_all(&d).unwrap();
    let mut originals = Vec::new();
    for (n, seed, len) in [("A.CR3", 1u8, 9000usize), ("A.JPG", 2, 7000), ("B.JPG", 3, 8000), ("C.JPG", 4, 6000), ("D.JPG", 5, 5000)] {
        std::fs::write(d.join(n), content(seed, len)).unwrap();
        originals.push((d.join(n), content(seed, len)));
    }
    std::fs::write(d.join("A.xmp"), b"<x:xmpmeta/>").unwrap();
    originals.push((d.join("A.xmp"), b"<x:xmpmeta/>".to_vec()));
    let target = dir.join("Ziel");
    std::fs::create_dir_all(&target).unwrap();
    // name clash: another photo named C.JPG is in the target already → the copy becomes C-1.JPG
    std::fs::write(target.join("C.JPG"), content(99, 6000)).unwrap();
    let fx = Fx { backup: dir.join("Sicherung"), trash: dir.join("Ersatz-Papierkorb"), jdir: dir.join("import-journal"), dbp: dir.join("library.sqlite"), dir, card, target, originals };
    std::fs::create_dir_all(&fx.trash).unwrap();
    fx
}

impl Fx {
    fn config(&self, hooks: Hooks) -> Config {
        let dbp = self.dbp.clone();
        let trash = self.trash.clone();
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dispose: Dispose = Arc::new(move |files: &[PathBuf], _root: Option<&Path>| {
            for f in files {
                let i = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::fs::rename(f, trash.join(format!("{i}-{}", f.file_name().unwrap().to_string_lossy()))).map_err(|e| e.to_string())?;
            }
            Ok(())
        });
        let mut c = Config::new(self.jdir.clone(), Arc::new(move || Db::open(&dbp).map_err(|e| e.to_string())), dispose, Arc::new(|| {}));
        c.hooks = hooks;
        c.reserve = Some(0);
        c.batch = 2;
        c.keep_awake = false;
        c
    }

    fn order(&self, mode: Mode, backup: bool) -> Order {
        let db = Db::open(&self.dbp).unwrap();
        let candidates = ci::scan(&db, &self.card);
        let options = Options {
            mode,
            source: Some(self.card.clone()),
            target: Some(self.target.clone()),
            by_date: false,
            backup: backup.then(|| self.backup.clone()),
            collection: CollectionTarget::New("Import".into()),
            keywords: vec!["Karte".into()],
            ..Default::default()
        };
        Order { options, candidates, extra: json!({"preset": "none"}) }
    }

    fn db(&self) -> Db {
        Db::open(&self.dbp).unwrap()
    }

    /// Every file below `dir` (recursively).
    fn files(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                if e.file_type().unwrap().is_dir() {
                    stack.push(e.path());
                } else {
                    out.push(e.path());
                }
            }
        }
        out
    }

    /// Invariants that hold at every moment: no original gone without a verified copy in the library; with `done`
    /// also the end state (every photo exactly once in the target, one row each, one run, collection, keywords, no
    /// partial file).
    fn check(&self, mode: Mode, backup: bool, done: bool) {
        let db = self.db();
        let target_files = Self::files(&self.target);
        for (orig, bytes) in &self.originals {
            if orig.exists() {
                assert!(!done || mode != Mode::MoveFiles, "{} must be in the Trash at the end", orig.display());
                continue;
            }
            assert_eq!(mode, Mode::MoveFiles, "copying never removes an original: {}", orig.display());
            let copy = target_files.iter().find(|p| std::fs::read(p).ok().as_deref() == Some(bytes.as_slice()));
            let copy = copy.unwrap_or_else(|| panic!("{} gone without a copy", orig.display()));
            if crate::format_from_extension(&copy.file_name().unwrap().to_string_lossy()).is_some() {
                assert!(db.image_to_path(copy).is_some(), "{} gone, its copy {} not in the library", orig.display(), copy.display());
            }
        }
        if !done {
            return;
        }
        assert!(target_files.iter().all(|p| !p.file_name().unwrap().to_string_lossy().ends_with(".copying")), "partial file left: {target_files:?}");
        let mut runs = HashSet::new();
        for (orig, bytes) in &self.originals {
            let copies: Vec<&PathBuf> = target_files.iter().filter(|p| std::fs::read(p).ok().as_deref() == Some(bytes.as_slice())).collect();
            assert_eq!(copies.len(), 1, "{} must be in the target exactly once: {copies:?}", orig.display());
            if crate::format_from_extension(&copies[0].file_name().unwrap().to_string_lossy()).is_none() {
                continue;
            }
            let name = copies[0].file_name().unwrap().to_string_lossy().into_owned();
            let rows: i64 = db.conn.query_row("SELECT count(*) FROM file WHERE name = ?1", [&name], |r| r.get(0)).unwrap();
            assert_eq!(rows, 1, "{name}: one row");
            let image = db.image_to_path(copies[0]).unwrap();
            runs.insert(db.conn.query_row("SELECT run FROM image WHERE id = ?1", [image], |r| r.get::<_, Option<i64>>(0)).unwrap());
            if backup {
                assert!(Self::files(&self.backup).iter().any(|p| std::fs::read(p).ok().as_deref() == Some(bytes.as_slice())), "{name}: second copy");
            }
        }
        assert_eq!(runs.len(), 1, "every photo in the same run: {runs:?}");
        let run = runs.into_iter().next().unwrap().expect("a run");
        let kind: String = db.conn.query_row("SELECT kind FROM run WHERE id = ?1", [run], |r| r.get(0)).unwrap();
        assert_eq!(kind, "import");
        assert!(self.target.join("C-1.JPG").exists() && std::fs::read(self.target.join("C.JPG")).unwrap() == content(99, 6000), "the other C.JPG stays, the copy is C-1.JPG");
        let collections: i64 = db.conn.query_row("SELECT count(*) FROM collection WHERE name = 'Import'", [], |r| r.get(0)).unwrap();
        assert_eq!(collections, 1, "one collection");
        let photos = 5i64; // A.CR3, A.JPG, B, C-1, D
        let members: i64 = db.conn.query_row("SELECT count(*) FROM collection_image ci JOIN collection c ON c.id = ci.collection WHERE c.name = 'Import'", [], |r| r.get(0)).unwrap();
        assert_eq!(members, photos, "every photo in the collection");
        // every photo reads the keyword; the camera JPEG A.JPG through its RAW, which holds the pair's keywords
        // (`crate::pair_version`)
        let karte: i64 = db.conn.query_row("SELECT id FROM keyword WHERE name = 'Karte'", [], |r| r.get(0)).unwrap();
        let mut st = db.conn.prepare("SELECT ci.image FROM collection_image ci JOIN collection c ON c.id = ci.collection WHERE c.name = 'Import'").unwrap();
        let images: Vec<i64> = st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        let tagged = images.iter().filter(|&&b| crate::keywords::ids_of(&db.conn, b).unwrap().contains(&karte)).count() as i64;
        assert_eq!(tagged, photos, "every photo has the keyword");
        assert!(journal::open_orders(&self.jdir).is_empty(), "the journal ended");
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Wait until the order is finished or halted (or the time is up).
fn wait_end(s: &Service, id: &str, secs: u64) -> Status {
    let t = Instant::now();
    loop {
        let st = s.snapshot().orders.iter().find(|o| o.id == id).map(|o| o.status.clone());
        match st {
            Some(Status::Finished) | Some(Status::Halted(_)) => return st.unwrap(),
            None => return Status::Finished,
            _ => {}
        }
        assert!(t.elapsed() < Duration::from_secs(secs), "order {id} still {st:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn finished(s: &Service) -> Option<ci::Outcome> {
    s.take_events().into_iter().find_map(|e| match e {
        Event::Finished { outcome, .. } => Some(*outcome),
        _ => None,
    })
}

#[test]
fn copy_order_enters_photos_batch_by_batch() {
    let fx = fixture("copy");
    let s = Service::start(fx.config(Hooks::default()));
    let id = s.enqueue(fx.order(Mode::CopyFiles, true)).unwrap();
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    let events = s.take_events();
    let batches = events.iter().filter(|e| matches!(e, Event::Registered { .. })).count();
    assert!(batches >= 2, "entered in batches of two photos: {batches}");
    let e = events
        .into_iter()
        .find_map(|e| match e {
            Event::Finished { outcome, extra, .. } => {
                assert_eq!(extra["preset"], "none");
                Some(*outcome)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!((e.copy_file.copied, e.added, e.copy_file.error.len()), (5, 5, 0), "{e:?}");
    assert_eq!(e.collection.as_ref().map(|c| c.1), Some(5));
    fx.check(Mode::CopyFiles, true, true);
    // the origin is remembered: the card is recognised without reading a file
    let db = fx.db();
    let k = ci::list(&fx.card);
    let known = ci::known_by_origin(&db, &fx.card, &k);
    assert_eq!(known.iter().filter(|x| **x).count(), 5, "{known:?}");
    s.stop();
}

#[test]
fn move_disposes_only_after_entering() {
    let fx = fixture("move");
    let s = Service::start(fx.config(Hooks::default()));
    let id = s.enqueue(fx.order(Mode::MoveFiles, false)).unwrap();
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    let e = finished(&s).unwrap();
    assert_eq!((e.copy_file.copied, e.copy_file.moved), (5, 4), "{e:?}");
    fx.check(Mode::MoveFiles, false, true);
    s.stop();
}

/// The heart of it: the process ends before each line the journal would write (after the step before it), at every
/// point of a copy and of a move with RAW+JPEG, XMP, second copy and a name clash. Resuming in a "new process" ends
/// with every invariant, and no original is ever gone without its verified, entered copy.
#[test]
fn every_crash_point_resumes_idempotently() {
    for (mode, backup) in [(Mode::CopyFiles, true), (Mode::MoveFiles, false), (Mode::MoveFiles, true)] {
        // lines of an uninterrupted run (the session's lines)
        let fx = fixture("count");
        let s = Service::start(fx.config(Hooks::default()));
        let id = s.enqueue(fx.order(mode, backup)).unwrap();
        wait_end(&s, &id, 30);
        s.stop();
        let text = std::fs::read_to_string(fx.jdir.join(format!("{id}.jsonl"))).unwrap();
        let lines = text.lines().filter(|l| !l.trim().is_empty()).count() - 1;
        drop(fx);
        let mut points = 0;
        for k in 0..=lines {
            let fx = fixture(&format!("crash-{k}"));
            let s = Service::start(fx.config(Hooks { die_before_line: Some(k), ..Default::default() }));
            let id = s.enqueue(fx.order(mode, backup)).unwrap();
            let st = wait_end(&s, &id, 30);
            s.stop();
            eprintln!("crash point {mode:?} backup {backup}: before line {k} of {lines}");
            fx.check(mode, backup, false);
            // "restart"
            let s = Service::start(fx.config(Hooks::default()));
            match s.snapshot().orders.iter().find(|o| o.id == id).map(|o| o.status.clone()) {
                Some(Status::Halted(Halt::Crash)) => s.resume(&id),
                Some(Status::Queued) | Some(Status::Running) => {}
                None => {
                    assert_eq!(k, lines, "only a run that ended has no open journal ({st:?})");
                    fx.check(mode, backup, true);
                    s.stop();
                    continue;
                }
                other => panic!("crash before line {k}: {other:?}"),
            }
            assert_eq!(wait_end(&s, &id, 30), Status::Finished, "{mode:?} crash before line {k}");
            fx.check(mode, backup, true);
            s.stop();
            points += 1;
        }
        assert!(points >= 8, "{mode:?}: {points} crash points");
    }
}

/// A crash between `copied` and `registered`, then the copies change on the drive (same size): resuming must read the
/// copies again before any original goes into the Trash (I2, the flag "repeated" was lost on the way to disposing).
#[test]
fn resume_after_copied_rechecks_copies_before_the_trash() {
    let lines = |fx: &Fx, id: &str| std::fs::read_to_string(fx.jdir.join(format!("{id}.jsonl"))).unwrap_or_default();
    // the first crash point where the journal holds a `copied` line but no `registered` one yet
    let mut found = false;
    for k in 1..12 {
        let fx = fixture(&format!("recheck-{k}"));
        let s = Service::start(fx.config(Hooks { die_before_line: Some(k), ..Default::default() }));
        let id = s.enqueue(fx.order(Mode::MoveFiles, false)).unwrap();
        wait_end(&s, &id, 30);
        s.stop();
        let text = lines(&fx, &id);
        if !text.contains("\"kind\":\"copied\"") || text.contains("\"kind\":\"registered\"") {
            continue;
        }
        found = true;
        // every copy made so far is spoiled in place, with its size kept
        let copies: Vec<PathBuf> = Fx::files(&fx.target).into_iter().filter(|p| p.file_name().unwrap() != "C.JPG").collect();
        assert!(!copies.is_empty());
        for c in &copies {
            let n = std::fs::metadata(c).unwrap().len() as usize;
            std::fs::write(c, vec![0xEEu8; n]).unwrap();
        }
        let s = Service::start(fx.config(Hooks::default()));
        if let Some(Status::Halted(Halt::Crash)) = s.snapshot().orders.iter().find(|o| o.id == id).map(|o| o.status.clone()) {
            s.resume(&id);
        }
        wait_end(&s, &id, 30);
        s.stop();
        for (orig, bytes) in &fx.originals {
            if orig.exists() {
                continue;
            }
            let intact = Fx::files(&fx.target).iter().any(|p| std::fs::read(p).ok().as_deref() == Some(bytes.as_slice()));
            assert!(intact, "crash before line {k}: {} in the Trash without an intact copy", orig.display());
        }
        break;
    }
    assert!(found, "no crash point between copied and registered");
}

/// Partial copies of an ended process are removed at once when resuming (they only take space).
#[test]
fn resuming_removes_partial_copies_of_an_ended_process() {
    let fx = fixture("partial");
    let s = Service::start(fx.config(Hooks { die_before_line: Some(3), ..Default::default() }));
    let id = s.enqueue(fx.order(Mode::CopyFiles, false)).unwrap();
    wait_end(&s, &id, 30);
    s.stop();
    let stale = fx.target.join(".D.JPG.1-0-ab12.copying");
    std::fs::write(&stale, b"half").unwrap();
    let s = Service::start(fx.config(Hooks::default()));
    s.resume(&id);
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    assert!(!stale.exists());
    fx.check(Mode::CopyFiles, false, true);
    s.stop();
}

/// Quitting: the order notes it and goes on by itself at the next start; a crash is only offered.
#[test]
fn quit_resumes_by_itself_crash_is_offered() {
    let fx = fixture("quit");
    let s = Service::start(fx.config(Hooks { slow_ms: 150, ..Default::default() }));
    let id = s.enqueue(fx.order(Mode::MoveFiles, false)).unwrap();
    while s.snapshot().orders[0].copied < 1 {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(active());
    s.quit();
    assert_eq!(wait_end(&s, &id, 30), Status::Halted(Halt::Quit));
    s.stop();
    fx.check(Mode::MoveFiles, false, false);
    let s = Service::start(fx.config(Hooks::default()));
    assert_eq!(wait_end(&s, &id, 30), Status::Finished, "goes on by itself after quitting");
    fx.check(Mode::MoveFiles, false, true);
    s.stop();
}

/// Crashed twice without a photo copied: halted, and the photo it hung at is skipped when resumed (R8).
#[test]
fn crash_loop_skips_the_photo() {
    let fx = fixture("loop");
    let s = Service::start(fx.config(Hooks { die_before_line: Some(1), ..Default::default() }));
    let id = s.enqueue(fx.order(Mode::CopyFiles, false)).unwrap();
    wait_end(&s, &id, 30);
    s.stop();
    for _ in 0..2 {
        let s = Service::start(fx.config(Hooks { die_before_line: Some(1), ..Default::default() }));
        s.resume(&id);
        wait_end(&s, &id, 30);
        s.stop();
    }
    let s = Service::start(fx.config(Hooks::default()));
    assert_eq!(s.snapshot().orders[0].status, Status::Halted(Halt::CrashLoop));
    s.resume(&id);
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    let e = finished(&s).unwrap();
    assert_eq!((e.copy_file.copied, e.copy_file.error.len()), (3, 1), "the first photo (RAW+JPEG) skipped: {e:?}");
    s.stop();
}

/// Target full: halted after the photos that fit, those are entered; resuming goes on.
#[test]
fn full_target_halts_and_resumes() {
    let fx = fixture("full");
    let s = Service::start(fx.config(Hooks { full_after: Some(2), ..Default::default() }));
    let id = s.enqueue(fx.order(Mode::MoveFiles, false)).unwrap();
    assert_eq!(wait_end(&s, &id, 30), Status::Halted(Halt::TargetFull));
    assert!(s.take_events().iter().any(|e| matches!(e, Event::Halted { why: Halt::TargetFull, .. })));
    let v = s.snapshot().orders[0].clone();
    assert_eq!((v.copied, v.registered), (2, 2), "{v:?}");
    fx.check(Mode::MoveFiles, false, false);
    s.stop();
    let s = Service::start(fx.config(Hooks::default()));
    assert_eq!(s.snapshot().orders[0].status, Status::Halted(Halt::TargetFull), "stays halted until the user resumes");
    s.resume(&id);
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    fx.check(Mode::MoveFiles, false, true);
    s.stop();
}

/// Pausing keeps everything, cancelling enters what is copied and ends; a queued order waits behind a halted one.
#[test]
fn pause_resume_cancel_and_queue() {
    let fx = fixture("pause");
    let s = Service::start(fx.config(Hooks { slow_ms: 120, ..Default::default() }));
    let id = s.enqueue(fx.order(Mode::CopyFiles, false)).unwrap();
    // a second order from another folder with the same target
    let other = fx.dir.join("Ordner");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("E.JPG"), content(7, 4000)).unwrap();
    let db = fx.db();
    let o2 = Order { options: Options { mode: Mode::CopyFiles, source: Some(other.clone()), target: Some(fx.target.clone()), by_date: false, ..Default::default() }, candidates: ci::scan(&db, &other), extra: Value::Null };
    let id2 = s.enqueue(o2).unwrap();
    while s.snapshot().orders[0].copied < 1 {
        std::thread::sleep(Duration::from_millis(5));
    }
    s.pause(&id);
    assert_eq!(wait_end(&s, &id, 30), Status::Halted(Halt::User));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(s.snapshot().orders[1].status, Status::Queued, "the queue waits behind a halted order");
    s.resume(&id);
    std::thread::sleep(Duration::from_millis(150));
    s.cancel(&id);
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    let e = finished(&s).unwrap();
    assert!(e.copy_file.cancelled && e.copy_file.copied >= 1 && e.copy_file.copied < 5, "{e:?}");
    assert_eq!(e.added, e.copy_file.copied, "what is copied is entered");
    assert_eq!(wait_end(&s, &id2, 30), Status::Finished, "the next order runs after the cancelled one");
    assert!(fx.db().image_to_path(&fx.target.join("E.JPG")).is_some());
    s.stop();
}

/// The source goes away for a while (and comes back as "another card" first): the order waits, then goes on.
#[test]
fn source_gone_waits_and_goes_on() {
    let fx = fixture("gone");
    let s = Service::start(fx.config(Hooks { source_gone: Some((1, 1.0, true)), ..Default::default() }));
    let id = s.enqueue(fx.order(Mode::MoveFiles, false)).unwrap();
    let mut seen = HashSet::new();
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(30) {
        let st = s.snapshot().orders.iter().find(|o| o.id == id).map(|o| o.status.clone());
        match st {
            Some(Status::Waiting(w)) => {
                seen.insert(format!("{w:?}"));
            }
            Some(Status::Finished) | None => break,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(seen.iter().any(|w| w.starts_with("Source")) && seen.contains("OtherSource"), "{seen:?}");
    fx.check(Mode::MoveFiles, false, true);
    s.stop();
}

/// A card folder taken away during the run and put back: the order waits for it; a file gone from a present source
/// is a single error, no waiting.
#[test]
fn real_source_away_and_back() {
    let fx = fixture("away");
    let s = Service::start(fx.config(Hooks { slow_ms: 200, ..Default::default() }));
    let id = s.enqueue(fx.order(Mode::CopyFiles, false)).unwrap();
    while s.snapshot().orders[0].copied < 1 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let away = fx.dir.join("Karte-weg");
    std::fs::rename(&fx.card, &away).unwrap();
    let t = Instant::now();
    while !matches!(s.snapshot().orders[0].status, Status::Waiting(Wait::Source { .. })) {
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", s.snapshot().orders[0].status);
        std::thread::sleep(Duration::from_millis(5));
    }
    // back, without one photo
    std::fs::remove_file(away.join("DCIM/100TEST/D.JPG")).unwrap();
    std::fs::rename(&away, &fx.card).unwrap();
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    let e = finished(&s).unwrap();
    assert_eq!((e.copy_file.copied, e.copy_file.error.len()), (4, 1), "{e:?}");
    assert!(e.copy_file.error[0].contains("Nicht mehr in der Quelle"), "{e:?}");
    s.stop();
}

/// The sync running meanwhile takes in no copy of the running import (1.6): everything lands in the import's run.
#[test]
fn sync_meanwhile_leaves_the_copies_to_the_import() {
    let fx = fixture("sync");
    // the target is a root folder of the library already
    let db = fx.db();
    crate::reconcile::add_root(&db, &fx.target, &|_| {}).unwrap();
    let s = Service::start(fx.config(Hooks { slow_ms: 150, ..Default::default() }));
    let id = s.enqueue(fx.order(Mode::CopyFiles, false)).unwrap();
    while s.snapshot().orders[0].copied < 1 {
        std::thread::sleep(Duration::from_millis(5));
    }
    // a copy is in the target, not entered yet (batch of two): the sync must not take it
    let r = crate::reconcile::reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(r.newly_added, 0, "{r:?}");
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    let runs: i64 = db.conn.query_row("SELECT count(DISTINCT b.run) FROM image b JOIN file f ON f.id = b.file WHERE f.name <> 'C.JPG'", [], |r| r.get(0)).unwrap();
    assert_eq!(runs, 1);
    assert!(!holds(&fx.target.to_string_lossy()), "nothing held after the order");
    s.stop();
}

#[test]
fn fat_times_match() {
    assert!(mtime_matches(Some(100), Some(101)));
    assert!(mtime_matches(Some(100), Some(3700)));
    assert!(mtime_matches(Some(3701), Some(100)));
    assert!(!mtime_matches(Some(100), Some(110)));
    assert!(mtime_matches(None, Some(5)));
}

/// Recognising a card imported before by the remembered origin: 60 000 photos (synthetic, `GRAINEO_ORIGIN_N` for
/// another number) in well under 5 s – only listing, one query, no file read.
#[test]
#[ignore = "creates 60 000 files: cargo test -p library -- --ignored origin_recognises"]
fn origin_recognises_a_big_card_fast() {
    origin_bench(std::env::var("GRAINEO_ORIGIN_N").ok().and_then(|v| v.parse().ok()).unwrap_or(60_000), 5.0);
}

#[test]
fn origin_recognises_a_card() {
    origin_bench(2_000, 2.0);
}

fn origin_bench(n: usize, limit: f64) {
    let fx = fixture("origin");
    let card = fx.dir.join("Gross/DCIM");
    for i in 0..n {
        let d = card.join(format!("{:03}TEST", i / 1000));
        if i % 1000 == 0 {
            std::fs::create_dir_all(&d).unwrap();
        }
        std::fs::write(d.join(format!("IMG_{i:05}.JPG")), (i as u32).to_le_bytes()).unwrap();
    }
    let db = fx.db();
    let k = ci::list(&card);
    assert_eq!(k.len(), n);
    // as if imported before: one file row per photo and its origin (FAT: one hour off)
    let v = crate::platform::volume::identify(&card).unwrap();
    let root = db.create_root(&format!("{}/", fx.target.display()), "Ziel", "own", None).unwrap();
    let folder = db.create_folder(root, "", None).unwrap();
    let tx = db.conn.unchecked_transaction().unwrap();
    for (i, c) in k.iter().enumerate() {
        tx.execute("INSERT INTO file(folder, name, format, size, mtime, status) VALUES(?1, ?2, 'JPG', ?3, ?4, 0)", rusqlite::params![folder, format!("C{i}.JPG"), c.size as i64, c.mtime]).unwrap();
        let file = tx.last_insert_rowid();
        let rel = crate::nfc(&crate::slash_path(&crate::platform::volume::relative(&v, &c.path).unwrap().to_string_lossy()));
        tx.execute("INSERT INTO import_origin(volume, rel, size, mtime, file) VALUES(?1, ?2, ?3, ?4, ?5)", rusqlite::params![v.id.as_deref().unwrap(), rel, c.size as i64, c.mtime.unwrap() + 3600, file]).unwrap();
    }
    tx.commit().unwrap();
    let t = Instant::now();
    let found = ci::scan_with(&db, &card, &|_| {}, &|_, _| {});
    let secs = t.elapsed().as_secs_f64();
    eprintln!("origin: {n} photos recognised in {secs:.2} s");
    assert!(found.iter().all(|c| c.duplicate), "all known");
    assert!(secs < limit, "{secs} s");
    // removed from the library: the origin goes with it, the photo is new again
    db.conn.execute("DELETE FROM file WHERE name = 'C0.JPG'", []).unwrap();
    let again = ci::known_by_origin(&db, &card, &k);
    assert!(!again[0] && again[1]);
}

/// "Hinzufügen" goes through the service like copying: the folder is entered where it is (nothing copied, nothing
/// removed), the photos are one run "folder", the details and the collection apply, the journal ends; a second order
/// for the same folder changes nothing. A selection stays a selection.
#[test]
fn in_place_order_adds_where_the_photos_are() {
    let fx = fixture("inplace");
    let folder = fx.card.join("DCIM/100TEST");
    let order = |files: Option<Vec<PathBuf>>| Order {
        options: Options { mode: Mode::InPlace, source: Some(folder.clone()), collection: CollectionTarget::New("Hier".into()), keywords: vec!["Ort".into()], files, ..Default::default() },
        candidates: ci::list(&folder),
        extra: json!({"mode": "inplace"}),
    };
    let s = Service::start(fx.config(Hooks::default()));
    // a selection first: only A.JPG and B.JPG
    let id = s.enqueue(order(Some(vec![folder.join("A.JPG"), folder.join("B.JPG")]))).unwrap();
    assert_eq!(s.snapshot().orders.iter().find(|o| o.id == id).map(|o| o.photos), Some(2), "photos of the selection");
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    let e = finished(&s).unwrap();
    assert_eq!((e.added, e.images.len(), e.copy_file.copied), (2, 2, 0), "{e:?}");
    let db = fx.db();
    assert!(db.image_to_path(&folder.join("C.JPG")).is_none(), "a photo left out of the selection stays out");
    let run = e.run.expect("a run");
    let kind: String = db.conn.query_row("SELECT kind FROM run WHERE id = ?1", [run], |r| r.get(0)).unwrap();
    assert_eq!(kind, "folder");
    let tagged: i64 = db.conn.query_row("SELECT count(DISTINCT ik.image) FROM image_keyword ik JOIN keyword k ON k.id = ik.keyword WHERE k.name = 'Ort'", [], |r| r.get(0)).unwrap();
    assert_eq!(tagged, 2);
    assert_eq!(e.collection.as_ref().map(|c| c.1), Some(2));
    // then the whole folder: the rest comes in, the two stay as they are
    let id = s.enqueue(order(None)).unwrap();
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    let e = finished(&s).unwrap();
    assert_eq!(e.added, 3, "A.CR3, C, D: {e:?}");
    // and again: nothing new
    let id = s.enqueue(order(None)).unwrap();
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    let e = finished(&s).unwrap();
    assert_eq!((e.added, e.run), (0, None), "{e:?}");
    for (orig, _) in &fx.originals {
        assert!(orig.exists(), "nothing is moved: {}", orig.display());
    }
    assert!(journal::open_orders(&fx.jdir).is_empty(), "the journals ended");
    let collections: i64 = db.conn.query_row("SELECT count(*) FROM collection WHERE name = 'Hier'", [], |r| r.get(0)).unwrap();
    assert_eq!(collections, 1, "one collection of that name");
    s.stop();
}

/// "Hinzufügen" interrupted by quitting is done again at the next start (nothing to resume step by step).
#[test]
fn in_place_order_after_quit_runs_again() {
    let fx = fixture("inplace-quit");
    let folder = fx.card.join("DCIM/100TEST");
    let order = Order { options: Options { mode: Mode::InPlace, source: Some(folder.clone()), ..Default::default() }, candidates: ci::list(&folder), extra: json!({}) };
    let data = OrderData::from_order(&order).unwrap();
    // an order queued, then "quit" before it ran: its journal has the order and `pause quit`
    let w = Writer::create(&fx.jdir, "q1", data.to_json()).unwrap();
    w.pause("quit");
    drop(w);
    let s = Service::start(fx.config(Hooks::default()));
    assert_eq!(wait_end(&s, "q1", 30), Status::Finished);
    let e = finished(&s).unwrap();
    assert_eq!(e.added, 5, "{e:?}");
    s.stop();
}

#[path = "import_naming_tests.rs"]
mod names;
