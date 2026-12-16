//! The look "Foveon 2003" in its slim form for Merrill and Quattro cameras ([`crate::RenderVariant::Foveon2003`]): three
//! pixel steps in the output stage, before the tone curve, on the linear colour values:
//!
//! 1. warmth: a shifted white point (per channel gains; a mid grey moves by a* +0.8, b* +2.2 at the same brightness),
//! 2. colour separation: chroma of red, violet and green hues raised (CIELAB hue windows, less for saturated colours),
//! 3. green correction (Merrill only): where green lies above red, green is raised in the cube-root domain of a wide
//!    colour space, so grass and leaves get fuller.
//!
//! Only the output stage takes part: the base of the photo and its disk cache are untouched, and with the intensity at
//! 0 the output is the standard's bit for bit ([`Look::for_photo`] gives `None`). The Classic cameras read the same
//! variant as a different, complete chain ([`crate::classic_new`]), which takes the warmth and the colour separation
//! on top, in its output stage ([`classic_warm_gains`], [`classic_separation`]). The numbers come from a measured comparison on
//! three photos, where the steps were done on the finished picture; here they
//! act before the tone curve, which carries a change on the linear values over the tones unevenly. So the warmth gains
//! work with an exponent that depends on the brightness and the green correction has a larger weight (calibrated so that
//! the pictures differ from the finished-picture version by ΔE00 0.15 (Quattro) to 0.4 (Merrill) on average).
//! The graphics card runs the same steps (`sigma_out_gpu.wgsl`, `foveon_2003_px`), fed by [`Look::pack`].

use crate::{Calibration, RenderVariant, Settings, View};

/// Channel gains of the warmth step at full intensity: a mid grey (Y 0.18) lands at a* +0.8, b* +2.2 with its
/// luminance unchanged (least squares on linear sRGB values).
const WARM_GAINS: [f32; 3] = [1.057_369_4, 0.989_552_4, 0.934_473_45];

/// The same for linear Adobe RGB.
const WARM_GAINS_ADOBE: [f32; 3] = [1.038_052_6, 0.989_552_6, 0.936_741_06];

/// Hue windows of the colour separation (CIELAB hue angle in degrees): red, violet, green, each ±[`WINDOW`] wide with a
/// raised-cosine profile.
pub(crate) const HUE_CENTRES: [f32; 3] = [30.0, 320.0, 140.0];
pub(crate) const WINDOW: f32 = 35.0;
/// Chroma at which the separation has fallen to half: saturated colours are raised less, so they do not clip.
pub(crate) const TAPER: f32 = 70.0;
/// Chroma gain of the three windows at full intensity: Merrill red, violet, green.
const SEPARATION_MERRILL: [f32; 3] = [0.12, 0.12, 0.12];
/// Quattro: green is already full, it gets half.
const SEPARATION_QUATTRO: [f32; 3] = [0.12, 0.12, 0.06];
/// Classic: the chain has no edge-guided colour smoothing, so the colour is already fuller; the same gains as Merrill.
const SEPARATION_CLASSIC: [f32; 3] = [0.12, 0.12, 0.12];
/// Exponent of the warmth gains, `base + highlight · √Y` with Y the brightness of the linear value (0 … 1): the tone curve does not carry a
/// factor on the linear values through evenly (calibrated against the same step done on the finished picture: Merrill
/// and Quattro have different curves).
const WARM_MERRILL: (f32, f32) = (0.7, 1.3);
const WARM_QUATTRO: (f32, f32) = (0.6, 0.0);
/// Weight of the green correction at full intensity (Merrill): the green root code rises by `min(d, 200) · d · w`, with
/// `d` the root-code distance of green above red (4096 codes = 1). 40 instead of the 16 of the finished picture: before
/// the tone curve the green–red distances are smaller (calibrated, see the module description).
const GREEN_WEIGHT: f32 = 40.0 / 16384.0;
/// Root codes per unit and the clamp of the correction.
const ROOT_CODES: f32 = 4096.0;
const GREEN_LIMIT: f32 = 200.0;
/// Offset of the cube-root domain (the toe of the tables the correction was measured on).
const ROOT_OFFSET: f32 = 0.008;

