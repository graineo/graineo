//! Colour harmony: pulls every hue of the photo gently towards the nearest node of a harmony template
//! (complementary, analogous, triad, split complementary, square), turned by a rotation.
//!
//! Principle: the colour harmonizer of **darktable** (GPL-3.0-or-later, Copyright (C) darktable developers): hues
//! are drawn towards the nearest node of a harmony template, with a strength and a width of influence. The pull
//! function, the chroma weighting, the skin protection and the automatic rotation here are graineo's own.
//!
//! The work happens in Oklab LCh (Ottosson 2020, public domain / MIT), the perceptual space the skin-tone stage already
//! uses: lightness stays, the hue angle turns. The harmony is a hue curve over the hue circle ([`HueCurve`]): the
//! core of each sector (three quarters of the way from the node to the sector boundary, half way to the next node) is
//! compressed towards the node, at strength 1 into the width (±width/2 around the node); beyond the core the pull fades
//! out smoothly and is 0 at the boundary. Hues are compressed but never swapped, and neighbouring sectors meet without
//! a break. Colours between the sectors lose a little chroma (up to 30 % at strength 1), so the look gets closed.
//! Greys and very muted colours have no reliable hue and are left alone (chroma ramp); with "protect skin" the
//! skin-tone weight of [`crate::skin`] (smoothed edge-preserving) holds skin tones back.
//!
//! Off (no template) the stage is skipped entirely, so existing edits stay bit-identical.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Harmony template.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// No harmony (the stage is off)
    #[default]
    None,
    Complementary,
    Analogous,
    Triad,
    SplitComplementary,
    Square,
}

impl Kind {
    /// All templates in the order of the selector.
    pub const ALL: [Kind; 5] = [Kind::Complementary, Kind::Analogous, Kind::Triad, Kind::SplitComplementary, Kind::Square];

    /// Node angles relative to the rotation (degrees).
    pub fn nodes(self) -> &'static [f32] {
        match self {
            Kind::None => &[],
            Kind::Complementary => &[0.0, 180.0],
            Kind::Analogous => &[-30.0, 0.0, 30.0],
            Kind::Triad => &[0.0, 120.0, 240.0],
            Kind::SplitComplementary => &[0.0, 150.0, 210.0],
            Kind::Square => &[0.0, 90.0, 180.0, 270.0],
        }
    }
}

/// Default strength (0 … 1) and width (degrees) when a template is chosen.
pub const STRENGTH_DEFAULT: f32 = 0.6;
pub const WIDTH_DEFAULT: f32 = 40.0;
pub const WIDTH_MIN: f32 = 10.0;
pub const WIDTH_MAX: f32 = 90.0;
/// Chroma reduction of the colours between the sectors at strength 1 (they are muted, the look gets closed).
const MUTE: f32 = 0.3;
/// Chroma ramp (Oklab C): below `C_GREY` nothing moves, from `C_FULL` on the full shift.
const C_GREY: f32 = 0.008;
const C_FULL: f32 = 0.04;
/// Table steps over the hue circle.
const STEPS: usize = 720;
/// Chroma ramp of [`apply_pixel`] (grey, full), for its GPU version.
pub(crate) const CHROMA_RAMP: [f32; 2] = [C_GREY, C_FULL];

fn is_true(v: &bool) -> bool {
    *v
}

fn yes() -> bool {
    true
}

fn strength_default() -> f32 {
    STRENGTH_DEFAULT
}

fn width_default() -> f32 {
    WIDTH_DEFAULT
}

/// Stored settings of the colour harmony (1.8). Left out of the stored JSON while no template is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Harmony {
    pub kind: Kind,
    /// Rotation of the template in degrees of Oklab hue (0 … 360)
    pub rotation: f32,
    /// 0 … 1
    #[serde(default = "strength_default")]
    pub strength: f32,
    /// Width of influence of each node in degrees ([`WIDTH_MIN`] … [`WIDTH_MAX`])
    #[serde(default = "width_default")]
    pub width: f32,
    /// Hold skin tones back (default on)
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub protect_skin: bool,
}

