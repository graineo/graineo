//! Classic chain, output step: from the linear working codes of the chain (after the
//! detail step) to the 16-bit export in sRGB (or Adobe RGB), matching Sigma's TIFF exports.
//!
//! Per pixel and layer (the working space has the primaries of ROMM RGB, linear, 4096 = 1.0):
//! 1. The linear code goes through the cube-root table of the detail step; the cube-root code
//!    indexes a **tone table** per layer. The tone table holds the four tone sliders
//!    (exposure, contrast, shadow, highlight; the colour mode adds its contrast compensation) and
//!    the colour adjustment (R/G/B gains) and returns a linear value (4096 = 1.0, at most 4.0):
//!    - exposure and the gains are slopes before the curve (gains normalised by the mean of their
//!      weighted arithmetic and harmonic mean 0.3/0.5/0.2),
//!    - the shadow slider sets a black offset,
//!    - above a threshold the curve is a power function (contrast as exponent around 18 % grey)
//!      with a soft shoulder whose sharpness the highlight slider sets,
//!    - below the threshold a straight line in the display-encoded domain (sRGB-type encoding)
//!      that meets the power section in value,
//!    - the table is evaluated every 32 codes and interpolated linearly in between.
//!
//!    The gains of the colour adjustment are first scaled so that the weighted mean
//!    (0.3/0.55/0.15) of the image mean stays the same.
//! 2. A 3 × 3 **saturation matrix** (12-bit fixed point): diagonal `1 − 2a`, elsewhere `a`,
//!    `a = −saturation / 6`.
//! 3. A **gamma table** (65536 entries, index = linear value, 4096 = 1.0) to the encoding of ROMM
//!    RGB with gamma 1/1.8 and a straight toe (slope 9, offset 0.01367; negative values continue
//!    the straight line), with a highlight shoulder above 0.4 of the encoded range
//!    (`1.5 y / ⁴√(y⁴ + 5.0625)`), sampled at growing steps and interpolated.
//! 4. A **colour management** step from ROMM RGB (gamma 1.8 as stored in its profile,
//!    D50 primaries) to the output space: sRGB (the standard curve sampled at 1024 points) or
//!    Adobe RGB (gamma 563/256), relative colorimetric, 16 bit.
//!
//! Published standards in this step: the ROMM RGB primaries, its D50 white and the gamma 1/1.8
//! encoding are ISO 22028-2 (ROMM RGB / RIMM RGB; the colorants and the gamma 461/256 are those of
//! the standard's ICC profile), the sRGB curve is IEC 61966-2-1, the Adobe RGB gamma 563/256 is
//! Adobe RGB (1998). The tone table, the toe (slope 9, offset 0.01367), the shoulder and the
//! saturation matrix are matched to the exports.
//!
//! Sharpness acts earlier, in the detail step: the high-pass is added with the amount
//! `1 + sharpness` (see [`super::detail::with_sharpness`]). Fill Light needs a local gain image of the
//! chain that is not built yet; the slider is accepted but has no effect (only 0 is exact).

use std::sync::OnceLock;

use super::detail;
use super::calibration::Data;
use crate::RenderVariant;

/// Sliders of the output in Sigma's units (neutral: 0, colour adjustment `[1; 3]`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slider {
    pub exposure: f64,
    pub contrast: f64,
    pub shadows: f64,
    pub highlights: f64,
    /// whites and blacks (−1 … +1): a levels step on the tone tables ([`crate::tone_levels`])
    pub whites: f32,
    pub blacks: f32,
    pub saturation: f64,
    /// acts in the detail step ([`super::detail::with_sharpness`]), not here
    pub sharpness: f64,
    /// not built yet (no effect)
    pub fill_light: f64,
    pub color_balance: [f64; 3],
}

impl Default for Slider {
    fn default() -> Self {
        Slider { exposure: 0.0, contrast: 0.0, shadows: 0.0, highlights: 0.0, whites: 0.0, blacks: 0.0, saturation: 0.0, sharpness: 0.0, fill_light: 0.0, color_balance: [1.0; 3] }
    }
}

impl Slider {
    /// Sliders stored in the file (colour mode values; missing values neutral).
    pub fn from_file(a: &x3f::sppa::SppAdjustments) -> Self {
        let z = |v: Option<f32>| v.map_or(0.0, f64::from);
        let t = &a.color;
        Slider {
            exposure: z(t.exposure),
            contrast: z(t.contrast),
            shadows: z(t.shadow),
            highlights: z(t.highlight),
            whites: 0.0,
            blacks: 0.0,
            saturation: z(a.saturation),
            sharpness: z(t.sharpness),
            fill_light: z(t.fill_light),
            color_balance: a.color_adjust.map_or([1.0; 3], |c| c.map(f64::from)),
        }
    }
}

/// Variants of the tone table that depend on the request rather than on the image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// The newer form of the tone table: exposure +0.6, contrast +0.4, shadow −0.2, highlight
    /// +0.2 on top of the sliders (off for the colour mode "Neutral"). With the older form only
    /// the highlight slider gets +0.8 at ISO 50 and below.
    pub new_form: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { new_form: false }
    }
}

impl Options {
    /// The form for a camera: the newer form of the tone table belongs to SD15 and DP1x.
    /// Measured against the exports: SD15 newer form, DP1/DP1s/DP2/DP2x,
    /// SD10 and SD14 older form.
    pub fn for_camera(props: &x3f::PropList) -> Self {
        let model = props.get("CAMMODEL").unwrap_or("").trim().to_ascii_uppercase();
        let model = model.strip_prefix("SIGMA").unwrap_or(&model).trim().to_string();
        Options { new_form: matches!(model.as_str(), "SD15" | "DP1X") }
    }
}

/// Form of the steps after the tone table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// saturation matrix (12 bit), gamma table with shoulder, colour management with the sampled output curve
    Standard,
    /// "Foveon 2003": saturation and the change of the colour space as one linear matrix (13 bit), a soft toe, the
    /// output curve with a flat shoulder from a table ([`finish_2003`])
    Foveon2003,
}

impl Form {
    pub fn of(variant: RenderVariant) -> Self {
        match variant {
            RenderVariant::Standard => Form::Standard,
            RenderVariant::Foveon2003 => Form::Foveon2003,
        }
    }
}

/// The finished output step for one image.
pub struct Output {
    tone: [Vec<u16>; 3],
    /// [`Form::Standard`]: saturation matrix in 12-bit fixed point; [`Form::Foveon2003`]: the whole linear matrix in 13 bit
    matrix: [i32; 9],
    form: Form,
    /// [`Form::Foveon2003`] at an intensity above 0: chroma gains of the colour separation, applied to the linear output
    /// values after the matrix ([`finish_2003`])
    separation: Option<[f32; 3]>,
    /// the output values are linear Adobe RGB (else sRGB): picks the colour space of the separation
    adobe: bool,
    gamma: &'static [u16],
    space: &'static ColorSpace,
    /// colour adjustment after the normalisation to the image mean (as used in the tone table)
    pub amplification: [f64; 3],
    /// contrast compensation of the colour mode
    pub contrast_mode: f64,
}

/// The part of the output step that does not depend on the sliders: made once per image and colour
/// mode (image mean of the codes, contrast compensation of the mode, form of the tone table, ISO);
/// [`OutputBasis::output`] builds the output for a slider state and keeps the last one.
pub struct OutputBasis {
    mean: [f64; 3],
    contrast_mode: f64,
    low_iso: bool,
    new_form: bool,
    /// did the chain take the camera's stored neutral point instead of an estimate from the image? Then it is already
    /// warmer and the look adds no warmth ([`super::variant::warmth`])
    neutral_swapped: bool,
    most_recent: std::sync::Mutex<Option<(Slider, bool, RenderVariant, u32, std::sync::Arc<Output>)>>,
}

