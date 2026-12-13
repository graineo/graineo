//! Row with a label on the left and controls right-aligned beside it, that never overflows (Issue #35).
//!
//! A plain `right_to_left` part grows past its left edge when its content is wider than the space left beside the
//! label: state texts and buttons then run over the label and out of the card (Windows, settings → lenses, after
//! "Objektivprofile aktualisieren"). [`split_row`] knows the width the right part needed in the previous frame and
//! arranges the row accordingly:
//! 1. beside the label, right-aligned, when it fits;
//! 2. otherwise on its own line below the label, right-aligned;
//! 3. wrapped onto further lines (right-aligned, each control whole) when it is wider than the whole row.
//!
//! A change of arrangement is laid out again before the frame is shown (`request_discard`), so it never flickers.

/// Remembered width of the right part (unwrapped, in points) and whether it stood beside the label.
#[derive(Clone, Copy)]
struct Measure {
    need: f32,
}

/// Row of `height`: `left` gets `left_width` (a label, painted or added), `right` is laid out right to left beside it
/// or – when it does not fit – below it (see the module). Returns the right part's response.
pub fn split_row(ui: &mut egui::Ui, height: f32, left_width: f32, left: impl FnOnce(&mut egui::Ui), right: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let id = ui.next_auto_id().with("split-row");
    let full = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let beside = (full - left_width - gap).max(0.0);
    let known: Option<Measure> = ui.data(|d| d.get_temp(id));
    let fits = known.is_none_or(|m| m.need <= beside + 0.5);
    let (response, need) = if fits {
        let inner = ui.allocate_ui_with_layout(egui::vec2(full, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.allocate_ui_with_layout(egui::vec2(left_width, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(left_width);
                ui.set_max_width(left_width);
                left(ui);
            });
            let r = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                no_text_wrap(ui);
                right(ui);
            });
            // the part may have grown past its left edge: its own rect tells the width it needed
            r.response
        });
        let w = inner.inner.rect.width();
        (inner.inner, w)
    } else {
        ui.allocate_ui_with_layout(egui::vec2(full, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_height(height);
            left(ui);
        });
        let r = ui.allocate_ui_with_layout(egui::vec2(full, height), egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true), |ui| {
            no_text_wrap(ui);
            ui.set_min_height(height);
            right(ui);
        });
        let one_line = r.response.rect.height() <= height + 1.0;
        let w = r.response.rect.width();
        // wrapped: the unwrapped width is unknown, but it is more than the row (stays below until it fits on one line)
        let need = if one_line { w } else { known.map_or(full + 1.0, |m| m.need.max(full + 1.0)) };
        (r.response, need)
    };
    let now_fits = need <= beside + 0.5;
    if known.is_none_or(|m| (m.need - need).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, Measure { need }));
    }
    if now_fits != fits {
        ui.ctx().request_discard("split_row: arrangement changed");
    }
    response
}

/// [`split_row`] whose left part has no fixed width (a segmented choice, a label of any length): its width is
/// measured like the right part's and remembered from the previous frame.
pub fn split_row_auto(ui: &mut egui::Ui, height: f32, left: impl FnOnce(&mut egui::Ui), right: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let id = ui.next_auto_id().with("split-row-left");
    let full = ui.available_width();
    let known: Option<f32> = ui.data(|d| d.get_temp(id));
    let left_width = known.unwrap_or(full).min(full);
    let mut measured = left_width;
    let r = split_row(ui, height, left_width, |ui| {
        // the part's own width, not the column it was given
        let inner = ui.scope(|ui| left(ui));
        measured = inner.response.rect.width();
    }, right);
    if known.is_none_or(|w| (w - measured).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, measured));
        ui.ctx().request_discard("split_row_auto: left part measured");
    }
    r
}

/// Texts in the right part stay whole: a state or a button caption is never broken inside the row.
fn no_text_wrap(ui: &mut egui::Ui) {
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run a few passes of a settings-like row `width` wide; returns (label rect, rects of the right part's widgets).
    fn layout(width: f32, buttons: usize) -> (egui::Rect, Vec<egui::Rect>, Vec<(&'static str, egui::Rect, egui::Rect)>) {
        let ctx = egui::Context::default();
        let mut out = (egui::Rect::NOTHING, Vec::new(), Vec::new());
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width + 40.0, 400.0))), ..Default::default() };
            let _ = crate::ui_test::run(&ctx, input, |ui| {
                ui.set_width(width);
                let mut label = egui::Rect::NOTHING;
                let mut right = Vec::new();
                split_row(
                    ui,
                    28.0,
                    120.0,
                    |ui| label = ui.label("lensfun geladen").rect,
                    |ui| {
                        for i in 0..buttons {
                            right.push(ui.button(format!("Objektivprofile aktualisieren {i}")).rect);
                        }
                        right.push(ui.label("07.12.2026 · f6becae · in Verwendung").rect);
                    },
                );
                out = (label, right, crate::ui_overlap::overflow_pairs(ui.ctx(), egui::Rect::EVERYTHING));
            });
        }
        out
    }

    #[test]
    fn right_part_never_runs_over_the_label_or_out_of_the_row() {
        for (width, buttons) in [(900.0, 0), (900.0, 2), (420.0, 2), (260.0, 2)] {
            let (label, right, overflow) = layout(width, buttons);
            for r in &right {
                assert!(r.left() >= -0.5 && r.right() <= width + 0.5, "{width}/{buttons}: {r:?} outside the row");
                assert!(!r.intersects(label), "{width}/{buttons}: {r:?} over the label {label:?}");
            }
            assert!(overflow.is_empty(), "{width}/{buttons}: {overflow:?}");
        }
    }

    #[test]
    fn fits_beside_the_label_when_there_is_room() {
        let (label, right, _) = layout(900.0, 0);
        assert!(right.iter().all(|r| (r.center().y - label.center().y).abs() < 2.0), "{label:?} {right:?}");
        // too narrow: below the label
        let (label, right, _) = layout(420.0, 2);
        assert!(right.iter().all(|r| r.top() >= label.bottom() - 0.5), "{label:?} {right:?}");
    }
}
