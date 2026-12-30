//! Shadows/Highlights as an added zone curve on the tone equalizer's edge-preserving mask (process 3 and later):
//! the zones, the slope limit, the detail limits and the mask settings. Shared by the RAW pipeline (`rawdev`) and, since
//! process 5, the output of Sigma photos ([`crate::render_counts_with_haze`]; black and white since process 6), so there is one source.

use crate::look::smoothstep;
use crate::tone_eq::{ExtraCurve, ToneEq};

/// Shadows/highlights correction in EV for surroundings `u` (log2 relative to middle gray), sliders in −1…1.
/// Processes 1 and 2: wide zones (shadows +1 lifts middle gray by 0.12 EV, highlights already act at middle gray).
/// Process 3 (`narrow`): shadows fade out by −0.3 EV (middle gray untouched, −0.5 EV +0.04) and still lift −2 EV by 1.4 EV;
/// highlights start at middle gray and lower bright surroundings by up to 2.5 EV (raising stays at 1.5 EV). Since
/// 1.8.1 only the shape of [`sh_curve`] (applied through the tone equalizer's mask, slope-limited), and highlights
/// ramp over 0 … +2.4 EV (white) instead of −0.3 … +2.0: with the slope limit the wider, earlier ramp darkened the
/// midtones too (deep blue sky −7.5 L*, red tower −16.6 L* at Highlights −100; now −3.7 and −12.4, clouds −23 instead
/// of −25 L*) and compressed mid-bright texture (grass at exposure +0.74, Highlights −62: kept 0.67 instead of 0.53).
/// The GPU kernel (`gpu_out.wgsl`, `equalizer`) mirrors the wide zones.
#[inline]
pub fn tone_zones(shadows: f32, highlights: f32, u: f32, narrow: bool) -> f32 {
    if narrow {
        let ws = smoothstep(-9.0, -5.0, u) * (1.0 - smoothstep(-2.5, -0.3, u));
        let wh = smoothstep(0.0, 2.4, u);
        let gain_h = if highlights < 0.0 { 2.5 } else { 1.5 };
        1.6 * shadows * ws + gain_h * highlights * wh
    } else {
        let ws = smoothstep(-9.0, -5.0, u) * (1.0 - smoothstep(-2.5, 0.5, u));
        let wh = smoothstep(-0.8, 1.6, u);
        1.6 * shadows * ws + 1.5 * highlights * wh
    }
}

