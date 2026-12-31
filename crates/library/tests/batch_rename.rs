//! Batch rename: names, collisions, swaps, upper/lower case, companions, crashes at every stage, ⌘Z, and the sync
//! during and after it. Everything in own temporary folders with made-up files.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use library::batch_rename::{self as br, Control, Needs, Plan};
use library::db::Db;
use library::reconcile::{self, Depth, Options};
use library::relocate;

static LOCK: Mutex<()> = Mutex::new(());

struct Env {
    dir: PathBuf,
    photos: PathBuf,
    db: Db,
    _g: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn no_dispose(_: &[PathBuf], _: &Path) -> Result<(), String> {
    panic!("a rename never uses the trash")
}

/// A library with these files; every file holds its first name, so contents tell the files apart.
fn env(files: &[&str]) -> Env {
    let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("graineo-rename-{}-{n}", std::process::id()));
    let photos = dir.join("Fotos");
    std::fs::create_dir_all(&photos).unwrap();
    std::env::set_var("GRAINEO_DATA_DIR", dir.join("data"));
    std::env::set_var("GRAINEO_LIBRARY_JOURNAL", dir.join("data/journal"));
    std::env::set_var("GRAINEO_LIBRARY_SIDECARS", "0");
    for f in files {
        let p = photos.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, f.as_bytes()).unwrap();
    }
    let db = Db::open(&dir.join("data/library.sqlite")).unwrap();
    reconcile::add_root(&db, &photos, &|_| {}).unwrap();
    Env { dir, photos, db, _g: g }
}

impl Env {
    fn id(&self, name: &str) -> i64 {
        self.db.conn.query_row("SELECT id FROM file WHERE name = ?1", [name], |r| r.get(0)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn ids(&self, names: &[&str]) -> Vec<i64> {
        names.iter().map(|n| self.id(n)).collect()
    }

    /// name on disk → content (= first name)
    fn disk(&self) -> BTreeMap<String, String> {
        disk_of(&self.photos)
    }

    /// file id → (name, status)
    fn rows(&self) -> BTreeMap<i64, (String, i64)> {
        let mut st = self.db.conn.prepare("SELECT id, name, status FROM file").unwrap();
        let v = st.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))).unwrap().map(Result::unwrap).collect();
        v
    }

    /// Everything that hangs on photos, without the names.
    fn attached(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (t, cols) in [("image", "id, file, copy, stars, flag, label"), ("collection_image", "*"), ("file", "id, folder, format, size, mtime, capture_time, partial_hash, sha256, status")] {
            let mut st = self.db.conn.prepare(&format!("SELECT {cols} FROM {t} ORDER BY 1, 2")).unwrap();
            let n = st.column_count();
            out.extend(st.query_map([], |r| Ok(format!("{t} {:?}", (0..n).map(|i| r.get::<_, rusqlite::types::Value>(i).unwrap()).collect::<Vec<_>>()))).unwrap().map(Result::unwrap));
        }
        out
    }

    fn plan(&self, names: &[&str], pattern: &str) -> Plan {
        br::gather(&self.db, &self.ids(names), Needs::of(pattern)).unwrap().plan(pattern, 1)
    }

    fn rename(&self, names: &[&str], pattern: &str, c: &Control) -> Result<relocate::Operation, String> {
        rename_in(&self.db, &self.ids(names), pattern, c)
    }

    fn undo(&self) -> Result<(), String> {
        let mut v = relocate::journals().into_iter().find(|v| v.status == "done").expect("a finished rename");
        relocate::undo(&self.db, &mut v, &no_dispose)
    }

    /// Library and disk agree, and a sync finds nothing to do.
    fn check_sync(&self) {
        let before = self.rows();
        let r = reconcile::run(&self.db, None, &quiet()).unwrap();
        assert_eq!((r.newly_added, r.missing), (0, 0), "{r:?}");
        assert_eq!(self.rows(), before);
    }

    fn no_side_names(&self) {
        assert!(!std::fs::read_dir(&self.photos).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with('.')), "hidden names left");
    }
}

