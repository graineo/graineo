//! Tests of the folder model: merging nested root folders, moving into a folder outside the library, removing a nested
//! root folder, Lightroom folders like own ones, the notice for selections, content twins, "Zuletzt importiert" and the
//! migration of a library in the state the user had (schema 20, `roots.json` of 02.12.2026).

use super::*;
use crate::reconcile::{add_folder, reconcile};

fn base(name: &str) -> PathBuf {
    let b = std::env::temp_dir().join(format!("graineo-folder-model-{name}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&b).unwrap();
    b
}

fn photo(p: &Path, content: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

fn slash(p: &Path) -> String {
    format!("{}/", crate::nfc(&p.to_string_lossy()))
}

/// Present photos of the library below `dir`, relative to it, sorted.
fn present_below(db: &Db, dir: &Path) -> Vec<String> {
    let top = slash(dir);
    let mut st = db.conn.prepare("SELECT r.path || o.path || d.name FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder r ON r.id = o.root WHERE d.status = 0").unwrap();
    let mut v: Vec<String> = st.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).filter_map(|p| p.strip_prefix(&top).map(str::to_string)).collect();
    v.sort();
    v
}

fn image_of(db: &Db, path: &Path) -> i64 {
    db.image_to_path(path).unwrap_or_else(|| panic!("{} not in the library", path.display()))
}

fn own_root(db: &Db, dir: &Path) -> i64 {
    let id = db.create_root(&slash(dir), &dir.file_name().unwrap().to_string_lossy(), "own", None).unwrap();
    db.create_folder(id, "", None).unwrap();
    reconcile(db, Some(id), &|_| {}).unwrap();
    id
}

#[test]
fn adding_a_parent_merges_nested_roots_with_their_ids() {
    let b = base("merge");
    let top = b.join("Fotos");
    photo(&top.join("inner/a.jpg"), b"a");
    photo(&top.join("inner/sub/b.jpg"), b"bb");
    photo(&top.join("c.jpg"), b"ccc");
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let inner = own_root(&db, &top.join("inner"));
    let a = image_of(&db, &top.join("inner/a.jpg"));
    db.conn.execute("UPDATE image SET stars = 4 WHERE id = ?1", [a]).unwrap();
    // a photo excluded in the inner root folder stays excluded after the merge
    db.conn.execute("INSERT INTO excluded_path(root, rel, time) VALUES(?1, 'sub/x.jpg', 0)", [inner]).unwrap();
    photo(&top.join("inner/sub/x.jpg"), b"x");
    let (outer, _, s) = add_folder(&db, &top, &|_| {}).unwrap();
    assert_eq!(s.new, 1, "only c.jpg is new");
    let roots = db.roots().unwrap();
    assert_eq!(roots.len(), 1, "merged: {roots:?}");
    assert_eq!(roots[0].id, outer);
    assert_eq!(image_of(&db, &top.join("inner/a.jpg")), a, "same image id");
    assert_eq!(db.conn.query_row("SELECT stars FROM image WHERE id = ?1", [a], |r| r.get::<_, i64>(0)).unwrap(), 4, "rating kept");
    assert!(crate::manage::exclusions(&db.conn, outer).contains("inner/sub/x.jpg"), "exclusion moved along");
    reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &top), ["c.jpg", "inner/a.jpg", "inner/sub/b.jpg"]);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn moving_into_an_excluded_folder_takes_in_only_the_moved_photo() {
    let b = base("p6");
    let top = b.join("Downloads");
    photo(&top.join("keep.jpg"), b"k");
    photo(&top.join("Archiv/old1.jpg"), b"o1");
    photo(&top.join("Archiv/deep/old2.jpg"), b"o2");
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let root = own_root(&db, &top);
    // "Archiv" removed from the library
    crate::manage::remove_folder(&db, root, "Archiv/").unwrap();
    assert_eq!(present_below(&db, &top), ["keep.jpg"]);
    // the photo is moved there (the file first, then the library, as `relocate` does)
    std::fs::rename(top.join("keep.jpg"), top.join("Archiv/keep.jpg")).unwrap();
    let file: i64 = db.conn.query_row("SELECT d.id FROM file d WHERE d.name = 'keep.jpg'", [], |r| r.get(0)).unwrap();
    let target = db.ensure_folder(root, "Archiv/").unwrap();
    db.conn.execute("UPDATE file SET folder = ?2 WHERE id = ?1", params![file, target]).unwrap();
    admit_moved(&db.conn, root, "Archiv/", file).unwrap();
    reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &top), ["Archiv/keep.jpg"], "neither old1 nor old2 come in");
    assert!(selection_folders(&db).contains(&(root, "Archiv/".to_string())), "Archiv is a selection now");
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn a_removed_nested_root_folder_never_comes_back() {
    let b = base("f9");
    let top = b.join("Fotos");
    photo(&top.join("a.jpg"), b"a");
    photo(&top.join("lr/b.jpg"), b"b");
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    // a Lightroom root folder inside an own one (never merged)
    let lr = db.create_root(&slash(&top.join("lr")), "lr", "lightroom", Some(7)).unwrap();
    db.create_folder(lr, "", None).unwrap();
    let outer = own_root(&db, &top);
    reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &top), ["a.jpg", "lr/b.jpg"]);
    assert_eq!(db.roots().unwrap().len(), 2, "a Lightroom root folder is not merged");
    crate::manage::remove_folder(&db, lr, "").unwrap();
    reconcile(&db, None, &|_| {}).unwrap();
    reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &top), ["a.jpg"], "the removed folder stays out");
    assert!(crate::manage::exclusions(&db.conn, outer).contains("lr/"));
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn lightroom_root_folders_take_in_new_subfolders() {
    let b = base("f8");
    let top = b.join("LR");
    photo(&top.join("2024/a.jpg"), b"a");
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let lr = db.create_root(&slash(&top), "LR", "lightroom", Some(3)).unwrap();
    db.create_folder(lr, "", None).unwrap();
    db.create_folder(lr, "2024/", None).unwrap();
    reconcile(&db, None, &|_| {}).unwrap();
    photo(&top.join("2025/new.jpg"), b"n");
    photo(&top.join("2024/later/deep.jpg"), b"d");
    let r = reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &top), ["2024/a.jpg", "2024/later/deep.jpg", "2025/new.jpg"]);
    assert!(r.unknown_folders.is_empty(), "{:?}", r.unknown_folders);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn new_files_in_a_selection_are_reported_once() {
    let b = base("f4");
    let top = b.join("Downloads");
    photo(&top.join("chosen.jpg"), b"c");
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let root = own_root(&db, &top);
    db.conn.execute("INSERT INTO excluded_path(root, rel, time) VALUES(?1, '*', 0)", [root]).unwrap();
    photo(&top.join("new1.jpg"), b"1");
    photo(&top.join("new2.jpg"), b"2");
    let r = reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(r.selection_notice.values().copied().collect::<Vec<_>>(), [2]);
    assert_eq!(present_below(&db, &top), ["chosen.jpg"], "nothing new comes in");
    let r = reconcile(&db, None, &|_| {}).unwrap();
    assert!(r.selection_notice.is_empty(), "reported once: {:?}", r.selection_notice);
    photo(&top.join("new3.jpg"), b"3");
    let r = reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(r.selection_notice.values().copied().collect::<Vec<_>>(), [3], "a further file is reported again");
    // preview for "Ganzen Ordner aufnehmen", then taking it in
    assert!(partly_in(&db, &top));
    assert_eq!(whole_folder_preview(&db, &top).unwrap(), Preview { photos: 3, folders: 1 });
    add_folder(&db, &top, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &top).len(), 4);
    assert!(!partly_in(&db, &top));
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn twins_are_taken_in_and_named() {
    let b = base("f5");
    let lib = b.join("Bibliothek");
    let other = b.join("Kopie");
    let content = vec![7u8; 200_000];
    photo(&lib.join("orig.jpg"), &content);
    photo(&other.join("copy.jpg"), &content);
    photo(&other.join("own.jpg"), &[8u8; 200_000]);
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    own_root(&db, &lib);
    let (_, _, s) = add_folder(&db, &other, &|_| {}).unwrap();
    assert_eq!(s.new, 2, "taken in all the same");
    assert_eq!(s.twins.new, [image_of(&db, &other.join("copy.jpg"))]);
    assert_eq!(s.twins.others, [image_of(&db, &lib.join("orig.jpg"))]);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn known_by_content_finds_copies_outside_the_library() {
    let b = base("f5b");
    let lib = b.join("Bibliothek");
    let content = vec![7u8; 200_000];
    photo(&lib.join("orig.jpg"), &content);
    photo(&b.join("src/copy.jpg"), &content);
    photo(&b.join("src/own.jpg"), &[8u8; 200_000]);
    photo(&b.join("src/small.jpg"), b"x");
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    own_root(&db, &lib);
    let files = vec![(b.join("src/copy.jpg"), 200_000), (b.join("src/own.jpg"), 200_000), (b.join("src/small.jpg"), 1)];
    let known = known_by_content(&db, &files);
    assert_eq!(known, HashSet::from([b.join("src/copy.jpg")]));
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn plus_counts_as_last_import() {
    let b = base("f6");
    let top = b.join("Neu");
    photo(&top.join("a.jpg"), b"a");
    photo(&top.join("sub/b.jpg"), b"b");
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let (_, r, _) = add_folder(&db, &top, &|_| {}).unwrap();
    assert_eq!(db.last_import(), Some(r.run));
    // a silent sync bringing a new photo does not replace it
    photo(&top.join("c.jpg"), b"c");
    reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(db.last_import(), Some(r.run));
    let _ = std::fs::remove_dir_all(&b);
}

/// The library of the user on 02.12.2026 (test library, `roots.json`): `~/Downloads` an own root folder partly added
/// (markers '*' and '+', 23 photos admitted, the siblings excluded), `graineo testimages` added below it with "+" (run
/// 92, kind 'root_folder'), `hdr-testreihen` and `Sigma-Testbilder` own root folders inside Downloads (the latter also
/// excluded there), `~/Pictures/2026/2026-08-14` an own root folder with '+' (run 70, import window). Schema 20 → 21.
/// The state of the user's test library on 02.12.2026 at schema 20, photos below `home`, library at `path`. Returns
/// (run 70, run 92, a rated photo of hdr-testreihen).
fn user_state(home: &Path, path: &Path) -> (i64, i64, i64) {
    let downloads = home.join("Downloads");
    let testimages = downloads.join("graineo testimages");
    let hdr = testimages.join("hdr-testreihen");
    let sigma = downloads.join("Sigma-Testbilder");
    let day = home.join("Pictures/2026/2026-08-14");
    let mut n = 0u32;
    let mut put = |p: PathBuf| {
        n += 1;
        photo(&p, format!("photo {n}").as_bytes());
    };
    for i in 0..23 {
        put(downloads.join(format!("SigmaFP2_FP_{i:02}.DNG")));
    }
    for i in 0..10 {
        put(downloads.join(format!("left{i}.jpg")));
    }
    put(downloads.join("Archiv/private.jpg"));
    for i in 0..252 {
        put(testimages.join(format!("set{}/t{i:03}.jpg", i % 9)));
    }
    for i in 0..42 {
        put(hdr.join(format!("reihe{}/h{i:02}.jpg", i % 3)));
    }
    for i in 0..64 {
        put(sigma.join(format!("s{i:02}.X3F")));
    }
    for i in 0..99 {
        put(day.join(format!("IMG_{i:04}.JPG")));
    }
    let (run70, run92, rated);
    {
        let db = Db::open(path).unwrap();
        // Downloads: 23 photos chosen in "Ansehen"
        let dl = db.create_root(&slash(&downloads), "Downloads", "own", None).unwrap();
        db.create_folder(dl, "", None).unwrap();
        for rel in ["*", "+", "Archiv/", "graineo testimages/", "Sigma-Testbilder/"].into_iter().map(String::from).chain((0..10).map(|i| format!("left{i}.jpg"))) {
            db.conn.execute("INSERT INTO excluded_path(root, rel, time) VALUES(?1, ?2, 0)", params![dl, rel]).unwrap();
        }
        let admit: HashSet<String> = (0..23).map(|i| crate::nfc(&downloads.join(format!("SigmaFP2_FP_{i:02}.DNG")).to_string_lossy())).collect();
        crate::reconcile::reconcile_admitting(&db, Some(dl), &admit, &|_| {}).unwrap();
        // the nested root folders, added before
        own_root(&db, &hdr);
        own_root(&db, &sigma);
        rated = image_of(&db, &hdr.join("reihe0/h00.jpg"));
        db.conn.execute("UPDATE image SET stars = 5, flag = 1 WHERE id = ?1", [rated]).unwrap();
        // 2026-08-14 through the import window: '+' on its root
        let d = db.create_root(&slash(&day), "2026-08-14", "own", None).unwrap();
        db.create_folder(d, "", None).unwrap();
        db.conn.execute("INSERT INTO excluded_path(root, rel, time) VALUES(?1, '+', 0)", [d]).unwrap();
        let r = reconcile(&db, Some(d), &|_| {}).unwrap();
        db.mark_run(r.run, "folder").unwrap();
        run70 = r.run;
        // "+" on graineo testimages as 1.8.0-test.5 did it: opened inside Downloads, run marked 'root_folder', the
        // nested root folder hdr-testreihen left as it was
        db.conn.execute("DELETE FROM excluded_path WHERE root = ?1 AND rel = 'graineo testimages/'", [dl]).unwrap();
        for k in 0..9 {
            crate::reconcile::enter_folder_chain(&db.conn, dl, &format!("graineo testimages/set{k}/")).unwrap();
        }
        let r = reconcile(&db, Some(dl), &|_| {}).unwrap();
        db.mark_run(r.run, "root_folder").unwrap();
        run92 = r.run;
        assert_eq!(db.conn.query_row("SELECT count(*) FROM image WHERE run = ?1", [run92], |r| r.get::<_, i64>(0)).unwrap(), 252);
        assert_eq!(db.last_import(), Some(run70), "before: run 70 is the last import");
        assert_eq!(db.roots().unwrap().len(), 4);
        db.conn.pragma_update(None, "user_version", 20).unwrap();
    }
    (run70, run92, rated)
}

/// Not a check: writes the user's state (schema 20) for the screenshots before/after the migration into
/// `GRAINEO_FOLDER_MODEL_STATE` (photos in `<dir>/home`, library in `<dir>/data/library.sqlite`).
#[test]
#[ignore]
fn write_user_state_for_screenshots() {
    let Some(dir) = std::env::var_os("GRAINEO_FOLDER_MODEL_STATE").map(PathBuf::from) else { return };
    std::fs::create_dir_all(dir.join("data")).unwrap();
    user_state(&dir.join("home"), &dir.join("data/library.sqlite"));
}

#[test]
fn migration_of_the_user_state() {
    let b = base("migration");
    let home = b.join("home");
    let downloads = home.join("Downloads");
    let testimages = downloads.join("graineo testimages");
    let hdr = testimages.join("hdr-testreihen");
    let day = home.join("Pictures/2026/2026-08-14");
    let path = b.join("library.sqlite");
    let (run70, run92, rated) = user_state(&home, &path);
    let _ = run70;
    let db = Db::open(&path).unwrap();
    assert_eq!(db.conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0)).unwrap(), crate::db::VERSION);
    assert!(path.parent().unwrap().join(format!("backups/library-before-schema-{}.sqlite", crate::db::VERSION)).exists(), "backup before the migration");
    // nested root folders merged; Downloads and 2026-08-14 remain
    let mut names: Vec<String> = db.roots().unwrap().into_iter().map(|r| r.name).collect();
    names.sort();
    assert_eq!(names, ["2026-08-14", "Downloads"]);
    let dl = db.roots().unwrap().into_iter().find(|r| r.name == "Downloads").unwrap().id;
    // no "+" anywhere
    let plus: i64 = db.conn.query_row("SELECT count(*) FROM excluded_path WHERE rel = '+' OR rel LIKE '%/+'", [], |r| r.get(0)).unwrap();
    assert_eq!(plus, 0);
    // Downloads: a selection with its 23 photos; graineo testimages whole with every subfolder; hdr-testreihen below it;
    // Sigma-Testbilder no longer excluded
    let sel = selection_folders(&db);
    assert!(sel.contains(&(dl, String::new())), "Downloads is a selection");
    assert!(!sel.iter().any(|(_, r)| r.starts_with("graineo testimages/") || r.starts_with("Sigma-Testbilder/")), "{sel:?}");
    let ex = crate::manage::exclusions(&db.conn, dl);
    assert!(!ex.contains("Sigma-Testbilder/") && ex.contains("Archiv/"), "{ex:?}");
    let all = present_below(&db, &downloads);
    assert_eq!(all.iter().filter(|p| !p.contains('/')).count(), 23, "the 23 chosen photos directly in Downloads");
    assert_eq!(all.iter().filter(|p| p.starts_with("graineo testimages/") && !p.starts_with("graineo testimages/hdr-testreihen/")).count(), 252);
    assert_eq!(all.iter().filter(|p| p.starts_with("graineo testimages/hdr-testreihen/")).count(), 42);
    assert_eq!(all.iter().filter(|p| p.starts_with("Sigma-Testbilder/")).count(), 64);
    assert_eq!(image_of(&db, &hdr.join("reihe0/h00.jpg")), rated, "same image id after the merge");
    assert_eq!(db.conn.query_row("SELECT stars FROM image WHERE id = ?1", [rated], |r| r.get::<_, i64>(0)).unwrap(), 5, "rating kept");
    // "Zuletzt importiert": the run of "+" with its 252 photos
    assert_eq!(db.last_import(), Some(run92));
    assert_eq!(db.conn.query_row("SELECT count(*) FROM image WHERE run = ?1", [run92], |r| r.get::<_, i64>(0)).unwrap(), 252);
    // the syncs afterwards: nothing lost, nothing twice, nothing private comes in; 2026-08-14 takes in a new subfolder
    photo(&day.join("Auswahl/neu.jpg"), b"new subfolder");
    photo(&testimages.join("set0/later/neu.jpg"), b"new below graineo testimages");
    photo(&downloads.join("neu.jpg"), b"new in the selection");
    let r = reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(r.missing, 0);
    assert_eq!(r.newly_added, 2, "{:?}", r.json());
    assert_eq!(r.selection_notice.values().copied().collect::<Vec<_>>(), [1]);
    let total: i64 = db.conn.query_row("SELECT count(*) FROM file WHERE status = 0", [], |r| r.get(0)).unwrap();
    assert_eq!(total, 23 + 252 + 42 + 64 + 99 + 2);
    let distinct: i64 = db.conn.query_row("SELECT count(DISTINCT r.path || o.path || d.name) FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder r ON r.id = o.root", [], |r| r.get(0)).unwrap();
    assert_eq!(distinct, total, "no photo twice");
    drop(db);
    // opening again changes nothing
    let db = Db::open(&path).unwrap();
    assert_eq!(db.roots().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(&b);
}

/// Lightroom import: its root folder behaves like an own one (F8: a new subfolder comes in with the sync), the import
/// is no "Zuletzt importiert" (F6), and an own folder added around it shows the Lightroom root folder once, below it.
#[test]
fn lightroom_import_and_own_folder_around_it() {
    let b = base("lr");
    let photos = b.join("Bilder/LR");
    photo(&photos.join("2024/IMG_1.JPG"), b"one");
    let cat = b.join("Katalog.lrcat");
    {
        let c = rusqlite::Connection::open(&cat).unwrap();
        c.execute_batch(include_str!("../tests/catalog-schema.sql")).unwrap();
        c.execute("INSERT INTO AgLibraryRootFolder(id_local,id_global,absolutePath,name) VALUES(1,'r1',?1,'LR')", [slash(&photos)]).unwrap();
        c.execute("INSERT INTO AgLibraryFolder(id_local,id_global,rootFolder,pathFromRoot) VALUES(10,'f10',1,'2024/')", []).unwrap();
        c.execute("INSERT INTO AgLibraryFile(id_local,id_global,folder,baseName,extension,idx_filename,originalFilename) VALUES(100,'d100',10,'IMG_1','JPG','IMG_1.JPG','IMG_1.JPG')", []).unwrap();
        c.execute("INSERT INTO Adobe_images(id_local,id_global,rootFile,rating,pick,captureTime,orientation,fileFormat) VALUES(1000,'i1000',100,3,0,'2024-05-11T14:03:22','AB','JPG')", []).unwrap();
    }
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    crate::lightroom::import(&db, &cat, &|_| {}).unwrap();
    reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &photos), ["2024/IMG_1.JPG"]);
    assert_eq!(db.last_import(), None, "the Lightroom takeover is no import");
    photo(&photos.join("2025/neu.jpg"), b"new");
    reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &photos), ["2024/IMG_1.JPG", "2025/neu.jpg"], "a new folder in a Lightroom root folder comes in");
    // "+" on the parent: an own root folder around the Lightroom one; the Lightroom one stays (not merged), nothing twice
    photo(&b.join("Bilder/eigen.jpg"), b"own");
    let (_, r, s) = add_folder(&db, &b.join("Bilder"), &|_| {}).unwrap();
    assert_eq!(s.new, 1);
    assert_eq!(db.last_import(), Some(r.run));
    assert_eq!(db.roots().unwrap().len(), 2);
    assert_eq!(present_below(&db, &b.join("Bilder")), ["LR/2024/IMG_1.JPG", "LR/2025/neu.jpg", "eigen.jpg"]);
    // the Lightroom import again: nothing doubled, still no import
    crate::lightroom::import(&db, &cat, &|_| {}).unwrap();
    reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &b.join("Bilder")).len(), 3);
    assert_eq!(db.last_import(), Some(r.run));
    let _ = std::fs::remove_dir_all(&b);
}