/// Steepest fall of the Shadows/Highlights curve of process 3 in EV per EV: where the mask follows the pixel (edges,
/// fine detail) the output still rises by at least 0.3 EV per EV, nothing turns lighter than its brighter surroundings.
pub const SH_MAX_FALL: f32 = 0.7;
/// Detail limit of Shadows/Highlights of process 4 ([`crate::tone_eq::DetailLimit`]), chosen by measurement on five
/// RAWs (two meadows in evening shade, dune grass, forest and snow, bare tree against an evening sky) at Shadows
/// +30/+60/+100 and Highlights −60, against 1.8.1 and against plain exposure, and on the halo comparison of
/// 05.12.2026:
/// - width σ = 1 EV: texture deviations of 0.2–0.5 EV leave the decision to 80–96 %, deviations of 2 EV and more (a
///   thin branch, an edge crossing the cell) fall back to the pixel, which the mask follows as in 1.8.1; σ 0.5 kept
///   less detail (meadow 0.73 against 0.78) without any gain at edges.
/// - range width τ = 0.5 EV of the local mean: cells across an edge with 1 EV and more difference weigh under 4 %,
///   so the local mean stays on the pixel's side; with a plain mean (τ → ∞) flat surfaces next to an edge moved by
///   up to −0.15 EV (a seam), with 0.5 by at most −0.03 EV.
/// - reach 2 cells of the grid (≈ 6 pixels of the analysed preview): wider reaches kept no more detail with τ 0.5
///   but widened the seam.
/// - spread κ = 0.25 EV: pixels on the transition of a hard edge (horizon, sky against a roof) see cell means from
///   both sides; without this brake they got a light and a dark line of 1–2 px (−0.11 EV at Highlights −100), with
///   κ 0.25 at most −0.03 EV (1.8.1 itself shows ±0.02 there); the meadow keeps 0.78 instead of 0.80.
///
/// Mid level (blocks of 4 × 4 cells, ≈ 12 preview pixels), added after a field of leaves (Nikon D850, evening shade)
/// still looked flat at Shadows +100: the fine level kept the blades, but the shading of leaves and clumps over
/// 16–64 pixels was still followed by the mask and compressed where the curve falls (band 16–64 px kept 0.84 at
/// exposure 0 and 0.51 at exposure +0.86, plain exposure 0.95–0.99); with the mid level 0.92 and 0.68, fine detail
/// (2–8 px) 0.86 → 0.94 and 0.62 → 0.79:
/// - width σ = 2 EV and range width τ = 1 EV: leaf shading of 0.3–1 EV counts in the block mean and leaves the
///   decision; τ 1.5 kept a little more (0.83 at +0.86) but blocks across edges then weighed in (0.2–0.35 EV next to
///   the edges of a red tower and a horizon).
/// - reach 3 blocks; 4 blocks and σ 2.5 kept no more. Blocks of 2 or 3 cells kept less (0.69/0.74 against 0.76).
/// - spread κ² = 1/8 EV² and inner spread κ² = 1/8 EV²: blocks a hard edge crosses (cell means disagree inside) and
///   pixels whose block means disagree keep the plain decision; 1/4 kept 0.76 instead of 0.72 at +0.86 but moved the
///   surface next to a tower edge by 0.13 instead of 0.07 EV.
/// - texture gate κ² = 0.005 EV² (cell means spreading by ≈ 0.07 EV): only inside texture. Without it a flat surface
///   beside a soft 1 EV step (a lit field next to a shaded one) got a rim of −0.066/+0.050 EV (1.8.1: −0.022/+0.012,
///   test `detail_limit_keeps_texture_without_halo`), with it −0.041/+0.028; the field keeps 0.92/0.68 instead of
///   0.94/0.72.
/// Edges: the horizon stays within ±0.03 EV of 1.8.1 (no line), thin rims 1–4 px at most +0.037/−0.053 EV (1.8.1
/// +0.026/−0.037); what moves more next to the tower (up to 0.07 EV) is its restored cylinder shading, not a rim.
pub const SH_DETAIL_LIMIT: crate::tone_eq::DetailLimit = crate::tone_eq::DetailLimit {
    fine: crate::tone_eq::DetailLevel { sigma: 1.0, tau: 0.5, radius: 2.0, inv_kappa2: 16.0, inner_inv_kappa2: 0.0, texture_kappa2: 0.0, self_weight: 0.0, centred: false },
    mid: Some(crate::tone_eq::DetailLevel { sigma: 2.0, tau: 1.0, radius: 3.0, inv_kappa2: 8.0, inner_inv_kappa2: 8.0, texture_kappa2: 0.005, self_weight: 0.0, centred: false }),
    coarse: Some(SH_COARSE),
    glints: None,
};

/// [`SH_DETAIL_LIMIT`] of Sigma photos since process 6: small spots much brighter than their surroundings (glints on
/// wet stone) are lifted with their surroundings. The limit above lets go of deviations of 2 EV and more and of places
/// where the cell means disagree, so between glints and dark gaps every glint decided by its own brightness and the
/// falling stretch of the Shadows curve pressed them all to one grey. Measured on wet paving at night (Shadows +1.4,
/// Highlights −0.3, Fill Light +0.5) against plain exposure of the same mean brightness: range of the tones inside the
/// glints 0.43 → 0.73, their fine contrast 0.81 → 0.97. A lower slope limit of the curve instead gave 0.45–0.52.
///
/// Only pixels brighter than their local mean: with the same values for darker ones thin dark things before a bright
/// sky (ropes of a ship) lost 40 % of their lift. Only the fine level: a looser mid level spared small bright patches
/// from Highlights (−0.51 instead of −0.79 EV) and drew a rim at a soft step.
/// - width σ = 4 EV: a glint 2–3 EV above its surroundings leaves the decision almost whole;
/// - spread κ² = 1 EV²: cells that mix glints and gaps count; across a hard edge the range width τ keeps the other side
///   out (sky next to ropes: unchanged with Shadows, +0.02 EV on 1 px with Highlights at the end).
pub const SH_DETAIL_LIMIT_GLINTS: crate::tone_eq::DetailLimit =
    crate::tone_eq::DetailLimit { glints: Some(crate::tone_eq::GlintLimit { sigma: 4.0, inv_kappa2: 1.0 }), ..SH_DETAIL_LIMIT };

