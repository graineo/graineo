//! Why a control of the Edit panel, the Film Lab or a dialog is locked: the short texts [`crate::lr::locked`] shows as the tooltip
//! over it. One place, so that the same lock says the same everywhere (section, favourite, Film Lab).

use develop::Settings;

/// "… steht auf 0": the control shapes the effect of `name`, which is at 0.
pub fn at_zero(name: &str) -> String {
    crate::trf!("{name} steht auf 0", name = crate::tr(name))
}

/// "… ist aus": the control belongs to `name`, which is switched off.
pub fn off(name: &str) -> String {
    crate::trf!("{name} ist aus", name = crate::tr(name))
}

/// [`at_zero`] unless `amount` is above 0.
pub fn needs(amount: f32, name: &str) -> Option<String> {
    (amount <= 0.0).then(|| at_zero(name))
}

/// The film's curve replaces the camera's tone curve and everything that shapes it.
pub fn film_curve(s: &Settings) -> Option<String> {
    s.film.is_active().then(|| crate::tr("Der Film bringt seine eigene Tonkurve mit").to_string())
}

/// Copying metadata: the photo copied from has no value there.
pub fn source_empty() -> String {
    crate::tr("Bei diesem Foto leer").to_string()
}

/// The way the keywords go on: they are not copied.
pub fn keywords_left_out() -> String {
    crate::tr("Keine Stichwörter gewählt").to_string()
}

/// No effect on a monochrome photo.
pub fn colour_only(s: &Settings) -> Option<String> {
    s.monochrome.then(|| crate::tr("Wirkt nur in Farbe").to_string())
}

/// The glow: with a film its own diffusion filter and halation act instead.
pub fn film_glow(s: &Settings) -> Option<String> {
    s.film.is_active().then(|| crate::tr("Mit Film wirken Diffusionsfilter und Lichthof des Films (Film & Look)").to_string())
}

/// Sigma's correction of the colour fringes: the slider belongs to the choice `mode` of "Korrektur".
pub fn fringe_mode(s: &Settings, mode: develop::lens::CaMode) -> Option<String> {
    let name = if mode == develop::lens::CaMode::Manual { "Manuell" } else { "Profil" };
    (s.ca_mode != mode).then(|| crate::trf!("Nur bei Korrektur „{mode}“", mode = crate::tr(name)))
}

/// The lens profile's sliders: none found, or switched off.
pub fn lens_profile(found: bool, on: bool) -> Option<String> {
    if !found {
        Some(crate::tr("Kein Profil gefunden").to_string())
    } else {
        (!on).then(|| off("Profil"))
    }
}

/// The colour harmony's sliders: no template chosen.
pub fn harmony(h: &develop::harmony::Harmony) -> Option<String> {
    (h.kind == develop::harmony::Kind::None).then(|| crate::tr("Keine Harmonie gewählt").to_string())
}

