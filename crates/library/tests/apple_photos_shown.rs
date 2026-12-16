//! Issue #47: while the Photos library is switched off, the counts read from the database (collections, keywords,
//! faces) leave out its photos; with it on (or `Shown::All`) they count every present photo.

use library::db::{Db, Shown};

fn temp_db(tag: &str) -> (std::path::PathBuf, Db) {
    let dir = std::env::temp_dir().join(format!("graineo-apple-shown-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    (dir, db)
}

/// Adds `n` photos in a new root folder of `origin`; returns their image IDs.
fn photos(db: &Db, path: &str, origin: &str, n: usize) -> Vec<i64> {
    db.conn.execute("INSERT INTO root_folder(path, name, origin) VALUES(?1, 'x', ?2)", [path, origin]).unwrap();
    let root = db.conn.last_insert_rowid();
    db.conn.execute("INSERT INTO folder(root, path) VALUES(?1, '')", [root]).unwrap();
    let folder = db.conn.last_insert_rowid();
    let mut ids = Vec::with_capacity(n);
    for i in 0..n {
        db.conn.execute("INSERT INTO file(folder, name, format, status) VALUES(?1, ?2, 'JPG', 0)", (folder, format!("p{i}.jpg"))).unwrap();
        let f = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO image(file) VALUES(?1)", [f]).unwrap();
        ids.push(db.conn.last_insert_rowid());
    }
    ids
}

#[test]
fn counts_without_apple_photos() {
    let (dir, db) = temp_db("small");
    let own = photos(&db, "/own/", "own", 3);
    let apple = photos(&db, "/apple/", library::apple_photos::ORIGIN, 2);
    let both = db.create_collection("Both").unwrap();
    db.add_to_collection(both, &[own.clone(), apple.clone()].concat()).unwrap();
    db.conn.execute("INSERT INTO keyword(name) VALUES('Tree')", []).unwrap();
    let kw = db.conn.last_insert_rowid();
    for b in [own[0], apple[0], apple[1]] {
        db.conn.execute("INSERT INTO image_keyword(image, keyword) VALUES(?1, ?2)", [b, kw]).unwrap();
    }
    for b in [own[1], apple[0]] {
        db.conn.execute("INSERT INTO face(image, x, y, w, h, source) VALUES(?1, 0, 0, 0.1, 0.1, 'graineo')", [b]).unwrap();
    }
    let count = |shown| db.collections_shown(shown).unwrap().into_iter().find(|c| c.id == both).unwrap().count;
    let kw_count = |shown| db.keywords_shown(shown).unwrap().into_iter().find(|k| k.id == kw).unwrap().count;
    let faces = |shown| library::face_index::load_shown(&db.conn, shown).unwrap().faces.len();
    assert_eq!([count(Shown::All), count(Shown::WithoutApplePhotos)], [5, 3]);
    assert_eq!([kw_count(Shown::All), kw_count(Shown::WithoutApplePhotos)], [3, 1]);
    assert_eq!([faces(Shown::All), faces(Shown::WithoutApplePhotos)], [2, 1]);
    // the setting decides: on = all, off = without
    assert_eq!(count(Shown::apple_photos(true)), 5);
    assert_eq!(count(Shown::apple_photos(false)), 3);
    // the plain reads stay "all"
    assert_eq!(db.collections().unwrap().into_iter().find(|c| c.id == both).unwrap().count, 5);
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 100 000 photos (half from the Photos library) in one collection: leaving them out costs no more than counting all.
#[test]
fn counts_without_apple_photos_large() {
    let (dir, db) = temp_db("large");
    db.conn.execute_batch("BEGIN").unwrap();
    let own = photos(&db, "/own/", "own", 50_000);
    let apple = photos(&db, "/apple/", library::apple_photos::ORIGIN, 50_000);
    db.conn.execute_batch("COMMIT").unwrap();
    let all = db.create_collection("All").unwrap();
    db.add_to_collection(all, &[own, apple].concat()).unwrap();
    let time = |shown| {
        let t = std::time::Instant::now();
        let n = db.collections_shown(shown).unwrap().into_iter().find(|c| c.id == all).unwrap().count;
        (n, t.elapsed())
    };
    let _ = time(Shown::All); // warm the page cache
    let (n_all, t_all) = time(Shown::All);
    let (n_without, t_without) = time(Shown::WithoutApplePhotos);
    eprintln!("collections_shown 100 000: all {t_all:?}, without Photos library {t_without:?}");
    assert_eq!((n_all, n_without), (100_000, 50_000));
    assert!(t_without < t_all * 3 + std::time::Duration::from_millis(50), "{t_without:?} vs {t_all:?}");
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
