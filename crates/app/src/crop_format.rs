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
    /// Remember how the active ratio lies on the open photo (after the format was chosen or flipped).
    pub(crate) fn crop_format_note(&mut self) {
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

    /// The Crop tool opens on the current photo (or another photo is shown while it is open): apply the remembered
    /// format. "Original" takes over the ratio of this photo; a fixed ratio sets the largest centred frame on a photo
    /// that is not cropped yet. Called after the state for Esc was taken.
    pub(crate) fn crop_format_apply(&mut self) {
        let Some(r) = self.crop_aspect else { return };
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let Some((ow, oh)) = self.crop_photo_size() else { return };
        if self.crop_memory.original {
            self.crop_aspect = Some(ow / oh);
            return;
        }
        let r = for_photo(r, self.crop_memory.crossed, ow, oh);
        self.crop_aspect = Some(r);
        let s = &mut self.entries[index].settings;
        if uncropped(s) {
            s.crop = largest_centred(r, ow, oh);
        }
    }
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
