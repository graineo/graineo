//! Fast output stage for non-Sigma RAWs: the linear, white-balanced camera RGB
//! (after noise reduction and lens correction, [`crate::Stage`]) becomes, with the sliders, an
//! sRGB image (16 bit) – followed by the same look stage as for X3F ([`develop::look::apply`]).
//!
//! Chain per pixel (all linear up to the tone curve, working space Rec. 2020 as in [`raw::development`]):
//! 1. White balance: factor target/as-shot per channel, color matrix according to the DNG specification for the
//!    target white point (temperature/tint or preset/auto).
//! 2. Exposure: base exposure of the standard development (camera, BaselineExposure, Fuji DR) + slider.
//! 3. Shadows/highlights (locally via a soft luminance map, [`Stage::mask`]) and whites/blacks
//!    (per pixel) as exposure in EV depending on luminance (tone equalizer).
//! 4. Sigmoid tone curve with hue preservation ([`raw::tone`], darktable), contrast via the slope.
//! 5. Presence (vibrance, saturation) in linear sRGB, black & white if selected.
//! 6. sRGB encoding, camera look ([`raw::looks`], intensity), 16 bit.
//!
//! Film (spektrafilm) replaces 4.–6.: the scene-linear sRGB after 3. goes into [`develop::film`].

use std::sync::Arc;

use develop::look::Geo;
use develop::{Linear, Rgb16, Settings};
use raw::color::{self, M3};
use raw::tone::{Sigmoid, ToneCurve};
use rayon::prelude::*;

use crate::RawDoc;

/// Everything that is computed once per slider state.
pub struct Params {
    /// camera (as-shot WB) → working space, incl. WB change and exposure
    m: M3,
    /// luminance weights of the working space
    lum: [f32; 3],
    /// working space → linear sRGB
    ws_srgb: M3,
    curve: ToneCurve,
    /// finished image: instead of the sigmoid curve only contrast around middle gray (default = unchanged)
    finished: Option<f32>,
    /// Shadows/highlights on the luminance map (processes 1 and 2; process 3 acts through the tone equalizer,
    /// [`sh_curve`], and has 0 here)
    shadows: f32,
    highlights: f32,
    whites: f32,
    blacks: f32,
    /// Highlight roll of a lowered Whites slider: reach in stops (0 = off) and the scene white of the curve
    /// ([`raw::tone::whites_roll`])
    roll_reach: f32,
    roll_white: f32,
    /// camera profile (DCP): HueSatMap and LookTable in the working space (CPU only)
    dcp: Option<raw::dcp::Stage>,
    /// total exposure in EV (for the luminance map)
    ev: f32,
    look: Option<Arc<raw::looks::Look>>,
    look_amount: f32,
    std_look: Option<Arc<raw::development::LookLut>>,
    saturation: f32,
    vibrance: f32,
    mono: bool,
    /// black & white mixer (only with `mono`)
    gray_mix: [f32; 8],
    /// calibration: shadow tint in EV (green, + = magenta)
    shadow_tint: f32,
    /// Noise brake active: exponents of luminance/colour detail and the exposure slider (CPU: [`prepare`]; GPU: in the
    /// output stage, base layer computed there)
    brake: Option<crate::gpu::GpuBrake>,
    /// Tone equalizer set or its mask shown: only the CPU stage has it ([`prepare`])
    tone_eq: bool,
}

/// Effect of the black & white mixer: at +100 the color gets lighter by this fraction (darker at −100). On 93 reference exports (mostly
/// the reference's automatic mix, small values) 0.4 was narrowly best (ΔE 2.54 vs. 2.56 without mixer, worse with larger factors)
const GRAY_MIXER_FACTOR: f32 = 0.4;

/// Primaries handling of the sigmoid for process 2 ([`raw::tone::Primaries`]): the inset of darktable's "smooth" preset
/// (10/10/15 %), no rotation, full purity. Chosen by measurement on 22 RAWs (Bayer and X-Trans) against process 1 and
/// on saturated exposure ramps (test `sigmoid_primaries_study`, `sigmoid_ramp_study`): normal colours stay closest
/// (ΔE00 median 0.03, 95 % 0.47; with the preset's rotation 0.04/0.58 and up to 1.37 in bright saturated areas,
/// purity 0 desaturates everything, median 0.86), hue steps along the ramps stay as small as before (0.9°), and
/// saturated colours reach white 1–1.3 EV earlier instead of tearing off at the gamut edge.
pub const SIGMOID_PRIMARIES: raw::tone::Primaries = raw::tone::Primaries { inset: [0.1, 0.1, 0.15], rotation: [0.0; 3], purity: 1.0 };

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
/// Detail limit of Shadows/Highlights of process 4 ([`develop::tone_eq::DetailLimit`]), chosen by measurement on five
/// RAWs (two meadows in evening shade, dune grass, forest and snow, bare tree against an evening sky) at Shadows
/// +30/+60/+100 and Highlights −60, against 1.8.1 and against plain exposure, and on the halo comparison of
/// 05.12.2026 (`docs/analyse-schatten-matsch-2026-12-06.md`):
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
pub const SH_DETAIL_LIMIT: develop::tone_eq::DetailLimit = develop::tone_eq::DetailLimit {
    fine: develop::tone_eq::DetailLevel { sigma: 1.0, tau: 0.5, radius: 2.0, inv_kappa2: 16.0, inner_inv_kappa2: 0.0, texture_kappa2: 0.0, self_weight: 0.0 },
    mid: Some(develop::tone_eq::DetailLevel { sigma: 2.0, tau: 1.0, radius: 3.0, inv_kappa2: 8.0, inner_inv_kappa2: 8.0, texture_kappa2: 0.005, self_weight: 0.0 }),
    coarse: Some(SH_COARSE),
};

/// Coarse level of the detail limit ([`develop::tone_eq::DetailLimit::coarse`]), only for Highlights lowered (the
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
pub const SH_COARSE: develop::tone_eq::DetailLevel = develop::tone_eq::DetailLevel { sigma: 1.5, tau: 1.0, radius: 5.0, inv_kappa2: 4.0, inner_inv_kappa2: 8.0, texture_kappa2: 0.0, self_weight: 0.5 };

/// Does this edit render Shadows/Highlights with the detail limit (process 4, a slider set, developed view)?
pub fn sh_detail_needed(s: &Settings) -> bool {
    sh_needed(s) && develop::process::sh_keeps_detail(s)
}

/// The tone-equalizer stage of Shadows/Highlights (process 3 and later) for the masks `tm`, with exposure `ev` acting
/// after it: the curve [`sh_curve`] on the edge-preserving mask, in process 4 with the detail limit and counted by the
/// noise brake. `None` when Shadows/Highlights do not act. Shared by the CPU stage ([`prepare`]) and the GPU
/// pack (`RawDoc::gpu_toneq`).
pub fn sh_apply<'a>(s: &Settings, tm: &'a ToneMasks, ev: f32) -> Option<develop::tone_eq::Apply<'a>> {
    let mask = tm.sh.as_ref()?;
    let detail = develop::process::sh_keeps_detail(s).then_some(SH_DETAIL_LIMIT);
    let brake = detail.is_some();
    Some(develop::tone_eq::Apply::new(&sh_mask_settings(), mask, ev, false).with_extra(sh_curve(s)).with_detail_limit(detail).with_brake(brake))
}

/// Do Shadows/Highlights of this edit act through the tone equalizer's mask (process 3, a slider set)?
pub fn sh_on_toneq(s: &Settings) -> bool {
    develop::process::narrow_tone_zones(s) && (s.shadow != 0.0 || s.highlight != 0.0)
}

/// Shadows/Highlights of process 3 as an added curve of the tone equalizer ([`develop::tone_eq::ExtraCurve`]): the
/// narrow zones of [`tone_zones`] over the zone brightness (0 EV = white, middle gray at log2 0.1845), every falling
/// stretch limited to [`SH_MAX_FALL`], on the equalizer's mask with the settings [`sh_mask_settings`].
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
/// ([`SH_COARSE`], [`develop::tone_eq::ExtraCurve::with_coarse_from`]); Shadows and Highlights raised keep the fine and
/// mid decision.
pub fn sh_curve(s: &Settings) -> Option<develop::tone_eq::ExtraCurve> {
    if !sh_on_toneq(s) {
        return None;
    }
    let (sh, hl) = (s.shadow.clamp(-1.0, 1.0) as f32, s.highlight.clamp(-1.0, 1.0) as f32);
    let mid = raw::tone::MID_GRAY.log2();
    // both zones are exactly 0 at −0.3 EV relative to middle gray: integrate the limited slope outwards from there
    let anchor = -0.3 + mid;
    Some(develop::tone_eq::ExtraCurve::monotone(|z| tone_zones(sh, hl, z - mid, true), -16.0, 4.0, anchor, SH_MAX_FALL).with_coarse_from((hl < 0.0).then_some(anchor)))
}

/// Mask of Shadows/Highlights of process 3: the tone equalizer's guided filter with its default smoothing (diameter
/// 5 % of the long edge) and the highest edge sharpness (ε = 1/64 EV²). With the equalizer's default sharpness (0.5,
/// ε = 1/4 EV²) a grey horse head against a bright sky still kept half of the old dark rim (−3 L* next to the edge,
/// synthetic test scene); with 1.0 it is gone (−0.5 L*). The price: texture with more than ≈ 0.1 EV of contrast is
/// followed partly by the mask, so a strong Shadows/Highlights setting compresses it a little, like a tone curve does
/// (fur detail kept 0.54 at Highlights −100 against 0.50 with the old map).
pub fn sh_mask_settings() -> develop::tone_eq::ToneEq {
    develop::tone_eq::ToneEq { edges: 1.0, ..Default::default() }
}