impl std::fmt::Debug for OutputBasis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AusgabeBasis").field("mittel", &self.mean).field("kontrast_modus", &self.contrast_mode).field("niedrig_iso", &self.low_iso).field("neue_form", &self.new_form).finish()
    }
}

impl OutputBasis {
    /// `codes`: the linear working codes of the chain (whole image); their mean over the active
    /// area normalises the colour adjustment. `mode`: colour mode (contrast compensation; the
    /// mode "Neutral" always uses the older form of the tone table).
    pub fn new(camf: &x3f::Camf, props: &x3f::PropList, mode: &str, codes: &crate::classic_new::Codes, opt: Options) -> Self {
        let d = Data { camf };
        let iso = props.get("ISO").and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(100.0);
        OutputBasis {
            mean: image_mean(&d, codes),
            contrast_mode: contrast_compensation(&d, mode),
            low_iso: iso <= 50.0,
            new_form: opt.new_form && !mode.trim().eq_ignore_ascii_case("Neutral"),
            neutral_swapped: codes.neutral_swapped,
            most_recent: std::sync::Mutex::new(None),
        }
    }

    /// The output for a slider state (`adobe`: Adobe RGB instead of sRGB) in the form of the variant of the
    /// development; the last one is cached.
    ///
    /// `amount` (0 … 1) is the intensity of the look "Foveon 2003": it scales the warmth and the colour separation that
    /// the variant adds in the output step (0 = the variant's chain without them); other variants ignore it.
    pub fn output(&self, slider: &Slider, adobe: bool, variant: RenderVariant, amount: f32) -> std::sync::Arc<Output> {
        let amount = if variant == RenderVariant::Foveon2003 { amount.clamp(0.0, 1.0) } else { 0.0 };
        if let Ok(z) = self.most_recent.lock() {
            if let Some((r, a, v, t, outp)) = z.as_ref() {
                if r == slider && *a == adobe && *v == variant && *t == amount.to_bits() {
                    return outp.clone();
                }
            }
        }
        let outp = std::sync::Arc::new(self.build(slider, adobe, variant, amount));
        if let Ok(mut z) = self.most_recent.lock() {
            *z = Some((*slider, adobe, variant, amount.to_bits(), outp.clone()));
        }
        outp
    }

    fn build(&self, slider: &Slider, adobe: bool, variant: RenderVariant, amount: f32) -> Output {
        let mut g = slider.color_balance;
        if g != [1.0; 3] {
            g = gray_balance(g, self.mean);
        }
        let mut tone = tone_curve_for(&Tone { exposure: slider.exposure, shadows: slider.shadows, contrast: slider.contrast + self.contrast_mode, highlights: slider.highlights, color: g }, self.low_iso, self.new_form, variant);
        if let Some(l) = crate::tone_levels::Levels::of(slider.whites, slider.blacks) {
            // the tables hold linear output with 4096 = display white, at most 0x4000
            for t in &mut tone {
                l.apply(t, 4096.0, 0x4000);
            }
        }
        let space = if adobe { adobe_rgb() } else { srgb() };
        let form = Form::of(variant);
        // the look's warmth rides in the output matrix, as gains on the linear output values (exactly one step, the same
        // on the processor and the card); the colour separation follows the matrix in `finish_2003`
        let warm = if super::variant::warmth(variant, self.neutral_swapped) { crate::foveon_2003::classic_warm_gains(adobe, amount) } else { [1.0; 3] };
        let matrix = match form {
            Form::Standard => saturation_matrix(slider.saturation),
            Form::Foveon2003 => matrix_2003(slider.saturation, space, warm),
        };
        let separation = (form == Form::Foveon2003 && amount > 0.0).then(|| crate::foveon_2003::classic_separation(amount));
        Output { tone, matrix, form, separation, adobe, gamma: gamma_table(), space, amplification: g, contrast_mode: self.contrast_mode }
    }
}

impl Output {
    /// `codes`: the linear working codes of the chain (whole image); their mean over the active
    /// area normalises the colour adjustment. `mode`: colour mode (contrast compensation),
    /// `adobe`: output in Adobe RGB instead of sRGB.
    pub fn new(camf: &x3f::Camf, props: &x3f::PropList, wb: &str, mode: &str, adobe: bool, slider: &Slider, codes: &crate::classic_new::Codes) -> Result<Self, String> {
        Self::with_options(camf, props, wb, mode, adobe, slider, codes, Options::for_camera(props))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_options(camf: &x3f::Camf, props: &x3f::PropList, _wb: &str, mode: &str, adobe: bool, slider: &Slider, codes: &crate::classic_new::Codes, opt: Options) -> Result<Self, String> {
        Ok(OutputBasis::new(camf, props, mode, codes, opt).build(slider, adobe, RenderVariant::Standard, 0.0))
    }

    /// [`Self::with_options`] in the form of a variant of the development, at the intensity `amount` of its look.
    #[allow(clippy::too_many_arguments)]
    pub fn with_variant(camf: &x3f::Camf, props: &x3f::PropList, mode: &str, adobe: bool, slider: &Slider, codes: &crate::classic_new::Codes, opt: Options, variant: RenderVariant, amount: f32) -> Self {
        OutputBasis::new(camf, props, mode, codes, opt).build(slider, adobe, variant, amount.clamp(0.0, 1.0))
    }

    /// One pixel with another sharpness than the chain ran with. `lin` are the chain's linear codes
    /// as fractional values that also carry the exact index into the inverse table
    /// ([`code_with_position`]); `hp` is the high-pass the detail step added with amount 1.0 (see
    /// [`super::detail::with_high_pass`]), `magnitude` the amount of the slider
    /// ([`super::detail::magnitude`]). The difference of the amounts is added to that index and the
    /// codes go back to linear, as the detail step would have computed them.
    #[inline]
    pub fn pixel_with_sharpness(&self, lin: [f32; 3], hp: i16, magnitude: i32) -> [u16; 3] {
        let h = i32::from(hp);
        let d = (h.wrapping_mul(magnitude) >> 14) - h;
        let rounded = lin.map(|v| v.round() as i32);
        if d == 0 {
            return self.pixel(rounded);
        }
        let ex = detail::exponent();
        let new = std::array::from_fn(|c| i32::from(ex[((index_from_position(lin[c]) + d) as u32 & 0xffff) as usize]));
        self.pixel(new)
    }

    /// One pixel: linear codes of the chain → 16-bit output.
    #[inline]
    pub fn pixel(&self, lin: [i32; 3]) -> [u16; 3] {
        let wz = detail::root();
        let t: [i32; 3] = std::array::from_fn(|c| {
            let l = lin[c].min(0x7fff);
            let w = wz[(l as u32 & 0xffff) as usize];
            i32::from(self.tone[c][w as u16 as usize])
        });
        if self.form == Form::Foveon2003 {
            return finish_2003(t, &self.matrix, self.separation.as_ref(), self.adobe);
        }
        let m = &self.matrix;
        let row = |r: usize| m[r * 3 + 2].wrapping_mul(t[2]).wrapping_add(m[r * 3 + 1].wrapping_mul(t[1])).wrapping_add(m[r * 3].wrapping_mul(t[0])).wrapping_add(0x800) >> 12;
        let e = [0, 1, 2].map(|r| self.gamma[(row(r) as u32 & 0xffff) as usize]);
        self.space.convert(e)
    }
}

/// The tables of the output step as the graphics card takes them (`sigma_out_gpu.wgsl`, Classic part).
pub(crate) mod gpu {
    use super::*;

    /// Offsets of the constant tables in [`constant_tables`] (one `u32` per entry; signed values sign-extended,
    /// floats as bit patterns).
    pub const ROOT: usize = 0;
    pub const EXPONENT: usize = ROOT + 65536;
    pub const RUNS: usize = EXPONENT + 65536;
    pub const RUN_ENTRIES: usize = (0x7fff + RUN_OFFSET + 1) as usize;
    pub const GAMMA: usize = RUNS + RUN_ENTRIES;
    pub const INPUT: usize = GAMMA + 65536;
    pub const CURVE: usize = INPUT + 65536;
    pub const CURVE_ENTRIES: usize = 1024;
    pub const BUCKETS: usize = CURVE + CURVE_ENTRIES;
    /// The output curve of [`Form::Foveon2003`] ([`enc_2003`])
    pub const ENC_2003: usize = BUCKETS + SEGMENT_BUCKETS;
    pub const LEN: usize = ENC_2003 + ENC_2003_ENTRIES;