/// linear sRGB → the wide colour space of the green correction (and back); only the green row/column is needed
const TO_WIDE: [[f32; 3]; 2] = [[0.529_343_4, 0.330_190_07, 0.140_571_55], [0.098_351_33, 0.873_393_4, 0.028_148_43]];
/// the column of green in the matrix from the wide colour space back to linear sRGB
const GREEN_BACK: [f32; 3] = [-0.727_685_45, 1.231_842_8, -0.153_279_66];

/// linear Adobe RGB ↔ XYZ (D65), for the Classic output stage in that colour space
const TO_XYZ_ADOBE: [[f32; 3]; 3] = [[0.576_730_9, 0.185_554, 0.188_185_2], [0.297_376_9, 0.627_349_1, 0.075_274_1], [0.027_034_3, 0.070_687_2, 0.991_108_5]];
const FROM_XYZ_ADOBE: [[f32; 3]; 3] = [[2.041_369, -0.564_946_5, -0.344_694_5], [-0.969_266_1, 1.876_010_9, 0.041_556], [0.013_447_3, -0.118_389_7, 1.015_409_6]];

/// linear sRGB ↔ XYZ (D65) and the white of CIELAB
const TO_XYZ: [[f32; 3]; 3] = [[0.412_456_4, 0.357_576_1, 0.180_437_5], [0.212_672_9, 0.715_152_2, 0.072_175], [0.019_333_9, 0.119_192, 0.950_304_1]];
const FROM_XYZ: [[f32; 3]; 3] = [[3.240_454_8, -1.537_138_9, -0.498_531_55], [-0.969_266_4, 1.876_010_9, 0.041_556_08], [0.055_643_42, -0.204_025_85, 1.057_225_2]];
const WHITE: [f32; 3] = [0.950_47, 1.0, 1.088_83];

/// Classic cameras: channel gains of the warmth on the linear output values (the white point shift of [`WARM_GAINS`]
/// as it lies in the output colour space: a mid grey moves by a* +0.8, b* +2.2 at the same brightness), at intensity
/// `t` (0 … 1; 0 gives all ones).
pub(crate) fn classic_warm_gains(adobe: bool, t: f32) -> [f64; 3] {
    let gains = if adobe { WARM_GAINS_ADOBE } else { WARM_GAINS };
    gains.map(|g| f64::from(1.0 + t * (g - 1.0)))
}

/// Classic cameras: chroma gains of the red, violet and green windows at intensity `t` (all zero at 0).
pub(crate) fn classic_separation(t: f32) -> [f32; 3] {
    SEPARATION_CLASSIC.map(|g| g * t)
}

/// What the look does to one photo (parameters at its intensity), see the module description.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    gains: [f32; 3],
    /// the gains work with the exponent `warm_base + warm_highlight · √Y` (Y = relative brightness): see [`WARM_MERRILL`]
    warm_base: f32,
    warm_highlight: f32,
    /// chroma gains of the red, violet and green windows
    separation: [f32; 3],
    /// weight of the green correction; 0 = off (Quattro)
    green: f32,
}

/// Number of values [`Look::pack`] gives.
pub(crate) const PACKED: usize = 9;

impl Look {
    /// The look of this photo at this intensity (`profile_amount`), or `None` when it does not apply: another variant, a
    /// Classic camera (own chain), black and white, the scene-linear rendering, the sensor views, or intensity 0.
    pub fn for_photo(cal: &Calibration, s: &Settings) -> Option<Look> {
        if s.variant != RenderVariant::Foveon2003 || cal.is_classic() || s.monochrome || s.is_linear() || s.view != View::Developed {
            return None;
        }
        Some(Self::at(cal.is_quattro(), s.profile_amount.clamp(0.0, 1.0))).filter(|l| !l.is_neutral())
    }

    /// The look of a camera class at intensity `t` (0 … 1; at 0 nothing changes).
    pub fn at(quattro: bool, t: f32) -> Look {
        let separation = if quattro { SEPARATION_QUATTRO } else { SEPARATION_MERRILL };
        let (base, highlight) = if quattro { WARM_QUATTRO } else { WARM_MERRILL };
        Look { gains: WARM_GAINS.map(|g| 1.0 + t * (g - 1.0)), warm_base: base, warm_highlight: highlight, separation: separation.map(|g| g * t), green: if quattro { 0.0 } else { GREEN_WEIGHT * t } }
    }