/// Does this edit run the tone-equalizer stage (its own sliders or "show mask", or Shadows/Highlights of process 3)?
pub fn toneq_needed(s: &Settings) -> bool {
    develop::tone_eq::needed(s) || sh_needed(s)
}

/// Do Shadows/Highlights of process 3 act in this view (a slider set, the developed image)?
pub fn sh_needed(s: &Settings) -> bool {
    s.view == develop::View::Developed && sh_on_toneq(s)
}

/// Masks of the tone-equalizer stage of an image or a part of it: the equalizer's own (its settings) and the one of
/// Shadows/Highlights of process 3 and later ([`sh_mask_settings`]); each only when needed.
#[derive(Clone, Default)]
pub struct ToneMasks {
    pub eq: Option<develop::tone_eq::Mask>,
    pub sh: Option<develop::tone_eq::Mask>,
}

pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Encoding linear → sRGB (0 … 1) as a table over 0 … 1 linear (65 536 steps).
fn encode_lut() -> &'static [f32] {
    static LUT: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| (0..=65536).map(|i| raw::srgb_oetf(i as f32 / 65536.0)).collect())
}

#[inline]
fn encode(v: f32) -> f32 {
    let t = v.clamp(0.0, 1.0) * 65536.0;
    let i = (t as usize).min(65535);
    let f = t - i as f32;
    let l = encode_lut();
    l[i] + f * (l[i + 1] - l[i])
}

impl Params {
    pub fn new(doc: &RawDoc, s: &Settings) -> Self {
        let r = &s.raw;
        let wb_shot = doc.info.wb.unwrap_or([1.0; 3]);
        let n_shot = [1.0 / wb_shot[0], 1.0, 1.0 / wb_shot[2]].map(|v| v * wb_shot[1]);
        let n_target = doc.target_neutral(s).unwrap_or(n_shot);
        let scale_wb = [n_shot[0] / n_target[0], n_shot[1] / n_target[1], n_shot[2] / n_target[2]];
        let ab = doc.info.analog_balance.map(color::diag).unwrap_or(color::diag([1.0; 3]));
        let ws_xyz = color::rec2020_to_xyz_d65();
        // a camera profile (DCP) brings its own matrices and tables; without it (or unreadable) the file's matrices
        // linear scene rendering: no tone curve (contrast as for finished images), no camera profile tables, look, hue
        // table or saturation correction
        let linear = doc.is_linear(s);
        let profile = if doc.finished || doc.apple.is_some() || linear { None } else { r.camera_profile.as_deref().and_then(camera_profile) };
        let cal = profile.as_ref().map_or(&doc.info.calibration, |p| &p.calibration);
        let det = color::determine(n_target, cal, &ab);
        let cam_xyz = det.map(|f| f.camera_to_xyz_d50).unwrap_or(doc.cam_xyz_shot);
        let dcp = profile.as_ref().and_then(|p| raw::dcp::Stage::new(p, &ws_xyz, det.map_or(0.5, |d| d.weight), s.exposure as f32, std::env::var_os("GRAINEO_DCP_NO_LOOK").is_none()));
        let cam_ws = color::mul(&color::xyz_d50_to(&ws_xyz), &cam_xyz);
        let ws_srgb = color::mul(&color::inv(&color::srgb_to_xyz_d65()).expect("sRGB"), &ws_xyz);
        let ev = doc.base_ev_for(s) + s.exposure as f32;
        let gain = ev.exp2();
        let m = color::mul(&cam_ws, &color::diag(scale_wb)).map(|row| row.map(|v| v * gain));
        // calibration (primaries) acts like a modified profile: in the working space after the camera matrix
        let m = crate::calibration::matrix(&r.calibration).map_or(m, |k| color::mul(&k, &m));
        // colour chart correction (develop::color_checker): measured in the same linear Rec. 2020 working space
        let m = s.chart.as_ref().map_or(m, |c| color::mul(&c.matrix, &m));
        let c = s.contrast.clamp(-1.0, 1.0) as f32;
        let mut look = if s.film.is_active() { None } else { doc.look_for(s) };
        // A bundled camera look (picture style) is a table fitted to the camera JPEG on the plain standard development:
        // without the per-camera saturation correction and without the camera hue table (`std_look`). It already
        // contains the camera's saturation, so on top of the correction it desaturated twice (Ricoh GR IIIx
        // "Positivfilm" ΔC* -4 against the camera JPEG). With such a look both are left out, as in the fit.
        // Film profiles are not fitted on graineo's development: unchanged.
        // a camera profile is the colour of the development: no per-camera saturation or hue table on top
        let mut camera_look = profile.is_some() || (look.is_some() && doc.look_name(s).is_some_and(|n| !n.starts_with("film:")));
        let mut look_amount = s.profile_amount.clamp(0.0, 1.0);
        // A learned look (`crate::learn`) is the standard of its camera and style: it stands in for the hue table and
        // the saturation correction (it was fitted on the development without them), so they never act twice; its
        // strength is its own. Only for a neutral photo without film; a chosen look or film wins.
        if look.is_none() && !s.film.is_active() && !linear {
            if let Some((l, a)) = doc.learned_look() {
                look = Some(l);
                look_amount = a.clamp(0.0, 1.0);
                camera_look = true;
            }
        }
        let plain = doc.plain.load(std::sync::atomic::Ordering::Relaxed) || linear;
        // per-camera saturation of the standard development (only for RAWs; finished images skip the curve)
        let saturation = if doc.finished || doc.apple.is_some() || camera_look || plain { 1.0 } else { raw::development::camera_saturation_for(&doc.info.maker, &doc.info.model, s.process) };
        // process 2: inset primaries around the curve, so bright saturated colours run smoothly to white
        let primaries = (develop::process::modern(s) && !doc.finished && !linear).then_some(SIGMOID_PRIMARIES);
        let tone = Sigmoid { contrast: 1.8 * (0.55 * c).exp2(), saturation, primaries, ..raw::development::default_tone() };
        let std_look = if camera_look || plain { None } else { doc.std_look.clone() };
        let curve = ToneCurve::new(tone);
        // finished images have no sigmoid (no white to roll towards)
        let roll_reach = if doc.finished { 0.0 } else { raw::tone::whites_roll_reach(r.whites.clamp(-1.0, 1.0)) };
        let roll_white = if roll_reach > 0.0 && !linear { curve.scene_white(raw::tone::ROLL_WHITE_LEVEL) } else { 1.0 };
        let narrow = develop::process::narrow_tone_zones(s);
        Params {
            m,
            lum: ws_xyz[1],
            ws_srgb,
            curve,
            finished: (doc.finished || linear).then_some(c),
            shadows: if narrow { 0.0 } else { s.shadow.clamp(-1.0, 1.0) as f32 },
            highlights: if narrow { 0.0 } else { s.highlight.clamp(-1.0, 1.0) as f32 },
            whites: r.whites.clamp(-1.0, 1.0),
            blacks: r.blacks.clamp(-1.0, 1.0),
            roll_reach,
            roll_white,
            dcp,
            ev,
            look,
            look_amount,
            std_look,
            saturation: s.saturation.clamp(-1.0, 1.0),
            vibrance: s.vibrance.clamp(-1.0, 1.0),
            mono: s.monochrome,
            gray_mix: s.gray_mix,
            shadow_tint: r.calibration[6].clamp(-1.0, 1.0) * crate::calibration::shadow_ev(),
            brake: s.noise_brake.exponents().filter(|_| brake_active(s)).map(|(le, ce)| crate::gpu::GpuBrake { exposure: s.exposure as f32, luma_exp: le, chroma_exp: ce }),
            // the GPU output stage of process 3 applies the tone equalizer itself ([`crate::gpu::OutputData::toneq`])
            tone_eq: s.tone_eq_mask || (develop::tone_eq::needed(s) && !narrow),
        }
    }

    /// Everything for the GPU output stage ([`crate::gpu::full`]); `camera_lum` = `RawDoc::lum()` (luminance map).
    /// None: this slider state needs features only the CPU has (camera profile tables, shadow tint, the black & white
    /// mixer, the tone equalizer of processes 1 and 2 or its mask view).
    pub fn gpu_data(&self, camera_lum: [f32; 3]) -> Option<crate::gpu::OutputData> {
        // the black & white mixer only exists in the CPU stage
        if self.dcp.is_some() || self.shadow_tint != 0.0 || self.tone_eq || (self.mono && self.gray_mix.iter().any(|v| *v != 0.0)) {
            return None;
        }
        let flatten_table = |t: &[[f32; 3]]| -> Vec<f32> { t.iter().flatten().copied().collect() };
        let tone = self.curve.parameter();
        Some(crate::gpu::OutputData {
            m: self.m,
            lum: self.lum,
            ws_srgb: self.ws_srgb,
            camera_lum,
            tone: self.curve.table().to_vec(),
            hue: tone.hue,
            curve_saturation: tone.saturation,
            primaries: self.curve.primaries_matrices(),
            ev: self.ev,
            shadows: self.shadows,
            highlights: self.highlights,
            whites: self.whites,
            blacks: self.blacks,
            roll_reach: self.roll_reach,
            roll_white: self.roll_white,
            saturation: self.saturation,
            vibrance: self.vibrance,
            mono: self.mono,
            std_look: self.std_look.as_ref().map(|l| flatten_table(l.table().1)),
            look: self.look.as_ref().map(|l| {
                let (n, d) = l.table();
                (n, flatten_table(d))
            }),
            look_amount: self.look_amount,
            look_tetrahedral: self.look.as_ref().is_some_and(|l| l.tetrahedral()),
            haze: None,
            fill: None,
            toneq: None,
            brake: self.brake,
            kind: crate::gpu::OutKind::Encoded,
            keep: false,
            false_color: None,
            finished: self.finished,
        })
    }