    /// The slider-independent tables: cube root, its inverse, the runs of the inverse ([`code_with_position`]), the
    /// gamma table, the ROMM decoding and the sampled sRGB curve with its segment starts.
    pub fn constant_tables() -> Vec<u32> {
        let mut t = Vec::with_capacity(LEN);
        t.extend(detail::root().iter().map(|&v| i32::from(v) as u32));
        t.extend(detail::exponent().iter().map(|&v| i32::from(v) as u32));
        t.extend(runs().iter().map(|&(start, n)| u32::from(start) | (u32::from(n) << 16)));
        t.extend(gamma_table().iter().map(|&v| u32::from(v)));
        let s = srgb();
        t.extend(s.inp.iter().map(|v| v.to_bits()));
        let OutputCurve::Table(curve, start) = &s.outp else { unreachable!("sRGB has a sampled curve") };
        debug_assert_eq!(curve.len(), CURVE_ENTRIES);
        t.extend(curve.iter().map(|&v| (v as f32).to_bits()));
        t.extend(start.0.iter().map(|&v| u32::from(v)));
        t.extend(enc_2003().iter().map(|&v| u32::from(v)));
        debug_assert_eq!(t.len(), LEN);
        t
    }

    /// What one slider state adds: the three tone tables, the saturation matrix, the colour management matrix and,
    /// for Adobe RGB, the gamma of the output curve (`None` = the sampled sRGB curve).
    pub struct Slice<'a> {
        pub tone: [&'a [u16]; 3],
        pub matrix: [i32; 9],
        pub space: [f32; 9],
        pub gamma: Option<f32>,
        /// [`Form::Foveon2003`]: `matrix` is the whole 13-bit matrix, the rest is [`finish_2003`]
        pub form_2003: bool,
        /// [`Form::Foveon2003`]: chroma gains of the colour separation (`None` = off); the space follows `gamma`
        pub separation: Option<[f32; 3]>,
    }

    pub fn slice(o: &Output) -> Slice<'_> {
        Slice {
            tone: [&o.tone[0], &o.tone[1], &o.tone[2]],
            matrix: o.matrix,
            space: o.space.m.map(|v| v as f32),
            gamma: match o.space.outp {
                OutputCurve::Gamma(g) => Some(g as f32),
                OutputCurve::Table(..) => None,
            },
            form_2003: o.form == Form::Foveon2003,
            separation: o.separation,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// exact index behind a linear code

/// Runs of equal values of the inverse table over the indices 0 … 0x7fff: for each linear code
/// (offset by [`RUN_OFFSET`]) the first index and the number of indices giving it.
const RUN_OFFSET: i32 = 128;
/// Longer runs (only the clipped top code) carry no position: single precision would not resolve it.
const MAX_RUN: u16 = 64;

fn runs() -> &'static [(u16, u16)] {
    static T: OnceLock<Vec<(u16, u16)>> = OnceLock::new();
    T.get_or_init(|| {
        let ex = detail::exponent();
        let mut t = vec![(0u16, 0u16); (0x7fff + RUN_OFFSET + 1) as usize];
        for i in 0..0x8000usize {
            let v = (i32::from(ex[i]) + RUN_OFFSET) as usize;
            if t[v].1 == 0 {
                t[v] = (i as u16, 1);
            } else if t[v].0 as usize + t[v].1 as usize == i {
                t[v].1 += 1;
            }
        }
        t
    })
}

/// The linear code of an index of the inverse table as a fractional value that also tells which
/// of the indices giving that code it was: code + (position + ½)/count − ½. Rounded it is the
/// code itself; [`index_from_position`] gets the index back (negative indices: the plain code).
pub fn code_with_position(index: i16) -> f32 {
    let ex = detail::exponent();
    let code = i32::from(ex[index as u16 as usize]);
    if index < 0 {
        return code as f32;
    }
    let (start, n) = runs()[(code + RUN_OFFSET) as usize];
    let pos = i32::from(index) - i32::from(start);
    if n <= 1 || n > MAX_RUN || pos < 0 || pos >= i32::from(n) {
        return code as f32;
    }
    code as f32 + ((pos as f32 + 0.5) / f32::from(n) - 0.5)
}

/// Inverse of [`code_with_position`]: the index of the inverse table for a (fractional) linear code;
/// without position information the cube-root code of the rounded code.
pub fn index_from_position(lin: f32) -> i32 {
    let code = (lin.round() as i32).min(0x7fff);
    if (-RUN_OFFSET..=0x7fff).contains(&code) {
        let (start, n) = runs()[(code + RUN_OFFSET) as usize];
        if n > 1 && n <= MAX_RUN {
            let pos = (((lin - code as f32) + 0.5) * f32::from(n)).floor().clamp(0.0, f32::from(n) - 1.0) as i32;
            return i32::from(start) + pos;
        }
        if n == 1 {
            return i32::from(start);
        }
    }
    i32::from(detail::root()[(code as u32 & 0xffff) as usize])
}

// ---------------------------------------------------------------------------------------------
// colour mode, image mean and colour adjustment

/// Contrast compensation of the colour mode: a list in the camera data names, for each mode, the
/// entry holding the value (0 when missing).
pub fn contrast_compensation(d: &Data, mode: &str) -> f64 {
    let Ok(list) = d.camf.properties("ColorModeContrastCompensations") else { return 0.0 };
    match list.iter().find(|(k, _)| k.trim().eq_ignore_ascii_case(mode.trim())) {
        Some((_, name)) => f64::from(d.number(name.trim())),
        None => 0.0,
    }
}

/// Mean of the three layers over the active area of the camera data (its coordinates taken as
/// they are, without the offset of the kept area; clipped to the image).
pub fn image_mean(d: &Data, codes: &crate::classic_new::Codes) -> [f64; 3] {
    let r = d.values("ActiveImageArea").filter(|v| v.len() >= 4).map(|v| [v[0] as usize, v[1] as usize, v[2] as usize + 1, v[3] as usize + 1]).unwrap_or([0, 0, codes.width, codes.height]);
    let (x0, y0, x1, y1) = (r[0].min(codes.width), r[1].min(codes.height), r[2].min(codes.width), r[3].min(codes.height));
    let mut s = [0.0f64; 3];
    let mut n = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = (y * codes.width + x) * 3;
            for c in 0..3 {
                s[c] += f64::from(codes.data[p + c] as i16);
            }
            n += 1;
        }
    }
    if n == 0 {
        return [1.0; 3];
    }
    s.map(|v| v / n as f64)
}

/// Scales the colour adjustment so that the weighted mean (0.3/0.55/0.15) of the image mean stays
/// the same (single precision for the ratio).
pub fn gray_balance(g: [f64; 3], m: [f64; 3]) -> [f64; 3] {
    if m.iter().any(|v| !(*v > 0.0)) {
        return g;
    }
    let top = (0.3 * m[0] + 0.55 * m[1] + 0.15 * m[2]) as f32;
    let bottom = (0.3 * g[0] * m[0] + 0.55 * g[1] * m[1] + 0.15 * g[2] * m[2]) as f32;
    let f = f64::from(top / bottom);
    g.map(|v| f * v)
}

// ---------------------------------------------------------------------------------------------
// tone table

/// Inputs of the tone table (slider units; `color` = gains R/G/B).
#[derive(Clone, Copy, Debug)]
pub struct Tone {
    pub exposure: f64,
    pub shadows: f64,
    pub contrast: f64,
    pub highlights: f64,
    pub color: [f64; 3],
}

