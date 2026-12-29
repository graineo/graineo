//! Which pictures can stand in for the photo looked at until it is developed, best first, and how they are drawn.
//! What of them is on screen, and for how long, is decided in `photo_screen.rs` alone.

use eframe::egui::{self, Color32, TextureHandle};

use crate::photo_screen::{same_shape, Key, StandIn, Worth};
use crate::recent_views::Picture;
use crate::{browse, developed_cache, photo_display, Frame};

/// A picture of a photo as it can be drawn.
#[derive(Clone)]
pub enum View {
    /// a stored preview, already cropped: fills the photo's rectangle. Quarter turns clockwise it does not carry yet
    /// (turned in the grid a moment ago, the grid draws them the same way)
    Cropped(TextureHandle, u8),
    /// a picture of the whole source image: drawn through the photo's frame
    Whole(Picture, Frame),
}

impl View {
    /// Size of the photo as drawn (only its shape counts).
    pub fn size(&self) -> egui::Vec2 {
        match self {
            View::Cropped(t, quarters) => crate::library_turn::turned_size(t.size_vec2(), *quarters),
            View::Whole(_, f) => egui::vec2(f.w, f.h),
        }
    }

    pub fn fits(&self, rect: egui::Rect) -> bool {
        same_shape(self.size().into(), rect.size().into())
    }

    /// Is it about as sharp as an image of the photo that is `width` pixels wide (a preview of 2048 pixels against 2400
    /// is not worth another change on screen, one of 1280 is)? A picture of the whole source is a finished one of a
    /// moment ago.
    pub fn as_sharp_as(&self, width: f32) -> bool {
        match self {
            View::Cropped(..) => self.size().x >= width * 0.8,
            View::Whole(..) => true,
        }
    }

    pub fn id(&self, hdr: bool) -> egui::TextureId {
        match self {
            View::Cropped(t, _) => t.id(),
            View::Whole(p, _) => p.id(photo_display::wide_active(), hdr),
        }
    }

    pub fn paint(&self, painter: &egui::Painter, rect: egui::Rect, tint: Color32, hdr: bool) {
        match self {
            View::Cropped(t, quarters) => crate::library_turn::paint_image(painter, photo_minify::averaged(t.id()), rect, *quarters, tint),
            View::Whole(p, f) => crate::paint_src_quad(painter, photo_minify::averaged(self.id(hdr)), [0.0, 0.0, p.full_size[0] as f32, p.full_size[1] as f32], f, rect, tint),
        }
    }
}

/// Where the view of a photo lies when it is fitted into `avail`.
pub fn fitted(size: egui::Vec2, avail: egui::Rect) -> egui::Rect {
    egui::Rect::from_center_size(avail.center(), size * (avail.width() / size.x).min(avail.height() / size.y))
}

impl crate::App {
    pub(crate) fn screen_key(&self, index: usize) -> Option<Key> {
        self.entries.get(index).map(|e| (e.path.clone(), e.copy.clone()))
    }

    /// The finished picture of the photo in exactly these settings, looked at a moment ago (`recent_views.rs`).
    fn recent_stand_in(&self, i: usize, expected: u64) -> Option<StandIn<View>> {
        if self.crop_mode.is_some() || self.show_camera_jpeg || self.darkroom_active() {
            return None;
        }
        let e = self.entries.get(i)?;
        let v = self.recent_views.find(&e.path, e.copy.as_deref(), &e.settings)?;
        let frame = Frame::from_settings(&e.settings, v.full_size[0], v.full_size[1], v.orientation);
        Some(StandIn { picture: View::Whole(v.clone(), frame), kind: "recent", worth: Worth::Exact, stands_for: expected })
    }

    /// A stored picture that shows exactly the settings in force: the finished one of a moment ago, else the large
    /// preview (offline copy) when its fingerprint matches. Virtual copies share the file preview with the original.
    pub(crate) fn exact_stand_in(&mut self, i: usize) -> Option<StandIn<View>> {
        let e = self.entries.get(i)?;
        let (path, copy, image, stored, settings) = (e.path.clone(), e.copy.clone(), e.image, e.stored, e.settings.clone());
        let expected = self.browse.expected(i, &settings, stored, &path, copy.as_deref());
        if let Some(s) = self.recent_stand_in(i, expected) {
            return Some(s);
        }
        if copy.is_some() || browse::large(&path, library::preview::large()) != Some(expected) {
            return None;
        }
        let t = self.lib.large_preview(image).filter(|(_, large)| *large)?.0;
        Some(StandIn { picture: View::Cropped(t, 0), kind: "large (current)", worth: Worth::Exact, stands_for: expected })
    }

