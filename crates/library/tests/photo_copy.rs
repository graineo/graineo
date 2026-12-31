//! "Copy to …": verified copies, originals untouched, the library gets the copies with the user's data.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use library::db::Db;
use library::{photo_copy, reconcile, relocate};

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Env {
    dir: PathBuf,
    photos: PathBuf,
    db: Db,
    root: i64,
    _g: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Library with the root `photos`: `a/` holds the pair R.CR3 + R.JPG with R.xmp and the single J.jpg, `b/` one photo.
fn env() -> Env {
    let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("graineo-photo-copy-{}-{n}", std::process::id()));
    std::env::set_var("GRAINEO_DATA_DIR", dir.join("data"));
    std::env::set_var("GRAINEO_LIBRARY_JOURNAL", dir.join("data/journal"));
    std::env::set_var("GRAINEO_LIBRARY_SIDECARS", "0");
    let photos = dir.join("photos");
    for (name, text) in [("a/R.CR3", "raw data"), ("a/R.JPG", "\u{ff}camera jpeg"), ("a/R.xmp", "<x:xmpmeta xmlns:x='adobe:ns:meta/'/>"), ("a/J.jpg", "single"), ("b/O.jpg", "other")] {
        let p = photos.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(old).unwrap();
    }
    let db = Db::open(&dir.join("data/library.sqlite")).unwrap();
    let (root, _) = reconcile::add_root(&db, &photos, &|_| {}).unwrap();
    Env { dir, photos, db, root, _g: g }
}

impl Env {
    fn file(&self, rel: &str, name: &str) -> Option<i64> {
        self.db.conn.query_row("SELECT d.id FROM file d JOIN folder o ON o.id = d.folder WHERE o.root = ?1 AND o.path = ?2 AND d.name = ?3", rusqlite::params![self.root, rel, name], |r| r.get(0)).ok()
    }
    fn one<T: rusqlite::types::FromSql>(&self, sql: &str, id: i64) -> T {
        self.db.conn.query_row(sql, [id], |r| r.get(0)).unwrap()
    }
    fn dispose(&self) -> impl Fn(&[PathBuf], &Path) -> Result<(), String> + '_ {
        move |list: &[PathBuf], _root: &Path| {
            let bin = self.dir.join("trash");
            std::fs::create_dir_all(&bin).unwrap();
            list.iter().try_for_each(|p| std::fs::rename(p, bin.join(p.file_name().unwrap())).map_err(|e| e.to_string()))
        }
    }
    fn copy(&self, files: &[i64], to: &Path) -> Result<relocate::Operation, String> {
        let mut v = photo_copy::plan(&self.db, files, to, "Copy".into())?;
        relocate::execute_step(&self.db, &mut v, &self.dispose()).map(|_| v)
    }
    /// every file below `dir` with its content
    fn tree(&self, dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                out.extend(self.tree(&e.path()));
            } else {
                out.push((e.path(), std::fs::read(e.path()).unwrap()));
            }
        }
        out.sort();
        out
    }
}