const ENC_SLOPE: f64 = 12.923054468333259;
const ENC_THRESHOLD: f64 = 0.00304;
const ENC_A: f64 = 0.9478668315473864;
const ENC_B: f64 = 0.05213316845261357;
const ENC_EXP: f64 = 0.4166666666666667;

/// Display decoding of the toe (sRGB-type curve), negative input clipped to 0.
fn decode(v: f64) -> f64 {
    let v = if 0.0 <= v { v } else { 0.0 };
    let d = v / ENC_SLOPE;
    if ENC_THRESHOLD < d { (v * ENC_A + ENC_B).powf(2.4) } else { d }
}

fn encode(v: f64) -> f64 {
    if v <= ENC_THRESHOLD { ENC_SLOPE * v } else { (v.powf(ENC_EXP) + -ENC_B) / ENC_A }
}

/// Tone table per layer: index = cube-root code (as 16-bit value), value = linear output
/// (4096 = 1.0, at most 0x4000); zero for negative cube-root codes. `low_iso`: ISO 50 or
/// less (older form: highlight +0.8), `new_form` see [`Options`].
pub fn tone_curve(t: &Tone, low_iso: bool, new_form: bool) -> [Vec<u16>; 3] {
    tone_curve_for(t, low_iso, new_form, RenderVariant::Standard)
}

/// [`tone_curve`] for a variant of the development: "Foveon 2003" has a lower shoulder (`0.36 h + 0.65` times the
/// fifth root of the value, instead of `0.44 h + 0.66` times its 4.5th root). The camera model additions (`low_iso`,
/// `new_form`: SD15 and DP1x are +0.6 EV brighter) stay, so the look is no darker than the standard in the mid tones.
pub fn tone_curve_for(t: &Tone, low_iso: bool, new_form: bool, variant: RenderVariant) -> [Vec<u16>; 3] {
    let expo = detail::exponent();
    let (mut exp_ev, mut con, mut hl) = (t.exposure, t.contrast, t.highlights);
    let sch;
    if new_form {
        exp_ev += 0.6;
        con += 0.4;
        sch = t.shadows + -0.2;
        hl += 0.2;
    } else {
        if low_iso {
            hl += 0.8;
        }
        sch = t.shadows;
    }
    let con = (con + 2.0) * 0.25 * 1.29125 + 0.64375;
    let hl = (hl + 2.0) * 0.25;
    let [r, g, b] = t.color;
    let norm = (1.0 / ((1.0 / b) * 0.2 + (1.0 / g) * 0.5 + (1.0 / r) * 0.3) + b * 0.2 + g * 0.5 + r * 0.3) * 0.5;
    let (rn, gn) = (r / norm, g / norm);
    let e = exp_ev.exp2();
    let bn = (b / norm) * e;
    let black = {
        let s = (2.0 - sch) * 0.25;
        (s + s + -1.0) * 0.025
    };
    let gain = 0.18f64.powf(1.0 - con);
    let k = ENC_EXP * con;
    let n = 1.07f64.powf((1.5 * hl + 1.0).powf(4.0));
    let (s_par, shoulder_exp) = match variant {
        RenderVariant::Standard => (0.44 * hl + 0.66, 0.22),
        RenderVariant::Foveon2003 => (0.36 * hl + 0.65, 0.20),
    };
    let inv_n = 1.0 / n;
    // power section with shoulder; `assoc` selects one of two multiplication orders (bit-exact results)
    let power = |z: f64, assoc: bool| -> f64 {
        let y = z.powf(con) * gain;
        let m = if y <= 0.01 { 0.01 } else { y };
        let mm = m.powf(shoulder_exp);
        let a = (mm * s_par).powf(n);
        let bb = y.powf(n);
        let r = (1.0 / (bb + a)).powf(inv_n);
        if assoc { r * y * (mm * s_par) } else { r * y * mm * s_par }
    };
    // threshold and slope of the straight toe
    let (threshold, t0, slope) = if 1.0 <= k {
        (0.0, 0.0, 0.0)
    } else {
        let d = 1.0 - k;
        let t0 = 0.06 * d;
        let u = ENC_B + t0;
        let p = 0.18f64.powf((-1.0 + con) * ENC_EXP);
        let threshold = ((p * u) / (d * 1.0521331684526136)).powf(1.0 / k);
        let v = if 0.0 <= threshold { power(threshold, true) } else { decode(threshold * 0.0 + 0.0) };
        (threshold, t0, (encode(v) - t0) / threshold)
    };
    let value = |z: f64| -> f64 { if threshold <= z { power(z, false) } else { decode(z * slope + t0) } };
    let mut curve = [vec![0u16; 65536], vec![0u16; 65536], vec![0u16; 65536]];
    let mut before = [0.0f64; 3];
    let mut from_idx = 0usize;
    let mut last = [0u16; 3];
    let mut i = 0usize;
    while i < 0x2000 {
        let x = f64::from(expo[i]) * 0.000244140625 - black;
        let z = [e * rn * x + -0.005, e * gn * x + -0.005, x * bn + -0.005];
        let now = z.map(value);
        if from_idx < i {
            let nn = (i - (from_idx - 1)) as f64;
            for (a, idx) in (from_idx..i).enumerate() {
                let tt = (a + 1) as f64 / nn;
                let w = 1.0 - tt;
                for c in 0..3 {
                    let v = ((before[c] * w + now[c] * tt) * 4096.0 + 0.5) as i32;
                    curve[c][idx] = (if 0x3fff < v { 0x4000 } else { v }) as u16;
                }
            }
        }
        for c in 0..3 {
            let v = (now[c] * 4096.0 + 0.5) as i32;
            last[c] = (if 0x4000 < v { 0x4000 } else { v }) as u16;
            curve[c][i] = last[c];
        }
        before = now;
        from_idx = i | 1;
        i += 0x20;
    }
    for c in 0..3 {
        for v in &mut curve[c][0x1fe1..0x8000] {
            *v = last[c];
        }
    }
    curve
}

// ---------------------------------------------------------------------------------------------
// saturation, gamma table, colour management

/// Saturation matrix in 12-bit fixed point (rounded by adding 0.5 and truncating).
pub fn saturation_matrix(s: f64) -> [i32; 9] {
    let a = s / -6.0;
    let d = 1.0 - (a + a);
    let m = [d, a, a, a, d, a, a, a, d];
    m.map(|v| (v * 4096.0 + 0.5) as i32)
}

/// The linear matrix of [`Form::Foveon2003`]: saturation (as [`saturation_matrix`], unrounded) and then the change
/// from the working space to the output space, 13-bit fixed point.
///
/// `warm`: gains per output channel (the look's warmth; all ones for none), applied to the rows of the result.
fn matrix_2003(saturation: f64, space: &ColorSpace, warm: [f64; 3]) -> [i32; 9] {
    let a = saturation / -6.0;
    let d = 1.0 - (a + a);
    let sat = [d, a, a, a, d, a, a, a, d];
    let mut m = super::calibration::mm(&space.m, &sat);
    if warm != [1.0; 3] {
        for (i, v) in m.iter_mut().enumerate() {
            *v *= warm[i / 3];
        }
    }
    m.map(|v| (v * 8192.0).round() as i32)
}

/// Entries of the output curve table of [`Form::Foveon2003`]: linear values 0 … 8 (4096 = 1.0).
pub(crate) const ENC_2003_ENTRIES: usize = 0x8000;

