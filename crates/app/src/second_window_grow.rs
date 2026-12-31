//! How a photo grows in the second window ("Überfahren"): the library's preview stands in small, about as large as its
//! own pixels, until the version in the size of the window is there; then the photo grows softly to its full size while
//! the sharp version fades in over the preview. State and curve only, nothing is drawn here (`second_window_view.rs`).

use eframe::egui::Vec2;

/// A stand-in is drawn at most this many screen pixels per pixel of its own.
const MAGNIFIED: f32 = 1.25;
/// Length of the motion (s).
const DURATION: f64 = 0.34;
/// Part of it in which the sharp version fades in.
const FADE: f32 = 0.5;
/// Length (s) of the fade alone (system setting "reduce motion").
const FADE_ONLY: f64 = 0.2;
/// Firmness of the motion: critically damped, so it starts softly, runs out softly and never swings back.
const DAMPING: f32 = 8.0;

/// Size of a stand-in of `own` pixels, as a share of the photo fitted into the window (`fitted`: pixels of the screen).
pub(crate) fn share(own: Vec2, fitted: Vec2) -> f32 {
    (own.max_elem() * MAGNIFIED / fitted.max_elem().max(1.0)).min(1.0)
}

/// What a pass of the window found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Seen {
    Same,
    /// another photo: it is there at once
    Other,
    /// a better picture of the photo whose stand-in is shown: it grows from there
    Better,
}

/// How to draw a pass of the motion. The stand-in lies opaque under the new picture, so nothing gets darker between.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Step {
    /// size of the new picture
    pub size: Vec2,
    /// size of the stand-in under it: the same, but for "reduce motion"
    pub under: Vec2,
    /// opacity of the new picture
    pub opacity: f32,
}

struct Run<P> {
    under: P,
    /// size it grows from; `None`: it only fades (the view was zoomed in, or the user took it over)
    from: Option<Vec2>,
    /// first pass (s)
    start: Option<f64>,
}

/// `P`: the picture of a stand-in.
pub(crate) struct Grow<P> {
    image: Option<i64>,
    stand_in: Option<P>,
    run: Option<Run<P>>,
    /// size drawn in the last pass (points)
    pub drawn: Vec2,
    /// [`share`] of the picture shown (1: not a stand-in)
    pub share: f32,
}

impl<P> Default for Grow<P> {
    fn default() -> Self {
        Grow { image: None, stand_in: None, run: None, drawn: Vec2::ZERO, share: 1.0 }
    }
}

impl<P: Clone + PartialEq> Grow<P> {
    /// The picture of this pass; `stand_in`: it is only standing in.
    pub fn see(&mut self, image: i64, stand_in: Option<P>) -> Seen {
        if self.image != Some(image) {
            self.image = Some(image);
            self.stand_in = stand_in;
            self.run = None;
            return Seen::Other;
        }
        match std::mem::replace(&mut self.stand_in, stand_in) {
            Some(before) if self.stand_in.as_ref() != Some(&before) => {
                self.run = Some(Run { under: before, from: Some(self.drawn), start: None });
                Seen::Better
            }
            _ => Seen::Same,
        }
    }

    /// No photo is shown (the view keeps its size on the screen for the next one).
    pub fn clear(&mut self) {
        *self = Grow { share: self.share, ..Self::default() };
    }

    pub fn stands_in(&self) -> bool {
        self.stand_in.is_some()
    }

    /// The picture fading out.
    pub fn under(&self) -> Option<&P> {
        self.run.as_ref().map(|r| &r.under)
    }

    /// The size is the user's (zoomed in): the new picture only fades in.
    pub fn only_fade(&mut self) {
        if let Some(r) = &mut self.run {
            r.from = None;
        }
    }

    /// The user zooms while the photo grows: it goes on from the size drawn, as a share of `fitted`.
    pub fn take_over(&mut self, fitted: Vec2) -> Option<f32> {
        self.run.as_mut()?.from.take()?;
        Some(self.drawn.x / fitted.x.max(1e-3))
    }

    /// The motion at `now` towards `size`; `None`: at rest. `pace`: how many times slower (tests).
    pub fn step(&mut self, now: f64, size: Vec2, reduced: bool, pace: f64) -> Option<Step> {
        let r = self.run.as_mut()?;
        let since = now - *r.start.get_or_insert(now);
        let t = (since / (pace * if reduced { FADE_ONLY } else { DURATION })).max(0.0) as f32;
        if t >= 1.0 {
            self.run = None;
            return None;
        }
        Some(match r.from {
            Some(from) if reduced => Step { size, under: from, opacity: smooth(t) },
            from => {
                let size = from.map_or(size, |f| f + (size - f) * eased(t));
                Step { size, under: size, opacity: smooth(if reduced { t } else { t / FADE }) }
            }
        })
    }
}

