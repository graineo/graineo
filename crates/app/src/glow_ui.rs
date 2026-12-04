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
/// the reach or the glowing areas in grey instead of the photo, only while the button is down ([`preview_of`]).
pub fn glow(ui: &mut egui::Ui, s: &mut Settings) {
    let film = s.film.is_active();
    let mut rects = [egui::Rect::NOTHING; 2];
    let rows = ui.add_enabled_ui(!film, |ui| {
        crate::slider_registry::draw(ui, "effects.glow", s, None);
        ui.add_enabled_ui(s.glow.amount > 0.0, |ui| {
            let d = develop::glow::Glow::default();
            let mut z = f64::from(s.glow.size);
            // own drawing here (its row starts the ⌥ preview); a favourite of the register as well
            let r = ui.scope(|ui| crate::slider_registry::at_origin(ui, "effects.glow_size", |ui| lr::slider_hint(ui, "Größe", &mut z, 0.0..=1.0, f64::from(d.size), 0.01, SIZE_HINT)));
            if r.inner {
                s.glow.size = z as f32;
            }
            rects[0] = r.response.rect;
            let mut t = f64::from(s.glow.threshold);
            let r = ui.scope(|ui| crate::slider_registry::at_origin(ui, "effects.glow_threshold", |ui| lr::slider_hint(ui, "Schwelle", &mut t, 0.3..=1.0, f64::from(d.threshold), 0.01, THRESHOLD_HINT)));
            if r.inner {
                s.glow.threshold = t as f32;
            }
            rects[1] = r.response.rect;
        });
    });
    let (down, alt, origin) = ui.input(|i| (i.pointer.primary_down(), i.modifiers.alt, i.pointer.press_origin()));
    let preview = if film || s.glow.amount <= 0.0 { develop::glow::Preview::Off } else { preview_of(down, alt, origin, rects) };
    if s.glow_preview != preview {
        s.glow_preview = preview;
    }
    if film {
        let r = ui.interact(rows.response.rect, ui.scope_id().with("glow-film"), egui::Sense::hover());
        lr::hover_tip(ui, &r, "Mit Film wirken Diffusionsfilter und Lichthof des Films (Film & Look)");
    }
}

/// Hint of "Größe" (also the key of its help card).
pub const SIZE_HINT: &str = "Wie weit das Leuchten reicht; ⌥ beim Ziehen zeigt die Ausbreitung";
/// Hint of "Schwelle" (also the key of its help card).
pub const THRESHOLD_HINT: &str = "Nur was heller ist, leuchtet; ⌥ beim Ziehen zeigt die betroffenen Bereiche";

/// The grey preview while the button is down with ⌥ and the press began on the row of "Größe" (`rects[0]`) or
/// "Schwelle" (`rects[1]`); otherwise none (released, ⌥ let go, another control).
fn preview_of(down: bool, alt: bool, origin: Option<egui::Pos2>, rects: [egui::Rect; 2]) -> develop::glow::Preview {
    use develop::glow::Preview;
    match origin {
        Some(p) if down && alt && rects[0].contains(p) => Preview::Size,
        Some(p) if down && alt && rects[1].contains(p) => Preview::Threshold,
        _ => Preview::Off,
    }
}

/// Remove lens blur: one slider; the noise threshold of the section applies to it as well.
pub fn lens_deblur(ui: &mut egui::Ui, s: &mut Settings) {
    crate::slider_registry::draw(ui, "sharpening.lens_deblur", s, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use develop::glow::Preview;

    #[test]
    fn the_preview_needs_option_and_a_press_on_its_row() {
        let size = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 20.0));
        let threshold = size.translate(egui::vec2(0.0, 24.0));
        let at = |y: f32| Some(egui::pos2(50.0, y));
        assert_eq!(preview_of(true, true, at(10.0), [size, threshold]), Preview::Size);
        assert_eq!(preview_of(true, true, at(30.0), [size, threshold]), Preview::Threshold);
        assert_eq!(preview_of(true, false, at(10.0), [size, threshold]), Preview::Off, "without ⌥");
        assert_eq!(preview_of(false, true, at(10.0), [size, threshold]), Preview::Off, "released");
        assert_eq!(preview_of(true, true, at(80.0), [size, threshold]), Preview::Off, "another control");
        assert_eq!(preview_of(true, true, None, [size, threshold]), Preview::Off);
    }
}
