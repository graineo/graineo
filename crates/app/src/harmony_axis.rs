//! Direction of the hues on the harmony wheel, tied to the vectorscope: the same colour lies in the same direction on
//! both wheels. The wheel's hues are Oklab hues, the scope's angle is `atan2(Cr, Cb)` (Rec. 709), so a single offset
//! cannot match them. The mapping is therefore piecewise linear through the six scope targets (R, Mg, B, Cy, G, Gb),
//! read from the scope itself: those six colours match exactly, those between follow the nearest targets.
//!
//! Only the drawing and the pointer use it. Stored values (rotation, node angles), the curve and the photo's dots stay
//! in Oklab hues.

use crate::vectorscope;
use std::sync::OnceLock;

/// (Oklab hue, scope angle) of the six targets, ascending by hue; the angles are unwrapped and ascending too.
fn anchors() -> &'static [(f32, f32); 6] {
    static A: OnceLock<[(f32, f32); 6]> = OnceLock::new();
    A.get_or_init(|| {
        let mut v: Vec<(f32, f32)> = (0..6)
            .map(|i| {
                let (_, _, h) = develop::harmony::lch(vectorscope::TARGETS[i].2);
                let (cb, cr) = vectorscope::target_point(i);
                (h, cr.atan2(cb).to_degrees().rem_euclid(360.0))
            })
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        for i in 1..6 {
            let prev = v[i - 1].1;
            v[i].1 = prev + (v[i].1 - prev).rem_euclid(360.0);
        }
        [v[0], v[1], v[2], v[3], v[4], v[5]]
    })
}

/// Maps `x` through the cyclic piecewise-linear function given by `pts` (x ascending, y ascending, both unwrapped).
fn through(pts: [(f32, f32); 6], x: f32) -> f32 {
    let x0 = pts[0].0;
    let x = x0 + (x - x0).rem_euclid(360.0);
    let mut seg = [pts[5], (pts[0].0 + 360.0, pts[0].1 + 360.0)];
    for i in 0..5 {
        if x < pts[i + 1].0 {
            seg = [pts[i], pts[i + 1]];
            break;
        }
    }
    let t = (x - seg[0].0) / (seg[1].0 - seg[0].0);
    seg[0].1 + t * (seg[1].1 - seg[0].1)
}

/// Screen angle (degrees, 0° to the right, counter-clockwise) of an Oklab hue, as on the vectorscope.
pub fn to_screen(hue: f32) -> f32 {
    through(*anchors(), hue)
}

/// Oklab hue (degrees) of a screen angle: the inverse of [`to_screen`].
pub fn from_screen(angle: f32) -> f32 {
    let a = anchors();
    let swapped = [(a[0].1, a[0].0), (a[1].1, a[1].0), (a[2].1, a[2].0), (a[3].1, a[3].0), (a[4].1, a[4].0), (a[5].1, a[5].0)];
    through(swapped, angle).rem_euclid(360.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(a: f32, b: f32) -> f32 {
        (a - b + 180.0).rem_euclid(360.0) - 180.0
    }

    /// Every scope target lies on the wheel in the direction it has on the vectorscope.
    #[test]
    fn primaries_and_secondaries_match_the_vectorscope() {
        for i in 0..6 {
            let (_, _, hue) = develop::harmony::lch(vectorscope::TARGETS[i].2);
            let (cb, cr) = vectorscope::target_point(i);
            let want = cr.atan2(cb).to_degrees();
            assert!(diff(to_screen(hue), want).abs() < 0.01, "{}: {} vs {want}", vectorscope::TARGETS[i].0, to_screen(hue));
        }
    }

    /// The mapping is monotonic, closes after 360° and is invertible (mouse and drawing agree).
    #[test]
    fn the_mapping_is_monotonic_and_invertible() {
        let mut prev = to_screen(0.0);
        for k in 1..=720 {
            let h = k as f32 * 0.5;
            let a = to_screen(h);
            let step = diff(a, prev);
            assert!(step > 0.0 && step < 4.0, "not monotonic at {h}: step {step}");
            prev = a;
            assert!(diff(from_screen(a), h).abs() < 0.01, "{h}");
        }
        assert!(diff(to_screen(360.0), to_screen(0.0)).abs() < 0.01);
    }
}