    /// Does the look change anything?
    pub fn is_neutral(&self) -> bool {
        *self == Look::at(false, 0.0) || *self == Look::at(true, 0.0)
    }

    /// The values for the card: gains (3), chroma gains (3), green weight.
    pub(crate) fn pack(&self) -> [f32; PACKED] {
        [self.gains[0], self.gains[1], self.gains[2], self.separation[0], self.separation[1], self.separation[2], self.green, self.warm_base, self.warm_highlight]
    }

    /// One pixel of linear colour values (counts; `white` is the value of white). Values below 0 (outside the colour
    /// space) only get the warmth: the hue steps need a real colour.
    #[inline]
    pub fn pixel(&self, rgb: [f32; 3], white: f32) -> [f32; 3] {
        let inv = 1.0 / white;
        let x0 = rgb.map(|v| v * inv);
        // the gains act on the linear values before the tone curve; the curve spreads them over the tones unevenly (it
        // is steeper in the shadows and flatter towards white), so their exponent grows with the brightness
        let y = (0.2126 * x0[0] + 0.7152 * x0[1] + 0.0722 * x0[2]).clamp(0.0, 1.2);
        let e = self.warm_base + self.warm_highlight * y.sqrt();
        let mut x = [x0[0] * self.gains[0].powf(e), x0[1] * self.gains[1].powf(e), x0[2] * self.gains[2].powf(e)];
        if x.iter().all(|v| *v >= 0.0) {
            if self.separation.iter().any(|g| *g != 0.0) {
                x = separate(x, &self.separation);
            }
            if self.green != 0.0 {
                x = raise_green(x, self.green);
            }
        }
        x.map(|v| v * white)
    }
}

/// Hue-selective chroma gain in CIELAB: `C' = C · (1 + Σ gᵢ · wᵢ(h) / (1 + (C / TAPER)²))`; lightness and hue stay.
#[inline]
fn separate(x: [f32; 3], gain: &[f32; 3]) -> [f32; 3] {
    separate_in(x, gain, &TO_XYZ, &FROM_XYZ)
}

/// [`separate`] for linear values of the colour space with these matrices to and from XYZ (D65).
#[inline]
fn separate_in(x: [f32; 3], gain: &[f32; 3], to_xyz: &[[f32; 3]; 3], from_xyz: &[[f32; 3]; 3]) -> [f32; 3] {
    let xyz: [f32; 3] = std::array::from_fn(|i| (to_xyz[i][0] * x[0] + to_xyz[i][1] * x[1] + to_xyz[i][2] * x[2]) / WHITE[i]);
    let (fx, fy, fz) = (lab_f(xyz[0]), lab_f(xyz[1]), lab_f(xyz[2]));
    let (a, b) = (500.0 * (fx - fy), 200.0 * (fy - fz));
    let chroma = a.hypot(b);
    if chroma < 1e-4 {
        return x;
    }
    let hue = b.atan2(a).to_degrees().rem_euclid(360.0);
    let weight: f32 = (0..3).map(|i| gain[i] * window(hue - HUE_CENTRES[i])).sum();
    let k = 1.0 + weight / (1.0 + (chroma / TAPER) * (chroma / TAPER));
    let (fx2, fz2) = (fy + (fx - fy) * k, fy - (fy - fz) * k);
    let xyz2 = [lab_f_inverse(fx2) * WHITE[0], lab_f_inverse(fy) * WHITE[1], lab_f_inverse(fz2) * WHITE[2]];
    std::array::from_fn(|i| from_xyz[i][0] * xyz2[0] + from_xyz[i][1] * xyz2[1] + from_xyz[i][2] * xyz2[2])
}

/// The colour separation of the Classic output stage on one pixel of linear output values (4096 = 1.0, as the matrix
/// of the output step gives them; may lie outside 0 … 4096): colours outside the colour space (a channel below 0)
/// stay as they are. `adobe`: the values are linear Adobe RGB instead of sRGB.
#[inline]
pub(crate) fn classic_separate_pixel(v: [i32; 3], gain: &[f32; 3], adobe: bool) -> [i32; 3] {
    let x = v.map(|c| c as f32 / 4096.0);
    if x.iter().any(|c| *c < 0.0) {
        return v;
    }
    let y = if adobe { separate_in(x, gain, &TO_XYZ_ADOBE, &FROM_XYZ_ADOBE) } else { separate(x, gain) };
    y.map(|c| (c * 4096.0 + 0.5).floor() as i32)
}

