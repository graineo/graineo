//! "Skin tones" section of the Edit panel: hue and saturation inside a fixed skin-tone region
//! (see `develop::skin`). Global only: no picker, no region selection, no skin-type classification.

use crate::sections::Section;
use develop::Settings;


/// Section title (also the key of its help card and of the copy/paste group).
pub const TITLE: &str = "Hauttöne";

/// `off`: the section's on/off switch (`Bypass::skin`).
pub fn section(ui: &mut egui::Ui, s: &mut Settings, d: &Settings, off: &mut bool) {
    let changed = s.skin_hue != d.skin_hue || s.skin_sat != d.skin_sat;
    let reset = Section::new(TITLE).changed(changed).switch(off).show(ui, |ui| {
        crate::slider_registry::draw(ui, "skin_tones.hue", s, None);
        crate::slider_registry::draw(ui, "skin_tones.saturation", s, None);
    }).reset;
    if reset {
        s.skin_hue = d.skin_hue;
        s.skin_sat = d.skin_sat;
    }
}
