use super::*;
/// Neutral is 0 everywhere; EV for exposure, normalized sliders otherwise. The sliders after `noise_reduction` came
/// with document version 4 and are written only when they differ from neutral.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Adjustments {
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub temperature: f32,
    pub tint: f32,
    pub saturation: f32,
    pub clarity: f32,
    pub texture: f32,
    pub sharpness: f32,
    pub noise_reduction: f32,
    /// −1…1: the brightest tones up to ±1 EV (above the highlights)
    #[serde(skip_serializing_if = "zero")]
    pub whites: f32,
    /// −1…1: lifts (+) or deepens (−) the darkest tones
    #[serde(skip_serializing_if = "zero")]
    pub blacks: f32,
    /// −1…1: removes (+) or adds (−) a bright veil, with a little saturation
    #[serde(skip_serializing_if = "zero")]
    pub dehaze: f32,
    /// colour grading of shadows, midtones, highlights: hue in degrees (0…360), strength 0…1 (as the global wheels)
    #[serde(skip_serializing_if = "no_grade")]
    pub grade_shadows: [f32; 2],
    #[serde(skip_serializing_if = "no_grade")]
    pub grade_midtones: [f32; 2],
    #[serde(skip_serializing_if = "no_grade")]
    pub grade_highlights: [f32; 2],
    /// −1…1: moves the border between shadows and highlights of the grading
    #[serde(skip_serializing_if = "zero")]
    pub grade_balance: f32,
    /// global wheel of the grading: hue in degrees (0…360), strength 0…1; tints all tones alike
    #[serde(skip_serializing_if = "no_grade")]
    pub grade_global: [f32; 2],
    /// −1…1: brightness of the grading per wheel (shadows, midtones, highlights, global)
    #[serde(skip_serializing_if = "no_luminance")]
    pub grade_luminance: [f32; 4],
    /// −1 (soft) … +1 (hard): transition between the tonal ranges of the grading ("Übergang")
    #[serde(skip_serializing_if = "zero")]
    pub grade_blending: f32,
    /// point curve (input, output, each 0…1, sRGB-encoded values, as the global tone curve); empty = none
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub curve: Vec<[f32; 2]>,
    /// 0…1: "Haut glätten", damps the fine detail scales of the brightness (see `skin_smooth`)
    #[serde(skip_serializing_if = "zero")]
    pub skin_smooth: f32,
    /// 0…1: "Poren erhalten", how much of the finest scale (pores) the smoothing keeps
    #[serde(skip_serializing_if = "zero")]
    pub skin_pores: f32,
}
fn zero(v: &f32) -> bool {
    *v == 0.0
}
fn no_grade(v: &[f32; 2]) -> bool {
    *v == [0.0, 0.0]
}
fn no_luminance(v: &[f32; 4]) -> bool {
    *v == [0.0; 4]
}
/// Most points of a mask's curve.
pub const CURVE_POINTS_MAX: usize = 16;
impl Adjustments {
    /// Does a slider of document version 4 differ from neutral?
    pub fn uses_version_4(&self) -> bool {
        self.whites != 0.0
            || self.blacks != 0.0
            || self.dehaze != 0.0
            || [self.grade_shadows, self.grade_midtones, self.grade_highlights].iter().any(|g| !no_grade(g))
            || self.grade_balance != 0.0
            || !no_grade(&self.grade_global)
            || !no_luminance(&self.grade_luminance)
            || self.grade_blending != 0.0
            || !self.curve.is_empty()
            || self.skin_smooth != 0.0
            || self.skin_pores != 0.0
    }
    /// Does "Haut glätten" act?
    pub fn smooths_skin(&self) -> bool {
        self.skin_smooth > 0.0
    }
    /// Is "Haut glätten" all the layer does (the other sliders neutral)? Then the rest of the layer is skipped.
    pub(crate) fn only_skin(&self) -> bool {
        *self == Adjustments { skin_smooth: self.skin_smooth, skin_pores: self.skin_pores, ..Default::default() }
    }
    pub fn validate(&self) -> Result<()> {
        if !self.exposure.is_finite() || self.exposure.abs() > 10.0 {
            return Err("Belichtung außerhalb ±10 EV".into());
        }
        if [
            self.contrast,
            self.highlights,
            self.shadows,
            self.temperature,
            self.tint,
            self.saturation,
            self.clarity,
            self.texture,
        ]
        .iter()
        .any(|v| !v.is_finite() || v.abs() > 1.0)
            || !unit(self.sharpness)
            || !unit(self.noise_reduction)
        {
            return Err("Korrekturparameter außerhalb des Bereichs".into());
        }
        let grades = [self.grade_shadows, self.grade_midtones, self.grade_highlights, self.grade_global];
        if [self.whites, self.blacks, self.dehaze, self.grade_balance, self.grade_blending].iter().chain(self.grade_luminance.iter()).any(|v| !v.is_finite() || v.abs() > 1.0)
            || grades.iter().any(|g| !g[0].is_finite() || !(0.0..=360.0).contains(&g[0]) || !unit(g[1]))
            || self.curve.len() > CURVE_POINTS_MAX
            || self.curve.iter().flatten().any(|v| !unit(*v))
            || !unit(self.skin_smooth)
            || !unit(self.skin_pores)
        {
            return Err("Korrekturparameter außerhalb des Bereichs".into());
        }
        Ok(())
    }
}
/// sRGB transfer, continued for negative values (sign kept) and beyond 1 (same power).
pub(crate) fn encode(v: f32) -> f32 {
    let a = v.abs();
    let e = if a <= 0.0031308 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    e.copysign(v)
}
pub(crate) fn decode(e: f32) -> f32 {
    let a = e.abs();
    let v = if a <= 0.04045 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) };
    v.copysign(e)
}
/// Hue direction of a grading wheel: a fully saturated colour minus its Rec.709 luminance (zero luminance).
fn hue_offset(hue: f32) -> [f32; 3] {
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
/// Samples of a curve table over encoded values 0…1.
pub(crate) const LUT: usize = 1024;
/// Brightness of the veil that "Dunst" removes or adds (linear), and how much of it at ±1.
const VEIL: f32 = 0.35;
const VEIL_AMOUNT: f32 = 0.15;

/// The sliders of version 4, prepared once per layer (same numbers for the processor and the GPU).
pub(crate) struct Extra<'a> {
    pub any: bool,
    /// curve table over encoded values (empty: no curve)
    pub lut: Vec<f32>,
    /// grading offsets of shadows, midtones, highlights (encoded units, global wheel and luminance included),
    /// `None`: no grading
    pub grades: Option<[[f32; 3]; 3]>,
    // read by the GPU path only
    pub pivot: f32,
    /// smoothstep borders of the shadow weight (falls from 1 to 0 between [0] and [1]) and of the highlight weight
    /// (rises between [2] and [3]); with "Übergang" 0 exactly (0, pivot) and (pivot, 1)
    pub bounds: [f32; 4],
    /// grading table given by the caller (process 3): replaces `grades`
    pub table: Option<&'a crate::GradeTable>,
}
/// Luminance ±1 of a grading wheel: offset in encoded units.
const GRADE_LUMINANCE: f32 = 0.2;
/// Borders of the grading weights for `pivot` and "Übergang" `blending` (−1 soft … +1 hard): the transitions narrow
/// to a fifth of their width at +1 and widen to twice at −1, around the same middle.
pub(crate) fn grade_bounds(pivot: f32, blending: f32) -> [f32; 4] {
    if blending == 0.0 {
        return [0.0, pivot, pivot, 1.0];
    }
    let b = blending.clamp(-1.0, 1.0);
    let f = if b > 0.0 { 1.0 - 0.8 * b } else { 1.0 - b };
    let (sc, sh) = (pivot / 2.0, pivot / 2.0 * f);
    let (hc, hh) = ((pivot + 1.0) / 2.0, (1.0 - pivot) / 2.0 * f);
    [sc - sh, sc + sh, hc - hh, hc + hh]
}
impl<'a> Extra<'a> {
    pub(crate) fn new(a: &Adjustments, table: Option<&'a crate::GradeTable>) -> Self {
        let lut = crate::curve::table(&a.curve);
        let lum = a.grade_luminance;
        let grading = [a.grade_shadows, a.grade_midtones, a.grade_highlights, a.grade_global].iter().any(|g| g[1] > 0.0) || lum.iter().any(|v| *v != 0.0);
        // as the global colour grading: offsets of 0.35 × strength in encoded units
        let wheel = |[h, s]: [f32; 2]| hue_offset(h).map(|c| c * s.clamp(0.0, 1.0) * 0.35);
        let grades = (grading && table.is_none()).then(|| {
            let mut g = [a.grade_shadows, a.grade_midtones, a.grade_highlights].map(wheel);
            // the weights of the three ranges add up to 1 or more: the global wheel and its luminance go into each
            let global = (a.grade_global[1] > 0.0).then(|| wheel(a.grade_global));
            for (k, o) in g.iter_mut().enumerate() {
                let l = (lum[k] + lum[3]) * GRADE_LUMINANCE;
                for (c, v) in o.iter_mut().enumerate() {
                    if let Some(gl) = global {
                        *v += gl[c];
                    }
                    if l != 0.0 {
                        *v += l;
                    }
                }
            }
            g
        });
        let any = a.blacks != 0.0 || a.dehaze != 0.0 || !lut.is_empty() || grades.is_some() || table.is_some();
        let pivot = (0.5 - 0.3 * a.grade_balance).clamp(0.15, 0.85);
        Self { any, lut, grades, pivot, bounds: grade_bounds(pivot, a.grade_blending), table }
    }
    /// The steps of version 4 after contrast, on the corrected colour `q`.
    pub(crate) fn apply(&self, a: &Adjustments, q: &mut [f32; 3]) {
        if a.blacks != 0.0 {
            // the global blacks curve on the corrected colour, noise-robust like the global slider
            *q = crate::blacks_scale(*q, crate::LUMA, 0.0, a.blacks);
        }
        if a.dehaze > 0.0 {
            let h = a.dehaze * VEIL_AMOUNT;
            for v in q.iter_mut() {
                *v = (*v - h * VEIL) / (1.0 - h);
            }
        } else if a.dehaze < 0.0 {
            let h = -a.dehaze * VEIL_AMOUNT;
            for v in q.iter_mut() {
                *v = *v * (1.0 - h) + h * VEIL;
            }
        }
        if !self.lut.is_empty() {
            for v in q.iter_mut() {
                let e = encode(*v);
                let f = e.clamp(0.0, 1.0) * (LUT - 1) as f32;
                let i = (f as usize).min(LUT - 2);
                let t = f - i as f32;
                let c = self.lut[i] + (self.lut[i + 1] - self.lut[i]) * t;
                // beyond white the curve continues with slope 1
                *v = decode(c + (e - 1.0).max(0.0));
            }
        }
        if let Some(g) = &self.grades {
            let l = encode(luma(q).max(0.0)).clamp(0.0, 1.0);
            let [s0, s1, h0, h1] = self.bounds;
            let ws = 1.0 - smoothstep(s0, s1, l);
            let wh = smoothstep(h0, h1, l);
            let wm = (1.0 - ws - wh).max(0.0);
            for (k, v) in q.iter_mut().enumerate() {
                *v = decode(encode(*v) + ws * g[0][k] + wm * g[1][k] + wh * g[2][k]);
            }
        }
        if let Some(t) = self.table {
            *q = t.sample(q.map(encode)).map(decode);
        }
    }
}
/// Floats of one layer's parameter block for the shaders ([`layer_params`]); the first [`P_AMOUNT`] are the sliders.
pub(crate) const PARAM_STRIDE: usize = 1064;
/// Index of the layer's strength in its parameter block (resident shader: multiplies the weight).
pub(crate) const P_AMOUNT: usize = 1061;
/// Index of the weight slot of the layer in the page that holds its weights (resident shader).
pub(crate) const P_SLOT: usize = 1062;
/// Start of the layer's grading table in the table buffer, in floats, as the bits of a u32 kept in the f32 slot (a
/// value would be rounded beyond 2^24; resident shader).
pub(crate) const P_TABLE: usize = 1063;

