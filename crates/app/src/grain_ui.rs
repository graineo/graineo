//! Group "Korn" in the section "Effekte" of the Edit tray.
//!
//! One grain per state, one owner: without a film the group shows the effects grain
//! (`grain_amount`, `grain_size`, and per kind `grain_rough` / `grain_model_free`) with the choice "Art": "Film"
//! (silver grain of the film model, [`develop::free_grain`], the default since 1.12) or "Digital" (value noise,
//! `grain_rough`, look stage); always four rows, so the group keeps its height. With an active film it shows the film's own grain
//! instead: quick controls that write the same `film.*` fields as the Film Lab (no parallel values). An effects grain stored on a photo with a film does not act (`Settings::effective`): one grain, the film's.

use crate::lr;
use develop::film::{self, FilmSettings};
use develop::settings::{GrainKind, Settings};
use rawdev::RawFacts;

/// A row of the group, in drawing order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    /// Effects grain without a film: amount, size, kind, then roughness (digital) or size model (film)
    Amount,
    Size,
    Kind,
    Rough,
    FreeModel,
    /// Film grain (`film.grain`, `film.grain_size`, `film.grain_model`, `film.format_mm`)
    FilmAmount,
    FilmSize,
    FilmModel,
    FilmFormat,
}

/// The rows the group shows for these settings.
pub(crate) fn rows(s: &Settings) -> Vec<Row> {
    if !s.film.is_active() {
        return vec![Row::Amount, Row::Size, Row::Kind, if new_grain_kind(s, film::film_available()) == GrainKind::Digital { Row::Rough } else { Row::FreeModel }];
    }
    vec![Row::FilmAmount, Row::FilmSize, Row::FilmModel, Row::FilmFormat]
}

/// The kind a grain has once its amount is raised: the stored one; where the film grain cannot be computed (browser
/// version, `film_available` false) a photo without grain gets the digital one, so the amount slider does something.
/// A film grain stored with an amount stays as it is (it is not shown there, and not replaced).
pub(crate) fn new_grain_kind(s: &Settings, film_available: bool) -> GrainKind {
    if !film_available && s.grain_amount == 0.0 { GrainKind::Digital } else { s.grain_kind }
}

/// Why a kind of the choice "Digital" / "Film" cannot be chosen (empty: it can): the film grain where it cannot be
/// computed.
fn kind_locks(film_available: bool) -> [&'static str; 2] {
    ["", if film_available { "" } else { crate::tr("Im Browser nicht verfügbar") }]
}

/// Whether the group differs from its neutral state (shows the switch and the reset).
pub(crate) fn changed(s: &Settings, d: &Settings) -> bool {
    let effects = s.grain_amount != 0.0 || s.grain_size != d.grain_size || s.grain_rough != d.grain_rough || s.grain_kind != d.grain_kind || s.grain_model_free != d.grain_model_free;
    if !s.film.is_active() {
        return effects;
    }
    let (f, fd) = (&s.film, FilmSettings::default());
    f.grain != fd.grain || f.grain_size != fd.grain_size || f.grain_model != fd.grain_model || f.format_mm != fd.format_mm
}

/// Reset of the group (double-click on the heading, or the section reset): the grain that is shown goes back to neutral.
pub(crate) fn reset(s: &mut Settings, d: &Settings) {
    s.grain_amount = 0.0;
    s.grain_size = d.grain_size;
    s.grain_rough = d.grain_rough;
    s.grain_kind = d.grain_kind;
    s.grain_model_free = d.grain_model_free.clone();
    if s.film.is_active() {
        let fd = FilmSettings::default();
        s.film.grain = fd.grain;
        s.film.grain_size = fd.grain_size;
        s.film.grain_model = fd.grain_model;
        s.film.format_mm = fd.format_mm;
    }
}

/// The group's switch: off = no grain from this group (with a film the film grain, without the effects grain).
pub(crate) fn switch_state(s: &Settings) -> bool {
    if s.film.is_active() { s.bypass.film_grain } else { s.bypass.grain }
}

#[cfg(test)] // mirrors the switch handling in main.rs (Effekte), which writes the fields of its own bypass copy
pub(crate) fn set_switch(bp: &mut develop::settings::Bypass, film: bool, off: bool) {
    if film {
        bp.film_grain = off;
    }
    bp.grain = off;
}