/// Coarse level of the detail limit ([`crate::tone_eq::DetailLimit::coarse`]), only for Highlights lowered (the
/// part of [`sh_curve`] above its anchor). Found 17.12.2026 on a white shoe cap (Fujifilm X-Pro2, low key): the
/// guided-filter mask follows the soft shading of a bright object smaller than its window (every window holds the hard
/// edge to the dark ground, a → 1), the Highlights ramp lies across exactly that range, and the slope limit
/// compresses it, so the centre turned grey and the shoulder stayed white (gain −1.02 EV centre, −0.72 shoulder at
/// Highlights −100). With this level the mask of a bright object is its likeness-weighted mean over blocks of
/// 8 × 8 cells (reach ≈ 4 % of the long edge): centre −0.81, shoulder −0.78 EV (ratio 0.97, 0.71 before), the cap
/// keeps its shading (darktable's tone equalizer with its exposure-independent guided filter, Aurélien Pierre,
/// GPL-3.0, lowers the same cap evenly too, ratio 0.96; idea only, no code). Parameters, tuned on the cap, a cloud,
/// snow with small patches in a dark forest and the synthetic tests below:
/// - range width τ = 1 EV: blocks across the hard edge (2–4 EV) weigh a few per cent, the shading of the object
///   (0.3–0.6 EV) counts 70 % and more; τ 0.7 gave 0.93 on the cap, 1.3 no more than 1.
/// - weight of the pixel itself 0.5 (of a like block at the centre): a small bright patch with no like block near
///   keeps its own decision (snow patch −0.52 EV, before −0.57; without it the patch stayed almost unlowered, L* 68 instead of 57 from 69); 1 gave 0.93 on the cap.
/// - reach 5 blocks; 7 gave the same ratio at twice the samples, 9 less. Blocks of 6 cells 0.87, 12 cells 0.93.
/// - soft limit σ 1.5 EV (3 changed nothing): a pixel far off its object mean (a dark seam, a small dark object inside
///   the white) falls back to its own decision.
/// - spread brake 1/κ² = 4 EV⁻² and inner spread 8 EV⁻² (blocks a hard edge crosses hardly count), as the mid level;
///   no texture gate, the level is meant for smooth shading.
/// Edges: the synthetic white/dark step keeps the white side within 0.012 EV of its far side, the dark side unmoved;
/// the shadows rims of `detail_limit_keeps_texture_without_halo` are unchanged (the level never acts on Shadows).
pub const SH_COARSE: crate::tone_eq::DetailLevel = crate::tone_eq::DetailLevel { sigma: 1.5, tau: 1.0, radius: 5.0, inv_kappa2: 4.0, inner_inv_kappa2: 8.0, texture_kappa2: 0.0, self_weight: 0.5, centred: false };

