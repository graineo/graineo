//! What is near and far in the result of a focus stack as a depth network sees it (module "Tiefe"), for the room of the
//! merge area: asked for once per result beside the window, when the module is there. Without it, or when it fails, the
//! room shows the measured depth alone. What becomes of it: `merge_space_form.rs`.

use engine::shown_pixels::ShownPixels;
use std::sync::{Arc, Mutex};
use sysdirs::clock::Instant;

/// Longest edge of the picture handed to the network (it computes at about half of that).
const EDGE: usize = 1024;

/// Nearness (larger is nearer, no unit) of the picture as it is shown.
pub(crate) struct Nearness {
    pub w: usize,
    pub h: usize,
    pub near: Vec<f32>,
}

/// The result and the part of it that is shown: another light on it changes nothing about its depth.
type Of = (String, Vec<usize>, develop::geometry::Frame);

enum State {
    Looking(Arc<Mutex<Option<Option<Nearness>>>>),
    Here(Option<Arc<Nearness>>),
}

#[derive(Default)]
pub(crate) struct Form(Option<(Of, State)>);

impl Form {
    /// The nearness of this result, if it is known by now.
    pub fn get(&mut self, key: &str, used: &[usize], shown: &ShownPixels) -> Option<Arc<Nearness>> {
        let (of, state) = self.0.as_mut()?;
        if let State::Looking(place) = state {
            let answer = place.lock().unwrap_or_else(|e| e.into_inner()).take()?;
            *state = State::Here(answer.map(Arc::new));
        }
        match state {
            State::Here(form) if of.0 == key && of.1 == used && of.2 == shown.frame => form.clone(),
            _ => None,
        }
    }

    /// The view is opened: what could not be told before may be by now (the module was loaded meanwhile).
    pub fn opened(&mut self) {
        self.0.take_if(|(_, state)| matches!(state, State::Here(None)));
    }

    /// Ask the network about this result, once and one at a time.
    pub fn look(&mut self, ctx: &eframe::egui::Context, key: &str, used: &[usize], shown: &ShownPixels) {
        if self.0.as_ref().is_some_and(|(of, state)| matches!(state, State::Looking(_)) || of.0 == key && of.1 == used && of.2 == shown.frame) {
            return;
        }
        let of = (key.to_string(), used.to_vec(), shown.frame);
        let place = Arc::new(Mutex::new(None));
        self.0 = Some((of, State::Looking(place.clone())));
        let (ctx, shown) = (ctx.clone(), shown.clone());
        sysdirs::thread::spawn(move || {
            pools::platform::set_priority(pools::platform::Priority::UserInitiated);
            let module = &library::module::DEPTH;
            let found = library::module::usable(module).then(|| crate::subject_ui::guarded("depth of a stack", || estimate(&library::module::folder(module), &shown)));
            if let Some(Err(e)) = &found {
                engine::log(&format!("merge space: no form of the picture: {e}"));
            }
            *place.lock().unwrap_or_else(|e| e.into_inner()) = Some(found.and_then(Result::ok));
            ctx.request_repaint();
        });
    }
}

fn estimate(folder: &std::path::Path, shown: &ShownPixels) -> Result<Nearness, String> {
    let t = Instant::now();
    let k = (EDGE as f32 / shown.width.max(shown.height).max(1) as f32).min(1.0);
    let [w, h] = [shown.width, shown.height].map(|v| ((v as f32 * k).round() as usize).max(1));
    let pixels = crate::merge_space_sheets::resized(shown, w, h).into_flattened();
    let image = image::RgbImage::from_raw(w as u32, h as u32, pixels).ok_or("picture size")?;
    let e = segment::depth::estimate_steps(folder, &image, segment::depth::SHORT_SIDE, &mut |_| true)?;
    engine::log(&format!("merge space: form of the picture in {} ms", t.elapsed().as_millis()));
    Ok(Nearness { w: e.width as usize, h: e.height as usize, near: e.disparity })
}