impl Default for Harmony {
    fn default() -> Self {
        Self { kind: Kind::None, rotation: 0.0, strength: STRENGTH_DEFAULT, width: WIDTH_DEFAULT, protect_skin: true }
    }
}

impl Harmony {
    /// Untouched (nothing stored)?
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Does the stage change the image?
    pub fn active(&self) -> bool {
        self.kind != Kind::None && self.strength > 0.0
    }
}

/// Is the colour harmony active for these settings (colour photos only)?
pub fn active(s: &crate::Settings) -> bool {
    !s.monochrome && s.harmony.active()
}

/// Signed hue difference a − b in degrees, in [−180, 180).
#[inline]
pub fn delta(a: f32, b: f32) -> f32 {
    (a - b + 540.0).rem_euclid(360.0) - 180.0
}

/// Hue shift in degrees for every hue (the harmony's hue curve).
pub struct HueCurve {
    shift: Vec<f32>,
    /// chroma factor per hue (colours between the sectors are muted a little)
    chroma: Vec<f32>,
}

impl HueCurve {
    pub fn new(h: &Harmony) -> Self {
        let s = h.strength.clamp(0.0, 1.0);
        let reach = h.width.clamp(WIDTH_MIN, WIDTH_MAX) * 0.5;
        let nodes: Vec<f32> = h.kind.nodes().iter().map(|n| (n + h.rotation).rem_euclid(360.0)).collect();
        let (shift, chroma): (Vec<f32>, Vec<f32>) = (0..STEPS)
            .map(|i| {
                let hue = i as f32 * 360.0 / STEPS as f32;
                // nearest node and half the gap to the next node on the same side (the sector boundary)
                let Some((n, d)) = nodes.iter().map(|&n| (n, delta(hue, n))).min_by(|a, b| a.1.abs().total_cmp(&b.1.abs())) else {
                    return (0.0, 1.0);
                };
                let half = nodes
                    .iter()
                    .filter(|&&m| m != n)
                    .map(|&m| if d >= 0.0 { (m - n).rem_euclid(360.0) } else { (n - m).rem_euclid(360.0) } * 0.5)
                    .fold(180.0f32, f32::min);
                // the sector core (|d| ≤ r, three quarters of the way to the boundary) is compressed towards the node:
                // at strength 1 into the width (±width/2), hues keep their order; between r and the boundary the pull
                // fades out smoothly to 0, so the boundary hue stays and neighbouring sectors meet without a break
                let r = 0.75 * half;
                let target = reach.min(0.5 * r);
                let x = d.abs();
                let pull = if x <= r { x * (1.0 - target / r) } else { (r - target) * (1.0 - smoothstep(r, half, x)) };
                let between = smoothstep(r, half, x);
                (-d.signum() * s * pull, 1.0 - MUTE * s * between)
            })
            .unzip();
        Self { shift, chroma }
    }

    /// The two tables (shift in degrees, chroma factor), equally spaced over 0 … 360° (the GPU version).
    pub(crate) fn tables(&self) -> (&[f32], &[f32]) {
        (&self.shift, &self.chroma)
    }

    /// Chroma factor at hue `h` (degrees).
    #[inline]
    pub fn chroma_at(&self, h: f32) -> f32 {
        Self::lerp(&self.chroma, h)
    }

    #[inline]
    fn lerp(t: &[f32], h: f32) -> f32 {
        let x = h.rem_euclid(360.0) * STEPS as f32 / 360.0;
        let i = (x as usize).min(STEPS - 1);
        let f = x - i as f32;
        let j = (i + 1) % STEPS;
        t[i] + f * (t[j] - t[i])
    }

    /// Shift in degrees at hue `h` (degrees), linearly interpolated.
    #[inline]
    pub fn at(&self, h: f32) -> f32 {
        Self::lerp(&self.shift, h)
    }

