//! A photo saved over in place is noticed from the system's report about the file, not only by the daily full sync.

use library::db::Db;
use library::overwritten::{self, Checked};
use library::reconcile::{self, Depth, Options};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

struct Lib {
    dir: PathBuf,
    photos: PathBuf,
    db: Db,
}

/// `ago`: how long ago the file was written.
fn write(path: &Path, bytes: &[u8], ago: Duration) {
    std::fs::write(path, bytes).unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - ago).unwrap();
}

const HOUR: Duration = Duration::from_secs(3600);
const MINUTE: Duration = Duration::from_secs(60);

fn lib(name: &str) -> Lib {
    let dir = std::env::temp_dir().join(format!("graineo-overwritten-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let photos = dir.join("Fotos/2024");
    std::fs::create_dir_all(&photos).unwrap();
    for n in ["a.jpg", "ü.jpg"] {
        write(&photos.join(n), b"\xFF\xD8x", HOUR);
    }
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    reconcile::add_root(&db, &dir.join("Fotos"), &|_| {}).unwrap();
    Lib { db, photos, dir }
}

impl Lib {
    fn size(&self, name: &str) -> i64 {
        self.db.conn.query_row("SELECT size FROM file WHERE name = ?1", [name], |r| r.get(0)).unwrap()
    }

    fn notes(&self) -> i64 {
        self.db.conn.query_row("SELECT count(*) FROM info WHERE name LIKE 'preview_renew:%'", [], |r| r.get(0)).unwrap()
    }

    fn check(&self, names: &[&str]) -> Checked {
        let paths: Vec<PathBuf> = names.iter().map(|n| self.photos.join(n)).collect();
        // as in the app: a background connection writes in blocks only
        let _background = library::conn::run_as(library::conn::Class::Background);
        overwritten::check(&self.db, &paths).unwrap()
    }
}

#[test]
fn a_reported_file_is_entered_and_noted_for_new_previews() {
    let l = lib("entered");
    write(&l.photos.join("a.jpg"), b"\xFF\xD8xxxxxx", MINUTE);
    write(&l.photos.join("ü.jpg"), b"\xFF\xD8xxxxxxx", MINUTE);
    // reported decomposed, as the system may do; a file the library does not know is left to the sync
    assert_eq!(l.check(&["a.jpg", "u\u{308}.jpg", "unknown.jpg"]), Checked { changed: 2, later: vec![] });
    assert_eq!((l.size("a.jpg"), l.size("ü.jpg"), l.notes()), (8, 9, 2));
    // reported again: nothing new
    assert_eq!(l.check(&["a.jpg", "ü.jpg"]), Checked::default());
    let _ = std::fs::remove_dir_all(&l.dir);
}

#[test]
fn a_file_still_being_written_is_asked_for_again() {
    let l = lib("writing");
    write(&l.photos.join("a.jpg"), b"\xFF\xD8xx", Duration::ZERO);
    assert_eq!(l.check(&["a.jpg"]), Checked { changed: 0, later: vec![l.photos.join("a.jpg")] });
    assert_eq!((l.size("a.jpg"), l.notes()), (3, 0), "the half file is not entered");
    write(&l.photos.join("a.jpg"), b"\xFF\xD8xxxxxx", MINUTE);
    assert_eq!(l.check(&["a.jpg"]).changed, 1);
    assert_eq!((l.size("a.jpg"), l.notes()), (8, 1));
    let _ = std::fs::remove_dir_all(&l.dir);
}

#[test]
fn an_unreachable_drive_and_our_own_writing_change_nothing() {
    let l = lib("nothing");
    let id: i64 = l.db.conn.query_row("SELECT id FROM file WHERE name = 'a.jpg'", [], |r| r.get(0)).unwrap();
    std::fs::rename(l.dir.join("Fotos"), l.dir.join("away")).unwrap();
    assert_eq!(l.check(&["a.jpg"]), Checked::default());
    std::fs::rename(l.dir.join("away"), l.dir.join("Fotos")).unwrap();
    let status: i64 = l.db.conn.query_row("SELECT status FROM file WHERE id = ?1", [id], |r| r.get(0)).unwrap();
    assert_eq!((status, l.notes()), (0, 0));
    // metadata about to be written into the JPEG: the writer enters the new state before the file has it
    l.db.conn.execute("INSERT INTO pending_embed_write(file, since) VALUES(?1, 0)", [id]).unwrap();
    l.db.conn.execute("UPDATE file SET size = 8 WHERE id = ?1", [id]).unwrap();
    assert_eq!(l.check(&["a.jpg"]), Checked { changed: 0, later: vec![l.photos.join("a.jpg")] });
    let mtime = std::fs::metadata(l.photos.join("a.jpg")).unwrap().modified().unwrap();
    write(&l.photos.join("a.jpg"), b"\xFF\xD8xxxxxx", mtime.elapsed().unwrap());
    let secs = std::fs::metadata(l.photos.join("a.jpg")).unwrap().modified().unwrap().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() as i64;
    l.db.conn.execute("UPDATE file SET mtime = ?2 WHERE id = ?1", [id, secs]).unwrap();
    l.db.conn.execute("DELETE FROM pending_embed_write", []).unwrap();
    assert_eq!(l.check(&["a.jpg"]), Checked::default());
    assert_eq!(l.notes(), 0);
    let _ = std::fs::remove_dir_all(&l.dir);
}

/// The whole way on this system: file saved over, reported below the folder as it was given (here through a link).
#[cfg(target_os = "macos")]
#[test]
fn the_system_reports_the_file_and_the_quick_sync_alone_misses_it() {
    let l = lib("reported");
    let link = l.dir.join("link");
    std::os::unix::fs::symlink(l.dir.join("Fotos"), &link).unwrap();
    let quick = || {
        reconcile::run(&l.db, None, &Options { depth: Depth::Quick, write_now: Some(false), progress: &|_| {}, count: &|_, _| {}, pause: &|| {}, ask_large: false, stop: None }).unwrap()
    };
    // folder times old enough to be trusted
    for d in [&l.dir.join("Fotos"), &l.photos] {
        std::fs::File::open(d).unwrap().set_modified(SystemTime::now() - HOUR).unwrap();
    }
    quick();
    let watcher = library::watch::Watcher::start_scan(&[link.clone()], 0.1).unwrap();
    write(&l.photos.join("a.jpg"), b"\xFF\xD8xxxxxx", MINUTE);
    quick();
    assert_eq!(l.size("a.jpg"), 3, "the quick sync does not see it");
    let wanted = link.join("2024/a.jpg");
    let end = std::time::Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    while !seen.contains(&wanted) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
        seen.extend(watcher.fetch().paths.into_iter().filter(|p| overwritten::concerns(p)));
    }
    assert!(seen.contains(&wanted), "{seen:?}");
    assert_eq!(l.check(&["a.jpg"]).changed, 1);
    assert_eq!(l.size("a.jpg"), 8);
    let _ = std::fs::remove_dir_all(&l.dir);
}
