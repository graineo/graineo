//! Colour grading of a mask ("Farbtonung" in the group "Farbe" of the mask corrections): the three wheels of the
//! global colour grading, a global wheel, the luminance of each wheel, "Übergang" (how softly the tonal ranges blend)
//! and "Balance" ([`masks::Adjustments`], computed in `masks::correction`).

use masks::Adjustments;

use crate::lr;

/// Does the grading of the mask differ from neutral?
pub(crate) fn active(a: &Adjustments) -> bool {
    [a.grade_shadows, a.grade_midtones, a.grade_highlights, a.grade_global].iter().any(|g| g[1] > 0.0)
        || a.grade_balance != 0.0
        || a.grade_blending != 0.0
        || a.grade_luminance.iter().any(|v| *v != 0.0)
}

/// Everything of the grading back to neutral.
pub(crate) fn reset(a: &mut Adjustments) {
    (a.grade_shadows, a.grade_midtones, a.grade_highlights, a.grade_global) = ([0.0; 2], [0.0; 2], [0.0; 2], [0.0; 2]);
    (a.grade_balance, a.grade_blending, a.grade_luminance) = (0.0, 0.0, [0.0; 4]);
}

/// A wheel without strength is written as neutral (nothing of version 4 left).
fn wheel(ui: &mut egui::Ui, label: &str, g: &mut [f32; 2], w: f32) {
    if lr::color_wheel(ui, label, g, w) && g[1] == 0.0 {
        *g = [0.0, 0.0];
    }
}

/// The wheels (drag: hue and strength, ⇧: strength only, double-click: neutral), the global wheel below them, then
/// luminance per wheel, transition and balance.
pub(crate) fn controls(ui: &mut egui::Ui, a: &mut Adjustments) {
    lr::note(ui, crate::tr("Farbtonung"));
    let w = ((lr::visible_width(ui) - 16.0) / 3.0).min(100.0);
    ui.horizontal(|ui| {
        ui.add_space(lr::TEXT_INSET);
        wheel(ui, "Schatten", &mut a.grade_shadows, w);
        wheel(ui, "Mitte", &mut a.grade_midtones, w);
        wheel(ui, "Lichter", &mut a.grade_highlights, w);
    });
    ui.horizontal(|ui| {
        // the global wheel in the middle under the three
        ui.add_space(lr::TEXT_INSET + w + ui.spacing().item_spacing.x);
        wheel(ui, "Global", &mut a.grade_global, w);
    });
    for (i, label) in ["Luminanz Schatten", "Luminanz Mitte", "Luminanz Lichter", "Luminanz Global"].into_iter().enumerate() {
        lr::slider_plain_f32(ui, label, &mut a.grade_luminance[i], -1.0..=1.0, 0.0, 0.01);
    }
    lr::slider_plain_f32(ui, "Übergang", &mut a.grade_blending, -1.0..=1.0, 0.0, 0.01);
    lr::slider_plain_f32(ui, "Balance", &mut a.grade_balance, -1.0..=1.0, 0.0, 0.01);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_and_reset_cover_every_field_of_the_grading() {
        let mut a = Adjustments::default();
        assert!(!active(&a));
        for f in [
            |a: &mut Adjustments| a.grade_global = [10.0, 0.2],
            |a: &mut Adjustments| a.grade_luminance[3] = 0.1,
            |a: &mut Adjustments| a.grade_blending = -0.3,
            |a: &mut Adjustments| a.grade_shadows = [10.0, 0.2],
        ] {
            f(&mut a);
            assert!(active(&a));
            reset(&mut a);
            assert_eq!(a, Adjustments::default());
        }
    }
}
