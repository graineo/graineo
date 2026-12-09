//! Export of RAW+JPEG pairs (1.9.0): which files of a closed pair go out.
//!
//! A closed pair is one photo of the list (its shown version, `library_pair_view.rs`). The export dialog shows the row
//! "Bei Paaren" when such pairs are among the photos: "Gezeigte Fassung" (default, every dialog starts with it), "RAW",
//! "JPEG" or "Beide". An opened pair has both halves in the list: whatever of them is selected goes out, the row does
//! not touch them.
//!
//! The other half is not in the list: for the export it gets an entry of its own at the end of `entries`
//! ([`App::export_pair_items`]), removed again once the export job has its items (`export_after_probe`). The format
//! "Original" with "Beide" keeps the pair together: the JPEG goes as the RAW's companion (same planned name).

use eframe::egui;

use crate::export_ui::{choice, row};
use crate::App;

/// Which files of a closed RAW+JPEG pair are exported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PairExport {
    #[default]
    Shown,
    Raw,
    Jpeg,
    Both,
}

impl App {
    /// Closed pairs among the export items.
    pub(crate) fn export_pair_count(&self, items: &[usize]) -> usize {
        items.iter().filter(|&&i| self.lib.pair_hidden_half(self.entries[i].image).is_some()).count()
    }

    /// Row "Bei Paaren" of the export dialog (only with closed pairs among `items`).
    pub(crate) fn export_pair_row(&mut self, ui: &mut egui::Ui, items: &[usize]) {
        let n = self.export_pair_count(items);
        if n == 0 {
            return;
        }
        row(ui, crate::tr("Bei Paaren"), |ui| {
            let options = [
                (PairExport::Shown, crate::tr("Gezeigte Fassung")),
                (PairExport::Raw, "RAW"),
                (PairExport::Jpeg, "JPEG"),
                (PairExport::Both, crate::tr("Beide")),
            ];
            let tips = [crate::tr("Je Paar die Fassung, die das Raster zeigt"), crate::tr("Je Paar das RAW"), crate::tr("Je Paar das Kamera-JPEG"), crate::tr("RAW und Kamera-JPEG")];
            choice(ui, "export-pairs", &mut self.export_pair, &options, &tips);
        });
    }

    /// The export items with the choice for pairs applied (entries of other halves appended, see the module text).
    pub(crate) fn export_pair_items(&mut self, indices: Vec<usize>) -> Vec<usize> {
        let choice = self.export_pair;
        if choice == PairExport::Shown {
            return indices;
        }
        let mut out = Vec::with_capacity(indices.len());
        for i in indices {
            let Some((other, other_jpeg)) = self.lib.pair_hidden_half(self.entries[i].image) else {
                out.push(i);
                continue;
            };
            let take_other = match choice {
                PairExport::Raw => !other_jpeg,
                PairExport::Jpeg => other_jpeg,
                // "Original": the JPEG goes as the companion of its item ([`Self::export_pair_companion`])
                PairExport::Both => !self.export_original,
                PairExport::Shown => false,
            };
            let keep_this = choice == PairExport::Both || !take_other;
            if keep_this {
                out.push(i);
            }
            if take_other {
                if let Some(k) = self.export_entry_for(other) {
                    out.push(k);
                }
            }
        }
        out
    }

    /// The other file of a pair that goes with the item `image` in the format "Original" ("Beide").
    pub(crate) fn export_pair_companion(&self, image: i64) -> Option<i64> {
        (self.export_original && self.export_pair == PairExport::Both).then(|| self.lib.pair_hidden_half(image).map(|(o, _)| o)).flatten()
    }

    /// Index of the entry of `image`: the one in the list, else a new one at the end.
    fn export_entry_for(&mut self, image: i64) -> Option<usize> {
        if let Some(k) = self.entries.iter().position(|e| e.image == image) {
            return Some(k);
        }
        let q = self.lib.source_of(image)?;
        self.entries.push(crate::Entry::new(q));
        Some(self.entries.len() - 1)
    }
}