/// Draw the group's rows. The heading with its switch is drawn by the caller.
pub(crate) fn draw(ui: &mut egui::Ui, s: &mut Settings, facts: Option<&RawFacts>) {
    for row in rows(s) {
        match row {
            Row::Amount => {
                let kind = new_grain_kind(s, film::film_available());
                crate::slider_registry::draw(ui, "effects.grain", s, facts);
                if s.grain_amount > 0.0 {
                    s.grain_kind = kind;
                }
            }
            Row::Size => {
                crate::slider_registry::draw(ui, "effects.grain_size", s, facts);
            }
            Row::Kind => {
                ui.add_space(lr::SLIDER_AIR);
                let tips = ["Gleichmäßiges Rauschen", "Silberkorn, im Schwarz kaum sichtbar"];
                let opts = [(GrainKind::Digital, "Digital"), (GrainKind::Film, "Film")];
                let locked = kind_locks(film::film_available());
                let mut kind = new_grain_kind(s, film::film_available());
                if lr::labeled_segmented(ui, "Art", &mut kind, &opts, lr::SegRow { tips: &tips, locked: &locked, ..lr::SegRow::DEFAULT }) {
                    s.grain_kind = kind;
                }
                ui.add_space(lr::SLIDER_AIR + 2.0);
            }
            Row::Rough => {
                crate::slider_registry::draw(ui, "effects.grain_rough", s, facts);
            }
            Row::FreeModel => free_model(ui, s),
            Row::FilmAmount => crate::darkroom::slider(ui, "Korn", &mut s.film.grain, 0.0..=2.0, 1.0, 0.01),
            Row::FilmSize => crate::darkroom::slider(ui, "Korngröße", &mut s.film.grain_size, 0.5..=3.0, 1.0, 0.01),
            Row::FilmModel => film_model(ui, &mut s.film),
            Row::FilmFormat => {
                ui.add_space(lr::SLIDER_AIR);
                lr::labeled_segmented(ui, "Format", &mut s.film.format_mm, &[(35.0, "35 mm"), (60.0, "6×6"), (120.0, "4×5")], lr::SegRow::DEFAULT);
                ui.add_space(lr::SLIDER_AIR + 2.0);
            }
        }
    }
}

/// "Kornverlauf" of the film grain without a film (`grain_model_free`, "" = like film), greyed out without grain.
fn free_model(ui: &mut egui::Ui, s: &mut Settings) {
    lr::locked(ui, crate::lock_reason::needs(s.grain_amount, "Korn").as_deref(), |ui| {
        let mut model = if s.grain_model_free == film::GRAIN_EVEN { film::GRAIN_EVEN } else { "" };
        let tips = ["Korngröße überall gleich, wie im Filmmodell spektrafilm", "Korn wie bei echtem Film: gröber in den Schatten, feiner in den Lichtern (an Filmscans gemessen)"];
        ui.add_space(lr::SLIDER_AIR);
        let opts = [(film::GRAIN_EVEN, "Gleichmäßig"), ("", "Wie Film")];
        let row = ui.scope(|ui| lr::labeled_segmented(ui, "Kornverlauf", &mut model, &opts, lr::SegRow { tips: &tips, pad: 6.0, ..lr::SegRow::DEFAULT }));
        if row.inner {
            s.grain_model_free = model.to_string();
        }
        let label = ui.interact(egui::Rect::from_min_size(row.response.rect.min, egui::Vec2::new(96.0, 16.0)), ui.id().with("grain-model-free-label"), egui::Sense::hover());
        lr::hover_tip(ui, &label, "Korngröße je Helligkeit");
    });
    // the slider row "Rauigkeit" of the other kind is this much taller: switching the kind leaves the height alone
    ui.add_space(DIGITAL_ROW_EXTRA);
}

/// Height the slider row of "Rauigkeit" has over the segment row of "Kornverlauf" (measured with `GRAINEO_PANEL_HEIGHT`).
const DIGITAL_ROW_EXTRA: f32 = 6.0;