/// Output curve of [`Form::Foveon2003`]: linear output value (4096 = 1.0, index limited to 0 … 0x7fff) → 16-bit code.
/// The sRGB curve (toe slope 12.923 up to 0.00304, then the 2.4 power) with a flat shoulder from 0.8 of the encoded
/// range on (`e · 1.005 / (e³² + 1.005³²)^(1/32)`, white 1.0 → 0.981).
pub(crate) fn enc_2003() -> &'static [u16] {
    static T: OnceLock<Vec<u16>> = OnceLock::new();
    T.get_or_init(|| {
        const SHOULDER: f64 = 1.005;
        (0..ENC_2003_ENTRIES)
            .map(|i| {
                let x = i as f64 / 4096.0;
                let mut e = if x <= ENC_THRESHOLD { ENC_SLOPE * x } else { (x.powf(ENC_EXP) - ENC_B) / ENC_A };
                if e > 0.8 {
                    e = e * SHOULDER * (1.0 / (e.powi(32) + SHOULDER.powi(32))).powf(1.0 / 32.0);
                }
                (e.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
            })
            .collect()
    })
}

/// Steps after the tone table in [`Form::Foveon2003`]: the linear matrix (13 bit), the soft toe (channels well below
/// the pixel's largest are bent on a parabola towards a small negative floor; continuous in value and slope), and the
/// output curve table. With `separation` (chroma gains of the look "Foveon 2003", `adobe` = the values are linear Adobe
/// RGB) the colour separation acts on the matrix result before the toe.
#[inline]
pub fn finish_2003(t: [i32; 3], m: &[i32; 9], separation: Option<&[f32; 3]>, adobe: bool) -> [u16; 3] {
    let row = |r: usize| m[r * 3 + 2].wrapping_mul(t[2]).wrapping_add(m[r * 3 + 1].wrapping_mul(t[1])).wrapping_add(m[r * 3].wrapping_mul(t[0])).wrapping_add(0x1000) >> 13;
    let mut v = [row(0), row(1), row(2)];
    if let Some(g) = separation {
        v = crate::foveon_2003::classic_separate_pixel(v, g, adobe);
    }
    let top = v[0].max(v[1]).max(v[2]);
    let enc = enc_2003();
    v.map(|c| enc[soft_toe(c, top).clamp(0, ENC_2003_ENTRIES as i32 - 1) as usize])
}

/// The soft toe of one channel `c` of a pixel whose largest channel is `top` (4096 = 1.0): values below `limit` follow
/// a parabola that meets the straight line `c` at `limit` in value and slope and ends in a small negative floor.
#[inline]
fn soft_toe(c: i32, top: i32) -> i32 {
    let width = (512 - (top >> 1)).max(32);
    let limit = 512 - width;
    if c >= limit {
        return c;
    }
    let q = c + 512 + width;
    if q < 0 { -width } else { ((q * q) >> 11) - width }
}

/// Encoding of the gamma table for a linear value (1.0 = white), shoulder included.
fn gamma_value(x: f64) -> f64 {
    const SLOPE: f64 = 9.0;
    const OFFSET: f64 = 0.013674885973673709;
    const THRESHOLD: f64 = 0.0018992897185657936;
    const EXPONENT: f64 = 0.5555555555555556;
    let y = if x <= THRESHOLD { x * SLOPE + OFFSET } else { (x.powf(EXPONENT) - 0.0) / (1.0 - 0.0) };
    if 0.4 < y {
        let t = y * 1.5;
        (1.0 / (y.powf(4.0) + 5.0625)).powf(0.25) * t
    } else {
        y
    }
}

#[inline]
fn round_out(v: f64) -> i32 {
    (v + if 0.0 <= v { 0.5 } else { -0.5 }) as i32
}

/// Gamma table (65536 entries, index = linear value as 16-bit code with 4096 = 1.0, value =
/// encoded 16-bit): sampled at indices 0, 8, 17, 27, … (the step grows by one) and interpolated
/// linearly until the maximum is reached, then constant; codes 0x8000 … 0xffff are negative
/// values (straight line of the toe, zero once it reaches zero).
pub fn gamma_table() -> &'static [u16] {
    static T: OnceLock<Vec<u16>> = OnceLock::new();
    T.get_or_init(|| {
        const MAX: f64 = 65535.0;
        let limit = (0.5 + MAX) as i32;
        let mut t = vec![0u16; 65536];
        let mut next: i64 = 0;
        let mut most_recent = 0i32;
        let mut position: i64 = 0;
        let mut step: i64 = 8;
        let mut before = 0.0f64;
        loop {
            let y = gamma_value(position as f64 * 0.000244140625);
            if next <= position {
                let basis = next - 1;
                let mut k = 1u32;
                let mut j = next;
                loop {
                    let tt = f64::from(k) / (position - basis) as f64;
                    most_recent = round_out(((1.0 - tt) * before + y * tt) * MAX);
                    if limit <= most_recent {
                        next = j;
                        break;
                    }
                    t[(j & 0xffff) as usize] = most_recent as u16;
                    next = j + 1;
                    k += 1;
                    let further = j < position;
                    j = next;
                    if !further {
                        break;
                    }
                }
            }
            position += step;
            step += 1;
            before = y;
            if limit <= most_recent {
                break;
            }
        }
        for j in next..0x8000 {
            t[j as usize] = limit as u16;
        }
        for j in (0x8001..=0xffffusize).rev() {
            let y = gamma_value((j as f64 - 65536.0) * 0.000244140625);
            if y <= 0.0 {
                break;
            }
            t[j] = round_out(y * MAX) as u16;
        }
        t
    })
}

/// Colour management from 16-bit ROMM RGB (gamma 1.8 as in its profile) to an output space with
/// matrix and tone curves (relative colorimetric, D50 colorants of the profiles).
pub struct ColorSpace {
    /// ROMM code → linear
    inp: Vec<f32>,
    /// output = matrix · ROMM (linear)
    m: [f64; 9],
    /// output encoding: linear (0…1) → 16-bit
    outp: OutputCurve,
}

enum OutputCurve {
    /// sampled curve (code k/(n−1) → linear value · 65535, non-decreasing), inverted piecewise linearly
    Table(Vec<f64>, SegmentStart),
    Gamma(f64),
}

/// Buckets of [`SegmentStart`] over the linear range 0 … 65535.
const SEGMENT_BUCKETS: usize = 4096;

/// Where the segment search of a sampled curve starts, per bucket of the linear value: the segment of the bucket's
/// lowest value. From there a few steps up (rarely down, rounding at a bucket edge) find exactly the segment the
/// binary search over the whole curve finds, with one or two comparisons instead of ten.
struct SegmentStart(Vec<u16>);

impl SegmentStart {
    fn new(t: &[f64]) -> Self {
        let scale = SEGMENT_BUCKETS as f64 / 65535.0;
        Self((0..SEGMENT_BUCKETS).map(|b| segment_end(t, b as f64 / scale, 1) as u16).collect())
    }
}

/// End index `hi` of the curve segment for the linear value `v` (times 65535): the first sample at or above `v`
/// among `t[1 .. n-1]` (at least 1, at most n − 1), searched upwards from `from` and corrected downwards. Equals the
/// binary search `lo = 0, hi = n − 1; while hi − lo > 1 { mid; if t[mid] < v { lo = mid } else { hi = mid } }` on a
/// non-decreasing curve.
#[inline]
fn segment_end(t: &[f64], v: f64, from: usize) -> usize {
    let last = t.len() - 1;
    let mut hi = from.clamp(1, last);
    while hi > 1 && !(t[hi - 1] < v) {
        hi -= 1;
    }
    while hi < last && t[hi] < v {
        hi += 1;
    }
    hi
}

impl ColorSpace {
    fn new(gamma_in: f64, in_xyz: [[i32; 3]; 3], from_xyz: [[i32; 3]; 3], outp: OutputCurve) -> Self {
        let columns = |p: [[i32; 3]; 3]| -> [f64; 9] { std::array::from_fn(|i| f64::from(p[i % 3][i / 3]) / 65536.0) };
        let a = columns(in_xyz);
        let b = super::calibration::inv(&columns(from_xyz));
        let m = super::calibration::mm(&b, &a);
        let inp = (0..65536).map(|i| (f64::from(i) / 65535.0).powf(gamma_in) as f32).collect();
        ColorSpace { inp, m, outp }
    }

