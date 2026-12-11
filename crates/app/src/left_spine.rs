//! The collapsed left panel (1.7): a narrow spine of [`lr::RAIL_W`] instead of nothing, as in the design. At the top
//! the button that opens the panel, a hairline, then the folder being viewed (only then) and the first sources of the
//! library as symbols, the shown one on [`lr::ICON_BTN_ON`]. A click on any of them opens the panel; the left edge
//! strip keeps its peek (hover shows the panel for a moment).

use eframe::egui;

use crate::{lr, App};

/// Size of a spine button (design: 36 × 32, symbol 18; the open button 16).
const BUTTON: egui::Vec2 = egui::vec2(36.0, 32.0);

impl App {
    /// The spine's content; true when the panel should open.
    pub(crate) fn left_spine(&mut self, ui: &mut egui::Ui) -> bool {
        let marks = self.lib.spine_marks();
        let mut open = false;
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            open |= open_button(ui);
            ui.add_space(4.0);
            let (r, _) = ui.allocate_exact_size(egui::vec2(20.0, 1.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 0.0, lr::RULE());
            ui.add_space(4.0);
            if marks[0] {
                let name = self.lib.viewed_folder().map(crate::library_ui::view_folder_band::folder_name).unwrap_or_default();
                open |= spine_button(ui, lr::Icon::Folder, 18.0, true, &crate::trf!("Offener Ordner · {a}", a = name));
            }
            // 1.8 (user): a click opens the panel and shows that source
            for (k, icon, tip) in [(1, lr::Icon::SquaresFour, "Alle Fotos"), (2, lr::Icon::PlusCircle, "Schnellsammlung"), (3, lr::Icon::TrayArrowDown, "Zuletzt importiert")] {
                if spine_button(ui, icon, 18.0, marks[k] && !marks[0], crate::tr(tip)) {
                    self.lib.choose_spine_source(k);
                    open = true;
                }
            }
            // 1.8 (user): one symbol per section moved into the left panel (its tray's symbol, the title as tooltip)
            let moved = crate::panel_zones::side_items(crate::panel_zones::Side::Left);
            if !moved.is_empty() {
                ui.add_space(4.0);
                let (r, _) = ui.allocate_exact_size(egui::vec2(20.0, 1.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 0.0, lr::RULE());
                ui.add_space(4.0);
            }
            for (item, title) in moved {
                let icon = match item.split_once('/').map_or("", |(t, _)| t) {
                    "presets" => lr::Icon::Sparkle,
                    "info" => lr::Icon::Info,
                    _ => lr::Icon::Sliders,
                };
                if spine_button(ui, icon, 18.0, false, crate::tr(&title)) {
                    // open the panel with this section open and scrolled into view
                    crate::panel_zones::reveal(&item);
                    open = true;
                }
            }
        });
        open
    }
}

/// One button of the spine: [`lr::TEXT_DIM`], on hover [`lr::HOVER_FILL`] and [`lr::TEXT_STRONG`], the shown source
/// on [`lr::ICON_BTN_ON`].
/// The spine's open button: the chevron at the place of the open panel's collapse chevron (same size and weight as
/// the filmstrip's). Also the darkroom's spine (`darkroom_panel.rs`), so every module reopens its left panel alike.
pub(crate) fn open_button(ui: &mut egui::Ui) -> bool {
    let r = lr::ghost_icon_button(ui, lr::Icon::CaretRight, BUTTON.y, lr::CHEVRON_GLYPH, false, true);
    lr::tip_key(ui, &r, "Leiste ausklappen", "f7");
    r.clicked()
}

fn spine_button(ui: &mut egui::Ui, icon: lr::Icon, glyph: f32, on: bool, tip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(BUTTON, egui::Sense::click());
    let hot = resp.hovered();
    let fill = if hot { lr::HOVER_FILL() } else if on { lr::ICON_BTN_ON() } else { egui::Color32::TRANSPARENT };
    ui.painter().rect_filled(rect, lr::RADIUS_INNER, fill);
    lr::paint_icon(ui.painter(), egui::Rect::from_center_size(rect.center(), egui::vec2(glyph, glyph)), icon, if hot || on { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
    lr::hover_tip(ui, &resp, tip);
    resp.clicked()
}
