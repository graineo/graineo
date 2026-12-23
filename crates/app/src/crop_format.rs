//! Remembered aspect ratio of the Crop tool: a fixed format chosen on one photo is applied when the tool opens on the
//! next photo that is not cropped yet (or when another photo is shown while the tool is open).
//!
//! Orientation: the format keeps its relation to the photo. A landscape frame on a landscape photo becomes a portrait
//! frame on a portrait photo (the common case: "3:2" means the long side along the long side), a frame chosen across
//! the photo (4:5 portrait on a landscape photo, e.g. for a vertical cut) stays across on the next one. A square photo
//! or a square format carries no relation; it keeps the last one.
//!
//! "Original" is not a fixed number but the ratio of each photo: it never crops, it only takes over the ratio of the
//! photo shown. "Free" has nothing to apply. Photos already cropped (or straightened, or with perspective) stay as
//! they are. The change is an ordinary develop step (⌘Z), and Esc/Cancel of the tool restores the state before it.
//!
//! One rule keeps the format row and the frame together (issue #53): what the row shows is what the frame has. The
//! remembered format ([`Memory::remembered`], the last explicit choice) is applied to a photo that is not cropped; on a
//! photo that is cropped the frame stays and the row shows its real ratio, the remembered format waits for the next
//! uncropped photo. [`plan`] decides, [`App::crop_format_sync`] / [`App::crop_format_adopt`] carry it out.

use develop::geometry::{self, Frame};
use develop::Settings;

use crate::App;

/// What the Crop tool remembers besides the active ratio ([`App::crop_aspect`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    /// The frame lies across the photo (portrait frame on a landscape photo or the other way round)
    pub crossed: bool,
    /// "Original" was chosen: the ratio of each photo, nothing is cropped
    pub original: bool,
    /// The format chosen last (`None` = free), whatever the frame of the photo shown has: applied to the next photo
    /// that is not cropped yet. The ratio on the row is [`App::crop_aspect`], which always follows the frame.
    pub remembered: Option<f32>,
}

/// Is the crop of `s` still the whole photo, without straightening or a perspective correction? Only then the
/// remembered format may set a frame.
pub fn uncropped(s: &Settings) -> bool {
    s.crop == Settings::default().crop
        && s.crop_angle == 0.0
        && s.perspective_v == 0.0
        && s.perspective_h == 0.0
        && s.perspective_guides.is_off()
        && !s.wide_angle.is_active()
}

/// Does a frame with ratio `r` (width/height) lie across a photo of `ow` × `oh`? `None` when either is square (no
/// orientation to compare).
pub fn crossed(r: f32, ow: f32, oh: f32) -> Option<bool> {
    let square = |a: f32| (a - 1.0).abs() < 1e-3;
    let photo = ow / oh.max(1.0);
    if square(r) || square(photo) {
        return None;
    }
    Some((r > 1.0) != (photo > 1.0))
}

/// The ratio `r` (either orientation) turned for a photo of `ow` × `oh`: along the photo, or across it.
pub fn for_photo(r: f32, crossed: bool, ow: f32, oh: f32) -> f32 {
    let long = r.max(1.0 / r);
    let landscape = (ow >= oh) != crossed;
    if landscape {
        long
    } else {
        1.0 / long
    }
}

/// The largest frame of ratio `r` in a photo of `ow` × `oh`, centred: settings value `crop` (relative to the upright
/// photo). Exact, so it touches two opposite edges and has room along the other axis (see `Frame::slide_to`).
pub fn largest_centred(r: f32, ow: f32, oh: f32) -> [f32; 4] {
    let (w, h) = if ow / oh > r { (oh * r, oh) } else { (ow, ow / r) };
    [0.5, 0.5, (w / ow).min(1.0), (h / oh).min(1.0)]
}

impl App {
    /// Remember the active ratio as the chosen format and how it lies on the open photo (after the format was chosen
    /// or flipped).
    pub(crate) fn crop_format_note(&mut self) {
        self.crop_memory.remembered = self.crop_aspect;
        let Some(r) = self.crop_aspect else { return };
        let Some((ow, oh)) = self.crop_photo_size() else { return };
        if let Some(c) = crossed(r, ow, oh) {
            self.crop_memory.crossed = c;
        }
    }

    /// Size of the open photo, upright (after its quarter turns).
    fn crop_photo_size(&self) -> Option<(f32, f32)> {
        let c = self.current.as_ref()?;
        let [fw, fh] = c.loaded.full_size;
        Some(Frame::full(fw, fh, geometry::quarters(&self.entries[c.index].settings, c.loaded.cal.orientation)).oriented())
    }

    /// Ratio (w/h) of the frame the open photo has now.
    fn crop_frame_ratio(&self) -> Option<f32> {
        let c = self.current.as_ref()?;
        let [fw, fh] = c.loaded.full_size;
        let f = Frame::from_settings(&self.entries[c.index].settings, fw, fh, c.loaded.cal.orientation);
        Some(f.w / f.h.max(1e-3))
    }

