//! Which end of a focus series is the near one: from the distances the camera wrote into the first and the last frame.
//! Without them (or when they hardly differ) nothing is said; how the picture grows or shrinks is no proof, that depends
//! on the lens.

use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

type Found = Arc<Mutex<Option<bool>>>;

/// The answer for the series shown, read once in the background.
#[derive(Default)]
pub(crate) struct Ends {
    of: Option<[PathBuf; 2]>,
    found: Found,
}

impl Ends {
    pub fn step(&mut self, ctx: &egui::Context, sources: &[PathBuf]) {
        let (Some(first), Some(last)) = (sources.first(), sources.last()) else { return };
        if self.of.as_ref().is_some_and(|o| o[0] == *first && o[1] == *last) {
            return;
        }
        let of = [first.clone(), last.clone()];
        // (an answer for the series before goes to a place nobody reads any more)
        *self = Ends { of: Some(of.clone()), found: Found::default() };
        let (found, ctx) = (self.found.clone(), ctx.clone());
        sysdirs::thread::spawn(move || {
            let near = focus::near_first(raw::lens::focus_distance(&of[0]), raw::lens::focus_distance(&of[1]));
            *found.lock().unwrap_or_else(|e| e.into_inner()) = near;
            ctx.request_repaint();
        });
    }

    /// Is the first frame the near one? `None`: not known.
    pub fn near_first(&self) -> Option<bool> {
        *self.found.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Which way the stack is taken: as the user said (`far_first` of its settings), else as the files tell; without
    /// either from near to far, as the merge does.
    pub fn taken(&self, far_first: Option<bool>) -> Taken {
        let told = far_first.map(|f| !f).or(self.near_first());
        Taken { near_first: told.unwrap_or(true), known: told.is_some() }
    }

    /// The setting with near and far exchanged. What the files say anyway is not stored.
    pub fn swapped(&self, far_first: Option<bool>) -> Option<bool> {
        let far = self.taken(far_first).near_first;
        (far == self.near_first().unwrap_or(true)).then_some(far)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Taken {
    pub near_first: bool,
    /// said by the files or the user, not only assumed
    pub known: bool,
}

impl Taken {
    /// Names of the first and the last end.
    pub fn names(self) -> [&'static str; 2] {
        let (near, far) = (crate::tr("nah"), crate::tr("fern"));
        if self.near_first { [near, far] } else { [far, near] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ends(v: Option<bool>) -> Ends {
        Ends { of: None, found: Arc::new(Mutex::new(v)) }
    }

    #[test]
    fn the_names_follow_the_answer() {
        let (near, far) = (crate::tr("nah"), crate::tr("fern"));
        assert_eq!(ends(Some(true)).taken(None).names(), [near, far]);
        assert_eq!(ends(Some(false)).taken(None).names(), [far, near]);
        assert_eq!(ends(Some(false)).taken(Some(false)).names(), [near, far], "the user knows better");
        assert_eq!(ends(None).taken(None), Taken { near_first: true, known: false });
    }

    /// Exchanged twice the setting is what it was before, so the result of before is found again.
    #[test]
    fn near_and_far_change_places_and_back() {
        for told in [None, Some(true), Some(false)] {
            let e = ends(told);
            let once = e.swapped(None);
            assert_eq!(once, Some(told.unwrap_or(true)), "{told:?}");
            assert_ne!(e.taken(once).near_first, e.taken(None).near_first);
            assert_eq!(e.swapped(once), None, "{told:?}");
        }
    }
}
