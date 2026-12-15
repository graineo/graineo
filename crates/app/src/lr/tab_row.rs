//! Tab row of a fach with tabs (`area_tray`): one segment per tab over the full width, as the other segmented choices
//! ([`seg_frame`], [`seg_ground`]). The names stand when they fit; when not (a narrow panel, a long translation) the
//! row shows the symbols and the names move to the tooltips, so it never cuts a name.

use super::*;

/// Room a name needs inside its segment besides the text.
const TAB_PAD: f32 = 14.0;

/// Do the names of `labels` (translated) fit in `width`, each with its padding?
pub fn tab_names_fit(widths: &[f32], width: f32) -> bool {
    widths.iter().map(|w| w + TAB_PAD).sum::<f32>() <= width
}

/// The tab row over the available width: `tabs` are (German name, symbol); `selected` the chosen index. Returns the
/// index clicked (never the one already chosen).
pub fn tab_row(ui: &mut egui::Ui, selected: usize, tabs: &[(&str, Icon)]) -> Option<usize> {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let w = ui.available_width();
    let names: Vec<String> = tabs.iter().map(|(n, _)| crate::tr(n).to_string()).collect();
    let text_w: Vec<f32> = names.iter().map(|n| ui.painter().layout_no_wrap(n.clone(), font.clone(), TEXT()).size().x).collect();
    let as_names = tab_names_fit(&text_w, w);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, CONTROL_H), egui::Sense::hover());
    let painter = ui.painter().clone();
    seg_frame(&painter, rect);
    let widths: Vec<f32> = if as_names {
        // the spare width is shared equally
        let extra = (w - text_w.iter().map(|t| t + TAB_PAD).sum::<f32>()) / tabs.len().max(1) as f32;
        text_w.iter().map(|t| t + TAB_PAD + extra).collect()
    } else {
        vec![w / tabs.len().max(1) as f32; tabs.len()]
    };
    let base = ui.scope_id().with("lr-tab-row");
    let mut x = rect.left();
    let mut clicked = None;
    for (i, ((_, icon), sw)) in tabs.iter().zip(&widths).enumerate() {
        let seg = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(*sw, CONTROL_H));
        x += sw;
        let resp = ui.interact(seg, base.with(i), egui::Sense::click());
        if resp.clicked() && i != selected {
            clicked = Some(i);
        }
        let active = i == selected;
        seg_ground(&painter, seg, active, resp.hovered(), SEG_ACTIVE());
        let color = if active { TEXT_STRONG() } else if resp.hovered() { TEXT() } else { TEXT_DIM() };
        if as_names {
            let galley = painter.layout_no_wrap(names[i].clone(), font.clone(), color);
            painter.with_clip_rect(seg.shrink(1.0)).galley(seg.center() - galley.size() / 2.0, galley, color);
        } else {
            paint_icon(&painter, egui::Rect::from_center_size(seg.center(), egui::vec2(14.0, 14.0)), *icon, color);
            hover_tip(ui, &resp, &names[i]);
        }
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_give_way_to_symbols_when_they_do_not_fit() {
        assert!(tab_names_fit(&[40.0, 40.0, 40.0], 200.0));
        assert!(!tab_names_fit(&[60.0, 60.0, 60.0], 200.0));
    }
}
