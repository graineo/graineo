//! What is on screen for the photo looked at: the only place that decides it.
//!
//! One rule: what is on screen is only replaced by something better, in the order of [`Worth`], then the photo itself,
//! then its sharp image. A search that finds nothing never empties the screen; between "chosen", "opened" and "rendered"
//! the stand-in stays, and when the photo takes over, the stand-in fades out over it.
//!
//! This module knows no textures and no settings (`T` is the picture), so the whole order is tested frame by frame
//! below. Which pictures exist for a photo is gathered in `photo_stand_in.rs`.

use std::path::PathBuf;

/// Length of a transition in seconds.
pub const SECONDS: f64 = 0.28;
/// The sharp image of a view has this long after the photo was developed; then the interactive image is shown.
pub const SHARP_WITHIN: f64 = 3.0;

/// A photo: its file and virtual copy (never an index, lists are rebuilt).
pub type Key = (PathBuf, Option<String>);

/// How good a stand-in is, worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Worth {
    /// the camera's own picture
    Camera,
    /// a stored preview
    Stored,
    /// the view developed last
    Developed,
    /// the view developed last, made with the settings in force
    Current,
    /// the finished picture of a photo that is opened again
    Kept,
    /// shows exactly the settings in force: good enough to cover the photo until it is developed as far
    Exact,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StandIn<T> {
    pub picture: T,
    /// name in the log
    pub kind: &'static str,
    pub worth: Worth,
    /// fingerprint of the settings it stands for
    pub stands_for: u64,
}

enum State<T> {
    Nothing,
    StandIn(StandIn<T>),
    /// the photo itself; the stand-in it replaced and since when
    Photo(Option<(T, f64)>),
}

/// What to draw while the photo has no picture of its own.
#[derive(Debug, PartialEq)]
pub enum Waiting<'a, T> {
    StandIn(&'a StandIn<T>),
    /// no picture of this photo anywhere yet; never another photo's
    Nothing,
}

/// What to draw when the photo has one.
#[derive(Debug, PartialEq)]
pub enum Drawn<T> {
    /// the stand-in, the photo is not as far yet
    StandIn(StandIn<T>),
    /// the photo, above it what is left of the stand-in (1 … 0)
    Photo(Option<(T, f32)>),
}

/// State of the photo in this frame.
pub struct Now {
    pub time: f64,
    /// developed as far as it gets while fitted (exact base, preserved gamut)
    pub complete: bool,
    /// plain fitted view: no zoom, no tool, no comparison
    pub plain: bool,
    /// the sharp image of this view is on its way (fitted or zoomed, no tool, no comparison): a stand-in of these
    /// settings stays until it is there if the photo's interactive image is no sharper; a sharper one is shown at once
    pub sharp_follows: bool,
    /// the photo's picture lacks the neural denoising its settings ask for, and that is on its way: a stand-in made
    /// with these settings has it and stays
    pub denoising: bool,
    /// fingerprint of the settings in force
    pub expected: u64,
}

pub struct Screen<T> {
    key: Option<Key>,
    state: State<T>,
}

impl<T> Default for Screen<T> {
    fn default() -> Self {
        Screen { key: None, state: State::Nothing }
    }
}

impl<T: Clone> Screen<T> {
    fn turn_to(&mut self, key: &Key) {
        if self.key.as_ref() != Some(key) {
            self.key = Some(key.clone());
            self.state = State::Nothing;
        }
    }

    /// Another photo was chosen: from this moment on nothing of the one left is on screen.
    pub fn leave(&mut self) {
        self.key = None;
        self.state = State::Nothing;
    }

