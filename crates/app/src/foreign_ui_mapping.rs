//! Drawing of the foreign-label mapping (model: `foreign_ui_model.rs`), the same block in every place that needs it
//! (catalog window, settings → library): one summary line, a question row per value without a match, and the
//! collapsible table "Alle Zuordnungen" in the same place (no second window, no main button of its own: the host's
//! button applies). The block returns what the user changed; the host remembers/applies it.

use eframe::egui;
use egui::Color32;

use crate::foreign_ui_model::{self as model, Row, Rule, Target};
use crate::lr;

/// A change made in the block.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// new target for a value (`Target::Open` forgets the answer)
    Set { native: String, target: Target },
    /// name graineo's labels after the program (set "Eigene")
    Rename([String; 5]),
    /// forget every answer of this program
    Reset,
}

const DOT: f32 = 10.0;
const THUMB: f32 = 28.0;

/// Colour of a foreign colour's dot (fixed per colour, never the theme's accent).
pub fn dot_colour(key: Option<&str>) -> Color32 {
    match key.unwrap_or("") {
        "red" => lr::LABEL(1),
        "yellow" => lr::LABEL(2),
        "green" => lr::LABEL(3),
        "blue" => lr::LABEL(4),
        "purple" => lr::LABEL(5),
        k => lr::FOREIGN_DOT(k),
    }
}

fn dot(ui: &mut egui::Ui, c: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(DOT + 4.0, DOT), egui::Sense::hover());
    ui.painter().circle_filled(egui::pos2(r.left() + DOT / 2.0, r.center().y), DOT / 2.0, c);
}

/// Text of a target in the menu and the table ("Gelb", "Stichwort" …); a label with other values on it says so.
fn target_text(rows: &[Row], t: Target, except: &str) -> String {
    match t {
        Target::Label(n) => {
            let name = crate::label_names_ui::name(n);
            let others = model::others_on(rows, n, except);
            match others.len() {
                0 => name,
                1 => crate::trf!("{z} – fasst {a} zusammen", z = name, a = others[0]),
                _ => crate::trf!("{z} – fasst {a} und {b} zusammen", z = name, a = others[..others.len() - 1].join(", "), b = others[others.len() - 1]),
            }
        }
        _ => crate::tr(model::target_key(t)).to_string(),
    }
}

/// Short text of a target in the closed menu.
fn target_short(t: Target) -> String {
    match t {
        Target::Label(n) => crate::label_names_ui::name(n),
        _ => crate::tr(model::target_key(t)).to_string(),
    }
}

/// The target menu of a row; returns the new target when one was chosen.
fn target_menu(ui: &mut egui::Ui, rows: &[Row], row: &Row, id: &str) -> Option<Target> {
    let mut picked = None;
    let shown = target_short(row.target);
    let r = lr::combo((id, "target", &row.native)).selected_text(shown).width(130.0).show_ui(ui, |ui| {
        for t in Target::MENU {
            let mut text = target_text(rows, t, &row.native);
            if Some(t) == model::suggestion(row).map(Target::Label) {
                text = crate::trf!("{a} (Vorschlag)", a = text);
            }
            if ui.selectable_label(row.target == t, text).clicked() {
                picked = Some(t);
            }
        }
        if row.rule == Rule::Answered {
            ui.separator();
            if ui.selectable_label(false, crate::tr("Antwort vergessen")).clicked() {
                picked = Some(Target::Open);
            }
        }
    });
    lr::hover_tip(ui, &r.response, "Einem graineo-Etikett zuordnen, als Stichwort behalten, nur am Foto merken oder ignorieren");
    picked.filter(|t| *t != row.target)
}

fn count_text(n: usize) -> String {
    crate::dialog::count(n, "Foto", "Fotos")
}

/// Marker of the row the keyboard acts on (same width with and without, so nothing moves).
fn cursor(ui: &mut egui::Ui, on: bool) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, DOT), egui::Sense::hover());
    if on {
        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "›", egui::FontId::proportional(13.0), lr::TEXT());
    }
}

/// Target of a key in the mapping block (no modifier): 1–5 label, K keyword, M remember only, I ignore.
pub fn key_target(k: egui::Key) -> Option<Target> {
    use egui::Key::*;
    Some(match k {
        Num1 => Target::Label(1),
        Num2 => Target::Label(2),
        Num3 => Target::Label(3),
        Num4 => Target::Label(4),
        Num5 => Target::Label(5),
        K => Target::Keyword,
        M => Target::RememberOnly,
        I => Target::Ignore,
        _ => return None,
    })
}

