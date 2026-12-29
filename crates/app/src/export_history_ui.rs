//! VERLAUF of the export tray: the last exports (`export_history`) as rows "14:02 · Web 2048 · 37" (`lr::history_row`;
//! only a failed or stopped export has a mark). A click on a row selects the photos of that export in the library and
//! opens the row in a frame; a second click on the open row shows the target folder. The open row holds the folder and
//! "Erneut exportieren" (the same photos with the same template and folder).
//!
//! Which photos an export wrote is kept in its history entry (`Entry::photos`); older entries fall back to the export
//! index (`export_stamps::Index::photos_at`), which keeps the latest export per photo and target only.

use std::collections::HashSet;
use std::path::PathBuf;

use eframe::egui;

use crate::export_history::{Entry, Outcome};
use crate::{export_stamps, lr, App};

/// Rows of the history in the fach VERLAUF, and with "Alle zeigen".
pub(crate) const SHOWN: usize = 6;
pub(crate) const ALL_SHOWN: usize = 50;

impl App {
    /// The target of an entry in the index.
    fn export_entry_target(e: &Entry) -> String {
        export_stamps::target(e.template.as_deref(), &e.dir)
    }

    /// The entries (rows of `self.entries`) of the photos an export wrote.
    fn export_entry_items(&mut self, e: &Entry) -> Vec<usize> {
        let paths: HashSet<PathBuf> = if e.photos.is_empty() {
            // entries from before the list was kept: the export index (only while no later export replaced them)
            self.export_history.index.photos_at(&Self::export_entry_target(e), e.at).into_iter().collect()
        } else {
            e.photos.iter().cloned().collect()
        };
        if paths.is_empty() {
            return Vec::new();
        }
        (0..self.entries.len()).filter(|&i| paths.contains(&self.entries[i].path)).collect()
    }

    /// The photos of this export selected in the library.
    fn export_entry_select(&mut self, e: &Entry) {
        let images: HashSet<i64> = self.export_entry_items(e).into_iter().map(|i| self.entries[i].image).collect();
        self.lib.select_images(&images);
    }

    /// "Erneut exportieren": the photos of the export, its template (when it still exists) and its folder, into the
    /// queue like any other export.
    /// What happens to files that exist already is the rule of "Wenn vorhanden" (`Collision`): the default "Nummer
    /// anhängen" writes `Name-2.jpg` beside them on purpose; "Ersetzen", "Ersetzen, wenn geändert" and "Überspringen"
    /// are chosen there (or by the template) and apply here as well.
    fn export_again(&mut self, ctx: &egui::Context, e: &Entry) {
        let items = self.export_entry_items(e);
        if items.is_empty() {
            return;
        }
        if let Some(t) = e.template.as_deref().and_then(|name| crate::export_templates::load_all(&library::data_dir()).into_iter().map(|(_, t)| t).find(|t| t.name == name)) {
            self.export_choose_template(&t);
        }
        let before = self.export_naming.clone();
        if e.dir == std::path::Path::new(std::path::MAIN_SEPARATOR_STR) {
            self.export_naming.beside = true;
        } else {
            self.export_naming.beside = false;
            self.set_export_dir(e.dir.clone());
        }
        self.export_naming_commit(&before);
        self.export_requested_again(ctx, items);
    }

