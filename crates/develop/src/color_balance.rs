//! Colour grading kernel of process 2: luminance masks around a middle-grey fulcrum, lift (shadows), power (midtones)
//! and gain (highlights) in a cone-based grading RGB, perceptual saturation and brilliance per tonal range and a soft
//! gamut limit at constant hue.
//!
//! Origin: "color balance rgb" of **darktable** (`src/iop/colorbalancergb.c`: `opacity_masks`, `commit_params`,
//! `process` with the darktable UCS saturation formula; Filmlight Yrg helpers from
//! `src/common/colorspaces_inline_conversions.h`), master, commit 974510a7 (2026-11-29), license
//! **GPL-3.0-or-later**, Copyright (C) darktable developers (module by Aurélien Pierre).
//! Changes: Rust; works on display-referred linear sRGB in graineo's look stage (white fulcrum = display white, no
//! global offset, no chroma/vibrance/contrast sliders); the three colour wheels (hue, strength), balance, brilliance,
//! saturation and transition of graineo map onto the module's parameters as documented at [`Grade::new`]; the wheel
//! hues are mapped so the tint has the hue the wheel shows ([`wheel_angle`]); with neutral fine sliders only colours
//! pushed out of the gamut go through the perceptual soft limit; one 3D table per slider state.

use crate::ucs;
use crate::Settings;

/// CIE XYZ D65 → CIE 2006 LMS (Kirk 2019).
const XYZ_TO_LMS: [[f32; 3]; 3] = [[0.257085, 0.859943, -0.031061], [-0.394427, 1.175800, 0.106423], [0.064856, -0.076250, 0.559067]];
const LMS_TO_XYZ: [[f32; 3]; 3] = [[1.80794659, -1.29971660, 0.34785879], [0.61783960, 0.39595453, -0.04104687], [-0.12546960, 0.20478038, 1.74274183]];
/// Filmlight grading RGB ↔ LMS.
const GRADING_TO_LMS: [[f32; 3]; 3] = [[0.95, 0.38, 0.0], [0.05, 0.62, 0.03], [0.0, 0.0, 0.97]];
const LMS_TO_GRADING: [[f32; 3]; 3] = [[1.08771930, -0.66666667, 0.02061856], [-0.0877193, 1.66666667, -0.05154639], [0.0, 0.0, 1.03092784]];
const D65_R: f32 = 0.21902143;
const D65_G: f32 = 0.54371398;
/// Filmlight Yrg puts red at 330°; the wheels put it at 0° (fallback of [`wheel_angle`]).
const ANGLE_SHIFT: f32 = -30.0;
/// Wheel strength 1 → chroma of the lift, power and gain colour (fitted per wheel against the legacy grading on a grey
/// ramp, see `tests::strength_matches_legacy`; power and gain act on more of the ramp than lift).
const CHROMA: [f32; 3] = [0.25, 0.060, 0.081];
/// Exponent that puts middle grey at 50 % of the mask axis.
const MASK_GAMMA: f32 = 0.4101205819200422;

#[inline]
fn lms_to_yrg(lms: [f32; 3]) -> [f32; 3] {
    let y = 0.68990272 * lms[0] + 0.34832189 * lms[1];
    let a = lms[0] + lms[1] + lms[2];
    let l = if a == 0.0 { [0.0; 3] } else { lms.map(|v| v / a) };
    let rgb = ucs::mulv(&LMS_TO_GRADING, l);
    [y, rgb[0], rgb[1]]
}

#[inline]
fn yrg_to_lms(yrg: [f32; 3]) -> [f32; 3] {
    let rgb = [yrg[1], yrg[2], 1.0 - yrg[1] - yrg[2]];
    let l = ucs::mulv(&GRADING_TO_LMS, rgb);
    let d = 0.68990272 * l[0] + 0.34832189 * l[1];
    let a = if d == 0.0 { 0.0 } else { yrg[0] / d };
    l.map(|v| v * a)
}

/// Grading RGB of a colour with luminance 1, chroma `c` and hue `h` (radians, Yrg).
fn ych_to_grading(c: f32, h: f32) -> [f32; 3] {
    let yrg = [1.0, c * h.cos() + D65_R, c * h.sin() + D65_G];
    ucs::mulv(&LMS_TO_GRADING, yrg_to_lms(yrg))
}

/// Opacities of shadows, midtones and highlights for the mask value `x` (luminance^MASK_GAMMA).
#[inline]
fn opacities(x: f32, sw: f32, hw: f32, mw: f32, fulcrum: f32) -> [f32; 3] {
    let off = x - fulcrum;
    let norm = off / fulcrum;
    let alpha = 1.0 / (1.0 + (norm * sw).exp());
    let beta = 1.0 / (1.0 + (-norm * hw).exp());
    let gamma = (-off * off * mw / 4.0).exp() * (1.0 - alpha).powi(2) * (1.0 - beta).powi(2) * 8.0;
    [alpha, gamma, beta]
}

