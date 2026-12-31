//! The whole way of [`crate::collection_keep`] and [`crate::collection_exchange`] on a library with files on disk:
//! a collection with its own sequence, chapters and a photo set aside; the folder leaves the library and comes back.

use std::path::{Path, PathBuf};

use crate::collection_sequence as seq;
use crate::db::Db;
use crate::reconcile::add_folder;
use crate::{collection_exchange, collection_keep, manage};

fn base(name: &str) -> PathBuf {
    let b = std::env::temp_dir().join(format!("graineo-collection-keep-{name}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&b).unwrap();
    b
}

fn photo(p: &Path, content: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

/// Photos p1.jpg … pN.jpg in `dir`, every one with its own content and size.
fn photos(dir: &Path, n: usize) {
    for i in 1..=n {
        photo(&dir.join(format!("p{i}.jpg")), &format!("photo {i} {}", "x".repeat(i)));
    }
}

fn image(db: &Db, name: &str) -> i64 {
    db.conn.query_row("SELECT b.id FROM image b JOIN file d ON d.id = b.file WHERE d.name = ?1 AND b.copy IS NULL", [name], |r| r.get(0)).unwrap_or_else(|_| panic!("{name} not in the library"))
}

/// The collection as shown: `|title|` per chapter, the names of the photos, `[aside]` before the photos set aside.
fn shown(db: &Db, collection: i64) -> String {
    let state = seq::state(db, collection).unwrap();
    let name = |i: i64| -> String { db.conn.query_row("SELECT replace(d.name, '.jpg', '') FROM image b JOIN file d ON d.id = b.file WHERE b.id = ?1", [i], |r| r.get(0)).unwrap() };
    let mut out = Vec::new();
    for (g, images) in state.groups() {
        match g {
            seq::Group::Lead => {}
            seq::Group::Chapter(id) => out.push(format!("|{}|", state.chapters.iter().find(|c| c.id == id).unwrap().title)),
            seq::Group::Aside => out.push("[aside]".into()),
        }
        out.extend(images.into_iter().map(name));
    }
    out.join(" ")
}

/// A library with `n` photos in `<base>/Fotos` and the collection "Reise": p3 p1 | Anfang | p2 p5 | Ende | p6, p4 aside.
fn library(name: &str) -> (PathBuf, Db, i64, i64) {
    let b = base(name);
    photos(&b.join("Fotos"), 6);
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let (root, _, _) = add_folder(&db, &b.join("Fotos"), &|_| {}).unwrap();
    let c = manage::create_collection(&db, manage::COLLECTION, "Reise", None, None).unwrap();
    let ids: Vec<i64> = ["p3", "p1", "p2", "p5", "p4", "p6"].iter().map(|n| image(&db, &format!("{n}.jpg"))).collect();
    manage::add_to_collection(&db, c, &ids).unwrap();
    let (_, first) = seq::begin_chapter(&db, c, ids[2]).unwrap().unwrap();
    seq::rename_chapter(&db, c, first, "Anfang").unwrap();
    let (_, second) = seq::begin_chapter(&db, c, ids[5]).unwrap().unwrap();
    seq::rename_chapter(&db, c, second, "Ende").unwrap();
    seq::set_aside(&db, c, &[ids[4]], true).unwrap();
    assert_eq!(shown(&db, c), BEFORE);
    (b, db, root, c)
}

const BEFORE: &str = "p3 p1 |Anfang| p2 p5 |Ende| p6 [aside] p4";

fn kept(db: &Db, collection: i64) -> usize {
    collection_keep::count(db, collection)
}

/// What happened up to 1.12 (and still happens where no places are kept, as for duplicates moved to the Trash): the
/// photos leave the collection for good; the collection and its chapters stay, empty.
#[test]
fn without_kept_places_the_sequence_is_lost() {
    let (b, db, _, c) = library("lost");
    let all: Vec<i64> = seq::state(&db, c).unwrap().photos.iter().map(|p| p.0).collect();
    manage::remove_trashed_photos(&db, &all).unwrap();
    assert_eq!(shown(&db, c), "|Anfang| |Ende|", "the collection and its chapters stay, the photos are gone");
    assert_eq!(kept(&db, c), 0);
    add_folder(&db, &b.join("Fotos"), &|_| {}).unwrap();
    assert_eq!(db.conn.query_row("SELECT count(*) FROM file", [], |r| r.get::<_, i64>(0)).unwrap(), 6, "the photos are back, with new ids");
    assert_eq!(shown(&db, c), "|Anfang| |Ende|", "and not in the collection");
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn a_removed_folder_comes_back_to_its_places() {
    let (b, db, root, c) = library("back");
    let old = image(&db, "p3.jpg");
    assert_eq!(manage::folder_loss(&db, root, "").unwrap().collections, 6);
    manage::remove_folder(&db, root, "").unwrap();
    assert_eq!(shown(&db, c), "|Anfang| |Ende|");
    assert_eq!(kept(&db, c), 6);
    assert_eq!(db.collections().unwrap().iter().find(|s| s.id == c).map(|s| (s.count, s.missing)), Some((0, 6)));
    add_folder(&db, &b.join("Fotos"), &|_| {}).unwrap();
    assert_ne!(image(&db, "p3.jpg"), old, "a new id");
    assert_eq!(shown(&db, c), BEFORE, "sequence, chapters and the photo set aside as before");
    assert_eq!(kept(&db, c), 0);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn undo_of_the_removal_takes_the_kept_places_away() {
    let (b, db, root, c) = library("undo");
    let snap = manage::remove_folder(&db, root, "").unwrap();
    assert_eq!(kept(&db, c), 6);
    manage::undo(&db, &snap).unwrap();
    assert_eq!(shown(&db, c), BEFORE);
    assert_eq!(kept(&db, c), 0);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn a_part_comes_back_and_the_rest_stays_kept() {
    let (b, db, root, c) = library("part");
    manage::remove_folder(&db, root, "").unwrap();
    for gone in ["p1.jpg", "p5.jpg", "p4.jpg"] {
        std::fs::rename(b.join("Fotos").join(gone), b.join(gone)).unwrap();
    }
    add_folder(&db, &b.join("Fotos"), &|_| {}).unwrap();
    assert_eq!(shown(&db, c), "p3 |Anfang| p2 |Ende| p6");
    assert_eq!(kept(&db, c), 3);
    // the rest comes later, on another way (the sync finds them)
    for back in ["p1.jpg", "p5.jpg", "p4.jpg"] {
        std::fs::rename(b.join(back), b.join("Fotos").join(back)).unwrap();
    }
    // (in the background, where only write blocks may write)
    {
        let _background = crate::conn::run_as(crate::conn::Class::Background);
        let _piece = crate::upkeep::wait_for(crate::upkeep::Chore::Sync, &|| false).unwrap();
        crate::reconcile::reconcile(&Db::open(&db.path).unwrap(), None, &|_| {}).unwrap();
    }
    assert_eq!(shown(&db, c), BEFORE);
    assert_eq!(kept(&db, c), 0);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn the_same_content_at_another_path_and_name_is_recognised() {
    let (b, db, root, c) = library("path");
    manage::remove_folder(&db, root, "").unwrap();
    std::fs::create_dir_all(b.join("Archiv/2026")).unwrap();
    for i in 1..=6 {
        std::fs::rename(b.join(format!("Fotos/p{i}.jpg")), b.join(format!("Archiv/2026/reise-{i}.jpg"))).unwrap();
    }
    // a photo of the same size as p2 with other content is not taken for it
    photo(&b.join("Archiv/2026/fremd.jpg"), &format!("PHOTO 2 {}", "y".repeat(2)));
    add_folder(&db, &b.join("Archiv"), &|_| {}).unwrap();
    assert_eq!(shown(&db, c), "reise-3 reise-1 |Anfang| reise-2 reise-5 |Ende| reise-6 [aside] reise-4");
    assert_eq!(kept(&db, c), 0);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn removed_photos_keep_their_places_too_and_ordering_meanwhile_holds_them() {
    let (b, db, root, c) = library("photos");
    manage::remove_photos(&db, &[image(&db, "p1.jpg"), image(&db, "p5.jpg")]).unwrap();
    assert_eq!(shown(&db, c), "p3 |Anfang| p2 |Ende| p6 [aside] p4");
    assert_eq!(kept(&db, c), 2);
    // ordered while two photos are away: p6 in front of p2
    seq::move_block(&db, c, &[image(&db, "p6.jpg")], Some(image(&db, "p2.jpg"))).unwrap();
    // (the chapter "Ende" goes with its last photo, as always when a move empties a chapter)
    assert_eq!(shown(&db, c), "p3 |Anfang| p6 p2 [aside] p4");
    // the two come back (adding the folder lifts their exclusion)
    manage::lift_exclusions(&db.conn, root, "").unwrap();
    crate::reconcile::reconcile(&db, None, &|_| {}).unwrap();
    assert_eq!(shown(&db, c), "p3 p1 |Anfang| p6 p2 p5 [aside] p4");
    assert_eq!(kept(&db, c), 0);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn kept_places_go_with_their_collection_or_on_request() {
    let (b, db, root, c) = library("discard");
    manage::remove_folder(&db, root, "").unwrap();
    let snap = collection_keep::discard(&db, c).unwrap();
    assert_eq!(kept(&db, c), 0);
    manage::undo(&db, &snap).unwrap();
    assert_eq!(kept(&db, c), 6, "⌘Z brings them back");
    manage::delete_collection(&db, c).unwrap();
    assert_eq!(db.conn.query_row("SELECT count(*) FROM collection_kept", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn a_photo_added_by_hand_meanwhile_keeps_its_new_place() {
    let (b, db, root, c) = library("hand");
    manage::remove_folder(&db, root, "").unwrap();
    // p3 comes back alone, outside the collection way: the kept place takes it
    std::fs::create_dir_all(b.join("Neu")).unwrap();
    std::fs::copy(b.join("Fotos/p3.jpg"), b.join("Neu/p3.jpg")).unwrap();
    add_folder(&db, &b.join("Neu"), &|_| {}).unwrap();
    assert_eq!(shown(&db, c), "p3 |Anfang| |Ende|");
    // the folder with the same content again: p3 is in the collection once
    add_folder(&db, &b.join("Fotos"), &|_| {}).unwrap();
    assert_eq!(shown(&db, c), BEFORE);
    assert_eq!(kept(&db, c), 0);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn a_collection_file_brings_the_collection_back() {
    let (b, db, _, c) = library("file");
    let text = collection_exchange::export(&db, c).unwrap();
    assert!(!text.contains(&b.to_string_lossy().to_string()), "no paths in the file");
    assert!(text.contains("\"partialHash\": \""), "checksums computed for the file");
    manage::delete_collection(&db, c).unwrap();
    let r = collection_exchange::import(&db, &text).unwrap();
    assert_eq!((r.name.as_str(), r.placed, r.open), ("Reise", 6, 0));
    assert_eq!(shown(&db, r.collection), BEFORE);
    // a second time: a new collection next to it
    let again = collection_exchange::import(&db, &text).unwrap();
    assert_eq!(again.name, "Reise 2");
    manage::undo(&db, &again.undo).unwrap();
    assert!(db.collections().unwrap().iter().all(|s| s.id != again.collection), "⌘Z deletes the collection read in");
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn a_collection_file_read_before_its_photos_fills_later() {
    let (b, db, _, c) = library("early");
    let text = collection_exchange::export(&db, c).unwrap();
    // another library, with two of the photos only
    let other = base("early-other");
    for n in ["p2.jpg", "p6.jpg"] {
        std::fs::create_dir_all(other.join("Bilder")).unwrap();
        std::fs::copy(b.join("Fotos").join(n), other.join("Bilder").join(n)).unwrap();
    }
    let db2 = Db::open(&other.join("library.sqlite")).unwrap();
    add_folder(&db2, &other.join("Bilder"), &|_| {}).unwrap();
    let r = collection_exchange::import(&db2, &text).unwrap();
    assert_eq!((r.placed, r.open), (2, 4));
    assert_eq!(shown(&db2, r.collection), "|Anfang| p2 |Ende| p6");
    for n in ["p1.jpg", "p3.jpg", "p4.jpg", "p5.jpg"] {
        std::fs::copy(b.join("Fotos").join(n), other.join("Bilder").join(n)).unwrap();
    }
    crate::reconcile::reconcile(&db2, None, &|_| {}).unwrap();
    assert_eq!(shown(&db2, r.collection), BEFORE);
    // the file of a collection with kept places holds them
    manage::remove_photos(&db2, &[image(&db2, "p1.jpg")]).unwrap();
    assert_eq!(collection_exchange::export(&db2, r.collection).unwrap().matches("\"name\": \"p").count(), 6);
    assert_eq!(collection_exchange::import(&db2, "{\"format\":\"something\"}").unwrap_err(), collection_exchange::NOT_A_COLLECTION);
    assert_eq!(collection_exchange::import(&db2, "{\"format\":\"graineo-collection\",\"version\":99}").unwrap_err(), collection_exchange::TOO_NEW);
    let _ = std::fs::remove_dir_all(&b);
    let _ = std::fs::remove_dir_all(&other);
}

/// A rebuild of the library: the places the previous library kept come along, and a photo the rebuilt library does
/// not find gets a place too; both fill when the photos come in.
#[test]
fn a_rebuilt_library_takes_the_kept_places_along() {
    let (b, db, _, c) = library("rebuild");
    let away = b.join("away");
    std::fs::create_dir_all(&away).unwrap();
    // p1 was removed before the rebuild (a kept place), p5 is not there at the time of the rebuild
    manage::remove_photos(&db, &[image(&db, "p1.jpg")]).unwrap();
    for n in ["p1.jpg", "p5.jpg"] {
        std::fs::rename(b.join("Fotos").join(n), away.join(n)).unwrap();
    }
    let rebuilt = Db::open(&b.join("rebuilt.sqlite")).unwrap();
    add_folder(&rebuilt, &b.join("Fotos"), &|_| {}).unwrap();
    let carried = crate::rebuild_carry::carry_over(&db.conn, &rebuilt.conn);
    assert!(carried.errors.is_empty(), "{:?}", carried.errors);
    let c2 = rebuilt.collections().unwrap().iter().find(|s| s.name == "Reise").map(|s| s.id).unwrap();
    assert_eq!(shown(&rebuilt, c2), "p3 |Anfang| p2 |Ende| p6 [aside] p4");
    assert_eq!(kept(&rebuilt, c2), 2);
    for n in ["p1.jpg", "p5.jpg"] {
        std::fs::rename(away.join(n), b.join("Fotos").join(n)).unwrap();
    }
    crate::reconcile::reconcile(&rebuilt, None, &|_| {}).unwrap();
    assert_eq!(shown(&rebuilt, c2), BEFORE);
    assert_eq!(kept(&rebuilt, c2), 0);
    let _ = c;
    let _ = std::fs::remove_dir_all(&b);
}

/// A library of schema 24 (1.12) with a collection: opened by this version it has the new table, and nothing else
/// changed.
#[test]
fn a_library_of_schema_24_gets_the_table() {
    let (b, db, _, c) = library("schema");
    db.conn.execute_batch("DROP TABLE collection_kept; PRAGMA user_version = 24;").unwrap();
    db.conn.execute("UPDATE info SET value = '23' WHERE name = 'schema_compatible'", []).unwrap();
    drop(db);
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    assert_eq!(db.conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0)).unwrap(), crate::db::VERSION);
    assert_eq!(crate::db::VERSION, 25);
    assert_eq!(crate::db::SCHEMA_COMPATIBLE, 23, "1.12 may still open the library");
    assert_eq!(shown(&db, c), BEFORE);
    assert_eq!(db.collections().unwrap().iter().find(|s| s.id == c).map(|s| (s.count, s.missing)), Some((6, 0)));
    assert!(!b.join("backups").exists(), "a table added: no backup, no migration window");
    let _ = std::fs::remove_dir_all(&b);
}

/// 60 000 photos, 2 000 kept places: filling when 500 photos come in, and the whole pass.
#[test]
fn filling_is_fast_in_a_large_library() {
    let b = base("large");
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let c = manage::create_collection(&db, manage::COLLECTION, "Groß", None, None).unwrap();
    let tx = db.conn.unchecked_transaction().unwrap();
    tx.execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/nowhere/', 'nowhere', 'own'); INSERT INTO folder(id, root, path) VALUES(1, 1, '');").unwrap();
    for i in 1..=60_000i64 {
        tx.execute("INSERT INTO file(id, folder, name, format, size, partial_hash) VALUES(?1, 1, ?2, 'JPG', ?3, ?4)", rusqlite::params![i, format!("IMG_{i}.JPG"), 1_000_000 + i, format!("{i:016x}-0")]).unwrap();
        tx.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [i]).unwrap();
    }
    for i in 1..=2_000i64 {
        let n = i * 30;
        let identity = collection_keep::Identity { name: format!("IMG_{n}.JPG"), size: Some(1_000_000 + n), partial_hash: Some(format!("{n:016x}-0")), ..Default::default() };
        collection_keep::insert(&tx, c, i as f64, false, &identity).unwrap();
    }
    tx.commit().unwrap();
    let came: Vec<i64> = (1..=500).map(|i| i * 30).collect();
    let t = std::time::Instant::now();
    assert_eq!(collection_keep::fill(&db, Some(&came)).unwrap(), 500);
    let part = t.elapsed();
    let t = std::time::Instant::now();
    assert_eq!(collection_keep::fill(&db, None).unwrap(), 1500);
    let all = t.elapsed();
    eprintln!("fill: 500 of 2000 places in {} ms, the other 1500 in {} ms (60 000 photos)", part.as_millis(), all.as_millis());
    assert!(part.as_secs() < 5 && all.as_secs() < 5);
    assert_eq!(seq::state(&db, c).unwrap().photos.len(), 2000);
    let _ = std::fs::remove_dir_all(&b);
}