    /// The best stand-in there is for photo `i` in this frame. `settled`: nothing will follow (cannot be developed, not
    /// reachable, its render failed), so the camera's picture is the photo's picture.
    ///
    /// The same search whether the file is still being read or already open: what counts is the photo, not the step.
    pub(crate) fn find_stand_in(&mut self, ctx: &egui::Context, i: usize, settled: bool) -> Option<StandIn<View>> {
        if let Some(s) = self.exact_stand_in(i) {
            return Some(s);
        }
        let e = self.entries.get(i)?;
        let (path, copy, image, stored, settings, thumb) = (e.path.clone(), e.copy.clone(), e.image, e.stored, e.settings.clone(), e.thumb.clone());
        let expected = self.browse.expected(i, &settings, stored, &path, copy.as_deref());
        let quarters = self.lib.turned.quarters(image);
        let cropped = |t: TextureHandle, kind, worth| Some(StandIn { picture: View::Cropped(t, if worth == Worth::Current { 0 } else { quarters }), kind, worth, stands_for: expected });
        // nothing newer will come: the sharpest one, also when its edit is older
        if settled && copy.is_none() {
            if let Some((t, true)) = self.lib.large_preview(image) {
                return cropped(t, "large", Worth::Stored);
            }
        }
        // the view developed last, also when an edit made elsewhere is missing in it: the grid shows the same file
        let owner = browse::owner(&path, copy.as_deref());
        let fresh = browse::developed(image, owner) == Some(expected);
        if let Some(t) = self.developed_view(ctx, image, owner) {
            return cropped(t, "developed", if fresh { Worth::Current } else { Worth::Developed });
        }
        // the entry's tile only ever comes from a render of the photo, never from the camera
        if let Some(t) = thumb {
            return cropped(t, "thumbnail", Worth::Stored);
        }
        // whatever the grid has to show, also when it does not know the edit yet: a picture of this photo is better than none
        let small = if settled { self.lib.large_view(image) } else { self.lib.small_view(image) };
        if let Some(t) = small.or_else(|| self.lib.small_from_store(ctx, image)) {
            let developed = self.lib.developed_level(image, library::preview::small());
            let t = self.lib.small_in_full(ctx, image, t);
            return cropped(t, "small", if developed { Worth::Stored } else { Worth::Camera });
        }
        self.embedded_stand_in(i, expected)
    }

    /// The fast preview is withheld (`preview_hold.rs`) and nothing else can stand in (opened from a folder, no stored
    /// preview): the camera's embedded picture, asked for once and drawn like the photo (orientation, crop).
    fn embedded_stand_in(&mut self, i: usize, expected: u64) -> Option<StandIn<View>> {
        let c = self.current.as_ref().filter(|c| self.loading.is_none() && c.index == i)?;
        let settings = &self.entries.get(i)?.settings;
        if !self.holds_fast_preview(c, settings) {
            return None;
        }
        if let Some(t) = &c.camera_jpeg {
            let [w, h] = c.loaded.full_size;
            let orientation = c.loaded.cal.orientation;
            let picture = Picture { texture: t.clone(), wide: None, full_size: [w, h], orientation };
            return Some(StandIn { picture: View::Whole(picture, Frame::from_settings(settings, w, h, orientation)), kind: "embedded", worth: Worth::Camera, stands_for: expected });
        }
        if self.embedded_asked != Some(i) {
            self.embedded_asked = Some(i);
            self.worker.send(engine::jobs::Job::CameraJpeg { index: i, path: self.entries[i].path.clone(), pair_raw: None });
        }
        None
    }

    /// Open the photo on screen again from its file (another size, or the file changed): its picture stays until it is
    /// rendered anew (no thumbnail in between, never the rough fast preview, see `preview_hold.rs`).
    pub(crate) fn open_again(&mut self, index: usize) {
        let (Some(c), Some(e)) = (self.current.as_ref().filter(|c| c.index == index), self.entries.get(index)) else { return };
        let [w, h] = c.loaded.full_size;
        let orientation = c.loaded.cal.orientation;
        let kept = c.texture.clone().map(|texture| {
            let picture = Picture { texture, wide: None, full_size: [w, h], orientation };
            let view = View::Whole(picture, Frame::from_settings(&e.settings, w, h, orientation));
            StandIn { picture: view, kind: "kept", worth: Worth::Kept, stands_for: 0 }
        });
        let key = (e.path.clone(), e.copy.clone());
        self.save_current();
        self.cache.retain(|(i, _)| *i != index);
        // the old session is dropped; jobs still holding it find it gone or are discarded by size
        self.current = None;
        self.select(index, true);
        if let Some(kept) = kept {
            self.screen.reopen(key, kept);
        }
    }

    /// The view graineo last developed of the image, read once per photo and stored state (an edit or a turn in the grid
    /// stores a new one).
    pub(crate) fn developed_view(&mut self, ctx: &egui::Context, image: i64, owner: u64) -> Option<TextureHandle> {
        let state = browse::developed(image, owner)?;
        if let Some((b, o, fp, t)) = &self.developed_tex {
            if *b == image && *o == owner && *fp == state {
                return Some(t.clone());
            }
        }
        let view = developed_cache::load(image, owner)?;
        let t = ctx.load_texture(format!("developed-{image}"), view, egui::TextureOptions::LINEAR);
        self.developed_tex = Some((image, owner, state, t.clone()));
        Some(t)
    }
}
