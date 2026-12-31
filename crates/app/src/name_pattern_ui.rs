//! The pattern of file names as the import window and the batch rename show it: a menu of usual patterns and "Eigenes …"
//! (the placeholder editor), the first number when the pattern counts, and the name a photo gets. The pattern itself is
//! [`library::name_pattern`].

use crate::lr;
use crate::token_editor::{pattern, Outcome, TokenEditor};
use library::name_pattern as np;

/// Label of the first number.
pub const START: &str = "Start bei";
/// Largest first number.
const MAX_START: u32 = 9_999_999;

/// The patterns of the menu.
pub const PRESETS: [(&str, &str); 5] = [
    ("Originalname", np::DEFAULT),
    ("Datum + Originalname", "{YYYY}-{MM}-{DD}_{name}"),
    ("Datum + Uhrzeit", "{YYYY}-{MM}-{DD}_{hhmmss}"),
    ("Datum + Nummer", "{YYYY}-{MM}-{DD}_{n:3}"),
    ("Originalname + Nummer", "{name}_{n:3}"),
];

/// A chosen pattern with its first number and the editor while it is open.
pub struct Names {
    pattern: String,
    pub start: u32,
    pub editor: Option<TokenEditor>,
}

impl Names {
    /// `stored`: the pattern as saved (empty: original names).
    pub fn new(stored: &str, start: u32) -> Names {
        Names { pattern: np::effective(stored).to_string(), start: start.min(MAX_START), editor: None }
    }

    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// The pattern as saved.
    pub fn stored(&self) -> String {
        np::stored(&self.pattern)
    }

    fn preset(&self) -> Option<&'static str> {
        PRESETS.iter().find(|(_, p)| *p == self.pattern).map(|(n, _)| *n)
    }

    /// The pattern in words ("Datum + Nummer", an own one in its marks).
    pub fn words(&self) -> String {
        if let Some(n) = self.preset() {
            return crate::tr(n).to_string();
        }
        let p = pattern::Pattern::parse(pattern::Kind::PhotoName, &self.pattern);
        let mut out = String::new();
        for (i, t) in p.texts.iter().enumerate() {
            out.push_str(t);
            if let Some(code) = p.marks.get(i) {
                out.push_str(crate::tr(pattern::describe(pattern::Kind::PhotoName, code).0));
            }
        }
        out
    }

    pub fn open_editor(&mut self, salt: &str) {
        self.editor = Some(TokenEditor::new(pattern::Kind::PhotoName, salt, &self.pattern, np::DEFAULT));
    }

    /// The rows "Muster" and "Start bei" (`lw`: width of the label column).
    pub fn rows(&mut self, ui: &mut egui::Ui, salt: &str, lw: f32) {
        lr::card_row(ui, "Muster", lw, |ui| {
            let now = self.preset();
            let shown = now.map_or_else(|| self.words(), |n| crate::tr(n).to_string());
            let w = ui.available_width() - 8.0;
            let mut own = false;
            lr::combo((salt, "pattern")).selected_text(shown).width(w).height(f32::INFINITY).show_ui(ui, |ui| {
                for (name, p) in PRESETS {
                    if ui.selectable_label(now == Some(name), crate::tr(name)).clicked() {
                        self.pattern = p.to_string();
                        ui.close();
                    }
                }
                if ui.selectable_label(now.is_none(), crate::tr("Eigenes …")).clicked() {
                    own = true;
                    ui.close();
                }
            });
            if own {
                self.open_editor(salt);
            }
        });
        if np::uses_number(&self.pattern) {
            lr::card_row(ui, START, lw, |ui| {
                lr::text_field(ui, egui::DragValue::new(&mut self.start).range(0..=MAX_START).speed(0.2));
            });
        }
    }

    /// The new name of the photo `s`, the `place`-th from 0.
    pub fn example(&self, ui: &mut egui::Ui, s: &pattern::Sample, place: u32) {
        let new = pattern::resolve(pattern::Kind::PhotoName, &self.pattern, s, self.start.saturating_add(place));
        let ext = library::stem_index::split(&s.file).1;
        lr::path_preview(ui, &[lr::PathPart::generated(new), lr::PathPart::fixed(ext)], f32::INFINITY);
    }

    /// The open editor; "Fertig" takes its pattern. `places`: the place of each sample.
    pub fn edit(&mut self, ui: &mut egui::Ui, samples: &[pattern::Sample], places: &[u32]) {
        let numbers: Vec<u32> = places.iter().map(|p| self.start.saturating_add(*p)).collect();
        let Some(ed) = self.editor.as_mut() else { return };
        if let Outcome::Done(p) = ed.show_numbered(ui, samples, None, &numbers) {
            self.pattern = np::effective(&p).to_string();
            self.editor = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_and_shown_patterns() {
        let n = Names::new("", 1);
        assert_eq!((n.pattern(), n.stored().as_str()), (np::DEFAULT, ""));
        for (_, p) in PRESETS {
            let n = Names::new(p, 7);
            assert!(n.preset().is_some() && Names::new(&n.stored(), 7).pattern() == p);
            assert_eq!(pattern::Pattern::parse(pattern::Kind::PhotoName, p).join(), p);
        }
        assert!(Names::new("Urlaub {n:4}", 1).preset().is_none());
        assert!(Names::new("Urlaub {n:4}", 1).words().starts_with("Urlaub "));
        assert_eq!(Names::new("", u32::MAX).start, MAX_START);
    }
}
