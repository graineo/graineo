//! "Unterordner" of the import window: the folder pattern of an import by date ([`library::folder_pattern`]): the
//! pattern field with a reset button, placeholder chips (a click inserts at the cursor of the field), templates and the
//! path the first chosen photo gets (relative to the target). Every row keeps its place: without "by date" the rows
//! stay, invisible, so nothing below moves.

use super::*;
use library::folder_pattern as fp;

/// The pattern field (its cursor is where a chip inserts).
fn field_id() -> egui::Id {
    egui::Id::new("import-folder-pattern")
}

/// Placeholders as offered: (placeholder, what it stands for).
const CHIPS: [(&str, &str); 5] = [("{YYYY}", "Jahr"), ("{YY}", "Jahr, zweistellig"), ("{MM}", "Monat"), ("{DD}", "Tag"), ("{MMM}", "Monat, englisches Kürzel")];

/// Templates offered below the chips.
const TEMPLATES: [&str; 4] = [fp::DEFAULT, "{YYYY}-{MM}-{DD}", "{YYYY}/{MM}/{DD}", "{YYYY}/{MM}"];

/// A small framed button with fixed text (not translated: placeholders and example paths), in the grey of
/// [`lr::secondary_button`]; `on` = the current choice.
fn chip(ui: &mut egui::Ui, text: &str, w: f32, on: bool) -> egui::Response {
    let font = egui::FontId::monospace(10.5);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 20.0), egui::Sense::click());
    let enabled = ui.is_enabled();
    let (fill, frame) = if !enabled {
        (lr::gray(0x26), lr::gray(0x5a))
    } else if resp.is_pointer_button_down_on() {
        (lr::gray(0x44), lr::gray(0x9a))
    } else if resp.hovered() || on {
        (lr::gray(0x3a), lr::gray(0x8a))
    } else {
        (lr::gray(0x26), lr::gray(0x5a))
    };
    let p = ui.painter();
    p.rect_filled(rect, 0.0, fill);
    p.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, frame), egui::StrokeKind::Inside);
    let fg = if enabled { lr::TEXT() } else { lr::DIMMED() };
    let g = p.layout(text.to_string(), font, fg, rect.width() - 6.0);
    p.galley(rect.center() - g.size() / 2.0, g, fg);
    resp
}

/// Insert `text` into `pattern` at the cursor of the field (at the end if it never had one) and move the cursor
/// behind it.
fn insert_at_cursor(ctx: &egui::Context, pattern: &mut String, text: &str) {
    let chars = egui::TextEdit::load_state(ctx, field_id()).and_then(|s| s.cursor.char_range()).map(|r| r.primary.index.0);
    let at = chars.and_then(|n| pattern.char_indices().nth(n).map(|(i, _)| i)).unwrap_or(pattern.len());
    pattern.insert_str(at, text);
    let after = pattern[..at + text.len()].chars().count();
    let mut state = egui::TextEdit::load_state(ctx, field_id()).unwrap_or_default();
    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(after))));
    state.store(ctx, field_id());
    ctx.memory_mut(|m| m.request_focus(field_id()));
}

/// The rows; `day` = day of the first chosen photo (`YYYY-MM-DD`, for the examples), `name` its file name.
pub(super) fn show(ui: &mut egui::Ui, by_date: &mut bool, pattern: &mut String, day: &str, name: Option<&str>) {
    lr::switch_text(ui, by_date, "nach Aufnahmedatum");
    ui.scope(|ui| {
        if !*by_date {
            ui.set_invisible();
        }
        let w = ui.available_width();
        ui.horizontal(|ui| {
            // the button's real width (French "Par défaut" is longer than "Standard"): the field takes the rest
            let font = egui::TextStyle::Button.resolve(ui.style());
            let reset_w = (ui.painter().layout_no_wrap(crate::tr("Standard").to_string(), font, lr::TEXT()).size().x + 20.0).max(76.0);
            let mut shown = if pattern.trim().is_empty() { fp::DEFAULT.to_string() } else { pattern.clone() };
            let edit = egui::TextEdit::singleline(&mut shown).id(field_id()).font(egui::FontId::monospace(11.0)).desired_width(w - reset_w - lr::ITEM_GAP - 8.0);
            let r = lr::text_field(ui, edit);
            lr::hover_tip(ui, &r, "Ordnermuster: „/“ trennt Unterordner");
            if r.changed() {
                *pattern = shown;
            }
            let default = fp::effective(pattern) == fp::DEFAULT;
            let reset = ui.add_enabled_ui(!default, |ui| lr::secondary_button_sized(ui, None, "Standard", reset_w, 22.0)).inner;
            lr::hover_tip(ui, &reset, &crate::trf!("Zurück auf {p}", p = fp::DEFAULT));
            if reset.clicked() {
                pattern.clear();
            }
        });
        // placeholders: a click inserts at the cursor
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let cw = (w - 4.0 * 6.0) / CHIPS.len() as f32;
            for (token, what) in CHIPS {
                let r = chip(ui, token, cw, false);
                let example = fp::apply(token, day).to_string_lossy().into_owned();
                lr::hover_tip(ui, &r, &crate::trf!("{w} – z. B. {e}", w = crate::tr(what), e = example));
                if r.clicked() {
                    if pattern.trim().is_empty() {
                        *pattern = fp::DEFAULT.to_string();
                    }
                    insert_at_cursor(ui.ctx(), pattern, token);
                }
            }
        });
        // templates, shown as the folder they make for the example day (two rows of two: the long ones fit)
        let tw = (w - 6.0) / 2.0;
        for row in TEMPLATES.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for &t in row {
                    let example = fp::parts(t, day).join("/");
                    let on = fp::effective(pattern) == t;
                    let r = chip(ui, &example, tw, on);
                    lr::hover_tip(ui, &r, &crate::trf!("Vorlage {p}", p = t));
                    if r.clicked() {
                        *pattern = if t == fp::DEFAULT { String::new() } else { t.to_string() };
                    }
                }
            });
        }
        // where the first chosen photo goes (relative to the target); an unknown {word} stays text: said here
        let unknown = fp::unknown(fp::effective(pattern));
        let (line, color) = if !unknown.is_empty() {
            (crate::trf!("Kein Platzhalter: {w}", w = unknown.join(" ")), lr::STATE_WARN())
        } else {
            let folder = fp::parts(pattern, day).join("/");
            (name.map(|n| format!("→ {folder}/{n}")).unwrap_or_else(|| format!("→ {folder}/")), lr::TEXT_DIM())
        };
        ui.add(egui::Label::new(egui::RichText::new(line).small().color(color)).truncate());
    });
}
