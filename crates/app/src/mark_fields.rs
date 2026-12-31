//! Small fields for descriptive marks, shared by the import window and the metadata templates: the keywords as round
//! marks with a field to add more, the stars, the colour label.

use eframe::egui;

use crate::lr;

/// The parts of a comma separated list.
pub(crate) fn split_list(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// The keywords as marks (a click removes one) and a field "+ hinzufügen" (↩, a comma or leaving it adds). Returns the
/// new list when it changed.
pub(crate) fn keywords(ui: &mut egui::Ui, salt: &str, list: &[String]) -> Option<Vec<String>> {
    let id = egui::Id::unique(("keyword-new", salt));
    let mut new: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let mut remove = None;
    let mut add = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        for (i, k) in list.iter().enumerate() {
            let r = keyword_mark(ui, k);
            lr::hover_tip(ui, &r, &crate::trf!("„{k}“ entfernen (Klick)", k = k));
            if r.clicked() {
                remove = Some(i);
            }
        }
        let w = 110.0_f32.min(ui.available_width().max(60.0));
        let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut new).id(id.with("field")).hint_text(crate::tr("+ hinzufügen")).desired_width(w));
        add = (r.lost_focus() && !ui.input(|i| i.key_pressed(egui::Key::Escape))) || new.contains(',');
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !new.trim().is_empty() {
            // the next one can be typed right away
            r.request_focus();
        }
    });
    let mut out = list.to_vec();
    if let Some(i) = remove {
        out.remove(i);
    } else if add {
        for k in split_list(&new) {
            if !out.contains(&k) {
                out.push(k);
            }
        }
        new.clear();
    }
    ui.data_mut(|d| d.insert_temp(id, new));
    (out != list).then_some(out)
}

/// A keyword as a round mark (the keyword itself, never translated).
fn keyword_mark(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let (fill, fg) = lr::token_colors(lr::TokenGroup::Name);
    let g = lr::elided(ui.painter(), text, lr::token_font(), fg, (ui.max_rect().width() - 24.0).max(40.0));
    let size = egui::vec2(g.size().x + 16.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if resp.hovered() { fill.lerp_to_gamma(fg, 0.12) } else { fill };
    ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, fg);
    resp
}

/// Five stars showing `shown`; returns the number clicked.
pub(crate) fn stars(ui: &mut egui::Ui, shown: u8) -> Option<u8> {
    ui.spacing_mut().item_spacing.x = 2.0;
    let mut clicked = None;
    for s in 1..=5u8 {
        let (rect, r) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
        lr::paint_rating_star(ui.painter(), rect.center(), 15.0, shown >= s, r.hovered());
        lr::hover_tip(ui, &r, &crate::trf!("{n} Sterne", n = s));
        if r.clicked() {
            clicked = Some(s);
        }
    }
    clicked
}

/// The five colour labels with `shown` marked; returns the one clicked.
pub(crate) fn labels(ui: &mut egui::Ui, salt: &str, shown: u8) -> Option<u8> {
    let names = crate::label_names_ui::tips(false);
    let cells: Vec<_> = (1..=5u8).map(|e| (lr::Cell::Color(lr::LABEL(e)), shown == e, names[e as usize - 1].as_str())).collect();
    crate::label_names_ui::cells(ui, salt, |ui| lr::cell_group_sized(ui, salt, &cells, 26.0, 22.0).0).map(|i| i as u8 + 1)
}
