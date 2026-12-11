//! Colours beyond a target RGB space brought into it without clipping channels one by one.
//!
//! Extended sRGB keeps colours outside sRGB as negative components. Where such an image leaves the app – on the wide
//! (Display P3) window surface, or encoded into an export space – every channel was clipped on its own at 0. A
//! component far below what the target space can show (bright saturated cyan of a Quattro or Merrill photo reaches
//! −0.6 linear red: its tone curve is continued point-symmetrically below 0) then turns into a hue and brightness
//! jump at the gamut edge: posterised streaks, dark rims around bright patches, single dark pixels.
//!
//! [`Limit`] moves such a pixel from its sRGB clip (negative components set to 0, a colour inside every space that
//! contains sRGB) towards the original colour only as far as the target space reaches: the largest share `α ∈ [0, 1]`
//! with every target component ≥ 0. Positive components are never changed, so values above 1 (HDR) and every colour
//! the target can show stay exactly as they are; the result varies continuously with the input (no steps); for sRGB
//! itself it equals the plain clip at 0.
use crate::{matrix, Space};

/// Brings extended linear sRGB colours into the non-negative range of one target space (see the module comment).
#[derive(Clone, Copy, Debug)]
pub struct Limit {
    /// linear sRGB → linear target
    m: [[f32; 3]; 3],
}

impl Limit {
    /// For a target space that contains sRGB (all of [`Space::ALL`]).
    pub fn new(to: Space) -> Self {
        let m = matrix(Space::Srgb, to).unwrap_or([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]);
        Self { m: m.map(|r| r.map(|v| v as f32)) }
    }

    /// One linear sRGB pixel; unchanged unless a component is negative.
    #[inline]
    pub fn linear(&self, p: [f32; 3]) -> [f32; 3] {
        if p.iter().all(|&v| v >= 0.0) {
            return p;
        }
        let anchor = p.map(|v| v.max(0.0));
        let d = [p[0] - anchor[0], p[1] - anchor[1], p[2] - anchor[2]];
        let mut alpha = 1.0f32;
        for r in &self.m {
            let a = r[0] * anchor[0] + r[1] * anchor[1] + r[2] * anchor[2];
            let s = r[0] * d[0] + r[1] * d[1] + r[2] * d[2];
            if s < 0.0 {
                alpha = alpha.min((a / -s).max(0.0));
            }
        }
        [anchor[0] + alpha * d[0], anchor[1] + alpha * d[1], anchor[2] + alpha * d[2]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel;

    fn to(space: Space, p: [f32; 3]) -> [f32; 3] {
        pixel(matrix(Space::Srgb, space).unwrap(), p)
    }

    #[test]
    fn inside_stays_exactly() {
        let l = Limit::new(Space::DisplayP3);
        for p in [[0.2, 0.5, 0.9], [1.7, 1.2, 0.0], [0.0, 0.0, 0.0], [3.0, 2.0, 1.5]] {
            assert_eq!(l.linear(p), p);
        }
        // a colour outside sRGB but inside P3 (P3 pure green) keeps its negative components
        let green = pixel(matrix(Space::DisplayP3, Space::Srgb).unwrap(), [0.0, 0.8, 0.0]);
        assert!(green[0] < -0.1);
        let out = l.linear(green);
        assert!(out.iter().zip(green).all(|(a, b)| (a - b).abs() < 1e-5), "{out:?} {green:?}");
    }

    #[test]
    fn far_outside_lands_on_the_edge() {
        // bright cyan of a Sigma label in the wide output: −0.6 linear red, far beyond P3
        let p = [-0.6, 0.91, 0.91];
        for space in [Space::DisplayP3, Space::AdobeRgb] {
            let out = Limit::new(space).linear(p);
            let t = to(space, out);
            assert!(t.iter().all(|&v| v >= -1e-5), "{space:?}: {t:?}");
            // the smallest target component sits on the edge, positive components unchanged, red raised
            assert!(t.iter().cloned().fold(f32::MAX, f32::min).abs() < 1e-4, "{space:?}: {t:?}");
            assert_eq!(&out[1..], &p[1..]);
            assert!(out[0] > p[0] && out[0] < 0.0);
        }
        // ProPhoto RGB holds this cyan: nothing to do
        assert_eq!(Limit::new(Space::ProPhotoRgb).linear(p), p);
    }

    #[test]
    fn mirrored_transfer() {
        // equal to graineo's encoding down to −0.0031308 linear, then mirrored; both round-trip
        for x in [-0.003f32, 0.0, 0.002, 0.5, 1.0, 2.5] {
            assert!((crate::srgb_encode_mirrored(x) - crate::srgb_encode(x)).abs() < 1e-6, "{x}");
        }
        for x in [-0.6f32, -0.05, -0.003, 0.3, 4.0] {
            assert!((crate::srgb_decode_mirrored(crate::srgb_encode_mirrored(x)) - x).abs() < 1e-5 * x.abs().max(1.0), "{x}");
        }
        // the same encoded value means far more negative red on the surface than in graineo's stages
        assert!((crate::srgb_encode_mirrored(-0.6) + 0.797).abs() < 1e-3);
        assert!((crate::srgb_decode_mirrored(-7.8) + 123.7).abs() < 0.5);
    }

    #[test]
    fn srgb_is_the_plain_clip() {
        let l = Limit::new(Space::Srgb);
        for p in [[-0.6, 0.91, 0.91], [-0.01, -0.2, 0.5], [0.3, -2.0, 1.4]] {
            assert_eq!(l.linear(p), p.map(|v| v.max(0.0)));
        }
    }

    #[test]
    fn continuous_without_steps() {
        // red sweeps from inside to far outside: the output moves in small steps only and never goes back
        let l = Limit::new(Space::DisplayP3);
        let mut last = l.linear([0.05, 0.9, 0.9]);
        for i in 1..=2000 {
            let r = 0.05 - i as f32 * 0.0005;
            let out = l.linear([r, 0.9, 0.9]);
            assert!((out[0] - last[0]).abs() < 0.001, "step at {r}: {last:?} → {out:?}");
            assert!(out[0] <= last[0] + 1e-6);
            last = out;
        }
    }
}
