//! Tests of the held folders: the one-time question for new folders in Lightroom root folders, the threshold for large
//! new folders, the suggestion of folders to leave out, and what an answer does.

use super::*;
use crate::reconcile::{run, Depth, Options};

fn base(name: &str) -> PathBuf {
    let b = std::env::temp_dir().join(format!("graineo-held-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&b).unwrap();
    b
}

fn photos(dir: &Path, n: usize) {
    std::fs::create_dir_all(dir).unwrap();
    for i in 0..n {
        std::fs::write(dir.join(format!("p{i}.jpg")), format!("{i}{}", dir.display())).unwrap();
    }
}

fn sync(db: &Db, ask_large: bool) -> crate::reconcile::Report {
    run(db, None, &Options { depth: Depth::Quick, write_now: Some(false), progress: &|_| {}, count: &|_, _| {}, pause: &|| {}, ask_large, stop: None }).unwrap()
}

fn count(db: &Db) -> i64 {
    db.conn.query_row("SELECT count(*) FROM file WHERE status = 0", [], |r| r.get(0)).unwrap()
}

/// A Lightroom root folder with one folder known from the catalog.
fn lr_library(b: &Path) -> (Db, PathBuf, i64) {
    let top = b.join("Bilder");
    photos(&top.join("2024"), 3);
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let id = db.create_root(&format!("{}/", top.display()), "Bilder", "lightroom", None).unwrap();
    db.create_folder(id, "2024/", None).unwrap();
    sync(&db, true);
    (db, top, id)
}

#[test]
fn suggestion_leaves_out_trash_exports_photo_booth_picasa() {
    for rel in ["Trash/", "a/.Trash/", "Papierkorb/", "Deleted/", "Export/", "exports/", "2019/Export 2/", "Photo Booth Library/Pictures/", "Picasa-Export/", "x/Picasa Exports/", "Lightroom Export/"] {
        assert!(suggest_leave_out(rel), "{rel}");
    }
    for rel in ["2024/", "Urlaub/", "Exponate/", "Booth/", "Deletion test day/"] {
        assert!(!suggest_leave_out(rel), "{rel}");
    }
}

#[test]
fn lightroom_root_asks_once_and_left_out_never_comes_back() {
    let b = base("lr");
    let (db, top, id) = lr_library(&b);
    assert_eq!(count(&db), 3);
    assert!(held(&db).is_empty(), "nothing new: decided");
    assert!(decided(&db).contains(&id));
    // the update case: decision not made yet, new folders appear
    db.set_info(DECIDED_KEY, "[]").unwrap();
    photos(&top.join("Reise"), 2);
    photos(&top.join("Trash"), 4);
    photos(&top.join("Export/Picasa"), 5);
    photos(&top.join("2024/neu"), 1);
    let r = sync(&db, false);
    assert_eq!(count(&db), 3, "nothing taken in silently, even without the threshold");
    assert_eq!(r.held_folders, 4);
    assert!(r.held_unseen);
    let h = held(&db);
    let off: Vec<&str> = h.iter().filter(|h| h.suggest_off()).map(|h| h.rel.as_str()).collect();
    assert_eq!(off, vec!["Export/", "Trash/"]);
    assert_eq!(h.iter().find(|h| h.rel == "Export/").unwrap().images, 5);
    // "Später": stays held, no longer unseen
    later(&db).unwrap();
    assert!(!unseen(&db));
    assert_eq!(sync(&db, true).held_folders, 4);
    // answer: take the suggested ones
    let take: HashSet<String> = h.iter().filter(|h| !h.suggest_off()).map(|h| h.path.clone()).collect();
    let a = apply(&db, &h, &take, &|_| {}).unwrap();
    assert_eq!((a.added, a.left_out), (3, 2));
    assert_eq!(count(&db), 6);
    let run = a.run.unwrap();
    let in_run: i64 = db.conn.query_row("SELECT count(*) FROM image WHERE run = ?1", [run], |r| r.get(0)).unwrap();
    assert_eq!(in_run, 3, "one entry in Zuletzt importiert");
    let kind: String = db.conn.query_row("SELECT kind FROM run WHERE id = ?1", [run], |r| r.get(0)).unwrap();
    assert_eq!(kind, "folder");
    assert!(held(&db).is_empty());
    // two more syncs (quick and full): what was left out stays out
    sync(&db, true);
    run_full(&db);
    assert_eq!(count(&db), 6);
    assert!(held(&db).is_empty());
    // after the decision a small new folder comes in by itself (F8)…
    photos(&top.join("2025"), 2);
    sync(&db, true);
    assert_eq!(count(&db), 8);
    // …a large one waits
    photos(&top.join("Scan"), THRESHOLD + 1);
    let r = sync(&db, true);
    assert_eq!(count(&db), 8);
    assert_eq!(r.held_folders, 1);
    assert_eq!(held(&db)[0].reason, Reason::Large);
    let _ = std::fs::remove_dir_all(&b);
}

fn run_full(db: &Db) {
    run(db, None, &Options { depth: Depth::Full, write_now: Some(false), progress: &|_| {}, count: &|_, _| {}, pause: &|| {}, ask_large: true, stop: None }).unwrap();
}

#[test]
fn large_new_folder_in_own_root_waits_small_comes_in() {
    let b = base("own");
    let top = b.join("Fotos");
    photos(&top.join("a"), 1);
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    crate::reconcile::add_folder(&db, &top, &|_| {}).unwrap();
    assert_eq!(count(&db), 1);
    photos(&top.join("klein"), 3);
    photos(&top.join("gross/x"), THRESHOLD + 5);
    let r = sync(&db, true);
    assert_eq!(count(&db), 4);
    assert_eq!(r.held_images, THRESHOLD + 5);
    // the silent sync of other callers (ask_large off) is unchanged for own root folders
    let h = held(&db);
    let a = apply(&db, &h, &h.iter().map(|h| h.path.clone()).collect(), &|_| {}).unwrap();
    assert_eq!(a.added, THRESHOLD + 5);
    assert_eq!(count(&db), 4 + THRESHOLD as i64 + 5);
    let _ = std::fs::remove_dir_all(&b);
}

fn full_sync(db: &Db) -> crate::reconcile::Report {
    run(db, None, &Options { depth: Depth::Full, write_now: Some(false), progress: &|_| {}, count: &|_, _| {}, pause: &|| {}, ask_large: true, stop: None }).unwrap()
}

/// Set the modification time of `p` back (a counted folder is old enough to be trusted, see `folder_mtime`).
fn age(p: &Path) {
    assert!(std::process::Command::new("touch").args(["-t", "202001010000"]).arg(p).status().unwrap().success());
}

#[test]
fn full_sync_counts_a_held_folder_again_only_when_it_changed() {
    let b = base("count");
    let top = b.join("Fotos");
    photos(&top.join("a"), 1);
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let id = db.create_root(&format!("{}/", top.display()), "Fotos", "own", None).unwrap();
    db.create_folder(id, "", None).unwrap();
    full_sync(&db);
    photos(&top.join("Scan/x"), THRESHOLD + 5);
    age(&top.join("Scan"));
    full_sync(&db);
    assert_eq!(held(&db).iter().map(|h| h.images).collect::<Vec<_>>(), [THRESHOLD + 5]);
    // deeper down: the folder itself did not change, the full sync takes the stored count
    photos(&top.join("Scan/x/y"), 7);
    age(&top.join("Scan"));
    full_sync(&db);
    assert_eq!(held(&db)[0].images, THRESHOLD + 5, "not counted again");
    // a change in the folder itself: counted again
    photos(&top.join("Scan/z"), 1);
    assert!(std::process::Command::new("touch").args(["-t", "202101010000"]).arg(top.join("Scan")).status().unwrap().success());
    full_sync(&db);
    assert_eq!(held(&db)[0].images, THRESHOLD + 5 + 7 + 1);
    let _ = std::fs::remove_dir_all(&b);
}

#[cfg(unix)]
#[test]
fn unreadable_folder_does_not_count_as_decided() {
    use std::os::unix::fs::PermissionsExt;
    let b = base("unreadable");
    let (db, top, id) = lr_library(&b);
    db.set_info(DECIDED_KEY, "[]").unwrap();
    photos(&top.join("2024/locked"), 1);
    // a known folder that cannot be listed this time: what is below it is unknown
    db.create_folder(id, "2024/locked/", None).unwrap();
    std::fs::set_permissions(top.join("2024/locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(top.join("2024/locked")).is_ok(); // root ignores permissions
    sync(&db, true);
    std::fs::set_permissions(top.join("2024/locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
    if !readable {
        assert!(!decided(&db).contains(&id), "not decided while a folder could not be read");
    }
    sync(&db, true);
    assert!(decided(&db).contains(&id), "decided once everything was seen");
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn entries_of_removed_root_folders_are_dropped_and_skipped() {
    let b = base("removed");
    let top = b.join("Fotos");
    photos(&top.join("a"), 1);
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let id = db.create_root(&format!("{}/", top.display()), "Fotos", "own", None).unwrap();
    db.create_folder(id, "", None).unwrap();
    sync(&db, true);
    photos(&top.join("Scan"), THRESHOLD + 1);
    sync(&db, true);
    let offered = held(&db);
    assert_eq!(offered.len(), 1);
    crate::manage::remove_folder(&db, id, "").unwrap();
    assert!(held(&db).is_empty(), "entry of the removed root folder gone");
    // an answer prepared before the removal: no foreign-key error, nothing excluded for a root folder that is gone
    let a = apply(&db, &offered, &HashSet::new(), &|_| {}).unwrap();
    assert_eq!(a.left_out, 0);
    let n: i64 = db.conn.query_row("SELECT count(*) FROM excluded_path", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn held_folders_move_along_when_root_folders_merge() {
    let b = base("merge");
    let top = b.join("Alle");
    let inner = top.join("Fotos");
    photos(&inner.join("a"), 1);
    let db = Db::open(&b.join("library.sqlite")).unwrap();
    let id = db.create_root(&format!("{}/", inner.display()), "Fotos", "own", None).unwrap();
    db.create_folder(id, "", None).unwrap();
    sync(&db, true);
    photos(&inner.join("Scan"), THRESHOLD + 1);
    sync(&db, true);
    assert_eq!(held(&db).len(), 1);
    // the merge alone (adding a folder would also sync the outer one, which takes a merged folder anew)
    let outer = db.create_root(&format!("{}/", top.display()), "Alle", "own", None).unwrap();
    db.create_folder(outer, "", None).unwrap();
    assert_eq!(crate::folder_model::merge_nested_roots(&db).unwrap(), 1);
    let h = held(&db);
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!((h[0].root, h[0].rel.as_str()), (outer, "Fotos/Scan/"));
    // leaving it out works on the outer root folder
    let a = apply(&db, &h, &HashSet::new(), &|_| {}).unwrap();
    assert_eq!(a.left_out, 1);
    assert!(crate::manage::exclusions(&db.conn, outer).contains("Fotos/Scan/"));
    let _ = std::fs::remove_dir_all(&b);
}
