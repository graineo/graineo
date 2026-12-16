//! Menu button of a window head or list (import: the source; export: the photos and the template): symbol, value and a
//! chevron in a quiet frame, optionally a gold dot ("differs from the template"). The caller opens the menu on the
//! returned response (`egui::Popup::menu`).

use super::*;

/// Height of the button (the height of the main button).
pub const HEAD_MENU_H: f32 = 30.0;

/// The button over at most `max_w`: symbol, `text` (already translated, cut with "…" when too long, whole text as
/// tooltip), chevron. `tip`: German tooltip of the button.
pub fn head_menu_button(ui: &mut egui::Ui, icon: LineIcon, text: &str, max_w: f32, tip: &str) -> egui::Response {
    head_menu_button_ex(ui, icon, text, max_w, tip, false)
}

/// [`head_menu_button`] with a gold dot before the chevron when `modified`.
pub fn head_menu_button_ex(ui: &mut egui::Ui, icon: LineIcon, text: &str, max_w: f32, tip: &str, modified: bool) -> egui::Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let full = ui.painter().layout_no_wrap(text.to_string(), font.clone(), TEXT_STRONG()).size().x;
    let dot_w = if modified { 14.0 } else { 0.0 };
    let chrome = 10.0 + 14.0 + 8.0 + 8.0 + 14.0 + dot_w;
    let w = (full + chrome).min(max_w).max(60.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, HEAD_MENU_H), egui::Sense::click());
    let hot = resp.hovered() || resp.is_pointer_button_down_on();
    let p = ui.painter();
    p.rect(rect, RADIUS_INNER + 1.0, if hot { HOVER_FILL() } else { TILE_FILL() }, Stroke::new(1.0, if hot { TILE_ON_FRAME() } else { CARD_FRAME() }), egui::StrokeKind::Inside);
    let cy = rect.center().y;
    line_icon(p, egui::Rect::from_center_size(egui::pos2(rect.left() + 17.0, cy), egui::vec2(14.0, 14.0)), icon, TEXT_DIM());
    let room = (rect.width() - chrome).max(10.0);
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, TEXT_STRONG());
    job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = p.layout_job(job);
    p.galley(egui::pos2(rect.left() + 32.0, cy - g.size().y / 2.0), g, TEXT_STRONG());
    let cx = rect.right() - 14.0;
    if modified {
        p.circle_filled(egui::pos2(cx - 14.0, cy), 3.0, GOLD());
    }
    let s = Stroke::new(1.3, TEXT_DIM());
    p.line_segment([egui::pos2(cx - 4.0, cy - 2.0), egui::pos2(cx, cy + 2.0)], s);
    p.line_segment([egui::pos2(cx, cy + 2.0), egui::pos2(cx + 4.0, cy - 2.0)], s);
    let tip_text = if modified { format!("{}\n{}", crate::tr(tip), crate::tr("Weicht von der Vorlage ab")) } else { crate::tr(tip).to_string() };
    if full > room + 0.5 {
        hover_tip(ui, &resp, &format!("{text}\n{tip_text}"));
    } else {
        hover_tip(ui, &resp, &tip_text);
    }
    resp
}
