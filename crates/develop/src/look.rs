//! "Look" stage after the Sigma tone curve:
//! tone curve ([`crate::curve`]), colour toning of shadows/midtones/highlights, matte blacks (fade), vignette and
//! film grain. Works on the finished sRGB image (0 … 1) and knows the position of the crop
//! in the full image, so that vignette and grain sit the same in preview, detail view and export.

use pools::compute_path::{self, Cause};
use rayon::prelude::*;

use crate::{Rgb16, Settings, View};

/// Position of a rendered image in the full image (full resolution).
#[derive(Clone, Copy, Debug)]
pub struct Geo {
    pub full_w: usize,
    pub full_h: usize,
    /// top left corner of the crop in full image pixels
    pub off_x: usize,
    pub off_y: usize,
    /// full image pixels per output pixel (preview > 1)
    pub scale: f32,
    /// Camera orientation in quarter turns (for the vignette after cropping)
    pub camera: u8,
    /// The photo whose sharpening statistics this rendering measures or reads ([`crate::detail_stats`]); `None`:
    /// measured on the rendered image itself.
    pub detail: Option<crate::detail_stats::DetailRef>,
}

impl Geo {
    /// Position of the first pixel of this image part in the whole image, in its own pixels (`[0, 0]` for the whole
    /// image, the crop offset at full resolution).
    pub fn origin(&self) -> [usize; 2] {
        let sc = self.scale.max(1e-6);
        [(self.off_x as f32 / sc).round() as usize, (self.off_y as f32 / sc).round() as usize]
    }

    pub fn full(w: usize, h: usize) -> Self {
        Self { full_w: w, full_h: h, off_x: 0, off_y: 0, scale: 1.0, camera: 0, detail: None }
    }
}

/// Is any look slider active?
/// Centres of the colour ranges of the colour mixer (degrees).
pub const HSL_CENTERS: [f32; 8] = [0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 270.0, 300.0];

/// Share of each colour range in a hue (linear crossfade between neighbours).
pub fn hsl_weights(hue: f32) -> [f32; 8] {
    hsl_weights_neutral(hue)
}

/// Neutral width of a colour range (the weights of [`hsl_weights`]).
pub const HSL_WIDTH_DEFAULT: f32 = 1.0;
/// Limits of the width of a colour range (factor on the distance to the neighbouring range centres).
pub const HSL_WIDTH_MIN: f32 = 0.3;
pub const HSL_WIDTH_MAX: f32 = 3.0;

/// Are all ranges at their neutral width (then [`hsl_weights_width`] is exactly [`hsl_weights`])?
pub fn hsl_widths_neutral(width: &[f32; 8]) -> bool {
    width.iter().all(|w| *w == HSL_WIDTH_DEFAULT)
}

/// Share of each colour range in a hue with a width per range (1.8). Each range acts as a tent around its centre
/// that reaches `width` times the distance to the neighbouring centre on each side (so 1 is the crossfade of
/// [`hsl_weights`], which is returned unchanged when all widths are neutral; wider ranges overlap, narrower ones
/// leave gaps). Wraps around red.
pub fn hsl_weights_width(hue: f32, width: &[f32; 8]) -> [f32; 8] {
    if hsl_widths_neutral(width) {
        return hsl_weights(hue);
    }
    tent_weights(hue, width)
}

/// Weights of the colour mixer ranges (1.8): the linear tents of [`hsl_weights_width`], or with `smooth` a raised
/// cosine over the same reach, `0.5·(1 − cos(π·w))` of the tent weight `w`. The raised cosine keeps everything that
/// matters of the crossfade (same reach, weight 1 at the centre, 0.5 halfway, and with neutral widths the weights of
/// neighbouring ranges still add up to exactly 1, since `rc(w) + rc(1 − w) = 1`), but it has no kinks: its slope is
/// zero at the centre and at the edge, so a strong change of one range blends into its neighbours without the visible
/// bands a fine gradient (sky) can show at the corners of the triangle. Smoothstep would do the same; the cosine is
/// the usual window for it and is exactly symmetric.
pub fn mixer_weights(hue: f32, width: &[f32; 8], smooth: bool) -> [f32; 8] {
    let w = hsl_weights_width(hue, width);
    if smooth {
        w.map(|v| 0.5 * (1.0 - (std::f32::consts::PI * v).cos()))
    } else {
        w
    }
}

