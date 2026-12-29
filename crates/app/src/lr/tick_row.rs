//! A row of a list of ticks: box and name, behind it a value in grey, the whole row clickable. Used by the window
//! "Metadatenfelder" and the dialog "Metadaten kopieren" (there also with the third state "partly").

use super::*;

/// Height of a row.
pub const TICK_ROW_H: f32 = 22.0;
/// Where the name starts, from the left end of the row.
pub const TICK_NAME_X: f32 = 24.0;

/// The box of a [`tick_row`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickMark {
    Off,
    /// some of what the row stands for (a dash)
    Partly,
    On,
}

impl From<bool> for TickMark {
    fn from(on: bool) -> Self {
        if on { TickMark::On } else { TickMark::Off }
    }
}

/// One line of `text`, cut with "…" at `max`.
pub fn elided(painter: &egui::Painter, text: &str, font: egui::FontId, color: Color32, max: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: max.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    painter.layout_job(job)
}

/// The row, `width` wide; the value column starts `name_w` after the name's start. Texts as shown (translated); a
/// value of several lines shows on one. The caller adds the tooltip and acts on the click. Returns the response and
/// whether name or value was cut.
pub fn tick_row(ui: &mut egui::Ui, width: f32, mark: TickMark, name: &str, name_w: f32, value: &str) -> (egui::Response, bool) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, TICK_ROW_H), egui::Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, mark == TickMark::On, name));
    let p = ui.painter_at(rect);
    let hot = resp.hovered() || resp.has_focus();
    if hot {
        p.rect_filled(rect, 0.0, HOVER_FILL());
    }
    let box_r = egui::Rect::from_center_size(egui::pos2(rect.left() + 9.0, rect.center().y), egui::vec2(12.0, 12.0));
    p.rect(box_r, 1.0, FIELD_FILL(), egui::Stroke::new(1.0, if hot { FIELD_FOCUS() } else { FIELD_FRAME() }), egui::StrokeKind::Inside);
    let stroke = egui::Stroke::new(1.5, TEXT_STRONG());
    match mark {
        TickMark::Off => {}
        TickMark::Partly => {
            p.line_segment([box_r.left_center() + egui::vec2(3.0, 0.0), box_r.right_center() - egui::vec2(3.0, 0.0)], stroke);
        }
        TickMark::On => {
            let b = box_r.center_bottom() + egui::vec2(-1.0, -3.0);
            p.line_segment([box_r.left_center() + egui::vec2(2.5, 0.0), b], stroke);
            p.line_segment([b, box_r.right_top() + egui::vec2(-2.5, 3.0)], stroke);
        }
    }
    let font = egui::FontId::proportional(UI_SIZE);
    let name_g = elided(&p, name, font.clone(), if hot { TEXT_STRONG() } else { TEXT() }, name_w - 8.0);
    let mut cut = name_g.elided;
    p.galley(egui::pos2(rect.left() + TICK_NAME_X, rect.center().y - name_g.size().y / 2.0), name_g, TEXT());
    if !value.is_empty() {
        let x = rect.left() + TICK_NAME_X + name_w;
        let line = value.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
        let value_g = elided(&p, &line, font, TEXT_DIM(), rect.right() - x - 4.0);
        cut |= value_g.elided || value.contains('\n');
        p.galley(egui::pos2(x, rect.center().y - value_g.size().y / 2.0), value_g, TEXT_DIM());
    }
    (resp, cut)
}
