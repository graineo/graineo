//! The view stage at half resolution of a large JPEG (weak computers zoomed out below 50 %, the planner's
//! `detail_plan::Request::Half`): between the preview and the full resolution, as an image viewer decodes it – the
//! smallest stage that fills the view without enlarging. Decoded by DCT scaling from the file read once on opening
//! ([`RawDoc::open_preview_for`]), developed like the preview (a stage of another size, [`RawDoc::render_stage`]).
//! A view stage only: crops at 100 % and every export stay at full resolution.

use std::sync::{Arc, Mutex};

use develop::Settings;

use super::{DetailKey, RawDoc, Rgb16, Stage};

/// The DCT scale of the stage.
pub const HALF: usize = 2;

/// Base and detail stage of the half resolution (the last detail state only).
#[derive(Default)]
pub(crate) struct HalfStage(Mutex<(Option<Arc<Stage>>, Option<(DetailKey, Arc<Stage>)>)>);

impl HalfStage {
    pub(crate) fn clear(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = (None, None);
    }
}

impl RawDoc {
    /// Can this photo show a stage at half resolution: a finished JPEG opened at a reduced size (its file held), whose
    /// size divides by two?
    pub fn half_possible(&self) -> bool {
        self.finished && self.apple.is_none() && self.merged.is_none() && self.encoded.is_some() && self.full_size[0] % HALF == 0 && self.full_size[1] % HALF == 0
    }

    /// The photo at half resolution with these settings, in sensor orientation like the preview (`full_size / 2`).
    pub fn render_half(&self, s: &Settings) -> Result<Rgb16, String> {
        crate::film_profiles::check(s)?;
        let st = self.half_stage(s)?;
        if let Some(img) = self.render_stage_gpu(&st, s) {
            return Ok(img);
        }
        Ok(self.render_stage(&st, s))
    }

    fn half_stage(&self, s: &Settings) -> Result<Arc<Stage>, String> {
        let key = self.detail_key(s);
        let base = {
            let held = self.half.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, st)) = held.1.as_ref().filter(|(k, _)| *k == key) {
                return Ok(st.clone());
            }
            held.0.clone()
        };
        let base = match base {
            Some(b) => b,
            None => {
                let bytes = self.encoded.as_deref().ok_or("half resolution: file not held")?;
                let r = crate::host::get().image_linear_scaled_from(bytes, HALF).ok_or("half resolution: not decodable at 1/2")?;
                // the noise profile follows from the image's model when a noise reduction is set (`stage_profile`)
                let st = Arc::new(Stage::new(r.px, r.size[0], r.size[1], None));
                self.half.0.lock().unwrap_or_else(|e| e.into_inner()).0 = Some(st.clone());
                st
            }
        };
        let st = Arc::new(self.detail(&base, key, false));
        self.half.0.lock().unwrap_or_else(|e| e.into_inner()).1 = Some((key, st.clone()));
        Ok(st)
    }
}