/// The tents of [`hsl_weights_width`] (also at neutral width, for the tests).
fn tent_weights(hue: f32, width: &[f32; 8]) -> [f32; 8] {
    let h = hue.rem_euclid(360.0);
    std::array::from_fn(|k| {
        let c = HSL_CENTERS[k];
        let left = c - if k == 0 { HSL_CENTERS[7] - 360.0 } else { HSL_CENTERS[k - 1] };
        let right = if k == 7 { HSL_CENTERS[0] + 360.0 } else { HSL_CENTERS[k + 1] } - c;
        let d = (h - c + 540.0).rem_euclid(360.0) - 180.0;
        let half = if d >= 0.0 { right } else { left } * width[k].clamp(HSL_WIDTH_MIN, HSL_WIDTH_MAX);
        (1.0 - d.abs() / half).max(0.0)
    })
}

fn hsl_weights_neutral(hue: f32) -> [f32; 8] {
    let mut w = [0.0f32; 8];
    let h = hue.rem_euclid(360.0);
    for i in 0..8 {
        let (a, b) = (HSL_CENTERS[i], if i == 7 { 360.0 } else { HSL_CENTERS[i + 1] });
        if h >= a && h < b {
            let t = (h - a) / (b - a);
            w[i] = 1.0 - t;
            w[(i + 1) % 8] += t;
            break;
        }
    }
    w
}

