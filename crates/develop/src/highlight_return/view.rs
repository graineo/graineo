//! The picture of the slider while it is held with ⌥ ([`crate::reveal::Reveal::HighlightReturn`]): the photo in dark grey
//! and on it, in colour, what is too bright – still white although the sensor measured it, brought back by the present
//! value, or clipped by the sensor. Everything it shows are quantities of the return itself ([`Return`]).

use super::apply::{output_end, Return};
use crate::{Calibration, Linear, Settings};

/// Still white, but measured: there is something to bring back.
pub(crate) const ORANGE: [f32; 3] = [1.0, 0.55, 0.08];
/// Brought back by the present value.
pub(crate) const BLUE: [f32; 3] = [0.16, 0.5, 1.0];
/// Brightness of the ground at white.
const GROUND: f32 = 0.3;
/// Width over which "too bright" sets in (EV above white).
const ONSET: f32 = 0.05;
/// What is left above white counts as still white from this many EV on (less where the pixel was hardly above it).
const LEFT: f32 = 0.15;
/// Share of measured pixels below which a place is the sensor's end, and from which it is measured.
const MEASURED: (f32, f32) = (0.35, 0.65);

/// Colour (display-encoded 0 … 1) of a place whose brightest channel lies `was` EV above white and `now` with the return;
/// `sure`: share of measured pixels there; `all`: at the end of the slider, where what is left white stays white. The same on the card: `back_view` in `sigma_out_gpu.wgsl`.
pub(super) fn colour(was: f32, now: f32, sure: f32, all: bool) -> [f32; 3] {
    use crate::look::smoothstep;
    let ground = GROUND * (was.min(0.0) / 2.2).exp2();
    let over = smoothstep(0.0, ONSET, was);
    if over <= 0.0 {
        return [ground; 3];
    }
    let still = smoothstep(0.0, 1.0, now.max(0.0) / was.min(LEFT));
    let clipped = 1.0 - smoothstep(MEASURED.0, MEASURED.1, sure);
    std::array::from_fn(|c| {
        let left = if all { 1.0 } else { ORANGE[c] };
        let measured = BLUE[c] + (left - BLUE[c]) * still;
        let mark = measured + (1.0 - measured) * clipped;
        ground + (mark - ground) * over
    })
}

/// The picture for one rendering.
pub(crate) struct View {
    /// `None`: the photo is not measured or its surroundings are not known, then only the ground shows
    back: Option<Return>,
    full: f32,
}

impl View {
    /// `None`: another picture is asked for. The arguments are those of [`Return::of`].
    pub(crate) fn of(lin: &Linear, white: f32, cal: &Calibration, s: &Settings, tone: &[u16], scene: bool) -> Option<Self> {
        if !crate::reveal::of_return(s) {
            return None;
        }
        let back = Return::of(lin, white, cal, s, tone, scene);
        let full = back.as_ref().map(|b| b.full).or_else(|| output_end(cal, s, tone, scene).map(|w| w.0)).unwrap_or_else(|| cal.max_count().log2());
        Some(Self { back, full })
    }

    /// The pixel (x, y) whose colour right before the output curve is `rgb`; `p`: the pixel as the mask knows it.
    #[inline]
    pub(crate) fn pixel(&self, x: usize, y: usize, p: [f32; 3], rgb: [f32; 3]) -> [f32; 3] {
        self.at(x, y, rgb, self.back.as_ref().map_or(rgb, |b| b.pixel(x, y, p, rgb)))
    }

    /// The same for the grey value `l`.
    #[inline]
    pub(crate) fn grey(&self, x: usize, y: usize, p: [f32; 3], l: f32) -> [f32; 3] {
        self.at(x, y, [l; 3], [self.back.as_ref().map_or(l, |b| b.grey(x, y, p, l)); 3])
    }

    #[inline]
    fn at(&self, x: usize, y: usize, was: [f32; 3], now: [f32; 3]) -> [f32; 3] {
        let ev = |v: [f32; 3]| v[0].max(v[1]).max(v[2]).max(1.0).log2() - self.full;
        match &self.back {
            Some(b) => colour(ev(was), ev(now), b.sure(x, y), b.all),
            None => colour(ev(was).min(0.0), 0.0, 1.0, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_colour_says_one_thing() {
        let near = |a: [f32; 3], b: [f32; 3]| assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5), "{a:?} {b:?}");
        near(colour(1.0, 1.0, 1.0, false), ORANGE);
        near(colour(1.0, 0.5, 1.0, true), [1.0; 3]); // no more to bring back
        near(colour(1.0, -0.1, 1.0, true), BLUE);
        near(colour(1.0, 0.0, 1.0, false), BLUE); // landed on white
        near(colour(1.0, 1.0, 0.0, false), [1.0; 3]);
        near(colour(1.0, -0.1, 0.0, false), [1.0; 3]); // nothing to bring back whatever the value
        // below white: the photo in dark grey, never as bright as a mark
        let (light, dark) = (colour(0.0, 0.0, 0.0, false), colour(-3.0, -3.0, 1.0, false));
        assert!(light[0] == light[2] && light[0] <= GROUND && dark[0] < light[0] && dark[0] > 0.0);
    }
}
