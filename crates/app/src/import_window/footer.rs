//! Foot of the import window (design "Import- und Export-Fenster entschlackt"): at the left the template as a quiet menu
//! (with ⋯) and one quiet line "1,9 GB · 412 GB frei" (during a run how far it is); at the right "Abbrechen Esc" and
//! the one gold button with number and action ("37 Fotos kopieren ↩"). What the button will do is in its words and in
//! the list above; there is no receipt.

use super::*;

/// Width of the template menu.
const TEMPLATE_W: f32 = 150.0;

/// Returns the answer when a button was clicked.
pub(super) fn show(ui: &mut egui::Ui, imp: &mut Import, f: &Frame, can: bool) -> Option<Answer> {
    let mut answer = None;
    let (primary, cancel, active) = if f.running {
        (crate::tr("Im Hintergrund weiter").to_string(), format!("{}  {}", crate::tr("Abbrechen …"), crate::tr("Esc")), true)
    } else if f.done {
        (crate::tr("Zuletzt importiert zeigen").to_string(), format!("{}  {}", crate::tr("Schließen"), crate::tr("Esc")), true)
    } else {
        (format!("{}  ↩", f.button), format!("{}  {}", crate::tr("Abbrechen"), crate::tr("Esc")), can)
    };
    let font = egui::TextStyle::Button.resolve(ui.style());
    let main_w = ui.painter().layout_no_wrap(primary.clone(), font.clone(), lr::TEXT()).size().x + 28.0;
    let cancel_w = ui.painter().layout_no_wrap(cancel.clone(), font, lr::TEXT()).size().x + 24.0;
    let left_w = (ui.available_width() - main_w - cancel_w - 2.0 * lr::ITEM_GAP - 16.0).max(60.0);
    ui.allocate_ui_with_layout(egui::vec2(left_w, lr::CONTROL_H + 4.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if !f.running && !f.done {
            let w = TEMPLATE_W.min(left_w * 0.5);
            template_ui::choose_menu(ui, imp, w);
            template_ui::manage_menu(ui, imp);
            ui.add_space(8.0);
        }
        let (text, warm) = line(imp, f);
        if !text.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(text).size(lr::SMALL_SIZE).color(if warm { lr::STATE_WARN() } else { lr::TEXT_DIM() })).truncate());
        }
    });
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = lr::ITEM_GAP;
        let main = lr::main_button_min(ui, &primary, active, main_w);
        if f.queue_behind && !f.running && !f.done {
            lr::hover_tip(ui, &main, "Ein anderer Import läuft; dieser startet danach");
        }
        if main.clicked() && active {
            answer = Some(Answer::Primary);
        }
        if lr::secondary_button_min(ui, None, &cancel, cancel_w).clicked() {
            answer = Some(Answer::Cancel);
        }
    });
    answer
}

/// The quiet line: before the start what the photos need and what is free ("1,9 GB · 412 GB frei"), during a run how
/// far it is ("14 / 37 · 1,2 GB von 1,9 GB · ≈ 2 Min."). The second value is warm when the room is too small.
fn line(imp: &Import, f: &Frame) -> (String, bool) {
    if let Some(o) = f.order_view.filter(|_| f.running) {
        let done = format!("{} / {}", dialog::number(o.copied), dialog::number(o.photos));
        let data = crate::trf!("{a} von {b}", a = dialog::size(o.bytes), b = dialog::size(o.bytes_total));
        let mut parts = vec![done, data];
        if let Some(s) = status::remaining_secs(o) {
            parts.push(format!("≈ {}", remaining_time(s)));
        }
        return (parts.join(" · "), false);
    }
    if f.done {
        return (String::new(), false);
    }
    let bytes = imp.chosen_tally().bytes;
    if bytes == 0 {
        return (String::new(), false);
    }
    let mut text = dialog::size(bytes);
    let mut warm = false;
    if imp.mode != Mode::InPlace {
        match (f.target_gone, side::target_free(imp)) {
            (false, Some(free)) => {
                warm = free < bytes;
                text = format!("{text} · {}", crate::trf!("{a} frei", a = dialog::size(free)));
            }
            _ => {}
        }
    }
    (text, warm)
}
