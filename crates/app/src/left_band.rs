//! Title band of the left panel (1.9): a row on the window's ground at the top of the left column, with the same font,
//! height and baseline as the title of the right tray (`tool_rail::tool_header`, `darkroom_tray`), so both sides start
//! their cards on one line: "QUELLE" in the library and Develop, "FILM" in the darkroom. At its right the chevron that
//! collapses the column.

use eframe::egui;

use crate::{lr, App};

/// Height of the band: the same as the right tray's header ([`crate::tool_rail::HEAD_SKIP`]: air, row 28, air).
pub const HEIGHT: f32 = crate::tool_rail::HEAD_SKIP;
/// Height of the band's row (the right tray's header row).
const ROW_H: f32 = 28.0;
/// Air above the row in the darkroom (its tray's header: `darkroom_tray`).
pub const TOP: f32 = 6.0;
/// Air above the row in the library and Develop (the right panel's header: `right_panel`).
pub const TOP_DEVELOP: f32 = 4.0;

impl App {
    /// The band at the top of `ui`'s rect: title and the collapse chevron. `top` is the air above the row and `skip` the
    /// band's height, both those of the right tray beside it. Returns whether the chevron was clicked and the rect below
    /// the band (where the first card starts).
    pub(crate) fn left_band(&mut self, ui: &mut egui::Ui, title: &str, collapse_enabled: bool, top: f32, skip: f32) -> (bool, egui::Rect) {
        let full = ui.max_rect();
        let row = egui::Rect::from_min_size(egui::pos2(full.left(), full.top() + top), egui::vec2(full.width(), ROW_H));
        let left = row.left() + crate::sections::card::PAD;
        let buttons = egui::Rect::from_min_max(egui::pos2(left, row.top()), egui::pos2(row.right() - 4.0, row.bottom()));
        let mut collapse = false;
        let r = ui.scope_builder(egui::UiBuilder::new().max_rect(buttons).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            if collapse_enabled {
                let r = lr::ghost_icon_button(ui, lr::Icon::CaretLeft, lr::ICON_BUTTON, lr::CHEVRON_GLYPH, false, true);
                lr::tip_key(ui, &r, "Leiste einklappen", "f7");
                collapse = r.clicked();
            }
            ui.min_rect()
        });
        // the title gets the room left of the chevron, cut with "…"
        let room = (r.inner.left() - 6.0 - left).max(0.0);
        let mut job = egui::text::LayoutJob::default();
        job.append(&crate::tr(title).to_uppercase(), 0.0, egui::TextFormat { font_id: lr::semibold(11.5), color: lr::TEXT_STRONG(), extra_letter_spacing: 1.1, ..Default::default() });
        job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let g = ui.painter().layout_job(job);
        ui.painter().galley(egui::pos2(left, row.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
        (collapse, egui::Rect::from_min_max(egui::pos2(full.left(), full.top() + skip), full.max))
    }
}

#[cfg(test)]
mod tests {
    /// The band is exactly as high as the right tray's header, so both columns start their cards on one line.
    #[test]
    fn band_as_high_as_the_tray_header() {
        assert_eq!(super::HEIGHT, crate::tool_rail::HEAD_SKIP);
        assert_eq!(super::TOP + super::ROW_H + 8.0, super::HEIGHT);
    }
}
