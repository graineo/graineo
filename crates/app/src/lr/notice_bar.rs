//! Notice line of the card windows (design "Import- und Export-Fenster entschlackt"): a warm line over the list with a
//! symbol, one sentence and at most one remedy at the right ("Anderer Ordner …"). Warm for what one should know
//! before starting (a target that does not answer).

use super::*;

/// Kind of a notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    /// something to know before starting (warm)
    Warn,
    /// only information (quiet; e.g. an import that waits behind another)
    Info,
}

/// Height of a notice line.
pub const NOTICE_H: f32 = 32.0;

/// The notice as one line over the available width: symbol, `text` (already translated, cut with "…", whole text as
/// tooltip) and at most one remedy (German key of the button). Returns whether the remedy was clicked. Only what stops
/// the start without a hand is a notice; everything else is a tooltip.
pub fn notice_line(ui: &mut egui::Ui, kind: NoticeKind, text: &str, remedy: Option<&str>) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, NOTICE_H), egui::Sense::hover());
    // (ground, frame, symbol, text): warm text on the warm ground
    let (fill, frame, symbol, color) = match kind {
        NoticeKind::Warn => (NOTICE_FILL(), NOTICE_FRAME(), STATE_WARN(), STATE_WARN()),
        NoticeKind::Info => (TILE_FILL(), CARD_FRAME(), TEXT_DIM(), TEXT_DIM()),
    };
    let icon = if kind == NoticeKind::Info { LineIcon::Clock } else { LineIcon::Warning };
    ui.painter().rect(rect, 6.0, fill, Stroke::new(1.0, frame), egui::StrokeKind::Inside);
    let mut x = rect.right() - 4.0;
    let mut clicked = false;
    if let Some(a) = remedy {
        let font = egui::TextStyle::Button.resolve(ui.style());
        let bw = ui.painter().layout_no_wrap(crate::tr(a).to_string(), font, TEXT()).size().x + 20.0;
        let b = egui::Rect::from_min_size(egui::pos2(x - bw, rect.center().y - 12.0), egui::vec2(bw, 24.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(b).layout(egui::Layout::left_to_right(egui::Align::Center)));
        clicked = secondary_button_sized(&mut child, None, a, bw, 24.0).clicked();
        x -= bw + ITEM_GAP;
    }
    let p = ui.painter();
    line_icon(p, egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), egui::vec2(14.0, 14.0)), icon, symbol);
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), egui::FontId::monospace(SMALL_SIZE), color);
    let room = (x - rect.left() - 34.0 - 4.0).max(20.0);
    let full = p.layout_job(job.clone()).size().x;
    job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = p.layout_job(job);
    p.galley(egui::pos2(rect.left() + 34.0, rect.center().y - g.size().y / 2.0), g, color);
    if full > room + 0.5 {
        hover_tip(ui, &resp, text);
    }
    clicked
}
