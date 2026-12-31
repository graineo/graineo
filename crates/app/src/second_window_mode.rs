//! Which photo the second window shows ("Folgt · Überfahren · Festgehalten") and what stays of a held one. Pure rules
//! and their state, a part of [`SecondWindow`](crate::second_window::SecondWindow); `second_window.rs` applies them.

use std::sync::Arc;

use develop::Settings;
use eframe::egui;

use crate::second_window::{Picture, Source};
use crate::second_window_plan::Sharp;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    /// the active photo
    #[default]
    Follow,
    /// the photo under the pointer in the grid or the filmstrip, else the active one
    Hover,
    /// one photo in the state it had when it was held
    Hold,
}

impl Mode {
    pub const ALL: [(Mode, &'static str); 3] = [(Mode::Follow, "Folgt"), (Mode::Hover, "Überfahren"), (Mode::Hold, "Festgehalten")];
}

/// The behaviour chosen and the one releasing a held photo goes back to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Choice {
    pub mode: Mode,
    before: Mode,
}

impl Choice {
    pub fn choose(self, mode: Mode) -> Choice {
        Choice { mode, before: if mode == Mode::Hold && self.mode != Mode::Hold { self.mode } else { self.before } }
    }

    /// What stays when the window closes: a held photo is released.
    pub fn lasting(self) -> Mode {
        if self.mode == Mode::Hold { self.before } else { self.mode }
    }

    /// ⇧⌘↩: hold, and when a photo is held, release it.
    pub fn toggle_hold(self) -> Choice {
        self.choose(if self.mode == Mode::Hold { self.before } else { Mode::Hold })
    }
}

/// The photo under the pointer. Between two tiles it stays for a moment, or the active photo would flash up.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Pointer {
    image: Option<i64>,
    /// when the pointer left it
    left: Option<f64>,
}

/// How long (s) a photo counts after the pointer left it.
const GAP: f64 = 0.15;

impl Pointer {
    /// `now_on`: the photo under the pointer in this pass. The photo that counts and after how long (s) to look again.
    pub fn see(&mut self, now_on: Option<i64>, now: f64) -> (Option<i64>, Option<f64>) {
        if now_on.is_some() {
            *self = Pointer { image: now_on, left: None };
        } else if self.image.is_some() {
            let left = *self.left.get_or_insert(now);
            if now - left >= GAP {
                *self = Pointer::default();
            } else {
                return (self.image, Some(GAP - (now - left) + 0.01));
            }
        }
        (self.image, None)
    }
}

/// A held photo: its picture does not change any more, it only becomes sharper.
#[derive(Clone)]
pub(crate) struct Held {
    pub image: i64,
    /// the settings shown and whether they were the photo's own (`None`: not known, nothing sharper is computed)
    pub state: Option<(Settings, bool)>,
    pub since: f64,
    /// without the parts at full resolution
    base: Picture,
    sharp: Option<Sharp>,
}

impl Held {
    pub fn new(picture: Picture, state: Option<(Settings, bool)>, since: f64) -> Held {
        let (base, sharp) = apart(picture);
        Held { image: base.image, state, since, base, sharp }
    }

    /// The main window's texture this photo is drawn from.
    pub fn texture(&self) -> egui::TextureId {
        match &self.base.source {
            Source::Stored(t, _) => t.id(),
            Source::Live(l) => l.preview.id(),
        }
    }

    /// Pixels of the photo at 100 %.
    pub fn full(&self) -> egui::Vec2 {
        self.base.full
    }

    /// Another picture of the same photo in the same settings: a larger stored one replaces the smaller, parts at full
    /// resolution are taken over, the picture itself never moves from one way of computing it to another.
    pub fn sharpen(&mut self, picture: Picture) {
        let (base, sharp) = apart(picture);
        let longer = |a: &egui::TextureHandle, b: &egui::TextureHandle| a.size().iter().max() > b.size().iter().max();
        if let (Source::Stored(new, _), Source::Stored(old, _)) = (&base.source, &self.base.source) {
            if longer(new, old) {
                self.base = base;
            }
        }
        self.add(sharp);
    }

