//! Noise reduction of Foveon photos: "Classic" (Sigma's sliders) or "Wavelet" (`develop::foveon_wavelet`, two sliders
//! for colour and brightness noise). The extended reduction finds the noise itself from the calibration of the camera at
//! the photo's ISO, so its start values suit every ISO; stripes and lone dots are handled without a slider.

use develop::settings::FoveonNoise;
use develop::Settings;

use crate::lr;

/// The choice of the method as a segment row with its label; returns whether "Extended" is on.
pub fn mode(ui: &mut egui::Ui, s: &mut Settings) -> bool {
    // test hook `GRAINEO_FOVEON_NOISE=extended` (with a test data folder): "Wavelet" on at the first drawing, as a
    // click would (screenshots without mouse control)
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        if std::env::var_os("GRAINEO_DATA_DIR").is_some() && std::env::var("GRAINEO_FOVEON_NOISE").is_ok_and(|v| v == "extended") && s.raw.foveon_noise.is_none() {
            s.raw.foveon_noise = Some(FoveonNoise::START);
        }
    });
    let mut extended = s.raw.foveon_noise.is_some();
    ui.horizontal(|ui| {
        let tips = ["Das bewährte Verfahren mit den gewohnten Reglern", "Trennt Luminanz- und Farbrauschen in mehreren Stufen, entfernt Streifen und Einzelpunkte"];
        let row = lr::SegRow { tips: &tips, locked: &[], pad: 6.0, fill: false, label_w: 72.0 };
        if lr::labeled_segmented(ui, "Verfahren", &mut extended, &[(false, "Klassisch"), (true, "Wavelet")], row) {
            // the values of this photo's last "Wavelet" come back (kept while "Classic" is chosen)
            if extended {
                s.raw.foveon_noise = Some(s.raw.foveon_noise_kept.take().unwrap_or(FoveonNoise::START));
            } else {
                s.raw.foveon_noise_kept = s.raw.foveon_noise.take();
            }
        }
        crate::help::info(ui, "foveon-noise", "Rauschminderung", &crate::help::FOVEON_NOISE);
    });
    extended
}

/// Tooltip of the colour slider (both methods).
pub const COLOR_HINT: &str = "Entfernt farbige Flecken";
/// Tooltip of the banding slider (Merrill; classic and extended method).
pub const BANDING_HINT: &str = "Gleicht feine Spaltenstreifen aus";
/// Tooltip of the luminance slider (both methods).
pub const LUMA_HINT: &str = "Glättet das Korn";