pub fn rgb_to_hsv(c: [f32; 3]) -> (f32, f32, f32) {
    let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let d = mx - mn;
    let h = if d <= 1e-6 {
        0.0
    } else if mx == c[0] {
        60.0 * ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if mx == c[1] {
        60.0 * ((c[2] - c[0]) / d + 2.0)
    } else {
        60.0 * ((c[0] - c[1]) / d + 4.0)
    };
    (h, if mx > 1e-6 { d / mx } else { 0.0 }, mx)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let c = v * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

/// Legacy colour mixer (process 1), for comparisons with the current kernel ([`crate::color_eq`]).
pub(crate) fn apply_hsl_legacy(c: [f32; 3], hsl: &[[f32; 3]; 8]) -> [f32; 3] {
    apply_hsl(c, hsl, &[HSL_WIDTH_DEFAULT; 8])
}

/// Colour mixer of process 1: shifts hue (± 30°), saturation and luminance per colour range.
/// Neutral tones stay untouched (the effect grows with saturation).
#[inline]
pub(crate) fn apply_hsl(c: [f32; 3], hsl: &[[f32; 3]; 8], width: &[f32; 8]) -> [f32; 3] {
    let (h, s, v) = rgb_to_hsv(c);
    if s < 0.01 {
        return c;
    }
    let w = hsl_weights_width(h, width);
    let (mut dh, mut ds, mut dl) = (0.0f32, 0.0f32, 0.0f32);
    for i in 0..8 {
        dh += w[i] * hsl[i][0];
        ds += w[i] * hsl[i][1];
        dl += w[i] * hsl[i][2];
    }
    let strength = (s * 2.5).min(1.0);
    let h2 = h + dh * 30.0 * strength;
    let s2 = (s * (1.0 + ds)).clamp(0.0, 1.0);
    let v2 = v * (1.0 + dl * 0.6 * strength);
    hsv_to_rgb(h2, s2, v2.max(0.0))
}

pub fn active(s: &Settings) -> bool {
    s.view == View::Developed
        && (s.fade > 0.0
            || !s.tone_curve.is_identity()
            || (!s.monochrome && s.hsl.iter().flatten().any(|&v| v != 0.0))
            || crate::skin::active(s)
            || crate::harmony::active(s)
            || s.clarity != 0.0
            || s.sharpen > 0.0
            || s.lens_deblur > 0.0
            || crate::glow::active(s)
            || crate::reveal::in_look(s)
            || s.vignette != 0.0
            || s.grain_amount > 0.0
            || crate::free_grain::active(s)
            || s.grade_shadows[1] > 0.0
            || s.grade_midtones[1] > 0.0
            || s.grade_highlights[1] > 0.0
            || (s.process >= crate::process::V18 && s.grade_global[1] > 0.0)
            || (crate::process::modern(s) && (s.raw.texture != 0.0 || !s.grade_fine.is_default())))
}

/// Legacy colour grading (process 1) of one encoded colour `c` with luma `l`: the wheel offsets `grades` weighted by
/// the tonal masks around `pivot`.
#[inline]
pub(crate) fn legacy_grade(mut c: [f32; 3], l: f32, grades: &[[f32; 3]; 3], pivot: f32) -> [f32; 3] {
    let ws = 1.0 - smoothstep(0.0, pivot, l);
    let wh = smoothstep(pivot, 1.0, l);
    let wm = (1.0 - ws - wh).max(0.0);
    for k in 0..3 {
        c[k] += ws * grades[0][k] + wm * grades[1][k] + wh * grades[2][k];
    }
    c
}

/// [`legacy_grade`] with the wheels of `s` (for single colours, [`crate::color_balance::tint`]).
pub(crate) fn legacy_grade_settings(s: &crate::Settings, c: [f32; 3]) -> [f32; 3] {
    let grades = [s.grade_shadows, s.grade_midtones, s.grade_highlights].map(|[h, sat]| hue_offset(h).map(|v| v * sat.clamp(0.0, 1.0) * 0.35));
    let pivot = (0.5 - 0.3 * s.grade_balance).clamp(0.15, 0.85);
    let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    legacy_grade(c, l, &grades, pivot)
}

/// Colour of a hue (degrees) as a luminance-neutral offset.
pub(crate) fn hue_offset(hue: f32) -> [f32; 3] {
    let h = hue.rem_euclid(360.0) / 60.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    let rgb = match h as u32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    };
    let y = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    rgb.map(|c| c - y)
}

pub(crate) fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Lattice noise: deterministic value per lattice point, approximately normally distributed (−1 … 1).
#[inline]
pub(crate) fn lattice(ix: i64, iy: i64, seed: u64) -> f32 {
    let mut h = (ix as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (iy as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F) ^ seed;
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    // Sum of two uniform distributions ≈ triangular distribution, softer than pure white noise
    let a = (h & 0xFFFF) as f32 / 65535.0;
    let b = ((h >> 16) & 0xFFFF) as f32 / 65535.0;
    a + b - 1.0
}

/// Value noise with bilinear interpolation, cell size `cell` (pixels).
#[inline]
pub(crate) fn value_noise(x: f32, y: f32, cell: f32, seed: u64) -> f32 {
    let (fx, fy) = (x / cell, y / cell);
    let (ix, iy) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - ix, fy - iy);
    let (ix, iy) = (ix as i64, iy as i64);
    let a = lattice(ix, iy, seed);
    let b = lattice(ix + 1, iy, seed);
    let c = lattice(ix, iy + 1, seed);
    let d = lattice(ix + 1, iy + 1, seed);
    let top = a + (b - a) * tx;
    let bottom = c + (d - c) * tx;
    top + (bottom - top) * ty
}

/// Box blur (three times ≈ Gaussian) on one channel, radius in pixels.
pub(crate) fn blur(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let mut a = src.to_vec();
    let mut b = vec![0f32; w * h];
    let r = radius.max(1);
    for _ in 0..3 {
        // horizontal
        b.par_chunks_mut(w).zip(a.par_chunks(w)).for_each(|(o, line)| {
            let mut acc = 0f32;
            let get = |x: isize| line[x.clamp(0, w as isize - 1) as usize];
            for x in -(r as isize)..=(r as isize) {
                acc += get(x);
            }
            let n = (2 * r + 1) as f32;
            for x in 0..w {
                o[x] = acc / n;
                acc += get(x as isize + r as isize + 1) - get(x as isize - r as isize);
            }
        });
        // vertical (column by column in strips)
        let cols: Vec<usize> = (0..w).collect();
        let out: Vec<Vec<f32>> = cols
            .par_chunks(64)
            .map(|cs| {
                let mut res = vec![0f32; cs.len() * h];
                for (k, &x) in cs.iter().enumerate() {
                    let get = |y: isize| b[y.clamp(0, h as isize - 1) as usize * w + x];
                    let mut acc = 0f32;
                    for y in -(r as isize)..=(r as isize) {
                        acc += get(y);
                    }
                    let n = (2 * r + 1) as f32;
                    for y in 0..h {
                        res[k * h + y] = acc / n;
                        acc += get(y as isize + r as isize + 1) - get(y as isize - r as isize);
                    }
                }
                res
            })
            .collect();
        for (chunk, res) in cols.chunks(64).zip(out) {
            for (k, &x) in chunk.iter().enumerate() {
                for y in 0..h {
                    a[y * w + x] = res[k * h + y];
                }
            }
        }
    }
    a
}

/// Share of the largest channel below which a luminance counts as small for the colour (saturated red, blue).
pub(crate) const LUMA_PEAK_FLOOR: f32 = 0.6;

/// Factor that carries a change of the luminance `l` → `t` to the colours of a pixel whose largest channel is `peak`
/// (same scale as `l`). The colours are scaled by `t / l`, which keeps their ratio. In a saturated colour `l` is a
/// small part of the largest channel (red: a fifth), so the noise of the weak channels, which dominate `l`, became a
/// several times larger change of the strong one (dark and coloured speckles in red and blue areas). Below
/// [`LUMA_PEAK_FLOOR`] of the peak the change is therefore taken relative to that floor: the strong channel never moves
/// by more than 1 / 0.6 of the luminance change, as for a neutral. At or above the floor (greys, skin, pastels) this
/// is exactly `t / l` as before. The GPU kernels `ch_luma_apply_*` do the same.
pub(crate) fn luma_gain(l: f32, t: f32, peak: f32) -> f32 {
    let floor = LUMA_PEAK_FLOOR * peak;
    let t = t.max(0.0);
    let f = if l >= floor { t / l } else { 1.0 + (t - l) / floor };
    f.clamp(0.0, 4.0)
}

/// Clarity (large radius, midtones) and sharpening (small radius, edge mask) on the
/// luminance; colour stays, only the brightness per pixel is scaled.
fn local_contrast(img: &mut Rgb16, clarity: f32, s: &Settings, geo: Geo) {
    let (w, h) = (img.width, img.height);
    if w < 4 || h < 4 {
        return;
    }
    let luma: Vec<f32> = img
        .data
        .par_chunks(3)
        .map(|p| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 65535.0)
        .collect();
    let mut target = luma.clone();
    if clarity != 0.0 {
        // Radius ≈ 0.8 % of the image width (≈ 38 px at 4704 px), in output pixels
        let r = ((geo.full_w as f32 * 0.008) / geo.scale.max(1.0) / 1.7).round().max(1.0) as usize;
        let base = blur(&luma, w, h, r);
        let k = clarity.clamp(-1.0, 1.0) * 0.8;
        target.par_iter_mut().zip(luma.par_iter().zip(base.par_iter())).for_each(|(t, (&l, &b))| {
            // Emphasise midtones, spare highlights and shadows
            let m = (4.0 * l * (1.0 - l)).clamp(0.0, 1.0);
            *t = l + k * m * (l - b);
        });
    }
    // Sharpening only visible from a radius ≥ 0.5 output pixels (hardly in the downscaled preview); classic, halo-free
    // and the noise threshold in [`crate::detail_sharpen`]
    // remove lens blur (1.8, deconvolution, [`crate::lens_deblur`]) before the sharpening
    crate::lens_deblur::apply(&mut target, w, h, crate::lens_deblur::Params::from_settings(s, geo.scale), blur);
    // statistics of the whole photo, shared by preview, crops and export ([`crate::detail_stats`])
    let sharpen = crate::detail_sharpen::Params::from_settings(s, geo.scale);
    let stats = sharpen.uses_stats().then(|| crate::detail_stats::resolve(&target, w, h, s, sharpen.scale, geo.detail));
    // ⌥ on "Maskieren"/"Rauschschwelle": the grey picture of where it acts instead of the sharpened photo
    if crate::reveal::after_sharpening(s) {
        let stats = stats.or_else(|| Some(crate::detail_stats::resolve(&target, w, h, s, sharpen.scale, geo.detail)));
        if let Some(grey) = crate::detail_sharpen::reveal(&target, w, h, sharpen, blur, stats, crate::reveal::effective(s)) {
            img.data.par_chunks_mut(3).zip(grey.par_iter()).for_each(|(p, &g)| p.fill((g.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16));
        }
        return;
    }
    crate::detail_sharpen::apply(&mut target, w, h, sharpen, blur, stats);
    img.data.par_chunks_mut(3).zip(luma.par_iter().zip(target.par_iter())).for_each(|(p, (&l, &t))| {
        if l <= 1e-5 {
            return;
        }
        let peak = p[0].max(p[1]).max(p[2]) as f32 / 65535.0;
        let f = luma_gain(l, t, peak);
        for v in p.iter_mut() {
            *v = (*v as f32 * f).clamp(0.0, 65535.0) as u16;
        }
    });
}

/// Clarity and texture of process 2 ([`crate::local_contrast`]), then clarity of process 1, lens blur removal and
/// sharpening on the luminance ([`local_contrast`]).
fn luminance_block(img: &mut Rgb16, s: &Settings, geo: Geo) {
    let modern = crate::process::modern(s);
    let texture = if modern { s.raw.texture } else { 0.0 };
    if modern && crate::local_contrast::active(s.clarity, texture) {
        crate::local_contrast::apply_u16(&mut img.data, img.width, img.height, s.clarity, texture, geo.full_w.max(geo.full_h) as f32, geo.scale, crate::process::mid_texture(s), geo.origin());
    }
    let clarity = if modern { 0.0 } else { s.clarity };
    if clarity != 0.0 || s.sharpen > 0.0 || s.lens_deblur > 0.0 || crate::reveal::after_sharpening(s) {
        local_contrast(img, clarity, s, geo);
    }
}

/// The crop of the whole image a picture of `size` is, for the local adjustments (`None`: the whole image).
fn local_view(size: [usize; 2], geo: Geo) -> Option<masks::View> {
    (geo.scale == 1.0 && size != [geo.full_w, geo.full_h]).then_some(masks::View { full: [geo.full_w, geo.full_h], offset: [geo.off_x, geo.off_y] })
}

pub fn apply(img: &mut Rgb16, s: &Settings, geo: Geo) {
    // tone equalizer "show mask" and the like: shown as it is
    if crate::reveal::past_look(s) {
        return;
    }
    // a crop at full resolution: the local adjustments follow the whole image (see `local::apply_view`)
    crate::local::apply_view(img, s, local_view([img.width, img.height], geo));
    apply_after_local(img, s, geo);
}

/// [`apply`] from the look on: the local adjustments are done already (on the processor, or on the card, see
/// [`apply_on_card`]).
fn apply_after_local(img: &mut Rgb16, s: &Settings, geo: Geo) {
    if !active(s) {
        let _step = crate::defringe::active(s).then(|| compute_path::on_processor(pools::Stage::Look, Some(Cause::Planned("colour fringes alone"))));
        crate::defringe::apply(img, s, geo);
        return;
    }
    // the whole rest of the stage resident on the graphics card when it can ([`crate::look_chain`], from the colour
    // fringes on), in tiles when the whole image does not fit its budget ([`crate::look_tiles`]); the processor
    // computes everything when the card cannot
    let mut refused = None;
    let done = compute_path::on_card(pools::Stage::Look, || {
        if crate::look_tiles::run(img, s, geo) {
            return Some(());
        }
        let chain = crate::look_chain::Chain::plan(s, geo, img.width, img.height).map_err(|c| refused = Some(c)).ok()?;
        chain.run(img).then_some(())
    });
    if done.is_some() {
        return;
    }
    // (with the per-pixel loop alone the loop itself decides and lists its way, [`crate::look_pixel::run`])
    let _step = (refused != Some(crate::look_chain::LOOP_ALONE)).then(|| compute_path::on_processor(pools::Stage::Look, refused));
    // Remove colour fringes before all look steps (own detection on the output of the
    // Sigma tone curve, see there); no effect without an amount
    crate::defringe::apply(img, s, geo);
    luminance_block(img, s, geo);
    // ⌥ on a sharpening slider: its grey picture is shown as it is ([`crate::reveal`])
    if crate::reveal::after_sharpening(s) {
        return;
    }
    // glow of bright areas (1.8, linear light, [`crate::glow`]) before the tone curve: an optical effect of the scene
    crate::glow::apply_rgb16(img, s, &geo);
    // ⌥ on a glow slider: its grey preview is shown as it is
    if crate::reveal::after_glow(s) {
        return;
    }
    // Tone curve as a table (None = diagonal, step skipped). It acts as the first
    // colour step after clarity/sharpening: as in common photo apps it belongs to the base tonality on
    // which colour mixer and color grading build (so the grading zones follow the
    // brightness you see). Vignette, grain and matte shadows are effects on top; a
    // steep curve should not push the raised black point back down.
    let curve = crate::curve::CurveLut::new(&s.tone_curve);
    let hsl_on = !s.monochrome && s.hsl.iter().flatten().any(|&v| v != 0.0);
    // Process 2: the colour mixer is a spatial pass (guided filter, [`crate::color_eq`]) on the image after the tone
    // curve; the per-pixel loop then starts from its result.
    // The colour harmony ([`crate::harmony`]) is a pass of its own on the same buffer, after the colour mixer.
    let harmony_on = crate::harmony::active(s);
    let pre: Option<Vec<f32>> = ((hsl_on && crate::process::modern(s)) || harmony_on).then(|| {
        let mut d = vec![0f32; img.data.len()];
        let legacy_hsl = hsl_on && !crate::process::modern(s);
        d.par_chunks_mut(3).zip(img.data.par_chunks(3)).for_each(|(o, p)| {
            let c = [p[0] as f32 / 65535.0, p[1] as f32 / 65535.0, p[2] as f32 / 65535.0];
            let c = curve.as_ref().map_or(c, |lut| lut.apply(c));
            o.copy_from_slice(&if legacy_hsl { apply_hsl(c, &s.hsl, &s.hsl_width) } else { c });
        });
        let h = img.data.len() / 3 / img.width.max(1);
        if hsl_on && !legacy_hsl {
            crate::color_eq::apply(&mut d, img.width, h, &s.hsl, &s.hsl_width, crate::process::smooth_mixer(s), geo.scale);
        }
        crate::harmony::apply(&mut d, img.width, h, &s.harmony, crate::skin::smooth_radius(geo.full_w, geo.full_h, geo.scale));
        d
    });
    let hsl_on = hsl_on && pre.is_none();
    let width = img.width;
    // skin-tone weights after tone curve and colour mixer, smoothed edge-preserving (empty when the stage is off)
    let skin_w: Vec<f32> = if crate::skin::active(s) {
        let pre = |i: usize| {
            if let Some(p) = &pre {
                return [p[i * 3], p[i * 3 + 1], p[i * 3 + 2]];
            }
            let mut c = [img.data[i * 3] as f32 / 65535.0, img.data[i * 3 + 1] as f32 / 65535.0, img.data[i * 3 + 2] as f32 / 65535.0];
            if let Some(lut) = &curve {
                c = lut.apply(c);
            }
            if hsl_on {
                c = apply_hsl(c, &s.hsl, &s.hsl_width);
            }
            c
        };
        let height = img.data.len() / 3 / width.max(1);
        crate::skin::weight_map(width, height, crate::skin::smooth_radius(geo.full_w, geo.full_h, geo.scale), pre)
    } else {
        Vec::new()
    };
    // the per-pixel loop (curve, colour mixer 1, skin, grading, vignette, grain, matte): card or processor
    let height = img.data.len() / 3 / width.max(1);
    let plan = crate::look_pixel::Plan::new(s, geo, width, height, pre.as_deref(), hsl_on, &skin_w);
    crate::look_pixel::run(img, &plan);
    // film grain without a film: after the per-pixel loop, on the processor ([`crate::free_grain`])
    crate::free_grain::apply_rgb16(img, s, geo);
}

/// [`apply`] on the output of Sigma's stage that is still on the card ([`crate::sigma_out_gpu`]): when nothing before
/// the chain needs the image on the processor (local adjustments, the tone equalizer's mask view; colour fringes without any other look step) and
/// the chain covers the whole stage, the image goes from the output stage into the look chain on the card and comes
/// back once. Otherwise (or when the chain fails) it is read back and [`apply`] runs as usual. `None` only when the
/// read back fails.
pub fn apply_resident(out: &crate::sigma_out_gpu::Output, s: &Settings, geo: Geo) -> Option<Rgb16> {
    apply_resident_then(out, s, geo, None).map(|(img, _)| img)
}

/// [`apply_resident`] followed on the card by `tail` (the crop of [`crate::geometry_gpu::Crop`]) before the single
/// read back. The flag says whether `tail` was applied; `false` (look on the processor, or the tail could not run on
/// the card): the caller applies it on the processor.
pub fn apply_resident_then(out: &crate::sigma_out_gpu::Output, s: &Settings, geo: Geo, tail: Option<&dyn pools::GpuStage>) -> Option<(Rgb16, bool)> {
    apply_on_card(&out.image, s, geo, tail)
}

/// The entry of the look chain for any finished 16-bit sRGB image that is already on the card (packed two per word,
/// `channels == 3`, format `U16`): Sigma's output stage ([`apply_resident_then`]) and the output stage of the other
/// raw formats (`rawdev`). As [`apply_resident_then`]: look chain and `tail` on the card with one read back; otherwise
/// the image comes back and [`apply`] (and not the tail, flag `false`) runs on the processor. `None` only when the
/// read back fails.
pub fn apply_on_card(image: &pools::GpuImage, s: &Settings, geo: Geo, tail: Option<&dyn pools::GpuStage>) -> Option<(Rgb16, bool)> {
    let (w, h) = (image.width as usize, image.height as usize);
    // the local adjustments first, on the card when they can ([`crate::spots_card`], [`crate::local::on_card`]): the
    // look chain then continues from their result, which replaces the output image for everything after
    let local_on = !crate::reveal::past_look(s) && crate::local::active(s);
    let retouched = if local_on && crate::spots::active(s) { crate::spots_card::on_card(image, s) } else { None };
    // retouching still to do on the processor (the card did not take it, or it is not active)
    let retouch_left = crate::spots::active(s) && retouched.is_none();
    let seen = match &retouched {
        Some(crate::spots_card::Retouched::New(img)) => img,
        _ => image,
    };
    let masked = if local_on && !retouch_left { crate::local::masks_on_card(seen, s, local_view([w, h], geo)) } else { None };
    let masks_pending = crate::local::masks_active(s) && masked.is_none();
    let local_done = local_on && !retouch_left && !masks_pending;
    // an armed capture wants the picture the masks see: it is kept where the stage runs on the processor
    let capturing = crate::local::capture_pending();
    // retouched on the card, the masks (or only the capture) left for the processor
    let masks_only = local_on && !retouch_left && (masks_pending || capturing) && retouched.is_some();
    let image = masked.as_ref().unwrap_or(seen);
    // without the look the colour fringes run on the processor ([`apply`]); local adjustments the card did not take run
    // there first
    let card_only = !crate::reveal::past_look(s) && !capturing && (local_done || !crate::local::active(s)) && (active(s) || !crate::defringe::active(s));
    if card_only && active(s) {
        if let Ok(chain) = crate::look_chain::Chain::plan_resident(s, geo, w, h) {
            if let Some(done) = compute_path::on_card(pools::Stage::Look, || chain.run_from_then(&image.buffer, tail)) {
                return Some(done);
            }
        }
    }
    let dev = pools::shared_gpu().ok()?;
    // no look at all: output → tail on the card
    if let (true, false, Some(stage)) = (card_only, active(s), tail) {
        match stage.run_gpu(dev, image) {
            Ok(done) => {
                if let Some(img) = read_card(dev, &done) {
                    return Some((img, true));
                }
            }
            Err(pools::GpuError::Unavailable | pools::GpuError::TooLarge) => {}
            Err(e) => eprintln!("look: {} not on the card ({e:?}), the processor computes it", stage.name()),
        }
    }
    let mut img = read_card(dev, image)?;
    if masks_only {
        crate::local::apply_masks_view(&mut img, s, local_view([w, h], geo));
        apply_after_local(&mut img, s, geo);
    } else if local_done {
        apply_after_local(&mut img, s, geo);
    } else {
        apply(&mut img, s, geo);
    }
    Some((img, false))
}

/// Reads a packed 16-bit RGB image back from the card (blocking; worker threads only).
fn read_card(dev: &pools::GpuDevice, image: &pools::GpuImage) -> Option<Rgb16> {
    let _t = pools::gpu_timing::Span::start("look read back");
    let bytes = image.read_back(dev).wait(dev, pools::gpu_stage::PATIENCE).ok()?;
    let n = image.pixels() * 3;
    Some(Rgb16 { width: image.width as usize, height: image.height as usize, data: bytemuck::pod_collect_to_vec::<u8, u16>(bytes.get(..n * 2)?) })
}

/// Extended-range export path; the legacy RGB16 path stays unchanged.
#[path = "look_wide.rs"]
pub mod wide;

#[cfg(test)]
mod width_tests {
    use super::*;

    /// Neutral widths give the weights of 1.7 exactly (same function), and the tents agree with them.
    #[test]
    fn neutral_width_is_the_old_crossfade() {
        let one = [HSL_WIDTH_DEFAULT; 8];
        for i in 0..3600 {
            let h = i as f32 / 10.0;
            assert_eq!(hsl_weights_width(h, &one), hsl_weights(h), "{h}");
            let (a, b) = (tent_weights(h, &one), hsl_weights(h));
            for k in 0..8 {
                assert!((a[k] - b[k]).abs() < 1e-5, "{h} {k}: {} {}", a[k], b[k]);
            }
        }
    }

    /// Wider and narrower ranges, across red too; the limits hold.
    #[test]
    fn width_widens_and_narrows_symmetrically() {
        let mut w = [1.0f32; 8];
        w[5] = 2.0; // blue (240°), neighbours aqua 180° and purple 270°
        assert_eq!(hsl_weights_width(240.0, &w)[5], 1.0);
        assert!((hsl_weights_width(180.0, &w)[5] - 0.5).abs() < 1e-6);
        assert!((hsl_weights_width(285.0, &w)[5] - 0.25).abs() < 1e-6);
        w[5] = 0.5;
        assert_eq!(hsl_weights_width(205.0, &w)[5], 0.0);
        assert!((hsl_weights_width(232.5, &w)[5] - 0.75).abs() < 1e-6);
        // red (0°): neighbours magenta 300° and orange 30°
        let mut r = [1.0f32; 8];
        r[0] = 2.0;
        assert!((hsl_weights_width(330.0, &r)[0] - 0.75).abs() < 1e-6);
        assert!((hsl_weights_width(-30.0, &r)[0] - 0.75).abs() < 1e-6);
        assert!((hsl_weights_width(30.0, &r)[0] - 0.5).abs() < 1e-6);
        r[0] = 100.0; // limited to the maximum
        assert!((hsl_weights_width(60.0, &r)[0] - (1.0 - 60.0 / (30.0 * HSL_WIDTH_MAX))).abs() < 1e-6);
        assert_eq!(hsl_weights_width(150.0, &r)[0], 0.0);
    }
}

#[cfg(test)]
mod smooth_tests {
    use super::*;

    /// Soft weights: with neutral widths they add up to 1 everywhere, are continuous across red, and the linear
    /// weights stay the same function as before.
    #[test]
    fn smooth_weights_partition_and_wrap() {
        let one = [1.0f32; 8];
        for i in 0..7200 {
            let h = i as f32 / 20.0;
            let s: f32 = mixer_weights(h, &one, true).iter().sum();
            assert!((s - 1.0).abs() < 1e-5, "{h}: {s}");
            assert_eq!(mixer_weights(h, &one, false), hsl_weights(h));
        }
        // continuous across 0°/360°
        let (a, b) = (mixer_weights(359.999, &one, true), mixer_weights(0.0, &one, true));
        for k in 0..8 {
            assert!((a[k] - b[k]).abs() < 1e-3, "{k}");
        }
        // half way between centres one half, at the centre 1, soft (zero slope) at the centre
        assert!((mixer_weights(210.0, &one, true)[5] - 0.5).abs() < 1e-6);
        assert_eq!(mixer_weights(240.0, &one, true)[5], 1.0);
        assert!(1.0 - mixer_weights(241.0, &one, true)[5] < 0.01);
    }
}