/// Keyboard of the block (only where the host allows it and no text field has focus): ↑/↓ choose the row among
/// `shown`, a target key sets that row's target. Returns the selected row's value.
fn keyboard(ui: &mut egui::Ui, id: &str, shown: &[&Row], edits: &mut Vec<Edit>) -> Option<String> {
    let key = egui::Id::new((id, "mapping-cursor"));
    let mut sel: usize = ui.data(|d| d.get_temp(key)).unwrap_or(0);
    if shown.is_empty() {
        return None;
    }
    sel = sel.min(shown.len() - 1);
    if !ui.ctx().egui_wants_keyboard_input() && !ui.ctx().any_popup_open() {
        let none = egui::Modifiers::NONE;
        ui.input_mut(|i| {
            if i.consume_key(none, egui::Key::ArrowDown) {
                sel = (sel + 1).min(shown.len() - 1);
            }
            if i.consume_key(none, egui::Key::ArrowUp) {
                sel = sel.saturating_sub(1);
            }
            for k in [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::K, egui::Key::M, egui::Key::I] {
                if i.consume_key(none, k) {
                    let row = shown[sel];
                    if let Some(t) = key_target(k).filter(|t| *t != row.target) {
                        edits.push(Edit::Set { native: row.native.clone(), target: t });
                    }
                }
            }
        });
    }
    ui.data_mut(|d| d.insert_temp(key, sel));
    Some(shown[sel].native.clone())
}

/// One question: dot, name, photos, examples, the menu and the suggestion.
fn question(ui: &mut egui::Ui, rows: &[Row], row: &Row, id: &str, examples: &[i64], selected: bool, edits: &mut Vec<Edit>) {
    ui.horizontal(|ui| {
        ui.set_min_height(THUMB + 4.0);
        cursor(ui, selected);
        dot(ui, dot_colour(row.colour.as_deref()));
        ui.add_sized([96.0, 18.0], egui::Label::new(egui::RichText::new(&row.name).color(lr::TEXT())).truncate());
        ui.add_sized([72.0, 18.0], egui::Label::new(egui::RichText::new(count_text(row.count)).color(lr::TEXT_DIM())));
        for &image in examples.iter().take(4) {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(THUMB, THUMB), egui::Sense::hover());
            match crate::foreign_ui_thumbs::texture(ui.ctx(), image) {
                Some(t) => {
                    let s = t.size_vec2();
                    let k = (THUMB / s.x.max(s.y)).min(1.0);
                    let r = egui::Rect::from_center_size(rect.center(), s * k);
                    ui.painter().image(t.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    ui.painter().rect_filled(rect.shrink(2.0), 2.0, lr::gray(0x2a));
                }
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(t) = target_menu(ui, rows, row, id) {
                edits.push(Edit::Set { native: row.native.clone(), target: t });
            }
            if let Some(s) = model::suggestion(row) {
                let r = lr::secondary_button(ui, None, &crate::trf!("{a} übernehmen", a = crate::label_names_ui::name(s)));
                lr::hover_tip(ui, &r, "Vorschlag: die nächste graineo-Farbe. Ohne Wahl bleibt die Farbe offen.");
                if r.clicked() {
                    edits.push(Edit::Set { native: row.native.clone(), target: Target::Label(s) });
                }
            }
        });
    });
}