fn eased(t: f32) -> f32 {
    let at = |t: f32| 1.0 - (1.0 + DAMPING * t) * (-DAMPING * t).exp();
    at(t) / at(1.0)
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: Vec2 = Vec2::new(600.0, 400.0);
    const FULL: Vec2 = Vec2::new(1800.0, 1210.0);

    /// A photo whose sharp version has just come over its stand-in "small".
    fn growing() -> Grow<&'static str> {
        let mut g = Grow::default();
        assert_eq!(g.see(1, Some("small")), Seen::Other);
        g.drawn = SMALL;
        assert_eq!(g.see(1, Some("small")), Seen::Same);
        assert_eq!(g.see(1, None), Seen::Better);
        g
    }

    #[test]
    fn a_stand_in_is_about_as_large_as_its_pixels() {
        for (own, fitted, expected) in [(1200.0, 3000.0, 0.5), (1200.0, 1500.0, 1.0), (1200.0, 900.0, 1.0), (256.0, 3200.0, 0.1)] {
            assert!((share(Vec2::new(own, own / 1.5), Vec2::new(fitted, fitted / 1.5)) - expected).abs() < 1e-4, "{own} on {fitted}");
        }
    }

    #[test]
    fn every_change_of_the_picture() {
        // (photo and stand-in before, after, seen, moves)
        type Shown = (i64, Option<&'static str>);
        let table: [(Shown, Shown, Seen, bool); 8] = [
            ((1, Some("a")), (1, Some("a")), Seen::Same, false),
            ((1, Some("a")), (1, None), Seen::Better, true),
            // a larger preview
            ((1, Some("a")), (1, Some("b")), Seen::Better, true),
            ((1, None), (1, None), Seen::Same, false),
            // (memory was short)
            ((1, None), (1, Some("a")), Seen::Same, false),
            ((1, Some("a")), (2, None), Seen::Other, false),
            ((1, Some("a")), (2, Some("b")), Seen::Other, false),
            ((1, None), (2, None), Seen::Other, false),
        ];
        for (before, after, seen, moves) in table {
            let mut g = Grow::default();
            g.see(before.0, before.1);
            g.drawn = SMALL;
            assert_eq!(g.see(after.0, after.1), seen, "{before:?} {after:?}");
            assert_eq!((g.under().is_some(), g.stands_in()), (moves, after.1.is_some()), "{before:?} {after:?}");
        }
    }

    #[test]
    fn it_grows_softly_and_fades_in_the_first_half() {
        let mut g = growing();
        assert_eq!(g.under(), Some(&"small"));
        let first = g.step(5.0, FULL, false, 1.0).unwrap();
        assert_eq!(first, Step { size: SMALL, under: SMALL, opacity: 0.0 });
        let mut before = first;
        for i in 1..34 {
            let s = g.step(5.0 + i as f64 * 0.01, FULL, false, 1.0).unwrap();
            assert!(s.size.x > before.size.x && s.size.x <= FULL.x && s.size.y <= FULL.y, "{i}: {s:?}");
            assert_eq!(s.size, s.under, "both in the same place");
            assert!(s.opacity >= before.opacity);
            assert_eq!(s.opacity == 1.0, i >= 17, "{i}: {s:?}");
            before = s;
        }
        // no jump at the end, then rest
        assert!((before.size - FULL).length() < 5.0, "{before:?}");
        assert_eq!(g.step(5.341, FULL, false, 1.0), None);
        assert_eq!(g.under(), None);
        assert_eq!(g.step(6.0, FULL, false, 1.0), None);
    }

    #[test]
    fn another_photo_ends_the_motion_at_once() {
        let mut g = growing();
        g.step(5.0, FULL, false, 1.0);
        assert_eq!(g.see(2, Some("next")), Seen::Other);
        assert_eq!(g.step(5.1, FULL, false, 1.0), None);
    }

    #[test]
    fn a_better_picture_during_the_motion_goes_on_from_there() {
        let mut g = Grow::default();
        g.see(1, Some("a"));
        g.drawn = SMALL;
        g.see(1, Some("b"));
        g.step(5.0, FULL, false, 1.0);
        g.drawn = g.step(5.1, FULL, false, 1.0).unwrap().size;
        let at = g.drawn;
        assert_eq!(g.see(1, None), Seen::Better);
        assert_eq!(g.under(), Some(&"b"));
        assert_eq!(g.step(5.2, FULL, false, 1.0).unwrap().size, at);
    }

    #[test]
    fn the_user_takes_over() {
        let mut g = growing();
        g.step(5.0, FULL, false, 1.0);
        g.drawn = FULL * 0.6;
        assert!((g.take_over(FULL).unwrap() - 0.6).abs() < 1e-4);
        // the size is the user's from now on, the picture goes on fading in
        let s = g.step(5.1, FULL * 0.7, false, 1.0).unwrap();
        assert!(s.size == FULL * 0.7 && s.opacity > 0.0 && s.opacity < 1.0);
        assert_eq!(g.take_over(FULL), None, "once");
    }

    #[test]
    fn with_reduced_motion_nothing_moves() {
        let mut g = growing();
        g.step(5.0, FULL, true, 1.0);
        let s = g.step(5.1, FULL, true, 1.0).unwrap();
        assert_eq!((s.size, s.under), (FULL, SMALL));
        assert!((s.opacity - 0.5).abs() < 1e-3);
        assert_eq!(g.step(5.21, FULL, true, 1.0), None);
    }
}
