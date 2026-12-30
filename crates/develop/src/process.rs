//! Process version of an edit: which set of computation kernels renders it.
//!
//! Every stored edit carries the number of the kernels it was made with (field `process` of [`crate::Settings`]). An
//! edit stored before the field existed has none and is read as [`LEGACY`], so it renders exactly as before: the old
//! kernels stay in the code. New edits start at [`CURRENT`]. "Update to current process" moves an edit forward on
//! request (undoable in the app).
//!
//! Kernels that differ between the versions (all only act when their sliders are set, so a neutral edit renders the
//! same bytes in both):
//! - 1: colour mixer on the sRGB hue with linear crossfades, colour grading as a hue offset, clarity as a box-filter
//!   unsharp mask on the sRGB luminance, texture as a radius-3 filter, sigmoid without primaries handling.
//! - 2: colour mixer in a perceptual space with guided-filter smoothing ([`crate::color_eq`]), colour grading with
//!   luminance masks and lift/gain/power ([`crate::color_balance`]), clarity and texture as a multi-scale edge-aware
//!   decomposition in log space ([`crate::local_contrast`]), sigmoid with inset primaries (non-Sigma RAWs).
//! - 3 (1.8): as 2, plus the colour mixer weights its ranges softly (raised cosine instead of linear crossfades,
//!   [`crate::look::mixer_weights`]) and Shadows/Highlights of non-Sigma RAWs act on narrower zones (midtones stay,
//!   `rawdev::render::tone_zones`), and texture acts on medium detail (a band between sharpening and clarity) instead
//!   of the finest one ([`crate::local_contrast`]), and the colour noise reduction of non-Sigma RAWs keeps the
//!   luminance per pixel (`raw::noise::apply`: small saturated blue details no longer get brighter, green ones darker).
//!   Since 1.8.1 the colour mixer of version 3 is also continuous ([`crate::color_eq`]: no hard thresholds in the
//!   guided filter and the neutral gate, the change added to the input), so a stage before it that rounds one code
//!   differently (crop at 1:1, graphics card) no longer moves its output by thousands of codes.
//!   Since 1.8.1 Shadows/Highlights of non-Sigma RAWs in version 3 act through the tone equalizer's mask (guided
//!   filter, [`crate::tone_eq`]) as an added zone curve whose falling stretches are limited in slope
//!   (`rawdev::render::sh_curve`): no halo along edges, no tone reversal.
//!   A process-2 edit whose mixer is touched in 1.8 moves to 3 when neither slider is set and texture is 0 (then
//!   nothing else differs; for a non-Sigma photo also only without colour noise reduction).
//! - 4 (1.9): as 3, plus Shadows/Highlights of non-Sigma RAWs keep fine detail: the zone curve decides by the
//!   surroundings: the pixel's deviation from the local mean of the edge-preserving mask's grid (texture: grass,
//!   foliage) is taken out of the decision through a soft limit ([`crate::tone_eq::DetailLimit`],
//!   `rawdev::render::SH_DETAIL_LIMIT`; two levels: blades against the cell means, the shading of leaves and clumps
//!   against block means), so a lifted meadow keeps the contrast of its blades and a field of leaves its depth while
//!   edges stay free of halos; and the noise brake counts the brightening by Shadows/Highlights.
//!   Since 1.10.1 Highlights lowered decide by a coarse, likeness-weighted level as well
//!   ([`crate::tone_eq::DetailLimit::coarse`], `rawdev::render::SH_COARSE`): a bright object (a white shoe cap, a
//!   cloud) is lowered as one and keeps its shading instead of turning grey in its middle.
//!   Without Shadows and Highlights version 4 renders exactly as 3.
//! - 5 (1.11): as 4, plus Shadows and Highlights of colour photos of Sigma cameras act locally at the ends of the
//!   tonal range like those of other RAWs ([`crate::sh_zones`], on the tone equalizer's mask) instead of moving the
//!   ends of the S-curve, which acted mostly on the midtones ([`sigma_local_sh`]). Monochrome, imported Sigma
//!   settings and edits of version 4 or older keep the curve. Without Shadows and Highlights version 5 renders
//!   exactly as 4 (and for RAWs of other cameras always).
//! - 6 (1.12.2): as 5, plus Shadows and Highlights of black-and-white photos of Sigma cameras act locally as well. Their
//!   curve moved everything below 25 % by a power (a flat grey floor) and hardly anything above 75 %. In both, glints keep
//!   their contrast under raised Shadows ([`crate::sh_zones::SH_DETAIL_LIMIT_GLINTS`]). Other cameras and neutral
//!   sliders render exactly as 5.
//! - 7 (1.12.3): as 6, plus the highlights of Sigma photos above the output white come back by themselves
//!   ([`crate::highlight_return`]) unless the edit sets its own value. This changes neutral edits too, so no slider moves an
//!   edit here, only the update does; the rules below stop at 6.

