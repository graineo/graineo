//! Tests of the stack of a merged photo that follows its frames.

use super::*;
use crate::db::Db;
use crate::series::{create, dissolve, get, set_order, take_out};

/// Photos 1..=8 taken minutes apart, an HDR of 1–3 on their stack. Returns its file and image.
fn library(tag: &str) -> (std::path::PathBuf, Db, i64, i64) {
    let p = sysdirs::temp_dir().join(format!("graineo-merge-stack-{tag}-{}.sqlite", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_file(&p);
    let db = Db::open(&p).unwrap();
    db.conn.execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1,'/x/','x','own'); INSERT INTO folder(id, root, path) VALUES(1,1,'');").unwrap();
    for i in 1..=8i64 {
        db.conn.execute("INSERT INTO file(id, folder, name, format, camera, capture_time, size, mtime) VALUES(?1, 1, ?2, 'CR2', 'Cam', ?3, 1, 1)", params![i, format!("IMG_{i}.CR2"), format!("2024-05-11T10:{i:02}:00")]).unwrap();
        db.conn.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [i]).unwrap();
    }
    let c = crate::merge::create(&db, "hdr", &[1, 2, 3], 1, "{}", 1).unwrap();
    create(&db, &[c.image, 1, 2, 3], c.image).unwrap();
    (p, db, c.file, c.image)
}

fn members(db: &Db, image: i64) -> Vec<i64> {
    stack_of(&db.conn, image).unwrap().map(|id| get(&db.conn, id).unwrap().unwrap().images).unwrap_or_default()
}

fn follow(db: &Db, file: i64, old: &[i64], new: &[i64]) -> bool {
    let tx = db.begin_write().unwrap();
    let r = follow_in(&tx, file, old, new).unwrap();
    crate::merge::set_sources(db, file, new, "{}").unwrap();
    tx.commit().unwrap();
    r
}

#[test]
fn a_new_frame_joins_and_leaves_again() {
    let (p, db, file, image) = library("join");
    let was = members(&db, image);
    assert!(follow(&db, file, &[1, 2, 3], &[1, 2, 3, 4]));
    assert_eq!(members(&db, image), [&was[..], &[4]].concat());
    // the way of ⌘Z, and again
    assert!(follow(&db, file, &[1, 2, 3, 4], &[1, 2, 3]));
    assert_eq!((members(&db, image), members(&db, 4)), (was.clone(), vec![]));
    assert!(follow(&db, file, &[1, 2, 3], &[1, 2, 3, 4]));
    // a frame that was in the stack all along stays when it is left out
    assert!(!follow(&db, file, &[1, 2, 3, 4], &[1, 2, 4]));
    assert_eq!(members(&db, image), [&was[..], &[4]].concat());
    assert!(!follow(&db, file, &[1, 2, 4], &[1, 2, 3, 4]));
    let _ = sysdirs::vfs::remove_file(&p);
}

#[test]
fn what_the_user_stacked_or_took_apart_stays() {
    let (p, db, file, image) = library("own");
    let was = members(&db, image);
    // in a stack of the user
    create(&db, &[5, 6], 5).unwrap();
    assert!(!follow(&db, file, &[1, 2, 3], &[1, 2, 3, 5]));
    assert_eq!((members(&db, image), members(&db, 5)), (was.clone(), vec![5, 6]));
    follow(&db, file, &[1, 2, 3, 5], &[1, 2, 3]);
    assert_eq!(members(&db, 5), [5, 6]);
    // taken out of this stack
    follow(&db, file, &[1, 2, 3], &[1, 2, 3, 4]);
    take_out(&db, 4).unwrap();
    follow(&db, file, &[1, 2, 3, 4], &[1, 2, 3]);
    assert!(!follow(&db, file, &[1, 2, 3], &[1, 2, 3, 4]));
    assert_eq!((members(&db, image), members(&db, 4)), (was.clone(), vec![]));
    // put into order by the user since: it stays
    follow(&db, file, &[1, 2, 3, 4], &[1, 2, 3, 4, 7]);
    let stack = stack_of(&db.conn, image).unwrap().unwrap();
    set_order(&db, stack, &[image, 7, 3, 2, 1], image).unwrap();
    assert!(!follow(&db, file, &[1, 2, 3, 4, 7], &[1, 2, 3, 4]));
    assert_eq!(members(&db, image), [image, 7, 3, 2, 1]);
    // no stack any more: none is made
    dissolve(&db, stack).unwrap();
    assert!(!follow(&db, file, &[1, 2, 3, 4], &[1, 2, 3, 4, 8]));
    assert_eq!((members(&db, image), members(&db, 8)), (vec![], vec![]));
    let _ = sysdirs::vfs::remove_file(&p);
}

#[test]
fn a_photo_of_a_found_series_goes_back_to_it() {
    let (p, db, file, image) = library("series");
    // 5–7 within two seconds: a series the grouping finds
    for (i, s) in [(5, 0), (6, 1), (7, 2)] {
        db.conn.execute("UPDATE file SET capture_time = ?2 WHERE id = ?1", params![i, format!("2024-05-11T11:00:0{s}")]).unwrap();
    }
    let group = || crate::series::regroup(&db, false, &|| false).unwrap();
    group();
    assert_eq!(members(&db, 5), [5, 6, 7]);
    follow(&db, file, &[1, 2, 3], &[1, 2, 3, 6]);
    group();
    assert!(members(&db, image).contains(&6), "the grouping leaves it there");
    assert_eq!(members(&db, 5), [5, 7]);
    follow(&db, file, &[1, 2, 3, 6], &[1, 2, 3]);
    group();
    assert!(!members(&db, image).contains(&6));
    assert_eq!(members(&db, 5), [5, 6, 7]);
    let _ = sysdirs::vfs::remove_file(&p);
}

#[test]
fn a_frame_two_merged_photos_share_stays_for_the_other() {
    let (p, db, file, image) = library("shared");
    follow(&db, file, &[1, 2, 3], &[1, 2, 3, 4]);
    let other = crate::merge::create(&db, "hdr", &[1, 2, 4], 1, "{}", 1).unwrap();
    let stack = stack_of(&db.conn, image).unwrap().unwrap();
    crate::series::join(&db, stack, other.image).unwrap();
    assert!(!follow(&db, file, &[1, 2, 3, 4], &[1, 2, 3]));
    assert!(members(&db, image).contains(&4));
    let _ = sysdirs::vfs::remove_file(&p);
}