/// The parameter block of one layer for `gpu_layer.wgsl`, [`PARAM_STRIDE`] floats: image size, box radius (set by the
/// caller), the sliders, the sliders of version 4 (flag at 15), curve table, borders of the grading weights, grading
/// table on / points per axis; strength, slot and table offset stay 0 for the caller to fill. One place for both card
/// paths (one layer on an image from the processor, `gpu`; all layers on the resident image, `resident`).
pub(crate) fn layer_params(a: &Adjustments, table: Option<&crate::GradeTable>, width: usize, height: usize) -> Vec<f32> {
    let mut base = vec![width as f32, height as f32, 1.0, 2.0, a.exposure, a.contrast, a.highlights, a.shadows, a.temperature, a.tint, a.saturation, a.clarity, a.texture, a.sharpness, a.noise_reduction, 0.0];
    // sliders of version 4 (flag p[15]): whites, blacks, dehaze, grading offsets 3 x 3, pivot, curve table
    let extra = Extra::new(a, table);
    base.push(a.whites);
    if extra.any {
        base[15] = 1.0;
        base.extend([a.blacks, a.dehaze]);
        let g = extra.grades.unwrap_or_default();
        base.extend(g.iter().flatten());
        base.push(if extra.grades.is_some() { 1.0 } else { 0.0 });
        base.push(extra.pivot);
        base.push(if extra.lut.is_empty() { 0.0 } else { 1.0 });
        if extra.lut.is_empty() {
            base.extend([0.0f32; LUT]);
        } else {
            base.extend(&extra.lut);
        }
        // p[1055..1059]: borders of the grading weights (after the curve table, fixed place)
        base.extend(extra.bounds);
        // p[1059]: grading table on, p[1060]: its points per axis
        base.extend(extra.table.map_or([0.0, 0.0], |t| [1.0, t.n() as f32]));
    } else {
        base.extend([0.0f32; 15]);
    }
    base.resize(PARAM_STRIDE, 0.0);
    base
}
fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    smooth((x - a) / (b - a))
}