/// Shadows/Highlights as an added curve of the tone equalizer ([`ExtraCurve`]): the narrow zones of [`tone_zones`]
/// over the zone brightness (0 EV = white, middle gray at log2 0.1845), every falling stretch limited to
/// [`SH_MAX_FALL`], on the equalizer's mask with the settings [`mask_settings`]. `shadows`, `highlights`: −1 … 1.
///
/// Method after darktable's tone equalizer (Aurélien Pierre, `src/iop/toneequal.c`, GPL-3.0): an exposure correction
/// per brightness of an edge-preserving guided-filter mask, multiplied onto linear RGB. Inside a surface the mask is
/// the local mean (the surface moves as one, its fine detail keeps its contrast); at an edge it follows the pixel, so
/// neither side borrows the other's brightness and no halo forms; there the curve acts on the pixel itself, hence the
/// slope limit (darktable warns about curves steeper than that; RapidRAW keeps its Shadows/Highlights curves monotone
/// for the same reason). The 1.7/1.8.0 kernel used a plain blurred luminance map instead (a halo along every strong
/// edge, e.g. a darker rim on a grey horse head against a bright sky with Highlights lowered).
///
/// Highlights lowered: the part above the anchor decides by the coarse level of the detail limit as well
/// ([`SH_COARSE`], [`ExtraCurve::with_coarse_from`]); Shadows and Highlights raised keep the fine and mid decision.
pub fn curve(shadows: f32, highlights: f32) -> ExtraCurve {
    let (sh, hl) = (shadows.clamp(-1.0, 1.0), highlights.clamp(-1.0, 1.0));
    let mid = raw::tone::MID_GRAY.log2();
    // both zones are exactly 0 at −0.3 EV relative to middle gray: integrate the limited slope outwards from there
    let anchor = -0.3 + mid;
    ExtraCurve::monotone(|z| tone_zones(sh, hl, z - mid, true), -16.0, 4.0, anchor, SH_MAX_FALL).with_coarse_from((hl < 0.0).then_some(anchor))
}

/// Mask of Shadows/Highlights: the tone equalizer's guided filter with its default smoothing (diameter
/// 5 % of the long edge) and the highest edge sharpness (ε = 1/64 EV²). With the equalizer's default sharpness (0.5,
/// ε = 1/4 EV²) a grey horse head against a bright sky still kept half of the old dark rim (−3 L* next to the edge,
/// synthetic test scene); with 1.0 it is gone (−0.5 L*). The price: texture with more than ≈ 0.1 EV of contrast is
/// followed partly by the mask, so a strong Shadows/Highlights setting compresses it a little, like a tone curve does
/// (fur detail kept 0.54 at Highlights −100 against 0.50 with the old map).
pub fn mask_settings() -> ToneEq {
    ToneEq { edges: 1.0, ..Default::default() }
}

/// Do Shadows/Highlights of this edit act as a zone curve on the mask in the Sigma pipeline ([`crate::process::sigma_local_sh`], the
/// developed view, no film simulation, a slider set)?
pub fn sigma_wanted(s: &crate::Settings) -> bool {
    crate::process::sigma_local_sh(s) && s.view == crate::View::Developed && !s.film.is_active() && (s.shadow != 0.0 || s.highlight != 0.0)
}

/// The mask of Shadows/Highlights from the equalizer's mask of the same image part ([`mask_settings`]; derived from
/// the stored cell means, no new pass over the image).
pub fn mask(equalizer: &crate::tone_eq::Mask) -> crate::tone_eq::Mask {
    equalizer.rederive(&mask_settings())
}