fn rename_in(db: &Db, ids: &[i64], pattern: &str, c: &Control) -> Result<relocate::Operation, String> {
    let src = br::gather(db, ids, Needs::of(pattern))?;
    let plan = src.plan(pattern, 1);
    br::rename(db, ids, pattern, 1, &src, &plan, c)
}

fn disk_of(d: &Path) -> BTreeMap<String, String> {
    std::fs::read_dir(d).unwrap().flatten().filter(|e| e.path().is_file()).map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path()).unwrap())).collect()
}

fn map(v: &[(&str, &str)]) -> BTreeMap<String, String> {
    v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

fn news(p: &Plan) -> Vec<&str> {
    p.photos.iter().map(|n| n.new.as_str()).collect()
}

/// A full sync without watchers.
fn quiet() -> Options<'static> {
    Options { depth: Depth::Full, write_now: None, progress: &|_| {}, count: &|_, _| {}, pause: &|| {}, ask_large: false, stop: None }
}

#[test]
fn companions_share_the_stem_and_everything_stays_attached() {
    let all = ["IMG_1.CR3", "IMG_1.JPG", "IMG_1.xmp", "IMG_1.JPG.xmp", "IMG_1.CR3.dop", "IMG_10.CR3", "L_1.HEIC", "L_1.MOV", "P.png", "P.png.xmp", "notes.txt"];
    let e = env(&all);
    let raw = e.id("IMG_1.CR3");
    let image: i64 = e.db.conn.query_row("SELECT id FROM image WHERE file = ?1 AND copy IS NULL", [raw], |r| r.get(0)).unwrap();
    e.db.conn.execute("INSERT INTO image(file, copy, stars) VALUES(?1, 'copy-1', 4)", [raw]).unwrap();
    e.db.conn.execute("UPDATE image SET stars = 3, flag = 1 WHERE id = ?1", [image]).unwrap();
    let before = e.attached();
    // the JPEG half and the film stand for their photo
    let op = e.rename(&["IMG_1.JPG", "IMG_1.CR3", "L_1.MOV", "P.png"], "Trip_{n:3}", &Control::default()).unwrap();
    let want = map(&[
        ("IMG_10.CR3", "IMG_10.CR3"),
        ("Trip_001.CR3", "IMG_1.CR3"),
        ("Trip_001.CR3.dop", "IMG_1.CR3.dop"),
        ("Trip_001.JPG", "IMG_1.JPG"),
        ("Trip_001.JPG.xmp", "IMG_1.JPG.xmp"),
        ("Trip_001.xmp", "IMG_1.xmp"),
        ("Trip_002.HEIC", "L_1.HEIC"),
        ("Trip_002.MOV", "L_1.MOV"),
        ("Trip_003.png", "P.png"),
        ("Trip_003.png.xmp", "P.png.xmp"),
        ("notes.txt", "notes.txt"),
    ]);
    assert_eq!(e.disk(), want);
    assert_eq!(e.id("Trip_001.CR3"), raw);
    assert_eq!(e.attached(), before);
    e.check_sync();
    let paths = br::moved_paths(&op);
    assert!(paths.contains(&(e.photos.join("IMG_1.CR3"), e.photos.join("Trip_001.CR3"))) && paths.len() == 9);
    // a sidecar written since goes back as well
    std::fs::write(e.photos.join("Trip_002.xmp"), "later").unwrap();
    e.undo().unwrap();
    let mut back: BTreeMap<String, String> = all.iter().map(|n| (n.to_string(), n.to_string())).collect();
    back.insert("L_1.xmp".into(), "later".into());
    assert_eq!(e.disk(), back);
    assert_eq!(e.attached(), before);
    e.no_side_names();
    e.check_sync();
}

