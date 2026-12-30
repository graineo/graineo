//! Highlight rebuild of Foveon photos (`develop::highlight_rebuild`): always on in the app, without a switch; here are
//! its sliders "Lichter-Farbe" and "Lichter-Detail" in the colour-cast section.

use develop::Settings;
use eframe::egui;
use std::path::Path;

/// At start: turns the rebuild on for Merrill, Quattro and the older cameras it is released for (`develop` starts with it
/// off for its reference checks;
/// `GRAINEO_FOVEON_HL` still wins). Stored values of the switches of earlier versions are not read any more.
pub fn turn_on() {
    develop::highlight_rebuild::set_enabled_merrill(true);
    develop::highlight_rebuild::set_enabled_quattro(true);
    develop::highlight_rebuild::set_enabled_classic(true);
    engine::switches::publish();
}

/// The two sliders; greyed out with the reason when they have no effect on this photo.
pub fn sliders(ui: &mut egui::Ui, s: &mut Settings, path: &Path) {
    use develop::quattro::HighlightState;
    let reason = if s.monochrome {
        Some(crate::tr("Nur für Farbe"))
    } else if develop::quattro::is_classic_cached(path) {
        Some(crate::tr("Nur für Merrill und Quattro"))
    } else if !develop::quattro::is_prepared_cached(path) {
        if matches!(develop::highlight_post::weight(path), Some(None)) {
            Some(crate::tr("Dieses Foto hat keine rekonstruierbaren Lichter"))
        } else {
            // known rebuilt areas, or not yet developed in this session (a base from the disk cache): the first move
            // develops the photo once and learns its areas
            None
        }
    } else {
        match develop::quattro::highlight_state(path) {
            Some(HighlightState::None) => Some(crate::tr("Dieses Foto hat keine rekonstruierbaren Lichter")),
            Some(HighlightState::Rebuilt { sliders: false }) => {
                Some(crate::tr("Bei diesem Foto (hohe ISO) ohne Regler, die Rekonstruktion wirkt automatisch"))
            }
            Some(HighlightState::Rebuilt { sliders: true }) => None,
            // unknown while the preparation runs; a base from the disk cache without a note (older cache) leaves the
            // sliders on: the first move prepares the photo and learns its state
            None if develop::quattro::is_preparing(path) => {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
                Some(crate::tr("Lichter werden rekonstruiert …"))
            }
            None => None,
        }
    };
    ui.add_space(4.0);
    crate::lr::locked(ui, reason, |ui| {
        crate::slider_registry::draw(ui, "highlights.colour", s, None);
        crate::slider_registry::draw(ui, "highlights.detail", s, None);
    });
    if let Some(r) = reason {
        ui.label(egui::RichText::new(r).small().weak());
    }
}
