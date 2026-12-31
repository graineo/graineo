//! Tests of the user's own order of a series.

use super::*;
use library::series::{Kind as StackKind, Stack};

fn set(v: &[i64]) -> HashSet<i64> {
    v.iter().copied().collect()
}

#[test]
fn moving_inside_a_series() {
    let all = [1, 2, 3, 4, 5];
    let go = |cover: i64, block: &[i64], place: usize| moved(&all, cover, &all, &set(block), place);
    // forward, back, to the end
    assert_eq!(go(1, &[4], 1), Some((vec![1, 4, 2, 3, 5], 1)));
    assert_eq!(go(1, &[2], 4), Some((vec![1, 3, 4, 2, 5], 1)));
    assert_eq!(go(1, &[2], 5), Some((vec![1, 3, 4, 5, 2], 1)));
    // in front: the cover
    assert_eq!(go(1, &[4], 0), Some((vec![4, 1, 2, 3, 5], 4)));
    // several, also apart: together, in their order
    assert_eq!(go(1, &[3, 5], 1), Some((vec![1, 3, 5, 2, 4], 1)));
    assert_eq!(go(1, &[3, 5], 0), Some((vec![3, 5, 1, 2, 4], 3)));
    // the cover moved away: the first one takes over
    assert_eq!(go(1, &[1], 3), Some((vec![2, 3, 1, 4, 5], 2)));
    // where they stand already
    assert_eq!(go(1, &[3], 2), None);
    assert_eq!(go(1, &[3], 3), None);
    // first ordering, cover last in the file order (the newest): it goes to the front
    assert_eq!(go(5, &[2], 4), Some((vec![5, 1, 3, 4, 2], 5)));
    assert_eq!(go(5, &[2], 0), Some((vec![2, 1, 3, 4, 5], 2)));
}

#[test]
fn hidden_photos_keep_their_place() {
    // 3 is filtered out: 5 dropped in front of 4 stands in front of 4, behind 3
    assert_eq!(moved(&[1, 2, 3, 4, 5], 1, &[1, 2, 4, 5], &set(&[5]), 2), Some((vec![1, 2, 3, 5, 4], 1)));
    // to the end of the shown ones: the end of the series
    assert_eq!(moved(&[1, 2, 3, 4], 1, &[1, 2, 3], &set(&[2]), 3), Some((vec![1, 3, 4, 2], 1)));
}

#[test]
fn places_of_keys() {
    let shown = [1, 2, 3, 4];
    let key = |block: &[i64], mv| key_place(&shown, &set(block), mv, |_| Some(2));
    assert_eq!(key(&[3], Move::Earlier), Some(1));
    assert_eq!(key(&[1], Move::Earlier), None);
    assert_eq!(key(&[3], Move::Later), Some(4));
    assert_eq!(key(&[4], Move::Later), None);
    assert_eq!(key(&[3], Move::First), Some(0));
    assert_eq!(key(&[3], Move::Last), Some(4));
    assert_eq!(key(&[1], Move::RowUp), None);
    assert_eq!(key(&[1], Move::RowDown), Some(2));
}

fn row(image: i64, name: &str) -> Row {
    Row { image, file: image, folder: 1, name: name.into(), format: "JPG".into(), capture: Some(format!("2026-11-01T10:00:{image:02}")), ..Row::default() }
}

/// Photos 1..=6, 2..=5 an open series with the newest as cover (as detected).
fn library(change: impl Fn(&mut Vec<Row>)) -> LibraryView {
    let mut l = LibraryView::new(&egui::Context::default());
    l.db = None;
    l.stack = true;
    let mut rows: Vec<Row> = (1..=6).map(|i| row(i, &format!("{i}.JPG"))).collect();
    change(&mut rows);
    l.index = rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
    l.rows = Arc::new(rows);
    l.series.set(vec![Stack { id: 7, kind: StackKind::Series, origin: "auto".into(), cover: Some(5), cover_by_user: false, collapsed: false, reviewed: None, reason: Default::default(), day: None, images: vec![2, 3, 4, 5], ordered: false }]);
    l.refilter = true;
    l.apply_filter();
    l
}

