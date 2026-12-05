//! The active filters as other modules see them (filter_notice.rs): which filters count, the count of hidden photos,
//! and that clearing them from outside brings the photos back. Needs `GRAINEO_DATA_DIR`. Synthetic photos.

use super::*;
use std::sync::Arc;

fn library(tag: &str) -> LibraryView {
    let ctx = egui::Context::default();
    let mut b = LibraryView::new(&ctx);
    let dir = std::env::temp_dir().join(format!("graineo-filter-notice-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // a database makes the view count as loaded (no "Bibliothek wird geladen …")
    b.db = Some(Db::open(&dir.join("library.sqlite")).unwrap());
    b.loader.first_done = true;
    b.source = Source::All;
    b.filter = Default::default();
    // four photos: three of one camera, one with three stars and a camera JPEG stacked on a RAW
    let mut rows: Vec<Row> = (1..=4).map(|k| Row { image: k, file: k, folder: 1, name: format!("p{k}.x3f"), format: "X3F".into(), capture: Some(format!("2026-11-01T10:00:0{k}")), ..Row::default() }).collect();
    rows[3].stars = 3;
    rows.push(Row { image: 5, file: 5, folder: 1, name: "p1.jpg".into(), format: "JPEG".into(), jpeg_for: Some(1), ..Row::default() });
    b.rows = Arc::new(rows);
    b.index = b.rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
    b.refilter = true;
    b.apply_filter();
    b
}

#[test]
fn view_settings_are_no_filter() {
    assert!(crate::env::var_os("GRAINEO_DATA_DIR").is_some(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let mut b = library("settings");
    // RAW+JPEG stacks and photos/videos are settings of the view: nothing is reported as a filter
    b.stack = true;
    b.kind = 0;
    b.refilter = true;
    b.apply_filter();
    assert!(b.filter_parts().is_empty());
    assert!(!b.filters_hide_all());
    assert_eq!(b.source_total(), 4, "the stacked camera JPEG is no photo of its own");
}

#[test]
fn filter_hiding_everything_is_described_and_cleared() {
    assert!(crate::env::var_os("GRAINEO_DATA_DIR").is_some(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let mut b = library("hide");
    b.stack = true;
    b.filter.stars_min = 5;
    b.filter.labels = 1 << 2;
    b.refilter = true;
    b.apply_filter();
    assert!(b.visible.is_empty());
    assert!(b.filters_hide_all());
    let parts = b.filter_parts();
    assert_eq!(parts, vec![crate::filter_notice::Part::new("★ ≥ 5", None), crate::filter_notice::Part::new("Etikett", Some("Gelb".into()))]);
    assert_eq!(crate::filter_notice::hidden_line(b.source_total(), &parts), "4 Fotos ausgeblendet · Filter: ★ ≥ 5, Etikett");
    // the one way out, as from the filmstrip's × or the empty centre
    b.clear_filters();
    b.apply_filter();
    assert_eq!(b.visible.len(), 4);
    assert!(b.filter_parts().is_empty() && !b.filters_hide_all());
}

#[test]
fn search_counts_as_filter_and_a_partial_hit_is_no_empty_state() {
    assert!(crate::env::var_os("GRAINEO_DATA_DIR").is_some(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let mut b = library("partial");
    b.stack = true;
    b.filter.stars_min = 3;
    b.filter.text = "  Merrill ".into();
    let parts = b.filter_parts();
    assert_eq!(parts[0], crate::filter_notice::Part::new("Suche", Some("„Merrill“".into())));
    assert_eq!(crate::filter_notice::short(&parts), "Suche, ★ ≥ 3");
    // only the stars: one of four photos stays, so no empty state
    b.filter.text.clear();
    b.refilter = true;
    b.apply_filter();
    assert_eq!(b.visible.len(), 1);
    assert!(!b.filters_hide_all());
    assert_eq!(b.filter_parts().len(), 1);
}