/// How a wheel acts on grey: as a factor (lift, gain) or as an exponent (power).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    /// process 2: a factor, calibrated on one grey for all three wheels
    Mult,
    /// process 3: lift, power and gain, each calibrated on the grey of its own range ([`PROBE`])
    Lift,
    Power,
    Gain,
}

impl Op {
    /// Linear grey the hue is calibrated on.
    fn grey(self) -> f32 {
        match self {
            Op::Mult => 0.2,
            Op::Lift => graineo_color::srgb_decode(PROBE[0]),
            Op::Power => graineo_color::srgb_decode(PROBE[1]),
            Op::Gain => graineo_color::srgb_decode(PROBE[2]),
        }
    }
}

/// HSV hue (degrees, of the encoded values) of the tint that a gain at Yrg angle `a` (radians) gives a mid grey
/// (process 2, one table for all three wheels).
fn tint_hue_op(op: Op, a: f32) -> f32 {
    crate::look::rgb_to_hsv(tint_rgb(op, a, 0.03)).0
}

/// Oklab hue (degrees) of the tint that a wheel colour at Yrg angle `a` and chroma `c` gives the grey of `op`.
fn tint_ok(op: Op, a: f32, c: f32) -> f32 {
    let lab = crate::skin::to_oklab(tint_rgb(op, a, c));
    let grey = crate::skin::to_oklab([graineo_color::srgb_encode(op.grey()); 3]);
    (lab[2] - grey[2]).atan2(lab[1] - grey[1]).to_degrees().rem_euclid(360.0)
}

/// The grey of `op` tinted by a wheel colour at Yrg angle `a` and chroma `c`, as a factor (lift, gain) or as the power
/// the midtones use; encoded.
fn tint_rgb(op: Op, a: f32, c: f32) -> [f32; 3] {
    let norm = ych_to_grading(0.0, 0.0);
    let v = ych_to_grading(c, a);
    let grey = ucs::mulv(&LMS_TO_GRADING, ucs::mulv(&XYZ_TO_LMS, ucs::mulv(&ucs::SRGB_TO_XYZ, [op.grey(); 3])));
    let g: [f32; 3] = match op {
        Op::Power => std::array::from_fn(|c| ucs::fpow(grey[c], 1.0 / (1.0 + v[c] - norm[c]))),
        _ => std::array::from_fn(|c| grey[c] * (1.0 + v[c] - norm[c])),
    };
    let rgb = ucs::mulv(&ucs::XYZ_TO_SRGB, ucs::mulv(&LMS_TO_XYZ, ucs::mulv(&GRADING_TO_LMS, g)));
    rgb.map(|x| graineo_color::srgb_encode(x.max(0.0)))
}

/// Yrg angle (radians) for a wheel hue (HSV degrees, as the wheels are painted): the angle whose tint on a mid grey has
/// exactly that hue. darktable's wheels are painted in Yrg itself (its fixed 30° shift is only right for red); graineo's
/// show HSV hues, so the angle is looked up from a table of measured tints. (Process 2; process 3: [`wheel_angle_p3`].)
fn wheel_angle(hue: f32) -> f32 {
    static MULT: std::sync::OnceLock<Vec<(f32, f32)>> = std::sync::OnceLock::new();
    let t = MULT.get_or_init(|| (0..720).map(|i| ((i as f32 * 0.5).to_radians(), tint_hue_op(Op::Mult, (i as f32 * 0.5).to_radians()))).collect());
    lookup(t, hue.rem_euclid(360.0), (hue + ANGLE_SHIFT).to_radians())
}

/// Angle (radians) of table `t` (angle, hue) whose hue is `h`, linear between neighbouring samples; `fallback` if none.
fn lookup(t: &[(f32, f32)], h: f32, fallback: f32) -> f32 {
    let d = |x: f32| ((x - h + 540.0).rem_euclid(360.0) - 180.0).abs();
    let (mut best, mut err) = (fallback, f32::MAX);
    for i in 0..t.len() {
        let (a0, h0) = t[i];
        let (a1, h1) = t[(i + 1) % t.len()];
        // linear between neighbouring samples where the hue crosses
        let dh = (h1 - h0 + 540.0).rem_euclid(360.0) - 180.0;
        let x = (h - h0 + 540.0).rem_euclid(360.0) - 180.0;
        if dh.abs() > 1e-6 && (0.0..=1.0).contains(&(x / dh)) {
            let span = (a1 - a0).rem_euclid(std::f32::consts::TAU);
            return a0 + x / dh * span;
        }
        if d(h0) < err {
            err = d(h0);
            best = a0;
        }
    }
    best
}