/// The table "Alle Zuordnungen".
fn table(ui: &mut egui::Ui, rows: &[Row], id: &str, others_without: usize, selected: Option<&str>, edits: &mut Vec<Edit>) {
    egui::Grid::new((id, "table")).num_columns(4).spacing([14.0, 4.0]).striped(false).show(ui, |ui| {
        for h in ["Farbe", "Fotos", "graineo", "Regel"] {
            ui.label(egui::RichText::new(crate::tr(h)).small().color(lr::TEXT_DIM()));
        }
        ui.end_row();
        for row in rows {
            ui.horizontal(|ui| {
                cursor(ui, selected == Some(row.native.as_str()));
                dot(ui, dot_colour(row.colour.as_deref()));
                ui.label(egui::RichText::new(&row.name).color(lr::TEXT()));
            });
            ui.label(egui::RichText::new(crate::dialog::number(row.count)).color(lr::TEXT_DIM()));
            if let Some(t) = target_menu(ui, rows, row, id) {
                edits.push(Edit::Set { native: row.native.clone(), target: t });
            }
            let rule = match row.rule {
                Rule::Table => "eindeutig",
                Rule::Answered => "beantwortet",
                Rule::Open => "noch keine Antwort",
            };
            ui.label(egui::RichText::new(crate::tr(rule)).small().color(lr::TEXT_DIM()));
            ui.end_row();
        }
        if others_without > 0 {
            ui.label(egui::RichText::new(crate::tr("ohne")).color(lr::TEXT_DIM()));
            ui.label(egui::RichText::new(crate::dialog::number(others_without)).color(lr::TEXT_DIM()));
            ui.label(egui::RichText::new("–").color(lr::TEXT_DIM()));
            ui.label("");
            ui.end_row();
        }
    });
    for (l, names) in model::combined(rows) {
        let text = crate::trf!("{z} fasst {a} zusammen", z = crate::label_names_ui::name(l), a = names.join(" + "));
        ui.label(egui::RichText::new(text).small().color(lr::STATE_WARN()));
    }
    ui.horizontal(|ui| {
        if let Some(names) = model::names_after(rows) {
            let program = rows.first().map(|r| model::program_name(r.program)).unwrap_or("");
            let r = lr::secondary_button(ui, None, &crate::trf!("graineo-Etiketten nach {p} benennen", p = program));
            lr::hover_tip(ui, &r, "Stellt die Etikettnamen auf „Eigene“ mit den Namen dieses Programms");
            if r.clicked() {
                edits.push(Edit::Rename(names));
            }
        }
        if rows.iter().any(|r| r.rule == Rule::Answered) {
            let r = lr::secondary_button(ui, None, "Zurücksetzen");
            lr::hover_tip(ui, &r, "Alle Antworten für dieses Programm vergessen; offene Farben werden wieder gefragt");
            if r.clicked() {
                edits.push(Edit::Reset);
            }
        }
    });
}

/// The whole block for one program: summary line with "Alle Zuordnungen", the questions, the table when open.
/// `examples(native)`: photos to show for a value (empty before a takeover). `without`: photos without a label.
/// `keys`: the host lets the block take ↑/↓, 1–5, K, M and I (a modal window where no other shortcut applies).
pub fn show(ui: &mut egui::Ui, id: &str, rows: &[Row], without: usize, expanded: &mut bool, keys: bool, examples: &dyn Fn(&str) -> Vec<i64>) -> Vec<Edit> {
    let mut edits = Vec::new();
    if rows.is_empty() {
        return edits;
    }
    let program = model::program_name(rows[0].program);
    let (_, open) = model::tally(rows);
    let mark = if open == 0 { "✓ " } else { "" };
    // summary left, button right; when both do not fit (French) the button moves below instead of crowding the text
    crate::lr::split_row_auto(
        ui,
        22.0,
        |ui| {
            ui.label(egui::RichText::new(format!("{mark}{program} · {}", model::summary_line(rows))).color(lr::TEXT()));
        },
        |ui| {
            let text = if *expanded { "Zuordnungen ausblenden" } else if open == 0 { "Ändern" } else { "Alle Zuordnungen" };
            if lr::secondary_button(ui, None, text).clicked() {
                *expanded = !*expanded;
            }
        },
    );
    let shown: Vec<&Row> = if *expanded { rows.iter().collect() } else { rows.iter().filter(|r| r.is_open()).collect() };
    let selected = if keys { keyboard(ui, id, &shown, &mut edits) } else { None };
    if *expanded {
        ui.add_space(4.0);
        table(ui, rows, id, without, selected.as_deref(), &mut edits);
    } else {
        for row in shown {
            question(ui, rows, row, id, &examples(&row.native), selected.as_deref() == Some(row.native.as_str()), &mut edits);
        }
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_of_the_mapping_block() {
        assert_eq!(key_target(egui::Key::Num1), Some(Target::Label(1)));
        assert_eq!(key_target(egui::Key::Num5), Some(Target::Label(5)));
        assert_eq!(key_target(egui::Key::K), Some(Target::Keyword));
        assert_eq!(key_target(egui::Key::M), Some(Target::RememberOnly));
        assert_eq!(key_target(egui::Key::I), Some(Target::Ignore));
        // 6–9 are graineo's label keys elsewhere; the block offers the five labels as 1–5
        assert_eq!(key_target(egui::Key::Num6), None);
        assert_eq!(key_target(egui::Key::Num0), None);
    }
}
