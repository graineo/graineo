//! The history of the import tray: the lasting list of every import (`library::import_runs`, one run each). A run is
//! one row ("14:02 · SIGMA · 37 ✓", `lr::history_row`); what the card is worth – copies verified, second copy there or
//! missing, "Karte kann formatiert werden" – is one mark (✓ / !) in the row and the whole wording in its tooltip. A click
//! shows the photos of exactly that run in the library; ⏏ ejects the card while it is inserted (macOS; elsewhere the
//! column is not drawn).

use std::path::Path;
use std::time::Duration;

use sysdirs::clock::Instant;

use eframe::egui;
use library::import_runs::{RunRow, Safety};

use super::*;
use crate::lr;

/// Rows of the history in the fach VERLAUF, and with "Alle zeigen".
pub(crate) const SHOWN: usize = 6;
pub(crate) const ALL_SHOWN: usize = 50;
/// The list is read again at least this often (a run finished in the meantime resets it at once).
const REFRESH: Duration = Duration::from_secs(10);

/// The runs read from the library, with whether their card is inserted now.
#[derive(Default)]
pub(crate) struct RunsCache {
    at: Option<Instant>,
    rows: Vec<(RunRow, Option<std::path::PathBuf>)>,
    /// the answer of the last ⏏ when it failed
    eject_error: Option<String>,
}

impl RunsCache {
    /// A run ended or changed: read the list again at the next draw.
    pub fn stale(&mut self) {
        self.at = None;
    }
}

/// The volume ("/Volumes/SIGMA") a source lies on; `None` for ordinary folders and the startup volume.
pub(crate) fn volume_of(source: &str) -> Option<std::path::PathBuf> {
    Path::new(source).ancestors().find(|a| a.parent() == Some(Path::new("/Volumes"))).map(Path::to_path_buf)
}

/// What the row calls the source: the card's name, else the folder's name.
fn source_name(source: &str) -> String {
    if let Some(v) = volume_of(source) {
        return v.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    }
    Path::new(source.trim_end_matches('/')).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| crate::tr("Import").to_string())
}

/// The status of a run: its mark (✓ everything safe, yellow ! second copy missing, red ! failed; none for runs without
/// copies) and the wording for the tooltip ("✓ Geprüft kopiert · Zweite Kopie fehlt"). `card`: the source is a card.
fn status(s: &Safety, card: bool) -> (Option<lr::Mark>, String) {
    if s.mode == "inplace" {
        return (None, crate::tr("An Ort und Stelle aufgenommen").to_string());
    }
    if s.errors > 0 {
        let what = if s.verified > 0 { crate::trf!("{n} geprüft kopiert", n = s.verified) } else { crate::tr("Nichts kopiert").to_string() };
        return (Some(lr::Mark::Error), format!("{what} · {}", crate::tr("Fehler – Karte nicht löschen")));
    }
    let mut parts = vec![format!("✓ {}", crate::tr("Geprüft kopiert"))];
    if s.second_copy && s.second_verified >= s.verified {
        parts.push(format!("✓ {}", crate::tr("Zweite Kopie")));
        if card {
            parts.push(crate::tr("Karte kann formatiert werden").to_string());
        }
        (Some(lr::Mark::Ok), parts.join(" · "))
    } else {
        parts.push(crate::tr("Zweite Kopie fehlt").to_string());
        (Some(lr::Mark::Warn), parts.join(" · "))
    }
}

impl LibraryView {
    /// The runs for the list; reads the library when the cache is stale. Never waits: a busy library keeps the old list.
    fn import_runs(&mut self) -> &[(RunRow, Option<std::path::PathBuf>)] {
        if self.import_runs.at.is_none_or(|t| t.elapsed() >= REFRESH) {
            if let Some(db) = self.db.as_ref() {
                self.import_runs.rows = library::import_runs::list(db, ALL_SHOWN)
                    .into_iter()
                    .map(|r| {
                        let card = volume_of(&r.source).filter(|v| v.exists());
                        (r, card)
                    })
                    .collect();
            }
            self.import_runs.at = Some(Instant::now());
        }
        &self.import_runs.rows
    }

    /// IMPORTE of the fach VERLAUF: the inserted cards ("▣ SIGMA · 38 neu ⏏", a click opens the import window with the
    /// card) and below them the last runs (`all`: up to 50; a click shows their photos).
    pub(crate) fn imports_body(&mut self, ui: &mut egui::Ui, all: bool) {
        let ctx = ui.ctx().clone();
        self.import_watch.frame(&ctx, self.import_status.busy());
        let tip = crate::tr("Im Import-Fenster mit dieser Quelle öffnen");
        let (mut open, mut eject) = (None, None);
        for card in self.import_watch.cards() {
            let found = match card.new {
                Some(n) => crate::trf!("{n} neu", n = dialog::number(n)).to_string(),
                None => crate::tr("wird gelesen …").to_string(),
            };
            let row_tip = format!("{}\n{tip}", card.path.display());
            let click = lr::source_row(ui, lr::LineIcon::Drive, &super::window::folder_name(&card.path), &found, cfg!(target_os = "macos"), false, &row_tip, ("card", &card.path));
            if click.row {
                open = Some(card.path.clone());
            }
            if click.eject {
                eject = Some(card.path.clone());
            }
        }
        if let Some(card) = eject {
            self.import_runs.eject_error = eject_card(&card).err();
            self.import_runs.stale();
        }
        if let Some(card) = open {
            self.import_open_source(&ctx, card);
        }
        self.import_runs_ui(ui, if all { ALL_SHOWN } else { SHOWN });
    }