/// Kernels up to graineo 1.6.
pub const LEGACY: u8 = 1;
/// Kernels of 1.7 (perceptual colour mixer, new grading, clarity and texture).
pub const MODERN: u8 = 2;
/// Kernels of 1.8 (soft colour mixer ranges, narrower Shadows/Highlights zones, mid texture).
pub const V18: u8 = 3;
/// Kernels of 1.9 (Shadows/Highlights keep fine detail, noise brake sees Shadows).
pub const V19: u8 = 4;
/// Kernels of 1.11 (Shadows/Highlights of Sigma colour photos act locally at the ends of the tonal range).
pub const V20: u8 = 5;
/// Kernels of 1.12.2 (the same for Sigma photos in black and white; glints keep their contrast).
pub const V21: u8 = 6;
/// Kernels of 1.12.3 (too bright highlights of Sigma photos come back by themselves).
pub const V22: u8 = 7;
/// Current kernels: the ones new edits start with.
pub const CURRENT: u8 = V22;

/// Value of a stored edit without the field (serde default).
pub fn legacy() -> u8 {
    LEGACY
}

/// Leave the field out of the stored JSON for legacy edits, so their stored bytes never change.
pub fn is_legacy(v: &u8) -> bool {
    *v <= LEGACY
}

/// Does this edit use the kernels of 1.7 or later (version 2 or later)?
#[inline]
pub fn modern(s: &crate::Settings) -> bool {
    s.process >= MODERN
}

/// Does the colour mixer of this edit weight its ranges softly (version 3 or later)?
#[inline]
pub fn smooth_mixer(s: &crate::Settings) -> bool {
    s.process >= V18
}

/// Do Shadows/Highlights of this edit act on the narrower zones of 1.8 (version 3 or later; non-Sigma RAWs)? Since
/// 1.8.1 they act through the tone equalizer's edge-preserving mask (`rawdev::render::sh_curve`).
#[inline]
pub fn narrow_tone_zones(s: &crate::Settings) -> bool {
    s.process >= V18
}

/// Does texture of this edit act on medium detail (fur, cloth, foliage) instead of the finest one (version 3 or later,
/// [`crate::local_contrast`])?
#[inline]
pub fn mid_texture(s: &crate::Settings) -> bool {
    s.process >= V18
}

/// Does the colour noise reduction of non-Sigma RAWs keep the luminance per pixel (version 3 or later,
/// `raw::noise::apply`)?
#[inline]
pub fn color_nr_keeps_luminance(s: &crate::Settings) -> bool {
    s.process >= V18
}

/// Would the colour noise reduction render differently under version 3 (`foreign`: a non-Sigma photo, whose colour
/// step keeps the luminance there, [`color_nr_keeps_luminance`])? The slider in effect counts: a switched-off noise
/// section renders with its default.
fn color_nr_differs(s: &crate::Settings, foreign: bool) -> bool {
    let color = if s.bypass.noise { crate::settings::RawAdjust::default().nr_color } else { s.raw.nr_color };
    foreign && color > 0.0
}