    /// The Crop tool opens on the current photo (or another photo is shown while it is open): make the row and the
    /// frame agree ([`plan`]). Called after the state for Esc was taken. Without a loaded photo the change waits
    /// (`crop_format_pending`) and is done when it is shown.
    pub(crate) fn crop_format_sync(&mut self) {
        let (Some(index), Some((ow, oh)), Some(frame)) = (self.current.as_ref().map(|c| c.index), self.crop_photo_size(), self.crop_frame_ratio()) else {
            self.crop_format_pending = true;
            return;
        };
        self.crop_format_pending = false;
        let p = plan(self.crop_memory, self.crop_aspect, &self.entries[index].settings, ow, oh, frame);
        self.crop_aspect = p.aspect;
        if let Some(crop) = p.crop {
            self.entries[index].settings.crop = crop;
        }
        self.crop_seen = Some((self.entries[index].settings.crop, self.entries[index].settings.crop_angle));
    }

    /// The frame was changed from outside the tool (⌘Z, history, reset, Cancel): the row takes over the ratio the
    /// frame has now; nothing is applied to the photo.
    pub(crate) fn crop_format_adopt(&mut self) {
        let (Some(index), Some(frame)) = (self.current.as_ref().map(|c| c.index), self.crop_frame_ratio()) else { return };
        self.crop_aspect = adopted(self.crop_aspect, frame);
        self.crop_seen = Some((self.entries[index].settings.crop, self.entries[index].settings.crop_angle));
    }

    /// Every frame while the tool is open: a frame that changed without the tool (not by a drag, the format row or the
    /// angle) is adopted by the row.
    pub(crate) fn crop_format_follow(&mut self) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let s = &self.entries[index].settings;
        let now = (s.crop, s.crop_angle);
        if self.crop_seen == Some(now) {
            return;
        }
        if self.crop_drag.is_some() || self.crop_seen.is_none() {
            // a drag keeps the chosen format on purpose (⌥ loosens it for the drag)
            self.crop_seen = Some(now);
            return;
        }
        self.crop_format_adopt();
    }
}

/// What the tool does to the row and the frame of a photo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    /// The ratio the row shows (`None` = free)
    pub aspect: Option<f32>,
    /// The new frame (settings value `crop`), only for a photo that was not cropped
    pub crop: Option<[f32; 4]>,
}

fn same_ratio(a: f32, b: f32) -> bool {
    (a - b).abs() <= 2e-3 * a.max(b)
}

/// The ratio the row shows for a frame of `frame` ratio: the shown ratio stays while it is true, a locked row takes
/// over the real ratio of the frame, a free row stays free.
pub fn adopted(shown: Option<f32>, frame: f32) -> Option<f32> {
    // a frame that is square within the rounding of the settings is square (the orientation switch must not flip)
    let frame = if (frame - 1.0).abs() < 2e-3 { 1.0 } else { frame };
    match shown {
        Some(a) if !same_ratio(a, frame) => Some(frame),
        other => other,
    }
}