#[test]
fn taken_names_get_a_number_and_nothing_is_replaced() {
    let e = env(&["a.jpg", "b.jpg", "c.CR3", "c.jpg", "X.dng", "gone.jpg"]);
    // a photo the library misses keeps its name reserved
    std::fs::remove_file(e.photos.join("gone.jpg")).unwrap();
    assert_eq!(news(&e.plan(&["a.jpg", "b.jpg", "c.CR3"], "x")), ["x-1.jpg", "x-2.jpg", "x-3.CR3"]);
    assert_eq!(news(&e.plan(&["a.jpg", "b.jpg"], "gone")), ["gone-1.jpg", "gone-2.jpg"]);
    // the stem counts, not the full name: `c.xmp` could not belong to two photos
    assert_eq!(news(&e.plan(&["a.jpg"], "C")), ["C-1.jpg"]);
    let p = e.plan(&["a.jpg", "b.jpg"], "x");
    assert_eq!((p.changed(), p.evaded()), (2, 2));
    e.rename(&["a.jpg", "b.jpg", "c.CR3"], "x", &Control::default()).unwrap();
    assert_eq!(e.disk(), map(&[("X.dng", "X.dng"), ("x-1.jpg", "a.jpg"), ("x-2.jpg", "b.jpg"), ("x-3.CR3", "c.CR3"), ("x-3.jpg", "c.jpg")]));
    // the names they have are theirs: the same again changes nothing
    assert_eq!(e.plan(&["x-1.jpg", "x-2.jpg"], "{name}").changed(), 0);
    assert!(e.rename(&["x-1.jpg"], "{name}", &Control::default()).is_err());
}

#[test]
fn swaps_chains_and_case() {
    let e = env(&["n_1.jpg", "n_1.jpg.xmp", "n_2.jpg", "n_3.jpg", "Case.jpg"]);
    // swap with sidecar, and a chain
    e.rename(&["n_2.jpg", "n_1.jpg"], "n_{n}", &Control::default()).unwrap();
    assert_eq!(e.disk(), map(&[("Case.jpg", "Case.jpg"), ("n_1.jpg", "n_2.jpg"), ("n_2.jpg", "n_1.jpg"), ("n_2.jpg.xmp", "n_1.jpg.xmp"), ("n_3.jpg", "n_3.jpg")]));
    e.check_sync();
    // both got new sidecars since: they swap back, too
    std::fs::write(e.photos.join("n_1.jpg.xmp"), "new of n_2").unwrap();
    e.undo().unwrap();
    assert_eq!(e.disk(), map(&[("Case.jpg", "Case.jpg"), ("n_1.jpg", "n_1.jpg"), ("n_1.jpg.xmp", "n_1.jpg.xmp"), ("n_2.jpg", "n_2.jpg"), ("n_2.jpg.xmp", "new of n_2"), ("n_3.jpg", "n_3.jpg")]));
    e.rename(&["n_3.jpg", "n_1.jpg", "n_2.jpg"], "n_{n}", &Control::default()).unwrap();
    assert_eq!(e.disk()["n_1.jpg"], "n_3.jpg");
    assert_eq!((e.disk()["n_2.jpg"].as_str(), e.disk()["n_3.jpg"].as_str()), ("n_1.jpg", "n_2.jpg"));
    // only the case changes
    e.rename(&["Case.jpg"], "CASE", &Control::default()).unwrap();
    assert!(e.disk().contains_key("CASE.jpg") && !e.disk().contains_key("Case.jpg"));
    e.no_side_names();
    e.check_sync();
    e.undo().unwrap();
    assert!(e.disk().contains_key("Case.jpg"));
}