/// Into a folder of the library: RAW, camera JPEG and XMP go together, the copy has stars, keywords, develop settings
/// and virtual copies of its own, the originals stay as they were; a sync afterwards changes nothing; ⌘Z puts the
/// copies into the trash and takes them out of the library.
#[test]
fn into_the_library_with_the_users_data_and_back() {
    let e = env();
    let raw = e.file("a/", "R.CR3").unwrap();
    let image: i64 = e.one("SELECT id FROM image WHERE file = ?1", raw);
    let c = &e.db.conn;
    c.execute("UPDATE image SET stars = 4, flag = 1, label = 2, caption = 'Text', rating_time = 1700000500, changed = 1700000500 WHERE id = ?1", [image]).unwrap();
    c.execute("INSERT INTO keyword(id, name) VALUES(77, 'Strand')", []).unwrap();
    c.execute("INSERT INTO image_keyword(image, keyword) VALUES(?1, 77)", [image]).unwrap();
    c.execute("INSERT INTO image(file, copy, stars) VALUES(?1, 'Kopie 1', 2)", [raw]).unwrap();
    for (copy, exposure) in [("", "0.5"), ("Kopie 1", "1.5")] {
        c.execute("INSERT INTO develop_state(file, copy, settings, settings_time) VALUES(?1, ?2, ?3, 1700000600)", rusqlite::params![raw, copy, format!("{{\"exposure\":{exposure}}}")]).unwrap();
        c.execute("INSERT INTO develop_step(file, copy, seq, time, kind, patch) VALUES(?1, ?2, 0, 1700000600, 'start', '{}')", rusqlite::params![raw, copy]).unwrap();
    }
    let before = e.tree(&e.photos.join("a"));
    let to = e.photos.join("b");
    let mut v = e.copy(&[raw], &to).unwrap();
    assert_eq!(e.tree(&e.photos.join("a")), before, "the originals are untouched");
    for name in ["R.CR3", "R.JPG", "R.xmp"] {
        assert_eq!(std::fs::read(to.join(name)).unwrap(), std::fs::read(e.photos.join("a").join(name)).unwrap());
    }
    assert!(!to.join("J.jpg").exists());
    let new = e.file("b/", "R.CR3").unwrap();
    assert!(new != raw && e.file("a/", "R.CR3") == Some(raw));
    assert!(e.file("b/", "R.JPG").is_some(), "the JPEG of the pair is a photo of its own as beside the original");
    let copy: i64 = e.one("SELECT id FROM image WHERE file = ?1 AND copy IS NULL", new);
    let marks: String = e.one("SELECT stars || ',' || flag || ',' || label || ',' || caption FROM image WHERE id = ?1", copy);
    assert_eq!(marks, "4,1,2,Text");
    assert_eq!(e.one::<i64>("SELECT keyword FROM image_keyword WHERE image = ?1", copy), 77);
    assert_eq!(e.one::<String>("SELECT group_concat(copy || settings, '|') FROM (SELECT copy, settings FROM develop_state WHERE file = ?1 ORDER BY copy)", new), "{\"exposure\":0.5}|Kopie 1{\"exposure\":1.5}");
    assert_eq!(e.one::<i64>("SELECT count(*) FROM develop_step WHERE file = ?1", new), 2);
    assert_eq!(e.one::<i64>("SELECT stars FROM image WHERE file = ?1 AND copy = 'Kopie 1'", new), 2);
    // changing the copy leaves the original alone
    let r = reconcile::reconcile(&e.db, None, &|_| {}).unwrap();
    assert_eq!((r.newly_added, r.missing, r.files_changed), (0, 0, 0), "the sync knows the copies");
    let rows: i64 = c.query_row("SELECT count(*) FROM file", [], |r| r.get(0)).unwrap();
    assert_eq!(relocate::journals().into_iter().find(|o| o.id == v.id).unwrap().changes, v.changes, "the journal keeps the operation");

    relocate::undo(&e.db, &mut v, &e.dispose()).unwrap();
    assert_eq!(e.tree(&e.photos.join("a")), before);
    assert!(e.file("b/", "R.CR3").is_none() && !to.join("R.CR3").exists() && !to.join("R.xmp").exists());
    assert_eq!(c.query_row("SELECT count(*) FROM file", [], |r| r.get::<_, i64>(0)).unwrap(), rows - 2);
    assert_eq!(std::fs::read(e.dir.join("trash/R.CR3")).unwrap(), b"raw data", "in the trash, not deleted");
    assert_eq!(e.one::<i64>("SELECT stars FROM image WHERE id = ?1", image), 4);
}

/// ⌘Z after work on a copy (in its file or in the library) is refused and changes nothing.
#[test]
fn undo_is_refused_once_a_copy_was_worked_on() {
    let e = env();
    let to = e.photos.join("b");
    let mut v = e.copy(&[e.file("a/", "J.jpg").unwrap()], &to).unwrap();
    let new = e.file("b/", "J.jpg").unwrap();
    e.db.conn.execute("UPDATE image SET stars = 5, changed = ?2, rating_time = ?2 WHERE file = ?1", [new, library::now() + 5]).unwrap();
    assert!(relocate::undo(&e.db, &mut v, &e.dispose()).is_err());
    assert!(to.join("J.jpg").exists() && e.file("b/", "J.jpg").is_some() && v.status == "done");
    e.db.conn.execute("UPDATE image SET changed = NULL, rating_time = NULL WHERE file = ?1", [new]).unwrap();
    std::fs::write(to.join("J.jpg"), "SINGLE").unwrap();
    std::fs::File::options().write(true).open(to.join("J.jpg")).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
    assert!(relocate::undo(&e.db, &mut v, &e.dispose()).is_err(), "overwritten with the same size");
    assert!(to.join("J.jpg").exists());
}

/// Outside the library, and in a folder left out of it: only files. A selection takes the copy, nothing else.
#[test]
fn what_the_library_takes_in() {
    let e = env();
    let j = e.file("a/", "J.jpg").unwrap();
    let count = || e.db.conn.query_row("SELECT count(*) FROM file", [], |r| r.get::<_, i64>(0)).unwrap();
    let n = count();
    let out = e.dir.join("elsewhere");
    std::fs::create_dir_all(&out).unwrap();
    let v = e.copy(&[j], &out).unwrap();
    assert!(v.changes.is_empty() && out.join("J.jpg").exists() && count() == n);

    let left = e.photos.join("left");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("x.jpg"), "x").unwrap();
    reconcile::reconcile(&e.db, None, &|_| {}).unwrap();
    library::manage::remove_folder(&e.db, e.root, "left/").unwrap();
    e.copy(&[j], &left).unwrap();
    reconcile::reconcile(&e.db, None, &|_| {}).unwrap();
    assert!(left.join("J.jpg").exists() && count() == n, "a folder left out stays out");

    let b = e.photos.join("b");
    library::manage::set_takes_new(&e.db, &b, false).unwrap();
    std::fs::write(b.join("not-chosen.jpg"), "n").unwrap();
    e.copy(&[j], &b).unwrap();
    reconcile::reconcile(&e.db, None, &|_| {}).unwrap();
    assert!(e.file("b/", "J.jpg").is_some() && e.file("b/", "not-chosen.jpg").is_none() && count() == n + 1);
}