    pub fn add(&mut self, sharp: Option<Sharp>) {
        if sharp.is_some() {
            self.sharp = sharp;
        }
    }

    /// Every pixel of the photo is there: nothing is computed for it any more.
    pub fn whole(&self) -> bool {
        matches!((&self.base.source, &self.sharp), (Source::Live(l), Some(s)) if s.details.iter().any(|d| d.is_whole(l.sensor)))
    }

    /// Memory is short: the picture in the size of the window stays.
    pub fn relieve(&mut self) {
        self.sharp = None;
    }

    pub fn picture(&self) -> Picture {
        let mut p = self.base.clone();
        match (&mut p.source, &self.sharp) {
            (Source::Stored(_, s), Some(sharp)) => {
                p.full = egui::Vec2::new(sharp.frame.w, sharp.frame.h);
                *s = Some(sharp.clone());
            }
            (Source::Live(l), Some(sharp)) => l.details = sharp.details.clone(),
            (_, None) => {}
        }
        p
    }
}

/// A picture without its parts at full resolution, and these.
fn apart(mut p: Picture) -> (Picture, Option<Sharp>) {
    // held, it is shown in its full size
    (p.stand_in, p.waiting) = (false, false);
    let sharp = match &mut p.source {
        Source::Stored(_, s) => s.take(),
        Source::Live(l) => {
            // HDR only while the window follows: a held photo is compared with others, all at the same white
            l.hdr = None;
            let details: Vec<Arc<_>> = std::mem::take(&mut l.details);
            (!details.is_empty()).then_some(Sharp { frame: l.frame, details })
        }
    };
    (p, sharp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releasing_goes_back_to_the_behaviour_before() {
        use Mode::*;
        let start = Choice::default();
        for (steps, mode) in [
            (vec![None], Hold),
            (vec![None, None], Follow),
            (vec![Some(Hover), None, None], Hover),
            (vec![Some(Hover), Some(Hold), None], Hover),
            (vec![Some(Hover), Some(Hold), Some(Hold), None], Hover),
            (vec![Some(Hover), None, Some(Follow), None, None], Follow),
            (vec![Some(Hold), Some(Hover)], Hover),
        ] {
            let end = steps.iter().fold(start, |c, s| s.map_or_else(|| c.toggle_hold(), |m| c.choose(m)));
            assert_eq!(end.mode, mode, "{steps:?}");
        }
    }

    #[test]
    fn the_gap_between_two_tiles_shows_no_other_photo() {
        let mut p = Pointer::default();
        assert_eq!(p.see(None, 0.0), (None, None));
        assert_eq!(p.see(Some(4), 1.0), (Some(4), None));
        let (image, wait) = p.see(None, 1.1);
        assert!(image == Some(4) && wait.is_some_and(|w| w > 0.15));
        assert_eq!(p.see(Some(5), 1.2), (Some(5), None));
        p.see(None, 1.3);
        assert_eq!(p.see(None, 1.46), (None, None));
        assert_eq!(p.see(None, 9.0), (None, None), "at rest nothing is waited for");
    }

    fn stored(ctx: &egui::Context, n: usize) -> Picture {
        let t = ctx.load_texture("t", egui::ColorImage::filled([n, n], egui::Color32::WHITE), egui::TextureOptions::LINEAR);
        Picture { image: 1, full: egui::Vec2::splat(100.0), source: Source::Stored(t, None), stand_in: false, waiting: false }
    }

    #[test]
    fn a_held_picture_only_becomes_sharper() {
        let ctx = egui::Context::default();
        let (small, large, other) = (stored(&ctx, 8), stored(&ctx, 16), stored(&ctx, 16));
        let id = |p: &Picture| match &p.source {
            Source::Stored(t, _) => t.id(),
            Source::Live(l) => l.preview.id(),
        };
        let mut h = Held::new(small.clone(), None, 0.0);
        assert_eq!(h.texture(), id(&small));
        h.sharpen(large.clone());
        assert_eq!(id(&h.picture()), id(&large));
        h.sharpen(other);
        h.sharpen(small);
        assert_eq!(id(&h.picture()), id(&large));
    }
}