    /// What the head QUELLE shows on its import symbol: the first inserted card with new photos (path, name, count).
    /// Runs the card service (`import_watch.rs`) like the fach VERLAUF does; `GRAINEO_SOURCE_HEAD=dot` fakes one.
    pub(crate) fn import_head_news(&mut self, ctx: &egui::Context) -> Option<(std::path::PathBuf, String, usize)> {
        self.import_watch.frame(ctx, self.import_status.busy());
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_SOURCE_HEAD").is_ok_and(|v| v.split(';').any(|p| p.trim() == "dot")) {
            return Some((std::path::PathBuf::from("/Volumes/SIGMA"), "SIGMA".into(), 38));
        }
        self.import_watch.cards().into_iter().find_map(|c| c.new.filter(|n| *n > 0).map(|n| (c.path.clone(), super::window::folder_name(&c.path), n)))
    }

    /// Open the import window with `source` (a card of the history): an open window stays as it is.
    pub(crate) fn import_open_source(&mut self, ctx: &egui::Context, source: std::path::PathBuf) {
        if !self.import.window_open() {
            self.import_open_with(ctx, Some(source), None);
        }
    }

    /// The last `shown` runs: one row per run.
    pub(super) fn import_runs_ui(&mut self, ui: &mut egui::Ui, shown: usize) {
        let rows: Vec<(RunRow, Option<std::path::PathBuf>)> = self.import_runs().iter().take(shown).cloned().collect();
        let now = library::now();
        let mut show = None;
        let mut eject = None;
        if rows.is_empty() {
            ui.label(egui::RichText::new(crate::tr("Keine Importe")).small().color(lr::TEXT_DIM()));
        }
        let eject_error = self.import_runs.eject_error.as_ref().map(|e| crate::menu::i18n::tr_msg(e).to_string()).unwrap_or_default();
        ui.spacing_mut().item_spacing.y = 1.0;
        for (run, card) in &rows {
            let (when, when_long) = lr::short_when(run.started, now);
            let (mark, wording) = run.safety.as_ref().map_or((None, String::new()), |s| status(s, volume_of(&run.source).is_some()));
            let mut tip = format!("{when_long} · {}\n{}", source_name(&run.source), run.source);
            if !wording.is_empty() {
                tip.push_str(&format!("\n{wording}"));
            }
            tip.push_str(&format!("\n{}", crate::tr("Fotos dieses Imports zeigen")));
            let row = lr::HistoryRow {
                when: &when,
                name: &source_name(&run.source),
                count: &crate::dialog::number(run.photos),
                mark,
                eject: cfg!(target_os = "macos").then_some(card.is_some()),
                eject_tip: &eject_error,
                active: self.source == Source::Run(run.id),
                tip: &tip,
            };
            let click = lr::history_row(ui, &row, run.id);
            if click.row {
                show = Some(run.id);
            }
            if click.eject {
                eject = card.clone();
            }
        }
        if let Some(id) = show {
            // like every source: from Develop the click leads to the grid of the run
            self.show_source(Source::Run(id));
        }
        if let Some(card) = eject {
            self.import_runs.eject_error = eject_card(&card).err();
            self.import_runs.stale();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_and_status_wording() {
        assert_eq!(source_name("/Volumes/SIGMA/DCIM/100SIGMA"), "SIGMA");
        assert_eq!(source_name("/Users/x/Bilder/Urlaub/"), "Urlaub");
        assert!(volume_of("/Users/x/Bilder").is_none());
        let both = Safety { mode: "copy".into(), verified: 37, second_copy: true, second_verified: 37, errors: 0 };
        let (mark, text) = status(&both, true);
        assert_eq!(mark, Some(lr::Mark::Ok));
        assert!(text.contains(crate::tr("Karte kann formatiert werden")), "{text}");
        let single = Safety { second_copy: false, second_verified: 0, ..both.clone() };
        let (mark, text) = status(&single, true);
        assert_eq!(mark, Some(lr::Mark::Warn), "no second copy asked for: it is missing");
        assert!(text.contains(crate::tr("Zweite Kopie fehlt")));
        let failed = Safety { errors: 2, ..both.clone() };
        assert_eq!(status(&failed, true).0, Some(lr::Mark::Error));
        let in_place = Safety { mode: "inplace".into(), ..both };
        assert_eq!(status(&in_place, false).0, None, "in place: no mark");
    }
}
