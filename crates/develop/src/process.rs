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
/// Current kernels: the ones new edits start with.
pub const CURRENT: u8 = V20;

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
        s.process = CURRENT;
    }
}

/// Do Shadows/Highlights of this edit keep fine detail and count for the noise brake (version 4 or later; non-Sigma
/// RAWs, `rawdev::render::SH_DETAIL_LIMIT`)?
#[inline]
pub fn sh_keeps_detail(s: &crate::Settings) -> bool {
    s.process >= V19
}

/// Do Shadows/Highlights of this colour Sigma edit act locally on the tone equalizer's mask (version 5 or later,
/// [`crate::sh_zones`]) instead of moving the ends of the S-curve ([`crate::sigma_out::tone_lut`])? Monochrome keeps
/// its own zones in the curve.
#[inline]
pub fn sigma_local_sh(s: &crate::Settings) -> bool {
    s.process >= V20 && !s.monochrome
}

/// Shadows or Highlights were moved while both stood at 0 (`was_neutral`): a version-3 or -4 edit moves to the
/// current kernels, since without both sliders they render exactly as before (nothing else of the photo changes).
/// Older versions and edits with a slider already set keep their kernels until "Update" is used.
pub fn shadows_highlights_touched(s: &mut crate::Settings, was_neutral: bool) {
    if (s.process == V18 || s.process == V19) && was_neutral {
        s.process = CURRENT;
    }
}

/// Is there something to update ("Update to current process" only acts then)? Without knowing the camera: an edit of
/// version 4 counts only while it could render differently under 5 (see [`outdated_for`]).
pub fn outdated(s: &crate::Settings) -> bool {
    outdated_for(s, true)
}

/// [`outdated`] for a photo known to be from a Sigma camera (`sigma`) or not. Version 5 changes the rendering of a
/// version-4 edit only for Sigma colour photos with Shadows or Highlights set ([`sigma_local_sh`]); every other
/// version-4 edit (other cameras, monochrome, both sliders at 0) renders the same bytes, so nothing is offered.
/// Older versions always differ.
pub fn outdated_for(s: &crate::Settings, sigma: bool) -> bool {
    match s.process {
        p if p >= CURRENT => false,
        V19 => sigma && !s.monochrome && (s.shadow != 0.0 || s.highlight != 0.0),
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
        assert_eq!(s.process, CURRENT);
        // non-Sigma photo without colour noise reduction: lifted
        let mut s = p2(0.0);
        mixer_touched(&mut s, true);
        assert_eq!(s.process, CURRENT);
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
        assert_eq!(s.process, CURRENT);
        let mut s = crate::Settings { process: V19, highlight: 0.2, ..Default::default() };
        shadows_highlights_touched(&mut s, true);
        assert_eq!(s.process, V20);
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

    /// The update is offered only where version 5 renders a version-4 edit differently.
    #[test]
    fn update_offered_only_where_it_changes_the_picture() {
        let v4 = |shadow: f64, highlight: f64, monochrome: bool| crate::Settings { process: V19, shadow, highlight, monochrome, ..Default::default() };
        assert!(!outdated_for(&v4(0.0, 0.0, false), true), "neutral sliders: same bytes");
        assert!(!outdated_for(&v4(0.3, 0.0, true), true), "monochrome keeps the curve");
        assert!(!outdated_for(&v4(0.3, 0.2, false), false), "other cameras: same bytes");
        assert!(outdated_for(&v4(0.3, 0.0, false), true) && outdated_for(&v4(0.0, -0.2, false), true));
        assert!(outdated_for(&crate::Settings { process: V18, ..Default::default() }, false), "older edits always differ");
        assert!(!outdated(&crate::Settings { process: CURRENT, ..Default::default() }));
    }
}
