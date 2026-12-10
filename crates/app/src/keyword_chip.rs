//! Keyword chips of the Info panel (KEYWORDS section, content suggestions). A chip that does not fit the panel width
//! wraps into several lines: after a " › " of a keyword path (the separator stays at the line end), inside a word only
//! when the word alone is wider than the line. The × to remove sits in a fixed cell at the top right of the chip, so it
//! is always visible and clickable; chips that fit stay one line, 22 pt high.

use super::*;

/// Separator of a keyword path as shown.
const SEP: &str = " › ";
/// Text inset left and the gap before the × cell.
const PAD_LEFT: f32 = 8.0;
const PAD_RIGHT: f32 = 4.0;
/// The × cell.
const CROSS: f32 = 16.0;
/// Height of a one-line chip; extra lines add one text line each.
const CHIP_H: f32 = 22.0;

/// Breaks `text` into lines no wider than `max_w` (`width` measures a piece of text). Path parts stay whole where
/// possible, " ›" ends a line that continues; a part wider than a line is broken between characters.
pub(super) fn wrap_lines(text: &str, max_w: f32, width: impl Fn(&str) -> f32) -> Vec<String> {
    if width(text) <= max_w {
        return vec![text.to_string()];
    }
    let parts: Vec<&str> = text.split(SEP).collect();
    let mut lines: Vec<String> = vec![String::new()];
    for (i, part) in parts.iter().enumerate() {
        // the " ›" this part carries at its end when another part follows
        let tail = if i + 1 < parts.len() { " ›" } else { "" };
        let piece = format!("{part}{tail}");
        let last = lines.last_mut().expect("one line");
        let candidate = if last.is_empty() { piece.clone() } else { format!("{last} {piece}") };
        if width(&candidate) <= max_w {
            *last = candidate;
            continue;
        }
        if !last.is_empty() {
            lines.push(String::new());
        }
        // the piece alone on a new line; a too-wide one is cut between characters
        let mut cur = String::new();
        for c in piece.chars() {
            let next = format!("{cur}{c}");
            if !cur.is_empty() && width(&next) > max_w {
                lines.last_mut().expect("one line").push_str(&cur);
                lines.push(String::new());
                cur = c.to_string();
            } else {
                cur = next;
            }
        }
        lines.last_mut().expect("one line").push_str(&cur);
    }
    lines.retain(|l| !l.is_empty());
    lines
}

/// Room for a chip in the current wrapped row layout: the whole row, never past the visible edge of the panel.
fn row_width(ui: &egui::Ui) -> f32 {
    (ui.max_rect().right().min(ui.clip_rect().right()) - ui.max_rect().left()).max(40.0)
}

/// Lines of `text` in `font`, fitting `max_w`, as one galley (lines joined with breaks, no further wrapping).
fn galley(ui: &egui::Ui, text: &str, font: &egui::FontId, colour: Color32, max_w: f32) -> Arc<egui::Galley> {
    let painter = ui.painter();
    let lines = wrap_lines(text, max_w, |s| painter.layout_no_wrap(s.to_string(), font.clone(), colour).size().x);
    painter.layout_no_wrap(lines.join("\n"), font.clone(), colour)
}

/// Chip with × (remove keyword). Returns: × clicked.
pub(super) fn chip_remove(ui: &mut egui::Ui, text: &str, dim: bool) -> bool {
    // design (1.7): 22 high on `WINDOW`, radius 3, text left 8, Phosphor ✕ in a 16-wide cell on the right; keywords
    // that only come from the AI description stay dimmed on the quieter `GROUP_FILL`
    let colour = if dim { lr::TEXT_DIM() } else { lr::TEXT() };
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let extra = PAD_LEFT + PAD_RIGHT + CROSS + PAD_RIGHT;
    let full = row_width(ui);
    let g = galley(ui, text, &font, colour, full - extra);
    let one_line = g.rows.len() <= 1;
    // a wrapped chip takes the whole row (its lines are as long as the row allows)
    let w = if one_line { g.size().x + extra } else { full };
    let h = if one_line { CHIP_H } else { g.size().y + (CHIP_H - g.rows[0].height()) };
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
    // top right, centred on the first line
    let cross = egui::Rect::from_center_size(egui::pos2(r.right() - PAD_RIGHT - CROSS / 2.0, r.top() + CHIP_H / 2.0), egui::vec2(CROSS, CROSS));
    let resp = ui.interact(cross, ui.scope_id().with(("sw-chip", text)), egui::Sense::click());
    ui.painter().rect_filled(r, lr::RADIUS_INNER, if dim { lr::GROUP_FILL() } else { lr::WINDOW() });
    if resp.hovered() {
        ui.painter().rect_filled(cross, lr::RADIUS_INNER, lr::HOVER_FILL());
    }
    let top = if one_line { r.center().y - g.size().y / 2.0 } else { r.top() + (CHIP_H - g.rows[0].height()) / 2.0 };
    ui.painter().galley(egui::pos2(r.left() + PAD_LEFT, top), g, colour);
    lr::paint_icon(ui.painter(), egui::Rect::from_center_size(cross.center(), egui::vec2(10.0, 10.0)), lr::Icon::X, if resp.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
    lr::hover_tip(ui, &resp, crate::tr("Stichwort entfernen"));
    resp.clicked()
}

/// Clickable keyword chips (wrapping, a too-wide chip in several lines). Returns: clicked word.
pub(super) fn chips_row(ui: &mut egui::Ui, words: &[String]) -> Option<String> {
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        let font = egui::FontId::proportional(10.5);
        for w in words {
            let g = galley(ui, w, &font, lr::TEXT(), row_width(ui) - 14.0);
            let (r, resp) = ui.allocate_exact_size(g.size() + egui::vec2(14.0, 6.0), egui::Sense::click());
            ui.painter().rect_filled(r, 0.0, if resp.hovered() { crate::lr::gray(0x50) } else { crate::lr::gray(0x33) });
            ui.painter().galley(r.min + egui::vec2(7.0, 3.0), g, if resp.hovered() { crate::lr::TEXT_STRONG() } else { lr::TEXT() });
            if resp.clicked() {
                clicked = Some(w.clone());
            }
        }
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::wrap_lines;

    /// one unit per character
    fn w(s: &str) -> f32 {
        s.chars().count() as f32
    }

    #[test]
    fn wraps_at_separators_then_inside_words() {
        let cases: &[(&str, f32, &[&str])] = &[
            // fits: unchanged, one line
            ("Animaux › Bovidé", 40.0, &["Animaux › Bovidé"]),
            // too long: broken after " ›", as many parts per line as fit
            ("Animaux › Mammifères › Domestiques › Herbivores › Bovidé", 24.0, &["Animaux › Mammifères ›", "Domestiques ›", "Herbivores › Bovidé"]),
            // one very long word: cut between characters
            ("Donaudampfschifffahrt", 8.0, &["Donaudam", "pfschiff", "fahrt"]),
            // several levels, one of them too long for a line
            ("A › Riesenwort › B", 6.0, &["A ›", "Riesen", "wort ›", "B"]),
        ];
        for (text, max, want) in cases {
            let got = wrap_lines(text, *max, w);
            assert_eq!(got, want.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{text} @ {max}");
            assert!(got.iter().all(|l| w(l) <= *max), "{text}: line too wide");
        }
    }
}