/// Many new photos of one size, checksums partly missing on both sides: every twin found, every missing checksum
/// stored once (one query per size, one transaction, not one per pair).
#[test]
fn twins_among_many_files_of_one_size() {
    let b = base("twins-many");
    let lib = b.join("Bibliothek");
    let other = b.join("Neu");
    for i in 0..30u8 {
        photo(&lib.join(format!("a{i}.jpg")), &[i; 70_000]);
    }
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    own_root(&db, &lib);
    // stored checksums for half of the library (as a sync leaves them), none for the rest
    db.conn.execute("UPDATE file SET partial_hash = NULL", []).unwrap();
    for i in (0..30u8).step_by(2) {
        let p = lib.join(format!("a{i}.jpg"));
        db.conn.execute("UPDATE file SET partial_hash = ?2 WHERE name = ?1", rusqlite::params![format!("a{i}.jpg"), crate::reconcile::partial_sum(&p).unwrap()]).unwrap();
    }
    // new: copies of a3, a4, a5 and 20 other photos of the same size
    for i in [3u8, 4, 5] {
        photo(&other.join(format!("copy{i}.jpg")), &[i; 70_000]);
    }
    for i in 100..120u8 {
        photo(&other.join(format!("n{i}.jpg")), &[i; 70_000]);
    }
    let (_, _, s) = add_folder(&db, &other, &|_| {}).unwrap();
    let mut new = s.twins.new.clone();
    new.sort();
    let mut want: Vec<i64> = [3, 4, 5].iter().map(|i| image_of(&db, &other.join(format!("copy{i}.jpg")))).collect();
    want.sort();
    assert_eq!(new, want);
    let mut others: Vec<i64> = [3, 4, 5].iter().map(|i| image_of(&db, &lib.join(format!("a{i}.jpg")))).collect();
    others.sort();
    assert_eq!(s.twins.others, others);
    let missing: i64 = db.conn.query_row("SELECT count(*) FROM file WHERE size = 70000 AND partial_hash IS NULL", [], |r| r.get(0)).unwrap();
    assert_eq!(missing, 0, "computed checksums stored");
    let _ = std::fs::remove_dir_all(&b);
}