/// The edit's colour mixer was changed in this version: a version-2 edit moves to the current kernels only when the
/// soft ranges are the only difference (version 4 differs from 3 only with Shadows/Highlights) – Shadows, Highlights and texture at 0 and, for a non-Sigma photo (`foreign`), no colour noise
/// reduction – so nothing else of the photo changes; otherwise, and for older edits, the kernels stay until "Update"
/// is used. `foreign` unknown (e.g. pasting settings without the photo): pass `true`, the safe side.
pub fn mixer_touched(s: &mut crate::Settings, foreign: bool) {
    if s.process == MODERN && s.shadow == 0.0 && s.highlight == 0.0 && s.raw.texture == 0.0 && !color_nr_differs(s, foreign) {
        s.process = V21;
    }
}

/// Do Shadows/Highlights of this edit keep fine detail and count for the noise brake (version 4 or later; non-Sigma
/// RAWs, `rawdev::render::SH_DETAIL_LIMIT`)?
#[inline]
pub fn sh_keeps_detail(s: &crate::Settings) -> bool {
    s.process >= V19
}

/// Do Shadows/Highlights of this Sigma edit act locally on the tone equalizer's mask ([`crate::sh_zones`]; colour from
/// version 5, black and white from version 6) instead of in the S-curve ([`crate::sigma_out::tone_lut`])?
#[inline]
pub fn sigma_local_sh(s: &crate::Settings) -> bool {
    s.process >= if s.monochrome { V21 } else { V20 }
}

/// Do glints keep their contrast under the local Shadows/Highlights of a Sigma edit
/// ([`crate::sh_zones::SH_DETAIL_LIMIT_GLINTS`], version 6)?
#[inline]
pub fn sigma_keeps_glints(s: &crate::Settings) -> bool {
    s.process >= V21
}

/// Set the treatment to black and white or colour. The only way to change it on an existing edit: a colour edit of
/// version 5 moves on when it turns black and white, so its Shadows/Highlights stay local. A stored black-and-white edit of version 5 is never touched by this (it is black and white already), nor
/// is an older edit, whose Shadows/Highlights are those of the curve in colour too.
pub fn set_monochrome(s: &mut crate::Settings, on: bool) {
    if on && !s.monochrome && s.process == V20 {
        s.process = V21;
    }
    s.monochrome = on;
}

/// The kernels of an edit another photo's change was carried over to (`before` → `after`, several photos at once): the
/// process number itself is never carried over, the edit moves on by the same rules as if its own sliders had been used.
pub fn follow_change(before: &crate::Settings, after: &mut crate::Settings) {
    let monochrome = after.monochrome;
    after.monochrome = before.monochrome;
    set_monochrome(after, monochrome);
    if (after.shadow, after.highlight) != (before.shadow, before.highlight) {
        shadows_highlights_touched(after, before.shadow == 0.0 && before.highlight == 0.0);
    }
    if after.hsl != before.hsl || after.hsl_width != before.hsl_width {
        mixer_touched(after, true);
    }
}

/// Shadows or Highlights were moved while both stood at 0 (`was_neutral`): an edit of version 3 or later moves to
/// version 6, since without both sliders they render exactly as before (nothing else of the photo changes).
/// Older versions and edits with a slider already set keep their kernels until "Update" is used.
pub fn shadows_highlights_touched(s: &mut crate::Settings, was_neutral: bool) {
    if (V18..V21).contains(&s.process) && was_neutral {
        s.process = V21;
    }
}

/// Which rendering changes since version 4 reach a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Camera {
    /// no Sigma camera: none
    Other,
    /// an older Foveon camera (SD9 to DP2x): Shadows and Highlights
    Classic,
    /// Merrill, SD1 or Quattro: these and the highlights brought back
    Foveon,
}

