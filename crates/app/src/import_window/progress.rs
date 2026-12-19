//! The progress view the import window turns into after the start: the same modal, a fixed small size in the middle, no
//! photos, no checks. A title, the bar, "37 von 1 204", the name of the file being copied and two buttons: "Abbrechen"
//! (asks first, the service's question) and the gold "Im Hintergrund" (also ↩ and Esc), which closes the view while the
//! import goes on in the service (the ring on the import symbol of the head QUELLE shows that, a click on it brings
//! this view back). Pause stays in the activity list. When the run is through, one line says how it ended ("Fertig ·
//! 1 204 Fotos", yellow or red when something went wrong) with "Zeigen" (the photos just imported) and the gold "Fertig".

use super::*;
use library::import_service::Status as St;

/// Fixed size of the view.
const SIZE: egui::Vec2 = egui::vec2(420.0, 200.0);
/// Space around the content.
const PAD: f32 = 20.0;

/// Draw the view; the answer: `Primary` = "Im Hintergrund" while it runs, "Zeigen" when it is through, `Cancel` =
/// "Abbrechen" while it runs (the question follows), "Fertig" when it is through.
pub(super) fn show(ctx: &egui::Context, imp: &mut Import, f: &Frame) -> Answer {
    let mut answer = Answer::Open;
    let done = imp.finished.is_some();
    let frame = egui::Frame::new().fill(lr::WINDOW()).stroke(egui::Stroke::new(1.0, lr::RULE())).corner_radius(10);
    let modal = egui::Modal::new(egui::Id::unique("import-window")).frame(frame).backdrop_color(Color32::from_black_alpha(150)).show(ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
        let inner = rect.shrink(PAD);
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
        body.set_clip_rect(inner.expand(2.0).intersect(ui.clip_rect()));
        body.spacing_mut().item_spacing = egui::vec2(lr::ITEM_GAP, 6.0);
        title(&mut body);
        body.add_space(16.0);
        match (&imp.finished, f.order_view) {
            (Some(fin), _) => finished_line(&mut body, fin),
            (None, Some(o)) => running(&mut body, o),
            (None, None) => dialog::progress(&mut body, None, crate::tr("Wird abgeschlossen …")),
        }
        // the buttons at the bottom edge
        let row = egui::Rect::from_min_max(egui::pos2(inner.left(), inner.bottom() - lr::CONTROL_H - 2.0), inner.max);
        let mut buttons = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::right_to_left(egui::Align::Center)));
        buttons.spacing_mut().item_spacing.x = lr::ITEM_GAP;
        let font = egui::TextStyle::Button.resolve(buttons.style());
        let painter = buttons.painter().clone();
        let width = |t: &str| painter.layout_no_wrap(t.to_string(), font.clone(), lr::TEXT()).size().x + 28.0;
        if done {
            let text = crate::tr("Fertig");
            if lr::main_button_min(&mut buttons, &text, true, width(&text)).clicked() {
                answer = Answer::Cancel;
            }
            if imp.finished.as_ref().is_some_and(|x| x.photos > 0) {
                let text = crate::tr("Zeigen");
                if lr::secondary_button_min(&mut buttons, None, &text, width(&text)).clicked() {
                    answer = Answer::Primary;
                }
            }
            // what the short line leaves out (errors, photos already elsewhere, the card to eject) is in the full result
            if imp.finished.as_ref().is_some_and(|x| x.verdict != dialog::Verdict::Green || x.twins_new > 0 || x.card.is_some() || !x.details.is_empty()) {
                let text = crate::tr("Details");
                if lr::secondary_button_min(&mut buttons, None, &text, width(&text)).clicked() {
                    imp.result_open = true;
                }
            }
        } else {
            let text = crate::tr("Im Hintergrund");
            if lr::main_button_min(&mut buttons, &text, true, width(&text)).clicked() {
                answer = Answer::Primary;
            }
            let text = crate::tr("Abbrechen");
            if lr::secondary_button_min(&mut buttons, None, &text, width(&text)).clicked() {
                answer = Answer::Cancel;
            }
        }
    });
    // ↩ and Esc are the gold button: "Im Hintergrund" while it runs (never a cancel), "Fertig" when it is through
    if modal.is_top_modal && answer == Answer::Open {
        if !modal.any_popup_open && !ctx.egui_wants_keyboard_input() {
            // taken, so nothing behind the view reacts to the same key
            let key = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) | i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            if key {
                answer = if done { Answer::Cancel } else { Answer::Primary };
            }
        }
    }
    if !done {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    answer
}

/// "IMPORTIEREN" in the head's capitals.
fn title(ui: &mut egui::Ui) {
    let mut job = egui::text::LayoutJob::default();
    job.append(&crate::tr("Importieren").to_uppercase(), 0.0, egui::TextFormat { font_id: lr::semibold(13.0), color: lr::TEXT_STRONG(), extra_letter_spacing: 1.8, ..Default::default() });
    ui.label(job);
}

/// The running order: the bar, how many of how many, the file; a waiting or halted order says why in one line.
fn running(ui: &mut egui::Ui, o: &library::import_service::OrderView) {
    let waiting = !matches!(o.status, St::Running | St::Finished);
    if o.mode == Mode::InPlace || waiting {
        // "Hinzufügen" counts no copies; a waiting or halted order must not claim to run
        dialog::progress(ui, if waiting { Some(share(o)) } else { None }, "");
        ui.add_space(4.0);
        ui.add(egui::Label::new(egui::RichText::new(status::order_text(o)).color(if waiting { lr::STATE_WARN() } else { lr::TEXT() })).truncate());
        return;
    }
    dialog::progress(ui, Some(share(o)), "");
    ui.add_space(4.0);
    ui.label(egui::RichText::new(crate::trf!("{a} von {b}", a = dialog::number(o.copied), b = dialog::number(o.photos))).monospace().color(lr::TEXT()));
    if !o.current.is_empty() {
        ui.add(egui::Label::new(egui::RichText::new(&o.current).small().color(lr::TEXT_DIM())).truncate());
    }
}

/// How far the copying is (0…1): the bytes, else the photos.
fn share(o: &library::import_service::OrderView) -> f32 {
    if o.bytes_total > 0 {
        o.bytes as f32 / o.bytes_total as f32
    } else {
        o.copied as f32 / o.photos.max(1) as f32
    }
}

/// One line for the end of the run: "Fertig · 1 204 Fotos" (green dot), or what the result says (yellow or red dot).
fn finished_line(ui: &mut egui::Ui, fin: &Finished) {
    let (dot, text) = match fin.verdict {
        dialog::Verdict::Green => (lr::STATE_OK(), crate::trf!("Fertig · {a}", a = dialog::count(fin.photos, crate::tr("Foto"), crate::tr("Fotos")))),
        dialog::Verdict::Yellow => (lr::STATE_WARN(), crate::menu::i18n::tr_msg(&fin.summary).into_owned()),
        dialog::Verdict::Red => (lr::STATE_ERROR(), crate::menu::i18n::tr_msg(&fin.summary).into_owned()),
    };
    ui.horizontal_top(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 16.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 5.0, dot);
        ui.add(egui::Label::new(egui::RichText::new(text).color(lr::TEXT())).wrap());
    });
}