/// "Luminanz" of the colour grading (`global`: the point Global is chosen).
pub fn grading_luminance(s: &Settings, global: bool) -> Option<String> {
    if global {
        Some(crate::tr("Global hat keine Luminanz").to_string())
    } else {
        (!develop::process::modern(s)).then(|| crate::tr("Erst ab Bildberechnung 1.7").to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slider_registry as registry;
    use develop::lens::CaMode;
    use eframe::egui;

    /// The texts shown while the pointer rests over the middle of what `draw` draws (long enough for a tooltip).
    fn resting(mut draw: impl FnMut(&mut egui::Ui)) -> Vec<String> {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        let mut at = egui::pos2(-1.0, -1.0);
        let mut texts = Vec::new();
        for i in 0..8 {
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(i) * 0.4), events: vec![egui::Event::PointerMoved(at)], ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                ui.set_max_width(260.0);
                at = ui.scope(|ui| draw(ui)).response.rect.center();
            });
            texts.clear();
            for c in &out.shapes {
                collect(&c.shape, &mut texts);
            }
        }
        texts
    }

    fn collect(s: &egui::Shape, out: &mut Vec<String>) {
        match s {
            egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }

    fn with_film() -> Settings {
        let mut s = Settings::default();
        s.film.active = true;
        s.film.stock = "kodak_portra_400".into();
        assert!(s.film.is_active());
        s
    }

    /// Every slider of the register that is greyed out tells why under the pointer, at its place and as a favourite, and
    /// only that (not also what it would do).
    #[test]
    fn a_locked_slider_says_why() {
        let mono = Settings { monochrome: true, ..Settings::default() };
        let film = film_curve(&with_film()).unwrap();
        let glow = film_glow(&with_film()).unwrap();
        let colour = colour_only(&mono).unwrap();
        let plain = Settings::default();
        let cases: Vec<(&'static str, &Settings, String)> = vec![
            ("vignette", &plain, at_zero("Vignette")),
            ("grain", &plain, at_zero("Korn")),
            ("glow", &plain, at_zero("Leuchten")),
            ("ca", &plain, fringe_mode(&plain, CaMode::Profile).unwrap()),
            ("mono", &mono, colour),
        ];
        let id = |k: &str| match k {
            "vignette" => "effects.vignette_mid",
            "grain" => "effects.grain_size",
            "glow" => "effects.glow_size",
            "ca" => "lens.ca_profile",
            _ => "presence.vibrance",
        };
        let film_settings = with_film();
        let mut all: Vec<(&'static str, &Settings, String)> = cases.into_iter().map(|(k, s, why)| (id(k), s, why)).collect();
        for tone in ["tone.contrast", "tone.highlights", "tone.shadows", "tone.whites", "tone.blacks"] {
            all.push((tone, &film_settings, film.clone()));
        }
        all.push(("effects.glow", &film_settings, glow));
        for (id, s, why) in all {
            let entry = registry::find(id).unwrap_or_else(|| panic!("{id}"));
            let (mut a, mut b) = (s.clone(), s.clone());
            let place = resting(|ui| {
                registry::draw(ui, entry.id, &mut a, None);
            });
            assert_eq!(place.iter().filter(|t| **t == why).count(), 1, "{id}: {place:?}");
            let favourite = resting(|ui| {
                registry::draw_favorite(ui, entry, &mut b, None);
            });
            assert_eq!(favourite.iter().filter(|t| **t == why).count(), 1, "{id} as a favourite: {favourite:?}");
        }
        // usable: no reason
        let mut s = Settings::default();
        let free = resting(|ui| {
            registry::draw(ui, "tone.contrast", &mut s, None);
        });
        assert!(!free.contains(&film), "{free:?}");
    }

    /// A lock of the section reaches the favourite with its reason; of nested locks only the outer one is told.
    #[test]
    fn a_section_lock_is_told_once_and_by_the_favourite() {
        let entry = registry::find("effects.grain_size").unwrap();
        let (mut a, mut b) = (Settings::default(), Settings::default());
        let place = resting(|ui| {
            crate::lr::locked(ui, Some("outer"), |ui| registry::draw(ui, entry.id, &mut a, None));
        });
        assert!(place.contains(&"outer".to_string()) && !place.contains(&at_zero("Korn")), "{place:?}");
        let favourite = resting(|ui| {
            registry::draw_favorite(ui, entry, &mut b, None);
        });
        assert!(favourite.contains(&"outer".to_string()), "{favourite:?}");
        assert_eq!(crate::lr::lock_reason(), None);
    }

    /// The panels lock only with a reason: a bare `add_enabled` greys a control out without saying why.
    #[test]
    fn the_panels_have_no_silent_locks() {
        let sources = [
            ("slider_registry.rs", include_str!("slider_registry.rs")),
            ("raw_app.rs", include_str!("raw_app.rs")),
            ("film_look.rs", include_str!("film_look.rs")),
            ("look_presets.rs", include_str!("look_presets.rs")),
            ("binning_ui.rs", include_str!("binning_ui.rs")),
            ("detail_ui.rs", include_str!("detail_ui.rs")),
            ("detail_graph.rs", include_str!("detail_graph.rs")),
            ("grain_ui.rs", include_str!("grain_ui.rs")),
            ("glow_ui.rs", include_str!("glow_ui.rs")),
            ("atmosphere_ui.rs", include_str!("atmosphere_ui.rs")),
            ("grading_ui.rs", include_str!("grading_ui.rs")),
            ("harmony_ui.rs", include_str!("harmony_ui.rs")),
            ("highlight_ui.rs", include_str!("highlight_ui.rs")),
            ("ai_denoise_ui.rs", include_str!("ai_denoise_ui.rs")),
            ("metadata_copy_ui.rs", include_str!("metadata_copy_ui.rs")),
            ("metadata_templates.rs", include_str!("metadata_templates.rs")),
            ("metadata_templates_ui.rs", include_str!("metadata_templates_ui.rs")),
            ("my_filters_ui.rs", include_str!("my_filters_ui.rs")),
            ("darkroom_panel.rs", include_str!("darkroom_panel.rs")),
            ("darkroom_extended.rs", include_str!("darkroom_extended.rs")),
        ];
        for (name, src) in sources {
            assert!(!src.contains(".add_enabled"), "{name}: use lr::locked with a reason");
        }
    }
}