    /// Exposure correction (EV) from shadows/highlights (map `m`: log2 luminance of the surroundings before
    /// exposure) and whites/blacks (`x`: log2 luminance of the pixel relative to middle gray).
    #[inline]
    fn equalizer(&self, x: f32, m: f32) -> f32 {
        let mut ev = self.equalizer_without_blacks(x, m);
        if self.blacks != 0.0 {
            ev += blacks_ev(self.blacks, x);
        }
        ev
    }

    /// [`Self::equalizer`] without the blacks slider (which [`crate::blacks::scale`] applies noise-robustly).
    #[inline]
    fn equalizer_without_blacks(&self, x: f32, m: f32) -> f32 {
        let mut ev = 0.0;
        if self.shadows != 0.0 || self.highlights != 0.0 {
            // surroundings relative to middle gray (exposure included)
            let u = m + self.ev - (raw::tone::MID_GRAY).log2();
            ev += tone_zones(self.shadows, self.highlights, u, false);
        }
        if self.whites != 0.0 {
            ev += 1.1 * self.whites * smoothstep(0.3, 2.8, x);
        }
        ev
    }

    /// Brightening of pixel `p` with surroundings `m` in EV that the noise brake acts on: positive exposure plus the
    /// positive part of the shadows/whites/blacks equalizer.
    fn brightening_ev(&self, p: [f32; 3], m: f32, exposure: f32) -> f32 {
        let v = color::mulv(&self.m, p);
        let y = (self.lum[0] * v[0] + self.lum[1] * v[1] + self.lum[2] * v[2]).max(1e-9);
        let x = (y / raw::tone::MID_GRAY).log2();
        exposure.max(0.0) + self.equalizer(x, m).max(0.0)
    }

    /// Scene-linear pixel in the working space (after exposure and equalizer).
    #[inline]
    fn scene(&self, p: [f32; 3], m: f32) -> [f32; 3] {
        let mut v = color::mulv(&self.m, p);
        if let Some(d) = &self.dcp {
            v = d.apply(v);
        }
        let y = (self.lum[0] * v[0] + self.lum[1] * v[1] + self.lum[2] * v[2]).max(1e-9);
        let x = (y / raw::tone::MID_GRAY).log2();
        let mut v = crate::blacks::scale(v, self.lum, self.equalizer_without_blacks(x, m), self.blacks);
        // Whites down: also bring lights over white back under it (one gain, hue kept)
        if self.roll_reach > 0.0 {
            v = raw::tone::whites_roll(v, self.roll_reach, self.roll_white);
        }
        if self.shadow_tint != 0.0 {
            // shadow tint: lower (+) or raise (−) green in the shadows (below about 2 EV under middle gray)
            v[1] *= (-self.shadow_tint * (1.0 - smoothstep(-4.0, 0.0, x))).exp2();
        }
        v
    }

    /// Gray value with the black & white mixer: luminance is raised or lowered depending on the pixel's hue (weights of the eight color ranges),
    /// no effect on gray tones. `y` = luminance, `s` = linear RGB before the conversion.
    #[inline]
    fn gray(&self, s: [f32; 3], y: f32) -> f32 {
        if self.gray_mix.iter().all(|v| *v == 0.0) {
            return y;
        }
        let e = [s[0].max(0.0), s[1].max(0.0), s[2].max(0.0)];
        let (h, sat, _) = develop::look::rgb_to_hsv(e);
        if sat < 0.01 {
            return y;
        }
        let w = develop::look::hsl_weights(h);
        let dl: f32 = (0..8).map(|i| w[i] * self.gray_mix[i]).sum();
        y * (1.0 + dl * GRAY_MIXER_FACTOR * (sat * 2.5).min(1.0))
    }

    pub(crate) fn pixel_extended(&self, p: [f32; 3], m: f32) -> [f32; 3] {
        // A camera or film look is a table on the sRGB cube (its result lies in 0 … 1): bring the colors
        // into sRGB exactly as the export does (desaturate towards the luminance, then clip) and only then
        // apply it. Otherwise the display saw extended values the table does not cover – a black & white
        // look kept saturated stage light visibly colored – and display and export differed.
        if self.look.is_some() {
            return self.pixel(p, m);
        }
        let v = self.scene(p, m);
        let t = match self.finished {
            None => self.curve.pixel(v, self.lum),
            Some(c) => contrast_finished(v, c, self.lum),
        };
        let mut s = color::mulv(&self.ws_srgb, t);
        if let Some(l) = &self.std_look {
            s = l.apply(s);
        }
        if self.saturation != 0.0 || self.vibrance != 0.0 {
            s = presence(s, self.saturation, self.vibrance);
        }
        let y=0.2126*s[0]+0.7152*s[1]+0.0722*s[2];
        if self.mono{s=[self.gray(s,y);3];}
        let mut e=s.map(graineo_color::srgb_encode);
        if let Some(l)=&self.look{let o=l.pixel(e);let a=self.look_amount;e=std::array::from_fn(|c|e[c]+a*(o[c]-e[c]));}
        e
    }

    fn pixel(&self, p: [f32; 3], m: f32) -> [f32; 3] {
        let v = self.scene(p, m);
        let t = match self.finished {
            None => self.curve.pixel(v, self.lum),
            Some(c) => contrast_finished(v, c, self.lum),
        };
        let mut s = color::mulv(&self.ws_srgb, t);
        if let Some(l) = &self.std_look {
            s = l.apply(s);
        }
        if self.saturation != 0.0 || self.vibrance != 0.0 {
            s = presence(s, self.saturation, self.vibrance);
        }
        // gamut: desaturate negative components towards the luminance
        let y = 0.2126 * s[0] + 0.7152 * s[1] + 0.0722 * s[2];
        let mn = s[0].min(s[1]).min(s[2]);
        if mn < 0.0 && y > 0.0 {
            let f = y / (y - mn);
            s = [y + f * (s[0] - y), y + f * (s[1] - y), y + f * (s[2] - y)];
        }
        if self.mono {
            s = [self.gray(s, y).max(0.0); 3];
        }
        let mut e = [encode(s[0]), encode(s[1]), encode(s[2])];
        if let Some(l) = &self.look {
            let o = l.pixel(e);
            let a = self.look_amount;
            e = [e[0] + a * (o[0] - e[0]), e[1] + a * (o[1] - e[1]), e[2] + a * (o[2] - e[2])];
        }
        e
    }
}

/// Camera profile (DCP) at `path`, read once per process and kept (profiles are small; the file is only read).
/// `stored` is the settings value (`cameraProfile`): a profile file name resolved against the profile folders
/// (`raw::dcp::resolve`); paths outside those folders are never opened.
pub fn camera_profile(stored: &str) -> Option<Arc<raw::dcp::Profile>> {
    let path = stored;
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Option<Arc<raw::dcp::Profile>>>>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(p) = cache.lock().ok()?.get(path) {
        return p.clone();
    }
    let p = raw::dcp::resolve(path).and_then(|f| raw::dcp::Profile::load(&f)).map(Arc::new);
    if p.is_none() {
        eprintln!("camera profile not readable: {path}");
    }
    cache.lock().ok()?.insert(path.to_string(), p.clone());
    p
}

/// Contrast for finished images: slope in log space around middle gray, softly
/// limited towards white (hue is kept: all channels with the same factor).
#[inline]
fn contrast_finished(v: [f32; 3], c: f32, lum: [f32; 3]) -> [f32; 3] {
    if c == 0.0 {
        return v;
    }
    let y = (lum[0] * v[0] + lum[1] * v[1] + lum[2] * v[2]).max(1e-6);
    let g = raw::tone::MID_GRAY;
    let k = 1.0 + 0.6 * c;
    let mut y2 = g * (y / g).powf(k);
    // do not steepen beyond 1
    if y2 > 1.0 && y <= 1.0 {
        y2 = 1.0 - (1.0 - y).max(0.0) * 0.5;
    }
    let f = y2 / y;
    [v[0] * f, v[1] * f, v[2] * f]
}

/// Saturation (uniform) and vibrance (stronger for muted colors) as in [`develop`] (linear, around
/// the Rec. 709 luminance).
#[inline]
fn presence(rgb: [f32; 3], saturation: f32, vibrance: f32) -> [f32; 3] {
    let y = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    let (mx, mn) = (rgb[0].max(rgb[1]).max(rgb[2]), rgb[0].min(rgb[1]).min(rgb[2]));
    let current = if mx > 1e-6 { ((mx - mn) / mx).clamp(0.0, 1.0) } else { 0.0 };
    let v = if vibrance > 0.0 { vibrance * (1.0 - current).powi(2) } else { vibrance * current };
    let k = ((1.0 + saturation) * (1.0 + v)).max(0.0);
    [y + (rgb[0] - y) * k, y + (rgb[1] - y) * k, y + (rgb[2] - y) * k]
}