    #[cfg(test)]
    pub fn shows(&self) -> &'static str {
        match &self.state {
            State::StandIn(_) => "stand-in",
            State::Photo(_) => "photo",
            State::Nothing => "black",
        }
    }

    /// The photo on screen is opened again: this picture of it stays meanwhile.
    pub fn reopen(&mut self, key: Key, kept: StandIn<T>) {
        self.key = Some(key);
        self.state = State::StandIn(kept);
    }

    /// The photo has no picture of its own yet. `offer`: the best stand-in found in this frame. `settled`: nothing will
    /// follow (cannot be developed, not reachable): the offer is the photo's picture and always counts.
    pub fn wait(&mut self, key: &Key, offer: Option<StandIn<T>>, settled: bool) -> Waiting<'_, T> {
        self.turn_to(key);
        if let Some(o) = offer {
            let better = match &self.state {
                State::StandIn(s) => settled || o.worth >= s.worth,
                _ => true,
            };
            if better {
                self.state = State::StandIn(o);
            }
        }
        match &self.state {
            State::StandIn(s) => Waiting::StandIn(s),
            _ => Waiting::Nothing,
        }
    }

    /// The photo has a picture of its own. `offer`: an exact stand-in found although the photo is already there (only
    /// asked for while it is not `complete`). `fits`: does a stand-in have the shape of the photo? `as_sharp`: is it at
    /// least as sharp as the photo's interactive image?
    pub fn photo(&mut self, key: &Key, now: &Now, offer: Option<StandIn<T>>, fits: impl Fn(&T) -> bool, as_sharp: impl Fn(&T) -> bool) -> Drawn<T> {
        self.turn_to(key);
        let covers = |s: &StandIn<T>| {
            let until_developed = s.worth == Worth::Exact && now.plain && !now.complete;
            let until_sharp = s.worth >= Worth::Current && now.sharp_follows && as_sharp(&s.picture);
            let until_denoised = s.worth >= Worth::Current && now.plain && now.denoising;
            (until_developed || until_sharp || until_denoised) && s.stands_for == now.expected && fits(&s.picture)
        };
        if let Some(o) = offer.filter(|o| covers(o)) {
            self.state = State::StandIn(o);
        }
        if let State::StandIn(s) = &self.state {
            if covers(s) {
                return Drawn::StandIn(s.clone());
            }
            self.state = State::Photo(Some((s.picture.clone(), now.time)));
        }
        if let State::Photo(Some((t, since))) = &self.state {
            let left = 1.0 - risen(now.time - since);
            if (now.plain || now.sharp_follows) && left > 0.0 && fits(t) {
                return Drawn::Photo(Some((t.clone(), left)));
            }
        }
        self.state = State::Photo(None);
        Drawn::Photo(None)
    }
}

/// Share of the new picture `t` seconds after it appeared: gentle at both ends.
pub fn risen(t: f64) -> f32 {
    let x = (t / SECONDS).clamp(0.0, 1.0) as f32;
    x * x * (3.0 - 2.0 * x)
}

