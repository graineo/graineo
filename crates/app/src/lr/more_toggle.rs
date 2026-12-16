//! "Mehr …" toggle (concept "Import- und Export-Fenster entschlackt", stage 3): a quiet link with an arrow at the end
//! of a group's rows (the rare values) or of the whole list (the rare groups). The state is kept per id while the app
//! runs; the caller draws the rare rows when [`more_toggle`] says so.

use super::*;

fn state_id(salt: &str) -> egui::Id {
    egui::Id::new(("lr-more-toggle", salt))
}

/// Is the toggle `salt` open?
pub fn more_open(ctx: &egui::Context, salt: &str) -> bool {
    ctx.data(|d| d.get_temp::<bool>(state_id(salt))).unwrap_or(false)
}

/// Set the toggle `salt` (test aid, or "open it when a rare value is set").
pub fn set_more(ctx: &egui::Context, salt: &str, on: bool) {
    ctx.data_mut(|d| d.insert_temp(state_id(salt), on));
}

/// The link "Mehr …" (closed) or "Weniger" (open) with an arrow; a click flips the state. Returns whether the rare part
/// is open now.
pub fn more_toggle(ui: &mut egui::Ui, salt: &str) -> bool {
    let mut open = more_open(ui.ctx(), salt);
    let text = if open { crate::tr("Weniger") } else { crate::tr("Mehr …") };
    let font = egui::FontId::monospace(SMALL_SIZE);
    let width = ui.painter().layout_no_wrap(text.to_string(), font.clone(), TEXT_DIM()).size().x;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width + 18.0, 22.0), egui::Sense::click());
    let color = if resp.hovered() { TEXT_STRONG() } else { TEXT_DIM() };
    let g = ui.painter().layout_no_wrap(text.to_string(), font, color);
    let cy = rect.center().y;
    let s = Stroke::new(1.2, color);
    let cx = rect.left() + 5.0;
    let p = ui.painter();
    if open {
        p.line_segment([egui::pos2(cx - 3.0, cy - 1.5), egui::pos2(cx, cy + 1.5)], s);
        p.line_segment([egui::pos2(cx, cy + 1.5), egui::pos2(cx + 3.0, cy - 1.5)], s);
    } else {
        p.line_segment([egui::pos2(cx - 1.5, cy - 3.0), egui::pos2(cx + 1.5, cy)], s);
        p.line_segment([egui::pos2(cx + 1.5, cy), egui::pos2(cx - 1.5, cy + 3.0)], s);
    }
    p.galley(egui::pos2(rect.left() + 14.0, cy - g.size().y / 2.0), g, color);
    if resp.clicked() {
        open = !open;
        set_more(ui.ctx(), salt, open);
    }
    open
}
