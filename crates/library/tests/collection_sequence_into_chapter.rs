//! "In Kapitel" of the own sequence of a collection: photos go to the end of a chapter (`Place { group: Chapter, before:
//! None }`), as the submenu of the photo menu and a drop on a chapter row of the fach ORDNEN do.

use library::collection_sequence::{begin_chapter, place_block, plan_chapter, plan_place, restore, set_aside, state, Group, Place, State};
use library::db::Db;

/// Photos 1..=n in this order with chapters (ID 100 + index) beginning in front of `starts`.
fn sequence(n: i64, starts: &[i64]) -> State {
    let mut s = State { photos: (1..=n).map(|b| (b, b as f64, false)).collect(), ..State::default() };
    for (k, b) in starts.iter().enumerate() {
        s = plan_chapter(&s, *b, 100 + k as i64).unwrap();
    }
    s
}

fn into(chapter: i64) -> Place {
    Place { group: Group::Chapter(chapter), before: None }
}

fn groups(s: &State) -> Vec<(Group, Vec<i64>)> {
    s.groups()
}

const A: Group = Group::Chapter(100);
const B: Group = Group::Chapter(101);
const C: Group = Group::Chapter(102);

#[test]
fn a_selection_from_several_chapters_gathers_at_the_end_in_its_order() {
    // 1 2 | A: 3 4 | B: 5 6 7 | C: 8 9
    let s = sequence(9, &[3, 5, 8]);
    let n = plan_place(&s, &[8, 1, 4], &into(101)).unwrap();
    assert_eq!(groups(&n), vec![(Group::Lead, vec![2]), (A, vec![3]), (B, vec![5, 6, 7, 1, 4, 8]), (C, vec![9])]);
    // filing one after the other keeps the order of filing
    let n = plan_place(&n, &[9], &into(100)).unwrap();
    let n = plan_place(&n, &[2], &into(100)).unwrap();
    assert_eq!(groups(&n), vec![(A, vec![3, 9, 2]), (B, vec![5, 6, 7, 1, 4, 8])], "the emptied chapter C went with its last photo");
}

#[test]
fn first_and_last_chapter() {
    let s = sequence(6, &[1, 3, 5]);
    // into the first chapter (no lead): behind its last photo, in front of the next chapter
    let n = plan_place(&s, &[6], &into(100)).unwrap();
    assert_eq!(groups(&n), vec![(A, vec![1, 2, 6]), (B, vec![3, 4]), (C, vec![5])]);
    // into the last chapter: the end of the sequence
    let n = plan_place(&s, &[1, 3], &into(102)).unwrap();
    assert_eq!(groups(&n), vec![(A, vec![2]), (B, vec![4]), (C, vec![5, 6, 1, 3])]);
}

#[test]
fn photos_of_the_chapter_itself_move_to_its_end_and_the_last_one_changes_nothing() {
    let s = sequence(6, &[3]);
    let n = plan_place(&s, &[3, 1], &into(100)).unwrap();
    assert_eq!(groups(&n), vec![(Group::Lead, vec![2]), (A, vec![4, 5, 6, 1, 3])]);
    assert!(plan_place(&s, &[6], &into(100)).is_none());
    assert!(plan_place(&s, &[5, 6], &into(100)).is_none());
    assert!(plan_place(&s, &[1], &into(999)).is_none(), "an unknown chapter");
}

#[test]
fn photos_set_aside_come_back_into_the_chapter_and_others_aside_keep_their_place() {
    // 1 2 | A: 3 4 | B: 5 6, with 2 and 4 aside
    let mut s = sequence(6, &[3, 5]);
    for p in s.photos.iter_mut().filter(|p| p.0 == 2 || p.0 == 4) {
        p.2 = true;
    }
    let n = plan_place(&s, &[2, 5], &into(100)).unwrap();
    assert_eq!(groups(&n), vec![(Group::Lead, vec![1]), (A, vec![3, 2, 5]), (B, vec![6]), (Group::Aside, vec![4])]);
    // 4 still belongs to A and keeps its position. The end of a chapter is behind its last photo that is shown: put
    // back, 4 stands among the photos filed meanwhile (as after a drop on the chapter's row in the fach).
    let mut back = n.clone();
    back.photos.iter_mut().find(|p| p.0 == 4).unwrap().2 = false;
    assert_eq!(back.group_of(4), Some(A));
    assert_eq!(groups(&back)[1].1.len(), 4);
    // into a chapter whose photos are all aside
    let mut e = sequence(4, &[3]);
    for p in e.photos.iter_mut().filter(|p| p.0 >= 3) {
        p.2 = true;
    }
    let n = plan_place(&e, &[1], &into(100)).unwrap();
    assert_eq!(groups(&n), vec![(Group::Lead, vec![2]), (A, vec![1]), (Group::Aside, vec![3, 4])]);
}

#[test]
fn many_filings_between_the_same_neighbours_stay_in_order() {
    // the gap in front of the next chapter is halved again and again until the axis is spread out
    let mut s = sequence(80, &[2, 3]);
    let mut want = vec![2];
    for b in 4..=80 {
        s = plan_place(&s, &[b], &into(100)).unwrap_or_else(|| panic!("photo {b}"));
        want.push(b);
        assert_eq!(s.groups()[1], (A, want.clone()));
    }
    assert_eq!(s.groups()[0], (Group::Lead, vec![1]));
    assert_eq!(s.groups()[2], (B, vec![3]));
}

#[test]
fn undo_restores_the_sequence_exactly() {
    let dir = std::env::temp_dir().join(format!("graineo-into-chapter-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    db.conn
        .execute_batch(
            "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/p/', 'p', 'own');
             INSERT INTO folder(id, root, path) VALUES(1, 1, '');
             INSERT INTO collection(id, name, kind) VALUES(30, 'c', 0);",
        )
        .unwrap();
    for k in 1..=8i64 {
        db.conn.execute("INSERT INTO file(id, folder, name, format) VALUES(?1, 1, ?2, 'JPG')", rusqlite::params![k, format!("{k}.jpg")]).unwrap();
        db.conn.execute("INSERT INTO image(id, file, stars) VALUES(?1, ?1, 0)", [k]).unwrap();
        db.conn.execute("INSERT INTO collection_image(collection, image, position) VALUES(30, ?1, ?1)", [k]).unwrap();
    }
    let (_, a) = begin_chapter(&db, 30, 3).unwrap().unwrap();
    let (_, b) = begin_chapter(&db, 30, 6).unwrap().unwrap();
    set_aside(&db, 30, &[7], true).unwrap().unwrap();
    let before = state(&db, 30).unwrap();
    let old = place_block(&db, 30, &[1, 7, 8], &Place { group: Group::Chapter(a), before: None }).unwrap().unwrap();
    assert_eq!(old, before);
    let now = state(&db, 30).unwrap();
    assert_eq!(now.groups(), vec![(Group::Lead, vec![2]), (Group::Chapter(a), vec![3, 4, 5, 1, 7, 8]), (Group::Chapter(b), vec![6])]);
    restore(&db, 30, &old).unwrap();
    assert_eq!(state(&db, 30).unwrap(), before);
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
