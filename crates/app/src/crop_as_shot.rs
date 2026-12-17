//! "As shot" in the format menu of the crop tool: the framing the camera chose for a Sigma X3F (21:9, 4:3 …). The
//! sensor image is always whole; the chosen format only lives in the embedded JPEG (`develop::as_shot`). The menu offers
//! it so that it can be restored at any time after trying other formats. The photo's metadata is read once in the
//! background (a file on a NAS must not stop the panel).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use eframe::egui;

use develop::geometry::{self, Frame};

use crate::App;

/// The framing of the photo shown last: its path and the result of the background read.
#[derive(Default)]
pub struct Cache {
    entry: Option<(PathBuf, Arc<OnceLock<Option<[f32; 4]>>>)>,
}

impl Cache {
    /// The framing of `path` as `[x, y, w, h]` (normalised, upright image) once it has been read; starts the read the
    /// first time and asks for a frame when it is done.
    pub fn crop(&mut self, ctx: &egui::Context, path: &Path) -> Option<[f32; 4]> {
        if self.entry.as_ref().is_none_or(|(p, _)| p != path) {
            let cell = Arc::new(OnceLock::new());
            self.entry = Some((path.to_path_buf(), cell.clone()));
            let (path, ctx) = (path.to_path_buf(), ctx.clone());
            crate::ui_threads::spawn(engine::threads::Lane::Back, move || {
                let _ = cell.set(develop::as_shot::as_shot_crop(&path));
                ctx.request_repaint();
            });
        }
        self.entry.as_ref().and_then(|(_, c)| c.get().copied().flatten())
    }

    /// The framing once it has been read, without starting a read.
    pub fn get(&self, path: &Path) -> Option<[f32; 4]> {
        self.entry.as_ref().filter(|(p, _)| p == path).and_then(|(_, c)| c.get().copied().flatten())
    }

    /// Ratio (width / height, in pixels) of the framing of `path` for a photo of `(ow, oh)` pixels (upright).
    pub fn ratio(&mut self, ctx: &egui::Context, path: &Path, (ow, oh): (f32, f32)) -> Option<f32> {
        self.crop(ctx, path).map(|[_, _, w, h]| (w * ow) / (h * oh).max(1.0))
    }
}

impl App {
    /// Chosen "As shot": set the frame to the camera's framing exactly (centred, as the camera does) and keep its
    /// ratio as the active one. An ordinary develop step (⌘Z), like every other format.
    pub(crate) fn set_crop_as_shot(&mut self) {
        let Some(c) = &self.current else { return };
        let (i, [fw, fh]) = (c.index, c.loaded.full_size);
        let cam = c.loaded.cal.orientation;
        let Some(rect) = self.crop_as_shot.get(&self.entries[i].path) else { return };
        self.entries[i].settings.crop = develop::as_shot::to_crop_setting(rect);
        // with a straightening angle the frame must still fit into the image
        let f = Frame::from_settings(&self.entries[i].settings, fw, fh, cam);
        let f = crate::crop_bounds::constrain(f, crate::crop_bounds::bounds(&f, self.guides_ui.whole, false));
        let (crop, angle) = f.to_settings();
        self.entries[i].settings.crop = crop;
        self.entries[i].settings.crop_angle = angle;
        let (ow, oh) = Frame::full(fw, fh, geometry::quarters(&self.entries[i].settings, cam)).oriented();
        self.crop_aspect = Some((rect[2] * ow) / (rect[3] * oh).max(1.0));
        self.crop_memory.original = false;
        self.crop_format_note();
    }
}
