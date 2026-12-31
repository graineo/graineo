//! Scrolling helpers of the library grid on top of the row table ([`crate::grid_rows`]): whether a cell is in view,
//! the scroll position that puts it in the middle, the first photo in view, and a variant of `ScrollArea::show_rows`
//! for rows of different height.

use eframe::egui;

pub use crate::grid_rows::SEP_H;
use crate::grid_rows::RowTable;

/// Is the whole cell (top `top`) inside the view (scroll position `y`, view height `view_h`) and clear of the stuck
/// group heading (`cover` = [`RowTable::head_cover`])?
pub fn in_view(top: f32, cell: f32, y: f32, view_h: f32, cover: f32) -> bool {
    top >= y + cover - 0.5 && top + cell <= y + view_h + 0.5
}

/// Scroll position that puts the cell (top `top`) in the middle of the view below the stuck group heading (`cover`), a
/// cell too high for that at its top (never negative).
pub fn center_offset(top: f32, cell: f32, view_h: f32, cover: f32) -> f32 {
    (top - cover - ((view_h - cover - cell) / 2.0).max(0.0)).max(0.0)
}

/// Position of the first photo whose whole cell is in view; `None` when nothing is.
pub fn first_in_view(rows: &RowTable, cell: f32, y: f32, view_h: f32) -> Option<usize> {
    if rows.total() == 0 || rows.pitch() <= 0.0 {
        return None;
    }
    // start a little above the first row that can be in view and walk down row by row
    let row0 = rows.row_at(y).saturating_sub(1);
    for row in row0..row0 + 4 + (view_h / rows.pitch()).ceil() as usize {
        if row >= rows.len() {
            return None;
        }
        let Some((pos, _)) = rows.photos(row) else { continue };
        if in_view(rows.top(row), cell, y, view_h, rows.head_cover()) {
            return Some(pos);
        }
    }
    None
}

/// Like `ScrollArea::show_rows`, but each row has the pitch of the row table. The rows are added top-down by
/// `add_contents` with the usual item spacing; each must take exactly its height (pitch minus the gap). Its last argument
/// is the scroll position these rows are drawn at.
pub fn show_rows<R>(area: egui::ScrollArea, ui: &mut egui::Ui, rows: &RowTable, add_contents: impl FnOnce(&mut egui::Ui, std::ops::Range<usize>, f32) -> R) -> egui::scroll_area::ScrollAreaOutput<R> {
    let gap = ui.spacing().item_spacing.y;
    let total = rows.len();
    area.show_viewport(ui, |ui, viewport| {
        ui.set_height(rows.height(gap));
        let min_row = rows.row_at(viewport.min.y).min(total);
        let max_row = (rows.row_at(viewport.max.y) + 2).min(total);
        let y_min = ui.max_rect().top() + rows.top(min_row);
        let y_max = ui.max_rect().top() + if max_row > 0 { rows.top(max_row - 1) + rows.pitch_of(max_row - 1) } else { 0.0 };
        let rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), y_min..=y_max.max(y_min));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |viewport_ui| {
            viewport_ui.skip_ahead_auto_ids(min_row);
            add_contents(viewport_ui, min_row..max_row, viewport.min.y)
        })
        .inner
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: f32 = SEP_H + 2.0;

    #[test]
    fn first_photo_in_view() {
        let (pitch, cell, view_h) = (100.0, 98.0, 500.0);
        let flat = RowTable::for_list(100, None, 4, pitch, S);
        assert_eq!(first_in_view(&flat, cell, 0.0, view_h), Some(0));
        // scrolled to 250: row 2 is cut off at the top, row 3 is the first whole one
        assert_eq!(first_in_view(&flat, cell, 250.0, view_h), Some(12));
        assert_eq!(first_in_view(&RowTable::for_list(0, None, 4, pitch, S), cell, 0.0, view_h), None);
        // with the separator: 10 hits (rows 0..2), separator row 3 (low), similar ones from row 4 (position 10)
        let sep = RowTable::for_list(30, Some(10), 4, pitch, S);
        assert_eq!(first_in_view(&sep, cell, sep.top(4) - 1.0, view_h), Some(10));
        // scrolled beyond the end
        assert_eq!(first_in_view(&RowTable::for_list(8, None, 4, pitch, S), cell, 5000.0, view_h), None);
    }

    #[test]
    fn visibility_and_target() {
        let (pitch, cell, view_h) = (100.0, 98.0, 500.0);
        let flat = RowTable::for_list(400, None, 4, pitch, S);
        assert!(in_view(flat.top(0), cell, 0.0, view_h, 0.0));
        assert!(in_view(flat.top(4), cell, 0.0, view_h, 0.0));
        assert!(!in_view(flat.top(5), cell, 0.0, view_h, 0.0), "cut off at the bottom");
        assert!(!in_view(flat.top(1), cell, 150.0, view_h, 0.0), "cut off at the top");
        let y = center_offset(flat.top(40), cell, view_h, 0.0);
        assert!(in_view(flat.top(40), cell, y, view_h, 0.0));
        assert!((y + view_h / 2.0 - (40.0 * pitch + cell / 2.0)).abs() < 0.01);
        assert_eq!(center_offset(flat.top(1), cell, view_h, 0.0), 0.0);
        let sep = RowTable::for_list(30, Some(10), 4, pitch, S);
        let row = sep.row_of_pos(12).unwrap();
        assert_eq!(row, 4);
        assert!(in_view(sep.top(row), cell, center_offset(sep.top(row), cell, view_h, 0.0), view_h, 0.0));
    }
}