/// Pure function; layers follow in stored order, each mask before its adjustment.
pub fn apply(image: Image<'_>, document: &Document) -> Result<Vec<f32>> {
    apply_view(image, document, View::whole(&image))
}

/// Filter radii (pixels) of the spatial planes of one layer: fine, medium (texture), wide (clarity).
pub(crate) fn radii(short: usize) -> [usize; 3] {
    let short = short as f32;
    [1, (short * 0.004).round().max(1.0) as usize, (short * 0.016).round().max(1.0) as usize]
}

/// Margin in pixels a crop needs around it so that [`apply_view`] gives the same result inside the
/// crop as on the whole image (`full` pixels): the reach of the spatial filters of all layers added up
/// (each layer reads the output of the previous one).
pub fn margin(document: &Document, full: [usize; 2]) -> usize {
    let short = full[0].min(full[1]);
    let r = radii(short);
    let scale = (short as f32 / 1000.0).max(0.001);
    document
        .layers
        .iter()
        .map(|l| {
            let a = &l.adjustments;
            if !l.active() {
                return 0;
            }
            // the refined edge reads the picture around the band
            let edge = if l.refines() { crate::refine::reach(l.refine, short) } else { 0 };
            let edge = edge + if a.smooths_skin() { crate::skin_smooth::reach(short) } else { 0 };
            if a.clarity == 0.0 && a.texture == 0.0 && a.sharpness == 0.0 && a.noise_reduction == 0.0 {
                return edge;
            }
            edge + if document.version >= 2 {
                let mut m = r[0];
                if a.texture != 0.0 {
                    m = m.max(r[1]);
                }
                if a.clarity != 0.0 {
                    m = m.max(r[2]);
                }
                m
            } else {
                // bilinear taps at ±radius
                (scale * 16.0).ceil() as usize + 2
            }
        })
        .sum()
}