/// Row and frame for the photo of `ow` × `oh` with the settings `s` and a frame of ratio `frame`. A photo that is not
/// cropped gets the remembered format; a cropped one keeps its frame and the row shows its real ratio.
pub fn plan(mem: Memory, shown: Option<f32>, s: &Settings, ow: f32, oh: f32, frame: f32) -> Plan {
    let Some(r) = mem.remembered else { return Plan { aspect: None, crop: None } };
    if !uncropped(s) {
        return Plan { aspect: adopted(shown.or(Some(frame)), frame), crop: None };
    }
    if mem.original {
        return Plan { aspect: Some(ow / oh), crop: None };
    }
    let r = for_photo(r, mem.crossed, ow, oh);
    Plan { aspect: Some(r), crop: Some(largest_centred(r, ow, oh)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orientation_keeps_its_relation_to_the_photo() {
        // 3:2 landscape frame on a landscape photo: on a portrait photo portrait, on a landscape photo landscape
        assert_eq!(crossed(1.5, 6000.0, 4000.0), Some(false));
        assert!((for_photo(1.5, false, 4000.0, 6000.0) - 2.0 / 3.0).abs() < 1e-6);
        assert!((for_photo(2.0 / 3.0, false, 6000.0, 4000.0) - 1.5).abs() < 1e-6);
        // 4:5 portrait on a landscape photo (across): across again on the next photo
        assert_eq!(crossed(0.8, 6000.0, 4000.0), Some(true));
        assert!((for_photo(0.8, true, 6000.0, 4000.0) - 0.8).abs() < 1e-6);
        assert!((for_photo(0.8, true, 4000.0, 6000.0) - 1.25).abs() < 1e-6);
        // square format or square photo: no relation
        assert_eq!(crossed(1.0, 6000.0, 4000.0), None);
        assert_eq!(crossed(1.5, 4000.0, 4000.0), None);
        assert_eq!(for_photo(1.0, true, 6000.0, 4000.0), 1.0);
    }

    #[test]
    fn largest_centred_frame_touches_two_edges() {
        assert_eq!(largest_centred(1.0, 6000.0, 4000.0), [0.5, 0.5, 4000.0 / 6000.0, 1.0]);
        let [_, _, w, h] = largest_centred(16.0 / 9.0, 6000.0, 4000.0);
        assert_eq!(w, 1.0);
        assert!((h * 4000.0 - 6000.0 * 9.0 / 16.0).abs() < 0.01);
        // the frame has room along the free axis: moving it works right away
        let mut s = Settings { crop: largest_centred(1.0, 6000.0, 4000.0), ..Settings::default() };
        let f = Frame::from_settings(&s, 6000, 4000, 0);
        let moved = f.slide_to(f.cx + 800.0, f.cy);
        assert!((moved.cx - f.cx - 800.0).abs() < 1e-2 && moved.inside());
        s.crop = moved.to_settings().0;
        assert!(!uncropped(&s));
    }

    /// Frame ratio of settings `crop` on a photo of `ow` × `oh` (what the tool shows as the frame).
    fn ratio_of(crop: [f32; 4], ow: f32, oh: f32) -> f32 {
        crop[2] * ow / (crop[3] * oh)
    }

    fn mem(r: Option<f32>) -> Memory {
        Memory { remembered: r, ..Memory::default() }
    }

    /// Invariant: a locked row and its frame have the same ratio.
    fn consistent(p: &Plan, s: &Settings, ow: f32, oh: f32) -> bool {
        let crop = p.crop.unwrap_or(s.crop);
        p.aspect.is_none_or(|a| same_ratio(a, ratio_of(crop, ow, oh)))
    }

    #[test]
    fn row_and_frame_agree_after_opening() {
        let (ow, oh) = (6000.0, 4000.0);
        let full = Settings::default();
        // (a) not cropped, remembered 3:2: the frame gets 3:2 and the row shows it
        let p = plan(mem(Some(1.5)), Some(1.5), &full, ow, oh, ow / oh);
        assert!(p.aspect.is_some_and(|a| same_ratio(a, 1.5)) && p.crop.is_some() && consistent(&p, &full, ow, oh));
        // (b) cropped 4:3: the frame stays, the row shows 4:3, the remembered format is untouched
        let cropped = Settings { crop: [0.5, 0.5, 0.8, 1.0], ..Settings::default() };
        let frame = ratio_of(cropped.crop, ow, oh);
        let m = mem(Some(1.5));
        let p = plan(m, Some(1.5), &cropped, ow, oh, frame);
        assert_eq!(p.crop, None);
        assert!(p.aspect.is_some_and(|a| same_ratio(a, frame)) && !same_ratio(frame, 1.5) && consistent(&p, &cropped, ow, oh));
        assert_eq!(m.remembered, Some(1.5));
        // (c) the next photo that is not cropped gets 3:2 again
        let p = plan(m, p.aspect, &full, ow, oh, ow / oh);
        assert!(p.aspect.is_some_and(|a| same_ratio(a, 1.5)) && p.crop.is_some());
        // (d) a portrait photo gets 2:3
        let p = plan(m, Some(1.5), &full, 4000.0, 6000.0, 4000.0 / 6000.0);
        assert!(p.aspect.is_some_and(|a| same_ratio(a, 2.0 / 3.0)) && consistent(&p, &full, 4000.0, 6000.0));
        // original: the ratio of each photo, nothing is cropped
        let o = Memory { original: true, ..mem(Some(1.5)) };
        let p = plan(o, Some(1.5), &full, 4000.0, 6000.0, 4000.0 / 6000.0);
        assert_eq!((p.crop, p.aspect), (None, Some(4000.0 / 6000.0)));
        // free: nothing to show or apply
        assert_eq!(plan(mem(None), None, &cropped, ow, oh, frame), Plan { aspect: None, crop: None });
    }

    #[test]
    fn a_frame_changed_from_outside_is_adopted() {
        // (e) Cancel / ⌘Z brought back a 4:3 frame while the row said 3:2
        assert!(adopted(Some(1.5), 4.0 / 3.0).is_some_and(|a| same_ratio(a, 4.0 / 3.0)));
        // a true ratio stays exactly as it is; free stays free
        assert_eq!(adopted(Some(1.5), 1.5004), Some(1.5));
        assert_eq!(adopted(None, 4.0 / 3.0), None);
        assert_eq!(adopted(Some(16.0 / 9.0), 0.9996), Some(1.0));
    }

    #[test]
    fn only_untouched_photos_count_as_uncropped() {
        let mut s = Settings::default();
        assert!(uncropped(&s));
        s.crop_angle = 1.0;
        assert!(!uncropped(&s));
        let s = Settings { perspective_v: 0.2, ..Settings::default() };
        assert!(!uncropped(&s));
        let s = Settings { crop: [0.4, 0.5, 0.8, 1.0], ..Settings::default() };
        assert!(!uncropped(&s));
    }
}
