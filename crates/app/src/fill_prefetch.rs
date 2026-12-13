//! Fill Light map of the current photo computed ahead in the background: each frame the app tells this which preview
//! the current photo is rendered from; once that preview has settled (no exact base on its way) the engine is asked
//! once to compute its map (`Job::FillAhead`, [`engine::fill_ahead`]: waits while the user works, lowest priority,
//! dropped when the preview is gone or another one was asked for). The slider never waits for it.

use develop::{Settings, View};

/// The preview asked for last: (photo, stand of its previews, whether the render starts from Sigma's exact base).
#[derive(Default)]
pub struct FillPrefetch {
    asked: Option<(engine::DocId, u64, bool)>,
}

impl FillPrefetch {
    /// Per frame: the job for the preview a render of `settings` starts from, once per preview; `base_pending`: an
    /// exact Sigma base for the current photo is on its way (the preview on screen is about to be replaced, its map
    /// would be wasted work).
    pub fn update(&mut self, loaded: &engine::docs::Loaded, settings: &Settings, base_pending: bool) -> Option<engine::jobs::Job> {
        if base_pending || loaded.facts.is_some() || settings.view != View::Developed {
            return None;
        }
        let key = (loaded.doc(), loaded.previews.stand, develop::Session::uses_spp(settings) && loaded.previews.has_spp());
        if self.asked == Some(key) {
            return None;
        }
        self.asked = Some(key);
        Some(engine::jobs::Job::FillAhead { id: loaded.doc(), settings: settings.clone() })
    }
}