/// Output without look stage: `px` (w×h) with luminance map `mask` (same size).
pub fn output(doc: &RawDoc, px: &[[f32; 3]], w: usize, h: usize, mask: &[f32], s: &Settings, geo: Geo) -> Rgb16 {
    let p = Params::new(doc, s);
    if s.film.is_active() {
        let scene = scene_linear(&p, px, w, h, mask);
        match develop::film::develop(&scene, &s.film, geo) {
            Ok(img) => return img,
            Err(e) => eprintln!("film simulation: {e}"),
        }
    }
    let _t = crate::timings::Stage::new(if w * h > 4_000_000 { "CPU Ausgabe (Ton/Farbe)" } else { "CPU Ausgabe (Vorschau)" });
    let mut data = vec![0u16; w * h * 3];
    data.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| output_row(&p, &px[y * w..(y + 1) * w], &mask[y * w..(y + 1) * w], row));
    Rgb16 { width: w, height: h, data }
}

/// One row of the output stage (tone, colour, encoding to 16 bit). On x86_64 also compiled for AVX2+FMA and chosen at
/// run time; Rust never contracts `a * b + c`, so both versions compute the same bits.
#[inline(always)]
fn output_row_impl(p: &Params, src: &[[f32; 3]], mk: &[f32], row: &mut [u16]) {
    for (x, o) in row.chunks_exact_mut(3).enumerate() {
        let e = p.pixel(src[x], mk[x]);
        for c in 0..3 {
            o[c] = (e[c].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
        }
    }
}

/// Runs the AVX2+FMA build of [`output_row_impl`] when the CPU has both (x86_64, chosen once per process;
/// `GRAINEO_SIMD=base` forces the baseline), otherwise the baseline.
#[allow(clippy::too_many_arguments)]
fn output_row(p: &Params, src: &[[f32; 3]], mk: &[f32], row: &mut [u16]) {
    #[cfg(target_arch = "x86_64")]
    if develop::simd::avx2_fma() {
        // SAFETY: AVX2 and FMA were detected at run time.
        return unsafe { output_row_avx2(p, src, mk, row) };
    }
    output_row_impl(p, src, mk, row)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn output_row_avx2(p: &Params, src: &[[f32; 3]], mk: &[f32], row: &mut [u16]) {
    output_row_impl(p, src, mk, row)
}

/// Scene-linear sRGB (middle gray 0.184) for the film simulation.
pub fn scene_linear(p: &Params, px: &[[f32; 3]], w: usize, h: usize, mask: &[f32]) -> Linear {
    let mut data = vec![0f32; w * h * 3];
    data.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(3).enumerate() {
            let i = y * w + x;
            let v = p.scene(px[i], mask[i]);
            let s = color::mulv(&p.ws_srgb, v);
            // middle gray of the sigmoid curve (0.1845) ≈ 0.184 of the film simulation
            o.copy_from_slice(&[s[0].max(0.0), s[1].max(0.0), s[2].max(0.0)]);
        }
    });
    Linear { mono: false, haze: None, toneq: None, width: w, height: h, data, detail: None }
}

/// With film intensity (blend against the output without film), then texture and look stage.
/// Do dehaze or the noise brake need the CPU preparation step ([`prepare`])?
pub fn needs_prepare(s: &Settings) -> bool {
    s.dehaze != 0.0 || s.fill_light != 0.0 || brake_active(s) || toneq_needed(s)
}

/// Is the noise brake effective for these settings (any brightening by exposure, shadows, whites or Fill Light)?
pub fn brake_active(s: &Settings) -> bool {
    s.noise_brake.exponents().is_some() && (s.exposure > 0.0 || s.shadow > 0.0 || s.raw.whites > 0.0 || s.fill_light > 0.0)
}

/// Dehaze, Fill Light and noise brake on the linear, white-balanced camera values before the output stage.
/// `fill`: Fill Light of the whole image for `px` ([`crate::RawDoc::fill_for`]); `None` → computed for `px` (whole
/// image). Its gain follows the noise brake (which counts it as brightening), before the tone equalizer.
/// `haze`: analysis of the whole image (cropped for regions) so that crops match the full view; `None` → computed
/// for `px` (whole image). The noise brake lifts the edge-preserving base layer with the full brightening of the
/// pixel but colour detail not at all and luminance detail only partly (see `develop::lift::Brake`).
/// `base`: cached brake base layer of `px` (computed here if `None`).
/// Then the tone equalizer: exposure per brightness zone (`toneq`: mask of the whole image, resampled to `px`; `None` →
/// computed for `px` as a whole image), applied as a factor on all three channels before the output stage, i.e. right
/// after exposure in the scene-linear chain.
#[allow(clippy::too_many_arguments)]
pub fn prepare(doc: &RawDoc, px: &[[f32; 3]], w: usize, h: usize, mask: &[f32], s: &Settings, haze: Option<&develop::dehaze::HazeField>, fill: Option<&crate::fill_light::FillField>, toneq: Option<&ToneMasks>, base: Option<Vec<f32>>) -> Option<Vec<[f32; 3]>> {
    if !needs_prepare(s) {
        return None;
    }
    // Fill Light gain per pixel, from the pixel before dehaze (as the map of Sigma's pipeline)
    let own_fill;
    let fill = match fill {
        Some(f) => Some(f),
        None if s.fill_light != 0.0 => {
            own_fill = doc.fill_of(px, w, h, s);
            Some(&own_fill)
        }
        None => None,
    };
    let fill_gain: Option<Vec<f32>> = fill.map(|f| px.par_iter().enumerate().map(|(k, p)| f.factor(k % w, k / w, *p)).collect());
    let mut out: Vec<[f32; 3]> = px.to_vec();
    let mut base = base;
    if s.dehaze != 0.0 {
        let own;
        let field = match haze {
            Some(f) => f,
            None => {
                own = develop::companions::haze(develop::companions::Picture { data: px.as_flattened(), width: w, height: h });
                &own
            }
        };
        if let Some(dz) = field.at(s.dehaze, s.sky_protect, [1.0; 3]) {
            out.par_iter_mut().enumerate().for_each(|(k, p)| *p = dz.pixel(k, *p));
            // the cached base layer follows the same per-pixel dehaze step
            if let Some(b) = base.as_mut() {
                b.par_chunks_mut(3).enumerate().for_each(|(k, q)| {
                    let v = dz.pixel(k, [q[0], q[1], q[2]]);
                    q.copy_from_slice(&v);
                });
            }
        }
    }
    // process 4: the masks before the noise brake, which counts the brightening by Shadows/Highlights (masks handed in
    // come from the preview stage and do not depend on it; process 3 keeps its order)
    let mut masks = if sh_detail_needed(s) { tone_masks(&out, w, h, s, toneq) } else { None };
    let ev = doc.base_ev_for(s) + s.exposure as f32;
    if let Some((le, ce)) = s.noise_brake.exponents().filter(|_| brake_active(s)) {
        let p = Params::new(doc, s);
        let sh_lift = masks.as_ref().and_then(|tm| sh_apply(s, tm, ev));
        let brake = match base {
            Some(b) if b.len() == w * h * 3 => develop::lift::Brake::from_base(b, le, ce),
            _ => {
                let flat: Vec<f32> = out.iter().flatten().copied().collect();
                develop::lift::Brake::new(&flat, w, h, le, ce)
            }
        };
        let exposure = s.exposure as f32;
        out.par_iter_mut().enumerate().for_each(|(k, v)| {
            let mut lift = p.brightening_ev(*v, mask[k], exposure);
            if let Some(t) = &sh_lift {
                lift += t.brightening_ev(k % w, k / w, *v);
            }
            if let Some(f) = &fill_gain {
                lift += f[k].log2().max(0.0);
            }
            let g = lift.exp2();
            if g > 1.0 {
                // pre-shrink the detail so that the following uniform gain g amplifies it only by g^exp
                let q = brake.apply(*v, brake.base(k), g);
                *v = q.map(|c| c / g);
            }
        });
    }
    if let Some(f) = &fill_gain {
        out.par_iter_mut().zip(f).for_each(|(v, g)| *v = v.map(|c| c * g));
    }
    if masks.is_none() {
        masks = tone_masks(&out, w, h, s, toneq);
    }
    if let Some(tm) = masks {
        let eq = tm.eq.as_ref().map(|m| develop::tone_eq::Apply::new(&s.tone_eq, m, ev, false));
        let sh = sh_apply(s, &tm, ev);
        out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                // both gains from the same pixel (the GPU stage does the same, gpu_out.wgsl teq_gain)
                let mut g = eq.as_ref().map_or(1.0, |t| t.gain(x, y, *v));
                if let Some(t) = &sh {
                    g *= t.gain(x, y, *v);
                }
                *v = v.map(|c| c * g);
            }
        });
    }
    Some(out)
}