    fn encode_px(&self, y: f64) -> u16 {
        let y = y.clamp(0.0, 1.0);
        let x = match &self.outp {
            OutputCurve::Gamma(g) => y.powf(1.0 / g),
            OutputCurve::Table(t, start) => {
                let v = y * 65535.0;
                let n = t.len();
                // first segment whose end is at least v
                let bucket = ((y * SEGMENT_BUCKETS as f64) as usize).min(SEGMENT_BUCKETS - 1);
                let hi = segment_end(t, v, usize::from(start.0[bucket]));
                let lo = hi - 1;
                let (a, b) = (t[lo], t[hi]);
                let f = if b > a { (v - a) / (b - a) } else { 0.0 };
                (lo as f64 + f) / (n - 1) as f64
            }
        };
        (x * 65535.0 + 0.5).min(65535.0) as u16
    }

    #[inline]
    pub fn convert(&self, e: [u16; 3]) -> [u16; 3] {
        let l = e.map(|v| f64::from(self.inp[v as usize]));
        let m = &self.m;
        std::array::from_fn(|r| self.encode_px(m[r * 3] * l[0] + m[r * 3 + 1] * l[1] + m[r * 3 + 2] * l[2]))
    }
}

/// ROMM RGB colorants (D50, s15.16) and the gamma of its profile.
const ROMM_XYZ: [[i32; 3]; 3] = [[52276, 18877, 0], [8860, 46654, 0], [2054, 6, 54061]];
const ROMM_GAMMA: f64 = 461.0 / 256.0;

fn srgb() -> &'static ColorSpace {
    static F: OnceLock<ColorSpace> = OnceLock::new();
    F.get_or_init(|| {
        // sRGB colorants adapted to D50 (s15.16), standard curve sampled at 1024 points
        let xyz = [[28578, 14581, 912], [25241, 46981, 6362], [9376, 3972, 46799]];
        let curve: Vec<f64> = (0..1024)
            .map(|k| {
                let x = f64::from(k) / 1023.0;
                let y = if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
                (y * 65535.0).round()
            })
            .collect();
        let start = SegmentStart::new(&curve);
        ColorSpace::new(ROMM_GAMMA, ROMM_XYZ, xyz, OutputCurve::Table(curve, start))
    })
}