/// Would the photo of an edit look different with the current kernels ("Update to current process" only acts then)?
/// Versions 5 and 6 change Shadows and Highlights of Sigma photos ([`sigma_local_sh`], [`sigma_keeps_glints`]), version 7
/// the highlights where the edit says nothing about them ([`crate::highlight_return`]; not by itself under a film). Every other
/// edit of version 4 to 6 renders the same bytes. Older versions always differ.
pub fn outdated_for(s: &crate::Settings, camera: Camera) -> bool {
    let returns = camera == Camera::Foveon && s.highlight_return.is_none() && !s.film.is_active();
    match s.process {
        p if p >= CURRENT => false,
        V21 => returns,
        V19 | V20 => returns || (camera != Camera::Other && (s.shadow != 0.0 || s.highlight != 0.0)),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p2(nr_color: f32) -> crate::Settings {
        let mut s = crate::Settings { process: MODERN, ..Default::default() };
        s.raw.nr_color = nr_color;
        s
    }

    /// Touching the mixer lifts a version-2 edit only when nothing else of the photo changes.
    #[test]
    fn mixer_lifts_only_without_other_changes() {
        // non-Sigma photo with colour noise reduction (default 25): the luminance-keeping colour step would differ
        let mut s = p2(25.0);
        mixer_touched(&mut s, true);
        assert_eq!(s.process, MODERN);
        // Sigma photo: the slider does not act, lifted as before
        let mut s = p2(25.0);
        mixer_touched(&mut s, false);
        assert_eq!(s.process, V21);
        // non-Sigma photo without colour noise reduction: lifted
        let mut s = p2(0.0);
        mixer_touched(&mut s, true);
        assert_eq!(s.process, V21);
        // switched-off noise section renders with the default (25): not lifted
        let mut s = p2(0.0);
        s.bypass.noise = true;
        mixer_touched(&mut s, true);
        assert_eq!(s.process, MODERN);
        // shadows set: never lifted; version 1 stays
        let mut s = p2(0.0);
        s.shadow = 0.2;
        mixer_touched(&mut s, false);
        assert_eq!(s.process, MODERN);
        let mut s = crate::Settings { process: LEGACY, ..Default::default() };
        mixer_touched(&mut s, false);
        assert_eq!(s.process, LEGACY);
    }

    /// Moving Shadows/Highlights from 0 lifts a version-3 edit only (without them 4 renders as 3).
    #[test]
    fn shadows_highlights_lift_only_from_3() {
        let mut s = crate::Settings { process: V18, shadow: 0.2, ..Default::default() };
        shadows_highlights_touched(&mut s, true);
        assert_eq!(s.process, V21);
        let mut s = crate::Settings { process: V19, highlight: 0.2, ..Default::default() };
        shadows_highlights_touched(&mut s, true);
        assert_eq!(s.process, V21);
        let mut s = crate::Settings { process: V20, monochrome: true, shadow: 0.2, ..Default::default() };
        shadows_highlights_touched(&mut s, false);
        assert_eq!(s.process, V20, "a stored black-and-white edit with a slider set keeps its picture");
        shadows_highlights_touched(&mut s, true);
        assert_eq!(s.process, V21);
        let mut s = crate::Settings { process: V19, highlight: 0.2, ..Default::default() };
        shadows_highlights_touched(&mut s, false);
        assert_eq!(s.process, V19);
        let mut s = crate::Settings { process: V18, shadow: 0.3, ..Default::default() };
        shadows_highlights_touched(&mut s, false);
        assert_eq!(s.process, V18);
        let mut s = crate::Settings { process: MODERN, shadow: 0.2, ..Default::default() };
        shadows_highlights_touched(&mut s, true);
        assert_eq!(s.process, MODERN);
        // the version-3 features stay on in version 4
        let s = crate::Settings { process: V19, ..Default::default() };
        assert!(smooth_mixer(&s) && narrow_tone_zones(&s) && mid_texture(&s) && color_nr_keeps_luminance(&s) && sh_keeps_detail(&s));
        assert!(!sh_keeps_detail(&crate::Settings { process: V18, ..Default::default() }));
    }

    /// A colour edit of version 5 turned black and white gets the local Shadows/Highlights; older ones keep the curve,
    /// a stored black-and-white edit is left alone.
    #[test]
    fn turning_black_and_white_keeps_shadows_highlights_local() {
        let edit = |process: u8, monochrome: bool| crate::Settings { process, monochrome, shadow: 1.4, highlight: -0.3, ..Default::default() };
        let mut s = edit(V20, false);
        set_monochrome(&mut s, true);
        assert!(s.monochrome && s.process == V21 && sigma_local_sh(&s));
        set_monochrome(&mut s, false);
        assert!(!s.monochrome && sigma_local_sh(&s));
        for mut s in [edit(V19, false), edit(V20, true)] {
            let was = s.process;
            set_monochrome(&mut s, true);
            assert_eq!(s.process, was);
            assert!(!sigma_local_sh(&s));
        }
    }

    /// A change carried over from another photo moves each edit by its own state.
    #[test]
    fn carried_changes_follow_the_edit_of_the_target() {
        let neutral = crate::Settings { process: V20, monochrome: true, ..Default::default() };
        let mut to = crate::Settings { shadow: 0.5, ..neutral.clone() };
        follow_change(&neutral, &mut to);
        assert_eq!(to.process, V21);
        let set = to.clone();
        let old = crate::Settings { process: V20, ..set };
        let mut to = crate::Settings { shadow: 0.7, ..old.clone() };
        follow_change(&old, &mut to);
        assert_eq!(to.process, V20);
        let colour = crate::Settings { process: V20, shadow: 0.5, ..Default::default() };
        let mut to = crate::Settings { monochrome: true, ..colour.clone() };
        follow_change(&colour, &mut to);
        assert!(to.monochrome && to.process == V21);
    }

    /// The update is offered only where the current version renders an edit of version 4 or 5 differently.
    #[test]
    fn update_offered_only_where_it_changes_the_picture() {
        // the highlights set by hand: only Shadows/Highlights are left to differ
        let own = Some(crate::highlight_return::HighlightReturn::Own(0.0));
        let v4 = |shadow: f64, highlight: f64, monochrome: bool| crate::Settings { process: V19, shadow, highlight, monochrome, highlight_return: own, ..Default::default() };
        assert!(!outdated_for(&v4(0.0, 0.0, false), Camera::Foveon), "neutral sliders: same bytes");
        assert!(outdated_for(&v4(0.3, 0.0, true), Camera::Foveon), "black and white is local since 6");
        let v5 = |shadow: f64, monochrome: bool| crate::Settings { process: V20, shadow, monochrome, highlight_return: own, ..Default::default() };
        assert!(outdated_for(&v5(0.3, true), Camera::Foveon) && outdated_for(&v5(0.3, false), Camera::Foveon));
        assert!(!outdated_for(&v5(0.0, false), Camera::Foveon) && !outdated_for(&v5(0.0, true), Camera::Foveon) && !outdated_for(&v5(0.3, true), Camera::Other));
        assert!(!outdated_for(&v4(0.3, 0.2, false), Camera::Other), "other cameras: same bytes");
        assert!(outdated_for(&v4(0.3, 0.0, false), Camera::Foveon) && outdated_for(&v4(0.0, -0.2, false), Camera::Foveon));
        assert!(outdated_for(&crate::Settings { process: V18, ..Default::default() }, Camera::Other), "older edits always differ");
        assert!(!outdated_for(&crate::Settings { process: CURRENT, ..Default::default() }, Camera::Foveon));
        for process in [V19, V20, V21] {
            let s = crate::Settings { process, ..Default::default() };
            assert!(outdated_for(&s, Camera::Foveon) && !outdated_for(&s, Camera::Other), "the highlights would come back");
        }
        assert!(!outdated_for(&crate::Settings { process: V21, highlight_return: own, ..Default::default() }, Camera::Foveon));
    }
}