/// "Kornverlauf" (grain model) as in the Film Lab, greyed out without grain.
fn film_model(ui: &mut egui::Ui, f: &mut FilmSettings) {
    lr::locked(ui, crate::lock_reason::needs(f.grain, "Korn").as_deref(), |ui| {
        let mut model = film::grain_model(f);
        let tips = ["Korngröße überall gleich, wie im Filmmodell spektrafilm", "Korn wie bei echtem Film: gröber in den Schatten, feiner in den Lichtern (an Filmscans gemessen)"];
        ui.add_space(lr::SLIDER_AIR);
        let opts = [(film::GRAIN_EVEN, "Gleichmäßig"), (film::GRAIN_FILM, "Wie Film")];
        let row = ui.scope(|ui| lr::labeled_segmented(ui, "Kornverlauf", &mut model, &opts, lr::SegRow { tips: &tips, pad: 6.0, ..lr::SegRow::DEFAULT }));
        if row.inner {
            f.grain_model = model.to_string();
        }
        let label = ui.interact(egui::Rect::from_min_size(row.response.rect.min, egui::Vec2::new(96.0, 16.0)), ui.id().with("grain-model-label"), egui::Sense::hover());
        lr::hover_tip(ui, &label, "Korngröße je Helligkeit");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without the film grain (browser version) a new grain is digital; a stored film grain is left alone.
    #[test]
    fn a_new_grain_is_digital_where_the_film_grain_cannot_be_computed() {
        let none = Settings::default();
        assert_eq!(new_grain_kind(&none, true), GrainKind::DEFAULT);
        assert_eq!(new_grain_kind(&none, false), GrainKind::Digital);
        let stored = Settings { grain_amount: 0.4, grain_kind: GrainKind::Film, ..Settings::default() };
        assert_eq!(new_grain_kind(&stored, false), GrainKind::Film);
        assert_eq!(kind_locks(true), ["", ""], "both kinds can be chosen in the desktop app");
        let [digital, film] = kind_locks(false);
        assert!(digital.is_empty() && !film.is_empty(), "only the film grain is locked in the browser");
    }

    fn with_film() -> Option<Settings> {
        if !film::film_available() {
            return None;
        }
        let mut s = Settings::default();
        s.film.active = true;
        s.film.stock = "kodak_portra_400".into();
        Some(s)
    }

    #[test]
    fn rows_per_state() {
        let mut s = Settings::default();
        assert_eq!(s.grain_kind, GrainKind::DEFAULT);
        assert_eq!(rows(&s), [Row::Amount, Row::Size, Row::Kind, Row::FreeModel], "film grain is the default kind");
        s.grain_kind = GrainKind::Digital;
        assert_eq!(rows(&s), [Row::Amount, Row::Size, Row::Kind, Row::Rough]);
        assert_eq!(rows(&s).len(), 4, "both kinds show four rows: the group keeps its height");
        s.grain_amount = 0.4;
        assert_eq!(rows(&s).len(), 4, "without a film the amount changes no row");
        let Some(mut f) = with_film() else { return };
        assert_eq!(rows(&f), [Row::FilmAmount, Row::FilmSize, Row::FilmModel, Row::FilmFormat]);
        f.grain_amount = 0.3;
        assert_eq!(rows(&f), [Row::FilmAmount, Row::FilmSize, Row::FilmModel, Row::FilmFormat], "a stored effects grain shows no row");
        assert_eq!(f.effective().grain_amount, 0.0, "and does not act");
    }

    #[test]
    fn film_rows_write_film_fields() {
        let Some(mut s) = with_film() else { return };
        let d = Settings::default();
        assert!(!changed(&s, &d));
        s.film.grain = 1.5;
        s.film.format_mm = 120.0;
        assert!(changed(&s, &d));
        assert_eq!(s.grain_amount, 0.0, "film grain controls never touch the effects grain");
        reset(&mut s, &d);
        assert_eq!((s.film.grain, s.film.format_mm), (FilmSettings::default().grain, FilmSettings::default().format_mm));
    }

    #[test]
    fn switch_follows_the_shown_grain() {
        let mut s = Settings::default();
        set_switch(&mut s.bypass, false, true);
        assert!(s.bypass.grain && !s.bypass.film_grain && switch_state(&s));
        let Some(mut f) = with_film() else { return };
        set_switch(&mut f.bypass, true, true);
        assert!(f.bypass.film_grain && f.bypass.grain && switch_state(&f));
        let eff = f.effective();
        assert_eq!(eff.film.grain, 0.0);
        set_switch(&mut f.bypass, true, false);
        assert_eq!(f.effective().film.grain, f.film.grain);
    }
}
