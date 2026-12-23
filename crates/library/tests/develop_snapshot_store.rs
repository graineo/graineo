//! Snapshots go through the store's writer: queued changes are visible to reads before they are written, survive the
//! history being compacted or deleted, go with a removed copy, and the table appears in a library of the same schema
//! version that lacks it.

use library::develop_history::{self as h, Op as HOp, Step};
use library::develop_snapshot::{self as s, Op, Snapshot};
use serde_json::json;
use std::time::Duration;

fn snap(id: i64, name: &str) -> Snapshot {
    Snapshot { id, name: name.into(), position: id as f64, settings: "{\"exposure\":0.5}".into(), created: 100, updated: 100, origin: s::ORIGIN_OWN.into(), app_version: None }
}

fn step(seq: i64, kind: &str, patch: serde_json::Value) -> Step {
    Step { seq, time: 1_000 + seq, kind: kind.into(), label: None, patch, count: 1, command: None }
}

#[test]
fn snapshots_survive_history_and_follow_the_copy() {
    let dir = std::env::temp_dir().join(format!("graineo-snapshot-store-{}-{}", std::process::id(), library::now()));
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("library.sqlite");
    std::env::set_var("GRAINEO_LIBRARY_DB", &lib);
    let db = library::db::Db::open(&lib).unwrap();
    let root = db.create_root(&format!("{}/", dir.display()), "t", "own", None).unwrap();
    let folder = db.create_folder(root, "", None).unwrap();
    db.conn.execute("INSERT INTO file(folder, name, format, xmp_read) VALUES(?1, 'a.jpg', 'JPG', 1)", [folder]).unwrap();
    let file = db.conn.last_insert_rowid();
    db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
    db.conn.execute("INSERT INTO image(file, copy) VALUES(?1, 'K')", [file]).unwrap();
    let copy_image: i64 = db.conn.query_row("SELECT id FROM image WHERE file = ?1 AND copy = 'K'", [file], |r| r.get(0)).unwrap();

    // reads see queued changes before they are written
    library::store::queue_snapshots(file, None, vec![Op::Insert(snap(1, "A")), Op::Insert(snap(2, "B")), Op::Rename { id: 1, name: "A2".into(), updated: 5 }]);
    library::store::queue_snapshots(file, Some("K"), vec![Op::Insert(snap(3, "C"))]);
    let names = |copy| library::store::load_snapshots(file, copy).unwrap().into_iter().map(|x| x.name).collect::<Vec<_>>();
    assert_eq!(names(None), ["B", "A2"]);
    assert_eq!(names(Some("K")), ["C"]);
    assert_eq!(s::list(&db.conn, file, None).unwrap().len(), 0, "not written yet");

    // a snapshot-only queue is sent on its own
    library::store::send_history();
    assert!(library::store::flush(Duration::from_secs(20)));
    assert_eq!(s::list(&db.conn, file, None).unwrap().len(), 2);
    assert_eq!(names(None), ["B", "A2"]);

    // the history compacted, forgotten or deleted never touches them
    let a = json!({ "exposure": 0.0 });
    library::store::queue_history(file, None, vec![HOp::Put(step(0, h::kind::START, a.clone())), HOp::Put(step(1, h::kind::SNAPSHOT, json!({ "exposure": 0.5 })))]);
    library::store::send_history();
    assert!(library::store::flush(Duration::from_secs(20)));
    h::forget(&db.conn, file, None).unwrap();
    library::store::forget_all_histories(&db).unwrap();
    assert_eq!(names(None), ["B", "A2"]);

    // a deleted one comes back with ⌘Z (same id, name and time)
    let gone = s::list(&db.conn, file, None).unwrap()[0].clone();
    library::store::queue_snapshots(file, None, vec![Op::Delete { id: gone.id }]);
    assert_eq!(names(None), ["A2"]);
    library::store::queue_snapshots(file, None, vec![Op::Restore(gone.clone())]);
    library::store::send_history();
    assert!(library::store::flush(Duration::from_secs(20)));
    assert_eq!(s::list(&db.conn, file, None).unwrap()[0], gone);

    // removing the copy removes its snapshots, the original's stay
    db.remove_images(&[copy_image], &[]).unwrap();
    assert!(s::list(&db.conn, file, Some("K")).unwrap().is_empty());
    assert_eq!(s::list(&db.conn, file, None).unwrap().len(), 2);
    // removing the photo cascades
    let image: i64 = db.conn.query_row("SELECT id FROM image WHERE file = ?1 AND copy IS NULL", [file], |r| r.get(0)).unwrap();
    db.remove_images(&[image], &[]).unwrap();
    let n: i64 = db.conn.query_row("SELECT count(*) FROM develop_snapshot", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);

    // a library of this version without the table (made before) gets it when opened, the version stays
    db.conn.execute_batch("DROP TABLE develop_snapshot").unwrap();
    let version: i32 = db.conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    drop(db);
    let db = library::db::Db::open(&lib).unwrap();
    assert_eq!(db.conn.query_row("SELECT count(*) FROM develop_snapshot", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    let after: i32 = db.conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!((version, after), (library::db::VERSION, library::db::VERSION));

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