/// A name taken at the target (photo or sidecar) refuses the whole copy before anything is written.
#[test]
fn a_taken_name_is_never_overwritten() {
    let e = env();
    let files = [e.file("a/", "J.jpg").unwrap(), e.file("a/", "R.CR3").unwrap()];
    let to = e.photos.join("b");
    std::fs::write(to.join("R.xmp"), "foreign").unwrap();
    let before = e.tree(&to);
    assert!(e.copy(&files, &to).is_err());
    assert_eq!(e.tree(&to), before);
    assert!(e.copy(&files, &e.photos.join("a")).is_err(), "into its own folder");
}

/// Cancelled in the middle, or failing at the last file: no copy, no half file, no row.
#[test]
fn cancel_and_failure_leave_nothing_behind() {
    let e = env();
    let files = [e.file("a/", "J.jpg").unwrap(), e.file("a/", "R.CR3").unwrap()];
    let to = e.photos.join("b");
    let before = e.tree(&to);
    let cancel = AtomicBool::new(false);
    let mut v = photo_copy::plan(&e.db, &files, &to, "Copy".into()).unwrap();
    let r = relocate::execute_with(&e.db, &mut v, Some(&cancel), &mut |done, _| cancel.store(done >= 2, Ordering::SeqCst), &e.dispose());
    assert_eq!(r.unwrap_err(), relocate::CANCELLED);
    assert_eq!(e.tree(&to), before);
    // a foreign file appears under the last name while the others are copied
    let mut v = photo_copy::plan(&e.db, &files, &to, "Copy".into()).unwrap();
    let last = v.steps.last().unwrap().by_key.clone();
    let r = relocate::execute_with(&e.db, &mut v, None, &mut |done, _| {
        if done == 1 {
            std::fs::write(&last, "foreign").unwrap();
        }
    }, &e.dispose());
    assert!(r.is_err());
    std::fs::remove_file(&last).unwrap();
    assert_eq!(e.tree(&to), before);
    assert!(e.file("b/", "J.jpg").is_none() && e.file("b/", "R.CR3").is_none());
}

/// Quit in the middle: the next start finishes the copy, rows included; a row the sync made meanwhile is taken over.
#[test]
fn an_interrupted_copy_goes_on_at_the_next_start() {
    let e = env();
    let j = e.file("a/", "J.jpg").unwrap();
    e.db.conn.execute("UPDATE image SET stars = 3 WHERE file = ?1", [j]).unwrap();
    let to = e.photos.join("b");
    let mut v = photo_copy::plan(&e.db, &[j, e.file("a/", "R.CR3").unwrap()], &to, "Copy".into()).unwrap();
    std::fs::copy(e.photos.join("a/J.jpg"), to.join("J.jpg")).unwrap();
    v.steps[0].finished = true;
    v.status = "running".into();
    v.save().unwrap();
    reconcile::reconcile(&e.db, None, &|_| {}).unwrap();
    let seen = e.file("b/", "J.jpg").unwrap();
    assert_eq!(relocate::resume(&e.db, &e.dispose()).len(), 1);
    assert_eq!(e.file("b/", "J.jpg"), Some(seen));
    assert_eq!(e.one::<i64>("SELECT stars FROM image WHERE file = ?1", seen), 3);
    assert!(e.file("b/", "R.CR3").is_some() && to.join("R.xmp").exists());
}

/// A volume that fills up while copying (needs a small one, e.g. a disk image: `GRAINEO_TEST_SMALL_VOLUME=<folder>`,
/// with less room than 30 MB): nothing stays there.
#[test]
#[ignore]
fn a_full_volume_leaves_nothing_behind() {
    let Some(small) = std::env::var_os("GRAINEO_TEST_SMALL_VOLUME").map(PathBuf::from) else { return };
    let e = env();
    for n in ["J.jpg", "R.CR3"] {
        std::fs::write(e.photos.join("a").join(n), vec![7u8; 15 << 20]).unwrap();
    }
    let files = [e.file("a/", "J.jpg").unwrap(), e.file("a/", "R.CR3").unwrap()];
    assert!(photo_copy::plan(&e.db, &files, &small, "Copy".into()).unwrap_err().contains("Platz"), "refused beforehand");
    // the room goes while copying: planned elsewhere, then pointed there
    let elsewhere = e.dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let mut v = photo_copy::plan(&e.db, &files, &elsewhere, "Copy".into()).unwrap();
    v.steps.iter_mut().for_each(|s| s.by_key = small.join(s.by_key.file_name().unwrap()));
    let error = relocate::execute_step(&e.db, &mut v, &e.dispose()).unwrap_err();
    eprintln!("full volume: {error}");
    let left: Vec<_> = std::fs::read_dir(&small).unwrap().flatten().map(|d| d.file_name()).filter(|n| !n.to_string_lossy().starts_with('.')).collect();
    assert!(left.is_empty(), "{left:?}");
}