    /// VERLAUF: the last exports, the open one in a frame with its folder and "Erneut exportieren".
    pub(crate) fn export_history_ui(&mut self, ui: &mut egui::Ui, shown: usize) {
        let entries = self.export_history.entries().to_vec();
        if entries.is_empty() {
            ui.label(egui::RichText::new(crate::tr("Keine Exporte")).small().color(lr::TEXT_DIM()));
            return;
        }
        let now = crate::export_queue::now_secs() as i64;
        let mut click = None;
        let mut again = None;
        ui.spacing_mut().item_spacing.y = 1.0;
        for e in entries.iter().take(shown) {
            let (mark, state) = match e.outcome {
                Outcome::Done => (None, String::new()),
                Outcome::Partly => (Some(lr::Mark::Warn), crate::trf!("{a} Fehler", a = e.failed)),
                Outcome::Failed => (Some(lr::Mark::Error), crate::tr("fehlgeschlagen").to_string()),
                Outcome::Cancelled => (Some(lr::Mark::Warn), crate::tr("abgebrochen").to_string()),
            };
            let (when, when_long) = lr::short_when(e.at as i64, now);
            let mut tip = format!("{when_long} · {}\n{}", e.label, sysdirs::display_path(&e.dir));
            if !state.is_empty() {
                tip.push_str(&format!("\n{state}"));
            }
            tip.push_str(&format!("\n{}", crate::tr("Klick wählt die Fotos dieses Exports, ein zweiter Klick zeigt den Zielordner")));
            let open = self.export_history_open == Some(e.at);
            let count = crate::dialog::number(e.count);
            let row = lr::HistoryRow { when: &when, name: &e.label, count: &count, mark, eject: None, eject_tip: "", active: open, tip: &tip };
            if open {
                let known = self.export_entry_items(e).len();
                lr::history_open(
                    ui,
                    |ui| {
                        if lr::history_row(ui, &row, e.at).row {
                            click = Some(e.clone());
                        }
                    },
                    |ui| {
                        if !crate::browser::ACTIVE && e.outcome != Outcome::Failed {
                            let r = folder_line(ui, &e.dir);
                            lr::hover_tip(ui, &r, crate::system::show_label());
                            if r.clicked() {
                                crate::system::show(&e.dir);
                            }
                        }
                        if known == 0 {
                            ui.add(egui::Label::new(egui::RichText::new(crate::tr("Fotos dieses Exports nicht mehr bekannt")).small().color(lr::TEXT_DIM())).wrap());
                        }
                        let enabled = known > 0 && !self.show_export;
                        if ui.add_enabled_ui(enabled, |ui| lr::secondary_button_min(ui, Some(lr::Icon::ArrowCounterClockwise), crate::tr("Erneut exportieren"), 0.0)).inner.clicked() {
                            again = Some(e.clone());
                        }
                    },
                );
            } else if lr::history_row(ui, &row, e.at).row {
                click = Some(e.clone());
            }
        }
        if let Some(e) = click {
            if self.export_history_open == Some(e.at) {
                // the second click: the folder
                if !crate::browser::ACTIVE && e.outcome != Outcome::Failed {
                    crate::system::show(&e.dir);
                }
            } else {
                self.export_history_open = Some(e.at);
                self.export_entry_select(&e);
            }
        }
        if let Some(e) = again {
            let ctx = ui.ctx().clone();
            self.export_again(&ctx, &e);
        }
    }
}

/// The folder of an opened export: its symbol and the end of its path (cut at the left), one click shows it.
fn folder_line(ui: &mut egui::Ui, dir: &std::path::Path) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::click());
    let color = if resp.hovered() { lr::TEXT_STRONG() } else { lr::TEXT() };
    lr::line_icon(ui.painter(), egui::Rect::from_center_size(egui::pos2(rect.left() + 7.0, rect.center().y), egui::vec2(13.0, 13.0)), lr::LineIcon::Folder, lr::TEXT_DIM());
    let font = egui::FontId::monospace(lr::UI_SIZE);
    let text = crate::export_window::short_path(dir);
    let room = (rect.width() - 20.0).max(10.0);
    let shown = cut_left(ui.painter(), &text, &font, room);
    let g = ui.painter().layout_no_wrap(shown, font, color);
    ui.painter().galley(egui::pos2(rect.left() + 20.0, rect.center().y - g.size().y / 2.0), g, color);
    resp
}

/// `text` with its beginning replaced by "…" until it fits `room`: of a path the end is what tells.
fn cut_left(painter: &egui::Painter, text: &str, font: &egui::FontId, room: f32) -> String {
    let width = |t: &str| painter.layout_no_wrap(t.to_string(), font.clone(), lr::TEXT()).size().x;
    if width(text) <= room {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    for from in 1..chars.len() {
        let candidate = format!("…{}", chars[from..].iter().collect::<String>());
        if width(&candidate) <= room {
            return candidate;
        }
    }
    "…".to_string()
}