/// Tone equalizer mask for `px` (`w × h`): the one handed in, else computed for `px` as a whole image. `None` when the
/// settings do not need it.
/// Masks for `px` (`w × h`): the ones handed in, else computed for `px` as a whole image. `None` when the stage does
/// not run.
fn tone_masks(px: &[[f32; 3]], w: usize, h: usize, s: &Settings, given: Option<&ToneMasks>) -> Option<ToneMasks> {
    if !toneq_needed(s) {
        return None;
    }
    let mut flat: Option<Vec<f32>> = None;
    let mut one = |given: Option<&develop::tone_eq::Mask>, t: &develop::tone_eq::ToneEq| {
        let data: &[f32] = match given {
            Some(m) if m.grid().fits(t) && (m.width, m.height) == (w, h) => &[],
            _ => flat.get_or_insert_with(|| px.iter().flatten().copied().collect()),
        };
        develop::tone_eq::mask_for(given, data, w, h, 1.0, t)
    };
    let eq = develop::tone_eq::needed(s).then(|| one(given.and_then(|g| g.eq.as_ref()), &s.tone_eq));
    let sh = sh_needed(s).then(|| one(given.and_then(|g| g.sh.as_ref()), &sh_mask_settings()));
    Some(ToneMasks { eq, sh })
}
fn toneq_mask_image(doc: &RawDoc, px: &[[f32; 3]], w: usize, h: usize, s: &Settings, toneq: Option<&ToneMasks>) -> Option<Rgb16> {
    if !s.tone_eq_mask {
        return None;
    }
    let m = tone_masks(px, w, h, s, toneq)?.eq?;
    let t = develop::tone_eq::Apply::new(&s.tone_eq, &m, doc.base_ev_for(s) + s.exposure as f32, true);
    let mut data = vec![0u16; w * h * 3];
    data.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let v = (t.mask_grey(x, y, px[y * w + x]) * 65535.0 + 0.5) as u16;
            row[x * 3..x * 3 + 3].fill(v);
        }
    });
    Some(Rgb16 { width: w, height: h, data })
}

pub fn render_finished(doc: &RawDoc, px: &[[f32; 3]], w: usize, h: usize, mask: &[f32], s: &Settings, geo: Geo) -> Rgb16 {
    render_finished_haze(doc, px, w, h, mask, s, geo, None, None, None, None)
}

/// Like [`render_finished`] with the dehaze and Fill Light analyses of the whole image (cropped for regions).
#[allow(clippy::too_many_arguments)]
pub fn render_finished_haze(doc: &RawDoc, px: &[[f32; 3]], w: usize, h: usize, mask: &[f32], s: &Settings, geo: Geo, haze: Option<&develop::dehaze::HazeField>, fill: Option<&crate::fill_light::FillField>, toneq: Option<&ToneMasks>, base: Option<Vec<f32>>) -> Rgb16 {
    if let Some(img) = toneq_mask_image(doc, px, w, h, s, toneq) {
        return img;
    }
    let prepared = prepare(doc, px, w, h, mask, s, haze, fill, toneq, base);
    let px: &[[f32; 3]] = prepared.as_deref().unwrap_or(px);
    let log = std::env::var_os("GRAINEO_LOG").is_some() && w * h > 4_000_000;
    let t = sysdirs::clock::Instant::now();
    let mut img = output(doc, px, w, h, mask, s, geo);
    if log {
        eprintln!("render {w}×{h}: output {:.0?}", t.elapsed());
    }
    if s.film.is_active() && s.profile_amount < 1.0 {
        let mut n = s.clone();
        n.film.active = false;
        n.profile_amount = 1.0;
        let base = output(doc, px, w, h, mask, &n, geo);
        develop::profile::blend(&mut img, &base, s.profile_amount.clamp(0.0, 1.0));
    }
    // X-Trans: false colors at fine edges (full resolution only; the preview bins the pixels)
    if let Some(strength) = doc.false_color_strength(s, full_resolution(geo)) {
        crate::false_color::suppress(&mut img, strength);
    }
    if s.raw.texture != 0.0 && !develop::process::modern(s) {
        structure(&mut img, s.raw.texture, geo.scale);
    }
    let t = sysdirs::clock::Instant::now();
    develop::look::apply(&mut img, s, geo);
    crate::timings::lap("Look-Stufe (CPU)", t.elapsed());
    if log {
        eprintln!("render {w}×{h}: look stage {:.0?}", t.elapsed());
    }
    img
}

/// Output pixel = image pixel (full resolution or a crop of it): not the downscaled preview (scale > 1), whose binned pixels
/// have no demosaicing false colors, and not an enlarged crop (scale < 1).
pub fn full_resolution(geo: Geo) -> bool {
    (0.999..=1.001).contains(&geo.scale)
}

/// Texture (imported from Lightroom's "Texture"): boost or smooth fine detail around radius ≈ 3 image pixels,
/// on the luminance (channels in proportion), edges are not inflated (limiting).
pub fn structure(img: &mut Rgb16, amount: f32, scale: f32) {
    let (w, h) = (img.width, img.height);
    if w < 8 || h < 8 {
        return;
    }
    let l: Vec<f32> = img.data.par_chunks(3).map(|p| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 65535.0).collect();
    let r = ((2.5 / scale.max(1.0)).round() as usize).max(1);
    let b = box_blur(&box_blur(&l, w, h, r), w, h, r);
    let k = amount.clamp(-1.0, 1.0) * if amount > 0.0 { 1.2 } else { 0.8 };
    img.data.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let i = y * w + x;
            let li = l[i];
            if li <= 1e-5 {
                continue;
            }
            let d = (li - b[i]).clamp(-0.08, 0.08);
            let t = (li + k * d).max(0.0);
            let f = (t / li).clamp(0.0, 3.0);
            for c in 0..3 {
                let v = &mut row[x * 3 + c];
                *v = (*v as f32 * f).clamp(0.0, 65535.0) as u16;
            }
        }
    });
}

/// Box filter (horizontal + vertical), radius `r`.
pub fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, o)| {
        let s = &src[y * w..(y + 1) * w];
        let mut acc = 0f32;
        let n = (2 * r + 1) as f32;
        for i in 0..=2 * r {
            acc += s[i.saturating_sub(r).min(w - 1)];
        }
        for x in 0..w {
            o[x] = acc / n;
            let add = s[(x + r + 1).min(w - 1)];
            let sub = s[x.saturating_sub(r)];
            acc += add - sub;
        }
    });
    let mut out = vec![0f32; w * h];
    // vertical: column-wise over row blocks
    out.par_chunks_mut(w).enumerate().for_each(|(y, o)| {
        let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
        let n = (b - a + 1) as f32;
        for yy in a..=b {
            let s = &tmp[yy * w..(yy + 1) * w];
            for (v, &t) in o.iter_mut().zip(s) {
                *v += t;
            }
        }
        for v in o.iter_mut() {
            *v /= n;
        }
    });
    out
}

/// The blacks slider's curve, shared with the local corrections (same numbers for global and masked blacks).
pub use masks::{blacks_ev, BLACKS_OFFSET};

/// Shadows/Highlights of process 4 on a synthetic scene: fine texture keeps its contrast (detail limit), edges keep
/// the halo freedom of process 3. As in the app the mask is analysed on a 3× smaller copy (the preview stage) and
/// applied at full size.
#[cfg(test)]
mod detail_limit_tests {
    use super::*;
    use develop::tone_eq::{Grid, Mask};
    use std::sync::Arc;

    const W: usize = 1800;
    const H: usize = 1350;
    /// Horizon (sky above); below: texture left of `SPLIT`, flat ground right of it, a 1 EV brighter flat field right
    /// of `STEP` (a soft edge); a flat disk in the sky.
    const HORIZON: usize = 600;
    const SPLIT: usize = 800;
    const STEP: usize = 1350;
    const DISK: (f32, f32, f32) = (1300.0, 300.0, 160.0);

    /// Scene in log2 relative to middle gray: sky `sky` EV (with texture `sky_tex`), ground and disk `ground` EV,
    /// texture of `tex` EV (blades one pixel wide: a fixed pseudo-random pattern) on the left part of the ground.
    fn scene(sky: f32, sky_tex: f32, ground: f32, tex: f32) -> Vec<f32> {
        let mut r = 0x2545F491u32;
        let mut noise = || {
            r ^= r << 13;
            r ^= r >> 17;
            r ^= r << 5;
            (r as f32 / u32::MAX as f32) * 2.0 - 1.0
        };
        // uniform in −1 … 1 has a spread of 1/√3
        let unit = 3f32.sqrt();
        let mid = raw::tone::MID_GRAY.log2();
        let mut out = vec![0f32; W * H * 3];
        for y in 0..H {
            for x in 0..W {
                let (dx, dy) = (x as f32 - DISK.0, y as f32 - DISK.1);
                let n = noise() * unit;
                let ev = if y < HORIZON {
                    if dx * dx + dy * dy < DISK.2 * DISK.2 { ground } else { sky + sky_tex * n }
                } else if x < SPLIT {
                    ground + tex * n
                } else if x < STEP {
                    ground
                } else {
                    ground + 1.0
                };
                out[(y * W + x) * 3..(y * W + x) * 3 + 3].fill((ev + mid).exp2());
            }
        }
        out
    }