/// Like [`apply`] for a crop of a larger image (see [`View`]): masks and filter sizes follow the
/// whole image; filters are cut at the edges of the crop (enough margin: [`margin`]).
pub fn apply_view(image: Image<'_>, document: &Document, view: View) -> Result<Vec<f32>> {
    apply_view_graded(image, document, view, &[])
}

/// Like [`apply_view`], with the colour grading of layers given as tables (by layer index, see
/// [`crate::GradeTables`]).
pub fn apply_view_graded(image: Image<'_>, document: &Document, view: View, tables: &crate::GradeTables) -> Result<Vec<f32>> {
    document.validate()?;
    check_finite(image.data, document)?;
    let mut current: std::borrow::Cow<'_, [f32]> = std::borrow::Cow::Borrowed(image.data);
    for (index, layer) in document.layers.iter().enumerate() {
        current = layer_cpu(current, [image.width, image.height], document.version, layer, crate::grade_table::of(tables, index), view)?;
    }
    Ok(current.into_owned())
}

/// A picture with NaN or infinity is refused when a layer acts (as the output of every layer was checked before; now
/// layers without a spatial filter change the picture in place and check only the pixels they write).
pub(crate) fn check_finite(data: &[f32], document: &Document) -> Result<()> {
    if document.layers.iter().any(Layer::active) && !data.par_iter().all(|v| v.is_finite()) {
        return Err("Korrektur überschreitet den f32-Wertebereich".into());
    }
    Ok(())
}

