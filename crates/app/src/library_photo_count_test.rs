//! The numbers of the library agree about RAW+JPEG pairs: left panel, bar below the grid, filmstrip, selection.

use super::super::*;

/// Three shots: two RAW+JPEG pairs and a JPEG of its own, on two days.
fn library() -> LibraryView {
    let mut l = LibraryView::new(&egui::Context::default());
    // no library behind the rows
    l.db = None;
    let row = |image: i64, name: &str, format: &str, day: &str| Row { image, file: image, folder: 1, name: name.into(), format: format.into(), capture: Some(format!("2026-12-{day}T10:00:00")), run: Some(7), ..Row::default() };
    let mut rows = vec![row(1, "A.RAF", "RAF", "05"), row(2, "A.JPG", "JPG", "05"), row(3, "B.RAF", "RAF", "06"), row(4, "B.JPG", "JPG", "06"), row(5, "C.JPG", "JPG", "06")];
    library::db::mark_pairs(&mut rows);
    l.index = rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
    l.rows = Arc::new(rows);
    l.roots = vec![Root { id: 1, path: "/nowhere/".into(), name: "nowhere".into(), origin: "own".into() }];
    l.folder = vec![Folder { id: 1, root: 1, path: "a/".into() }];
    l.last_run = Some(7);
    l.stack = true;
    l.sort_order = SortOrder::Name;
    l.build_tree();
    l.refilter = true;
    l.apply_filter();
    l
}

/// (all, recent, folder, dates, bar)
fn numbers(l: &mut LibraryView) -> (usize, usize, usize, usize, String) {
    l.catalog_counts = None;
    let dates = l.date_tree.iter().map(|y| y.count).sum();
    (l.library_photo_count(), l.catalog_counts()[0], l.nodes.iter().find(|n| n.path == "a/").unwrap().count, dates, l.place_and_count().1)
}

#[test]
fn a_pair_is_one_photo_everywhere() {
    let mut l = library();
    assert_eq!(numbers(&mut l), (3, 3, 3, 3, "3 Fotos".into()));
    // opened: both halves are tiles, still one photo; also selected
    l.pair.open.insert(1);
    l.refilter = true;
    l.apply_filter();
    assert_eq!(l.visible.len(), 4);
    assert_eq!((l.halves_among(1), l.halves_among(2), l.halves_among(4)), (0, 1, 1));
    l.selection = [1, 2, 3].into_iter().collect();
    assert_eq!(numbers(&mut l), (3, 3, 3, 3, "3 Fotos · 2 ausgewählt".into()));
    // a collection with one whole pair and the JPEG of the other
    l.collection_pairs.insert(9, 1);
    assert_eq!((l.collection_photos(9, 3), l.collection_photos(8, 3)), (2, 3));
    l.quick = [1, 2, 4].into_iter().collect();
    assert_eq!(l.photos_among(l.quick.iter().copied()), 2);
    // "einzeln": every file counts
    l.stack = false;
    l.build_tree();
    l.refilter = true;
    l.apply_filter();
    l.selection.clear();
    assert_eq!(numbers(&mut l), (5, 5, 5, 5, "5 Fotos".into()));
    assert_eq!(l.collection_photos(9, 3), 3);
}

/// Only the JPEG of a pair is missing: the row "Fehlende Fotos" counts the pair, as its list shows it.
#[test]
fn a_pair_counts_where_either_half_does() {
    let mut l = library();
    let mut rows = (*l.rows).clone();
    rows[1].status = 1;
    l.rows = Arc::new(rows);
    l.catalog_counts = None;
    assert_eq!(l.catalog_counts()[1], 1);
}

/// "8 Fotos · 10 neu": the new photos of a viewed folder were files, its total photos.
#[test]
fn a_viewed_folder_counts_new_photos_like_its_total() {
    let mut l = library();
    let mut rows = (*l.rows).clone();
    for z in &mut rows {
        z.folder = VIEW_FOLDER;
    }
    l.rows = Arc::new(rows);
    assert_eq!(l.view_new_count(), 3);
    l.stack = false;
    assert_eq!(l.view_new_count(), 5);
}
