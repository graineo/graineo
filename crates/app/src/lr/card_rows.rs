//! Rows inside the body of a box of the import and export windows ([`super::fold_card`]): a row with a quiet label column at the left
//! and the controls after it ([`card_row`]), and a value beside a control ([`side_value`]).

use super::*;

/// Row of a group body: label column at the left (quiet, `label_w` wide), the controls after it; at least
/// [`CONTROL_H`] high.
pub fn card_row(ui: &mut egui::Ui, label: &str, label_w: f32, add: impl FnOnce(&mut egui::Ui)) {
    let w = ui.available_width();
    ui.allocate_ui_with_layout(egui::vec2(w, CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(egui::vec2(w, CONTROL_H));
        let clip = ui.clip_rect();
        ui.set_clip_rect(clip.intersect(egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), clip.y_range())));
        ui.allocate_ui_with_layout(egui::vec2(label_w, CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(label_w);
            if !label.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(crate::tr(label)).size(SMALL_SIZE).color(TEXT_DIM())).truncate());
            }
        });
        add(ui);
    });
}

/// Value beside a control (a slider's file size, a result): quiet small text, right-aligned in the rest of the row.
/// `strong`: the part to stand out (e.g. "2048 × 1365"), drawn larger in [`TEXT_STRONG`] after `lead`.
pub fn side_value(ui: &mut egui::Ui, lead: &str, strong: &str, unit: &str, tip: &str) -> egui::Response {
    let small = egui::FontId::monospace(SMALL_SIZE);
    let mut job = egui::text::LayoutJob::default();
    let gap = |s: &str| if s.is_empty() { 0.0 } else { 6.0 };
    job.append(lead, 0.0, egui::TextFormat { font_id: small.clone(), color: TEXT_DIM(), valign: egui::Align::Center, ..Default::default() });
    job.append(strong, gap(lead), egui::TextFormat { font_id: semibold(13.0), color: TEXT_STRONG(), valign: egui::Align::Center, ..Default::default() });
    job.append(unit, gap(unit), egui::TextFormat { font_id: small, color: TEXT_DIM(), valign: egui::Align::Center, ..Default::default() });
    let g = ui.painter().layout_job(job);
    let room = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(room.max(g.size().x.min(room)), CONTROL_H), egui::Sense::hover());
    let pos = egui::pos2((rect.right() - g.size().x).max(rect.left()), rect.center().y - g.size().y / 2.0);
    ui.painter().with_clip_rect(rect).galley(pos, g, TEXT());
    if !tip.is_empty() {
        hover_tip(ui, &resp, tip);
    }
    resp
}