/// Raised-cosine window of ±[`WINDOW`] degrees around 0 for an angle difference in degrees.
#[inline]
fn window(delta: f32) -> f32 {
    let d = ((delta + 180.0).rem_euclid(360.0) - 180.0).abs();
    if d < WINDOW { 0.5 + 0.5 * (std::f32::consts::PI * d / WINDOW).cos() } else { 0.0 }
}

#[inline]
fn lab_f(t: f32) -> f32 {
    if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 }
}

#[inline]
fn lab_f_inverse(f: f32) -> f32 {
    if f > 6.0 / 29.0 { f * f * f } else { 3.0 * (6.0 / 29.0) * (6.0 / 29.0) * (f - 4.0 / 29.0) }
}

/// Green correction (Merrill): in the cube-root domain of the wide colour space the green code rises where it lies
/// above red, by `min(d, 200) · d · w` codes.
#[inline]
fn raise_green(x: [f32; 3], weight: f32) -> [f32; 3] {
    let wide = |row: &[f32; 3]| row[0] * x[0] + row[1] * x[1] + row[2] * x[2];
    let (red, green) = (wide(&TO_WIDE[0]), wide(&TO_WIDE[1]));
    let (r_root, g_root) = ((red.max(-ROOT_OFFSET) + ROOT_OFFSET).cbrt(), (green.max(-ROOT_OFFSET) + ROOT_OFFSET).cbrt());
    let d = (g_root - r_root) * ROOT_CODES;
    if d <= 0.0 {
        return x;
    }
    let raised = g_root + d.min(GREEN_LIMIT) * d * weight / ROOT_CODES;
    let delta = raised * raised * raised - ROOT_OFFSET - green;
    [x[0] + GREEN_BACK[0] * delta, x[1] + GREEN_BACK[1] * delta, x[2] + GREEN_BACK[2] * delta]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab(x: [f32; 3]) -> [f32; 3] {
        let xyz: [f32; 3] = std::array::from_fn(|i| (TO_XYZ[i][0] * x[0] + TO_XYZ[i][1] * x[1] + TO_XYZ[i][2] * x[2]) / WHITE[i]);
        let (fx, fy, fz) = (lab_f(xyz[0]), lab_f(xyz[1]), lab_f(xyz[2]));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }

    #[test]
    fn a_mid_grey_moves_by_the_white_point_shift() {
        // on a finished picture the gains act as they are (exponent 1)
        let l = Look { warm_base: 1.0, warm_highlight: 0.0, ..Look::at(true, 1.0) };
        let grey = l.pixel([0.18; 3], 1.0);
        let (before, after) = (lab([0.18; 3]), lab(grey));
        assert!((after[1] - before[1] - 0.8).abs() < 0.1, "a* {}", after[1] - before[1]);
        assert!((after[2] - before[2] - 2.2).abs() < 0.1, "b* {}", after[2] - before[2]);
        assert!((after[0] - before[0]).abs() < 0.1, "luminance {}", after[0] - before[0]);
        // the white scales with it: the same grey at another value of white gives the same relative colour
        let scaled = l.pixel([0.18 * 4095.0; 3], 4095.0);
        assert!(scaled.iter().zip(&grey).all(|(a, b)| (a / 4095.0 - b).abs() < 1e-5));
    }

    #[test]
    fn the_warmth_grows_towards_the_bright_tones() {
        let b_shift = |y: f32| {
            let l = Look::at(false, 1.0);
            let (a, b) = (lab([y; 3]), lab(l.pixel([y; 3], 1.0)));
            b[2] - a[2]
        };
        assert!(b_shift(0.05) > 0.0 && b_shift(0.6) > b_shift(0.05) * 1.5, "{} {}", b_shift(0.05), b_shift(0.6));
    }

    #[test]
    fn intensity_zero_is_the_standard() {
        let neutral = Look::at(false, 0.0);
        assert!(neutral.is_neutral() && Look::at(true, 0.0).is_neutral() && !Look::at(false, 0.5).is_neutral());
        for px in [[0.2, 0.5, 0.1], [0.9, 0.3, 0.05], [0.0, 0.0, 0.0], [0.4, 0.4, 0.4]] {
            let out = neutral.pixel(px, 1.0);
            assert!(out.iter().zip(&px).all(|(a, b)| (a - b).abs() < 2e-6), "{px:?} -> {out:?}");
        }
    }

    #[test]
    fn the_intensity_scales_every_part_linearly() {
        let (full, half) = (Look::at(false, 1.0), Look::at(false, 0.5));
        assert!((half.gains[0] - (1.0 + 0.5 * (full.gains[0] - 1.0))).abs() < 1e-6 && half.warm_base == full.warm_base);
        assert!((half.separation[2] - 0.5 * full.separation[2]).abs() < 1e-6 && (half.green - 0.5 * full.green).abs() < 1e-9);
        assert_eq!(Look::at(false, 1.0).pack().len(), PACKED);
    }

    #[test]
    fn quattro_has_less_green_separation_and_no_green_correction() {
        let (m, q) = (Look::at(false, 1.0), Look::at(true, 1.0));
        assert_eq!(m.separation, [0.12, 0.12, 0.12]);
        assert_eq!(q.separation, [0.12, 0.12, 0.06]);
        assert!(m.green > 0.0 && q.green == 0.0);
    }

    #[test]
    fn the_green_correction_acts_only_where_green_is_above_red() {
        let only_green = |x: [f32; 3]| Look { separation: [0.0; 3], green: GREEN_WEIGHT, ..Look::at(false, 0.0) }.pixel(x, 1.0);
        // red above green (orange, skin) and greys stay as they are
        for px in [[0.6, 0.3, 0.1], [0.5, 0.5, 0.5], [0.5, 0.4, 0.4]] {
            assert_eq!(only_green(px), px, "{px:?}");
        }
        // green above red: green rises, the others do not fall
        let px = [0.1, 0.4, 0.1];
        let out = only_green(px);
        assert!(out[1] > px[1] * 1.05, "{out:?}");
        // the effect grows with the distance and is capped at 200 root codes
        let rise = |g: f32| only_green([0.1, g, 0.1])[1] / g;
        assert!(rise(0.2) > 1.0 && rise(0.4) > rise(0.2));
    }

    #[test]
    fn the_separation_is_continuous_at_the_window_edges_and_leaves_grey_alone() {
        assert!(window(WINDOW + 0.001) == 0.0 && window(WINDOW - 0.001) < 1e-4 && (window(0.0) - 1.0).abs() < 1e-6);
        assert!((window(-WINDOW + 0.001)).abs() < 1e-4 && window(360.0 - 10.0) == window(-10.0));
        let l = Look { separation: [0.12; 3], green: 0.0, ..Look::at(false, 0.0) };
        for g in [0.0, 0.05, 0.5, 1.0] {
            let out = l.pixel([g; 3], 1.0);
            assert!(out.iter().all(|v| (v - g).abs() < 1e-5), "{g} -> {out:?}");
        }
        // a red is more chromatic afterwards, with the lightness unchanged
        let red = [0.5, 0.15, 0.12];
        let out = l.pixel(red, 1.0);
        let (a, b) = (lab(red), lab(out));
        assert!(b[1].hypot(b[2]) > a[1].hypot(a[2]) * 1.03 && (a[0] - b[0]).abs() < 0.05, "{a:?} {b:?}");
        // saturated colours are raised less (taper)
        let gain = |c: [f32; 3]| { let (a, b) = (lab(c), lab(l.pixel(c, 1.0))); b[1].hypot(b[2]) / a[1].hypot(a[2]) };
        assert!(gain([0.5, 0.3, 0.27]) > gain([0.6, 0.02, 0.01]));
    }

    #[test]
    fn colours_outside_the_colour_space_only_get_the_warmth() {
        let l = Look { warm_base: 1.0, warm_highlight: 0.0, ..Look::at(false, 1.0) };
        let out = l.pixel([0.5, -0.02, 0.1], 1.0);
        assert!((out[0] - 0.5 * l.gains[0]).abs() < 1e-6 && (out[1] + 0.02 * l.gains[1]).abs() < 1e-6);
    }
}