/// Strengths at which the process-3 tables are measured (the hue of a tint drifts a little with its chroma).
const P3_STRENGTHS: [f32; 6] = [0.05, 0.15, 0.3, 0.5, 0.75, 1.0];

/// Process 3: Yrg angle (radians) for wheel hue `hue` at strength `s` of a wheel acting as `op` on the grey of its own
/// range, so that its tint has the Oklab direction the hue means ([`ok_target`]): the same wheel value tints alike in
/// shadows, midtones, highlights. Tables per operation and strength, linear between strengths.
fn wheel_angle_p3(op: Op, hue: f32, s: f32) -> f32 {
    static TABLES: std::sync::OnceLock<Vec<Vec<Vec<(f32, f32)>>>> = std::sync::OnceLock::new();
    let tables = TABLES.get_or_init(|| {
        [Op::Lift, Op::Power, Op::Gain]
            .iter()
            .map(|&op| {
                let k = CHROMA[match op {
                    Op::Lift => 0,
                    Op::Power => 1,
                    _ => 2,
                }];
                P3_STRENGTHS.iter().map(|&st| (0..720).map(|i| ((i as f32 * 0.5).to_radians(), tint_ok(op, (i as f32 * 0.5).to_radians(), st * k))).collect()).collect()
            })
            .collect()
    });
    let t = &tables[match op {
        Op::Lift => 0,
        Op::Power => 1,
        _ => 2,
    }];
    let target = ok_target(hue);
    let fallback = (hue + ANGLE_SHIFT).to_radians();
    let s = s.clamp(P3_STRENGTHS[0], 1.0);
    let j = P3_STRENGTHS.iter().position(|&v| v >= s).unwrap_or(P3_STRENGTHS.len() - 1).max(1);
    let (s0, s1) = (P3_STRENGTHS[j - 1], P3_STRENGTHS[j]);
    let (a0, a1) = (lookup(&t[j - 1], target, fallback), lookup(&t[j], target, fallback));
    let f = ((s - s0) / (s1 - s0)).clamp(0.0, 1.0);
    let da = (a1 - a0 + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    a0 + da * f
}

/// Oklab hue (degrees) that a wheel hue means in process 3: the direction of the process-2 gain tint of that hue.
fn ok_target(hue: f32) -> f32 {
    let lab = crate::skin::to_oklab(tint_rgb(Op::Mult, wheel_angle(hue), 0.03));
    let grey = crate::skin::to_oklab([graineo_color::srgb_encode(Op::Mult.grey()); 3]);
    (lab[2] - grey[2]).atan2(lab[1] - grey[1]).to_degrees().rem_euclid(360.0)
}

/// Oklab chroma of the global wheel at strength 1 (process 3): about the tint the midtones give a mid grey at full
/// strength, so the four wheels feel alike (`tests::global_is_even_and_comparable`).
const GLOBAL_CHROMA: f32 = 0.05;

/// Oklab offset (a, b) of the global wheel: the mean direction of the tints the three tonal wheels give at this hue
/// (each in its own range, [`tint`]), so global and the tonal wheels agree in hue; the length `strength · GLOBAL_CHROMA`.
fn global_offset(hue: f32, strength: f32) -> [f32; 2] {
    let mut d = [0.0f32; 2];
    for w in 0..3 {
        let t = tint(crate::process::CURRENT, w, hue, strength.clamp(0.05, 1.0));
        let len = t[0].hypot(t[1]).max(1e-9);
        d[0] += t[0] / len;
        d[1] += t[1] / len;
    }
    let len = d[0].hypot(d[1]).max(1e-9);
    let k = strength.clamp(0.0, 1.0) * GLOBAL_CHROMA / len;
    [d[0] * k, d[1] * k]
}

/// The global offset on one colour (XYZ, linear): evenly over the tones in Oklab, fading only at black and white.
fn global_apply(xyz: [f32; 3], off: [f32; 2]) -> [f32; 3] {
    let rgb = ucs::mulv(&ucs::XYZ_TO_SRGB, xyz);
    let mut lab = crate::skin::to_oklab(rgb.map(ucs::encode));
    let s = |a: f32, b: f32, x: f32| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let w = s(0.0, 0.12, lab[0]) * (1.0 - s(0.94, 1.0, lab[0]));
    lab[1] += off[0] * w;
    lab[2] += off[1] * w;
    let enc = crate::skin::from_oklab(lab);
    ucs::mulv(&ucs::SRGB_TO_XYZ, enc.map(ucs::decode))
}

/// Grey of the probe (encoded) on which [`tint`] measures a wheel: shadows, midtones, highlights in their own range,
/// global on middle grey.
pub const PROBE: [f32; 4] = [0.15, 0.45, 0.75, 0.45];

/// The tint a wheel gives in the picture: Oklab offset (a, b) of the probe grey [`PROBE`]`[wheel]` graded with only this
/// wheel at hue `h` (degrees) and strength `s`, computed by the same kernel as the picture of that process (1: the
/// legacy offsets, 2 and later: [`Grade`]). `wheel`: 0 shadows, 1 midtones, 2 highlights, 3 global (0 before process 3).
/// The one source of the colours the interface shows for a wheel value.
pub fn tint(process: u8, wheel: usize, h: f32, s: f32) -> [f32; 2] {
    let mut st = Settings { process, ..Settings::default() };
    match wheel {
        0 => st.grade_shadows = [h, s],
        1 => st.grade_midtones = [h, s],
        2 => st.grade_highlights = [h, s],
        _ => st.grade_global = [h, s],
    }
    let p = PROBE[wheel.min(3)];
    let out = if process >= crate::process::MODERN {
        Grade::untabled(&st).map_or([p; 3], |g| g.pixel([p; 3]))
    } else if wheel < 3 {
        crate::look::legacy_grade_settings(&st, [p; 3])
    } else {
        [p; 3]
    };
    let a = crate::skin::to_oklab([p; 3]);
    let b = crate::skin::to_oklab(out);
    [b[1] - a[1], b[2] - a[2]]
}

/// Parameters of one slider state.
pub struct Grade {
    shadows: [f32; 3],
    midtones: [f32; 3],
    highlights: [f32; 3],
    saturation: [f32; 3],
    brilliance: [f32; 3],
    /// global wheel (process 3 or later): one Oklab offset (a, b) on every tone, `None` while off
    global: Option<[f32; 2]>,
    sw: f32,
    hw: f32,
    mw: f32,
    fulcrum: f32,
    /// brilliance or saturation set
    fine: bool,
    /// encoded cube → graded, built in [`Grade::new`]
    lut: Vec<[f32; 3]>,
}

/// Grid points per axis of the 3D table of [`Grade::apply`].
const LUT_N: usize = 65;
/// Length of [`Grade::gpu_block`].
pub const GPU_BLOCK_LEN: usize = 23 + ucs::LUT_ELEM;

impl Grade {
    /// `None` when the grading does nothing (wheels at zero strength and the fine adjustment neutral).
    ///
    /// Mapping: wheel shadows → lift, midtones → power, highlights → gain, each with hue (degrees, 0 = red) and chroma
    /// `strength · CHROMA[wheel]`; balance shifts the mask fulcrum like the legacy pivot (−1 … +1 → encoded 0.8 … 0.2,
    /// decoded to linear); transition −1 … +1 → mask fall-off 0 … 2 (darktable default 1 at 0).
    pub fn new(s: &Settings) -> Option<Self> {
        let mut g = Self::untabled(s)?;
        // the 3D table is built here, before any pixel loop: never lazily inside a parallel loop (a parallel builder
        // inside a OnceLock that the loop's own workers wait on deadlocks)
        g.lut = g.build_table();
        Some(g)
    }

    /// [`Grade::new`] without the 3D table: for single colours ([`Grade::pixel`], e.g. [`tint`]).
    pub fn untabled(s: &Settings) -> Option<Self> {
        let f = &s.grade_fine;
        let wheels = [s.grade_shadows, s.grade_midtones, s.grade_highlights];
        let global_on = s.process >= crate::process::V18 && s.grade_global[1] > 0.0;
        if !global_on && wheels.iter().all(|w| w[1] <= 0.0) && f.brilliance.iter().chain(f.saturation.iter()).all(|v| *v == 0.0) {
            return None;
        }
        let norm = ych_to_grading(0.0, 0.0);
        let wheel = |w: [f32; 2], k: f32| ych_to_grading(w[1].clamp(0.0, 1.0) * k, wheel_angle(w[0]));
        // process 3: each wheel's hue comes from a table of its own operation on the grey of its own range, so the
        // same wheel value tints alike in shadows, midtones and highlights (process 2 used one factor table for all)
        let p3 = s.process >= crate::process::V18;
        let wheel_op = |w: [f32; 2], k: f32, op: Op| if p3 { ych_to_grading(w[1].clamp(0.0, 1.0) * k, wheel_angle_p3(op, w[0], w[1])) } else { wheel(w, k) };
        let sh = wheel_op(s.grade_shadows, CHROMA[0], Op::Lift);
        let mi = wheel_op(s.grade_midtones, CHROMA[1], Op::Power);
        let hi = wheel_op(s.grade_highlights, CHROMA[2], Op::Gain);
        let weight = 2.0 + 2.0 * (1.0 + f.transition.clamp(-1.0, 1.0));
        let pivot = (0.5 - 0.3 * s.grade_balance).clamp(0.15, 0.85);
        let mut g = Self {
            shadows: std::array::from_fn(|c| 1.0 + sh[c] - norm[c]),
            highlights: std::array::from_fn(|c| 1.0 + hi[c] - norm[c]),
            midtones: std::array::from_fn(|c| 1.0 / (1.0 + mi[c] - norm[c])),
            saturation: f.saturation.map(|v| v.clamp(-1.0, 1.0)),
            brilliance: f.brilliance.map(|v| v.clamp(-1.0, 1.0)),
            global: global_on.then(|| global_offset(s.grade_global[0], s.grade_global[1])),
            sw: weight,
            hw: weight,
            mw: weight.powi(4) / (2.0 * weight * weight),
            fulcrum: graineo_color::srgb_decode(pivot).powf(MASK_GAMMA),
            fine: f.brilliance.iter().chain(f.saturation.iter()).any(|v| *v != 0.0),
            lut: Vec::new(),
        };
        Some(g)
    }

    /// Points per axis and values of the 3D table over the encoded cube (empty for [`Self::untabled`]).
    pub fn table(&self) -> (usize, &[[f32; 3]]) {
        (LUT_N, &self.lut)
    }

    /// The parameters of [`Self::pixel`] for the card (`look_gpu_grade.wgsl`, same order): shadows, midtones,
    /// highlights, saturation, brilliance (3 each), global wheel (on, a, b), mask (sw, hw, mw, fulcrum), fine, then
    /// the sRGB gamut boundary ([`ucs::srgb_gamut_lut`]).
    pub fn gpu_block(&self) -> Vec<f32> {
        let mut b = Vec::with_capacity(GPU_BLOCK_LEN);
        for v in [self.shadows, self.midtones, self.highlights, self.saturation, self.brilliance] {
            b.extend(v);
        }
        let g = self.global.unwrap_or([0.0; 2]);
        b.extend([self.global.is_some() as u32 as f32, g[0], g[1], self.sw, self.hw, self.mw, self.fulcrum, self.fine as u32 as f32]);
        b.extend(ucs::srgb_gamut_lut());
        b
    }

    fn build_table(&self) -> Vec<[f32; 3]> {
        use rayon::prelude::*;
        let n = LUT_N;
        (0..n * n * n)
            .into_par_iter()
            .map(|i| {
                let (r, g, b) = (i / (n * n), (i / n) % n, i % n);
                self.pixel([r, g, b].map(|v| v as f32 / (n - 1) as f32))
            })
            .collect()
    }

    /// The same as [`Self::pixel`] through a 3D table over the encoded cube (built in [`Self::new`] per slider state):
    /// preview, crop and export all use it, values outside 0 … 1 (wide exports) are computed directly.
    #[inline]
    pub fn apply(&self, enc: [f32; 3]) -> [f32; 3] {
        if !enc.iter().all(|v| (0.0..=1.0).contains(v)) {
            return self.pixel(enc);
        }
        let lut = &self.lut;
        let n = LUT_N;
        let f = enc.map(|v| v * (n - 1) as f32);
        let i0 = f.map(|v| (v as usize).min(n - 2));
        let t = [f[0] - i0[0] as f32, f[1] - i0[1] as f32, f[2] - i0[2] as f32];
        let at = |r: usize, g: usize, b: usize| lut[(r * n + g) * n + b];
        let mut out = [0f32; 3];
        for (dr, wr) in [(0, 1.0 - t[0]), (1, t[0])] {
            for (dg, wg) in [(0, 1.0 - t[1]), (1, t[1])] {
                for (db, wb) in [(0, 1.0 - t[2]), (1, t[2])] {
                    let w = wr * wg * wb;
                    if w > 0.0 {
                        let v = at(i0[0] + dr, i0[1] + dg, i0[2] + db);
                        for c in 0..3 {
                            out[c] += w * v[c];
                        }
                    }
                }
            }
        }
        out
    }

    /// One encoded sRGB pixel (0 … 1 nominal) → graded, encoded.
    #[inline]
    pub fn pixel(&self, enc: [f32; 3]) -> [f32; 3] {
        let rgb = enc.map(|v| ucs::decode(v).max(0.0));
        let lms = ucs::mulv(&XYZ_TO_LMS, ucs::mulv(&ucs::SRGB_TO_XYZ, rgb));
        let y = lms_to_yrg(lms)[0].max(0.0);
        let op = opacities(ucs::fpow(y, MASK_GAMMA), self.sw, self.hw, self.mw, self.fulcrum);
        // lift and gain with masks, then power around white (= 1)
        let mut g = ucs::mulv(&LMS_TO_GRADING, lms);
        for c in 0..3 {
            g[c] *= (1.0 - op[2]) * ((1.0 - op[0]) + op[0] * self.shadows[c]) + op[2] * self.highlights[c];
            g[c] = g[c].signum() * ucs::fpow(g[c].abs(), self.midtones[c]);
        }
        let mut xyz = ucs::mulv(&LMS_TO_XYZ, ucs::mulv(&GRADING_TO_LMS, g));
        if let Some(off) = self.global {
            xyz = global_apply(xyz, off);
        }
        if !self.fine {
            // without brilliance/saturation only colours pushed out of the gamut need the perceptual soft limit
            let rgb = ucs::mulv(&ucs::XYZ_TO_SRGB, xyz);
            if rgb.iter().all(|v| (0.0..=1.0).contains(v)) {
                return rgb.map(ucs::encode);
            }
        }
        // perceptual saturation and brilliance in darktable UCS, then the soft gamut limit
        let white = ucs::y_to_l_star(1.0);
        let xyy = ucs::xyz_to_xyy(xyz);
        let jch = ucs::luv_to_jch(ucs::y_to_l_star(xyy[2]), white, ucs::xyy_to_uv(xyy));
        let hcb = ucs::jch_to_hcb(jch);
        let radius = hcb[1].hypot(hcb[2]);
        let (sin_t, cos_t) = if radius > 0.0 { (hcb[1] / radius, hcb[2] / radius) } else { (0.0, 0.0) };
        let p = hcb[1].max(f32::MIN_POSITIVE);
        let wv = sin_t * hcb[1] + cos_t * hcb[2];
        let dot = |v: &[f32; 3]| op[0] * v[0] + op[1] * v[1] + op[2] * v[2];
        let mut a = (1.0 + dot(&self.saturation)).max(0.0);
        let b = (1.0 + dot(&self.brilliance)).max(0.0);
        let max_a = p.hypot(wv) / p;
        a = ucs::soft_clip(a, 0.5 * max_a, max_a);
        let p2 = (a - 1.0) * p;
        let w2 = (p * p * (1.0 - a * a) + wv * wv).max(0.0).sqrt() * b;
        let hcb = [hcb[0], (cos_t * p2 + sin_t * w2).max(0.0), (-sin_t * p2 + cos_t * w2).max(0.0)];
        let jch = ucs::hcb_to_jch(hcb);
        let bs = ucs::boundary_saturation(jch, ucs::srgb_gamut_lut(), white);
        let mut hsb = [hcb[0], if hcb[2] > 0.0 { hcb[1] / hcb[2] } else { 0.0 }, hcb[2]];
        hsb[1] = ucs::soft_clip(hsb[1], 0.8 * bs, bs);
        let out = ucs::jch_to_srgb(ucs::hsb_to_jch(hsb), white);
        out.map(|v| ucs::encode(v.max(0.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab(c: [f32; 3]) -> [f32; 3] {
        let xyz = ucs::mulv(&ucs::SRGB_TO_XYZ, c.map(graineo_color::srgb_decode));
        let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
        let (fx, fy, fz) = (f(xyz[0] / 0.95047), f(xyz[1]), f(xyz[2] / 1.08883));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }

    #[test]
    fn neutral_is_none_and_identity_is_close() {
        assert!(Grade::new(&Settings::default()).is_none());
        let mut s = Settings::default();
        s.grade_fine.saturation = [1e-6, 0.0, 0.0];
        let g = Grade::new(&s).unwrap();
        for c in [[0.5f32, 0.5, 0.5], [0.6, 0.4, 0.3], [0.2, 0.3, 0.6]] {
            let o = g.pixel(c);
            for k in 0..3 {
                assert!((o[k] - c[k]).abs() < 2e-3, "{c:?} → {o:?}");
            }
        }
    }

    /// The wheel strength is chosen so the new grading tints a grey ramp about as strongly as the legacy one.
    #[test]
    fn strength_matches_legacy() {
        let mut report = String::new();
        let mut ratios = Vec::new();
        for range in 0..3 {
            let mut s = Settings::default();
            let w = [[220.0f32, 0.5], [40.0, 0.5], [45.0, 0.5]][range];
            match range {
                0 => s.grade_shadows = w,
                1 => s.grade_midtones = w,
                _ => s.grade_highlights = w,
            }
            let g = Grade::new(&s).unwrap();
            let o = crate::look::hue_offset(w[0]).map(|c| c * w[1] * 0.35);
            let (mut d_old, mut d_new) = (0.0f32, 0.0f32);
            for i in 1..20 {
                let v = i as f32 / 20.0;
                let ws = 1.0 - smooth(0.0, 0.5, v);
                let wh = smooth(0.5, 1.0, v);
                let wm = (1.0 - ws - wh).max(0.0);
                let wt = [ws, wm, wh][range];
                let old = [v + wt * o[0], v + wt * o[1], v + wt * o[2]].map(|c| c.clamp(0.0, 1.0));
                let new = g.pixel([v; 3]);
                let (l0, lo, ln) = (lab([v; 3]), lab(old), lab(new));
                d_old += ((lo[1] - l0[1]).powi(2) + (lo[2] - l0[2]).powi(2)).sqrt();
                d_new += ((ln[1] - l0[1]).powi(2) + (ln[2] - l0[2]).powi(2)).sqrt();
            }
            report += &format!("range {range}: legacy ΔC {:.2}, new ΔC {:.2}\n", d_old / 19.0, d_new / 19.0);
            ratios.push(d_new / d_old);
        }
        eprintln!("{report}");
        assert!(ratios.iter().all(|r| (0.6..1.6).contains(r)), "{report}");
    }

    fn smooth(a: f32, b: f32, x: f32) -> f32 {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Regression: the table used to be built lazily inside the parallel pixel loop (OnceLock with a parallel
    /// builder) and deadlocked. Cold start, called from many rayon workers at once, must finish quickly.
    #[test]
    fn parallel_cold_apply_never_deadlocks() {
        use rayon::prelude::*;
        let (tx, rx) = std::sync::mpsc::channel();
        sysdirs::thread::spawn(move || {
            for k in 0..3 {
                let mut s = Settings::default();
                s.grade_shadows = [200.0 + k as f32, 0.6];
                s.grade_highlights = [40.0, 0.5];
                let g = Grade::new(&s).unwrap();
                let sum: f32 = (0..200_000).into_par_iter().map(|i| g.apply([(i % 251) as f32 / 251.0, 0.4, 0.6])[0]).sum();
                assert!(sum.is_finite());
            }
            // also the whole look stage on an image, cold
            let mut s = Settings::default();
            s.grade_midtones = [30.0, 0.4];
            let mut img = crate::Rgb16 { width: 300, height: 200, data: vec![30000; 300 * 200 * 3] };
            crate::look::apply(&mut img, &s, crate::look::Geo::full(300, 200));
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(std::time::Duration::from_secs(60)).is_ok(), "colour grading hung");
    }

    #[test]
    fn table_matches_direct() {
        let mut s = Settings::default();
        s.grade_shadows = [220.0, 0.8];
        s.grade_midtones = [40.0, 0.6];
        s.grade_highlights = [45.0, 0.7];
        s.grade_fine.saturation = [0.5, -0.3, 0.2];
        s.grade_fine.brilliance = [0.2, 0.0, -0.3];
        let g = Grade::new(&s).unwrap();
        let (mut worst, mut sum, mut n) = (0f32, 0f32, 0);
        for i in 0..20000u32 {
            let h = i.wrapping_mul(2654435761);
            let c = [(h & 1023) as f32 / 1023.0, ((h >> 10) & 1023) as f32 / 1023.0, ((h >> 20) & 1023) as f32 / 1023.0];
            let (a, b) = (lab(g.apply(c)), lab(g.pixel(c)));
            let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
            worst = worst.max(d);
            sum += d;
            n += 1;
        }
        eprintln!("table vs direct: mean ΔE76 {:.3}, max {worst:.3}", sum / n as f32);
        assert!(sum / (n as f32) < 0.2 && worst < 3.0, "{} {worst}", sum / n as f32);
    }

    #[test]
    #[ignore]
    fn bench_pixel() {
        let mut s = Settings::default();
        s.grade_shadows = [220.0, 0.5];
        s.grade_midtones = [40.0, 0.3];
        s.grade_highlights = [45.0, 0.4];
        let g = Grade::new(&s).unwrap();
        let t = sysdirs::clock::Instant::now();
        let mut acc = 0.0;
        for i in 0..1_000_000 {
            let v = (i % 997) as f32 / 997.0;
            acc += g.pixel([v, v * 0.8, 1.0 - v])[0];
        }
        eprintln!("grade pixel: {:.1} ns ({acc})", t.elapsed().as_nanos() as f64 / 1e6);
        let _ = g.apply([0.5; 3]);
        let t = sysdirs::clock::Instant::now();
        for i in 0..1_000_000 {
            let v = (i % 997) as f32 / 997.0;
            acc += g.apply([v, v * 0.8, 1.0 - v])[0];
        }
        eprintln!("grade table: {:.1} ns ({acc})", t.elapsed().as_nanos() as f64 / 1e6);
    }

    fn tint_hue(a: f32) -> f32 {
        tint_hue_op(Op::Mult, a)
    }

    fn hue_of(d: [f32; 2]) -> f32 {
        d[1].atan2(d[0]).to_degrees().rem_euclid(360.0)
    }

    fn dh(a: f32, b: f32) -> f32 {
        (a - b + 540.0).rem_euclid(360.0) - 180.0
    }

    /// Process 3: the same wheel value tints in the same direction in shadows, midtones, highlights and global
    /// (each measured in its own range), within 3°.
    #[test]
    fn process3_wheels_agree_in_hue() {
        let mut worst = (0.0f32, 0.0f32, 0usize);
        for k in 0..72 {
            let h = k as f32 * 5.0;
            for s in [0.05f32, 0.1, 0.2, 0.37] {
                let hues: Vec<f32> = (0..4).map(|w| hue_of(tint(crate::process::CURRENT, w, h, s))).collect();
                for w in 1..4 {
                    let d = dh(hues[w], hues[0]).abs();
                    if d > worst.0 {
                        worst = (d, h, w);
                    }
                }
            }
        }
        eprintln!("worst spread {:.2}° at hue {} wheel {}", worst.0, worst.1, worst.2);
        assert!(worst.0 <= 3.0, "spread {worst:?}");
        // strong values: dark blues and cyans reach the gamut, whose soft limit keeps the hue in darktable UCS, not in
        // Oklab; the shadows then turn a few degrees more
        let mut strong = 0.0f32;
        for k in 0..72 {
            let h = k as f32 * 5.0;
            let hues: Vec<f32> = (0..4).map(|w| hue_of(tint(crate::process::CURRENT, w, h, 0.7))).collect();
            for w in 1..4 {
                strong = strong.max(dh(hues[w], hues[0]).abs());
            }
        }
        eprintln!("strength 0.7: worst spread {strong:.2}°");
        assert!(strong <= 6.0, "strength 0.7: {strong}");
    }

    /// Process 3: the global wheel tints dark and bright tones alike (not as a gain that leaves shadows untinted), and
    /// about as strongly as the midtones wheel.
    #[test]
    fn global_is_even_and_comparable() {
        let mut s = Settings { process: crate::process::CURRENT, ..Settings::default() };
        s.grade_global = [210.0, 0.5];
        let g = Grade::untabled(&s).unwrap();
        let chroma = |v: f32| {
            let a = crate::skin::to_oklab([v; 3]);
            let b = crate::skin::to_oklab(g.pixel([v; 3]));
            (b[1] - a[1]).hypot(b[2] - a[2])
        };
        let (dark, bright) = (chroma(0.1), chroma(0.8));
        assert!(dark > 0.7 * bright && dark < 1.3 * bright, "dark {dark} bright {bright}");
        let mid = tint(crate::process::CURRENT, 1, 210.0, 0.5);
        let glob = tint(crate::process::CURRENT, 3, 210.0, 0.5);
        let (m, gl) = (mid[0].hypot(mid[1]), glob[0].hypot(glob[1]));
        assert!(gl > 0.6 * m && gl < 1.6 * m, "global {gl} midtones {m}");
    }

    /// Processes 1 and 2 are untouched: global does nothing there, and process 2 keeps the factor table for the
    /// midtones (its edits stay bit-identical).
    #[test]
    fn older_processes_keep_their_tint() {
        assert_eq!(tint(crate::process::MODERN, 3, 210.0, 0.5), [0.0, 0.0]);
        assert_eq!(tint(crate::process::LEGACY, 3, 210.0, 0.5), [0.0, 0.0]);
        let mut s = Settings { process: crate::process::MODERN, ..Settings::default() };
        s.grade_midtones = [40.0, 0.5];
        let p2 = Grade::untabled(&s).unwrap().pixel([0.45; 3]);
        s.process = crate::process::CURRENT;
        let p3 = Grade::untabled(&s).unwrap().pixel([0.45; 3]);
        assert_ne!(p2, p3, "process 3 recalibrated the midtones");
    }

    #[test]
    fn wheel_hue_is_the_tint_hue() {
        for h in [0.0f32, 40.0, 60.0, 120.0, 200.0, 220.0, 300.0] {
            let got = tint_hue(wheel_angle(h));
            let d = (got - h + 540.0).rem_euclid(360.0) - 180.0;
            assert!(d.abs() < 2.0, "wheel {h}° tints {got}°");
        }
        // a warm highlight wheel warms (red ≥ green ≥ blue), it does not turn pink
        let mut s = Settings::default();
        s.grade_highlights = [40.0, 0.5];
        let o = Grade::new(&s).unwrap().pixel([0.8; 3]);
        assert!(o[0] > o[1] && o[1] > o[2], "{o:?}");
    }

    #[test]
    fn saturated_colours_stay_in_gamut() {
        let mut s = Settings::default();
        s.grade_fine.saturation = [1.0, 1.0, 1.0];
        let g = Grade::new(&s).unwrap();
        for c in [[0.95f32, 0.1, 0.05], [0.05, 0.9, 0.1], [0.1, 0.2, 0.95]] {
            let o = g.pixel(c);
            assert!(o.iter().all(|v| (-1e-3..=1.02).contains(v)), "{c:?} → {o:?}");
        }
    }
}
