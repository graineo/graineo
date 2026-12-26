//! Marks under the symbols of the tool rail (user, 03.12.2026): a small dot under each tool that has changed something
//! on the photo shown – Edit, Look (film, look), Crop (crop, straighten, rotation, perspective, wide angle), Masks,
//! Retouch. The tooltip of the symbol adds "verändert". Measured against graineo's neutral settings like the "edited"
//! mark of the filmstrip ([`crate::binning_ui::edited_photo`]); each field counts for exactly one tool.

use develop::Settings;

use crate::workspace::ToolTab;

/// The tools that changed something in `s`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    pub edit: bool,
    pub look: bool,
    pub crop: bool,
    pub masks: bool,
    pub retouch: bool,
}

impl Marks {
    #[cfg(test)]
    fn of(s: &Settings) -> Self {
        Self::with(s, crate::binning_ui::edited)
    }

    /// The marks of the photo at `path` with the settings `s`.
    pub fn of_photo(path: &std::path::Path, s: &Settings) -> Self {
        Self::with(s, |rest| crate::binning_ui::edited_photo(path, rest))
    }

    fn with(s: &Settings, edited: impl FnOnce(&Settings) -> bool) -> Self {
        let d = Settings::default();
        let crop = s.crop != d.crop || s.crop_angle != d.crop_angle || s.perspective_v != d.perspective_v || s.perspective_h != d.perspective_h || s.perspective_guides != d.perspective_guides || s.wide_angle != d.wide_angle || s.rotate != d.rotate;
        let masks = s.local.as_ref().is_some_and(|doc| !doc.layers.is_empty());
        let retouch = !s.spots.is_empty() || !s.red_eyes.is_empty() || !s.removals.is_empty();
        let look = s.film.is_active() || (s.raw.look != d.raw.look && s.raw.look != "neutral");
        // Edit: everything else (the fields of the other tools at neutral)
        let rest = Settings {
            crop: d.crop,
            crop_angle: d.crop_angle,
            perspective_v: d.perspective_v,
            perspective_h: d.perspective_h,
            perspective_guides: d.perspective_guides.clone(),
            wide_angle: d.wide_angle.clone(),
            rotate: d.rotate,
            local: d.local.clone(),
            spots: Vec::new(),
            red_eyes: Vec::new(),
            removals: Vec::new(),
            film: d.film.clone(),
            raw: develop::settings::RawAdjust { look: d.raw.look.clone(), look_name: d.raw.look_name.clone(), look_package: d.raw.look_package.clone(), ..s.raw.clone() },
            ..s.clone()
        };
        let edit = edited(&rest);
        Marks { edit, look, crop, masks, retouch }
    }

    /// Is tool `t` marked?
    pub fn has(&self, t: ToolTab) -> bool {
        match t {
            ToolTab::Edit => self.edit,
            ToolTab::FilmLook => self.look,
            ToolTab::Crop => self.crop,
            ToolTab::Masks => self.masks,
            ToolTab::Retouch => self.retouch,
            _ => false,
        }
    }
}

impl crate::App {
    /// The marks of the photo shown, for both rails. None before its settings are read: until then the entry holds the
    /// start values of a RAW, which would count as a change of a JPEG.
    pub(crate) fn shown_marks(&self) -> Marks {
        if self.in_people() {
            return Marks::default();
        }
        self.active_entry().map(|i| &self.entries[i]).filter(|e| e.loaded).map(|e| Marks::of_photo(&e.path, &e.settings)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_photo_marks_nothing() {
        assert_eq!(Marks::of(&Settings::default()), Marks::default());
        for name in ["a.jpg", "a.heic", "a.tif", "a.CR2", "a.X3F"] {
            let path = std::path::Path::new("/p").join(name);
            let start = crate::camera_defaults::unedited(&path);
            assert_eq!(Marks::of_photo(&path, &start), Marks::default(), "{name}");
            assert!(!crate::binning_ui::edited_photo(&path, &start), "{name}");
            let changed = Settings { exposure: 0.5, ..start };
            assert!(crate::binning_ui::edited_photo(&path, &changed) && Marks::of_photo(&path, &changed).edit, "{name}");
        }
    }

    #[test]
    fn each_change_marks_its_own_tool() {
        let s = Settings { exposure: 0.5, ..Settings::default() };
        assert_eq!(Marks::of(&s), Marks { edit: true, ..Marks::default() });
        let s = Settings { crop_angle: 2.0, rotate: 1, ..Settings::default() };
        assert_eq!(Marks::of(&s), Marks { crop: true, ..Marks::default() });
        let mut s = Settings::default();
        s.raw.look = "x100v/provia".into();
        assert_eq!(Marks::of(&s), Marks { look: true, ..Marks::default() });
        s.raw.look = "neutral".into();
        assert_eq!(Marks::of(&s), Marks::default(), "neutral is no look");
        let s = Settings { local: Some(masks::Document { version: 4, layers: Vec::new() }), ..Settings::default() };
        assert_eq!(Marks::of(&s), Marks::default(), "an empty mask document changes nothing");
        let m = Marks { edit: true, crop: true, ..Marks::default() };
        assert!(m.has(ToolTab::Edit) && m.has(ToolTab::Crop) && !m.has(ToolTab::Masks) && !m.has(ToolTab::Info));
    }
}