fn shown(l: &mut LibraryView) -> Vec<i64> {
    l.refilter = true;
    l.apply_filter();
    l.visible.iter().map(|&i| l.rows[i].image).collect()
}

/// The tiles of the series, whatever the direction of the grid.
fn series(l: &mut LibraryView) -> Vec<i64> {
    shown(l).into_iter().filter(|b| l.series.marks.contains_key(b)).collect()
}

#[test]
fn the_grid_shows_the_own_order_in_both_directions() {
    let mut l = library(|_| ());
    assert_eq!(series(&mut l), [2, 3, 4, 5], "file order, the cover where it stands");
    let block = set(&[3]);
    let s = l.series_ordering(&block).expect("one photo of an open series");
    assert_eq!(s.last - s.first, 3);
    l.series_order_commit(&s, &block, 4);
    assert_eq!(series(&mut l), [5, 2, 4, 3], "the cover in front, the photo at the end");
    let m = l.series.marks[&3].clone();
    assert_eq!((m.pos, m.total, m.last), (4, 4, true));
    let k = l.series.of(3).unwrap();
    assert!(l.series.stacks[k].ordered && l.series.stacks[k].cover_by_user);
    l.sort_reversed = !l.sort_reversed;
    assert_eq!(series(&mut l), [5, 2, 4, 3]);
    // the comparison has the same order
    assert_eq!(l.compare_series_images(7).map(|x| x.0), Some(vec![5, 2, 4, 3]));
    // another cover (⌥T) stands in front at once
    l.series.stacks[k].cover = Some(4);
    assert_eq!(series(&mut l), [4, 5, 2, 3]);
}

#[test]
fn what_orders_the_series_and_what_does_not() {
    let mut l = library(|_| ());
    shown(&mut l);
    assert!(l.series_ordering(&set(&[3, 5])).is_some());
    assert!(l.series_ordering(&set(&[2, 3, 4, 5])).is_none(), "the whole series");
    assert!(l.series_ordering(&set(&[3, 6])).is_none(), "with a photo from outside");
    assert!(l.series_ordering(&set(&[1])).is_none(), "a photo in no series");
    assert!(l.series_ordering(&set(&[])).is_none());
    l.series.stacks[0].collapsed = true;
    shown(&mut l);
    assert!(l.series_ordering(&set(&[5])).is_none(), "collapsed");
}

#[test]
fn copies_go_with_their_original() {
    // photo 13 is a virtual copy of 3
    let mut l = library(|rows| rows.push(Row { image: 13, copy: Some("Kopie 1".into()), ..rows[2].clone() }));
    assert_eq!(series(&mut l), [2, 3, 13, 4, 5]);
    // the copy picked: its original goes along
    let block = set(&[13]);
    let s = l.series_ordering(&block).unwrap();
    assert_eq!(s.pictures(), [2, 3, 4, 5]);
    // a slot between the original and its copy is the one behind the copy
    assert_eq!((s.place_of(s.first + 2), s.place_of(s.first + 3)), (2, 2));
    assert_eq!(s.position_of(2), s.first + 3);
    l.series_order_commit(&s, &block, 4);
    assert_eq!(series(&mut l), [5, 2, 4, 3, 13]);
}

#[test]
fn an_older_load_does_not_turn_the_order_back() {
    let mut l = library(|_| ());
    let before = l.series.stacks.clone();
    let token = l.series.order_started(7, vec![4, 2, 3, 5], 4);
    l.series.adopt(before.clone(), 1);
    assert_eq!((l.series.stacks[0].images.clone(), l.series.stacks[0].top()), (vec![4, 2, 3, 5], 4));
    // failed: what the library says counts
    l.series.write_done(token, false);
    l.series.adopt(before, 2);
    assert_eq!(l.series.stacks[0].images, [2, 3, 4, 5]);
}