/// One layer on the processor: `current` is the picture the layer sees (`size` pixels, a crop `view` of the whole),
/// the result the picture after it. A layer that is off, at strength 0 or neutral returns `current` as it is. The
/// document `version` (not the layer) decides about the range limit of the spatial filters. Shared by
/// [`apply_view_graded`] and the hybrid of the card path ([`crate::gpu`]: layers without a spatial filter stay here).
pub(crate) fn layer_cpu<'a>(
    mut current: std::borrow::Cow<'a, [f32]>,
    [width, height]: [usize; 2],
    version: u32,
    layer: &Layer,
    table: Option<&crate::GradeTable>,
    view: View,
) -> Result<std::borrow::Cow<'a, [f32]>> {
    let a = &layer.adjustments;
    let extra = Extra::new(a, table);
    // switched off, strength 0 or neutral: nothing to do (the document was checked above)
    if !layer.active() {
        return Ok(current);
    }
    // "Haut glätten" first, on the picture the layer sees (same step as behind the GPU path)
    let mut known = None;
    if a.smooths_skin() {
        known = crate::skin_smooth::layer_in_place(current.to_mut(), width, height, layer, view)?;
        if a.only_skin() {
            return Ok(current);
        }
    }
    let amount = layer.amount;
    let base_exposure = 2.0f32.powf(a.exposure);
    let gains = [
        2.0f32.powf(0.5 * a.temperature - 0.25 * a.tint),
        2.0f32.powf(0.5 * a.tint),
        2.0f32.powf(-0.5 * a.temperature - 0.25 * a.tint),
    ];
    let spatial =
        a.clarity != 0.0 || a.texture != 0.0 || a.sharpness != 0.0 || a.noise_reduction != 0.0;
    let planes = if spatial && version >= 2 {
        Some(crate::filters::planes(
            &current,
            width,
            height,
            [
                a.noise_reduction != 0.0 || a.sharpness != 0.0,
                a.texture != 0.0,
                a.clarity != 0.0,
            ],
            radii(view.short()),
        ))
    } else {
        None
    };
    let scale = (view.short() as f32 / 1000.0).max(0.001);
    // a refined edge needs the weights of the whole crop first; otherwise each pixel samples the mask itself
    // (weights of the skin smoothing that do not depend on the picture: taken over, the same per-pixel samples)
    // (a kept weight map takes the place of both: [`crate::weight_cache`], for sizes it keeps)
    let refined: Option<crate::weight_cache::Weights> = if let Some(w) = known {
        Some(std::sync::Arc::new(w))
    } else if let Some(w) = crate::weight_cache::get(layer, Image::new(width, height, &current)?, view)? {
        Some(w)
    } else if layer.refines() {
        Some(std::sync::Arc::new(layer.weights(Image::new(width, height, &current)?, view)?))
    } else {
        None
    };
    let mask = if refined.is_none() { Some(Prepared::for_view(&layer.mask, view, Image { width, height, data: &current })?) } else { None };
    // the weight of pixel `i` holding `p`, strength included (at 1 exactly the former value)
    let weight_of = |i: usize, p: &[f32]| -> f32 {
        let weight = match &refined {
            Some(w) => w[i],
            None => mask.as_ref().map_or(0.0, |m| m.sample(view.point(i % width, i / width), p)),
        };
        if amount == 1.0 { weight } else { weight * amount }
    };
    // the pixel after the correction: `p` the picture's value, `v` the value the spatial filters made of it (`p` itself
    // without them)
    let shade = |p: &[f32], v: [f32; 3], weight: f32| -> [f32; 3] {
        let lum = luma(p).max(0.0);
        let mut tonal = 1.0
            + a.shadows * (1.0 - smooth(lum / 0.5))
            + a.highlights * smooth((lum - 0.25) / 0.75);
        if a.whites != 0.0 {
            tonal += a.whites * smooth(lum - 0.5);
        }
        let exposure = if a.shadows == 0.0 && a.highlights == 0.0 && a.whites == 0.0 {
            base_exposure
        } else {
            base_exposure * 2.0f32.powf(tonal - 1.0)
        };
        let mut q = [0.; 3];
        for c in 0..3 {
            let mut v = v[c];
            v *= exposure * gains[c];
            // Signed power contrast about 18% gray, continuous through black.
            if a.contrast != 0.0 {
                v = 0.18 * (v / 0.18).abs().powf(1.0 + 0.5 * a.contrast) * v.signum();
            }
            q[c] = v;
        }
        if extra.any {
            extra.apply(a, &mut q);
        }
        // "Dunst" adds a little saturation (removing a veil) or takes it (adding one)
        let saturation = if a.dehaze == 0.0 { a.saturation } else { a.saturation + 0.3 * a.dehaze };
        let yq = luma(&q);
        let mut out = [0.0; 3];
        for c in 0..3 {
            let v = if saturation == 0.0 {
                q[c]
            } else {
                yq + (q[c] - yq) * (1.0 + saturation)
            };
            out[c] = p[c] + weight * (v - p[c]);
        }
        out
    };
    if !spatial {
        // No neighbours are read: each pixel changes alone, so it changes in place (no second picture, and the
        // pixels outside the mask are not even touched). The same per-pixel numbers as the separate output below.
        let bad = std::sync::atomic::AtomicBool::new(false);
        // in runs of pixels (one task per pixel costs more than a sparse mask's weights); a run the kept weights call
        // empty is skipped without a look at the picture
        const RUN: usize = 4096;
        current.to_mut().par_chunks_mut(3 * RUN).enumerate().for_each(|(k, run)| {
            if let Some(w) = &refined {
                if w[k * RUN..k * RUN + run.len() / 3].iter().all(|v| *v == 0.0) {
                    return;
                }
            }
            for (j, px) in run.chunks_exact_mut(3).enumerate() {
                let p = [px[0], px[1], px[2]];
                let weight = weight_of(k * RUN + j, &p);
                if weight == 0.0 {
                    continue;
                }
                let out = shade(&p, p, weight);
                if !out.iter().all(|v| v.is_finite()) {
                    bad.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                px.copy_from_slice(&out);
            }
        });
        if bad.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("Korrektur überschreitet den f32-Wertebereich".into());
        }
        return Ok(current);
    }
    // Separate immutable input and output prevents neighborhood feedback and tile seams.
    let mut output = vec![0.0; current.len()];
    output.par_chunks_mut(3).enumerate().for_each(|(i, out)| {
        let x = i % width;
        let y = i / width;
        let p = &current[i * 3..i * 3 + 3];
        let weight = weight_of(i, p);
        if weight == 0.0 {
            out.copy_from_slice(p);
            return;
        }
        let mut v3 = [0.0f32; 3];
        for c in 0..3 {
            let mut v = p[c];
            let fine = planes.as_ref().map_or_else(
                || blur(&current, width, height, x, y, c, 1.0),
                |b| {
                    if b[0].is_empty() {
                        p[c]
                    } else {
                        b[0][i * 3 + c]
                    }
                },
            );
            let medium = if a.texture != 0.0 {
                planes.as_ref().map_or_else(
                    || blur(&current, width, height, x, y, c, scale * 4.0),
                    |b| {
                        if b[1].is_empty() {
                            p[c]
                        } else {
                            b[1][i * 3 + c]
                        }
                    },
                )
            } else {
                fine
            };
            let wide = if a.clarity != 0.0 {
                planes.as_ref().map_or_else(
                    || blur(&current, width, height, x, y, c, scale * 16.0),
                    |b| {
                        if b[2].is_empty() {
                            p[c]
                        } else {
                            b[2][i * 3 + c]
                        }
                    },
                )
            } else {
                fine
            };
            // Range-limited denoising protects strong edges; unsharp residuals retain sign/HDR.
            let delta = fine - v;
            v += a.noise_reduction * delta / (1.0 + (delta / 0.03).powi(2));
            let limit = |d: f32, t: f32| {
                if version >= 2 {
                    d / (1.0 + (d / t).powi(2))
                } else {
                    d
                }
            };
            v += a.sharpness * limit(p[c] - fine, 0.025)
                + a.texture * limit(p[c] - medium, 0.04) * 0.5
                + a.clarity * limit(p[c] - wide, 0.08) * 0.5;
            v3[c] = v;
        }
        out.copy_from_slice(&shade(p, v3, weight));
    });
    if !output.par_iter().all(|v| v.is_finite()) {
        return Err("Korrektur überschreitet den f32-Wertebereich".into());
    }
    current = std::borrow::Cow::Owned(output);
    Ok(current)
}
// Fixed separable binomial 3×3 kernel with bilinear taps, radius relative to short image edge.
// Clamped boundary extension; no mask applied to neighbors (prevents halos from mask borders).
fn blur(data: &[f32], w: usize, h: usize, x: usize, y: usize, c: usize, radius: f32) -> f32 {
    let center = data[(y * w + x) * 3 + c];
    let mut sum = 0.0;
    for (dy, wy) in [(-radius, 0.25), (0.0, 0.5), (radius, 0.25)] {
        for (dx, wx) in [(-radius, 0.25), (0.0, 0.5), (radius, 0.25)] {
            let fx = (x as f32 + dx).clamp(0.0, (w - 1) as f32);
            let fy = (y as f32 + dy).clamp(0.0, (h - 1) as f32);
            let x0 = fx.floor() as usize;
            let y0 = fy.floor() as usize;
            let x1 = (x0 + 1).min(w - 1);
            let y1 = (y0 + 1).min(h - 1);
            let tx = fx - x0 as f32;
            let ty = fy - y0 as f32;
            let tl = data[(y0 * w + x0) * 3 + c];
            let tr = data[(y0 * w + x1) * 3 + c];
            let bl = data[(y1 * w + x0) * 3 + c];
            let br = data[(y1 * w + x1) * 3 + c];
            let top = tl + (tr - tl) * tx;
            let bot = bl + (br - bl) * tx;
            sum += (top + (bot - top) * ty - center) * wx * wy;
        }
    }
    center + sum
}

