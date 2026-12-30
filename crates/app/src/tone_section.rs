//! The section "Tonwert" of the Edit tray, one for every kind of photo (Sigma X3F, other RAWs, finished images).
//!
//! What differs between the pipelines lives in two places only:
//! - each slider in the register (`slider_registry`, keyed by `doc`): range, step, unit, tooltip, help card and the
//!   dimming with a film (Sigma's tone curve, which the film replaces, carries contrast, highlights, shadows, whites
//!   and blacks; other cameras keep highlights, shadows, whites and blacks before their tone curve);
//! - [`ToneSpec`]: what the section itself needs to know about the photo (the HDR row's automatic source).
//!
//! The header (switch, "Automatisch", reset), the rows and their order are the same for all photos.

use develop::Settings;
use eframe::egui;
use rawdev::RawFacts;

use crate::sections::head::AutoChip;

/// Title of the section (translation key; its stored key is `tone`, `sections::registry`).
pub const TITLE: &str = "Tonwert";

/// The register's sliders of the section, in the order they are shown; the HDR row follows them.
pub const ROWS: [&str; 8] = ["tone.exposure", "tone.contrast", "tone.highlights", "tone.highlight_return", "tone.shadows", "tone.whites", "tone.blacks", "tone.fill_light"];

/// The pipeline of the open photo as far as the section needs it.
#[derive(Clone, Copy)]
pub struct ToneSpec<'a> {
    /// the RAW or finished image of a non-Sigma photo, `None` for Sigma: chooses the sliders' scales in the register
    pub doc: Option<&'a RawFacts>,
    /// the HDR rendition is on unless the user switched it ("HDR-Leuchtkraft automatisch an" and a photo that
    /// reaches past white): every X3F does, so only the preference counts there
    pub hdr_auto: bool,
}

impl<'a> ToneSpec<'a> {
    /// The spec of a photo: `doc` of a non-Sigma photo, `None` for Sigma.
    pub fn of(doc: Option<&'a RawFacts>) -> Self {
        let hdr_auto = match doc {
            Some(d) => d.hdr_auto(),
            None => develop::HdrOutput::default_on(),
        };
        Self { doc, hdr_auto }
    }
}

/// Neutral values of the section's fields: the same for every kind of photo (`camera_defaults::neutral` changes noise
/// and lens fields only for finished images; a test checks it).
fn neutral() -> Settings {
    crate::camera_defaults::neutral(false)
}

/// Does any value of the section differ from neutral (marks the header)?
pub fn changed(s: &Settings) -> bool {
    let d = neutral();
    s.exposure != d.exposure
        || s.contrast != d.contrast
        || s.highlight != d.highlight
        || s.highlight_return != d.highlight_return
        || s.shadow != d.shadow
        || s.raw.whites != d.raw.whites
        || s.raw.blacks != d.raw.blacks
        || s.fill_light != d.fill_light
        || s.hdr != d.hdr
}

/// Set the section's values back to neutral (the header's reset).
pub fn reset(s: &mut Settings) {
    let d = neutral();
    s.exposure = d.exposure;
    s.contrast = d.contrast;
    s.highlight = d.highlight;
    s.highlight_return = d.highlight_return;
    s.shadow = d.shadow;
    s.raw.whites = d.raw.whites;
    s.raw.blacks = d.raw.blacks;
    s.fill_light = d.fill_light;
    // the HDR row has no group heading of its own: the section header resets it
    s.hdr = d.hdr;
}

/// Draw the section. `auto_tip`, `auto`: tooltip and state of "Automatisch" in the header. Returns whether that
/// button was clicked (the caller runs the automatic tone as a job, as ⌘U).
pub fn section(ui: &mut egui::Ui, s: &mut Settings, spec: &ToneSpec, auto_tip: String, auto: AutoChip) -> bool {
    use develop::settings::Section;
    let was = s.bypass.off(Section::Tone);
    let mut off = was;
    let head = crate::sections::Section::new(TITLE).changed(changed(s)).switch(&mut off).auto(engine::auto::Auto::Tone, auto_tip).auto_state(auto).show(ui, |ui| {
        for id in ROWS {
            crate::slider_registry::draw(ui, id, s, spec.doc);
        }
        // HDR rendition: gain map on export, on an HDR display also in the preview (not for Sigma yet)
        crate::hdr_output_ui::section(ui, s, spec.hdr_auto);
    });
    crate::raw_app::switch_section(s, Section::Tone, was, off);
    if head.reset {
        reset(s);
    }
    head.action
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every row is a slider of the register in the section "Tonwert", for Sigma and other cameras alike, and the
    /// register lists them in the same order.
    #[test]
    fn rows_are_the_registers_tone_sliders_in_order() {
        let ids: Vec<&str> = crate::slider_registry::ENTRIES.iter().filter(|e| e.section == TITLE && e.id != "tone.hdr_headroom").map(|e| e.id).collect();
        assert_eq!(ids, ROWS.to_vec());
        for id in ROWS {
            let e = crate::slider_registry::find(id).unwrap();
            assert!(e.available(false) && (e.available(true) || id == "tone.highlight_return"), "{id} for every photo");
        }
    }

    /// The neutral tone values are the same for RAWs and finished images, so one reset fits every photo.
    #[test]
    fn neutral_is_the_same_for_every_kind() {
        let mut a = crate::camera_defaults::neutral(true);
        let b = crate::camera_defaults::neutral(false);
        reset(&mut a);
        for (x, y) in [(a.exposure, b.exposure), (a.contrast, b.contrast), (a.highlight, b.highlight), (a.shadow, b.shadow)] {
            assert_eq!(x, y);
        }
        assert_eq!((a.raw.whites, a.raw.blacks, a.fill_light, a.hdr.clone()), (b.raw.whites, b.raw.blacks, b.fill_light, b.hdr.clone()));
        assert!(!changed(&a));
        assert!(!changed(&crate::camera_defaults::neutral(true)));
    }

    /// Each field of the section marks the header and goes back with the reset; other sections are left alone.
    #[test]
    fn changed_and_reset_cover_every_field() {
        let edits: [fn(&mut Settings); 9] = [
            |s| s.exposure = 0.5,
            |s| s.contrast = -0.3,
            |s| s.highlight = 0.2,
            |s| develop::highlight_return::set_own(s, 0.0),
            |s| s.shadow = -0.4,
            |s| s.raw.whites = 0.1,
            |s| s.raw.blacks = -0.1,
            |s| s.fill_light = 0.6,
            |s| s.hdr.on = Some(true),
        ];
        for edit in edits {
            let mut s = Settings { vibrance: 0.25, ..Settings::default() };
            edit(&mut s);
            assert!(changed(&s));
            reset(&mut s);
            assert!(!changed(&s));
            assert_eq!(s.vibrance, 0.25, "other sections untouched");
        }
    }

    /// Sigma's spec has no RAW and takes the preference for the HDR row.
    #[test]
    fn sigma_spec() {
        let spec = ToneSpec::of(None);
        assert!(spec.doc.is_none());
        assert_eq!(spec.hdr_auto, develop::HdrOutput::default_on());
    }
}
