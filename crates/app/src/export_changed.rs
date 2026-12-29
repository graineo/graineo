//! "Seit Export geändert": which photos of the export tray's scope were developed again since their latest export, and
//! which were never exported. The answer comes from the export index (`export_stamps`: per photo the fingerprint of the
//! development at its latest export) against the photo's development now. Photos never exported need no look at their
//! development; the others are read a few per frame (`ensure_entry`), so a large scope never stalls the window.
//!
//! The tray shows one quiet line under its main button, "1 geändert · 1 offen ⋯": a click on a count shows those photos
//! in the library (`Source::ExportState`); the menu ⋯ has "Nur Geänderte erneut exportieren", which sends exactly the
//! changed ones to the export queue with the settings of the tray. While the check runs, and when nothing changed and
//! nothing is open, there is no line.

use std::collections::HashSet;

use eframe::egui;

use crate::export_stamps;
use crate::library_ui::ExportState;
use crate::{lr, App};

/// Photos looked at per frame.
const PER_FRAME: usize = 150;

/// The fingerprint of a photo's development (what `export_run` stores as `dev`).
pub(crate) fn development_fingerprint(settings: &develop::Settings) -> u64 {
    export_stamps::fingerprint(&serde_json::to_string(settings).unwrap_or_default())
}

/// The answer for one scope, built over a few frames.
#[derive(Default)]
pub(crate) struct Marks {
    /// what the answer was built for: the photos and the state of the index
    key: Option<(u64, u64)>,
    items: Vec<usize>,
    next: usize,
    pub changed: Vec<usize>,
    pub never: Vec<usize>,
    /// exported and unchanged
    pub same: usize,
    pub done: bool,
}

impl Marks {
    /// At least one photo of the scope was exported (otherwise the tray says nothing about changes).
    pub fn any_exported(&self) -> bool {
        self.done && self.never.len() < self.items.len()
    }
}

fn items_key(items: &[usize]) -> u64 {
    items.iter().fold(items.len() as u64, |h, &i| h.wrapping_mul(1_000_003).wrapping_add(i as u64 + 1))
}

impl App {
    /// Bring the marks of `items` up to date; looks at a few photos per frame. Returns whether the answer is complete.
    pub(crate) fn export_marks_step(&mut self, ctx: &egui::Context, items: &[usize]) -> bool {
        let key = (items_key(items), self.export_history.index.version);
        if self.export_marks.key != Some(key) {
            self.export_marks = Marks { key: Some(key), items: items.to_vec(), ..Default::default() };
        }
        if self.export_marks.done {
            return true;
        }
        let end = (self.export_marks.next + PER_FRAME).min(self.export_marks.items.len());
        for n in self.export_marks.next..end {
            let i = self.export_marks.items[n];
            let Some(path) = self.entries.get(i).map(|e| e.path.clone()) else { continue };
            let Some(latest) = self.export_history.index.latest().get(&path).cloned() else {
                self.export_marks.never.push(i);
                continue;
            };
            // exports without a development (originals) have nothing to compare
            if latest.dev == 0 {
                self.export_marks.same += 1;
                continue;
            }
            self.ensure_entry(i);
            if development_fingerprint(&self.entries[i].settings) == latest.dev {
                self.export_marks.same += 1;
            } else {
                self.export_marks.changed.push(i);
            }
        }
        self.export_marks.next = end;
        self.export_marks.done = end >= self.export_marks.items.len();
        if !self.export_marks.done {
            ctx.request_repaint();
        }
        self.export_marks.done
    }

    /// "Nur Geänderte erneut exportieren": the photos `changed` with the current export settings; each keeps its
    /// number and replaces only its own file.
    pub(crate) fn export_changed_again(&mut self, ctx: &egui::Context, changed: Vec<usize>) {
        self.export_requested_again(ctx, changed);
    }

    /// The line under the main button: "n geändert · n offen ⋯" (long forms as tooltips, "Nur Geänderte erneut
    /// exportieren" in the menu ⋯). Nothing while the check runs, while no photo of the scope was ever exported or when
    /// there is nothing to say.
    pub(crate) fn export_changed_ui(&mut self, ui: &mut egui::Ui, items: &[usize]) {
        if !self.export_marks_step(ui.ctx(), items) || !self.export_marks.any_exported() {
            return;
        }
        let (changed, never) = (self.export_marks.changed.clone(), self.export_marks.never.clone());
        if changed.is_empty() && never.is_empty() {
            return;
        }
        let (n_changed, n_never) = (crate::dialog::number(changed.len()), crate::dialog::number(never.len()));
        let tip_changed = crate::trf!("{n} seit Export geändert – Klick zeigt diese Fotos in der Bibliothek", n = n_changed);
        let tip_never = crate::trf!("{n} noch nicht exportiert – Klick zeigt diese Fotos in der Bibliothek", n = n_never);
        let (word_changed, word_never) = (crate::tr("geändert"), crate::tr("offen"));
        let mut parts = Vec::new();
        let mut kinds = Vec::new();
        if !changed.is_empty() {
            parts.push(lr::StatePart { count: &n_changed, word: word_changed, tip: &tip_changed, on: self.lib.shows_export_state(ExportState::Changed) });
            kinds.push(ExportState::Changed);
        }
        if !never.is_empty() {
            parts.push(lr::StatePart { count: &n_never, word: word_never, tip: &tip_never, on: self.lib.shows_export_state(ExportState::Never) });
            kinds.push(ExportState::Never);
        }
        let mut show = None;
        let mut again = false;
        let can_again = !changed.is_empty() && !self.show_export;
        let clicked = lr::state_line(ui, &parts, |ui| {
            if lr::menu_item(ui, crate::tr("Nur Geänderte erneut exportieren"), "", can_again) {
                again = true;
            }
            if !changed.is_empty() {
                ui.separator();
                if lr::menu_item(ui, crate::tr("Geänderte zeigen"), "", true) {
                    show = Some(ExportState::Changed);
                }
            }
            if !never.is_empty() {
                if lr::menu_item(ui, crate::tr("Noch nicht exportierte zeigen"), "", true) {
                    show = Some(ExportState::Never);
                }
            }
        });
        if let Some(i) = clicked {
            show = Some(kinds[i]);
        }
        if again {
            let ctx = ui.ctx().clone();
            self.export_changed_again(&ctx, changed.clone());
        }
        if let Some(state) = show {
            let rows = if state == ExportState::Changed { &changed } else { &never };
            let images: HashSet<i64> = rows.iter().filter_map(|&i| self.entries.get(i).map(|e| e.image)).collect();
            self.lib.show_export_state(state, images);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_and_fingerprint_follow_the_content() {
        assert_ne!(items_key(&[1, 2, 3]), items_key(&[1, 2, 4]));
        assert_ne!(items_key(&[1, 2]), items_key(&[2, 1]));
        let a = develop::Settings::default();
        let mut b = develop::Settings::default();
        assert_eq!(development_fingerprint(&a), development_fingerprint(&b));
        b.exposure += 0.5;
        assert_ne!(development_fingerprint(&a), development_fingerprint(&b));
    }
}