/// "+" on a root folder makes a selection whole, but keeps what was left out on purpose below it: an export target,
/// a subfolder removed by the user and a photo removed by itself (audit 03.12.2026).
#[test]
fn plus_on_a_root_folder_keeps_deliberate_exclusions() {
    let b = base("plus-keeps");
    let top = b.join("Fotos");
    photo(&top.join("a.jpg"), b"a");
    photo(&top.join("weg.jpg"), b"w");
    photo(&top.join("raus/r.jpg"), b"r");
    photo(&top.join("sel/chosen.jpg"), b"c");
    photo(&top.join("sel/other.jpg"), b"o");
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let root = own_root(&db, &top);
    // an export target set up later (photos written there afterwards)
    std::fs::create_dir_all(top.join("export")).unwrap();
    assert!(crate::manage::exclude_export_folder(&db, &top.join("export")).unwrap());
    photo(&top.join("export/e.jpg"), b"e");
    crate::manage::remove_folder(&db, root, "raus/").unwrap();
    crate::manage::remove_photos(&db, &[image_of(&db, &top.join("weg.jpg"))]).unwrap();
    // "sel/" a selection: only chosen.jpg, other.jpg left out by the selection
    crate::manage::remove_photos(&db, &[image_of(&db, &top.join("sel/other.jpg"))]).unwrap();
    db.conn.execute("INSERT INTO excluded_path(root, rel, time) VALUES(?1, 'sel/*', 0)", [root]).unwrap();
    reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &top), ["a.jpg", "sel/chosen.jpg"]);
    assert!(partly_in(&db, &top));
    assert_eq!(whole_folder_preview(&db, &top).unwrap(), Preview { photos: 1, folders: 1 }, "only other.jpg would come in");
    add_folder(&db, &top, &|_| {}).unwrap();
    reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(present_below(&db, &top), ["a.jpg", "sel/chosen.jpg", "sel/other.jpg"]);
    let ex = crate::manage::exclusions(&db.conn, root);
    assert!(ex.contains("export/") && ex.contains("raus/") && ex.contains("weg.jpg"), "{ex:?}");
    assert!(!partly_in(&db, &top), "nothing left for \"+\" to change");
    let _ = std::fs::remove_dir_all(&b);
}

