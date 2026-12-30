//! Margin of a crop at full resolution: how many pixels around a crop (the 1:1 view while a slider is dragged) have to
//! be computed with it so that every stage with a neighbourhood comes out inside the crop exactly as in the whole
//! image. The one place that knows all those stages; the crop paths compute the crop plus this margin and cut it off.

use crate::Settings;

/// Margin in full image pixels around a crop of an image of `full` pixels (see the module text). The stages run one
/// after the other, so their reaches add up: local adjustments, fringe removal, clarity and texture, lens deblurring,
/// sharpening, glow, colour mixer, colour harmony and skin tones. 0 when none of them is active.
pub fn margin(s: &Settings, full: [usize; 2]) -> usize {
    let e = s.effective();
    let s = &*e;
    crate::local::margin(s, full) + look(s, full) + crate::glow::margin(s, full)
}

/// Reach of the look stage around a crop of an image of `full` pixels (the stages with a neighbourhood and the glow,
/// without the local adjustments): the margin of a tile of [`crate::look_tiles`].
pub fn look_margin(s: &Settings, full: [usize; 2]) -> usize {
    let e = s.effective();
    look(&e, full) + crate::glow::margin(&e, full)
}

/// Reach of the look stages with a neighbourhood ([`crate::look::apply`], without the glow).
fn look(s: &Settings, full: [usize; 2]) -> usize {
    if crate::reveal::past_look(s) || s.view != crate::View::Developed {
        return 0;
    }
    let mut m = crate::defringe::reach(s);
    if !crate::look::active(s) {
        return m;
    }
    let modern = crate::process::modern(s);
    let texture = if modern { s.raw.texture } else { 0.0 };
    if modern && crate::local_contrast::active(s.clarity, texture) {
        m += crate::local_contrast::reach(full[0].max(full[1]) as f32);
    }
    if !modern && s.clarity != 0.0 {
        // the legacy clarity: three box passes (see `look::local_contrast`)
        let r = (full[0] as f32 * 0.008 / 1.7).round().max(1.0) as usize;
        m += 3 * r + 1;
    }
    m += crate::free_grain::reach(s);
    m += crate::lens_deblur::support(&crate::lens_deblur::Params::from_settings(s, 1.0));
    m += crate::detail_sharpen::support(&crate::detail_sharpen::Params::from_settings(s, 1.0));
    let hsl_on = !s.monochrome && s.hsl.iter().flatten().any(|&v| v != 0.0);
    if hsl_on && modern {
        m += crate::color_eq::reach();
    }
    // colour harmony (skin protection) and skin tones: a guided filter of the skin weights (two means)
    let skin = 2 * crate::skin::smooth_radius(full[0], full[1], 1.0) + 2;
    if crate::harmony::active(s) && s.harmony.protect_skin {
        m += skin;
    }
    if crate::skin::active(s) {
        m += skin;
    }
    m
}

/// Does `outer` contain `inner` (x, y, width, height)?
pub fn contains(outer: [usize; 4], inner: [usize; 4]) -> bool {
    inner[0] >= outer[0] && inner[1] >= outer[1] && inner[0] + inner[2] <= outer[0] + outer[2] && inner[1] + inner[3] <= outer[1] + outer[3]
}