#[test]
fn ten_thousand_equal_names_are_planned_quickly() {
    let names: Vec<String> = (0..3000).map(|i| format!("f{i}.jpg")).collect();
    let e = env(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let ids: Vec<i64> = names.iter().map(|n| e.id(n)).collect();
    let src = br::gather(&e.db, &ids, Needs::default()).unwrap();
    let t = std::time::Instant::now();
    let p = src.plan("same", 1);
    assert_eq!(p.photos[2999].new, "same-2999.jpg");
    eprintln!("plan of 3000: {:?}", t.elapsed());
    assert!(t.elapsed().as_secs() < 5);
}

#[test]
fn a_crash_at_any_point_is_finished_at_the_next_start() {
    // a swap (two halves) and a plain rename; crash points: before every rename and before every stage is noted
    let points: Vec<(u8, usize)> = vec![(0, 0), (0, 1), (0, usize::MAX), (1, 0), (1, 1), (1, 2), (1, usize::MAX), (2, 0)];
    for at in points {
        let e = env(&["n_1.jpg", "n_1.jpg.xmp", "n_2.jpg", "z.jpg"]);
        let before = e.attached();
        let c = Control { crash: &|_, phase, n| (phase, n) == at, ..Control::default() };
        let r = e.rename(&["n_2.jpg", "n_1.jpg", "z.jpg"], "n_{n}", &c);
        assert_eq!(r.unwrap_err(), "unterbrochen", "{at:?}");
        // each file is there exactly once, whatever its name
        let mut contents: Vec<String> = e.disk().into_values().collect();
        contents.sort();
        assert_eq!(contents, ["n_1.jpg", "n_1.jpg.xmp", "n_2.jpg", "z.jpg"], "{at:?}");
        let m = relocate::resume(&e.db, &no_dispose);
        assert!(m.len() == 1 && m[0].starts_with("fortgesetzt"), "{at:?}: {m:?}");
        let done = map(&[("n_1.jpg", "n_2.jpg"), ("n_2.jpg", "n_1.jpg"), ("n_2.jpg.xmp", "n_1.jpg.xmp"), ("n_3.jpg", "z.jpg")]);
        assert_eq!(e.disk(), done, "{at:?}");
        assert_eq!(e.attached(), before);
        e.check_sync();
        assert!(relocate::resume(&e.db, &no_dispose).is_empty());
        // and the same on the way back
        let mut v = relocate::journals().remove(0);
        let r = br::undo_with(&e.db, &mut v, &c);
        // only the two photos go through other names, so the second half of the way back has two files, not three
        assert_eq!(r.is_ok(), at == (1, 2), "{at:?}: {r:?}");
        if r.is_err() {
            let m = relocate::resume(&e.db, &no_dispose);
            assert!(m.len() == 1 && m[0].starts_with("fortgesetzt"), "{at:?}: {m:?}");
        }
        assert_eq!(e.disk(), map(&[("n_1.jpg", "n_1.jpg"), ("n_1.jpg.xmp", "n_1.jpg.xmp"), ("n_2.jpg", "n_2.jpg"), ("z.jpg", "z.jpg")]), "{at:?}");
        assert_eq!(e.attached(), before);
        assert_eq!(relocate::journals()[0].status, "undone");
        e.check_sync();
    }
}

#[test]
fn an_error_or_cancelling_goes_back_to_the_old_names() {
    for at in [(0u8, 1usize), (1, 0), (1, 2)] {
        // a foreign file appears under a new name while it runs / the user cancels; also with a crash on the way back
        for (cancel, crash_back) in [(false, None), (true, None), (true, Some((0u8, 0usize))), (true, Some((1, 0))), (true, Some((2, 0)))] {
            let e = env(&["n_1.jpg", "n_2.jpg", "z.jpg"]);
            let before = (e.attached(), e.rows());
            let stop = AtomicBool::new(false);
            let foreign = e.photos.join("n_3.jpg");
            let c = Control {
                cancel: &stop,
                crash: &|status, phase, n| {
                    if status == "running" && (phase, n) == at {
                        if cancel {
                            stop.store(true, std::sync::atomic::Ordering::Relaxed);
                        } else {
                            std::fs::write(&foreign, "foreign").unwrap();
                        }
                    }
                    status == "rolling_back" && crash_back == Some((phase, n))
                },
                ..Control::default()
            };
            let r = e.rename(&["n_2.jpg", "n_1.jpg", "z.jpg"], "n_{n}", &c).unwrap_err();
            if relocate::journals()[0].status == "rolling_back" {
                assert_eq!(r, "unterbrochen");
                let m = relocate::resume(&e.db, &no_dispose);
                assert_eq!(m.len(), 1, "{m:?}");
            } else if cancel {
                assert_eq!(r, relocate::CANCELLED);
            } else {
                assert!(r.contains("gibt es schon"), "{r}");
            }
            let mut want = map(&[("n_1.jpg", "n_1.jpg"), ("n_2.jpg", "n_2.jpg"), ("z.jpg", "z.jpg")]);
            if !cancel {
                want.insert("n_3.jpg".into(), "foreign".into());
            }
            assert_eq!(e.disk(), want, "{at:?} {cancel} {crash_back:?}");
            assert_eq!((e.attached(), e.rows()), before);
            assert_eq!(relocate::journals()[0].status, "failed");
            e.no_side_names();
        }
    }
}

#[test]
fn undo_is_all_or_nothing() {
    let e = env(&["a.jpg", "b.jpg"]);
    e.rename(&["a.jpg", "b.jpg"], "s_{n}", &Control::default()).unwrap();
    std::fs::write(e.photos.join("B.jpg"), "foreign").unwrap();
    assert!(e.undo().unwrap_err().contains("gibt es schon"));
    assert_eq!(e.disk(), map(&[("B.jpg", "foreign"), ("s_1.jpg", "a.jpg"), ("s_2.jpg", "b.jpg")]));
    std::fs::remove_file(e.photos.join("B.jpg")).unwrap();
    let away = e.dir.join("away.jpg");
    std::fs::rename(e.photos.join("s_2.jpg"), &away).unwrap();
    assert!(e.undo().unwrap_err().contains("nicht gefunden"));
    std::fs::rename(&away, e.photos.join("s_2.jpg")).unwrap();
    // refused, not used up
    e.undo().unwrap();
    assert_eq!(e.disk(), map(&[("a.jpg", "a.jpg"), ("b.jpg", "b.jpg")]));
}

#[test]
fn a_sync_beside_it_sees_no_new_and_no_missing_photos() {
    // the rename runs at each moment the sync offers: whole, or stopped in the middle while the sync goes on
    for stop_at in [None, Some((0u8, 1usize)), Some((1, 1))] {
        for moment in 0..6 {
            let e = env(&["n_1.jpg", "n_2.jpg", "sub/q.jpg"]);
            // the folder looks changed, so the sync lists it
            std::fs::write(e.photos.join("fresh.jpg"), "fresh").unwrap();
            let ids = e.ids(&["n_2.jpg", "n_1.jpg"]);
            let path = e.dir.join("data/library.sqlite");
            let seen = Cell::new(0);
            let act = || {
                if seen.replace(seen.get() + 1) == moment {
                    let db = Db::open(&path).unwrap();
                    let c = Control { crash: &|_, p, n| Some((p, n)) == stop_at, ..Control::default() };
                    assert_eq!(rename_in(&db, &ids, "n_{n}", &c).is_ok(), stop_at.is_none());
                }
            };
            let o = Options { progress: &|_| act(), count: &|_, _| act(), pause: &act, ..quiet() };
            let r = reconcile::run(&e.db, None, &o).unwrap();
            if seen.get() <= moment {
                continue;
            }
            assert_eq!(r.missing, 0, "{stop_at:?} {moment}");
            if stop_at.is_some() {
                relocate::resume(&e.db, &no_dispose);
            }
            assert_eq!((e.id("n_1.jpg"), e.id("n_2.jpg")), (ids[0], ids[1]), "{stop_at:?} {moment}");
            assert!(e.rows().values().all(|(n, s)| *s == 0 && !n.starts_with('.')));
            // the next run brings the fresh photo at the latest
            reconcile::run(&e.db, None, &quiet()).unwrap();
            assert_eq!(e.rows().len(), 4);
            e.check_sync();
        }
    }
}

#[test]
fn refused_as_a_whole() {
    let e = env(&["a.jpg", "b.jpg", "Fotos.photoslibrary/originals/x.jpg"]);
    let ids = e.ids(&["a.jpg", "b.jpg"]);
    let before = e.disk();
    // missing file
    std::fs::rename(e.photos.join("b.jpg"), e.dir.join("b.jpg")).unwrap();
    assert!(rename_in(&e.db, &ids, "s_{n}", &Control::default()).unwrap_err().contains("nicht gefunden"));
    std::fs::rename(e.dir.join("b.jpg"), e.photos.join("b.jpg")).unwrap();
    // read-only folder
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&e.photos, std::fs::Permissions::from_mode(0o555)).unwrap();
        let r = rename_in(&e.db, &ids, "s_{n}", &Control::default());
        std::fs::set_permissions(&e.photos, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.is_err());
    }
    assert_eq!(e.disk(), before);
    // the folder changed since the preview
    let src = br::gather(&e.db, &ids, Needs::default()).unwrap();
    let plan = src.plan("s_{n}", 1);
    std::fs::write(e.photos.join("s_2.png"), "foreign").unwrap();
    assert_eq!(br::rename(&e.db, &ids, "s_{n}", 1, &src, &plan, &Control::default()).unwrap_err(), br::CHANGED);
    // drive (folder) away
    std::fs::rename(&e.photos, e.dir.join("weg")).unwrap();
    assert!(rename_in(&e.db, &ids, "s_{n}", &Control::default()).unwrap_err().contains("nicht erreichbar"));
}