/// A root folder reached through a symbolic link inside another one is not merged into it (another place on disk).
#[cfg(unix)]
#[test]
fn a_root_folder_behind_a_symlink_is_not_merged() {
    let b = base("symlink");
    let top = b.join("Fotos");
    let elsewhere = b.join("Woanders");
    photo(&top.join("a.jpg"), b"a");
    photo(&elsewhere.join("x.jpg"), b"x");
    std::os::unix::fs::symlink(&elsewhere, top.join("link")).unwrap();
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    own_root(&db, &top.join("link"));
    let outer = db.create_root(&slash(&top), "Fotos", "own", None).unwrap();
    db.create_folder(outer, "", None).unwrap();
    assert_eq!(merge_nested_roots(&db).unwrap(), 0);
    assert_eq!(db.roots().unwrap().len(), 2);
    // a real subfolder is merged
    photo(&top.join("echt/y.jpg"), b"y");
    own_root(&db, &top.join("echt"));
    assert_eq!(merge_nested_roots(&db).unwrap(), 1);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn rel_below_cuts_by_components() {
    assert_eq!(crate::rel_below("/a/b/", "/a/b/c/d/").as_deref(), Some("c/d/"));
    assert_eq!(crate::rel_below("/a/b", "/a/b/").as_deref(), Some(""));
    assert_eq!(crate::rel_below("/a/b/", "/a/bc/"), None);
    assert_eq!(crate::rel_below("/Fotos/Äpfel/", "/Fotos/Äpfel/Über/").as_deref(), Some("Über/"));
    if cfg!(windows) {
        // case folded comparison, the stored form of the inner path kept; 'ẞ' (3 bytes) folds to 'ß' (2 bytes)
        assert_eq!(crate::rel_below("D:\\ẞX\\", "D:/ßx/Neu/").as_deref(), Some("Neu/"));
    }
}
