//! Where the merge comes from: for every pixel of the preview the frame that weighs most in it, and whether
//! the series is enough for it.
//! Found while the preview is merged ([`crate::merge::preview_with`]); it shows what the merge did and steers nothing.

use rayon::prelude::*;

use crate::Merged;

/// Nothing wrong with the pixel.
pub const CLEAN: u8 = 0;
/// Every frame that covers the pixel is blown there.
pub const WHITE: u8 = 1;
/// Even all frames together leave it noisy.
pub const NOISY: u8 = 2;

/// Signal to noise of the merged pixel below which it counts as noisy. Two sensor pixels each way are averaged in the
/// preview, so this is about 3 for a pixel of the full picture: the point where shadows fall apart when lifted.
pub const NOISY_BELOW: f32 = 6.0;

/// The preview as a map: the frame and the state of each pixel.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Origin {
    pub w: usize,
    pub h: usize,
    pub frame: Vec<u8>,
    pub state: Vec<u8>,
}

/// What the map says about the series.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// share of the picture that comes mostly from each frame
    pub shares: Vec<f32>,
    pub white: f32,
    pub noisy: f32,
}

impl Origin {
    pub fn facts(&self, n: usize) -> Facts {
        let mut count = vec![0usize; n];
        for f in &self.frame {
            if let Some(c) = count.get_mut(*f as usize) {
                *c += 1;
            }
        }
        let all = self.frame.len().max(1) as f32;
        let of = |s: u8| self.state.iter().filter(|v| **v == s).count() as f32 / all;
        Facts { shares: count.iter().map(|c| *c as f32 / all).collect(), white: of(WHITE), noisy: of(NOISY) }
    }

    /// As it is stored beside the merge ([`crate::store`]).
    pub fn to_merged(&self, noise: raw::noise::NoiseModel) -> Merged {
        Merged { px: self.frame.iter().zip(&self.state).map(|(f, s)| [*f as f32, *s as f32, 0.0]).collect(), w: self.w, h: self.h, noise }
    }

    pub fn from_merged(m: &Merged) -> Origin {
        Origin { w: m.w, h: m.h, frame: m.px.iter().map(|p| p[0] as u8).collect(), state: m.px.iter().map(|p| p[1] as u8).collect() }
    }

    /// The map at another size (nearest pixel).
    pub(crate) fn sized(&self, w: usize, h: usize) -> Origin {
        let at = |v: &[u8]| -> Vec<u8> { (0..w * h).into_par_iter().map(|i| v[((i / w * 2 + 1) * self.h / (2 * h)).min(self.h - 1) * self.w + ((i % w * 2 + 1) * self.w / (2 * w)).min(self.w - 1)]).collect() };
        Origin { w, h, frame: at(&self.frame), state: at(&self.state) }
    }
}

/// The frame with the most weight in a pixel so far.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Lead {
    weight: f32,
    frame: u8,
    /// the frame that covered it last (bright to dark): what is shown where none has any weight
    last: u8,
}

impl Lead {
    pub const NONE: Lead = Lead { weight: 0.0, frame: 0, last: 0 };

    /// Frame `i` covers the pixel and weighs `weight` in it.
    #[inline]
    pub fn add(&mut self, i: usize, weight: f32) {
        self.last = i as u8;
        if weight > self.weight {
            (self.weight, self.frame) = (weight, i as u8);
        }
    }

    /// Frame and state of the pixel, whose weights add up to `sum` (one over the variance) at the brightness `value`.
    #[inline]
    pub fn settle(&self, sum: f32, value: f32) -> (u8, u8) {
        if sum <= 0.0 {
            (self.last, WHITE)
        } else if value.max(0.0) * sum.sqrt() < NOISY_BELOW {
            (self.frame, NOISY)
        } else {
            (self.frame, CLEAN)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_heaviest_frame_leads_and_blown_pixels_are_white() {
        let mut l = Lead::NONE;
        l.add(2, 5.0);
        l.add(1, 9.0);
        l.add(0, 3.0);
        assert_eq!(l.settle(17.0, 10.0), (1, CLEAN));
        assert_eq!(l.settle(17.0, 0.1), (1, NOISY));
        let mut l = Lead::NONE;
        l.add(1, 0.0);
        l.add(0, 0.0);
        assert_eq!(l.settle(0.0, 1.0), (0, WHITE), "the darkest one is what is shown there");
    }

    #[test]
    fn facts_and_the_stored_form() {
        let o = Origin { w: 4, h: 1, frame: vec![0, 1, 1, 2], state: vec![WHITE, CLEAN, CLEAN, NOISY] };
        let f = o.facts(3);
        assert_eq!((f.shares, f.white, f.noisy), (vec![0.25, 0.5, 0.25], 0.25, 0.25));
        let noise = raw::noise::NoiseModel { a: [0.0; 3], b: [0.0; 3] };
        assert_eq!(Origin::from_merged(&o.to_merged(noise)), o);
        assert_eq!(o.sized(2, 1).frame, [1, 2]);
    }
}
