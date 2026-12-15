//! The look "Foveon 2003" for the Foveon cameras: a look entry that carries a variant of the development
//! ([`develop::RenderVariant::Foveon2003`], chosen in the look panel, `film_look.rs`): a whole chain on the older cameras
//! (SD9 … DP2x), the slim output-stage form with an intensity on Merrill and Quattro. This module holds the start value
//! for new photos (setting `classicLook`, preferences → Develop) and what follows from it for unedited photos.

use develop::{RenderVariant, Settings};
use eframe::egui;

use crate::lr;

const KEY: &str = "classicLook";

/// Look of new photos of the older Foveon cameras (setting `classicLook`): the standard development unless the
/// preferences say "Foveon 2003".
pub fn standard() -> RenderVariant {
    standard_from(&library::settings::value(KEY))
}

fn standard_from(stored: &serde_json::Value) -> RenderVariant {
    match stored.as_str() {
        Some("foveon2003") => RenderVariant::Foveon2003,
        _ => RenderVariant::Standard,
    }
}

fn set_standard(v: RenderVariant) {
    library::settings::set(KEY, serde_json::json!(if v == RenderVariant::Foveon2003 { "foveon2003" } else { "standard" }));
}

/// Settings of a photo without own development: the start look applies to photos of the Foveon cameras only.
pub fn apply_standard(path: &std::path::Path, s: &mut Settings) {
    if engine::image_kind::of(path) == engine::image_kind::ImageKind::Foveon {
        s.variant = standard();
    }
}

/// Does the look "Foveon 2003" of this Sigma photo have an intensity (the intensity slider of the look panel acts)?
/// On the older cameras (`classic`) it is a whole chain without one.
pub fn has_intensity(s: &Settings, classic: bool) -> bool {
    s.variant == RenderVariant::Foveon2003 && !classic && !s.monochrome
}

/// Preferences → Develop: look of new photos (right side of a row).
pub fn prefs_switch(ui: &mut egui::Ui) {
    let mut v = standard();
    if lr::segmented(ui, &mut v, &[(RenderVariant::Standard, "Standard"), (RenderVariant::Foveon2003, "Foveon 2003")]) {
        set_standard(v);
    }
}

/// The settings with the start look taken out: an untouched photo of the older Foveon cameras carries the start
/// look of the preferences without being edited (`binning_ui::edited`).
pub fn without_standard(s: &Settings) -> std::borrow::Cow<'_, Settings> {
    without_standard_for(s, standard())
}

fn without_standard_for(s: &Settings, standard: RenderVariant) -> std::borrow::Cow<'_, Settings> {
    if s.variant != RenderVariant::Standard && s.variant == standard {
        std::borrow::Cow::Owned(Settings { variant: RenderVariant::Standard, ..s.clone() })
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_look_is_standard_unless_chosen() {
        assert_eq!(standard_from(&serde_json::Value::Null), RenderVariant::Standard);
        assert_eq!(standard_from(&serde_json::json!("standard")), RenderVariant::Standard);
        assert_eq!(standard_from(&serde_json::json!("foveon2003")), RenderVariant::Foveon2003);
        assert_eq!(standard_from(&serde_json::json!(3)), RenderVariant::Standard);
    }

    #[test]
    fn only_the_slim_form_has_an_intensity() {
        let on = Settings { variant: RenderVariant::Foveon2003, ..Settings::default() };
        assert!(has_intensity(&on, false) && !has_intensity(&on, true));
        assert!(!has_intensity(&Settings::default(), false));
        assert!(!has_intensity(&Settings { monochrome: true, ..on }, false));
    }

    #[test]
    fn the_start_look_alone_is_no_edit() {
        let s = Settings { variant: RenderVariant::Foveon2003, ..Settings::default() };
        assert_eq!(without_standard_for(&s, RenderVariant::Foveon2003).variant, RenderVariant::Standard);
        // another look than the start look stays an edit
        assert_eq!(without_standard_for(&s, RenderVariant::Standard).variant, RenderVariant::Foveon2003);
        assert_eq!(without_standard_for(&Settings::default(), RenderVariant::Foveon2003).variant, RenderVariant::Standard);
    }
}