    /// Log2 gain per pixel of Shadows/Highlights for `process` (mask from the 3× smaller copy, as the preview stage).
    fn gains(data: &[f32], process: u8, shadow: f64, highlight: f64) -> Vec<f32> {
        let (w3, h3) = (W / 3, H / 3);
        let mut small = vec![0f32; w3 * h3 * 3];
        for y in 0..h3 {
            for x in 0..w3 {
                for c in 0..3 {
                    let mut v = 0.0;
                    for j in 0..3 {
                        for i in 0..3 {
                            v += data[((3 * y + j) * W + 3 * x + i) * 3 + c];
                        }
                    }
                    small[(y * w3 + x) * 3 + c] = v / 9.0;
                }
            }
        }
        let s = Settings { process, shadow, highlight, ..Default::default() };
        let grid = Arc::new(Grid::analyze(&small, w3, h3, 1.0, &sh_mask_settings()));
        let tm = ToneMasks { eq: None, sh: Some(Mask::resample(grid, W, H, [0, 0, W, H])) };
        let t = sh_apply(&s, &tm, 0.0).unwrap();
        (0..W * H).map(|i| t.gain(i % W, i / W, [data[3 * i], data[3 * i + 1], data[3 * i + 2]]).log2()).collect()
    }

    fn mean(v: impl Iterator<Item = f32>) -> f32 {
        let (s, n) = v.fold((0f64, 0usize), |(s, n), x| (s + x as f64, n + 1));
        (s / n.max(1) as f64) as f32
    }

    /// Detail kept in the textured rectangle `[x0, x1) × [y0, y1)`: regression of the output's deviation from its 9×9
    /// mean on the input's (1 = as before), and the mean change there (EV).
    fn texture(data: &[f32], g: &[f32], (x0, x1, y0, y1): (usize, usize, usize, usize)) -> (f32, f32) {
        let l = |i: usize| data[3 * i].log2();
        let (mut sxy, mut sxx) = (0f64, 0f64);
        let mut lift = Vec::new();
        for y in y0..y1 {
            for x in x0..x1 {
                let (mut mi, mut mo) = (0f32, 0f32);
                for j in y - 4..=y + 4 {
                    for i in x - 4..=x + 4 {
                        mi += l(j * W + i);
                        mo += l(j * W + i) + g[j * W + i];
                    }
                }
                let k = y * W + x;
                let di = l(k) - mi / 81.0;
                let dout = l(k) + g[k] - mo / 81.0;
                sxy += (di * dout) as f64;
                sxx += (di * di) as f64;
                lift.push(g[k]);
            }
        }
        ((sxy / sxx) as f32, mean(lift.into_iter()))
    }

    /// Rims (EV; 0 = no halo): mean gain 2–12 px from an edge minus the gain 40–80 px away on the same flat side, for
    /// the ground below the horizon, inside the disk and on both sides of the soft 1 EV step.
    fn rims(g: &[f32]) -> [f32; 4] {
        let ground = |a: usize, b: usize| mean((HORIZON + a..HORIZON + b).flat_map(|y| (SPLIT + 100..STEP - 100).map(move |x| y * W + x)).map(|k| g[k]));
        let disk = |a: f32, b: f32| {
            mean((0..W * H).filter(|&k| {
                let (dx, dy) = ((k % W) as f32 - DISK.0, (k / W) as f32 - DISK.1);
                let d = DISK.2 - (dx * dx + dy * dy).sqrt();
                d >= a && d < b
            }).map(|k| g[k]))
        };
        let step = |x0: usize, x1: usize| mean((HORIZON + 150..H - 50).flat_map(|y| (x0..x1).map(move |x| y * W + x)).map(|k| g[k]));
        [ground(2, 12) - ground(40, 80), disk(2.0, 12.0) - disk(40.0, 80.0), step(STEP - 12, STEP - 2) - step(STEP - 80, STEP - 40), step(STEP + 2, STEP + 12) - step(STEP + 40, STEP + 80)]
    }