    /// Hue whose pulled hue is `target` (the curve is monotonic): for drawing the photo's colours as they were before
    /// the harmony from a rendering that already contains it.
    pub fn invert(&self, target: f32) -> f32 {
        // bisection on the monotonic mapping h → h + shift(h), unwrapped around `target`
        let (mut lo, mut hi) = (target - 180.0, target + 180.0);
        for _ in 0..40 {
            let mid = 0.5 * (lo + hi);
            if mid + self.at(mid) < target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (0.5 * (lo + hi)).rem_euclid(360.0)
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Encoded sRGB → (Oklab L, chroma, hue in degrees).
#[inline]
pub fn lch(c: [f32; 3]) -> (f32, f32, f32) {
    let lab = crate::skin::to_oklab(c);
    (lab[0], lab[1].hypot(lab[2]), lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0))
}

/// Oklab L, chroma, hue (degrees) → encoded sRGB (not clipped).
#[inline]
pub fn from_lch(l: f32, c: f32, h: f32) -> [f32; 3] {
    let r = h.to_radians();
    crate::skin::from_oklab([l, c * r.cos(), c * r.sin()])
}

/// Harmony on one encoded sRGB colour; `hold` 0 … 1 holds the colour back (skin protection). Greys stay exact.
#[inline]
pub fn apply_pixel(c: [f32; 3], curve: &HueCurve, hold: f32) -> [f32; 3] {
    let (l, ch, h) = lch(c);
    let w = smoothstep(C_GREY, C_FULL, ch) * (1.0 - hold.clamp(0.0, 1.0));
    if w <= 0.0 {
        return c;
    }
    let dh = curve.at(h) * w;
    let k = 1.0 + (curve.chroma_at(h) - 1.0) * w;
    if dh == 0.0 && k == 1.0 {
        return c;
    }
    from_lch(l, ch * k, h + dh)
}

/// Applies the harmony to an encoded sRGB image (3 floats per pixel), in place. `skin_radius`: smoothing radius of the
/// skin weights in output pixels ([`crate::skin::smooth_radius`]).
pub fn apply(data: &mut [f32], w: usize, h: usize, hm: &Harmony, skin_radius: usize) {
    if !hm.active() || w == 0 || h == 0 {
        return;
    }
    let curve = HueCurve::new(hm);
    let hold: Vec<f32> = if hm.protect_skin {
        crate::skin::weight_map(w, h, skin_radius, |i| [data[i * 3], data[i * 3 + 1], data[i * 3 + 2]])
    } else {
        Vec::new()
    };
    data.par_chunks_mut(3).enumerate().for_each(|(i, p)| {
        let hold = hold.get(i).copied().unwrap_or(0.0);
        let o = apply_pixel([p[0], p[1], p[2]], &curve, hold);
        p.copy_from_slice(&o);
    });
}

/// Hue histogram of a photo for the harmony wheel and "Automatic": per bin of `360 / bins` degrees the share of the
/// chroma-weighted pixels and their mean chroma. Input: 8-bit encoded sRGB, subsampled to about `max_samples` pixels.
pub fn hue_histogram(rgb8: &[u8], bins: usize, max_samples: usize) -> Vec<(f32, f32)> {
    let n = rgb8.len() / 3;
    let step = (n / max_samples.max(1)).max(1);
    let mut wsum = vec![0f64; bins];
    let mut csum = vec![0f64; bins];
    let mut total = 0f64;
    for i in (0..n).step_by(step) {
        let c = [rgb8[i * 3], rgb8[i * 3 + 1], rgb8[i * 3 + 2]].map(|v| v as f32 / 255.0);
        let (_, ch, hue) = lch(c);
        let wt = smoothstep(C_GREY, C_FULL, ch) as f64;
        if wt <= 0.0 {
            continue;
        }
        let b = ((hue / 360.0 * bins as f32) as usize).min(bins - 1);
        wsum[b] += wt;
        csum[b] += wt * ch as f64;
        total += wt;
    }
    (0..bins).map(|b| if wsum[b] > 0.0 { ((wsum[b] / total.max(1e-9)) as f32, (csum[b] / wsum[b]) as f32) } else { (0.0, 0.0) }).collect()
}

/// Rotation (degrees, whole) at which the template bends the photo least: the nodes sit where the photo's colours
/// already are (smallest weighted squared distance of the hues to their nearest node; ties: the smaller rotation).
/// `hist`: [`hue_histogram`] (bin centres as hues, weight = share × chroma).
pub fn auto_rotation(kind: Kind, hist: &[(f32, f32)]) -> f32 {
    auto_rotation_nodes(kind.nodes(), hist)
}

/// [`auto_rotation`] for any set of node angles (relative to the rotation, degrees), e.g. the shape of the colour
/// grading points.
pub fn auto_rotation_nodes(nodes: &[f32], hist: &[(f32, f32)]) -> f32 {
    if nodes.is_empty() || hist.is_empty() {
        return 0.0;
    }
    let bins = hist.len();
    let mut best = (f64::MAX, 0.0f32);
    for r in 0..360 {
        let r = r as f32;
        let mut cost = 0f64;
        for (b, &(share, chroma)) in hist.iter().enumerate() {
            if share <= 0.0 {
                continue;
            }
            let hue = (b as f32 + 0.5) * 360.0 / bins as f32;
            let d = nodes.iter().map(|n| delta(hue, n + r).abs()).fold(f32::MAX, f32::min);
            cost += (share * chroma) as f64 * (d * d) as f64;
        }
        if cost < best.0 - 1e-12 {
            best = (cost, r);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hm(kind: Kind, rotation: f32) -> Harmony {
        Harmony { kind, rotation, strength: 1.0, width: 40.0, protect_skin: false }
    }

    /// Hue of the nearest node after the pull: each hue moves towards its nearest node, never past it.
    #[test]
    fn hues_move_to_nearest_node() {
        for kind in Kind::ALL {
            for rot in [0.0, 37.0, 200.0] {
                let h = hm(kind, rot);
                let c = HueCurve::new(&h);
                for i in 0..360 {
                    let hue = i as f32;
                    let (nearest, d) = kind.nodes().iter().map(|n| (n + rot, delta(hue, n + rot))).min_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap();
                    let moved = delta(hue + c.at(hue), nearest);
                    assert!(moved.abs() <= d.abs() + 0.6, "{kind:?} rot {rot} hue {hue}: {d} → {moved}");
                    // pulled towards the node (not away) whenever the hue is clearly inside its sector
                    if d.abs() > 2.0 && d.abs() < 7.0 {
                        assert!(moved.abs() < d.abs(), "{kind:?} rot {rot} hue {hue}: {d} → {moved}");
                    }
                }
            }
        }
    }

    /// The mapping hue → new hue keeps the order of hues (no inversions, no hard sector boundaries).
    #[test]
    fn mapping_is_monotonic_and_continuous() {
        for kind in Kind::ALL {
            for width in [WIDTH_MIN, WIDTH_DEFAULT, WIDTH_MAX] {
                let c = HueCurve::new(&Harmony { width, ..hm(kind, 15.0) });
                let mut prev = c.at(0.0);
                for i in 1..=3600 {
                    let hue = i as f32 / 10.0;
                    let s = c.at(hue);
                    assert!(0.1 + s - prev > -1e-3, "{kind:?} w {width} at {hue}");
                    assert!((s - prev).abs() < 1.0, "{kind:?} w {width} jump at {hue}");
                    prev = s;
                }
            }
        }
    }

    /// Strength 1 compresses the sector core into the width; the default strength pulls clearly.
    #[test]
    fn pull_is_strong() {
        // complementary: boundary at 90°, core ±67.5° compressed into ±20° at strength 1
        let c = HueCurve::new(&hm(Kind::Complementary, 0.0));
        for d in [-67.0f32, -40.0, 10.0, 45.0, 67.0] {
            assert!((d + c.at(d)).abs() <= 20.0 * d.abs() / 67.5 + 0.1, "{d} → {}", d + c.at(d));
        }
        let c = HueCurve::new(&Harmony { strength: STRENGTH_DEFAULT, ..hm(Kind::Complementary, 0.0) });
        let to = 45.0 + c.at(45.0);
        assert!((to - 45.0 * (0.4 + 0.6 * 20.0 / 67.5)).abs() < 0.1, "{to}");
        // colours between the sectors are muted, the nodes keep their chroma
        assert_eq!(c.chroma_at(0.0), 1.0);
        assert!(c.chroma_at(90.0) < 0.85);
    }

    #[test]
    fn nodes_and_greys_stay() {
        let h = hm(Kind::Triad, 30.0);
        let c = HueCurve::new(&h);
        for n in [30.0, 150.0, 270.0] {
            assert!(c.at(n).abs() < 0.05);
        }
        for g in [0.0, 0.18, 0.5, 1.0] {
            assert_eq!(apply_pixel([g, g, g], &c, 0.0), [g, g, g]);
        }
        // off: the image is untouched
        let mut d = vec![0.8, 0.2, 0.1, 0.1, 0.5, 0.9];
        let before = d.clone();
        apply(&mut d, 2, 1, &Harmony::default(), 1);
        assert_eq!(d, before);
    }

    #[test]
    fn skin_protection_holds_skin_tones() {
        // a skin-tone patch (Oklab hue ≈ 60°) next to a green patch; a complementary template on blue/orange moves both
        let skin = [0.85, 0.62, 0.50];
        let (_, _, sh) = lch(skin);
        assert!(crate::skin::weight_and_guide(skin).0 > 0.9, "patch is a skin tone");
        // a colour 15° off the template's second node
        let green = from_lch(0.6, 0.1, sh + 20.0 + 180.0 + 15.0);
        let (w, h) = (32, 16);
        let img: Vec<f32> = (0..w * h).flat_map(|i| if i % w < w / 2 { skin } else { green }).collect();
        let shifted = |protect: bool| {
            let mut d = img.clone();
            apply(&mut d, w, h, &Harmony { protect_skin: protect, ..hm(Kind::Complementary, sh + 20.0) }, 1);
            d
        };
        let hue_at = |d: &[f32], x: usize| lch([d[(8 * w + x) * 3], d[(8 * w + x) * 3 + 1], d[(8 * w + x) * 3 + 2]]).2;
        let (free, held) = (shifted(false), shifted(true));
        assert!(delta(hue_at(&free, 4), sh).abs() > 5.0, "skin moves without protection");
        assert!(delta(hue_at(&held, 4), sh).abs() < 0.5, "skin held: {}", delta(hue_at(&held, 4), sh));
        // the rest of the image is pulled the same either way
        let gh = lch(green).2;
        assert!(delta(hue_at(&held, 28), gh).abs() > 2.0);
        assert!((hue_at(&held, 28) - hue_at(&free, 28)).abs() < 1e-3);
    }

    #[test]
    fn automatic_finds_the_photos_hues() {
        // two colours 180° apart: a complementary template lands on them
        let mut hist = vec![(0.0f32, 0.0f32); 72];
        hist[10] = (0.6, 0.1); // 52.5°
        hist[46] = (0.4, 0.1); // 232.5°
        let r = auto_rotation(Kind::Complementary, &hist);
        assert!(delta(r, 52.5).abs() <= 1.0 || delta(r, 232.5).abs() <= 1.0, "{r}");
        // analogous: the centre node sits on the weighted middle of a cluster
        let mut hist = vec![(0.0f32, 0.0f32); 72];
        hist[20] = (0.5, 0.1); // 102.5°
        hist[24] = (0.5, 0.1); // 122.5°
        let r = auto_rotation(Kind::Analogous, &hist);
        for hue in [102.5, 122.5] {
            let d = Kind::Analogous.nodes().iter().map(|n| delta(hue, n + r).abs()).fold(f32::MAX, f32::min);
            assert!(d <= 6.0, "{r}: {hue} {d}");
        }
    }

    #[test]
    fn invert_undoes_the_curve() {
        let c = HueCurve::new(&Harmony { strength: 0.8, ..hm(Kind::SplitComplementary, 80.0) });
        for i in 0..36 {
            let h = i as f32 * 10.0 + 3.0;
            let back = c.invert(h + c.at(h));
            assert!(delta(back, h).abs() < 0.2, "{h} → {back}");
        }
    }

    #[test]
    fn stored_only_when_set() {
        assert!(Harmony::default().is_default());
        let j = serde_json::to_string(&Harmony { kind: Kind::Triad, ..Harmony::default() }).unwrap();
        assert!(j.contains("\"triad\"") && !j.contains("protectSkin"), "{j}");
        let back: Harmony = serde_json::from_str(r#"{"kind":"square"}"#).unwrap();
        assert_eq!(back, Harmony { kind: Kind::Square, ..Harmony::default() });
    }
}