fn adobe_rgb() -> &'static ColorSpace {
    static F: OnceLock<ColorSpace> = OnceLock::new();
    F.get_or_init(|| {
        let xyz = [[39960, 20389, 1276], [13453, 41004, 3989], [9777, 4143, 48796]];
        ColorSpace::new(ROMM_GAMMA, ROMM_XYZ, xyz, OutputCurve::Gamma(563.0 / 256.0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_start_equals_the_binary_search() {
        let OutputCurve::Table(t, start) = &srgb().outp else { panic!("sRGB has a sampled curve") };
        let binary = |v: f64| {
            let (mut lo, mut hi) = (0usize, t.len() - 1);
            while hi - lo > 1 {
                let mid = (lo + hi) / 2;
                if t[mid] < v { lo = mid } else { hi = mid }
            }
            hi
        };
        let mut y = 0.0f64;
        while y <= 1.0 {
            let bucket = ((y * SEGMENT_BUCKETS as f64) as usize).min(SEGMENT_BUCKETS - 1);
            let v = y * 65535.0;
            assert_eq!(segment_end(t, v, usize::from(start.0[bucket])), binary(v), "y {y}");
            y += 0.000_013_7;
        }
        // exact sample values and bucket edges
        for &v in t.iter() {
            let y = v / 65535.0;
            let bucket = ((y * SEGMENT_BUCKETS as f64) as usize).min(SEGMENT_BUCKETS - 1);
            assert_eq!(segment_end(t, v, usize::from(start.0[bucket])), binary(v));
        }
    }

    fn neutral() -> Tone {
        Tone { exposure: 0.0, shadows: 0.0, contrast: 0.0, highlights: 0.0, color: [1.0; 3] }
    }

    /// The neutral tone table is the same for all layers, starts near zero, rises monotonically
    /// and maps the linear code of white below 1.0 (the shoulder keeps headroom: about 0.83).
    #[test]
    fn tone_table_neutral() {
        let k = tone_curve(&neutral(), false, false);
        assert_eq!(k[0], k[1]);
        assert_eq!(k[1], k[2]);
        for i in 1..0x8000 {
            assert!(k[0][i] >= k[0][i - 1], "not monotone at {i:#x}: {} < {}", k[0][i], k[0][i - 1]);
        }
        assert!(k[0][0x8000..].iter().all(|v| *v == 0));
        // linear 1.0 (code 4096) → cube-root code
        let w = detail::root()[4096] as usize;
        let white = f64::from(k[0][w]) / 4096.0;
        assert!((0.75..1.0).contains(&white), "white → {white}");
        // 18 % grey stays a mid tone
        let g = detail::root()[(0.18 * 4096.0) as usize] as usize;
        let gray = f64::from(k[0][g]) / 4096.0;
        assert!((0.1..0.3).contains(&gray), "grey → {gray}");
        // black: only the small lift of the straight toe
        assert!(k[0][0] < 400, "black → {}", k[0][0]);
    }

    /// Whole chain plus output step on one file against Sigma's export (skipped when the files are
    /// missing): mean colour difference in sRGB-encoded 8-bit units must stay small. Folder with `x3f/` and
    /// `spp-tiff/`: `GRAINEO_TEST_CLASSIC_REF_DIR` (the files are not part of the repository).
    #[test]
    fn file_matches_reference_export() {
        let Some(basis) = std::env::var_os("GRAINEO_TEST_CLASSIC_REF_DIR").map(std::path::PathBuf::from) else {
            eprintln!("GRAINEO_TEST_CLASSIC_REF_DIR not set, skipped");
            return;
        };
        let raw = basis.join("x3f/pb_sigma_dp1s_01.x3f");
        let tif = basis.join("spp-tiff/pb_sigma_dp1s_01.tif");
        if !raw.exists() || !tif.exists() {
            eprintln!("test files missing, skipped");
            return;
        }
        let x = x3f::X3fFile::open(&raw).unwrap();
        let (camf, props) = (x.camf().unwrap(), x.properties().unwrap());
        let wb = props.get("WB_DESC").unwrap_or("Auto").trim().to_string();
        let mode = props.get("CM_DESC").unwrap_or("Standard").trim().to_string();
        let codes = crate::classic_new::run(&x, &camf, &props, &wb, &mode, 0).unwrap();
        let a = Output::new(&camf, &props, &wb, &mode, false, &Slider::default(), &codes).unwrap();
        let mut dec = tiff::decoder::Decoder::new(sysdirs::vfs::File::open(&tif).unwrap()).unwrap();
        let (tw, th) = dec.dimensions().unwrap();
        let tiff::decoder::DecodingResult::U16(spp) = dec.read_image().unwrap() else { panic!("not a 16-bit TIFF") };
        let [x0, y0, x1, y1] = codes.crop;
        assert_eq!(((x1 - x0) as u32, (y1 - y0) as u32), (tw, th), "size");
        let (mut s, mut n) = (0.0f64, 0usize);
        for y in (0..th as usize).step_by(7) {
            for xx in (0..tw as usize).step_by(7) {
                let p = ((y0 + y) * codes.width + x0 + xx) * 3;
                let o = a.pixel([codes.data[p], codes.data[p + 1], codes.data[p + 2]]);
                let q = (y * tw as usize + xx) * 3;
                for c in 0..3 {
                    s += (f64::from(o[c]) - f64::from(spp[q + c])).abs();
                    n += 1;
                }
            }
        }
        let mean = s / n as f64 / 257.0;
        eprintln!("mittlere Abweichung {mean:.3} (8 Bit)");
        assert!(mean < 0.5, "{mean}");
    }

    /// The look "Foveon 2003" keeps the camera model additions of the tone table (SD15 and DP1x: +0.6 EV and more
    /// contrast; ISO 50 and below: more highlight), so it is no darker than the standard in the shadows and mid tones;
    /// only its flatter shoulder takes the highlights down a little (measured at 18 %: 0.99 of the standard, at 95 %:
    /// 0.92 … 0.95).
    #[test]
    fn the_variant_is_no_darker_than_the_standard_in_the_mids() {
        for (new_form, low_iso) in [(true, false), (false, false), (false, true)] {
            let standard = tone_curve_for(&neutral(), low_iso, new_form, RenderVariant::Standard);
            let variant = tone_curve_for(&neutral(), low_iso, new_form, RenderVariant::Foveon2003);
            let at = |c: &[Vec<u16>; 3], x: f64| f64::from(c[1][detail::root()[(x * 4096.0) as usize] as usize]);
            for x in [0.02, 0.05, 0.18] {
                assert!(at(&variant, x) >= 0.99 * at(&standard, x), "new form {new_form}, low ISO {low_iso}, x {x}");
            }
            assert!(at(&variant, 0.95) < at(&standard, 0.95), "the shoulder is lower: new form {new_form}, low ISO {low_iso}");
            assert!(at(&variant, 0.95) > 0.9 * at(&standard, 0.95));
        }
    }

    /// Exposure raises, the gains tilt the layers, contrast steepens around the middle.
    #[test]
    fn tone_table_sliders() {
        let n = tone_curve(&neutral(), false, false);
        let bright = tone_curve(&Tone { exposure: 1.0, ..neutral() }, false, false);
        let center = detail::root()[(0.18 * 4096.0) as usize] as usize;
        assert!(bright[1][center] > n[1][center]);
        let blue = tone_curve(&Tone { color: [1.0, 1.0, 0.9], ..neutral() }, false, false);
        assert!(blue[2][center] < blue[1][center]);
        let k = tone_curve(&Tone { contrast: 1.0, ..neutral() }, false, false);
        let dark = detail::root()[(0.02 * 4096.0) as usize] as usize;
        assert!(k[1][dark] < n[1][dark]);
        for c in 0..3 {
            for i in 1..0x8000 {
                assert!(bright[c][i] >= bright[c][i - 1] && k[c][i] >= k[c][i - 1]);
            }
        }
    }

    #[test]
    fn gamma_table_shape() {
        let t = gamma_table();
        for i in 1..0x8000 {
            assert!(t[i] >= t[i - 1], "{i:#x}");
        }
        assert_eq!(t[0x7fff], 65535);
        // toe offset at zero, straight line below zero
        assert_eq!(t[0], (0.013674885973673709f64 * 65535.0 + 0.5) as u16);
        assert!(t[0xffff] < t[0] && t[0xffff] > 0);
        // mid grey: 0.18^(1/1.8)
        let g = f64::from(t[(0.18 * 4096.0) as usize]) / 65535.0;
        assert!((g - 0.18f64.powf(1.0 / 1.8)).abs() < 2e-3, "{g}");
    }

    /// Every index of the inverse table survives the fractional code, rounding gives the code.
    #[test]
    fn index_round_trip() {
        let ex = detail::exponent();
        for i in 0..0x7000i16 {
            if ex[i as usize] == 0x7fff {
                continue;
            }
            let l = code_with_position(i);
            assert_eq!(l.round() as i32, i32::from(ex[i as usize]), "{i}");
            let j = index_from_position(l);
            assert_eq!(i32::from(ex[j as usize]), i32::from(ex[i as usize]));
            assert_eq!(j, i32::from(i), "index {i}");
        }
    }

    #[test]
    fn saturation_matrix_neutral_and_sum() {
        assert_eq!(saturation_matrix(0.0), [4096, 0, 0, 0, 4096, 0, 0, 0, 4096]);
        let m = saturation_matrix(0.6);
        assert!(m[0] > 4096 && m[1] < 0);
        assert!((m[0] + m[1] + m[2] - 4096).abs() <= 2);
    }

    /// ROMM white (and grey) maps to sRGB white (grey): both profiles share the D50 white.
    #[test]
    fn colour_management_keeps_neutral() {
        for v in [65535u16, 30000, 4000] {
            let o = srgb().convert([v; 3]);
            assert!(o[0].abs_diff(o[1]) <= 40 && o[1].abs_diff(o[2]) <= 40, "{v}: {o:?}");
        }
        assert!(srgb().convert([65535; 3]).iter().all(|v| *v >= 65400));
    }

    /// "Foveon 2003" tone curve at its neutral slider position: lower than the standard in the lights, equal in the
    /// shadows (values of the formula at the linear inputs 0.05 … 2.0).
    #[test]
    fn tone_curve_2003_values() {
        let std = tone_curve_for(&neutral(), false, false, RenderVariant::Standard);
        let y03 = tone_curve_for(&neutral(), false, false, RenderVariant::Foveon2003);
        let at = |k: &[Vec<u16>; 3], x: f64| f64::from(k[1][detail::root()[(x * 4096.0) as usize] as usize]) / 4096.0;
        for (x, standard, y2003) in [(0.05, 0.0300, 0.0300), (0.18, 0.1653, 0.1649), (0.5, 0.5013, 0.4908), (0.75, 0.6897, 0.6644), (1.0, 0.8255, 0.7851), (2.0, 1.134, 1.048)] {
            assert!((at(&std, x) - standard).abs() < 0.004, "standard at {x}: {}", at(&std, x));
            assert!((at(&y03, x) - y2003).abs() < 0.004, "2003 at {x}: {}", at(&y03, x));
        }
        // the camera model additions of the standard (newer form, ISO 50) are part of the variant as well
        assert_ne!(tone_curve_for(&neutral(), true, true, RenderVariant::Foveon2003), y03);
        assert_ne!(tone_curve_for(&neutral(), true, true, RenderVariant::Standard), std);
    }

    /// The output curve of the variant: sRGB with a flat shoulder (white 1.0 → 0.981), black at 0.
    #[test]
    fn output_curve_2003_shoulder() {
        let t = enc_2003();
        assert_eq!(t[0], 0);
        assert!((f64::from(t[4096]) / 65535.0 - 0.981).abs() < 0.002, "{}", t[4096]);
        assert!(t.windows(2).all(|w| w[1] >= w[0]), "monotone");
        // below the shoulder the sRGB curve: 18 % grey → 0.4614
        assert!((f64::from(t[(0.18 * 4096.0) as usize]) / 65535.0 - 0.4614).abs() < 0.002);
        assert_eq!(t[0x7fff], 65535, "clipped far above white");
    }

    /// The soft toe is continuous in value and slope at its limit, bends only below it and stays above the floor.
    #[test]
    fn soft_toe_is_smooth() {
        for top in [0, 100, 600, 4096, 16000] {
            let width = (512 - (top >> 1)).max(32);
            let limit = 512 - width;
            assert_eq!(soft_toe(limit, top), limit);
            for c in [limit + 1, limit + 50, 3000] {
                assert_eq!(soft_toe(c, top), c, "straight above the limit");
            }
            // slope 1 at the limit (rounding: one code)
            assert!((soft_toe(limit - 1, top) - (limit - 1)).abs() <= 1 && (soft_toe(limit - 8, top) - (limit - 8)).abs() <= 2, "top {top}");
            let floor = soft_toe(-5000, top);
            assert_eq!(floor, -width);
            assert!(soft_toe(-width - 1, top) >= -width && soft_toe(0, top) >= -width);
            // the parabola lies above its tangent (the straight line) and rises monotonically
            assert!((limit - width..limit).all(|c| soft_toe(c, top) >= c - 1 && soft_toe(c + 1, top) >= soft_toe(c, top)), "monotone, top {top}");
        }
    }

    /// Greys stay grey through the matrix, the toe and the curve (rows of the matrix sum to 1).
    #[test]
    fn grey_stays_grey_in_the_2003_output() {
        let m = matrix_2003(0.0, srgb(), [1.0; 3]);
        for r in 0..3 {
            assert!((m[r * 3] + m[r * 3 + 1] + m[r * 3 + 2] - 8192).abs() <= 3, "row {r}: {m:?}");
        }
        for v in [300, 1200, 2900, 4096] {
            let o = finish_2003([v; 3], &m, None, false);
            assert!(o[0].abs_diff(o[1]) <= 40 && o[1].abs_diff(o[2]) <= 40, "{v}: {o:?}");
        }
        // saturation −2: all channels equal
        let g = matrix_2003(-2.0, srgb(), [1.0; 3]);
        let o = finish_2003([1000, 3000, 600], &g, None, false);
        assert!(o[0].abs_diff(o[1]) <= 60 && o[1].abs_diff(o[2]) <= 60, "{o:?}");
    }

    fn test_basis(neutral_swapped: bool) -> OutputBasis {
        OutputBasis { mean: [1000.0; 3], contrast_mode: 0.0, low_iso: false, new_form: false, neutral_swapped, most_recent: std::sync::Mutex::new(None) }
    }

    fn plain_slider() -> Slider {
        Slider { exposure: 0.0, contrast: 0.0, shadows: 0.0, highlights: 0.0, whites: 0.0, blacks: 0.0, saturation: 0.0, sharpness: 0.0, fill_light: 0.0, color_balance: [1.0; 3] }
    }

    /// CIELAB of a 16-bit output pixel (sRGB, or Adobe RGB with its gamma 2.2).
    fn lab_of(px: [u16; 3], adobe: bool) -> [f64; 3] {
        let lin = px.map(|v| {
            let e = f64::from(v) / 65535.0;
            if adobe {
                e.powf(563.0 / 256.0)
            } else if e <= 0.04045 {
                e / 12.92
            } else {
                ((e + 0.055) / 1.055).powf(2.4)
            }
        });
        let m = if adobe {
            [[0.5767309, 0.1855540, 0.1881852], [0.2973769, 0.6273491, 0.0752741], [0.0270343, 0.0706872, 0.9911085]]
        } else {
            [[0.4124564, 0.3575761, 0.1804375], [0.2126729, 0.7151522, 0.072175], [0.0193339, 0.119192, 0.9503041]]
        };
        let white = [0.95047, 1.0, 1.08883];
        let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
        let q: Vec<f64> = (0..3).map(|i| f((m[i][0] * lin[0] + m[i][1] * lin[1] + m[i][2] * lin[2]) / white[i])).collect();
        [116.0 * q[1] - 16.0, 500.0 * (q[0] - q[1]), 200.0 * (q[1] - q[2])]
    }

    /// Intensity 0 is the variant's chain without additions: the matrix is the one of the form without warmth, and the
    /// separation is off (the previous state of the variant).
    #[test]
    fn the_look_at_intensity_zero_adds_nothing() {
        for adobe in [false, true] {
            let basis = test_basis(false);
            let o = basis.output(&plain_slider(), adobe, RenderVariant::Foveon2003, 0.0);
            let space = if adobe { adobe_rgb() } else { srgb() };
            assert_eq!(o.matrix, matrix_2003(0.0, space, [1.0; 3]));
            assert!(o.separation.is_none());
            // an amount above 0 changes the matrix (warmth) and switches the separation on
            let o1 = basis.output(&plain_slider(), adobe, RenderVariant::Foveon2003, 1.0);
            assert_ne!(o1.matrix, o.matrix);
            assert!(o1.separation.is_some());
            // the standard form ignores the amount
            let s0 = basis.output(&plain_slider(), adobe, RenderVariant::Standard, 0.0);
            let s1 = basis.output(&plain_slider(), adobe, RenderVariant::Standard, 1.0);
            assert_eq!(s0.matrix, s1.matrix);
            assert!(s1.separation.is_none());
        }
    }

    /// Where the chain swapped the neutral point the look adds no warmth (the matrix stays), but the separation stays.
    #[test]
    fn a_swapped_neutral_point_takes_the_warmth_away() {
        let (free, swapped) = (test_basis(false), test_basis(true));
        let none = free.output(&plain_slider(), false, RenderVariant::Foveon2003, 0.0);
        let with = swapped.output(&plain_slider(), false, RenderVariant::Foveon2003, 1.0);
        assert_eq!(with.matrix, none.matrix);
        assert!(with.separation.is_some());
        assert_ne!(free.output(&plain_slider(), false, RenderVariant::Foveon2003, 1.0).matrix, none.matrix);
    }

    /// At full intensity a mid grey moves by about a* +0.8, b* +2.2 at the same lightness, in sRGB and in Adobe RGB
    /// (the white point shift of the Merrill/Quattro look).
    #[test]
    fn the_warmth_moves_a_mid_grey_by_the_white_point_shift() {
        for adobe in [false, true] {
            let basis = test_basis(false);
            let plain = basis.output(&plain_slider(), adobe, RenderVariant::Foveon2003, 0.0);
            let warm = basis.output(&plain_slider(), adobe, RenderVariant::Foveon2003, 1.0);
            // the code whose plain output is closest to a mid grey (L* 49.5, Y 0.18)
            let code = (50..4000).min_by(|a, b| (lab_of(plain.pixel([*a; 3]), adobe)[0] - 49.5).abs().total_cmp(&(lab_of(plain.pixel([*b; 3]), adobe)[0] - 49.5).abs())).unwrap();
            let (p, w) = (lab_of(plain.pixel([code; 3]), adobe), lab_of(warm.pixel([code; 3]), adobe));
            assert!((w[1] - p[1] - 0.8).abs() < 0.15, "adobe {adobe}: a* {}", w[1] - p[1]);
            assert!((w[2] - p[2] - 2.2).abs() < 0.3, "adobe {adobe}: b* {}", w[2] - p[2]);
            assert!((w[0] - p[0]).abs() < 0.3, "adobe {adobe}: L* {}", w[0] - p[0]);
        }
    }

    /// The intensity scales the warmth linearly: half the intensity gives half the grey shift.
    #[test]
    fn the_intensity_scales_the_warmth() {
        let basis = test_basis(false);
        let at = |t: f32| lab_of(basis.output(&plain_slider(), false, RenderVariant::Foveon2003, t).pixel([900; 3]), false);
        let (a0, a5, a10) = (at(0.0), at(0.5), at(1.0));
        assert!(((a5[2] - a0[2]) / (a10[2] - a0[2]) - 0.5).abs() < 0.08, "{a0:?} {a5:?} {a10:?}");
    }

    /// The separation raises the chroma of a red and leaves a grey alone.
    #[test]
    fn the_separation_raises_the_chroma_of_a_red_and_not_of_a_grey() {
        let basis = test_basis(true); // no warmth: only the separation differs
        let plain = basis.output(&plain_slider(), false, RenderVariant::Foveon2003, 0.0);
        let full = basis.output(&plain_slider(), false, RenderVariant::Foveon2003, 1.0);
        let red = [2400, 700, 600];
        let (a, b) = (lab_of(plain.pixel(red), false), lab_of(full.pixel(red), false));
        assert!(b[1].hypot(b[2]) > a[1].hypot(a[2]) * 1.02 && (a[0] - b[0]).abs() < 0.6, "{a:?} {b:?}");
        assert_eq!(plain.pixel([900; 3]), full.pixel([900; 3]));
    }

    #[test]
    fn grey_balance_keeps_weighted_mean() {
        let m = [1000.0, 1200.0, 800.0];
        let g = gray_balance([1.0, 1.0, 0.912], m);
        let pre = 0.3 * m[0] + 0.55 * m[1] + 0.15 * m[2];
        let after = 0.3 * g[0] * m[0] + 0.55 * g[1] * m[1] + 0.15 * g[2] * m[2];
        assert!((pre - after).abs() / pre < 1e-6);
        assert!(g[0] > 1.0 && (g[2] / g[0] - 0.912).abs() < 1e-9);
    }
}
