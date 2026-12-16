//! Notice band above the grid (scenarios A, B, D): "3 Etiketten brauchen eine Zuordnung · 412 Fotos · Zuordnen", one
//! line, closable; it comes back only when more photos wait than when it was closed. "Zuordnen" opens Settings →
//! Library → Fremdbestand with the mapping unfolded (one place for every answer, no second dialog). After a takeover
//! whose window was closed it shows the result line once.
//!
//! Also the hand-over of undo steps made by answers (`foreign_ui_jobs::take_undo`) to the library's stack.

use eframe::egui;

use crate::foreign_ui_model as model;
use crate::lr;

/// Settings key: photos waiting when the band was closed.
const DISMISSED: &str = "foreignBandClosedAt";

/// State of the band (owned by the library view).
#[derive(Default)]
pub struct Band {
    /// a takeover's result line shown once
    result: Option<String>,
    last_poke: Option<sysdirs::clock::Instant>,
}

impl crate::library_ui::LibraryView {
    /// The band above the grid (called with the other bands).
    pub(crate) fn foreign_band(&mut self, ui: &mut egui::Ui) {
        // answers applied meanwhile: one undo step each
        for (label, program, changes) in crate::foreign_ui_jobs::take_undo() {
            self.push_foreign_undo(label, program, changes);
        }
        if self.foreign_catalog.is_none() {
            if let Some(r) = crate::foreign_ui_jobs::take_unshown_report() {
                self.foreign_band.result = Some(match r {
                    Ok(r) => model::result_line(&r),
                    Err(e) => crate::trf!("Übernahme fehlgeschlagen: {e}", e = e),
                });
                crate::foreign_ui_jobs::poke();
            }
        }
        // the numbers are read again now and then (another window may have answered, a sync read sidecars)
        let now = sysdirs::clock::Instant::now();
        if self.foreign_band.last_poke.is_none_or(|t| t.elapsed().as_secs() >= 30) {
            self.foreign_band.last_poke = Some(now);
            crate::foreign_ui_jobs::poke();
        }
        let open = crate::foreign_ui_jobs::open_questions().unwrap_or((0, 0));
        let dismissed = library::settings::value(DISMISSED).as_u64().map(|v| v as usize);
        let show_questions = model::banner_visible(open, dismissed.filter(|_| !crate::foreign_ui_test::has("band")));
        if self.foreign_band.result.is_none() && !show_questions {
            return;
        }
        let mut close = false;
        egui::Frame::new().fill(lr::gray(0x24)).corner_radius(0.0).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let text = match (&self.foreign_band.result, show_questions) {
                    (Some(r), true) => format!("{r} · {}", model::banner_line(open.0, open.1)),
                    (Some(r), false) => r.clone(),
                    (None, _) => model::banner_line(open.0, open.1),
                };
                ui.add(egui::Label::new(egui::RichText::new(text).color(lr::TEXT())).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let r = lr::secondary_button(ui, Some(lr::Icon::X), "Schließen");
                    lr::hover_tip(ui, &r, "Hinweis schließen; Zuordnen geht weiter in Einstellungen → Bibliothek");
                    if r.clicked() {
                        close = true;
                    }
                    if show_questions && lr::secondary_button(ui, None, "Zuordnen").clicked() {
                        crate::foreign_ui_prefs::open_mapping();
                    }
                });
            });
        });
        ui.add_space(4.0);
        if close {
            self.foreign_band.result = None;
            if show_questions {
                library::settings::set(DISMISSED, serde_json::json!(open.1));
            }
        }
    }
}