/// Do two pictures have the same shape (a stand-in of another crop is never drawn over the photo)?
pub fn same_shape(a: [f32; 2], b: [f32; 2]) -> bool {
    a[1] > 0.0 && b[1] > 0.0 && b[0] > 0.0 && ((a[0] / a[1]) / (b[0] / b[1]) - 1.0).abs() < 0.015
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: usize) -> Key {
        (PathBuf::from(format!("{n}.dng")), None)
    }
    fn si(picture: u32, worth: Worth) -> StandIn<u32> {
        StandIn { picture, kind: "t", worth, stands_for: 7 }
    }
    fn at(time: f64, complete: bool) -> Now {
        Now { time, complete, plain: true, sharp_follows: false, denoising: false, expected: 7 }
    }

    #[test]
    fn rises_once_and_ends() {
        assert_eq!(risen(0.0), 0.0);
        assert!((risen(SECONDS / 2.0) - 0.5).abs() < 1e-3);
        assert_eq!(risen(SECONDS), 1.0);
        assert!(risen(-1.0) == 0.0, "a clock that went back");
    }

    #[test]
    fn another_crop_is_another_shape() {
        assert!(same_shape([1280.0, 853.0], [900.0, 600.0]));
        assert!(!same_shape([1280.0, 853.0], [600.0, 900.0]));
    }

    #[test]
    fn a_search_that_finds_nothing_never_empties_the_screen() {
        // the black moment of 1.11.0 to 1.12.1: opened, not yet rendered, nothing found any more
        let mut s = Screen::default();
        assert_eq!(s.wait(&key(1), Some(si(1, Worth::Stored)), false), Waiting::StandIn(&si(1, Worth::Stored)));
        assert_eq!(s.wait(&key(1), None, false), Waiting::StandIn(&si(1, Worth::Stored)));
    }

    #[test]
    fn only_something_better_replaces_a_stand_in() {
        let mut s = Screen::default();
        s.wait(&key(1), Some(si(1, Worth::Developed)), false);
        assert_eq!(s.wait(&key(1), Some(si(2, Worth::Camera)), false), Waiting::StandIn(&si(1, Worth::Developed)));
        assert_eq!(s.wait(&key(1), Some(si(3, Worth::Exact)), false), Waiting::StandIn(&si(3, Worth::Exact)));
        // nothing follows any more (turned in the grid, original gone): the present picture counts
        assert_eq!(s.wait(&key(1), Some(si(4, Worth::Stored)), true), Waiting::StandIn(&si(4, Worth::Stored)));
    }

    #[test]
    fn the_photo_fades_in_once() {
        let mut s = Screen::default();
        s.wait(&key(1), Some(si(1, Worth::Stored)), false);
        assert_eq!(s.photo(&key(1), &at(1.0, false), None, |_| true, |_| true), Drawn::Photo(Some((1, 1.0))));
        assert!(matches!(s.photo(&key(1), &at(1.14, false), None, |_| true, |_| true), Drawn::Photo(Some((1, a))) if a > 0.4 && a < 0.6));
        assert_eq!(s.photo(&key(1), &at(1.3, true), None, |_| true, |_| true), Drawn::Photo(None));
        assert_eq!(s.photo(&key(1), &at(1.31, true), None, |_| true, |_| true), Drawn::Photo(None));
    }

    #[test]
    fn an_exact_picture_covers_the_photo_until_it_is_as_far() {
        let mut s = Screen::default();
        s.wait(&key(1), Some(si(1, Worth::Exact)), false);
        assert_eq!(s.photo(&key(1), &at(1.0, false), None, |_| true, |_| true), Drawn::StandIn(si(1, Worth::Exact)));
        assert_eq!(s.photo(&key(1), &at(1.5, true), None, |_| true, |_| true), Drawn::Photo(Some((1, 1.0))));
        // a slider moved: no longer the settings in force
        let mut s = Screen::default();
        s.wait(&key(1), Some(si(1, Worth::Exact)), false);
        assert!(matches!(s.photo(&key(1), &Now { expected: 8, ..at(1.0, false) }, None, |_| true, |_| true), Drawn::Photo(_)));
        // zoomed or another crop: the photo at once, without a transition
        let mut s = Screen::default();
        s.wait(&key(1), Some(si(1, Worth::Exact)), false);
        assert_eq!(s.photo(&key(1), &Now { plain: false, ..at(1.0, false) }, None, |_| true, |_| true), Drawn::Photo(None));
        let mut s = Screen::default();
        s.wait(&key(1), Some(si(1, Worth::Exact)), false);
        assert_eq!(s.photo(&key(1), &at(1.0, false), None, |_| false, |_| true), Drawn::Photo(None));
    }

    #[test]
    fn the_stored_view_of_these_settings_stays_until_the_sharp_image() {
        let follows = |time, plain| Now { plain, sharp_follows: true, ..at(time, false) };
        let start = |worth| {
            let mut s = Screen::default();
            s.wait(&key(1), Some(si(1, worth)), false);
            s
        };
        // fitted, then zoomed in before the sharp image is there: no picture in between
        let mut s = start(Worth::Current);
        assert_eq!(s.photo(&key(1), &follows(1.0, true), None, |_| true, |_| true), Drawn::StandIn(si(1, Worth::Current)));
        assert_eq!(s.photo(&key(1), &follows(1.1, false), None, |_| true, |_| true), Drawn::StandIn(si(1, Worth::Current)));
        // the sharp image is there: the photo, and never back
        assert_eq!(s.photo(&key(1), &Now { plain: false, ..at(1.5, true) }, None, |_| true, |_| true), Drawn::Photo(None));
        assert_eq!(s.photo(&key(1), &follows(1.6, false), None, |_| true, |_| true), Drawn::Photo(None));
        // a slider moves: the photo at once
        let mut s = start(Worth::Current);
        assert!(matches!(s.photo(&key(1), &Now { expected: 8, ..follows(1.0, true) }, None, |_| true, |_| true), Drawn::Photo(_)));
        // older settings or the camera's picture never cover the photo, nor does the stored view when nothing follows
        for w in [Worth::Camera, Worth::Stored, Worth::Developed] {
            assert!(matches!(start(w).photo(&key(1), &follows(1.0, true), None, |_| true, |_| true), Drawn::Photo(_)));
        }
        assert!(matches!(start(Worth::Current).photo(&key(1), &at(1.0, false), None, |_| true, |_| true), Drawn::Photo(_)));
    }

    #[test]
    fn a_stored_view_with_the_denoising_stays_until_the_photo_has_it() {
        let without = |time, expected| Now { denoising: true, expected, ..at(time, false) };
        let start = |worth| {
            let mut s = Screen::default();
            s.wait(&key(1), Some(si(1, worth)), false);
            s
        };
        // back on a denoised photo: never the noisy picture in between, then a soft change
        let mut s = start(Worth::Current);
        for t in [1.0, 5.0, 60.0] {
            assert_eq!(s.photo(&key(1), &without(t, 7), None, |_| true, |_| false), Drawn::StandIn(si(1, Worth::Current)));
        }
        assert_eq!(s.photo(&key(1), &at(61.0, true), None, |_| true, |_| false), Drawn::Photo(Some((1, 1.0))));
        // a slider moved, or the view is zoomed: the photo without the denoising, at once
        assert!(matches!(start(Worth::Current).photo(&key(1), &without(1.0, 8), None, |_| true, |_| true), Drawn::Photo(_)));
        assert_eq!(start(Worth::Current).photo(&key(1), &Now { plain: false, ..without(1.0, 7) }, None, |_| true, |_| true), Drawn::Photo(None));
        // switched on for the first time: the stored view is of other settings, nothing covers the photo
        assert!(matches!(start(Worth::Developed).photo(&key(1), &without(1.0, 7), None, |_| true, |_| true), Drawn::Photo(_)));
    }

    #[test]
    fn a_small_stored_view_gives_way_to_the_sharper_interactive_image() {
        let follows = |time, plain| Now { plain, sharp_follows: true, ..at(time, false) };
        for plain in [true, false] {
            let mut s = Screen::default();
            s.wait(&key(1), Some(si(1, Worth::Current)), false);
            // fades out over the interactive image, fitted and zoomed, and never comes back
            assert_eq!(s.photo(&key(1), &follows(1.0, plain), None, |_| true, |_| false), Drawn::Photo(Some((1, 1.0))));
            assert!(matches!(s.photo(&key(1), &follows(1.14, plain), None, |_| true, |_| false), Drawn::Photo(Some((1, a))) if a < 0.6));
            assert_eq!(s.photo(&key(1), &follows(1.3, plain), None, |_| true, |_| false), Drawn::Photo(None));
        }
    }

    #[test]
    fn nothing_of_the_photo_left_is_shown_for_the_next_one() {
        let mut s = Screen::default();
        s.wait(&key(1), Some(si(1, Worth::Stored)), false);
        s.leave();
        assert_eq!(s.wait(&key(2), None, false), Waiting::Nothing);
        assert_eq!(s.wait(&key(2), Some(si(2, Worth::Camera)), false), Waiting::StandIn(&si(2, Worth::Camera)));
    }

    #[test]
    fn opened_again_the_finished_picture_stays() {
        let mut s = Screen::default();
        s.photo(&key(1), &at(0.0, true), None, |_| true, |_| true);
        s.leave();
        s.reopen(key(1), si(5, Worth::Kept));
        assert_eq!(s.wait(&key(1), Some(si(1, Worth::Stored)), false), Waiting::StandIn(&si(5, Worth::Kept)));
    }

    /// Every order of finds, openings and renders: once a picture was there, every later frame of the photo has one, and
    /// the worth never falls.
    #[test]
    fn no_frame_without_a_picture_in_any_order() {
        let worths = [Worth::Camera, Worth::Stored, Worth::Developed, Worth::Current, Worth::Kept, Worth::Exact];
        // per frame: 0 nothing found, 1–6 a find, 7 rendered, 8 rendered and complete
        for seed in 0..9usize.pow(5) {
            let mut s: Screen<u32> = Screen::default();
            let (mut n, mut seen, mut rank) = (seed, false, 0);
            for f in 0..5 {
                let (what, t) = (n % 9, f as f64 * 0.03);
                n /= 9;
                let now = match what {
                    7 | 8 => match s.photo(&key(1), &at(t, what == 8), None, |_| true, |_| true) {
                        Drawn::StandIn(s) => Some(s.worth as usize + 1),
                        Drawn::Photo(_) => Some(10),
                    },
                    _ => match s.wait(&key(1), (what > 0).then(|| si(what as u32, worths[what - 1])), false) {
                        Waiting::StandIn(s) => Some(s.worth as usize + 1),
                        _ => None,
                    },
                };
                if rank == 10 {
                    break; // the photo is there; without a picture again only after `reopen`
                }
                assert!(now.is_some() || !seen, "empty frame {f} in order {seed}");
                assert!(now.unwrap_or(0) >= rank, "worse frame {f} in order {seed}");
                (seen, rank) = (now.is_some(), now.unwrap_or(0));
            }
        }
    }
}
