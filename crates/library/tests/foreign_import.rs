//! Taking over other programs' catalogs and sidecars into an artificial library in a temp folder (never the real
//! one). The Capture One catalogs are built by the same synthetic builder as the reader's tests; with
//! `GRAINEO_FOREIGN_FIXTURES=<folder>` a private set of synthetic fixtures is read too (read
//! only). The large run (46 000 photos) only with `GRAINEO_FOREIGN_LARGE=1`.

#[path = "../../foreign_catalog/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};

use foreign_catalog::SourceKind;
use library::db::Db;
use library::foreign_import::{self, Control, Managed, Plan, Report};
use library::foreign_label_map::Program;
use library::foreign_questions::{self, Choice, Scope};
use rusqlite::params;

fn temp(tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("graineo-foreign-import-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn library(dir: &Path) -> Db {
    Db::open(&dir.join("library.sqlite")).unwrap()
}

/// The synthetic 30-image catalog; the managed and referenced originals get distinct contents (the builder writes
/// empty files, which would all be one content), and image 9 a third variant.
fn catalog(dir: &Path) -> common::Catalog {
    let c = common::build(dir);
    for e in c.expected.iter().filter(|e| e.variant == 0 && e.location <= 3) {
        let p = if e.location == 1 { c.package.join("Originals/2026/03/14/1").join(&e.file) } else { c.root.join("c1/referenced/Shoot A").join(&e.file) };
        std::fs::write(&p, format!("photo {}", e.image)).unwrap();
    }
    let k = rusqlite::Connection::open(&c.db).unwrap();
    k.execute_batch(
        "INSERT INTO ZVARIANTLAYER VALUES (900, 37, 900), (901, 37, 900), (902, 37, 900);
         INSERT INTO ZVARIANTMETADATA VALUES (900, 41, 902, 2, 1, 'Extra||0', 'Titel 9c', NULL);
         INSERT INTO ZVARIANT VALUES (900, 29, 9, 256, 'VAR-9-2', 900, 901, 902, 0);",
    )
    .unwrap();
    c
}

fn plan(c: &common::Catalog, target: &Path) -> Plan {
    Plan::new(c.package.clone(), SourceKind::CaptureOneCatalog, Managed::Copy { target: target.to_path_buf() })
}

fn run(db: &Db, p: &Plan) -> Report {
    let r = foreign_import::import(db, p, &Control::default()).unwrap();
    assert!(r.photos.adds_up(), "photos {:?}", r.photos);
    assert!(r.copies.adds_up(), "copies {:?}", r.copies);
    r
}

fn count(db: &Db, sql: &str) -> i64 {
    db.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// The library photo of catalog image `i` (variant `v`).
fn photo(db: &Db, i: i64, v: i64) -> i64 {
    db.conn.query_row("SELECT image_id FROM foreign_origin WHERE source_key = ?1", [format!("DOC-UUID/VAR-{i}-{v}")], |r| r.get(0)).unwrap()
}

fn values(db: &Db, image: i64) -> (i64, i64) {
    db.conn.query_row("SELECT stars, label FROM image WHERE id = ?1", [image], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
}

/// graineo label of a Capture One colour index (only the clear ones).
fn clear(index: i64) -> Option<i64> {
    match index {
        0 => Some(0),
        1 => Some(1),
        3 => Some(2),
        4 => Some(3),
        5 => Some(4),
        7 => Some(5),
        _ => None,
    }
}

/// Set rating/colour of catalog image `i`, variant `v` (what a user would do in Capture One).
fn change_in_catalog(c: &common::Catalog, i: i64, v: i64, rating: i64, color: i64) {
    let k = rusqlite::Connection::open(&c.db).unwrap();
    let n = k
        .execute(
            "UPDATE ZVARIANTMETADATA SET ZBASIC_RATING = ?3, ZCOLOR_TAG_INDEX = ?4 WHERE ZSTATUS_TITLE IS NOT NULL AND ZLAYER IN
               (SELECT l.Z_PK FROM ZVARIANTLAYER l JOIN ZVARIANT v ON v.Z_PK = l.ZVARIANT WHERE v.ZIMAGE = ?1 AND v.ZINDEX = ?2)",
            params![i, v << 7, rating, color],
        )
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn capture_one_first_import_and_again() {
    let d = temp("c1");
    let c = catalog(&d);
    let db = library(&d);
    let p = plan(&c, &d.join("Imported"));
    let r = run(&db, &p);
    // 29 photos (one in the trash), 27 with their file, 2 on another system's drive
    assert_eq!((r.photos.total, r.photos.added, r.photos.not_found), (29, 27, 2), "{r:?}");
    // variants: image 4 one more, image 9 two more (virtual copies)
    assert_eq!((r.copies.total, r.copies.added), (3, 3));
    assert_eq!(count(&db, "SELECT count(*) FROM image WHERE copy IS NOT NULL"), 3);
    assert_eq!(count(&db, "SELECT count(*) FROM foreign_origin"), 30);
    // managed originals copied with checksum into the target, below their dated folders
    assert!(d.join("Imported/2026/03/14/1/P1000001.ORF").is_file());
    assert_eq!(count(&db, "SELECT count(*) FROM file WHERE sha256 IS NOT NULL AND sha256 <> ''"), 12);
    // the catalog's package is untouched (no file written into it)
    assert!(!c.package.join("Originals/2026/03/14/1/P1000001.ORF.xmp").exists());
    // values per variant: stars always, the label only where it is clear
    for e in c.expected.iter().filter(|e| e.location <= 3) {
        let (stars, label) = values(&db, photo(&db, e.image, e.variant));
        assert_eq!(stars, i64::from(e.rating), "stars of {}/{}", e.image, e.variant);
        assert_eq!(label, clear(e.color).unwrap_or(0), "label of {}/{} (index {})", e.image, e.variant, e.color);
    }
    // all 7 colours kept raw; orange (2) and pink (6) open
    let dist = foreign_questions::distribution(&db.conn, Scope::Program(Program::CaptureOne)).unwrap();
    let natives: std::collections::BTreeSet<&str> = dist.iter().map(|x| x.1.as_str()).collect();
    for n in ["1", "2", "3", "4", "5", "6", "7"] {
        assert!(natives.contains(n), "colour {n} kept: {natives:?}");
    }
    let qs = foreign_questions::pending_questions(&db.conn, Scope::Run(r.run)).unwrap();
    let open: Vec<(&str, Vec<u8>)> = qs.iter().map(|q| (q.native.as_str(), q.candidates.clone())).collect();
    assert!(open.contains(&("2", vec![2, 1])) && open.contains(&("6", vec![5, 1])) && open.len() == 2, "{open:?}");
    assert_eq!(r.open_labels, qs.iter().map(|q| q.count).sum::<usize>());
    // the collection tree below "Capture One", albums with their members (variant 2 of image 4 in "Beste")
    let members = |name: &str| count(&db, &format!("SELECT count(*) FROM collection_image ci JOIN collection c ON c.id = ci.collection WHERE c.name = '{name}'"));
    assert_eq!(members("Garten"), 5);
    assert_eq!(members("Beste"), 4, "images 4, 9, 20 and the second variant of 4");
    assert!(r.smart_albums.len() == 1 && r.smart_albums[0].ends_with("Fünf Sterne"), "{:?}", r.smart_albums);
    assert_eq!(count(&db, "SELECT count(*) FROM collection WHERE name = 'Reisen' AND kind = 1"), 1);
    assert_eq!(count(&db, "SELECT count(*) FROM collection WHERE name = 'Capture One' AND kind = 1 AND parent IS NULL"), 1);
    // hierarchical keywords
    assert_eq!(count(&db, "SELECT count(*) FROM keyword k JOIN keyword p ON p.id = k.parent JOIN keyword q ON q.id = p.parent WHERE k.name = 'Regen' AND p.name = 'Wasser' AND q.name = 'Natur'"), 1);
    // the takeover is not "Zuletzt importiert" (like Lightroom's)
    assert_eq!(db.last_import(), None);

    // a title emptied in graineo stays empty when the catalog is imported again
    let titled = photo(&db, 9, 2);
    assert_eq!(db.title_of(titled).as_deref(), Some("Titel 9c"));
    library::text_fields::set(&db.conn, &[titled], library::meta_fields::FieldId::Title, None).unwrap();

    // importing again: no duplicates, nothing new
    let images = count(&db, "SELECT count(*) FROM image");
    let r2 = run(&db, &p);
    assert_eq!((r2.photos.added, r2.photos.present, r2.copies.added, r2.copies.present), (0, 27, 0, 3), "{r2:?}");
    assert_eq!(count(&db, "SELECT count(*) FROM image"), images);
    assert_eq!(r2.conflict_count, 0);
    assert_eq!(library::text_fields::own(&db.conn, titled, library::meta_fields::FieldId::Title), library::text_fields::Own::Cleared);
    assert_eq!(members("Garten"), 5);
    assert_eq!(count(&db, "SELECT count(*) FROM collection WHERE name = 'Garten'"), 1);
    assert!(std::fs::read_dir(d.join("Imported/2026/03/14/1")).unwrap().count() == 12, "no second copies");
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn three_way_rule_on_import_again() {
    let d = temp("three-way");
    let c = catalog(&d);
    let db = library(&d);
    let p = plan(&c, &d.join("Imported"));
    run(&db, &p);
    // image 13 (referenced): changed in graineo and in the catalog → graineo stays, conflict reported
    let a = photo(&db, 13, 0);
    db.conn.execute("UPDATE image SET stars = 5 WHERE id = ?1", [a]).unwrap();
    change_in_catalog(&c, 13, 0, 2, 1);
    // image 14: changed only in the catalog → arrives
    let b = photo(&db, 14, 0);
    change_in_catalog(&c, 14, 0, 4, 5);
    // image 15: changed only in graineo → stays, no conflict
    let e = photo(&db, 15, 0);
    db.conn.execute("UPDATE image SET label = 3 WHERE id = ?1", [e]).unwrap();
    // a variant changed in the catalog follows on its own (image 9, second variant)
    change_in_catalog(&c, 9, 1, 1, 7);
    let r = run(&db, &p);
    assert_eq!(values(&db, a).0, 5);
    assert_eq!(values(&db, a).1, 1, "label of a: catalog colour changed to red, own label unchanged → red");
    assert_eq!(values(&db, b), (4, 4));
    assert_eq!(values(&db, e).1, 3);
    assert_eq!(values(&db, photo(&db, 9, 1)), (1, 5));
    let conflicts: Vec<i64> = r.conflicts.iter().map(|c| c.image).collect();
    assert_eq!(conflicts, vec![a], "{:?}", r.conflicts);
    assert_eq!(r.conflicts[0].fields, vec!["stars"]);
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn questions_answers_and_remap() {
    let d = temp("questions");
    let c = catalog(&d);
    let db = library(&d);
    run(&db, &plan(&c, &d.join("Imported")));
    let pink: Vec<i64> = c.expected.iter().filter(|e| e.color == 6 && e.location <= 3).map(|e| photo(&db, e.image, e.variant)).collect();
    assert!(pink.len() >= 2, "{pink:?}");
    let (values_open, photos_open) = foreign_questions::pending_question_count(&db.conn).unwrap();
    assert_eq!(values_open, 2);
    // answer pink → purple, remembered
    let ch = foreign_questions::answer(&db, Program::CaptureOne, "6", Choice::Label(5)).unwrap();
    assert_eq!(ch.len(), pink.len());
    assert!(pink.iter().all(|&i| values(&db, i).1 == 5));
    assert_eq!(foreign_questions::pending_question_count(&db.conn).unwrap(), (1, photos_open - pink.len()));
    // the user sets one of them to green; a new choice changes only the untouched ones
    db.conn.execute("UPDATE image SET label = 3 WHERE id = ?1", [pink[0]]).unwrap();
    let ch = foreign_questions::remap(&db, Program::CaptureOne, "6", Choice::Label(1), &|| false).unwrap();
    assert_eq!(ch.len(), pink.len() - 1);
    assert_eq!(values(&db, pink[0]).1, 3);
    assert!(pink[1..].iter().all(|&i| values(&db, i).1 == 1));
    // a new import follows the remembered answer, and leaves the user's green alone
    library::foreign_store::save_choice(&db.conn, Program::CaptureOne, "6", 1).unwrap();
    let r = run(&db, &plan(&c, &d.join("Imported")));
    assert_eq!(r.conflict_count, 0);
    assert_eq!(values(&db, pink[0]).1, 3);
    // orange as a keyword "Capture One › Orange", label unchanged
    foreign_questions::answer(&db, Program::CaptureOne, "2", Choice::Keyword).unwrap();
    let orange = c.expected.iter().find(|e| e.color == 2 && e.location <= 3).map(|e| photo(&db, e.image, e.variant)).unwrap();
    assert!(db.keywords_of(orange).unwrap().iter().any(|k| k.contains("Orange")), "{:?}", db.keywords_of(orange));
    assert_eq!(values(&db, orange).1, 0);
    assert_eq!(foreign_questions::pending_question_count(&db.conn).unwrap().0, 0);
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn remembered_answers_and_undo() {
    let d = temp("undo");
    let c = catalog(&d);
    let db = library(&d);
    run(&db, &plan(&c, &d.join("Imported")));
    // remembered before a takeover (the window's answers), read back, forgotten again
    foreign_questions::remember(&db.conn, Program::CaptureOne, "2", Some(Choice::Keyword)).unwrap();
    assert_eq!(foreign_questions::saved(&db.conn, Program::CaptureOne, "2").unwrap(), Some(Choice::Keyword));
    foreign_questions::remember(&db.conn, Program::CaptureOne, "2", None).unwrap();
    assert_eq!(foreign_questions::saved(&db.conn, Program::CaptureOne, "2").unwrap(), None);
    // every value with its photos, for the settings
    let vals = foreign_questions::values(&db.conn).unwrap();
    assert!(vals.iter().any(|(p, v, n)| *p == Program::CaptureOne && v == "6" && *n >= 2), "{vals:?}");
    // answer pink → purple, then the undo step puts the labels back (a label changed since stays)
    let ch = foreign_questions::answer(&db, Program::CaptureOne, "6", Choice::Label(5)).unwrap();
    assert!(ch.len() >= 2);
    db.conn.execute("UPDATE image SET label = 3 WHERE id = ?1", [ch[0].0]).unwrap();
    let n = foreign_questions::restore(&db, Program::CaptureOne, &ch).unwrap();
    assert_eq!(n, ch.len() - 1);
    assert_eq!(values(&db, ch[0].0).1, 3);
    assert!(ch[1..].iter().all(|(i, before, _)| values(&db, *i).1 == i64::from(*before)));
    // pink of a sidecar that became purple before 1.9.4: asked once, settled to red
    let img = ch[1].0;
    db.conn.execute("UPDATE image SET label = 5 WHERE id = ?1", [img]).unwrap();
    db.conn
        .execute("INSERT INTO foreign_label(image_id, program, catalog_id, native, canonical, applied, state, updated_at) VALUES(?1, 'xmp', '', 'Pink', 'pink', NULL, 'ambiguous', 0)", [img])
        .unwrap();
    assert_eq!(foreign_questions::legacy_pink_candidates(&db.conn).unwrap(), vec![img]);
    let ch = foreign_questions::settle_legacy_pink(&db, Some(1)).unwrap();
    assert_eq!(ch, vec![(img, 5, 1)]);
    assert!(foreign_questions::legacy_pink_candidates(&db.conn).unwrap().is_empty());
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn missing_files_and_moved_folder() {
    let d = temp("moved");
    let c = catalog(&d);
    std::fs::rename(c.root.join("c1/referenced"), c.root.join("c1/moved")).unwrap();
    let db = library(&d);
    let mut p = plan(&c, &d.join("Imported"));
    p.managed = Managed::Skip;
    let r = run(&db, &p);
    // 12 managed skipped, 15 referenced missing, 2 on another system
    assert_eq!((r.photos.skipped, r.photos.not_found, r.photos.added), (12, 17, 0), "{r:?}");
    assert_eq!(count(&db, "SELECT count(*) FROM image"), 0, "no photo without a file");
    let missing: Vec<PathBuf> = r.missing.iter().map(PathBuf::from).collect();
    let moves = library::foreign_place::suggest_moves(&missing, &[c.root.join("c1/moved")]);
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert_eq!(moves[0].found, 15);
    p.moves = moves;
    let r = run(&db, &p);
    assert_eq!((r.photos.added, r.photos.not_found), (15, 2));
    // the new place is a selection of exactly these photos
    let dir = c.root.join("c1/moved/Shoot A");
    std::fs::write(dir.join("other.JPG"), b"x").unwrap();
    assert!(library::folder_model::partly_in(&db, &dir));
    assert!(count(&db, "SELECT count(*) FROM excluded_path WHERE rel LIKE '%*'") > 0);
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn cancelled_before_start_counts_everything_left() {
    let d = temp("cancel");
    let c = catalog(&d);
    let db = library(&d);
    let ctl = Control::default();
    ctl.cancel();
    let r = foreign_import::import(&db, &plan(&c, &d.join("Imported")), &ctl).unwrap();
    assert!(r.cancelled);
    assert_eq!((r.photos.left, r.copies.left), (r.photos.total, r.copies.total));
    assert!(r.photos.adds_up() && r.copies.adds_up());
    assert_eq!(count(&db, "SELECT count(*) FROM image"), 0);
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}

/// The background job: progress, result, and pausing through the library's background gate.
#[test]
fn background_job_with_pause() {
    let d = temp("job");
    let c = catalog(&d);
    drop(library(&d));
    library::upkeep::set_paused(true);
    let job = foreign_import::start(d.join("library.sqlite"), plan(&c, &d.join("Imported")));
    std::thread::sleep(std::time::Duration::from_millis(1200));
    assert!(job.result().is_none(), "waits while background work is paused");
    library::upkeep::set_paused(false);
    let t0 = std::time::Instant::now();
    let r = loop {
        if let Some(r) = job.result() {
            break r.unwrap();
        }
        assert!(t0.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(r.photos.added, 27);
    assert_eq!(job.control.progress(), (32, 32));
    let _ = std::fs::remove_dir_all(&d);
}

/// DxO `.dop` with a master and a copy: the copy becomes a virtual copy; importing again makes no duplicate.
#[test]
fn dxo_master_and_copy() {
    let d = temp("dxo");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../foreign_catalog/tests/data/dxo");
    let photos = d.join("Fotos");
    std::fs::create_dir_all(&photos).unwrap();
    for n in ["DSC_0001.NEF.dop", "DSC_0002.NEF.dop"] {
        std::fs::copy(src.join(n), photos.join(n)).unwrap();
    }
    for n in ["DSC_0001.NEF", "DSC_0002.NEF"] {
        std::fs::write(photos.join(n), n.as_bytes()).unwrap();
    }
    let db = library(&d);
    let p = Plan::new(photos.clone(), SourceKind::DxoDop, Managed::Skip);
    let r = run(&db, &p);
    assert_eq!((r.photos.added, r.copies.added), (2, 1), "{r:?}");
    let copy: (i64, i64) = db.conn.query_row("SELECT stars, label FROM image WHERE copy IS NOT NULL", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(copy, (1, 4), "the copy keeps its own rating and blue");
    let r = run(&db, &p);
    assert_eq!((r.photos.present, r.copies.present, r.copies.added), (2, 1, 0));
    assert_eq!(count(&db, "SELECT count(*) FROM image"), 3);
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}

/// "Begleitdateien einlesen …" also reads a `.dop` beside the photo (label kept raw, stars where none).
#[test]
fn sidecar_reading_takes_dop_labels() {
    let d = temp("beside");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../foreign_catalog/tests/data/dxo/DSC_0001.NEF.dop");
    let photos = d.join("Fotos");
    std::fs::create_dir_all(&photos).unwrap();
    std::fs::write(photos.join("DSC_0001.NEF"), b"one").unwrap();
    let db = library(&d);
    // take the folder in (without the sidecar), then the sidecar appears and is read
    library::foreign_place::admit_in_place(&db, &photos, &[photos.join("DSC_0001.NEF")], db.new_run("folder", "t").unwrap()).unwrap();
    std::fs::copy(&src, photos.join("DSC_0001.NEF.dop")).unwrap();
    let file: i64 = db.conn.query_row("SELECT id FROM file", [], |r| r.get(0)).unwrap();
    let rep = library::sidecar_import::import_files(&db, &[file]).unwrap();
    assert_eq!(rep.foreign, 1, "{rep:?}");
    let (stars, label): (i64, i64) = db.conn.query_row("SELECT stars, label FROM image", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((stars, label), (3, 0), "orange stays a question");
    let qs = foreign_questions::pending_questions(&db.conn, Scope::All).unwrap();
    assert_eq!(qs.len(), 1);
    assert_eq!((qs[0].program, qs[0].native.as_str()), (Program::DxO, "Orange"));
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}

/// The private fixture set (read only): the C1 catalog and the DxO folder.
#[test]
fn fixtures() {
    let Ok(dir) = std::env::var("GRAINEO_FOREIGN_FIXTURES") else {
        eprintln!("GRAINEO_FOREIGN_FIXTURES not set: skipped");
        return;
    };
    let dir = PathBuf::from(dir);
    let d = temp("fixtures");
    let db = library(&d);
    let p = Plan::new(dir.join("c1/Test.cocatalog"), SourceKind::CaptureOneCatalog, Managed::Copy { target: d.join("Imported") });
    let r = run(&db, &p);
    eprintln!("fixture catalog: photos {:?} copies {:?} open labels {}", r.photos, r.copies, r.open_labels);
    assert!(r.photos.added > 0);
    let images = count(&db, "SELECT count(*) FROM image");
    let r = run(&db, &p);
    assert_eq!(r.photos.added + r.copies.added, 0);
    assert_eq!(count(&db, "SELECT count(*) FROM image"), images);
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}

/// 46 000 referenced photos (every tenth with a second variant): total time of the takeover into the library and
/// the longest write transaction. Only with `GRAINEO_FOREIGN_LARGE=1`.
#[test]
fn large_catalog() {
    if std::env::var("GRAINEO_FOREIGN_LARGE").is_err() {
        eprintln!("GRAINEO_FOREIGN_LARGE not set: skipped");
        return;
    }
    let n: i64 = std::env::var("GRAINEO_FOREIGN_LARGE").ok().and_then(|v| v.parse().ok()).filter(|v| *v > 1).unwrap_or(46_000);
    let d = temp("large");
    let cat = common::build_large(&d, n);
    let fotos = d.join("nowhere/Fotos");
    std::fs::create_dir_all(&fotos).unwrap();
    for i in 1..=n {
        std::fs::write(fotos.join(format!("IMG_{i:06}.CR3")), i.to_le_bytes()).unwrap();
    }
    let db = library(&d);
    let p = Plan::new(cat.clone(), SourceKind::CaptureOneCatalog, Managed::Skip);
    let t0 = std::time::Instant::now();
    let r = run(&db, &p);
    let first = t0.elapsed();
    let t1 = std::time::Instant::now();
    let r2 = run(&db, &p);
    let again = t1.elapsed();
    eprintln!(
        "large: {n} photos, {} copies: first {:.1} s (longest block {} ms), again {:.1} s (longest block {} ms)",
        r.copies.total,
        first.as_secs_f64(),
        r.longest_block_ms,
        again.as_secs_f64(),
        r2.longest_block_ms
    );
    assert_eq!(r.photos.added as i64, n);
    assert_eq!(r2.photos.present as i64, n);
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
}
