//! Rows of 1.8 in the Edit panel: "Leuchten" in the Effects section ([`develop::glow`]) and "Objektiv-Unschärfe" in the
//! Sharpen section ([`develop::lens_deblur`]).

use develop::Settings;

use crate::lr;

/// Hint of the glow strength (also the key of its help card).
pub const GLOW_HINT: &str = "Weiches Leuchten um helle Bereiche, wie ein Diffusionsfilter";
/// Hint of the lens deblur slider (also the key of its help card).
pub const DEBLUR_HINT: &str = "Entfaltet die Unschärfe des Objektivs, ohne Säume; die Rauschschwelle gilt mit";

/// Does the glow differ from its default? (Effects section changed/reset.)
pub fn glow_changed(s: &Settings) -> bool {
    !s.glow.is_default()
}

/// Glow: strength, and while it acts its size and threshold. With a film the film's own diffusion filter and halation
/// apply instead (Film & Look); the rows are greyed out and say so. Dragging "Größe" or "Schwelle" with ⌥ held shows
/// the reach or the glowing areas in grey instead of the photo, only while the button is down ([`crate::slider_reveal`]).
pub fn glow(ui: &mut egui::Ui, s: &mut Settings) {
    let film = s.film.is_active();
    let rows = ui.add_enabled_ui(!film, |ui| {
        crate::slider_registry::draw(ui, "effects.glow", s, None);
        ui.add_enabled_ui(s.glow.amount > 0.0, |ui| {
            crate::slider_registry::draw(ui, "effects.glow_size", s, None);
            crate::slider_registry::draw(ui, "effects.glow_threshold", s, None);
        });
    });
    if film {
        let r = ui.interact(rows.response.rect, ui.scope_id().with("glow-film"), egui::Sense::hover());
        lr::hover_tip(ui, &r, "Mit Film wirken Diffusionsfilter und Lichthof des Films (Film & Look)");
    }
}

/// Hint of "Größe" (also the key of its help card).
pub const SIZE_HINT: &str = "Wie weit das Leuchten reicht; ⌥ beim Ziehen zeigt die Ausbreitung und verstellt fein";
/// Hint of "Schwelle" (also the key of its help card).
pub const THRESHOLD_HINT: &str = "Nur was heller ist, leuchtet; ⌥ beim Ziehen zeigt die betroffenen Bereiche und verstellt fein";

/// The slider "Größe" wherever it is drawn (the Effects section and its favourite); dragged with ⌥ it shows the
/// reach of the glow in grey ([`crate::slider_reveal`]).
pub fn size_row(ui: &mut egui::Ui, s: &mut Settings) -> bool {
    let d = develop::glow::Glow::default();
    let mut z = f64::from(s.glow.size);
    let changed = lr::slider_hint(ui, "Größe", &mut z, 0.0..=1.0, f64::from(d.size), 0.01, SIZE_HINT);
    if changed {
        s.glow.size = z as f32;
    }
    changed
}

/// The slider "Schwelle" wherever it is drawn: dragged with ⌥ it shows the glowing areas in grey.
pub fn threshold_row(ui: &mut egui::Ui, s: &mut Settings) -> bool {
    let d = develop::glow::Glow::default();
    let mut t = f64::from(s.glow.threshold);
    let changed = lr::slider_hint(ui, "Schwelle", &mut t, 0.3..=1.0, f64::from(d.threshold), 0.01, THRESHOLD_HINT);
    if changed {
        s.glow.threshold = t as f32;
    }
    changed
}

/// Remove lens blur: one slider; the noise threshold of the section applies to it as well.
pub fn lens_deblur(ui: &mut egui::Ui, s: &mut Settings) {
    crate::slider_registry::draw(ui, "sharpening.lens_deblur", s, None);
}
