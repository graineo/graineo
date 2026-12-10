//! The rest of a zoomed photo on a weak computer on mains power (`detail_plan::whole_after_crop`, decision of the
//! owner 10.12.2026): the one owner of its state – when the user last gave input, the stop flag of the job computing
//! the rest, and the photo whose Sigma base is computed quietly for it.
//!
//! Input is everything that changes what the photo needs: keys, clicks, scrolling, zoom, pan, sliders (pointer motion
//! alone is no input). Any input stops the rest at once: the whole image before its next stage
//! (`jobs::EditStamp::rest`), Sigma's base inside its computation (the cancel flag of `Job::Spp`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Default)]
pub struct WeakRest {
    /// time of the last input (app clock, s)
    last_input: f64,
    /// stop flag of the jobs computing the rest now (the whole image and / or Sigma's base)
    stop: Option<Arc<AtomicBool>>,
    /// photo (index) whose Sigma base is computed for the rest: its arrival is installed quietly
    base_for: Option<usize>,
}

impl WeakRest {
    /// Note the input of this frame (`changed_at`: the latest zoom, pan or settings change): stops the rest.
    pub fn observe(&mut self, input_now: bool, changed_at: f64, now: f64) {
        let at = if input_now { now } else { changed_at };
        if at > self.last_input {
            self.last_input = at;
            if let Some(stop) = self.stop.take() {
                stop.store(true, Ordering::SeqCst);
                crate::log("weak rest: stopped by input");
            }
        }
    }

    /// Seconds without input.
    pub fn idle(&self, now: f64) -> f64 {
        now - self.last_input
    }

    /// The stop flag for a job of the rest starting now.
    pub fn start(&mut self) -> Arc<AtomicBool> {
        self.stop.get_or_insert_with(|| Arc::new(AtomicBool::new(false))).clone()
    }

    /// Sigma's base of photo `index` is computed for the rest (`Job::Spp` ahead, with the flag of [`Self::start`]).
    pub fn base_started(&mut self, index: usize) {
        self.base_for = Some(index);
    }

    /// A base for the rest is on its way.
    pub fn base_pending(&self) -> bool {
        self.base_for.is_some()
    }

    /// A base computed ahead arrived or failed for `index`: was it the rest's? (Then it is installed without clearing
    /// the crops shown and without the refinement indicator.)
    pub fn take_base(&mut self, index: usize) -> bool {
        if self.base_for == Some(index) {
            self.base_for = None;
            return true;
        }
        false
    }

    /// The photo changed: the rest of the old one stops.
    pub fn photo_changed(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
        self.base_for = None;
    }
}

/// Was there input in this frame (keys, clicks, scrolling, zoom gestures; pointer motion and focus alone are none)?
pub fn input_now(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.pointer.any_down()
            || i.events.iter().any(|e| !matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_) | egui::Event::WindowFocused(_) | egui::Event::PointerGone))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_stops_the_rest_and_restarts_the_idle_time() {
        let mut r = WeakRest::default();
        r.observe(false, 0.0, 10.0);
        assert_eq!(r.idle(10.0), 10.0);
        let stop = r.start();
        // the same flag for the base and the whole image of one rest
        assert!(Arc::ptr_eq(&stop, &r.start()));
        // no input: keeps running
        r.observe(false, 0.0, 11.0);
        assert!(!stop.load(Ordering::SeqCst));
        // a zoom / pan / slider change counts as input
        r.observe(false, 11.5, 12.0);
        assert!(stop.load(Ordering::SeqCst));
        assert_eq!(r.idle(12.0), 0.5);
        // a new rest gets a new flag
        let again = r.start();
        assert!(!again.load(Ordering::SeqCst));
        r.observe(true, 0.0, 13.0);
        assert!(again.load(Ordering::SeqCst));
        assert_eq!(r.idle(13.0), 0.0);
    }

    #[test]
    fn the_base_of_the_rest_is_recognised_once() {
        let mut r = WeakRest::default();
        r.base_started(4);
        assert!(r.base_pending());
        assert!(!r.take_base(3));
        assert!(r.take_base(4));
        assert!(!r.take_base(4));
        r.base_started(5);
        r.photo_changed();
        assert!(!r.base_pending());
    }
}
