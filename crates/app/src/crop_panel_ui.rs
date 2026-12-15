//! Layout pieces of the tray "Crop & Straighten" (`crop_panel` in main.rs): the tool strip at the top, the rotate
//! row and the footer with Cancel / Done. Drawing only: the panel owns the state and applies what was clicked.
//!
//! The tray is laid out in three cards (user 11.12.2026, "aufgeräumt"): the tool strip, the settings of the chosen
//! tool in groups (`lr::subheading`), the footer. Every row of a group uses the label column of
//! [`lr::field_label`]; controls start at the value column and end at the right edge.

use crate::lr;

/// Height of a cell of the tool strip: the symbol above, its capital name below.
const CELL_H: f32 = 44.0;
/// Font sizes tried for the names, largest first: the first size at which every name fits its cell wins.
const NAME_SIZES: [f32; 3] = [10.0, 9.5, 9.0];
/// Letter spacing of the names.
const NAME_SPACING: f32 = 0.4;
/// Room left and right of a name inside its cell.
const NAME_MARGIN: f32 = 4.0;
/// Gap between the two rows of the strip when the names do not fit side by side.
const ROW_GAP: f32 = 4.0;
/// Width of the buttons of the footer (both the same, so the pair reads as one block).
const FOOTER_BUTTON_W: f32 = 92.0;

/// How many cells each row of the strip holds: all in one row when the widest name (`name_w`) fits a cell of
/// `room / n`, otherwise two rows that both fill the width (the first one the larger half). Pure, tested.
fn rows(n: usize, name_w: f32, room: f32) -> Vec<usize> {
    if n == 0 {
        return Vec::new();
    }
    if name_w + 2.0 * NAME_MARGIN <= room / n as f32 || n < 4 {
        return vec![n];
    }
    let first = n.div_ceil(2);
    vec![first, n - first]
}

/// Tool strip: the tools as equal cells in the frame of the app's segmented choices, a symbol above and the capital
/// name below; the chosen tool filled as a chosen segment. One row when the names fit side by side, else two rows
/// that both end flush at the right edge (no hanging gap). `items`: symbol, name, tooltip. Returns the clicked cell.
pub fn tool_strip(ui: &mut egui::Ui, id: &str, items: &[(lr::Icon, &str, &str)], selected: Option<usize>) -> Option<usize> {
    let room = ui.available_width();
    let painter = ui.painter().clone();
    let widest = |size: f32| items.iter().map(|(_, name, _)| lr::caps_spaced(&painter, name, egui::FontId::proportional(size), lr::TEXT(), NAME_SPACING).size().x).fold(0.0, f32::max);
    // the largest size at which the names fit one row; in two rows the cells are wider, the largest size always fits
    let one_row = |size: f32| rows(items.len(), widest(size), room).len() == 1;
    let size = NAME_SIZES.into_iter().find(|s| one_row(*s)).unwrap_or(NAME_SIZES[0]);
    let layout = rows(items.len(), widest(size), room);
    let height = layout.len() as f32 * CELL_H + (layout.len().saturating_sub(1)) as f32 * ROW_GAP;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(room, height), egui::Sense::hover());
    let mut clicked = None;
    let mut i = 0;
    for (r, &count) in layout.iter().enumerate() {
        let row = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.top() + r as f32 * (CELL_H + ROW_GAP)), egui::vec2(room, CELL_H));
        lr::seg_frame(&painter, row);
        let cell_w = room / count as f32;
        for c in 0..count {
            let (icon, name, tip) = items[i];
            // whole points, so neighbouring cells meet without a seam
            let left = (row.left() + c as f32 * cell_w).round();
            let right = if c + 1 == count { row.right() } else { (row.left() + (c + 1) as f32 * cell_w).round() };
            let cell = egui::Rect::from_x_y_ranges(left..=right, row.y_range());
            let resp = ui.interact(cell, ui.scope_id().with((id, i)), egui::Sense::click());
            let on = selected == Some(i);
            lr::seg_ground(&painter, cell, on, resp.hovered(), lr::SEG_ACTIVE());
            let color = if on { lr::TEXT_STRONG() } else if resp.hovered() { lr::TEXT() } else { lr::TEXT_DIM() };
            lr::paint_icon(&painter, egui::Rect::from_center_size(egui::pos2(cell.center().x, cell.top() + 15.0), egui::vec2(16.0, 16.0)), icon, color);
            let g = lr::caps_spaced(&painter, name, egui::FontId::proportional(size), color, NAME_SPACING);
            painter.with_clip_rect(cell.shrink(2.0)).galley(egui::pos2(cell.center().x - g.size().x / 2.0, cell.bottom() - 8.0 - g.size().y), g, color);
            if !tip.is_empty() {
                lr::hover_tip(ui, &resp, tip);
            }
            if resp.clicked() {
                clicked = Some(i);
            }
            i += 1;
        }
    }
    clicked
}