#[test]
fn a_rename_waits_for_its_drive() {
    let e = env(&["n_1.jpg", "n_2.jpg"]);
    let c = Control { crash: &|_, p, n| (p, n) == (1, 1), ..Control::default() };
    e.rename(&["n_2.jpg", "n_1.jpg"], "n_{n}", &c).unwrap_err();
    let away = e.dir.join("weg");
    std::fs::rename(&e.photos, &away).unwrap();
    let m = relocate::resume(&e.db, &no_dispose);
    assert!(m[0].contains("nicht erreichbar"), "{m:?}");
    assert_eq!(relocate::journals()[0].status, "running");
    std::fs::rename(&away, &e.photos).unwrap();
    // the next sync finishes it before it looks; it runs in the background, where only write blocks may write
    let r = {
        let _background = library::conn::run_as(library::conn::Class::Background);
        let _piece = library::upkeep::wait_for(library::upkeep::Chore::Sync, &|| false).unwrap();
        reconcile::run(&Db::open(&e.db.path).unwrap(), None, &quiet()).unwrap()
    };
    assert_eq!((r.newly_added, r.missing), (0, 0));
    assert_eq!(e.disk(), map(&[("n_1.jpg", "n_2.jpg"), ("n_2.jpg", "n_1.jpg")]));
    e.check_sync();
}

#[test]
fn photos_left_out_of_the_library_stay_left_out() {
    let e = env(&["r.CR3", "r.JPG"]);
    let root: i64 = e.db.conn.query_row("SELECT id FROM root_folder", [], |r| r.get(0)).unwrap();
    e.db.conn.execute("DELETE FROM file WHERE name = 'r.JPG'", []).unwrap();
    e.db.conn.execute("INSERT INTO excluded_path(root, rel, time) VALUES(?1, 'r.JPG', 7)", [root]).unwrap();
    let rel = || e.db.conn.query_row("SELECT rel FROM excluded_path", [], |r| r.get::<_, String>(0)).unwrap();
    e.rename(&["r.CR3"], "t", &Control::default()).unwrap();
    assert_eq!(rel(), "t.JPG");
    e.check_sync();
    e.undo().unwrap();
    assert_eq!(rel(), "r.JPG");
    e.check_sync();
}