/// The stage of Shadows/Highlights of a Sigma edit on `mask` ([`mask`]). `neutral_mid`: brightness, in the data of the
/// mask, of a neutral that the tone curve renders as middle gray: it is put at the zone of middle gray (the curve's
/// S shape puts it 3–4 EV below the count of white, a RAW's 2.4; exposure and contrast move it). The sliders of Sigma
/// run −2 … 2, those of the RAW curve −1 … 1: halved, so the end of a slider means the same.
pub fn apply<'a>(s: &crate::Settings, mask: &'a crate::tone_eq::Mask, neutral_mid: f32) -> crate::tone_eq::Apply<'a> {
    let offset = raw::tone::MID_GRAY.log2() - (neutral_mid.max(1e-9) / mask.grid().white()).log2();
    crate::tone_eq::Apply::new(&mask_settings(), mask, offset, false)
        .with_extra(Some(curve(s.shadow as f32 * 0.5, s.highlight as f32 * 0.5)))
        .with_detail_limit(Some(if crate::process::sigma_keeps_glints(s) { SH_DETAIL_LIMIT_GLINTS } else { SH_DETAIL_LIMIT }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{CURRENT, V19, V20, V21};
    use crate::Settings;

    fn edit(process: u8, shadow: f64, highlight: f64) -> Settings {
        Settings { process, shadow, highlight, ..Default::default() }
    }

    /// Process 5 acts on the mask for colour, 6 for black and white too, with a slider set, in the developed view and
    /// without a film; every older edit keeps the curve.
    #[test]
    fn local_stage_is_for_new_edits_only() {
        assert!(sigma_wanted(&edit(V20, 0.0, -1.0)) && sigma_wanted(&edit(CURRENT, 1.0, 0.0)));
        assert!(!sigma_wanted(&edit(V20, 0.0, 0.0)), "neutral: nothing to do");
        assert!(!sigma_wanted(&edit(V19, 0.0, -1.0)), "version 4 keeps the curve");
        assert!(!sigma_wanted(&Settings { monochrome: true, ..edit(V20, 0.0, -1.0) }), "black and white of version 5 keeps the curve");
        assert!(sigma_wanted(&Settings { monochrome: true, ..edit(V21, 0.0, -1.0) }));
        assert!(!sigma_wanted(&Settings { view: crate::View::RawComposite, ..edit(V20, 0.0, -1.0) }));
    }

    /// Stored black-and-white edits of versions 4 and 5 keep their tone table bit for bit (values from before version 6).
    #[test]
    fn stored_black_and_white_keeps_its_table() {
        const OLD_TABLE: u64 = 13_513_444_644_654_345_080;
        let row = crate::calib::ToneRow::default();
        for quattro in [false, true] {
            let sum = |process: u8| {
                let s = Settings { monochrome: true, ..edit(process, 1.4, -0.3) };
                let lut = crate::sigma_tone_lut(&row, &s, 0.0, 16384.0, quattro);
                lut.iter().flat_map(|v| v.to_le_bytes()).fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
            };
            assert_eq!((sum(V19), sum(V20)), (OLD_TABLE, OLD_TABLE), "quattro {quattro}");
        }
    }

    /// Whites and Blacks do the same to a tone value in black and white as in colour.
    #[test]
    fn whites_and_blacks_act_alike_in_black_and_white() {
        let row = crate::calib::ToneRow::default();
        let lut = |monochrome: bool, whites: f32, blacks: f32| {
            let mut s = Settings { monochrome, ..Default::default() };
            (s.raw.whites, s.raw.blacks) = (whites, blacks);
            crate::cached_tone_lut(&row, &s, 0.0, 16384.0, true)
        };
        for (whites, blacks) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (0.6, -0.4)] {
            let tables = [false, true].map(|m| (lut(m, 0.0, 0.0), lut(m, whites, blacks)));
            let (mut n, mut moved) = (0, 0);
            for (&from, &to) in tables[1].0.iter().zip(tables[1].1.iter()).step_by(7) {
                let Some(i) = tables[0].0.iter().position(|&v| v == from) else { continue };
                assert!(tables[0].1[i].abs_diff(to) <= 1, "whites {whites} blacks {blacks}: {from} → {} in colour, {to} in black and white", tables[0].1[i]);
                n += 1;
                moved += usize::from(from != to);
            }
            assert!(n > 100 && moved > 50, "compared {n}, moved {moved}");
        }
    }

    /// The sliders of Sigma (−2 … 2) end where those of a RAW end (−1 … 1): half the value.
    #[test]
    fn sigma_slider_end_is_the_raw_end() {
        let grid = std::sync::Arc::new(crate::tone_eq::Grid::analyze(&vec![0.2; 3 * 64 * 64], 64, 64, 1.0, &mask_settings()));
        let m = crate::tone_eq::Mask::full(grid);
        let px = [0.2f32; 3];
        let sigma = apply(&edit(V20, 0.0, -2.0), &m, raw::tone::MID_GRAY).gain(8, 8, px);
        let raw = crate::tone_eq::Apply::new(&mask_settings(), &m, 0.0, false).with_extra(Some(curve(0.0, -1.0))).with_detail_limit(Some(SH_DETAIL_LIMIT)).gain(8, 8, px);
        assert_eq!(sigma, raw);
        assert!(sigma < 1.0);
    }

    /// Glints (single pixels 2.5 EV and 3 EV above dark stone) keep their distance under raised Shadows since process 6;
    /// version 5 presses them together. A dark thing before a bright surface decides as before.
    #[test]
    fn glints_keep_their_contrast() {
        let (w, h) = (256usize, 256usize);
        let mid = raw::tone::MID_GRAY.log2();
        let glint = |x: usize, y: usize| match (x % 6, y % 5) {
            (0, 0) => Some(2.5f32),
            (3, 2) => Some(3.5),
            _ => None,
        };
        let data: Vec<f32> = (0..w * h).flat_map(|i| [(mid - 4.5 + glint(i % w, i / w).unwrap_or(0.0)).exp2(); 3]).collect();
        let grid = std::sync::Arc::new(crate::tone_eq::Grid::analyze(&data, w, h, 1.0, &mask_settings()));
        let m = crate::tone_eq::Mask::full(grid);
        // distance in EV of the two kinds of glints after the stage (1 before)
        let distance = |process: u8| {
            let s = edit(process, 2.0, 0.0);
            let a = apply(&s, &m, raw::tone::MID_GRAY);
            let at = |x: usize, y: usize| { let v = data[(y * w + x) * 3]; (v * a.gain(x, y, [v; 3])).log2() };
            at(123, 122) - at(120, 120)
        };
        let (old, new) = (distance(V20), distance(V21));
        assert!(new > 0.95 && new > old + 0.05, "{old} → {new}");

        // a dark line (2 px) before a bright surface
        let line: Vec<f32> = (0..w * h).flat_map(|i| [(mid + if (127..129).contains(&(i % w)) { -3.0 } else { 0.5 }).exp2(); 3]).collect();
        let grid = std::sync::Arc::new(crate::tone_eq::Grid::analyze(&line, w, h, 1.0, &mask_settings()));
        let m = crate::tone_eq::Mask::full(grid);
        let gain = |process: u8, x: usize| apply(&edit(process, 2.0, 0.0), &m, raw::tone::MID_GRAY).gain(x, 128, [line[(128 * w + x) * 3]; 3]);
        assert_eq!(gain(V20, 127), gain(V21, 127), "the line");
        assert!((gain(V21, 126) - 1.0).abs() < 0.01, "no light rim beside it");
    }

    /// Highlights lowered leave middle gray alone (the curve is 0 at its anchor) and lower the bright end; Shadows
    /// raised lift the dark end and leave middle gray and the bright end alone.
    #[test]
    fn zones_act_at_the_ends() {
        let mid = raw::tone::MID_GRAY.log2();
        let hl = curve(0.0, -1.0);
        let sh = curve(1.0, 0.0);
        assert!(hl.ev(mid).abs() < 1e-3 && sh.ev(mid).abs() < 1e-3);
        assert!(hl.ev(-0.2) < -1.0, "bright end lowered: {}", hl.ev(-0.2));
        assert!(sh.ev(mid - 6.0) > 1.0, "dark end lifted: {}", sh.ev(mid - 6.0));
        assert!(sh.ev(-0.2).abs() < 1e-3 && hl.ev(mid - 6.0).abs() < 1e-3);
    }

    /// The tone table of an edit with local Shadows/Highlights no longer carries them (they are in the mask stage);
    /// version 4 and black and white of version 5 keep them in the curve.
    #[test]
    fn tone_table_follows_the_process() {
        let row = crate::calib::ToneRow::default();
        let lut = |s: &Settings| crate::sigma_tone_lut(&row, s, 0.0, 16384.0, false);
        let neutral = lut(&edit(V20, 0.0, 0.0));
        assert_eq!(*lut(&edit(V20, 1.0, -1.5)), *neutral);
        assert_ne!(*lut(&edit(V19, 1.0, -1.5)), *neutral);
        assert_ne!(*lut(&Settings { monochrome: true, ..edit(V20, 1.0, -1.5) }), *lut(&Settings { monochrome: true, ..edit(V20, 0.0, 0.0) }));
        assert_eq!(*lut(&Settings { monochrome: true, ..edit(V21, 1.0, -1.5) }), *lut(&Settings { monochrome: true, ..edit(V21, 0.0, 0.0) }));
    }
}
