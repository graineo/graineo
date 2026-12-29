//! A file overwritten in place gets new previews: noted by the sync in the library, so nothing depends on the view or
//! on the program running on; the old preview stays until the new one is there.

use library::db::Db;
use library::preview::{self, renew::{self, Renewed, Stale}, store::{self, Kind, Look, Mark, Space, Store}, Cache, Job};
use library::reconcile::{self, Depth, Options};
use std::path::{Path, PathBuf};

const OLD: [u8; 3] = [200, 30, 30];
const NEW: [u8; 3] = [30, 60, 200];

fn sync(db: &Db) {
    reconcile::run(db, None, &Options { depth: Depth::Full, write_now: Some(false), progress: &|_| {}, count: &|_, _| {}, pause: &|| {}, ask_large: false, stop: None }).unwrap();
}

/// `age`: seconds before a fixed time, so the time differs without waiting.
fn photo(path: &Path, colour: [u8; 3], age: u64) {
    image::RgbImage::from_pixel(1600, 1000, image::Rgb(colour)).save(path).unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 - age)).unwrap();
}

struct Lib {
    dir: PathBuf,
    photos: PathBuf,
    db: Db,
    cache: Cache,
}

fn lib(name: &str) -> Lib {
    let dir = std::env::temp_dir().join(format!("graineo-renew-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let photos = dir.join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    photo(&photos.join("a.jpg"), OLD, 100_000);
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    reconcile::add_root(&db, &photos, &|_| {}).unwrap();
    let cache = Cache::open(&dir.join("previews"));
    Lib { photos, db, cache, dir }
}

impl Lib {
    fn job(&self) -> Job {
        let (file, image, size, mtime): (i64, i64, i64, i64) = self.db.conn.query_row("SELECT d.id, i.id, d.size, d.mtime FROM file d JOIN image i ON i.file = d.id WHERE i.copy IS NULL", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        let path = self.photos.join("a.jpg");
        Job { file, key: preview::cache_key(&path.to_string_lossy(), size, mtime), path, format: "JPEG".into(), level: preview::small(), orientation: None, image, copy: false }
    }

    fn shows(&self, image: i64, kind: Kind) -> [u8; 3] {
        let (img, _) = self.cache.store().read(image, kind).expect("a preview is always there");
        let p = img.get_pixel(img.width() / 2, img.height() / 2).0;
        if p[0] > 128 { OLD } else { NEW }
    }
}

/// Develops by reading the file; tells which size was asked for.
fn renew_with(st: &Store, s: &Stale, asked: &std::cell::RefCell<Vec<u32>>) -> Result<Renewed, String> {
    let develop = |p: &Path, _: Option<&str>, level: u32| {
        asked.borrow_mut().push(level);
        image::open(p).map(|i| i.to_rgb8()).map_err(|e| e.to_string())
    };
    renew::renew(st, s, &renew::Developer { develop: &develop, settings: &|_| None })
}

/// Works through all notes as the app does. Returns the number of files looked at.
fn work(l: &Lib) -> usize {
    // the shooting data of a changed file are read again first (its orientation)
    assert!(renew::stale(&l.db).unwrap().0.is_empty(), "waits for the shooting data");
    library::metadata_reread::refresh_stale(&l.db, 100, &std::sync::atomic::AtomicBool::new(false)).unwrap();
    let (list, _) = renew::stale(&l.db).unwrap();
    let mut done = Vec::new();
    for s in &list {
        if let Ok(Renewed::Done(_)) = renew_with(&l.cache.store(), s, &Default::default()) {
            done.push(s.clone());
        }
    }
    renew::settle(&l.db, &done).unwrap();
    list.len()
}

fn notes(db: &Db) -> i64 {
    db.conn.query_row("SELECT count(*) FROM info WHERE name LIKE 'preview_renew:%'", [], |r| r.get(0)).unwrap()
}

#[test]
fn an_overwritten_file_gets_a_new_preview() {
    let l = lib("over");
    preview::ensure(&l.cache, &l.job()).unwrap();
    let image = l.job().image;
    library::exif::backfill(&l.db, 100, &std::sync::atomic::AtomicBool::new(false)).unwrap();
    photo(&l.photos.join("a.jpg"), NEW, 0);
    sync(&l.db);
    preview::ensure(&l.cache, &l.job()).unwrap();
    assert_eq!(l.shows(image, Kind::Small), OLD, "the old one stays until the new one is there");
    // quit before the renewal: the note is in the library
    let l = Lib { db: Db::open(&l.dir.join("library.sqlite")).unwrap(), ..l };
    sync(&l.db);
    assert_eq!(work(&l), 1);
    assert_eq!(l.shows(image, Kind::Small), NEW);
    assert_eq!(notes(&l.db), 0);
    let _ = std::fs::remove_dir_all(&l.dir);
}

#[test]
fn every_picture_keeps_its_look_and_virtual_copies_follow() {
    let l = lib("looks");
    let (original, st) = (l.job().image, l.cache.store());
    let file = l.job().file;
    l.db.conn.execute("INSERT INTO image(file, copy) VALUES(?1, 'Copy 1')", [file]).unwrap();
    let copy = l.db.conn.last_insert_rowid();
    let old = image::RgbImage::from_pixel(900, 600, image::Rgb(OLD));
    // the original: a camera picture in the grid, a developed offline copy; the copy: a developed grid preview
    assert!(st.write(original, Kind::Small, &old, &Mark::camera(None), Space::Force) == store::Written::Yes);
    assert!(st.write(original, Kind::Offline, &old, &Mark::developed_unknown(None), Space::Force) == store::Written::Yes);
    assert!(st.write(copy, Kind::Small, &old, &Mark::developed_unknown(None), Space::Force) == store::Written::Yes);
    photo(&l.photos.join("a.jpg"), NEW, 0);
    sync(&l.db);
    let (list, _) = renew::stale(&l.db).unwrap();
    let asked = Default::default();
    // edited while it is developed: nothing is written, the note stays
    let develop = |p: &Path, _: Option<&str>, _: u32| Ok(image::open(p).unwrap().to_rgb8());
    let time = std::cell::Cell::new(0);
    let edited = |_: Option<&str>| {
        time.set(time.get() + 1);
        Some(Some(time.get()))
    };
    assert_eq!(renew::renew(&st, &list[0], &renew::Developer { develop: &develop, settings: &edited }), Ok(Renewed::Again));
    assert_eq!(l.shows(original, Kind::Offline), OLD);
    assert_eq!(renew_with(&st, &list[0], &asked), Ok(Renewed::Done(vec![original, copy])));
    assert_eq!(*asked.borrow(), vec![preview::large(), preview::small()]);
    for (image, kind, look) in [(original, Kind::Small, Look::Camera), (original, Kind::Offline, Look::Developed), (copy, Kind::Small, Look::Developed)] {
        assert_eq!((l.shows(image, kind), st.mark(image, kind).unwrap().look), (NEW, look));
    }
    let _ = std::fs::remove_dir_all(&l.dir);
}

#[test]
fn an_unreadable_file_keeps_its_note_and_its_preview() {
    let l = lib("broken");
    preview::ensure(&l.cache, &l.job()).unwrap();
    let path = l.photos.join("a.jpg");
    std::fs::write(&path, b"\xFF\xD8 half written").unwrap();
    sync(&l.db);
    let (list, _) = renew::stale(&l.db).unwrap();
    assert!(renew_with(&l.cache.store(), &list[0], &Default::default()).is_err());
    assert_eq!(l.shows(l.job().image, Kind::Small), OLD);
    // complete now: a new state, a new note; the older one no longer removes it
    photo(&path, NEW, 0);
    sync(&l.db);
    renew::settle(&l.db, &list).unwrap();
    assert_eq!(notes(&l.db), 1);
    let (list, _) = renew::stale(&l.db).unwrap();
    assert!(matches!(renew_with(&l.cache.store(), &list[0], &Default::default()), Ok(Renewed::Done(_))));
    assert_eq!(l.shows(l.job().image, Kind::Small), NEW);
    // the drive is away: the note waits
    l.db.conn.execute("UPDATE file SET status = 2", []).unwrap();
    assert_eq!(renew::stale(&l.db).unwrap(), (Vec::new(), true));
    // removed from the library: nothing left behind
    l.db.conn.execute("DELETE FROM file", []).unwrap();
    renew::settle(&l.db, &[]).unwrap();
    assert_eq!(notes(&l.db), 0);
    let _ = std::fs::remove_dir_all(&l.dir);
}

#[test]
fn another_time_zone_is_no_other_picture() {
    let l = lib("clock");
    preview::ensure(&l.cache, &l.job()).unwrap();
    let path = l.photos.join("a.jpg");
    let st = l.cache.store();
    let set = |age: u64| std::fs::File::options().write(true).open(&path).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 - age)).unwrap();
    let sum = reconcile::partial_sum(&path).unwrap();
    l.db.conn.execute("UPDATE file SET partial_hash = ?1", [&sum]).unwrap();
    // FAT rounding: not even a note
    set(99_999);
    sync(&l.db);
    assert_eq!(notes(&l.db), 0);
    l.db.conn.execute("UPDATE file SET partial_hash = ?1", [&sum]).unwrap();
    set(99_999 - 3600);
    sync(&l.db);
    let (list, _) = renew::stale(&l.db).unwrap();
    assert_eq!(renew_with(&st, &list[0], &Default::default()), Ok(Renewed::Done(Vec::new())), "only the clock: nothing is made again");
    // a second change before it was looked at: the picture is made again
    set(5);
    sync(&l.db);
    let (list, _) = renew::stale(&l.db).unwrap();
    assert!(matches!(renew_with(&st, &list[0], &Default::default()), Ok(Renewed::Done(v)) if v.len() == 1));
    let _ = std::fs::remove_dir_all(&l.dir);
}
