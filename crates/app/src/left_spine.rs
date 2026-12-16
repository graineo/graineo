//! The darkroom's open button.

use eframe::egui;

use crate::lr;

/// Size of a spine button (36 × 32, symbol 18; the open button 16).
const BUTTON: egui::Vec2 = egui::vec2(36.0, 32.0);

/// The darkroom's button for reopening its collapsed left panel.
pub(crate) fn open_button(ui: &mut egui::Ui) -> bool {
    let r = lr::ghost_icon_button(ui, lr::Icon::CaretRight, BUTTON.y, lr::CHEVRON_GLYPH, false, true);
    lr::tip_key(ui, &r, "Leiste ausklappen", "f7");
    r.clicked()
}