/// Label of a row of controls [`lr::CONTROL_H`] high, in the label column of [`lr::field_label`].
pub fn row_label(ui: &mut egui::Ui, text: &str) {
    lr::field_label_sized(ui, text, 96.0, lr::CONTROL_H);
}

/// A label and a drop-down menu filling the value column (as the row "Format"), for a choice whose names are too
/// long for segments side by side in the narrow tray. Returns: was the value changed?
pub fn labeled_menu<T: PartialEq + Copy>(ui: &mut egui::Ui, label: &str, id: &str, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        row_label(ui, crate::tr(label));
        ui.spacing_mut().interact_size.y = lr::CONTROL_H;
        let shown = options.iter().find(|(v, _)| v == value).map_or("", |(_, l)| l);
        lr::combo(id).selected_text(egui::RichText::new(crate::tr(shown)).color(lr::TEXT_STRONG())).width(ui.available_width()).show_ui(ui, |ui| {
            for (v, l) in options {
                if lr::menu_item_checked(ui, v == value, crate::tr(l), "", true) && v != value {
                    *value = *v;
                    changed = true;
                }
            }
        });
    });
    changed
}

/// Width of the "Auto" button at the right end of a group heading ([`auto_in_heading`]).
pub const AUTO_W: f32 = 56.0;

/// The compact automatic button of a section header inside the right end of a group heading (`lr::subheading_with`
/// with [`AUTO_W`]), so it needs no row of its own. Returns whether it was clicked.
pub fn auto_in_heading(ui: &mut egui::Ui, auto: engine::auto::Auto, state: crate::sections::head::AutoChip, tip: &str) -> bool {
    let (r, _) = ui.allocate_exact_size(egui::vec2(AUTO_W, ui.available_height()), egui::Sense::hover());
    crate::sections::head::auto_chip_at(ui, r, ui.scope_id().with("heading-auto-chip"), auto, state, tip).clicked() && state != crate::sections::head::AutoChip::Busy
}

/// What the rotate row asked for.
#[derive(Default)]
pub struct Rotate {
    /// rotate by 90°: `true` clockwise
    pub turn: Option<bool>,
    /// the "draw a line along the horizon" button was clicked
    pub line: bool,
}

/// Row "Drehen": the two 90° buttons in the value column; with `line` (`Some(on)`) the button for drawing a line
/// along the horizon at the right edge.
pub fn rotate_row(ui: &mut egui::Ui, line: Option<bool>) -> Rotate {
    let mut out = Rotate::default();
    ui.horizontal(|ui| {
        row_label(ui, crate::tr("Drehen"));
        if lr::icon_button(ui, lr::Icon::RotCcw, false) {
            out.turn = Some(false);
        }
        if lr::icon_button(ui, lr::Icon::RotCw, false) {
            out.turn = Some(true);
        }
        if let Some(on) = line {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), lr::CONTROL_H), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                out.line = lr::icon_button_hint(ui, lr::Icon::Ruler, on, crate::tr("Horizont begradigen: Linie entlang einer Kante ziehen"));
            });
        }
    });
    out
}

/// What the footer asked for.
#[derive(Default)]
pub struct Footer {
    pub cancel: bool,
    pub done: bool,
}

/// Footer of the tray: "Abbrechen" (secondary) and "Fertig" (the main button of this view) at the right edge, equally
/// wide, as the footers of the app's dialogs and of Print.
pub fn footer(ui: &mut egui::Ui) -> Footer {
    let mut out = Footer::default();
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 24.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = lr::ITEM_GAP;
        let b = lr::main_button_min(ui, "Fertig", true, FOOTER_BUTTON_W);
        lr::hover_tip(ui, &b, "Freistellen übernehmen (↩)");
        out.done = b.clicked();
        let b = lr::secondary_button_min(ui, None, "Abbrechen", FOOTER_BUTTON_W);
        lr::hover_tip(ui, &b, "Freistellen verwerfen (Esc)");
        out.cancel = b.clicked();
    });
    out
}

/// A line of fixed height for a short feedback (dimmed small text), so nothing moves when it appears.
pub fn feedback_line(ui: &mut egui::Ui, text: Option<&str>) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), egui::Sense::hover());
    if let Some(m) = text {
        ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, m, egui::TextStyle::Small.resolve(ui.style()), lr::TEXT_DIM());
    }
}

#[cfg(test)]
mod tests {
    use super::rows;

    #[test]
    fn strip_rows_fill_the_width() {
        // names fit side by side: one row
        assert_eq!(rows(5, 40.0, 300.0), vec![5]);
        // too narrow: two rows, the first the larger half, both full width
        assert_eq!(rows(5, 70.0, 300.0), vec![3, 2]);
        assert_eq!(rows(4, 70.0, 200.0), vec![2, 2]);
        // three or fewer always stay in one row
        assert_eq!(rows(3, 200.0, 100.0), vec![3]);
        assert!(rows(0, 10.0, 100.0).is_empty());
    }
}