    #[test]
    fn detail_limit_keeps_texture_without_halo() {
        // ground in the falling stretch of the shadows curve (−1.5 EV), blades ±0.3 EV; bright sky (+2 EV) with
        // ±0.2 EV texture (clouds) for Highlights
        let data = scene(2.0, 0.2, -1.5, 0.3);
        let ground_tex = (20, SPLIT - 20, HORIZON + 120, H - 20);
        let sky_tex = (20, DISK.0 as usize - DISK.2 as usize - 120, 20, HORIZON - 120);
        let mut bad = Vec::new();
        for (sh, hl) in [(0.3, 0.0), (0.6, 0.0), (1.0, 0.0), (0.0, -0.6), (0.0, -1.0), (1.0, -1.0)] {
            let g3 = gains(&data, develop::process::V18, sh, hl);
            let g4 = gains(&data, develop::process::V19, sh, hl);
            let tex = if sh > 0.0 { ground_tex } else { sky_tex };
            let (d3, l3) = texture(&data, &g3, tex);
            let (d4, l4) = texture(&data, &g4, tex);
            let (r3, r4) = (rims(&g3), rims(&g4));
            println!("shadows {sh:+.1} highlights {hl:+.1}: texture detail {d3:.2} → {d4:.2}, change {l3:+.2} → {l4:+.2} EV; rims ground/disk/step dark/step bright {r3:+.3?} → {r4:+.3?} EV");
            if d4 < 0.85 || d4 > 1.02 || (l4 - l3).abs() >= 0.12 {
                bad.push(format!("{sh} {hl}: texture {d4} / {l3} → {l4}"));
            }
            if r3.iter().zip(&r4).any(|(a, b)| b.abs() > a.abs() + 0.03) {
                bad.push(format!("{sh} {hl}: rims {r3:?} → {r4:?}"));
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

    /// A white dome (a shoe cap: +1.6 EV over middle gray in the centre, falling to +1.0 EV at its rim, radius 180 px)
    /// on dark ground (−3 EV), with a hard edge. Highlights −100 lowers it as one: the gain at the shoulder (the
    /// darker rim zone) stays close to the gain in the centre, so the dome keeps its shading instead of turning grey
    /// in the middle; the dark ground and the ground next to the edge do not move.
    #[test]
    fn highlights_lower_a_white_dome_evenly() {
        let mid = raw::tone::MID_GRAY.log2();
        let (cx, cy, r) = (900.0f32, 675.0f32, 180.0f32);
        let mut data = vec![0f32; W * H * 3];
        for y in 0..H {
            for x in 0..W {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / r;
                let ev = if d < 1.0 { 1.6 - 0.6 * d * d } else { -3.0 };
                data[(y * W + x) * 3..(y * W + x) * 3 + 3].fill((ev + mid).exp2());
            }
        }
        let ring = |g: &[f32], a: f32, b: f32| mean((0..W * H).filter(|&k| {
            let d = ((((k % W) as f32 - cx).powi(2) + ((k / W) as f32 - cy).powi(2)).sqrt()) / r;
            d >= a && d < b
        }).map(|k| g[k]));
        for hl in [-0.3, -0.6, -1.0] {
            let old = gains_with_highlights(&data, develop::tone_eq::DetailLimit { coarse: None, ..SH_DETAIL_LIMIT }, hl);
            let new = gains_with_highlights(&data, SH_DETAIL_LIMIT, hl);
            let ratio = |g: &[f32]| ring(g, 0.75, 0.92) / ring(g, 0.0, 0.25);
            let ground = |g: &[f32]| (ring(g, 1.03, 1.1), ring(g, 1.3, 2.0));
            println!("highlights {hl:+.1}: shoulder/centre {:.2} → {:.2} (centre {:+.2} → {:+.2} EV), ground next to the edge/away {:?} → {:?}", ratio(&old), ratio(&new), ring(&old, 0.0, 0.25), ring(&new, 0.0, 0.25), ground(&old), ground(&new));
            assert!(ratio(&new) >= 0.9 && ratio(&new) > ratio(&old) + 0.05, "{} → {}", ratio(&old), ratio(&new));
            let (near, far) = ground(&new);
            assert!(near.abs() < 0.03 && far.abs() < 0.01, "ground {near} {far}");
        }
    }

    /// Hard step white (+1.8 EV) / dark (−2 EV) with Highlights −100: the white side next to the edge is lowered like
    /// the white side far from it (no light or dark rim), the dark side stays.
    #[test]
    fn highlights_coarse_level_leaves_no_rim_at_a_white_edge() {
        let mid = raw::tone::MID_GRAY.log2();
        let mut data = vec![0f32; W * H * 3];
        for y in 0..H {
            for x in 0..W {
                let ev = if x < W / 2 { 1.8 } else { -2.0 };
                data[(y * W + x) * 3..(y * W + x) * 3 + 3].fill((ev + mid).exp2());
            }
        }
        let band = |g: &[f32], x0: usize, x1: usize| mean((100..H - 100).flat_map(|y| (x0..x1).map(move |x| y * W + x)).map(|k| g[k]));
        let g = gains_with_highlights(&data, SH_DETAIL_LIMIT, -1.0);
        let (near, far) = (band(&g, W / 2 - 12, W / 2 - 2), band(&g, W / 2 - 300, W / 2 - 200));
        let dark = band(&g, W / 2 + 2, W / 2 + 12);
        println!("white step: near {near:+.3} far {far:+.3} dark {dark:+.3} EV");
        assert!((near - far).abs() < 0.03 && dark.abs() < 0.01, "near {near} far {far} dark {dark}");
    }

    /// A small bright patch (snow in a dark forest: 24 × 24 px at +1.6 EV on −2.5 EV) has no like block near: the coarse
    /// level leaves its decision to the pixel, so Highlights lower it as before instead of sparing it.
    #[test]
    fn highlights_coarse_level_keeps_small_bright_patches() {
        let mid = raw::tone::MID_GRAY.log2();
        let mut data = vec![0f32; W * H * 3];
        for y in 0..H {
            for x in 0..W {
                let ev = if (888..912).contains(&x) && (663..687).contains(&y) { 1.6 } else { -2.5 };
                data[(y * W + x) * 3..(y * W + x) * 3 + 3].fill((ev + mid).exp2());
            }
        }
        let patch = |g: &[f32]| mean((668..682).flat_map(|y| (893..907).map(move |x| y * W + x)).map(|k| g[k]));
        let old = patch(&gains_with_highlights(&data, develop::tone_eq::DetailLimit { coarse: None, ..SH_DETAIL_LIMIT }, -1.0));
        let new = patch(&gains_with_highlights(&data, SH_DETAIL_LIMIT, -1.0));
        println!("small bright patch: {old:+.3} → {new:+.3} EV");
        assert!((new - old).abs() < 0.08, "{old} → {new}");
    }

    /// The mid level keeps the shading of leaves (blobs of ≈ 50 px, ±0.4 EV, on ground in the falling stretch of the
    /// curve): without it the mask follows the blobs and Shadows +100 flattens them; with it they keep most of their
    /// contrast. Kept contrast = 1 + regression of the log gain on the blob pattern (1 = as before).
    #[test]
    fn mid_level_keeps_leaf_shading() {
        let mid = raw::tone::MID_GRAY.log2();
        let pattern = |x: usize, y: usize| 0.4 * (std::f32::consts::TAU * x as f32 / 48.0).sin() * (std::f32::consts::TAU * y as f32 / 52.0).sin();
        let mut data = vec![0f32; W * H * 3];
        for y in 0..H {
            for x in 0..W {
                let ev = if y < HORIZON { 2.0 } else { -1.5 + pattern(x, y) };
                data[(y * W + x) * 3..(y * W + x) * 3 + 3].fill((ev + mid).exp2());
            }
        }
        let kept = |limit: develop::tone_eq::DetailLimit| {
            let g = gains_with(&data, limit, 1.0);
            let ks: Vec<usize> = (HORIZON + 150..H - 50).flat_map(|y| (50..W - 50).map(move |x| y * W + x)).collect();
            let gm = mean(ks.iter().map(|&k| g[k]));
            let (mut sgp, mut spp) = (0f64, 0f64);
            for &k in &ks {
                let p = pattern(k % W, k / W) as f64;
                sgp += (g[k] - gm) as f64 * p;
                spp += p * p;
            }
            1.0 + (sgp / spp) as f32
        };
        let fine_only = kept(develop::tone_eq::DetailLimit { mid: None, ..SH_DETAIL_LIMIT });
        let both = kept(SH_DETAIL_LIMIT);
        println!("leaf shading kept at Shadows +100: fine level only {fine_only:.2}, with the mid level {both:.2}");
        assert!(both >= 0.85 && both > fine_only + 0.15, "{fine_only} → {both}");
    }

    /// Log2 gain per pixel of Highlights `highlight` (process 4) with the detail limit `limit` (mask as in [`gains`]).
    fn gains_with_highlights(data: &[f32], limit: develop::tone_eq::DetailLimit, highlight: f64) -> Vec<f32> {
        let (w3, h3) = (W / 3, H / 3);
        let small: Vec<f32> = (0..w3 * h3 * 3).map(|i| {
            let (p, c) = (i / 3, i % 3);
            let (x, y) = (p % w3, p / w3);
            (0..9).map(|k| data[((3 * y + k / 3) * W + 3 * x + k % 3) * 3 + c]).sum::<f32>() / 9.0
        }).collect();
        let s = Settings { process: develop::process::V19, highlight, ..Default::default() };
        let grid = Arc::new(Grid::analyze(&small, w3, h3, 1.0, &sh_mask_settings()));
        let mask = Mask::resample(grid, W, H, [0, 0, W, H]);
        let t = develop::tone_eq::Apply::new(&sh_mask_settings(), &mask, 0.0, false).with_extra(sh_curve(&s)).with_detail_limit(Some(limit));
        (0..W * H).map(|i| t.gain(i % W, i / W, [data[3 * i], data[3 * i + 1], data[3 * i + 2]]).log2()).collect()
    }

    /// Log2 gain per pixel of Shadows +`shadow` (process 4) with the detail limit `limit` (mask as in [`gains`]).
    fn gains_with(data: &[f32], limit: develop::tone_eq::DetailLimit, shadow: f64) -> Vec<f32> {
        let (w3, h3) = (W / 3, H / 3);
        let small: Vec<f32> = (0..w3 * h3 * 3)
            .map(|i| {
                let (p, c) = (i / 3, i % 3);
                let (x, y) = (p % w3, p / w3);
                (0..9).map(|k| data[((3 * y + k / 3) * W + 3 * x + k % 3) * 3 + c]).sum::<f32>() / 9.0
            })
            .collect();
        let s = Settings { process: develop::process::V19, shadow, ..Default::default() };
        let mask = Mask::resample(Arc::new(Grid::analyze(&small, w3, h3, 1.0, &sh_mask_settings())), W, H, [0, 0, W, H]);
        let t = develop::tone_eq::Apply::new(&sh_mask_settings(), &mask, 0.0, false).with_extra(sh_curve(&s)).with_detail_limit(Some(limit));
        (0..W * H).map(|i| t.gain(i % W, i / W, [data[3 * i], data[3 * i + 1], data[3 * i + 2]]).log2()).collect()
    }
}

#[cfg(test)]
mod blacks_tests {
    use super::{smoothstep, tone_zones};

    #[test]
    fn tone_zones_old_kernels_unchanged() {
        // processes 1 and 2 keep the formula of 1.7 bit for bit
        for i in 0..=2400 {
            let u = -12.0 + i as f32 * 0.01;
            for (sh, hl) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (0.37, -0.81)] {
                let old = 1.6 * sh * (smoothstep(-9.0, -5.0, u) * (1.0 - smoothstep(-2.5, 0.5, u))) + 1.5 * hl * smoothstep(-0.8, 1.6, u);
                assert_eq!(tone_zones(sh, hl, u, false).to_bits(), old.to_bits(), "u {u}");
            }
        }
        for (process, narrow) in [(develop::process::LEGACY, false), (develop::process::MODERN, false), (develop::process::CURRENT, true)] {
            let s = develop::Settings { process, ..Default::default() };
            assert_eq!(develop::process::narrow_tone_zones(&s), narrow);
        }
    }

    /// The Shadows/Highlights curve of process 3 never falls faster than [`super::SH_MAX_FALL`] and equals the narrow
    /// zones where they are gentle.
    #[test]
    fn sh_curve_monotone() {
        let mid = raw::tone::MID_GRAY.log2();
        for (sh, hl) in [(1.0, 0.0), (0.0, -1.0), (1.0, -1.0), (-0.04, -0.62), (0.3, -0.3), (-1.0, 1.0)] {
            let s = develop::Settings { process: develop::process::CURRENT, shadow: sh, highlight: hl, ..Default::default() };
            let c = super::sh_curve(&s).unwrap();
            let mut worst = f32::MAX;
            for i in 0..2000 {
                let z = -16.0 + i as f32 * 0.01;
                worst = worst.min((c.ev(z + 0.01) - c.ev(z)) / 0.01);
            }
            assert!(worst >= -super::SH_MAX_FALL - 1e-3, "{sh} {hl}: slope {worst}");
            // around middle gray (the anchor) as the narrow zones
            assert!((c.ev(mid) - tone_zones(sh as f32, hl as f32, 0.0, true)).abs() < 0.02, "{sh} {hl}: {}", c.ev(mid));
            println!("shadows {sh:+.2} highlights {hl:+.2}: −2 EV {:+.2} (zones {:+.2}), +2 EV {:+.2} (zones {:+.2})", c.ev(mid - 2.0), tone_zones(sh as f32, hl as f32, -2.0, true), c.ev(mid + 2.0), tone_zones(sh as f32, hl as f32, 2.0, true));
        }
        // gentle settings: exactly the zones
        let s = develop::Settings { process: develop::process::CURRENT, shadow: 0.3, highlight: -0.3, ..Default::default() };
        let c = super::sh_curve(&s).unwrap();
        for i in 0..80 {
            let u = -6.0 + i as f32 * 0.1;
            assert!((c.ev(u + mid) - tone_zones(0.3, -0.3, u, true)).abs() < 2e-3);
        }
        // processes 1 and 2: on the luminance map as before
        let s = develop::Settings { process: develop::process::MODERN, shadow: 0.5, ..Default::default() };
        assert!(super::sh_curve(&s).is_none());
    }

    /// Process 3: midtones stay, dark and bright zones act more strongly. Prints the table old/new.
    #[test]
    fn tone_zones_narrow() {
        println!("EV rel. 18 % | shadows +1 old/new | highlights -1 old/new");
        for i in 0..=22 {
            let u = -8.0 + i as f32 * 0.5;
            println!("{u:+5.1} | {:+.2} / {:+.2} | {:+.2} / {:+.2}", tone_zones(1.0, 0.0, u, false), tone_zones(1.0, 0.0, u, true), tone_zones(0.0, -1.0, u, false), tone_zones(0.0, -1.0, u, true));
        }
        assert!(tone_zones(1.0, 0.0, 0.0, true).abs() < 1e-6);
        assert!(tone_zones(1.0, 0.0, -0.5, true) < 0.06);
        assert!(tone_zones(1.0, 0.0, -2.0, true) > 1.3);
        assert!(tone_zones(1.0, 0.0, -3.0, true) > 1.4);
        assert!(tone_zones(0.0, -1.0, 0.0, true) > -0.15);
        assert!(tone_zones(0.0, -1.0, 2.5, true) < -2.4);
        assert!((tone_zones(0.0, 1.0, 2.5, true) - 1.5).abs() < 1e-6);
    }

    /// The masks crate has no `raw` dependency: its middle gray must stay the same.
    #[test]
    fn middle_gray_shared() {
        assert_eq!(masks::MID_GRAY, raw::tone::MID_GRAY);
    }
}

#[cfg(test)]
mod primaries_tests {
    use super::*;
    use raw::tone::Primaries;

    fn lab(e: [f32; 3]) -> [f32; 3] {
        raw::learn_look::srgb_to_lab(e)
    }

    /// Process 1 keeps the sigmoid without primaries (old code path), process 2 has them; finished images never.
    /// `GRAINEO_BENCH_RAW=<file> cargo test -p rawdev --release primaries_by_process -- --ignored`
    #[test]
    #[ignore]
    fn primaries_by_process() {
        let Ok(p) = std::env::var("GRAINEO_BENCH_RAW") else { return };
        let doc = crate::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap();
        let mut s = Settings::default();
        assert!(Params::new(&doc, &s).curve.primaries_matrices().is_some());
        s.process = develop::process::LEGACY;
        assert!(Params::new(&doc, &s).curve.primaries_matrices().is_none());
    }

    /// Synthetic ramps: saturated colours with rising exposure through the output stage (sigmoid, sRGB, gamut,
    /// encoding). Largest ΔE00 per 0.05 EV, plateaus (L* standing still while still coloured = a clipped channel
    /// tearing off), largest hue step (degrees, while chroma > 10), and where the colour first reaches near white.
    /// `cargo test -p rawdev --release sigmoid_ramp_study -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn sigmoid_ramp_study() {
        let variants: Vec<(String, Option<Primaries>)> = [0.0f32, 0.5, 0.8, 1.0]
            .iter()
            .map(|&pu| (format!("smooth purity {pu}"), Some(Primaries::smooth(pu))))
            .chain([("inset only, purity 1".to_string(), Some(Primaries { rotation: [0.0; 3], ..Primaries::smooth(1.0) })), ("process 1".to_string(), None)])
            .collect();
        for (name, pr) in &variants {
            let c = ToneCurve::new(Sigmoid { primaries: *pr, ..raw::development::default_tone() });
            let lum = raw::color::rec2020_to_xyz_d65()[1];
            let ws = raw::color::mul(&raw::color::inv(&raw::color::srgb_to_xyz_d65()).unwrap(), &raw::color::rec2020_to_xyz_d65());
            let (mut worst_step, mut worst_hue, mut plateaus) = (0f32, 0f32, 0usize);
            let mut whites = Vec::new();
            for col in [[1.0f32, 0.04, 0.02], [0.03, 1.0, 0.05], [0.04, 0.06, 1.0], [1.0, 0.6, 0.02], [1.0, 0.05, 0.7], [0.05, 0.7, 1.0]] {
                let mut prev: Option<[f32; 3]> = None;
                let mut white_at = f32::NAN;
                let mut ev = -4.0f32;
                while ev <= 9.0 {
                    let v = col.map(|x| x * 0.18 * ev.exp2());
                    let t = c.pixel(v, lum);
                    let srgb = raw::color::mulv(&ws, t);
                    let y = 0.2126 * srgb[0] + 0.7152 * srgb[1] + 0.0722 * srgb[2];
                    let mn = srgb[0].min(srgb[1]).min(srgb[2]);
                    let srgb = if mn < 0.0 && y > 0.0 { let f = y / (y - mn); srgb.map(|x| y + f * (x - y)) } else { srgb };
                    let e = srgb.map(|x| raw::srgb_oetf(x.clamp(0.0, 1.0)));
                    let l = lab(e);
                    let chroma = (l[1] * l[1] + l[2] * l[2]).sqrt();
                    if let Some(pv) = prev {
                        worst_step = worst_step.max(raw::learn_look::de2000(pv, l));
                        let pc = (pv[1] * pv[1] + pv[2] * pv[2]).sqrt();
                        if chroma > 10.0 && pc > 10.0 {
                            let dh = (l[2].atan2(l[1]) - pv[2].atan2(pv[1])).to_degrees();
                            let dh = (dh + 540.0).rem_euclid(360.0) - 180.0;
                            worst_hue = worst_hue.max(dh.abs());
                        }
                        if chroma > 5.0 && (l[0] - pv[0]).abs() < 0.02 && l[0] > 30.0 {
                            plateaus += 1;
                        }
                    }
                    if white_at.is_nan() && chroma < 5.0 && l[0] > 95.0 {
                        white_at = ev;
                    }
                    prev = Some(l);
                    ev += 0.05;
                }
                whites.push(white_at);
            }
            let w: Vec<String> = whites.iter().map(|v| format!("{v:+.1}")).collect();
            println!("{name:<22}: ΔE00/0.05 EV max {worst_step:.2}, hue step max {worst_hue:.1}°, plateau steps {plateaus}, near white at EV [{}]", w.join(" "));
        }
    }

    /// Measurement for the choice of [`SIGMOID_PRIMARIES`]: ΔE00 of process 2 variants against process 1 on the preview
    /// of every RAW in `GRAINEO_SIG_DIR` (median, 95 %, share above 2), all pixels and the saturated bright ones.
    /// `GRAINEO_SIG_DIR=<dir> cargo test -p rawdev --release sigmoid_primaries_study -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn sigmoid_primaries_study() {
        let Ok(dir) = std::env::var("GRAINEO_SIG_DIR") else { return };
        let variants: Vec<(String, Primaries)> = [0.0f32, 0.5, 0.8, 1.0]
            .iter()
            .map(|&pu| (format!("smooth purity {pu}"), Primaries::smooth(pu)))
            .chain(std::iter::once(("inset only, purity 1".to_string(), Primaries { rotation: [0.0; 3], ..Primaries::smooth(1.0) })))
            .collect();
        let mut all: Vec<Vec<f32>> = vec![Vec::new(); variants.len()];
        let mut sat: Vec<Vec<f32>> = vec![Vec::new(); variants.len()];
        let mut files: Vec<_> = sysdirs::vfs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| crate::doc::is_raw(p)).collect();
        files.sort();
        for f in files {
            let Ok(Some(doc)) = crate::RawDoc::open(&f, &|| true) else { continue };
            let mut s1 = Settings::default();
            s1.process = develop::process::LEGACY;
            let st = doc.preview_stage(&s1);
            let mask = st.mask(doc.lum()).to_vec();
            let p1 = Params::new(&doc, &s1);
            let base: Vec<[f32; 3]> = st.px.iter().zip(&mask).map(|(&q, &m)| p1.pixel(q, m)).collect();
            let mut line = format!("{:<40}", f.file_name().unwrap().to_string_lossy());
            for (k, (_, pr)) in variants.iter().enumerate() {
                let mut p2 = Params::new(&doc, &s1);
                p2.curve = ToneCurve::new(Sigmoid { primaries: Some(*pr), ..p2.curve.parameter() });
                let mut d = Vec::with_capacity(base.len());
                for ((&q, &m), b) in st.px.iter().zip(&mask).zip(&base) {
                    let e = p2.pixel(q, m);
                    let (lb, le) = (lab(*b), lab(e));
                    let de = raw::learn_look::de2000(lb, le);
                    d.push(de);
                    let c = (lb[1] * lb[1] + lb[2] * lb[2]).sqrt();
                    if lb[0] > 70.0 && c > 40.0 {
                        sat[k].push(de);
                    }
                }
                d.sort_by(|a, b| a.total_cmp(b));
                line += &format!("  {:.2}/{:.2}", d[d.len() / 2], d[d.len() * 95 / 100]);
                all[k].extend(d);
            }
            println!("{line}");
        }
        for (k, (name, _)) in variants.iter().enumerate() {
            let q = |v: &mut Vec<f32>, f: f32| {
                v.sort_by(|a, b| a.total_cmp(b));
                if v.is_empty() { f32::NAN } else { v[((v.len() - 1) as f32 * f) as usize] }
            };
            let n = all[k].len().max(1);
            let above2 = all[k].iter().filter(|v| **v > 2.0).count() as f32 / n as f32 * 100.0;
            println!(
                "{name:<26} all: median {:.2}, 95 % {:.2}, >2: {:.1} %  | bright saturated ({} px): median {:.2}, 95 % {:.2}",
                q(&mut all[k], 0.5),
                q(&mut all[k], 0.95),
                above2,
                sat[k].len(),
                q(&mut sat[k], 0.5),
                q(&mut sat[k], 0.95)
            );
        }
    }
}

#[cfg(test)]
mod saturation_process_tests {
    /// The Nikon saturation factor starts with the 1.9 kernels (edits of 1.8 and older render as before).
    #[test]
    fn nikon_factor_starts_with_v19() {
        assert_eq!(raw::development::NIKON_SATURATION_PROCESS, develop::process::V19);
    }
}
