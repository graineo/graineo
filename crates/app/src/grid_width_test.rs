//! The last column of the library grid is whole in every window width and cell size, with and without group headings and
//! jump bar, for lists that scroll and lists that do not. Submodule of `library_ui`.

use super::*;

/// `n` photos, each month holding `per` of them.
fn photos(ctx: &egui::Context, n: usize, per: usize) -> LibraryView {
    lr::apply_theme(ctx);
    let mut b = LibraryView::new(ctx);
    b.db = None;
    let rows: Vec<Row> = (0..n)
        .map(|i| Row { image: i as i64 + 1, file: i as i64 + 1, folder: 1, name: format!("p{i:03}.JPG"), format: "JPG".into(), capture: Some(format!("{}-{:02}-10T10:00:00", 2000 + i / per / 12, 1 + i / per % 12)), ..Row::default() })
        .collect();
    b.index = rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
    b.rows = Arc::new(rows);
    b.roots = vec![Root { id: 1, path: "/nowhere/".into(), name: "nowhere".into(), origin: "own".into() }];
    b.folder = vec![Folder { id: 1, root: 1, path: "a/".into() }];
    b.sort_order = SortOrder::CaptureTime;
    b.refilter = true;
    b.apply_filter();
    b
}

#[test]
fn the_last_column_is_whole() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let mut scrolled = 0;
    // eight photos in four months: few rows by their number, five times the height with the headings
    for (n, per) in [(8, 2), (12, 5), (60, 7), (3, 3)] {
        let ctx = egui::Context::default();
        let mut b = photos(&ctx, n, per);
        assert_eq!(b.visible.len(), n);
        for (headings, bar) in [(false, false), (true, false), (false, true), (true, true)] {
            (b.group_dividers, b.jump_bar.on) = (headings, bar);
            for width in (400..1700).step_by(37) {
                for cell in [CELL_MIN, 140.0, 183.0, 260.0] {
                    (b.cell_size, b.centre_width) = (cell, f32::INFINITY);
                    let size = egui::vec2(width as f32, 780.0);
                    let mut area = egui::Rect::NOTHING;
                    for _ in 0..3 {
                        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
                        crate::ui_test::run(&ctx, input, |ui| {
                            area = ui.available_rect_before_wrap();
                            b.raster(ui, &mut Vec::new());
                        });
                    }
                    let scrolls = b.grid_rows_now().height(ctx.global_style().spacing.item_spacing.y) > b.grid_view_h + 0.5;
                    scrolled += usize::from(scrolls);
                    let end = area.right() - if scrolls { lr::SCROLL_BAND } else { 0.0 };
                    let last = b.test_cells.iter().map(|c| c.1.right()).fold(0.0, f32::max);
                    assert!(!b.test_cells.is_empty() && last <= end + 0.5, "{n} photos, headings {headings}, bar {bar}, {width} wide, cells {cell}: last column ends at {last}, view at {end}");
                }
            }
        }
    }
    assert!(scrolled > 100, "both cases are covered");
}