#[cfg(test)]
mod view_tests {
    use super::*;
    /// A crop with the margin of [`margin`] gives the same values as the whole image inside the crop.
    #[test]
    fn crop_with_margin_matches_whole_image() {
        let (w, h) = (240usize, 160usize);
        let data: Vec<f32> = (0..w * h * 3)
            .map(|i| 0.2 + 0.15 * ((i as f32 * 0.37).sin() + ((i / (w * 3)) as f32 * 0.11).cos()))
            .collect();
        let doc = Document::from_json(
            r#"{"version":2,"layers":[{"mask":{"type":"radial","center":[0.5,0.5],"radii":[0.3,0.25],"angle":0.4,"feather":0.5},"adjustments":{"exposure":0.5,"clarity":0.4}},{"mask":{"type":"brush","points":[[0.3,0.3],[0.5,0.45],[0.7,0.5]],"radius":0.05,"hardness":0.5,"flow":0.6},"adjustments":{"texture":0.5,"noise_reduction":0.3}}]}"#,
        )
        .unwrap();
        let whole = apply(Image::new(w, h, &data).unwrap(), &doc).unwrap();
        let m = margin(&doc, [w, h]);
        assert!(m >= 3);
        let (x, y, cw, ch) = (70usize, 40usize, 60usize, 50usize);
        let (x0, y0) = (x - m, y - m);
        let (ew, eh) = (cw + 2 * m, ch + 2 * m);
        let crop: Vec<f32> = (y0..y0 + eh).flat_map(|yy| data[(yy * w + x0) * 3..(yy * w + x0 + ew) * 3].to_vec()).collect();
        let view = View { full: [w, h], offset: [x0, y0] };
        let part = apply_view(Image::new(ew, eh, &crop).unwrap(), &doc, view).unwrap();
        for yy in 0..ch {
            for xx in 0..cw {
                for c in 0..3 {
                    let a = whole[((y + yy) * w + x + xx) * 3 + c];
                    let b = part[((m + yy) * ew + m + xx) * 3 + c];
                    assert!((a - b).abs() < 1e-5, "{a} {b} at {xx},{yy}");
                }
            }
        }
    }
}
