//! The "Raster" menu of the library's bottom bar: one button that opens a menu of the grid's optional settings, each a
//! switch with its name, a short line saying what it does and its keyboard shortcut. Today: the jump bar and the
//! group headings; further grid options get a row here.
//!
//! The switches' state stays in [`LibraryView`] (`jump_bar.on`, `group_dividers`, kept per view in
//! `library_view_memory.rs`); [`crate::grid_switches`] only mirrors it for the menu's check marks.

use eframe::egui;

use super::{LibraryView, SortOrder};
use crate::{grid_switches, lr, shortcuts};

/// Width of the menu in points.
const MENU_W: f32 = 360.0;
/// Height of a row: the name and the line below it.
const ROW_H: f32 = 44.0;

impl LibraryView {
    /// ⌥J and the menu entry View → "Sprungleiste": the one place that changes the stored choice.
    pub(crate) fn toggle_jump_bar(&mut self) {
        self.jump_bar.on = !self.jump_bar.on;
    }

    /// The menu entry View → "Erzählband" and the row of the menu "Raster".
    pub(crate) fn toggle_band(&mut self) {
        self.toggle_story_band();
    }

    /// ⌥H and the menu entry View → "Gruppenüberschriften".
    pub(crate) fn toggle_group_heads(&mut self) {
        self.group_dividers = !self.group_dividers;
    }

    /// The two keys, in the grid only (the caller checks that no text field or dialog has the keyboard).
    pub(super) fn grid_switch_keys(&mut self, ctx: &egui::Context) {
        if shortcuts::pressed(ctx, grid_switches::JUMP_BAR) {
            self.toggle_jump_bar();
        }
        if shortcuts::pressed(ctx, grid_switches::GROUP_HEADS) {
            self.toggle_group_heads();
        }
    }

    /// Tells the menu bar what the switches show now (checked only where they apply).
    pub(super) fn publish_grid_switches(&self) {
        let applies = self.jump_bar_applies();
        grid_switches::publish(self.jump_bar.on && applies, self.group_dividers && applies, self.story_band && self.story_band_applies());
    }

    /// One line under "Sprungleiste", worded for the shown sort order.
    fn jump_bar_hint(&self) -> String {
        match self.sort_shown() {
            SortOrder::CaptureTime => crate::tr("Zum Monat springen"),
            SortOrder::Name => crate::tr("Zum Anfangsbuchstaben springen"),
            SortOrder::Stars => crate::tr("Zur Sternezahl springen"),
            SortOrder::Aesthetic => crate::tr("Zum Wertebereich springen"),
            SortOrder::Field(_) => crate::tr("Zum Wert springen"),
            SortOrder::Own if self.sequence_has_groups() => crate::tr("Zum Kapitel springen"),
            SortOrder::Own => crate::tr("Nicht bei dieser Reihenfolge"),
        }
        .to_string()
    }

    /// The button "Raster" and its menu in the bottom bar.
    pub(super) fn grid_options(&mut self, ui: &mut egui::Ui) {
        let (rect, resp) = ui.allocate_exact_size(lr::DRAWN_ICON_BUTTON, egui::Sense::click());
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
        let (fill, fg) = if open || resp.hovered() { (lr::gray(0x2a), lr::gray(0xe8)) } else { (egui::Color32::TRANSPARENT, lr::TEXT()) };
        ui.painter().rect_filled(rect, 0.0, fill);
        lr::paint_drawn_icon(ui.painter(), egui::Rect::from_center_size(rect.center(), egui::vec2(16.0, 16.0)), lr::DrawnIcon::GridOptions, fg);
        if !open {
            lr::hover_tip(ui, &resp, &crate::tr("Raster"));
        }
        let mut popup = egui::Popup::menu(&resp).align(egui::RectAlign::TOP_END).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        // test hook `gridmenu=1`: open once
        if self.grid_menu_test > 0 && !self.visible.is_empty() && (self.grid_menu_test == 2 || matches!(self.source, super::Source::All)) {
            self.grid_menu_test = 0;
            popup = popup.open_memory(egui::SetOpenCommand::Bool(true));
        }
        let applies = self.jump_bar_applies();
        let (jump_hint, heads_hint) = (self.jump_bar_hint(), crate::tr("Monat, Buchstabe, Sterne … zwischen den Fotos").to_string());
        let (jump, heads) = (self.jump_bar.on && applies, self.group_dividers && applies);
        popup.show(|ui| {
            ui.set_width(MENU_W);
            ui.spacing_mut().item_spacing.y = 0.0;
            let why = crate::tr("Nicht bei dieser Reihenfolge");
            let sub = |hint: &str| if applies { hint.to_string() } else { why.to_string() };
            if switch_row(ui, jump, &crate::tr("Sprungleiste"), &sub(&jump_hint), grid_switches::JUMP_BAR, applies) {
                self.toggle_jump_bar();
            }
            if switch_row(ui, heads, &crate::tr("Gruppenüberschriften"), &sub(&heads_hint), grid_switches::GROUP_HEADS, applies) {
                self.toggle_group_heads();
            }
            let band_applies = self.story_band_applies();
            let band_hint = if band_applies { crate::tr("Die ganze Folge als Band") } else { why.clone() };
            if switch_row(ui, self.story_band && band_applies, &crate::tr("Erzählband"), &band_hint, "", band_applies) {
                self.toggle_story_band();
            }
        });
    }
}

/// A row of the menu: the switch, the name above its line, the shortcut right-aligned and dimmed; the whole row is the
/// click area. Locked (`enabled` false): everything dimmed, the line says why. Returns: clicked.
fn switch_row(ui: &mut egui::Ui, on: bool, name: &str, hint: &str, shortcut_id: &str, enabled: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(MENU_W, ROW_H), egui::Sense::click());
    let hot = resp.hovered() && enabled;
    let p = ui.painter();
    if hot {
        p.rect_filled(rect, 0.0, lr::gray(0x36));
    }
    let t = ui.ctx().animate_bool(resp.id, on);
    let sw = egui::Rect::from_min_size(egui::pos2(rect.left() + 12.0, rect.center().y - lr::SWITCH_SIZE.y / 2.0), lr::SWITCH_SIZE);
    lr::switch_paint(p, sw, t, hot, enabled);
    let (title_col, hint_col) = if enabled { (if hot { lr::TEXT_STRONG() } else { lr::TEXT() }, lr::TEXT_DIM()) } else { (lr::TEXT_DIM(), lr::TEXT_DIM().gamma_multiply(0.7)) };
    let x = sw.right() + 12.0;
    let title = p.layout_no_wrap(name.to_string(), egui::TextStyle::Body.resolve(ui.style()), title_col);
    let key = if shortcut_id.is_empty() { String::new() } else { shortcuts::display(shortcut_id) };
    let key_g = p.layout_no_wrap(key, egui::TextStyle::Body.resolve(ui.style()), hint_col);
    let key_w = key_g.size().x;
    let top = rect.top() + 6.0;
    p.galley(egui::pos2(x, top), title.clone(), title_col);
    p.galley(egui::pos2(rect.right() - 12.0 - key_w, top), key_g, hint_col);
    let small = egui::FontId::proportional(lr::UI_SIZE - 1.5);
    let mut job = egui::text::LayoutJob::simple_singleline(hint.to_string(), small, hint_col);
    job.wrap = egui::text::TextWrapping { max_width: rect.right() - 12.0 - x, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = p.layout_job(job);
    p.galley(egui::pos2(x, top + title.size().y + 3.0), g, hint_col);
    resp.clicked() && enabled
}
