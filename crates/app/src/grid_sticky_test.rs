//! The stuck group headings in the real library grid (`grid_sticky.rs`): keys never leave the active photo under the
//! heading, and the heading takes the pointer from the photo below it. Submodule of `library_ui`.

use super::*;

const VIEW: egui::Vec2 = egui::vec2(600.0, 900.0);

/// A grid of 120 synthetic photos in four months.
fn months(dir: &Path, ctx: &egui::Context) -> LibraryView {
    sysdirs::vfs::create_dir_all(dir).unwrap();
    for i in 0..120 {
        image::RgbImage::from_pixel(8, 6, image::Rgb([60, 100, 80])).save(dir.join(format!("p-{i:04}.png"))).unwrap();
    }
    lr::apply_theme(ctx);
    let mut b = LibraryView::new(ctx);
    b.browse_folder(dir, None);
    b.centre_width = VIEW.x - 20.0;
    b.cell_size = 140.0;
    b.source = Source::Quick;
    b.sort_order = SortOrder::CaptureTime;
    b.time_chosen_in_collection = true;
    b.group_dividers = true;
    b.refilter = false;
    let shown = b.visible.clone();
    let rows = Arc::make_mut(&mut b.rows);
    for (pos, &i) in shown.iter().enumerate() {
        rows[i].capture = Some(format!("2026-{:02}-10T10:00:00", 1 + pos / 30));
    }
    b
}

fn frame(b: &mut LibraryView, ctx: &egui::Context, time: &mut f64, events: Vec<egui::Event>) -> egui::FullOutput {
    *time += 0.05;
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, VIEW)), time: Some(*time), events, ..Default::default() };
    crate::ui_test::run(ctx, input, |root| {
        egui::CentralPanel::default().show(root, |ui| b.raster(ui, &mut Vec::new()));
    })
}

#[test]
fn keys_and_clicks_with_a_stuck_heading() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let dir = sysdirs::temp_dir().join(format!("graineo-sticky-heads-{}", sysdirs::process::id()));
    let ctx = egui::Context::default();
    let mut time = 0.0;
    let mut b = months(&dir, &ctx);
    let ids: Vec<i64> = b.visible.iter().map(|&i| b.rows[i].image).collect();
    b.active = Some(ids[0]);
    for _ in 0..3 {
        frame(&mut b, &ctx, &mut time, vec![]);
    }
    let rows = b.grid_rows_now();
    assert_eq!(rows.heads().len(), 4, "one heading per month");
    let clear = |b: &LibraryView, what: &str| {
        let pos = b.active.and_then(|a| ids.iter().position(|&i| i == a)).unwrap();
        let y = rows.top_of_pos(pos).unwrap() - b.grid_y;
        // (`grid_cell` is the row pitch: the tile and the gap below it)
        let gap = rows.head_cover() - crate::grid_rows::HEAD_H;
        assert!(y >= rows.head_cover() - 1.0 && y + b.grid_cell - gap <= b.grid_view_h + 1.0, "{what}: photo {pos} at {y} of {}", b.grid_view_h);
    };
    // down to the end and back up, row by row
    for down in [true, false] {
        for _ in 0..rows.len() {
            b.step_row_external(down, false);
            for _ in 0..3 {
                frame(&mut b, &ctx, &mut time, vec![]);
            }
            clear(&b, if down { "down" } else { "up" });
        }
    }
    // a row of the second month half under its heading
    b.set_active(ids[0]);
    b.to_active = false;
    b.active_settle = 0;
    b.grid_back_y = Some(rows.top_of_pos(40).unwrap() - 10.0);
    frame(&mut b, &ctx, &mut time, vec![]);
    let out = frame(&mut b, &ctx, &mut time, vec![]);
    let texts = out.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().to_uppercase().contains("FEB"))).count();
    assert_eq!(texts, 1, "the heading stands there once, never twice");
    let (_, tile) = *b.test_cells.iter().find(|c| c.0 == ids[40]).expect("the row is drawn");
    let on_head = tile.center_top() + egui::vec2(0.0, 18.0);
    assert!(crate::sticky::covers(&ctx, on_head), "the heading lies over the tile");
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    b.under_pointer = None;
    frame(&mut b, &ctx, &mut time, vec![egui::Event::PointerMoved(on_head), button(on_head, true)]);
    frame(&mut b, &ctx, &mut time, vec![egui::Event::PointerMoved(on_head + egui::vec2(60.0, 0.0))]);
    assert!(!egui::DragAndDrop::has_any_payload(&ctx), "no photo is dragged from under the heading");
    assert!(b.band.is_none());
    frame(&mut b, &ctx, &mut time, vec![button(on_head, false)]);
    assert_eq!((b.active, b.under_pointer), (Some(ids[0]), None), "the photo under the heading took nothing");
    // the same tile below the heading takes the click
    let below = tile.center_top() + egui::vec2(0.0, 70.0);
    frame(&mut b, &ctx, &mut time, vec![egui::Event::PointerMoved(below), button(below, true)]);
    frame(&mut b, &ctx, &mut time, vec![button(below, false)]);
    assert_eq!(b.active, Some(ids[40]));
    let _ = sysdirs::vfs::remove_dir_all(&dir);
}
