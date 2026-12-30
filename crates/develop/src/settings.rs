//! Development settings of an image (storable as JSON).

use serde::{Deserialize, Serialize};

/// What is displayed or output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum View {
    /// Normally developed image (colour or monochrome)
    Developed,
    /// A sensor layer: 0 = bottom ("R"), 1 = middle ("G"), 2 = top ("B")
    Layer(usize),
    /// All three layers directly as R/G/B, without colour matrix
    RawComposite,
    /// Saturated sensor sites highlighted per layer
    Clipping,
    /// Ratio of the layers to each other (brightness factored out)
    Chroma,
    /// Pipeline inspection: intermediate stage of the development or, with `diff`, its difference image
    /// to the previous stage, amplified by 2^`gain` ([`crate::inspect`]). Like all views, display
    /// only; not saved.
    Stage { stage: crate::inspect::Stage, diff: bool, gain: u8 },
}

impl View {
    /// A pipeline inspection stage?
    pub fn is_stage(self) -> bool {
        matches!(self, View::Stage { .. })
    }
}

/// Binning at high ISO (Quattro): `Auto` = as in the camera maker's software (sd Quattro / sd Quattro H by capture
/// ISO, dp Quattro never); `Off` = never; `On` = the same ISO steps also for the dp Quattro (own addition, the maker's
/// software never bins the dp Quattro).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Binning {
    #[default]
    Auto,
    Off,
    On,
}

impl Binning {
    pub fn is_auto(&self) -> bool {
        *self == Binning::Auto
    }
}

/// Way of developing a photo, chosen by a look: `Standard` is the regular
/// development; `Foveon2003` is the look "Foveon 2003", which each Foveon camera class reads in its own way:
/// - Classic (SD9 … DP2x): several steps of the Classic chain change together (white balance from the camera's neutral
///   point, no edge-guided colour smoothing below ISO 400, another detail filter and middle-layer correction, another
///   tone curve shoulder and output step). That changes the base, so it is part of the base key and of the stored
///   settings; a session of another variant is opened again.
/// - Merrill and Quattro: a slim form that only touches the output stage ([`crate::foveon_2003`]: warmer white point,
///   more colour separation, green correction); the base and its disk cache stay as they are, the variant is not part
///   of their key.
///
/// Every other kind of photo treats it as `Standard`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RenderVariant {
    #[default]
    Standard,
    #[serde(alias = "classic2003")]
    Foveon2003,
}

impl RenderVariant {
    pub fn is_standard(&self) -> bool {
        *self == RenderVariant::Standard
    }
}

/// Steps of the Quattro detail slider on each side of the middle ([`Settings::quattro_detail`]).
pub const QUATTRO_DETAIL_RANGE: i8 = 3;

fn sky_protect_default() -> f32 {
    crate::dehaze::SKY_PROTECT_DEFAULT
}

fn is_sky_protect_default(v: &f32) -> bool {
    *v == crate::dehaze::SKY_PROTECT_DEFAULT
}

fn half() -> f32 {
    0.5
}

fn is_half(v: &f32) -> bool {
    *v == 0.5
}

/// Highlight sliders of the rebuild ([`crate::highlight_rebuild`]) in thousandths, part of the base key: 500 = as
/// rebuilt.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HighlightSliders {
    pub colour_milli: u16,
    pub structure_milli: u16,
    /// the rebuild is on (a Merrill base developed with it differs although the sliders do not act there)
    pub on: bool,
}

impl Default for HighlightSliders {
    fn default() -> Self {
        Self { colour_milli: 500, structure_milli: 500, on: false }
    }
}

impl HighlightSliders {
    pub fn new(colour: f32, structure: f32) -> Self {
        let m = |v: f32| (v.clamp(0.0, 1.0) * 1000.0).round() as u16;
        Self { colour_milli: m(colour), structure_milli: m(structure), on: true }
    }
    pub fn colour(&self) -> f32 {
        self.colour_milli as f32 / 1000.0
    }
    pub fn structure(&self) -> f32 {
        self.structure_milli as f32 / 1000.0
    }
    pub fn is_default(&self) -> bool {
        self.colour_milli == 500 && self.structure_milli == 500
    }
}

/// Middle step of the banding slider ([`SppKey::banding`]).
pub const BANDING_MIDDLE: u8 = 2;

fn banding_middle() -> u8 {
    BANDING_MIDDLE
}

fn is_banding_default(v: &f64) -> bool {
    *v == 0.5
}

fn is_zero_step(v: &i8) -> bool {
    *v == 0
}

/// Slider position "Off" of the luminance/colour noise sliders, a quarter step below SPP's
/// minimum 0 (x3fuse-core `SppNoiseSliders::OFF`).
pub const NR_OFF: f64 = -0.25;

/// Colour mode value of the linear scene rendering ("Linear (scene)"): the camera matrix of the neutral reference
/// mode and the white balance, then a straight line instead of the tone curve (no contrast curve, no colour mode
/// tables). Stored like any colour mode in [`Settings::color_mode`].
pub const LINEAR_MODE: &str = "Linear";

/// Colour mode whose matrix and base a stored mode uses: the linear rendering takes the neutral reference mode.
pub fn matrix_mode(name: Option<&str>) -> Option<&str> {
    match name {
        Some(LINEAR_MODE) => Some(crate::profile::NEUTRAL_MODE),
        n => n,
    }
}

fn hsl_width_default() -> [f32; 8] {
    [crate::look::HSL_WIDTH_DEFAULT; 8]
}

fn is_hsl_width_default(w: &[f32; 8]) -> bool {
    crate::look::hsl_widths_neutral(w)
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

/// What an SPP base was computed for: colour mode and steps (luminance, colour) 0…4 of the
/// noise sliders (2 = middle position, −1 = "Off" below SPP's minimum: Sigma's
/// detail processing without smoothing). See [`Settings::spp_key`].
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SppKey {
    pub mode: Option<String>,
    pub nr: (i8, i8),
    /// Step 0…4 of the SPP slider "Banding noise" ("Frequenzrauschen", Merrill class only; 2 = middle position, the
    /// previous behaviour). Colour or monochrome value, whichever the base is computed for. Quattro and Classic
    /// and the extended noise reduction always carry the middle ([`SppKey::for_class`]).
    #[serde(default = "banding_middle")]
    pub banding: u8,
    /// Detail step of the Quattro chain from capture ISO 400 on, −3 (soft) … 3 (strong), 0 = the camera's setting
    /// ([`Settings::quattro_detail`]); 0 for every other class
    pub detail: i8,
    /// Chromatic aberration correction as in SPP (computed in the base, see [`crate::lens`])
    pub ca: crate::lens::CaKey,
    /// Black and white the Sigma way: grey base from the preprocessed layers ([`crate::mono`])
    /// instead of the colour base (Merrill; other models ignore it)
    pub mono: bool,
    /// Black and white the Sigma way: normalised layer mix in thousandths (part of the grey
    /// base, see [`crate::mono`]); zero otherwise
    pub mono_mix: [u16; 3],
    /// Camera class the key was made for (Quattro or Classic; otherwise Merrill), see [`SppKey::for_class`]
    pub prepared: bool,
    /// Binning setting (Quattro, see [`crate::quattro::binning_factor`]); always `Auto` for Merrill
    pub binning: Binning,
    /// Variant of the development ([`RenderVariant`]); only Classic photos keep it in the key (Merrill and Quattro: always `Standard`)
    #[serde(default)]
    pub variant: RenderVariant,
    /// Neural denoising after Sigma's noise reduction in percent ([`crate::ai_denoise`]); 0 = off (colour bases only)
    pub ai: u8,
    /// Extended noise reduction ([`crate::foveon_wavelet`]) instead of Sigma's: colour and brightness strength in
    /// percent; `None` = Sigma's (standard) noise reduction (colour bases only)
    #[serde(default)]
    pub wavelet: Option<[u8; 2]>,
    /// Highlight sliders (Quattro with the highlight rebuild switched on; default otherwise)
    pub highlight: HighlightSliders,
    /// Foveon detail of the Merrill base in percent: gain of the fine and the structure band of the luminance
    /// residual ([`Settings::detail_fine`], [`Settings::detail_structure`]); `[100, 100]` = Sigma's detail
    /// unchanged. Quattro and Classic: the same bands on the noise-reduced base ([`crate::foveon_texture`]).
    /// Neutral in monochrome.
    pub texture: [u8; 2],
    /// Distortion and vignetting from a lens profile, applied to the finished base ([`crate::lens::correct_base`]);
    /// `None` = off (the default for Foveon photos)
    pub lens: Option<crate::lens::GeoKey>,
    /// Way of computing Sigma's Merrill base ([`crate::spp::SppEngine`]): the bit-exact reference or the fast way,
    /// visually indistinguishable from it. Part of the key, so bases of the two ways are never confused (memory, disk
    /// cache). Monochrome bases always use the reference.
    #[serde(with = "SppEngineDef")]
    pub engine: crate::spp::SppEngine,
}

impl Default for SppKey {
    fn default() -> Self {
        Self { mode: None, nr: (0, 0), banding: BANDING_MIDDLE, detail: 0, ca: Default::default(), mono: false, mono_mix: [0; 3], prepared: false, binning: Default::default(), variant: RenderVariant::Standard, ai: 0, wavelet: None, highlight: Default::default(), texture: TEXTURE_NEUTRAL, lens: None, engine: crate::spp::SppEngine::Reference }
    }
}

/// [`SppKey::texture`] with Sigma's detail unchanged.
pub const TEXTURE_NEUTRAL: [u8; 2] = [100, 100];

impl SppKey {
    /// Band gains for the SPP noise reduction (`[1, 1]` = unchanged).
    pub fn texture_gains(&self) -> [f32; 2] {
        self.texture.map(|v| f32::from(v) / 100.0)
    }

    /// Position 0…1 of the banding slider (0.5 = middle).
    pub fn banding_position(&self) -> f64 {
        f64::from(self.banding.min(4)) / 4.0
    }

    /// Slider positions 0…1 for Sigma's noise reduction (−0.25 = "Off").
    pub fn sliders(&self) -> crate::denoise::DenoiseSliders {
        crate::denoise::DenoiseSliders::new(self.nr.0 as f64 / 4.0, self.nr.1 as f64 / 4.0)
    }

    /// Both noise sliders and the detail slider in the middle position?
    pub fn neutral_noise(&self) -> bool {
        self.nr == (2, 2) && self.detail == 0
    }

    /// Only what changes the base of this camera class (`prepared`: Quattro or Classic, otherwise Merrill);
    /// everything else gets a fixed value, so that a change without effect never recomputes the base or misses
    /// the disk cache. The base computed from the key is identical (the dropped parts are not read for that class):
    /// - Merrill: the binning setting, the Quattro detail
    /// - Quattro/Classic: black and white base and mix, CA correction
    pub fn for_class(mut self, prepared: bool) -> Self {
        let mono = self.mono;
        self.prepared = prepared;
        if prepared {
            self.banding = BANDING_MIDDLE;
            self.mono = false;
            self.mono_mix = [0; 3];
            self.ca = crate::lens::CaKey::default();
        } else {
            self.binning = Binning::Auto;
            self.variant = RenderVariant::Standard;
            self.detail = 0;
            // the grey base of a Merrill is computed the reference way
            if mono {
                self.engine = crate::spp::SppEngine::Reference;
            }
        }
        if mono {
            self.texture = TEXTURE_NEUTRAL;
        }
        self
    }

    /// This key computed the way `engine` (measurements and tests; the application takes the way of the settings).
    pub fn with_engine(&self, engine: crate::spp::SppEngine) -> Self {
        Self { engine, ..self.clone() }.for_class(self.prepared)
    }
}

fn grade_global_default() -> [f32; 2] {
    [40.0, 0.0]
}

fn grade_global_off(v: &[f32; 2]) -> bool {
    v[1] <= 0.0
}

/// Color grading fine adjustment ([`crate::color_balance`], process 2): brilliance and saturation of shadows, midtones
/// and highlights (−1 … +1 each, 0 = unchanged) and the transition between the tonal ranges (−1 soft … +1 hard, 0 =
/// standard).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GradeFine {
    pub brilliance: [f32; 3],
    pub saturation: [f32; 3],
    pub transition: f32,
}

impl GradeFine {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Sections whose effect is temporarily switched off (an eye or checkbox toggle per
/// section); the slider values are kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bypass {
    /// Basic settings: white balance fine adjustment, tone, Fill Light
    pub basic: bool,
    /// Presence: clarity, vibrance, saturation (and texture of other cameras); a section of its own since 1.7. Since
    /// 1.8 clarity and texture stand in "Details": the switches write [`Bypass::clarity`] and [`Bypass::vibrance`]
    /// instead, an edit stored with this field keeps exactly its rendering (it counts for both sections)
    pub presence: bool,
    pub mixer: bool,
    pub grading: bool,
    pub effects: bool,
    /// Tone curve
    pub curve: bool,
    /// additional sharpening
    pub sharpen: bool,
    /// Film simulation ([`crate::film`])
    pub film: bool,
    /// Layer mixer in colour ([`crate::layers`])
    pub layers: bool,
    /// Colour casts: neutralise shadows, neutral highlights
    pub casts: bool,
    /// Skin tones ([`crate::skin`]); the switches below are left out of the stored JSON while on, so existing photos
    /// stay byte-identical
    #[serde(skip_serializing_if = "is_false")]
    pub skin: bool,
    /// Tone equalizer ([`crate::tone_eq`])
    #[serde(rename = "toneEqualizer", skip_serializing_if = "is_false")]
    pub tone_eq: bool,
    /// Lens corrections switched off: no correction at all (profile of any source, Sigma's colour-fringe correction,
    /// fringe removal, manual sliders), not the defaults
    #[serde(skip_serializing_if = "is_false")]
    pub lens: bool,
    /// Details: sharpening and noise reduction (Foveon detail, neural denoising); the Quattro binning stays
    #[serde(skip_serializing_if = "is_false")]
    pub details: bool,
    // Section switches of the reordered Edit tray (1.7). Each acts in addition to the older fields above (an edit
    // stored with an older field keeps exactly its rendering); left out of the JSON while on, so edits without them
    // stay byte-identical. See [`Section`] for which field switches which section off.
    /// White balance: temperature, tint, preset (Sigma) and mode (other cameras)
    #[serde(rename = "whiteBalance", skip_serializing_if = "is_false")]
    pub white_balance: bool,
    /// Tone: exposure, contrast, highlights, shadows, Fill Light, whites, blacks
    #[serde(skip_serializing_if = "is_false")]
    pub tone: bool,
    /// Blown highlights: neutral highlights, highlight colour and detail (Sigma), reconstruction (other cameras)
    #[serde(skip_serializing_if = "is_false")]
    pub highlights: bool,
    /// Sharpening: Foveon sharpness, amount, radius, masking
    #[serde(skip_serializing_if = "is_false")]
    pub sharpening: bool,
    /// Noise: noise reduction, Foveon detail bands, neural denoising, noise brake (the Quattro binning stays)
    #[serde(skip_serializing_if = "is_false")]
    pub noise: bool,
    /// Dehaze, switched off together with presence by the presence switch since 1.7 (the older `presence` field alone
    /// leaves it on, as it always did)
    #[serde(skip_serializing_if = "is_false")]
    pub dehaze: bool,
    /// Black & white mix: the layer mix of Sigma photos (`mix`) and the colour ranges of other cameras (`gray_mix`) at
    /// neutral; left out of the JSON while on, like the fields above
    #[serde(rename = "bwMix", skip_serializing_if = "is_false")]
    pub bw_mix: bool,
    /// Calibration of other cameras (primaries of the profile, shadow tint) at neutral
    #[serde(skip_serializing_if = "is_false")]
    pub calibration: bool,
    /// Colour harmony (1.8) switched off
    #[serde(skip_serializing_if = "is_false")]
    pub harmony: bool,
    /// Clarity and texture (1.8: part of the section "Details", switched with the sharpening)
    #[serde(skip_serializing_if = "is_false")]
    pub clarity: bool,
    /// Vibrance and saturation (1.8: what the presence switch covers besides dehaze, now that clarity moved out)
    #[serde(skip_serializing_if = "is_false")]
    pub vibrance: bool,
    /// Groups of "Effekte" switched off on their own, inside the section switch
    /// [`Bypass::effects`]: vignette (amount, midpoint), grain (amount, size, roughness), glow. Left out of the JSON
    /// while on, like the fields above.
    #[serde(skip_serializing_if = "is_false")]
    pub vignette: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub grain: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub glow: bool,
    /// The section "Atmosphäre" (1.11) switched off. Left out of the JSON while on.
    #[serde(skip_serializing_if = "is_false")]
    pub atmosphere: bool,
    /// The film's own grain switched off from the group "Korn" in "Effekte" while a film is active (1.11): film
    /// grain strength at 0. Left out of the JSON while on.
    #[serde(rename = "filmGrain", skip_serializing_if = "is_false")]
    pub film_grain: bool,
}

/// A section of the Edit tray with an on/off switch that is made of more than one stored field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    WhiteBalance,
    Tone,
    /// Dehaze, sky protection, vibrance, saturation (clarity and texture until 1.7)
    Presence,
    Highlights,
    /// The section "Details" (titled "Schärfen" until 1.7): clarity, texture (since 1.8) and sharpening
    Sharpening,
    Noise,
}

impl Bypass {
    /// The presence field of 1.7 replaced by the fields of 1.8 that switch off exactly the same settings ([`Bypass::vibrance`]
    /// in "Präsenz", [`Bypass::clarity`] in "Details"); the rendering stays the same.
    pub fn split_presence(self) -> Self {
        if !self.presence {
            return self;
        }
        Self { presence: false, vibrance: true, clarity: true, ..self }
    }

    /// The section is switched off, by its own field or an older one that covers it.
    pub fn off(&self, sec: Section) -> bool {
        match sec {
            Section::WhiteBalance => self.white_balance || self.basic,
            Section::Tone => self.tone || self.basic,
            Section::Presence => self.vibrance || self.presence,
            Section::Highlights => self.highlights || self.casts,
            Section::Sharpening => self.sharpening || self.clarity || self.sharpen || self.details || self.presence,
            Section::Noise => self.noise || self.details,
        }
    }
}

impl Settings {
    /// Switch a section on or off. Off sets its own field. On clears its own field and every older field that covers it;
    /// an older field that also covers other sections is replaced by their own fields, but only if the rest of the image
    /// stays exactly the same (compared on the settings in effect). Otherwise the older field stays and the section
    /// remains off (nothing in the photo changes that was not asked for).
    pub fn set_section_off(&mut self, sec: Section, off: bool) {
        if matches!(sec, Section::Presence | Section::Sharpening) {
            // the presence field of 1.7 spans both sections: replaced by its exact equivalent first
            self.bypass = self.bypass.split_presence();
        }
        let b = &mut self.bypass;
        if off {
            match sec {
                Section::WhiteBalance => b.white_balance = true,
                Section::Tone => b.tone = true,
                Section::Presence => {
                    b.vibrance = true;
                    b.dehaze = true;
                }
                Section::Highlights => b.highlights = true,
                Section::Sharpening => {
                    b.sharpening = true;
                    b.clarity = true;
                }
                Section::Noise => b.noise = true,
            }
            return;
        }
        match sec {
            Section::WhiteBalance => b.white_balance = false,
            Section::Tone => b.tone = false,
            Section::Presence => {
                b.vibrance = false;
                b.dehaze = false;
            }
            Section::Highlights => b.highlights = false,
            Section::Sharpening => {
                b.sharpening = false;
                b.clarity = false;
            }
            Section::Noise => b.noise = false,
        }
        if !self.bypass.off(sec) {
            return;
        }
        // an older field still covers it: try to replace it by the fields of the other sections it covers
        let mut c = self.clone();
        let cb = &mut c.bypass;
        match sec {
            Section::WhiteBalance | Section::Tone => {
                cb.basic = false;
                // `basic` also switched off highlight colour and detail; only exact when nothing else changes
                if sec == Section::WhiteBalance {
                    cb.tone = true;
                } else {
                    cb.white_balance = true;
                }
            }
            Section::Highlights => cb.casts = false,
            Section::Sharpening => {
                cb.sharpen = false;
                if cb.details {
                    cb.details = false;
                    cb.noise = true;
                }
            }
            Section::Noise => {
                if cb.details {
                    cb.details = false;
                    cb.sharpening = true;
                }
            }
            Section::Presence => {}
        }
        // the rest of the image must stay: compare with this section's fields set from the candidate on both sides
        let mut before = self.effective().into_owned();
        let after = c.effective().into_owned();
        section_fields_from(&mut before, &after, sec);
        if before == after {
            *self = c;
        }
    }
}

/// Copy the fields of section `sec` (as they are in effect) from `src` to `dst`, so two states can be compared on
/// everything else.
fn section_fields_from(dst: &mut Settings, src: &Settings, sec: Section) {
    match sec {
        Section::WhiteBalance => {
            dst.wb_temp = src.wb_temp;
            dst.wb_tint = src.wb_tint;
            dst.white_balance = src.white_balance.clone();
            dst.wb_mult = src.wb_mult;
            dst.raw.wb_mode = src.raw.wb_mode.clone();
        }
        Section::Tone => {
            dst.exposure = src.exposure;
            dst.contrast = src.contrast;
            dst.highlight = src.highlight;
            dst.shadow = src.shadow;
            dst.fill_light = src.fill_light;
            dst.raw.whites = src.raw.whites;
            dst.raw.blacks = src.raw.blacks;
        }
        Section::Presence => {
            dst.vibrance = src.vibrance;
            dst.saturation = src.saturation;
            dst.dehaze = src.dehaze;
            dst.sky_protect = src.sky_protect;
        }
        Section::Highlights => {
            dst.highlight_neutralize = src.highlight_neutralize;
            dst.highlight_colour = src.highlight_colour;
            dst.highlight_structure = src.highlight_structure;
            dst.raw.highlight_recovery = src.raw.highlight_recovery;
            dst.raw.linear_highlight_recovery = src.raw.linear_highlight_recovery;
        }
        Section::Sharpening => {
            dst.clarity = src.clarity;
            dst.raw.texture = src.raw.texture;
            dst.sharpen = src.sharpen;
            dst.sharpen_radius = src.sharpen_radius;
            dst.sharpen_mask = src.sharpen_mask;
            dst.sharpen_method = src.sharpen_method;
            dst.sharpen_noise = src.sharpen_noise;
            dst.lens_deblur = src.lens_deblur;
            dst.sigma_sharpness = src.sigma_sharpness;
        }
        Section::Noise => {
            dst.detail_fine = src.detail_fine;
            dst.detail_structure = src.detail_structure;
            dst.nr_luma = src.nr_luma;
            dst.nr_chroma = src.nr_chroma;
            dst.nr_banding = src.nr_banding;
            dst.quattro_detail = src.quattro_detail;
            dst.noise_brake = src.noise_brake;
            dst.raw.nr_luma = src.raw.nr_luma;
            dst.raw.nr_luma_detail = src.raw.nr_luma_detail;
            dst.raw.nr_color = src.raw.nr_color;
            dst.raw.nr_color_detail = src.raw.nr_color_detail;
            dst.raw.false_color = src.raw.false_color;
            dst.raw.ai_denoise = src.raw.ai_denoise;
            dst.raw.foveon_noise = src.raw.foveon_noise;
            dst.raw.foveon_noise_kept = src.raw.foveon_noise_kept;
        }
    }
}

/// Strengths of the noise reduction "Extended" of Foveon photos ([`RawSettings::foveon_noise`]), 0 … 1.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FoveonNoise {
    /// colour noise
    #[serde(rename = "color")]
    pub color: f32,
    /// brightness noise
    #[serde(rename = "luma")]
    pub luma: f32,
}

impl FoveonNoise {
    /// Start values: colour noise strongly (the blotches are what the extended reduction is for), brightness very
    /// gently, 5 (texture first, the same for every ISO). The noise itself comes from the calibration of the camera at the photo's ISO
    /// ([`crate::foveon_noise_model`]), so the same values suit every ISO.
    pub const START: Self = Self { color: 0.5, luma: 0.05 };
}

fn is_false(v: &bool) -> bool {
    !*v
}

impl Bypass {
    pub fn any(&self) -> bool {
        self.basic || self.presence || self.mixer || self.grading || self.effects || self.sharpen || self.curve || self.film || self.layers || self.casts || self.skin || self.tone_eq || self.lens || self.details
            || self.white_balance || self.tone || self.highlights || self.sharpening || self.noise || self.dehaze
            || self.bw_mix || self.calibration || self.harmony || self.clarity || self.vibrance
            || self.vignette || self.grain || self.glow || self.film_grain || self.atmosphere
    }
}

/// A saved film recipe a photo's film settings came from: the user's own by its name, a built-in one by its (untranslated)
/// name from the library.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LookOrigin {
    pub name: String,
    #[serde(default, rename = "builtIn", skip_serializing_if = "std::ops::Not::not")]
    pub built_in: bool,
}

/// Kind of the grain without a film chosen (see [`Settings::grain_kind`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GrainKind {
    /// the value-noise grain of the effects (look stage)
    Digital,
    /// silver grain of the film model, black and white, no tone or colour change
    Film,
}

impl Default for GrainKind {
    fn default() -> Self {
        GrainKind::DEFAULT
    }
}

impl GrainKind {
    /// The kind of a new edit: the one place that says it (`Film` since the film grain runs on the card as well).
    pub const DEFAULT: GrainKind = GrainKind::Film;

    /// What reading infers when the stored edit has no `grain_kind`: photos that had a grain before 1.12 keep their
    /// digital grain (no silent change of the picture), the others get [`GrainKind::DEFAULT`].
    pub fn infer(grain_amount: f32) -> Self {
        if grain_amount > 0.0 { GrainKind::Digital } else { GrainKind::DEFAULT }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
pub struct Settings {
    /// Process version: which kernels render this edit ([`crate::process`]). Missing in stored edits → 1 (legacy), so
    /// they render exactly as before; new edits get [`crate::process::CURRENT`]. Left out of the JSON while legacy.
    #[serde(default = "crate::process::legacy", skip_serializing_if = "crate::process::is_legacy")]
    pub process: u8,
    /// Temporarily disabled sections
    pub bypass: Bypass,
    pub monochrome: bool,
    /// Sigma colour mode; `None` = as set in the camera
    pub color_mode: Option<String>,
    /// Profile amount (colour mode or film) 0 … 1, default 1; blends with the neutral
    /// reference, see [`crate::profile`]
    pub profile_amount: f32,
    /// Exposure in stops (−2 … +2 as in SPP, unrestricted here)
    pub exposure: f64,
    pub contrast: f64,
    pub shadow: f64,
    pub highlight: f64,
    /// Slider "Lichter zurückholen": see [`crate::highlight_return::choice`] for what a missing value means. Left out of the
    /// stored JSON while missing, so existing photos stay byte-identical.
    #[serde(rename = "highlightReturn", default, skip_serializing_if = "Option::is_none")]
    pub highlight_return: Option<crate::highlight_return::HighlightReturn>,
    /// Fill Light −2 … +2
    pub fill_light: f32,
    /// Slider "Lichter-Farbe" 0 … 1 (0.5 = as rebuilt, 0 = neutral): colour of the rebuilt highlights of Foveon photos
    /// ([`crate::highlight_rebuild`], only with the rebuild switched on). Left out of the stored JSON at its default.
    #[serde(default = "half", skip_serializing_if = "is_half")]
    pub highlight_colour: f32,
    /// Slider "Lichter-Struktur" 0 … 1 (0.5 = as rebuilt, 0 = smooth): detail of the rebuilt highlights.
    #[serde(default = "half", skip_serializing_if = "is_half")]
    pub highlight_structure: f32,
    /// Noise brake when brightening (see [`crate::lift::Brake`]); off by default (switched on by hand, costs some
    /// export time).
    #[serde(default = "NoiseBrake::off", skip_serializing_if = "NoiseBrake::is_off")]
    pub noise_brake: NoiseBrake,
    /// Dehaze −1 … +1 (0 = off), see [`crate::dehaze`]
    #[serde(skip_serializing_if = "is_zero")]
    pub dehaze: f32,
    /// Sky protection of dehaze 0 … 1 (default [`crate::dehaze::SKY_PROTECT_DEFAULT`]); left out of the JSON at the default
    #[serde(default = "sky_protect_default", skip_serializing_if = "is_sky_protect_default")]
    pub sky_protect: f32,
    /// Tone equalizer: exposure per brightness zone with an edge-preserving mask, see [`crate::tone_eq`]. Left out of
    /// the stored JSON while neutral, so existing photos stay byte-identical.
    #[serde(rename = "toneEqualizer", default, skip_serializing_if = "crate::tone_eq::ToneEq::is_default")]
    pub tone_eq: crate::tone_eq::ToneEq,
    /// Tone equalizer: show its mask instead of the image (display only, never stored; switches film and look stage off)
    #[serde(skip)]
    pub tone_eq_mask: bool,
    /// HDR rendition (gain map on export, glowing highlights in the preview): switch and headroom. Left out of the
    /// stored JSON while untouched, so existing photos stay byte-identical. See [`HdrOutput`].
    #[serde(rename = "hdr", default, skip_serializing_if = "HdrOutput::is_default")]
    pub hdr: HdrOutput,
    /// Colour chart correction (3×3 in linear Rec. 2020, measured from a photo of a ColorChecker, see
    /// [`crate::color_checker`]); part of the calibration (its switch bypasses it). Left out of the stored JSON while
    /// unset, so existing photos stay byte-identical.
    #[serde(rename = "chartCorrection", default, skip_serializing_if = "Option::is_none")]
    pub chart: Option<crate::color_checker::ChartCorrection>,
    /// Monochrome mix bottom / middle / top layer (SPP default 0.33/0.33/0.34)
    pub mix: [f32; 3],
    /// Layer mixer in colour: `m[R/G/B][bottom/middle/top layer]` instead of Sigma's
    /// colour matrix/ColorDQ; `None` = off (Sigma). Monochrome takes precedence. See [`crate::layers`].
    pub layer_matrix: Option<[[f32; 3]; 3]>,
    /// Highlight neutralisation 0 … 1 (SPP default: off)
    pub highlight_neutralize: f32,
    /// Presence: vibrance (spares already strong colours) and saturation, −1 … +1
    pub vibrance: f32,
    pub saturation: f32,
    /// Color grading: [hue in degrees, saturation 0 … 1] for shadows, midtones, highlights
    pub grade_shadows: [f32; 2],
    pub grade_midtones: [f32; 2],
    pub grade_highlights: [f32; 2],
    /// Color grading (1.8): global wheel [hue, saturation] that tints every tone; acts with process 3 or later only
    /// ([`crate::color_balance`]). Left out of the stored JSON while its strength is 0, so older edits stay identical.
    #[serde(rename = "gradeGlobal", default = "grade_global_default", skip_serializing_if = "grade_global_off")]
    pub grade_global: [f32; 2],
    /// −1 … +1: shifts the boundary between shadow and highlight toning
    pub grade_balance: f32,
    /// Color grading fine adjustment (brilliance and saturation per tonal range, transition); acts with process 2 only.
    /// Left out of the stored JSON while neutral.
    #[serde(rename = "gradeFine", default, skip_serializing_if = "GradeFine::is_default")]
    pub grade_fine: GradeFine,
    /// Matte blacks (raised black point), 0 … 0.3
    pub fade: f32,
    /// Vignette −1 (dark) … +1 (bright) and midpoint 0 … 1
    pub vignette: f32,
    pub vignette_mid: f32,
    /// Glow (1.8): soft glow of bright areas ([`crate::glow`]); stored only when it differs from the default
    #[serde(default, skip_serializing_if = "crate::glow::Glow::is_default")]
    pub glow: crate::glow::Glow,
    /// Atmosphere (1.11): fog with depth ([`crate::atmosphere`]); stored only when it differs from the default
    #[serde(default, skip_serializing_if = "crate::atmosphere::Atmosphere::is_default")]
    pub atmosphere: crate::atmosphere::Atmosphere,
    /// What a slider dragged with ⌥ shows instead of the photo (clipping, sharpening mask, glow reach …; display
    /// only, never stored, see [`crate::reveal`])
    #[serde(skip)]
    pub reveal: crate::reveal::Reveal,
    /// Colour mixer (HSL): per colour range (red, orange, yellow, green, aqua,
    /// blue, purple, magenta) [hue, saturation, luminance], each −1 … +1
    pub hsl: [[f32; 3]; 8],
    /// Colour mixer (1.8): width of each colour range, a factor on the distance to the neighbouring range centres
    /// (1 = as before, [`crate::look::HSL_WIDTH_MIN`] … [`crate::look::HSL_WIDTH_MAX`]); stored only when one differs
    #[serde(default = "hsl_width_default", skip_serializing_if = "is_hsl_width_default")]
    pub hsl_width: [f32; 8],
    /// Skin tones: hue shift −1 (rosier) … +1 (more golden) inside a fixed skin-tone region, see [`crate::skin`]
    #[serde(skip_serializing_if = "is_zero")]
    pub skin_hue: f32,
    /// Skin tones: relative saturation −1 … +1 inside the same region
    #[serde(skip_serializing_if = "is_zero")]
    pub skin_sat: f32,
    /// Colour harmony (1.8): hues pulled towards a harmony template, see [`crate::harmony`]. Left out of the stored
    /// JSON while no template is chosen, so existing photos stay byte-identical.
    #[serde(default, skip_serializing_if = "crate::harmony::Harmony::is_default")]
    pub harmony: crate::harmony::Harmony,
    /// Clarity (local contrast, −1 … +1)
    pub clarity: f32,
    /// Tone curve (point curve RGB/red/green/blue) on the output values, see [`crate::curve`]
    pub tone_curve: crate::curve::ToneCurve,
    /// Sigma's sharpness slider as in SPP, −2 … +2 in tenths (0 = SPP default, already includes
    /// Sigma's base sharpening), see [`crate::sharpness`]
    pub sigma_sharpness: f32,
    /// Additional sharpening: amount 0 … 2, radius 0.5 … 3 px, masking 0 … 1
    pub sharpen: f32,
    pub sharpen_radius: f32,
    pub sharpen_mask: f32,
    /// Sharpening method (1.8): classic unsharp mask or halo-free diffusion ([`crate::detail_sharpen`]); stored
    /// only when it differs from classic
    #[serde(skip_serializing_if = "crate::detail_sharpen::Method::is_classic")]
    pub sharpen_method: crate::detail_sharpen::Method,
    /// Noise threshold of the sharpening (1.8): 0 = off, 1 = the photo's own noise level per detail size ("Auto"), up
    /// to 3 = three times that ([`crate::detail_sharpen`]). New edits start at 1 ([`crate::detail_sharpen::NOISE_AUTO`]);
    /// a stored edit without the field reads as 0 (off), so it renders as before. Stored only when not 0.
    #[serde(default = "zero_f32", skip_serializing_if = "is_zero")]
    pub sharpen_noise: f32,
    /// Remove lens blur (1.8): 0 … 1, a deconvolution of the lens blur with the noise threshold of the sharpening
    /// ([`crate::lens_deblur`]); stored only when not 0
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lens_deblur: f32,
    /// Crop: centre x/y and width/height relative to the image size (rotated frame)
    pub crop: [f32; 4],
    /// Straighten: rotation in degrees (−45 … 45)
    pub crop_angle: f32,
    /// Perspective (transform) vertical/horizontal, −1 … +1, 0 = off;
    /// negative widens the top or left, see [`crate::geometry::Frame::persp_to_ori`]
    pub perspective_v: f32,
    pub perspective_h: f32,
    /// Guided perspective: guide lines or a quadrilateral (see [`crate::guides`]); left out of the stored JSON while
    /// empty, so older edits stay byte-identical. When set, `perspective_v`/`perspective_h` are ignored.
    #[serde(default, skip_serializing_if = "crate::guides::Guides::is_default")]
    pub perspective_guides: crate::guides::Guides,
    /// Wide-angle correction (General Pannini, per-side compression) after the perspective; left out of the stored
    /// JSON while default, see [`crate::wide_angle`]
    #[serde(default, skip_serializing_if = "crate::wide_angle::WideAngle::is_default")]
    pub wide_angle: crate::wide_angle::WideAngle,
    /// Additional rotation in 90° steps clockwise (on top of the camera orientation), 0 … 3
    pub rotate: u8,
    /// Film grain: amount 0 … 1, size 0.5 … 3, roughness 0 … 1
    pub grain_amount: f32,
    pub grain_size: f32,
    pub grain_rough: f32,
    /// Kind of the grain without a film (1.12): `Digital` = the value-noise grain above (roughness `grain_rough`),
    /// `Film` = silver grain of the film model ([`crate::free_grain`], size model `grain_model_free`). Strength and size
    /// are the two fields above for both. Not written by the derive: [`Settings`]'s `Serialize` stores it only where
    /// reading would not infer it (see [`GrainKind::infer`]), so edits stay byte for byte as before.
    #[serde(skip_serializing)]
    pub grain_kind: GrainKind,
    /// Size model of the film grain without a film: `""` = like film (coarser in the shadows), `"even"` = even
    /// ([`crate::film::GRAIN_EVEN`]). Left out of the JSON while empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub grain_model_free: String,
    /// Remove colour fringes (manual defringe): amount 0 … 1
    /// (Lightroom XMP 0 … 20) and hue range [from, to] in Lightroom XMP units 0 … 100,
    /// see [`crate::defringe`]
    pub defringe_purple_amount: f32,
    pub defringe_purple_hue: [f32; 2],
    pub defringe_green_amount: f32,
    pub defringe_green_hue: [f32; 2],
    /// SPP's own fringe correction (green/magenta hue band), taken over from files saved in
    /// SPP; off by default, see [`crate::spp_defringe`]
    #[serde(default, skip_serializing_if = "crate::spp_defringe::SppDefringe::is_off")]
    pub spp_defringe: crate::spp_defringe::SppDefringe,
    /// Lens corrections as in SPP: chromatic aberration off / lens profile / manual,
    /// profile amount 0 … 2 (default 1), red and blue −2 … 2; step 0.1 as in SPP.
    /// Acts in the SPP base (Merrill only, not in monochrome), see [`crate::lens`].
    pub ca_mode: crate::lens::CaMode,
    pub ca_profile: f32,
    pub ca_red: f32,
    pub ca_blue: f32,
    /// Legacy switch "Foveon-Detail" (until 1.5.0): `false` = own pipeline without Sigma's base/detail
    /// processing. Kept so that photos stored with it look the same; the panel now offers
    /// [`Self::detail_fine`] and [`Self::detail_structure`] instead, moving one of them switches it on again.
    pub denoise: bool,
    /// Merrill: gain of the fine band of Sigma's detail (pores, grain, residual noise), 0 … 2, 1 = Sigma's
    /// detail unchanged. Acts in the SPP base, independent of the noise sliders.
    #[serde(skip_serializing_if = "is_one")]
    pub detail_fine: f32,
    /// Merrill: gain of the structure band (eyelashes, hair, edges, skin relief), 0 … 2, 1 = unchanged.
    #[serde(skip_serializing_if = "is_one")]
    pub detail_structure: f32,
    /// Noise sliders 0 … 1 (0.5 = neutral); [`NR_OFF`] = "Off" (SPP base only: Sigma's
    /// detail without smoothing; our own noise reduction treats it as 0)
    pub nr_luma: f64,
    pub nr_chroma: f64,
    /// Merrill (SD1, DP1/2/3 Merrill): SPP slider "Banding noise" ("Frequenzrauschen"), 0 … 1 in quarter steps, 0.5 = middle
    /// (the previous behaviour). Width and softness of the column offset matching in Sigma's noise reduction; in the
    /// black and white rendering the value of the monochrome banding slider.
    #[serde(skip_serializing_if = "is_banding_default")]
    pub nr_banding: f64,
    /// Detail of the Quattro from capture ISO 400 on: seven steps −3 (soft) … 3 (strong), 0 = the camera's setting.
    /// Sets how much of the fine detail of the top layer comes back after the noise reduction, the local contrast and
    /// the sharpening of the chain ([`crate::quattro_hi`]). Missing in stored settings → 0.
    #[serde(default, skip_serializing_if = "is_zero_step")]
    pub quattro_detail: i8,
    /// Binning of the sd Quattro at high ISO (neighbouring pixels averaged, smaller output, see
    /// [`crate::quattro::binning_factor`]). Missing in stored settings → automatic.
    #[serde(default, skip_serializing_if = "Binning::is_auto")]
    pub binning: Binning,
    /// Variant of the development of a Foveon camera, set by the look "Foveon 2003" ([`RenderVariant`]).
    /// Missing in stored settings → standard.
    #[serde(default, skip_serializing_if = "RenderVariant::is_standard")]
    pub variant: RenderVariant,
    /// Sigma white balance preset; `None` = as shot
    pub white_balance: Option<String>,
    /// Eyedropper: additional channel gain (camera space) relative to the preset
    pub wb_mult: [f32; 3],
    /// Fine adjustment: temperature (− cooler / + warmer) and tint (− green / + magenta), −1 … +1
    pub wb_temp: f32,
    pub wb_tint: f32,
    pub view: View,
    /// Brightness of the sensor views in stops
    pub view_gain_ev: f32,
    /// Sensor views of a damaged Sigma file: mark estimated rows (yellow) and grey-filled rows (hatched); display only, never stored
    #[serde(skip)]
    pub view_rescue: bool,
    /// Film simulation (spektrafilm): replaces Sigma's tone curve/output, default off
    pub film: crate::film::FilmSettings,
    /// Black-and-white treatment with a black-and-white film: the film is exposed from the sensor layers as in colour
    /// ([`crate::analog`], where the camera has them) instead of from the finished grey value. Set when a film is
    /// chosen; unset in edits stored before, which keep their picture. Left out of the stored JSON while unset.
    #[serde(rename = "monoFilmFromLayers", default, skip_serializing_if = "std::ops::Not::not")]
    pub mono_film_from_layers: bool,
    /// The film recipe the film part was taken from (for the mark "changed" while the film differs from it); `None`
    /// for a film chosen by hand. Left out of the stored JSON while unset, so existing photos stay byte-identical.
    #[serde(rename = "lookOrigin", default, skip_serializing_if = "Option::is_none")]
    pub look_origin: Option<LookOrigin>,
    /// Non-Sigma RAWs only (CR2/CR3/RAF/DNG/ARW …): own sliders, see [`RawAdjust`]
    #[serde(skip_serializing_if = "RawAdjust::is_default")]
    pub raw: RawAdjust,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local: Option<masks::Document>,
    /// Spot retouching (heal/clone), see [`crate::spots`]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spots: Vec<crate::spots::Spot>,
    /// Red-eye correction, see [`crate::spots`]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub red_eyes: Vec<crate::spots::RedEye>,
    /// Removed objects (filled by an inpainting model, patch stored in the library), see [`crate::spots::Removal`]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removals: Vec<crate::spots::Removal>,
    /// Black-and-white mixer: brightness per colour range (red, orange, yellow, green, aqua, blue, violet, magenta), −1 … +1; only acts with `monochrome`
    #[serde(default, skip_serializing_if = "gray_mix_empty")]
    pub gray_mix: [f32; 8],
    /// Export only, never saved: maximum output size for JPEG/TIFF (downscales, never upscales)
    #[serde(skip)]
    pub output_size: Option<crate::export::OutputSize>,
    /// Export only, never saved: resampling filter for `output_size`
    #[serde(skip)]
    pub output_filter: crate::resize::ResizeFilter,
    /// Export only, never saved: output sharpening after scaling ([`crate::output_sharpen`])
    #[serde(skip)]
    pub output_sharpen: crate::output_sharpen::OutputSharpen,
    /// Export only, never saved: the watermark drawn into the finished pixels after scaling and sharpening
    /// ([`watermark`], `finish_output`)
    #[serde(skip)]
    pub output_watermark: Option<watermark::Prepared>,
    /// Export only, never saved: double the resolution ([`crate::upscale`], "2× hochrechnen"); `output_size` is then
    /// not applied (doubling and shrinking exclude each other)
    #[serde(skip)]
    pub output_upscale: bool,
    /// Way of computing Sigma's Merrill base for this computation, never saved: `None` = the application's choice
    /// ([`crate::spp::preferred_engine`]); `Some` for measurements and tests that need one way.
    #[serde(skip)]
    pub sigma_engine: Option<crate::spp::SppEngine>,
}

/// HDR rendition of a photo: how far its highlights may shine above SDR white on an HDR display (gain map). The
/// SDR image never changes; the HDR rendition only adds light above it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HdrOutput {
    /// switched on/off by hand; `None` = automatic: on for merged HDR photos, photos that came with an HDR gain map
    /// and – with the setting [`HdrOutput::default_on`] – every photo with light above SDR white (RAW, X3F,
    /// floating-point images); off otherwise and while a film look is active
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// "Glow": headroom in stops above SDR white, 0 … 3
    pub headroom: f32,
}

impl Default for HdrOutput {
    fn default() -> Self {
        HdrOutput { on: None, headroom: HdrOutput::DEFAULT_HEADROOM }
    }
}

/// Setting "HDR on automatically" (see [`HdrOutput::default_on`]); set by the app at start and on change.
static DEFAULT_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl HdrOutput {
    pub const DEFAULT_HEADROOM: f32 = 2.0;
    pub const MAX_HEADROOM: f32 = 3.0;
    /// Do photos with light above SDR white (every RAW including X3F, floating-point images; the caller decides, see
    /// `rawdev::export::hdr_source`) start with HDR on? Only for photos whose switch was never set by hand
    /// (`on == None`): they count as automatic like merged HDR photos. Off by default.
    pub fn default_on() -> bool {
        DEFAULT_ON.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn set_default_on(on: bool) {
        DEFAULT_ON.store(on, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    /// Is HDR on for a photo whose automatic state is `auto_source` (merged HDR, HDR gain map) and with film look
    /// `film`?
    pub fn is_on(&self, auto_source: bool, film: bool) -> bool {
        self.on.unwrap_or(auto_source && !film)
    }
    /// Headroom in stops when HDR is on and has an effect.
    pub fn effective(&self, auto_source: bool, film: bool) -> Option<f32> {
        let h = self.headroom.clamp(0.0, Self::MAX_HEADROOM);
        (self.is_on(auto_source, film) && h > 0.0).then_some(h)
    }
}

/// Noise brake when brightening with Fill Light.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoiseBrake {
    /// Signal and noise are brightened alike (previous behaviour)
    #[default]
    Off,
    /// Colour detail (colour noise) is not brightened
    Color,
    /// In addition luminance grain is brightened less
    ColorGrain,
}

impl NoiseBrake {
    pub fn off() -> Self {
        Self::Off
    }
    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }
    /// Exponents of the gain for luminance and colour detail.
    pub fn exponents(&self) -> Option<(f32, f32)> {
        match self {
            Self::Off => None,
            Self::Color => Some((1.0, 0.0)),
            Self::ColorGrain => Some((0.7, 0.0)),
        }
    }
}

/// serde default of fields whose initial value for new edits is not 0, but whose absence in a stored edit means 0.
fn zero_f32() -> f32 {
    0.0
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

fn gray_mix_empty(m: &[f32; 8]) -> bool {
    m.iter().all(|v| *v == 0.0)
}

/// Persistent result of the Lightroom mask import, independent of the image computation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaskImportReport {
    pub version: u32,
    pub total: usize,
    pub imported: usize,
    pub skipped: usize,
    /// Source data that could not be mapped (key or mask type → count).
    pub unsupported: std::collections::BTreeMap<String, usize>,
}

/// Highlight reconstruction of non-Sigma RAWs ([`RawAdjust::highlight_recovery`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HighlightRecovery {
    /// "inpaint opposed" (the standard)
    #[default]
    #[serde(rename = "standard")]
    Standard,
    /// segmentation based, for large blown areas (sky, sun, lamps)
    #[serde(rename = "segments")]
    Segments,
}

impl HighlightRecovery {
    pub fn is_standard(&self) -> bool {
        *self == Self::Standard
    }
}

/// Sliders that exist only for non-Sigma RAWs (crate `rawdev`). Shared with the other
/// fields of [`Settings`]: `exposure` (EV), `contrast`/`highlight`/`shadow`/`vibrance`/
/// `saturation`/`clarity` (−1 … +1 = Lightroom XMP value ÷ 100), HSL, tone curve, sharpening, crop,
/// effects, film and amount.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RawAdjust {
    /// White balance: "as_shot", "auto", "custom" (temperature/tint) or a preset
    /// ("daylight", "cloudy", "shade", "tungsten", "fluorescent", "flash")
    pub wb_mode: String,
    /// Kelvin and tint (Lightroom XMP scale, + magenta) for "custom"
    pub temperature: f32,
    pub tint: f32,
    /// Whites and blacks −1 … +1
    pub whites: f32,
    pub blacks: f32,
    /// Texture −1 … +1: medium detail (process 3), fine detail (process 2)
    pub texture: f32,
    /// Noise reduction, 0 … 100
    pub nr_luma: f32,
    pub nr_luma_detail: f32,
    pub nr_color: f32,
    pub nr_color_detail: f32,
    /// False colour suppression (X-Trans only), 0 … 1
    pub false_color: f32,
    /// Highlight reconstruction of the mosaic (Bayer/X-Trans): standard or for large blown areas. Not part of the
    /// process version; not written while standard, so existing photos stay byte-identical.
    #[serde(rename = "highlightRecovery", default, skip_serializing_if = "HighlightRecovery::is_standard")]
    pub highlight_recovery: HighlightRecovery,
    /// Set (by the editor) when [`Self::highlight_recovery`] acts on an interpolated RAW (linear DNG, sRAW/mRAW), which
    /// 1.7 left without reconstruction: such an edit needs `readerFormat` 3, so 1.7 recognises it as newer instead of
    /// rendering it differently. Not written while false.
    #[serde(rename = "linearHighlightRecovery", default, skip_serializing_if = "std::ops::Not::not")]
    pub linear_highlight_recovery: bool,
    /// Neural denoising (`rawdev::ai_denoise`, RawNIND): share of the denoised image, 0 = off … 1 = full; for Sigma
    /// photos after Sigma's noise reduction ([`crate::ai_denoise`], key [`SppKey::ai`]). Not written
    /// while off, so the JSON of existing photos stays byte-identical; older versions ignore the field.
    #[serde(rename = "aiDenoise", default, skip_serializing_if = "is_zero")]
    pub ai_denoise: f32,
    /// Noise reduction "Extended" of Foveon photos instead of Sigma's ([`crate::foveon_wavelet`], key
    /// [`SppKey::wavelet`]): colour and brightness strength 0 … 1. `None` = "Standard" (Sigma's sliders); not written then.
    #[serde(rename = "foveonNoise", default, skip_serializing_if = "Option::is_none")]
    pub foveon_noise: Option<FoveonNoise>,
    /// The last values of "Extended" while "Standard" is chosen, so switching back restores them (not part of the
    /// development, not in the cache key). Not written while unset.
    #[serde(rename = "foveonNoiseKept", default, skip_serializing_if = "Option::is_none")]
    pub foveon_noise_kept: Option<FoveonNoise>,
    /// Camera profile (DCP) installed locally, as its file name (resolved against the profile folders, `raw::dcp::resolve`; older settings held the full path): replaces the camera matrices and applies its HueSatMap and
    /// LookTable (`raw::dcp`). Not written while unset, so existing documents stay byte-identical.
    #[serde(rename = "cameraProfile", default, skip_serializing_if = "Option::is_none")]
    pub camera_profile: Option<String>,
    /// Calibration: hue and saturation of red, green, blue, then shadow tint (+ magenta), each −1 … +1 (Lightroom XMP value ÷ 100)
    pub calibration: [f32; 7],
    /// Upright mode from Lightroom XMP (1 Auto, 2 Level, 3 Vertical, 4 Full); applied with our own detection on first open
    /// and not saved
    #[serde(skip)]
    pub upright_from_lr: Option<u8>,
    /// Lens correction (profile): on/off, distortion and vignette 0 … 2 (1 = 100 %), lateral chromatic aberration
    pub lens: bool,
    pub lens_distortion: f32,
    pub lens_vignette: f32,
    pub lens_ca: bool,
    /// Finished images (JPEG/HEIC/TIFF): lensfun correction on/off; None = automatic (off as long as
    /// it is not clear that the camera or phone has not already corrected). Sigma X3F: distortion and vignetting from
    /// a lens profile on/off; None = on only with an assigned profile ([`Settings::lens_geo_key_at`])
    pub lens_image: Option<bool>,
    /// Manual lens corrections that act with or without a profile (sliders −100 … +100, 0 = no change; not written
    /// while 0, so the JSON of existing photos stays byte-identical): distortion (+ removes barrel distortion),
    /// lateral color of the red and the blue channel (+ pulls the channel towards the centre).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lens_manual_distortion: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lens_manual_ca_red: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lens_manual_ca_blue: f32,
    /// Assigned own lens profile `"id@version"`; `""` = explicitly none; `None` = automatic (rules, lens name).
    /// Not written while unset, so the JSON of existing photos stays byte-identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens_profile: Option<String>,
    /// Engine of the raw stage: `None` = automatic (graineo; on macOS the system RAW engine only for files graineo cannot
    /// decode), `"graineo"`, `"apple:<decoder version>"` (`"apple:8"`, `"apple:9.dng"`: the system RAW engine of macOS
    /// with that pinned version, see `rawdev::apple`). Not written while unset, so the JSON of existing photos stays
    /// byte-identical; older versions ignore the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// Profile: "" or "neutral" = neutral development, otherwise look name ("x100v/provia"). The camera look of the
    /// shot's picture style is only offered, never applied automatically (before 13.11.2026 "" meant it).
    /// Old look names of graineo 1.0 are translated on loading ([`legacy_names::looks`]).
    #[serde(deserialize_with = "legacy_names::looks::deserialize_look")]
    pub look: String,
    /// Display name and package are kept even if the film profile is missing.
    #[serde(rename = "lookName")]
    pub look_name: String,
    #[serde(rename = "lookPackage")]
    pub look_package: String,
    /// Initial values came from Lightroom (notice in Develop)
    pub from_lightroom: bool,
    /// Kept in the sidecar together with the editable masks.
    #[serde(rename = "lightroomMasks", skip_serializing_if = "Option::is_none")]
    pub lightroom_masks: Option<MaskImportReport>,
}

impl Default for RawAdjust {
    fn default() -> Self {
        Self {
            wb_mode: "as_shot".into(),
            temperature: 5500.0,
            tint: 0.0,
            whites: 0.0,
            blacks: 0.0,
            texture: 0.0,
            nr_luma: 0.0,
            nr_luma_detail: 50.0,
            nr_color: 25.0,
            nr_color_detail: 50.0,
            false_color: 0.6,
            highlight_recovery: HighlightRecovery::Standard,
            linear_highlight_recovery: false,
            ai_denoise: 0.0,
            foveon_noise: None,
            foveon_noise_kept: None,
            camera_profile: None,
            calibration: [0.0; 7],
            upright_from_lr: None,
            lens: true,
            lens_distortion: 1.0,
            lens_vignette: 1.0,
            lens_ca: true,
            lens_image: None,
            lens_manual_distortion: 0.0,
            lens_manual_ca_red: 0.0,
            lens_manual_ca_blue: 0.0,
            lens_profile: None,
            engine: None,
            look: String::new(),
            look_name: String::new(),
            look_package: String::new(),
            from_lightroom: false,
            lightroom_masks: None,
        }
    }
}

impl RawAdjust {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Stored settings of graineo 1.0 use old key names: every load goes through here and translates them once
/// ([`legacy_names::settings_keys`]); writing uses the current keys only.
impl<'de> serde::Deserialize<'de> for Settings {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
        legacy_names::settings_keys::upgrade_develop(&mut v);
        presence_from_basic(&mut v);
        grain_kind_from_amount(&mut v);
        // the inherent function generated by `remote = "Self"` (no loop back into this impl)
        Settings::deserialize(v).map_err(serde::de::Error::custom)
    }
}

/// A stored edit without `grain_kind` (written before 1.12, or by [`Settings`]'s `Serialize` where reading infers it)
/// gets the kind [`GrainKind::infer`] names: the one place that reads old grain values.
fn grain_kind_from_amount(v: &mut serde_json::Value) {
    let Some(o) = v.as_object_mut() else { return };
    if o.contains_key("grain_kind") {
        return;
    }
    let amount = o.get("grain_amount").and_then(serde_json::Value::as_f64).unwrap_or(0.0) as f32;
    let kind = match GrainKind::infer(amount) {
        GrainKind::Digital => "digital",
        GrainKind::Film => "film",
    };
    o.insert("grain_kind".into(), kind.into());
}

/// Presence (clarity, vibrance, saturation, texture) belonged to the basic settings until 1.7 and was switched off
/// with them. A state stored before presence had a switch of its own (`bypass` without `presence`) keeps that: presence
/// is off exactly when the basic settings were, so an old edit looks the same in the library, in XMP, in presets and
/// when pasted.
fn presence_from_basic(v: &mut serde_json::Value) {
    if let Some(b) = v.get_mut("bypass").and_then(serde_json::Value::as_object_mut) {
        if !b.contains_key("presence") {
            let basic = b.get("basic").and_then(serde_json::Value::as_bool).unwrap_or(false);
            b.insert("presence".into(), serde_json::Value::Bool(basic));
        }
    }
}

/// Highest `readerFormat` this version understands and writes. 1.6 refuses to overwrite a stored edit whose
/// `readerFormat` is above 1, 1.7 one above 2; so an older version never replaces a newer edit by its own reading of it.
/// 2 = fields of 1.7, 3 = fields of 1.8 (halo-free sharpening, noise threshold, glow, lens deblur), 4 = fields of 1.11
/// (atmosphere), 5 = fields of 1.12 (film grain without a film).
pub const READER_FORMAT: u64 = 6;

impl Settings {
    /// graineo's start values of a finished image (JPEG, HEIC/HEIF, TIFF, PNG …) on top of these settings: neutral, the
    /// photo looks as the file (Lightroom, Capture One and RawTherapee start there as
    /// well) – it is developed already, by the camera, the phone or a RAW program. What differs from the RAW defaults:
    /// no noise reduction (luminance, colour), no false-colour suppression and no lens profile correction (both had no
    /// effect on finished images already: demosaic only, and the lens switch of finished images is off by default),
    /// so that sliders and photo agree. Everything else of [`Settings::default`] is neutral already (sharpening,
    /// clarity, texture, dehaze, vignette, grain 0; white balance as shot; no look or camera profile). The one place for
    /// it: the app's start values, resets and slider defaults (`camera_defaults` in the app) and the Lightroom fallback.
    pub fn finished_start(mut self) -> Settings {
        self.raw.nr_luma = 0.0;
        self.raw.nr_color = 0.0;
        self.raw.false_color = 0.0;
        self.raw.lens = false;
        self.raw.lens_ca = false;
        self
    }
    /// Does the stored edit need [`READER_FORMAT`]? Process 2 or a field new in 1.7 away from its default (colour
    /// grading fine adjustment, wide-angle correction, highlight reconstruction mode, the section switches of 1.7, a
    /// presence switch that differs from the basic one). Edits without them are stored exactly as before.
    pub fn needs_reader_format(&self) -> bool {
        let b = &self.bypass;
        self.process > crate::process::LEGACY
            || !GradeFine::is_default(&self.grade_fine)
            || !self.wide_angle.is_default()
            || !self.raw.highlight_recovery.is_standard()
            || self.needs_reader_format_18()
            || b.presence != b.basic
            || b.skin
            || b.tone_eq
            || b.lens
            || b.details
            || b.white_balance
            || b.tone
            || b.highlights
            || b.sharpening
            || b.noise
            || b.dehaze
            || b.bw_mix
            || b.calibration
    }

    /// Whether the sharpening section differs from `d` (its "changed" mark). The noise threshold only counts while it
    /// acts (sharpening or lens deblur on): an edit stored before 1.8 reads it as 0 instead of the new default "Auto",
    /// and without sharpening that difference changes nothing in the image.
    pub fn sharpening_differs(&self, d: &Settings) -> bool {
        let noise_acts = self.sharpen > 0.0 || self.lens_deblur > 0.0;
        self.sharpen != d.sharpen
            || self.sigma_sharpness != d.sigma_sharpness
            || self.sharpen_radius != d.sharpen_radius
            || self.sharpen_mask != d.sharpen_mask
            || self.sharpen_method != d.sharpen_method
            || (noise_acts && self.sharpen_noise != d.sharpen_noise)
            || self.lens_deblur != d.lens_deblur
    }

    /// Fields of 1.8 away from their default: 1.7 would render them differently (it knows neither the halo-free
    /// method nor the noise threshold nor the reconstruction of interpolated RAWs), so such edits carry `readerFormat` 3.
    pub fn needs_reader_format_18(&self) -> bool {
        // halo-free/threshold only matter with sharpening; without it 1.7 may keep such an edit
        (self.sharpen > 0.0 && (!self.sharpen_method.is_classic() || self.sharpen_noise != 0.0))
            || !self.harmony.is_default()
            || self.bypass.harmony
            || self.bypass.clarity
            || self.bypass.vibrance
            || !self.glow.is_default()
            || self.lens_deblur != 0.0
            || self.local.as_ref().is_some_and(|d| d.layers.iter().any(|l| l.adjustments.skin_smooth != 0.0 || l.adjustments.skin_pores != 0.0))
            || (self.raw.linear_highlight_recovery && !self.raw.highlight_recovery.is_standard())
            || !is_hsl_width_default(&self.hsl_width)
            || self.process >= crate::process::V18
            || self.chart.is_some()
    }

    /// Fields of 1.11 away from their default (atmosphere and its section switch, the recipe a photo came from, the
    /// "film grain off" switch): 1.10 does not know them and would write the edit back without them, so such edits
    /// carry `readerFormat` 4 (1.10 then keeps the stored edit and shows the starting values instead of overwriting it).
    pub fn needs_reader_format_111(&self) -> bool {
        !self.atmosphere.is_default() || self.bypass.atmosphere || self.look_origin.is_some() || self.bypass.film_grain
    }

    /// The film grain without a film (1.12): 1.11 does not know it and would show the digital grain instead, and write
    /// the edit back without the kind, so such edits carry `readerFormat` 5.
    pub fn needs_reader_format_112(&self) -> bool {
        self.grain_kind == GrainKind::Film && self.grain_amount > 0.0
    }

    /// `readerFormat` stored with this edit: none (old edit), 2 (fields of 1.7), 3 (fields of 1.8), 4 (fields of 1.11),
    /// 5 (fields of 1.12) or 6 (the slider "Lichter zurückholen" of 1.12.3, which 1.12 would drop).
    pub fn reader_format(&self) -> Option<u64> {
        if self.highlight_return.is_some() {
            Some(6)
        } else if self.needs_reader_format_112() {
            Some(5)
        } else if self.needs_reader_format_111() {
            Some(4)
        } else if self.needs_reader_format_18() {
            Some(3)
        } else if self.needs_reader_format() {
            Some(2)
        } else {
            None
        }
    }
}

impl serde::Serialize for Settings {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let reader_format = self.reader_format();
        // the grain kind only where reading would not infer it from the amount
        let grain_kind = (self.grain_kind != GrainKind::infer(self.grain_amount)).then_some(self.grain_kind);
        if reader_format.is_none() && grain_kind.is_none() {
            return Settings::serialize(self, s);
        }
        // the inherent function generated by `remote = "Self"`, behind `readerFormat`
        struct Plain<'a>(&'a Settings);
        impl serde::Serialize for Plain<'_> {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                Settings::serialize(self.0, s)
            }
        }
        #[derive(Serialize)]
        struct Stamped<'a> {
            #[serde(rename = "readerFormat", skip_serializing_if = "Option::is_none")]
            reader_format: Option<u64>,
            #[serde(flatten)]
            settings: Plain<'a>,
            #[serde(skip_serializing_if = "Option::is_none")]
            grain_kind: Option<GrainKind>,
        }
        Stamped { reader_format, settings: Plain(self), grain_kind }.serialize(s)
    }
}

#[cfg(test)]
mod reader_format_tests {
    use super::*;

    /// Old edits (no field of 1.7) are stored without `readerFormat`, byte for byte as before; process 2 or a new
    /// field adds it, and it reads back to the same settings.
    #[test]
    fn linear_highlight_recovery_needs_reader_format_3() {
        // a 1.7 edit (process 2; new edits of 1.8 are process 3 and carry 3 anyway)
        let mut s = Settings { process: crate::process::MODERN, ..Settings::default() };
        s.raw.highlight_recovery = HighlightRecovery::Segments;
        assert_eq!(s.reader_format(), Some(2), "mosaic RAW: 1.7 renders it the same");
        s.raw.linear_highlight_recovery = true;
        assert_eq!(s.reader_format(), Some(3));
        assert!(serde_json::to_string(&s).unwrap().contains("linearHighlightRecovery"));
        s.raw.highlight_recovery = HighlightRecovery::Standard;
        assert!(!s.needs_reader_format_18(), "standard on a linear RAW is unchanged from 1.7");
        let d = Settings::default();
        assert!(!serde_json::to_string(&d).unwrap().contains("linearHighlightRecovery"));
    }

    #[test]
    fn reader_format_only_for_new_fields() {
        let old: Settings = serde_json::from_str(r#"{"exposure":0.5,"bypass":{"basic":true}}"#).unwrap();
        assert_eq!(old.process, crate::process::LEGACY);
        let j = serde_json::to_string(&old).unwrap();
        assert!(!j.contains("readerFormat"), "{j}");
        let mut new = old.clone();
        for change in 0..5 {
            new = old.clone();
            match change {
                0 => new.process = crate::process::MODERN,
                1 => new.grade_fine.transition = 0.3,
                2 => new.raw.highlight_recovery = HighlightRecovery::Segments,
                3 => new.bypass.tone_eq = true,
                _ => new.bypass.presence = false,
            }
            let j = serde_json::to_string(&new).unwrap();
            assert!(j.starts_with(r#"{"readerFormat":2,"#), "{change}: {j}");
            let back: Settings = serde_json::from_str(&j).unwrap();
            assert_eq!(back, new, "{change}");
        }
        assert!(serde_json::to_value(&new).unwrap()["readerFormat"] == 2);
        // fields of 1.8: readerFormat 3, so 1.7 (which reads up to 2) never overwrites them
        for change in 0..9 {
            let mut n18 = Settings { sharpen: 0.5, ..new.clone() };
            match change {
                7 => n18.glow.amount = 0.4,
                8 => n18.lens_deblur = 0.5,
                5 => n18.process = crate::process::CURRENT,
                0 => n18.sharpen_method = crate::detail_sharpen::Method::HaloFree,
                1 => n18.sharpen_noise = 1.0,
                2 => n18.harmony.kind = crate::harmony::Kind::Triad,
                4 => n18.hsl_width[5] = 0.5,
                6 => {
                    // "Haut glätten" in a mask
                    let a = masks::Adjustments { skin_smooth: 0.5, skin_pores: 0.5, ..Default::default() };
                    let l = masks::Layer::new(masks::Mask::Radial { center: [0.5, 0.5], radii: [0.2, 0.2], angle: 0.0, feather: 0.5 }, a);
                    n18.local = Some(masks::Document { version: 4, layers: vec![l] });
                }
                _ => n18.bypass.harmony = true,
            }
            let j = serde_json::to_string(&n18).unwrap();
            assert!(j.starts_with(r#"{"readerFormat":3,"#), "{change}: {j}");
            assert_eq!(serde_json::from_str::<Settings>(&j).unwrap(), n18);
        }
        let j = serde_json::to_string(&old).unwrap();
        assert!(!j.contains("hsl_width"), "{j}");
        assert!(!j.contains("sharpenMethod") && !j.contains("sharpenNoise") && !j.contains("sharpen_noise") && !j.contains("sharpen_method"), "{j}");
        assert!(!j.contains("harmony"), "{j}");
        assert!(!j.contains("glow") && !j.contains("lens_deblur"), "{j}");
        // an old edit without the field stays off; a new edit starts at "Auto"
        assert_eq!((old.sharpen_noise, Settings::default().sharpen_noise), (0.0, crate::detail_sharpen::NOISE_AUTO));
        // ... and its sharpening section does not show as changed; the stored value stays 0
        let d = Settings::default();
        assert!(!old.sharpening_differs(&d));
        assert_eq!(old.sharpen_noise, 0.0);
        assert!(Settings { sharpen: 0.5, ..old.clone() }.sharpening_differs(&d));
        assert!(Settings { lens_deblur: 0.5, ..old.clone() }.sharpening_differs(&d));
        let on = Settings { sharpen: 0.5, ..d.clone() };
        assert!(Settings { sharpen_noise: 0.0, ..on.clone() }.sharpening_differs(&on));
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            process: crate::process::CURRENT,
            bypass: Bypass::default(),
            monochrome: false,
            color_mode: None,
            profile_amount: 1.0,
            exposure: 0.0,
            contrast: 0.0,
            shadow: 0.0,
            highlight: 0.0,
            highlight_return: None,
            fill_light: 0.0,
            highlight_colour: 0.5,
            highlight_structure: 0.5,
            dehaze: 0.0,
            sky_protect: crate::dehaze::SKY_PROTECT_DEFAULT,
            tone_eq: crate::tone_eq::ToneEq::default(),
            tone_eq_mask: false,
            hdr: HdrOutput::default(),
            chart: None,
            noise_brake: NoiseBrake::Off,
            mix: [0.33, 0.33, 0.34],
            layer_matrix: None,
            highlight_neutralize: 0.0,
            vibrance: 0.0,
            saturation: 0.0,
            grade_shadows: [220.0, 0.0],
            grade_midtones: [40.0, 0.0],
            grade_highlights: [45.0, 0.0],
            grade_global: grade_global_default(),
            grade_balance: 0.0,
            grade_fine: GradeFine::default(),
            fade: 0.0,
            vignette: 0.0,
            vignette_mid: 0.5,
            glow: crate::glow::Glow::default(),
            atmosphere: crate::atmosphere::Atmosphere::default(),
            reveal: crate::reveal::Reveal::Off,
            hsl: [[0.0; 3]; 8],
            hsl_width: hsl_width_default(),
            skin_hue: 0.0,
            skin_sat: 0.0,
            harmony: crate::harmony::Harmony::default(),
            clarity: 0.0,
            tone_curve: crate::curve::ToneCurve::default(),
            sigma_sharpness: 0.0,
            sharpen: 0.0,
            sharpen_radius: 1.0,
            sharpen_mask: 0.0,
            sharpen_method: crate::detail_sharpen::Method::Classic,
            sharpen_noise: crate::detail_sharpen::NOISE_AUTO,
            lens_deblur: 0.0,
            crop: [0.5, 0.5, 1.0, 1.0],
            crop_angle: 0.0,
            perspective_v: 0.0,
            perspective_h: 0.0,
            perspective_guides: Default::default(),
            wide_angle: Default::default(),
            rotate: 0,
            grain_amount: 0.0,
            grain_size: 1.0,
            grain_rough: 0.5,
            grain_kind: GrainKind::DEFAULT,
            grain_model_free: String::new(),
            defringe_purple_amount: 0.0,
            defringe_purple_hue: [30.0, 70.0],
            defringe_green_amount: 0.0,
            defringe_green_hue: [40.0, 60.0],
            spp_defringe: crate::spp_defringe::SppDefringe::default(),
            ca_mode: crate::lens::CaMode::Off,
            ca_profile: 1.0,
            ca_red: 0.0,
            ca_blue: 0.0,
            denoise: true,
            detail_fine: 1.0,
            detail_structure: 1.0,
            nr_luma: 0.5,
            nr_chroma: 0.5,
            nr_banding: 0.5,
            quattro_detail: 0,
            binning: Binning::Auto,
            variant: RenderVariant::Standard,
            white_balance: None,
            wb_mult: [1.0; 3],
            wb_temp: 0.0,
            wb_tint: 0.0,
            view: View::Developed,
            view_gain_ev: 1.0,
            view_rescue: false,
            film: crate::film::FilmSettings::default(),
            mono_film_from_layers: false,
            look_origin: None,
            raw: RawAdjust::default(),
            local: None,
            spots: Vec::new(),
            red_eyes: Vec::new(),
            removals: Vec::new(),
            gray_mix: [0.0; 8],
            output_size: None,
            output_filter: Default::default(),
            output_sharpen: Default::default(),
            output_watermark: None,
            output_upscale: false,
            sigma_engine: None,
        }
    }
}

impl Settings {
    /// Linear scene rendering selected ([`LINEAR_MODE`]; black and white keeps its own curve).
    pub fn is_linear(&self) -> bool {
        !self.monochrome && self.color_mode.as_deref() == Some(LINEAR_MODE)
    }
}

/// Default settings, shared (for resetting single fields without building a whole new `Settings`).
fn default_settings() -> &'static Settings {
    static D: std::sync::OnceLock<Settings> = std::sync::OnceLock::new();
    D.get_or_init(Settings::default)
}

/// Key of the own pipeline's linear image ([`Settings::own_key`]): noise steps and the lens profile correction.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnKey {
    pub nr: Option<(u8, u8)>,
    pub lens: Option<crate::lens::GeoKey>,
}

impl Settings {
    /// The settings actually in effect: disabled sections reset to default.
    pub fn effective(&self) -> std::borrow::Cow<'_, Settings> {
        // with a film chosen the film carries the grain: the effects grain (no control shown then) does not act
        let film_grain_owns = self.film.is_active() && self.grain_amount != 0.0;
        let return_shown = crate::reveal::of_return(self) && self.film.is_active();
        if !self.bypass.any() && !self.tone_eq_mask && !film_grain_owns && !return_shown {
            return std::borrow::Cow::Borrowed(self);
        }
        let d = Settings::default();
        let b = self.bypass;
        let mut s = self.clone();
        if film_grain_owns {
            s.grain_amount = d.grain_amount;
        }
        // the tone equalizer mask is shown as it is: no film over it (the look stage skips itself)
        if self.tone_eq_mask {
            s.film.active = false;
        }
        if b.basic {
            s.wb_temp = d.wb_temp;
            s.wb_tint = d.wb_tint;
            s.exposure = d.exposure;
            s.contrast = d.contrast;
            s.highlight = d.highlight;
            s.shadow = d.shadow;
            s.highlight_return = d.highlight_return;
            s.fill_light = d.fill_light;
            s.highlight_colour = d.highlight_colour;
            s.highlight_structure = d.highlight_structure;
        }
        if b.presence {
            s.vibrance = d.vibrance;
            s.saturation = d.saturation;
            s.clarity = d.clarity;
            s.raw.texture = d.raw.texture;
        }
        if b.clarity {
            s.clarity = d.clarity;
            s.raw.texture = d.raw.texture;
        }
        if b.vibrance {
            s.vibrance = d.vibrance;
            s.saturation = d.saturation;
        }
        if b.casts {
            s.highlight_neutralize = d.highlight_neutralize;
        }
        if b.mixer {
            s.hsl = d.hsl;
            s.hsl_width = d.hsl_width;
        }
        if b.curve {
            s.tone_curve = d.tone_curve.clone();
        }
        if b.grading {
            s.grade_shadows = d.grade_shadows;
            s.grade_midtones = d.grade_midtones;
            s.grade_highlights = d.grade_highlights;
            s.grade_global = d.grade_global;
            s.grade_balance = d.grade_balance;
        }
        if b.effects {
            s.vignette = d.vignette;
            s.grain_amount = d.grain_amount;
            s.fade = d.fade;
            s.glow = d.glow;
        }
        // the groups of "Effekte" switched off on their own: their strength at neutral (size, midpoint, roughness
        // then act on nothing)
        if b.vignette {
            s.vignette = d.vignette;
        }
        if b.grain {
            s.grain_amount = d.grain_amount;
        }
        if b.glow {
            s.glow = d.glow;
        }
        if b.atmosphere {
            s.atmosphere = d.atmosphere.clone();
        }
        if b.film_grain {
            s.film.grain = 0.0;
        }
        if b.sharpen {
            s.sharpen = d.sharpen;
            s.sigma_sharpness = d.sigma_sharpness;
        }
        if b.film {
            s.film.active = false;
        }
        // the picture of "Lichter zurückholen" is shown as it is too, but looks at what the film is exposed with
        if return_shown && s.film.is_active() {
            s.film.active = false;
            s.reveal = crate::reveal::Reveal::HighlightReturn { film: true };
        }
        if b.layers {
            s.layer_matrix = None;
        }
        if b.skin {
            s.skin_hue = d.skin_hue;
            s.skin_sat = d.skin_sat;
        }
        if b.harmony {
            s.harmony = d.harmony;
        }
        if b.tone_eq {
            s.tone_eq = d.tone_eq.clone();
            s.tone_eq_mask = false;
        }
        if b.lens {
            // switched off = no lens correction at all (not "back to the defaults", which for other cameras means the
            // automatic profile): no profile of any source (own, Adobe, camera data, lensfun), no Sigma colour-fringe
            // correction, no fringe removal, no manual sliders. Switched on again, the stored values act as before.
            s.ca_mode = crate::lens::CaMode::Off;
            s.defringe_purple_amount = 0.0;
            s.defringe_green_amount = 0.0;
            s.raw.lens = false;
            s.raw.lens_image = Some(false);
            s.raw.lens_manual_distortion = 0.0;
            s.raw.lens_manual_ca_red = 0.0;
            s.raw.lens_manual_ca_blue = 0.0;
        }
        if b.details {
            s.sharpen = d.sharpen;
            s.sharpen_radius = d.sharpen_radius;
            s.sharpen_mask = d.sharpen_mask;
            s.sharpen_method = d.sharpen_method;
            s.sharpen_noise = d.sharpen_noise;
            s.lens_deblur = d.lens_deblur;
            s.sigma_sharpness = d.sigma_sharpness;
            // `denoise` ("Foveon detail") stays: it chooses the rendering path (Sigma's base or the own pipeline), and
            // switching the section off must neither change the path nor add noise reduction
            s.detail_fine = d.detail_fine;
            s.detail_structure = d.detail_structure;
            s.nr_luma = d.nr_luma;
            s.nr_chroma = d.nr_chroma;
            s.nr_banding = d.nr_banding;
            s.quattro_detail = d.quattro_detail;
            s.raw.nr_luma = d.raw.nr_luma;
            s.raw.nr_luma_detail = d.raw.nr_luma_detail;
            s.raw.nr_color = d.raw.nr_color;
            s.raw.nr_color_detail = d.raw.nr_color_detail;
            s.raw.false_color = d.raw.false_color;
            s.raw.ai_denoise = d.raw.ai_denoise;
            s.raw.foveon_noise = d.raw.foveon_noise;
        }
        // section switches of the reordered tray (1.7), in addition to the older fields above
        if b.white_balance {
            s.wb_temp = d.wb_temp;
            s.wb_tint = d.wb_tint;
            s.white_balance = d.white_balance.clone();
            s.wb_mult = d.wb_mult;
            s.raw.wb_mode = d.raw.wb_mode.clone();
        }
        if b.tone {
            s.exposure = d.exposure;
            s.contrast = d.contrast;
            s.highlight = d.highlight;
            s.shadow = d.shadow;
            s.highlight_return = d.highlight_return;
            s.fill_light = d.fill_light;
            s.raw.whites = d.raw.whites;
            s.raw.blacks = d.raw.blacks;
        }
        if b.highlights {
            s.highlight_neutralize = d.highlight_neutralize;
            s.highlight_colour = d.highlight_colour;
            s.highlight_structure = d.highlight_structure;
            s.raw.highlight_recovery = d.raw.highlight_recovery;
            s.raw.linear_highlight_recovery = d.raw.linear_highlight_recovery;
        }
        if b.sharpening {
            s.sharpen = d.sharpen;
            s.sharpen_radius = d.sharpen_radius;
            s.sharpen_mask = d.sharpen_mask;
            s.sharpen_method = d.sharpen_method;
            s.sharpen_noise = d.sharpen_noise;
            s.lens_deblur = d.lens_deblur;
            s.sigma_sharpness = d.sigma_sharpness;
        }
        if b.noise {
            // as with `details`: `denoise` stays (it chooses the rendering path)
            s.detail_fine = d.detail_fine;
            s.detail_structure = d.detail_structure;
            s.nr_luma = d.nr_luma;
            s.nr_chroma = d.nr_chroma;
            s.nr_banding = d.nr_banding;
            s.quattro_detail = d.quattro_detail;
            s.noise_brake = d.noise_brake;
            s.raw.nr_luma = d.raw.nr_luma;
            s.raw.nr_luma_detail = d.raw.nr_luma_detail;
            s.raw.nr_color = d.raw.nr_color;
            s.raw.nr_color_detail = d.raw.nr_color_detail;
            s.raw.false_color = d.raw.false_color;
            s.raw.ai_denoise = d.raw.ai_denoise;
            s.raw.foveon_noise = d.raw.foveon_noise;
        }
        if b.dehaze {
            s.dehaze = d.dehaze;
            s.sky_protect = d.sky_protect;
        }
        if b.bw_mix {
            s.mix = d.mix;
            s.gray_mix = d.gray_mix;
        }
        if b.calibration {
            s.raw.calibration = d.raw.calibration;
            s.chart = None;
        }
        s.bypass = Bypass::default();
        std::borrow::Cow::Owned(s)
    }

    /// White balance unchanged (as shot)?
    pub fn wb_is_default(&self) -> bool {
        self.white_balance.is_none() && self.wb_mult == [1.0; 3] && self.wb_temp == 0.0 && self.wb_tint == 0.0
    }

    pub fn normalized_mix(&self) -> [f32; 3] {
        let s: f32 = self.mix.iter().sum();
        // A sum near 0 (e.g. old, contradictory slider values) would tip the image into black or white
        if s < 0.1 {
            [1.0 / 3.0; 3]
        } else {
            self.mix.map(|m| m / s)
        }
    }

    /// Key of the SPP base: colour mode and steps −1 ("Off") and 0…4 of the noise sliders. If it changes,
    /// the base must be recomputed (Sigma's noise reduction depends on both).
    pub fn spp_key(&self, path: &std::path::Path) -> SppKey {
        self.spp_key_at(path, crate::quattro::is_prepared_cached(path))
    }

    /// [`Self::spp_key`] for a known camera class: the key the base of the photo at `path` is built with, a default
    /// lens rule for its camera resolved. Every check whether a base fits settings must use this (with the photo's
    /// path), never [`Self::spp_key_class`], which cannot resolve rules.
    pub fn spp_key_at(&self, path: &std::path::Path, prepared: bool) -> SppKey {
        let mut k = self.spp_key_class(prepared);
        k.lens = self.lens_geo_key_at(path);
        // (the photo is shown without the stage then; outputs report the failure, `rawdev::ai_denoise::ensure_sigma`)
        if k.ai > 0 && crate::ai_denoise::failed(path) {
            k.ai = 0;
        }
        // only the Classic chain has variants: a variant stored for another camera class never makes another base
        if prepared && !crate::quattro::is_classic_cached(path) {
            k.variant = RenderVariant::Standard;
        }
        k
    }

    /// Is a black-and-white photo's film exposed from the layers, if the camera has them ([`crate::analog::applies`])?
    /// Its base then has to be the colour one: the grey base no longer holds the layers.
    pub fn mono_film_wants_layers(&self) -> bool {
        self.mono_film_from_layers && crate::reveal::with_its_film(self).film.is_active() && self.film.layer_exposure && crate::film::stock(&self.film.stock).is_some_and(|f| f.monochrome)
    }

    /// Strength in percent of the neural denoising these settings ask for on a Foveon photo, whether or not the network
    /// is installed (0: not at all; colour only, not together with the extended noise reduction).
    pub fn sigma_ai_asked(&self, prepared: bool) -> u8 {
        if self.monochrome && (prepared || !self.effective().mono_film_wants_layers()) {
            return 0;
        }
        let raw = if self.bypass.details || self.bypass.noise { &default_settings().raw } else { &self.raw };
        if raw.foveon_noise.is_some() { 0 } else { (raw.ai_denoise.clamp(0.0, 1.0) * 100.0).round() as u8 }
    }

    /// [`Self::spp_key`] for a known camera class (`prepared`: Quattro or Classic, otherwise Merrill), without the
    /// photo: the lens part only from the photo's own assignment (no default rule). Section switches are applied
    /// field by field (what [`Self::effective`] would give), without copying the settings.
    pub fn spp_key_class(&self, prepared: bool) -> SppKey {
        if self.monochrome && !prepared && self.effective().mono_film_wants_layers() {
            return Settings { monochrome: false, ..self.clone() }.spp_key_class(prepared);
        }
        let b = self.bypass;
        let d = default_settings();
        let det = if b.details || b.noise { d } else { self };
        let mono = self.monochrome;
        let step = |v: f64| (v.clamp(NR_OFF, 1.0) * 4.0).round() as i8;
        // neural denoising after Sigma's noise reduction (every Foveon generation), colour only; the extended reduction
        // and it exclude each other (the network is trained on noise, not on an already denoised base): the extended one
        // wins, the interface hides the other
        let ai = if mono || !crate::ai_denoise::installed() { 0 } else { self.sigma_ai_asked(prepared) };
        let pct = |v: f32| (v.clamp(0.0, 2.0) * 100.0).round() as u8;
        let wavelet = if mono { None } else { det.raw.foveon_noise.map(|f| [f.color, f.luma].map(|v| (v.clamp(0.0, 1.0) * 100.0).round() as u8)) };
        let (hc, hs) = if b.basic || b.highlights { (d.highlight_colour, d.highlight_structure) } else { (self.highlight_colour, self.highlight_structure) };
        // lens section off: no CA correction, no lens profile (see `effective`)
        let ca = if b.lens { crate::lens::CaKey::default() } else { self.ca_key() };
        let lens = if b.lens { None } else { self.lens_geo_key() };
        SppKey { texture: [pct(det.detail_fine), pct(det.detail_structure)], mode: matrix_mode(self.color_mode.as_deref()).map(str::to_string), nr: if wavelet.is_some() { crate::foveon_wavelet::BASE_NR_KEY } else { (step(det.nr_luma), step(det.nr_chroma)) }, banding: (det.nr_banding.clamp(0.0, 1.0) * 4.0).round() as u8, detail: det.quattro_detail.clamp(-QUATTRO_DETAIL_RANGE, QUATTRO_DETAIL_RANGE), ca, mono, mono_mix: if mono { crate::mono::key_mix(if b.bw_mix { d.normalized_mix() } else { self.normalized_mix() }) } else { [0; 3] }, prepared, binning: self.binning, variant: self.variant, ai, wavelet, highlight: if crate::highlight_rebuild::enabled_for(prepared) && !mono { HighlightSliders::new(hc, hs) } else { HighlightSliders::default() }, lens, engine: self.sigma_engine.unwrap_or_else(crate::spp::preferred_engine) }
            .for_class(prepared)
    }

    /// Key of the own (fast) pipeline's linear image ([`crate::Session::linear`], [`crate::session::Preview::developed_at`]):
    /// noise reduction and the lens profile correction in effect for the photo at `path`.
    pub fn own_key(&self, path: &std::path::Path) -> OwnKey {
        let nr = if self.bypass.details || self.bypass.noise {
            let d = default_settings();
            self.denoise.then(|| ((d.nr_luma * 4.0).round() as u8, (d.nr_chroma * 4.0).round() as u8))
        } else {
            self.denoise_key()
        };
        OwnKey { nr, lens: self.lens_geo_key_at(path) }
    }

    /// Distortion and vignetting of a Foveon photo from a lens profile ([`SppKey::lens`]): off unless switched on
    /// (`raw.lens_image`) or a profile was assigned to this photo; the strengths and lateral colour as for other
    /// cameras. Without the photo, a default rule is not seen ([`Self::lens_geo_key_at`]).
    pub fn lens_geo_key(&self) -> Option<crate::lens::GeoKey> {
        self.lens_geo_key_with(self.raw.lens_profile.clone())
    }

    /// [`Self::lens_geo_key`] for the photo at `path`: a default rule for its camera and lens counts like an assigned
    /// profile (resolved here, so a changed rule changes the key and the base follows). `None` with the lens section
    /// switched off. Reads the file only when a rule for Sigma cameras exists and the photo has no own assignment
    /// (cached per file; see [`crate::lens::foveon_lens`]).
    pub fn lens_geo_key_at(&self, path: &std::path::Path) -> Option<crate::lens::GeoKey> {
        let r = &self.raw;
        if self.bypass.lens || r.lens_image == Some(false) {
            return None;
        }
        let pin = match (&r.lens_profile, lensprof::assign::any_rule_for_maker("SIGMA")) {
            (Some(p), _) => Some(p.clone()),
            (None, false) => None,
            (None, true) => crate::lens::foveon_lens(path).and_then(|id| lensprof::assign::rule_for("SIGMA", &id.model, id.lens.as_deref())),
        };
        self.lens_geo_key_with(pin)
    }

    /// Can [`Self::lens_geo_key_at`] answer without reading the photo (no rule could apply, or camera and lens are
    /// cached)? On the UI thread the answer is otherwise provisional until the background lookup is done.
    pub fn lens_key_ready(&self, path: &std::path::Path) -> bool {
        let r = &self.raw;
        self.bypass.lens || r.lens_image == Some(false) || r.lens_profile.is_some() || !lensprof::assign::any_rule_for_maker("SIGMA") || crate::lens::foveon_lens_cached(path).is_some()
    }

    fn lens_geo_key_with(&self, pin: Option<String>) -> Option<crate::lens::GeoKey> {
        let r = &self.raw;
        let on = r.lens_image.unwrap_or_else(|| pin.as_deref().is_some_and(|p| !p.is_empty()));
        let pct = |v: f32| (v.clamp(0.0, 2.0) * 100.0).round() as u16;
        let key = crate::lens::GeoKey { pin, distortion: pct(r.lens_distortion), vignette: pct(r.lens_vignette), ca: r.lens_ca };
        (on && (key.distortion > 0 || key.vignette > 0 || key.ca)).then_some(key)
    }

    /// CA correction for the base; none in monochrome (same as SPP).
    pub fn ca_key(&self) -> crate::lens::CaKey {
        use crate::lens::{CaKey, CaMode};
        let tenth = |v: f32, lo: f32, hi: f32| (v.clamp(lo, hi) * 10.0).round() as i8;
        if self.monochrome || self.ca_mode == CaMode::Off {
            return CaKey::default();
        }
        let manual = self.ca_mode == CaMode::Manual;
        CaKey {
            mode: self.ca_mode,
            profile: if manual { 0 } else { tenth(self.ca_profile, 0.0, 2.0) },
            red: if manual { tenth(self.ca_red, -2.0, 2.0) } else { 0 },
            blue: if manual { tenth(self.ca_blue, -2.0, 2.0) } else { 0 },
        }
    }

    /// Key of the noise reduction; if it changes, denoising must be redone.
    pub fn denoise_key(&self) -> Option<(u8, u8)> {
        self.denoise.then(|| ((self.nr_luma * 4.0).round() as u8, (self.nr_chroma * 4.0).round() as u8))
    }
}

#[cfg(test)]
mod ai_denoise_settings_tests {
    use super::*;

    /// Off is not written (existing photos stay byte-identical); a missing field loads as off; a value survives.
    #[test]
    fn ai_denoise_json() {
        let mut s = Settings::default();
        s.raw.nr_luma = 10.0;
        let t = serde_json::to_string(&s).unwrap();
        assert!(!t.contains("aiDenoise"), "{t}");
        assert_eq!(serde_json::from_str::<Settings>(&t).unwrap().raw.ai_denoise, 0.0);
        assert_eq!(serde_json::from_str::<Settings>(r#"{"raw":{"nr_luma":10.0}}"#).unwrap().raw.ai_denoise, 0.0);
        s.raw.ai_denoise = 0.8;
        let t = serde_json::to_string(&s).unwrap();
        assert!(t.contains("\"aiDenoise\":0.8"), "{t}");
        assert_eq!(serde_json::from_str::<Settings>(&t).unwrap().raw.ai_denoise, 0.8);
        assert!(!RawAdjust { ai_denoise: 0.5, ..Default::default() }.is_default());
    }
}

#[cfg(test)]
mod tone_eq_settings_tests {
    use super::*;

    /// Stored as `toneEqualizer` only when set; old JSON loads neutral; the mask switch is never stored.
    #[test]
    fn tone_eq_json() {
        let d = serde_json::to_string(&Settings::default()).unwrap();
        assert!(!d.contains("toneEqualizer"));
        let mut s = Settings::default();
        s.tone_eq.zones[2] = 0.5;
        s.tone_eq_mask = true;
        let t = serde_json::to_string(&s).unwrap();
        assert!(t.contains("\"toneEqualizer\":{\"amount\":0.0,\"zones\":[0.0,0.0,0.5,"), "{t}");
        let back: Settings = serde_json::from_str(&t).unwrap();
        assert_eq!(back.tone_eq, s.tone_eq);
        assert!(!back.tone_eq_mask);
        assert_eq!(serde_json::from_str::<Settings>("{}").unwrap().tone_eq, crate::tone_eq::ToneEq::default());
        // showing the mask switches the film off for the display
        let mut f = Settings { tone_eq_mask: true, ..Settings::default() };
        f.film.active = true;
        assert!(!f.effective().film.active);
    }
}

#[cfg(test)]
mod bypass_tests {
    use super::*;

    /// The "Colour casts" switch resets exactly its slider; old sidecars without the field load unchanged.
    #[test]
    fn casts_bypass() {
        let s = Settings { highlight_neutralize: 0.4, dehaze: 0.3, fill_light: 0.5, ..Settings::default() };
        assert!(matches!(s.effective(), std::borrow::Cow::Borrowed(_)));
        let off = Settings { bypass: Bypass { casts: true, ..Bypass::default() }, ..s.clone() };
        let e = off.effective();
        assert_eq!(e.highlight_neutralize, 0.0);
        assert_eq!((e.dehaze, e.fill_light), (0.3, 0.5));
        let basic = Settings { bypass: Bypass { basic: true, ..Bypass::default() }, ..s.clone() };
        assert_eq!(basic.effective().highlight_neutralize, 0.4);
        let old: Bypass = serde_json::from_str(r#"{"basic":true,"curve":false}"#).unwrap();
        assert_eq!(old, Bypass { basic: true, ..Bypass::default() });
    }

    /// Skin tones, tone equalizer, lens corrections and details get the switch of the other
    /// sections. Switched off, exactly their values act as default; switched on they are left out of the stored JSON
    /// (existing photos stay byte-identical) and read back.
    #[test]
    fn new_section_switches() {
        let mut s = Settings { skin_hue: 0.5, skin_sat: -0.3, sharpen: 0.8, nr_luma: 1.0, defringe_purple_amount: 0.5, ca_mode: crate::lens::CaMode::Manual, ca_red: 1.0, exposure: 0.7, ..Settings::default() };
        s.tone_eq.amount = 1.0;
        s.raw.lens_image = Some(true);
        s.raw.lens_profile = Some("lensfun:Sigma 18-35mm f/1.8 DC HSM [A]".into());
        assert!(!serde_json::to_string(&s.bypass).unwrap().contains("skin"));
        let d = Settings::default();
        let off = Settings { bypass: Bypass { skin: true, tone_eq: true, lens: true, details: true, ..Bypass::default() }, ..s.clone() };
        let e = off.effective();
        assert_eq!((e.skin_hue, e.skin_sat), (0.0, 0.0));
        assert_eq!(e.tone_eq, d.tone_eq);
        assert_eq!((e.sharpen, e.nr_luma), (d.sharpen, d.nr_luma));
        assert_eq!((e.defringe_purple_amount, e.ca_mode), (0.0, crate::lens::CaMode::Off));
        assert_eq!((e.raw.lens, e.raw.lens_image), (false, Some(false)), "off means no correction, not the automatic profile");
        assert_eq!(e.exposure, 0.7, "other sections untouched");
        // the base key follows what is in effect: no lens profile, default noise steps, no CA
        assert!(s.spp_key_class(false).lens.is_some());
        let k = off.spp_key_class(false);
        assert_eq!(k, d.spp_key_class(false));
        // on again: exactly the stored corrections act as before
        let on = Settings { bypass: Bypass::default(), ..off.clone() };
        assert_eq!(*on.effective(), s);
        // each switch alone
        let skin = Settings { bypass: Bypass { skin: true, ..Bypass::default() }, ..s.clone() };
        assert_eq!(skin.effective().sharpen, 0.8);
        let json = serde_json::to_string(&off.bypass).unwrap();
        assert!(json.contains(r#""skin":true"#) && json.contains(r#""toneEqualizer":true"#) && json.contains(r#""lens":true"#) && json.contains(r#""details":true"#), "{json}");
        assert_eq!(serde_json::from_str::<Bypass>(&json).unwrap(), off.bypass);
    }

    /// 1.11: with a film chosen only the film grain acts; the effects grain stays stored, without a film it acts again.
    #[test]
    fn film_owns_the_grain() {
        let mut s = Settings { grain_amount: 0.4, ..Settings::default() };
        assert!(matches!(s.effective(), std::borrow::Cow::Borrowed(_)), "without a film unchanged");
        s.film.active = true;
        s.film.stock = "kodak_portra_400".into();
        if !s.film.is_active() {
            return;
        }
        assert_eq!(s.effective().grain_amount, 0.0);
        assert_eq!(s.effective().film.grain, s.film.grain, "the film grain stays");
        assert_eq!(s.grain_amount, 0.4, "the stored value is kept");
    }

    /// The groups of "Effekte" have switches of their own; while on they are left out of the
    /// JSON (edits stay byte-identical), each switches off only its group.
    #[test]
    fn effect_group_switches() {
        let mut s = Settings { vignette: -0.4, vignette_mid: 0.3, grain_amount: 0.5, fade: 0.1, ..Settings::default() };
        s.glow.amount = 0.6;
        let d = Settings::default();
        assert_eq!(serde_json::to_string(&s.bypass).unwrap(), serde_json::to_string(&Bypass::default()).unwrap());
        assert!(matches!(s.effective(), std::borrow::Cow::Borrowed(_)), "all on: nothing changes");
        let v = Settings { bypass: Bypass { vignette: true, ..Bypass::default() }, ..s.clone() };
        let e = v.effective();
        assert_eq!((e.vignette, e.grain_amount, e.glow.amount, e.fade), (d.vignette, 0.5, 0.6, 0.1));
        let g = Settings { bypass: Bypass { grain: true, glow: true, ..Bypass::default() }, ..s.clone() };
        let e = g.effective();
        assert_eq!((e.vignette, e.grain_amount, e.glow, e.fade), (-0.4, d.grain_amount, d.glow, 0.1));
        let json = serde_json::to_string(&g.bypass).unwrap();
        assert_eq!(serde_json::from_str::<Bypass>(&json).unwrap(), g.bypass, "{json}");
        assert_eq!(serde_json::from_str::<Bypass>("{}").unwrap(), Bypass::default(), "old edits read as all on");
    }

    /// 1.7 (reordered Edit tray): the new switch fields are left out of the JSON while on, so edits stored without
    /// them read back unchanged and render exactly as before; each switches off exactly its section.
    #[test]
    fn reordered_tray_switch_fields() {
        let mut s = Settings { wb_temp: 0.2, wb_tint: -0.1, white_balance: Some("Shade".into()), exposure: 0.4, fill_light: 0.3, highlight_neutralize: 0.5, highlight_colour: 0.8, sharpen: 0.7, sigma_sharpness: 1.0, nr_luma: 1.0, detail_fine: 1.3, dehaze: 0.4, clarity: 0.2, noise_brake: crate::NoiseBrake::Color, ..Settings::default() };
        s.raw.wb_mode = "daylight".into();
        s.raw.whites = 0.2;
        s.raw.highlight_recovery = crate::HighlightRecovery::Segments;
        s.raw.nr_luma = 30.0;
        let json = serde_json::to_string(&s).unwrap();
        for k in ["whiteBalance", "\"tone\"", "\"highlights\"", "sharpening", "\"noise\"", "\"dehaze\":true"] {
            assert!(!json.contains(k), "{k} in {json}");
        }
        // an older stored edit (no new fields): the same settings, rendered unchanged
        let old: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(old, s);
        assert!(matches!(old.effective(), std::borrow::Cow::Borrowed(_)));
        let d = Settings::default();
        let one = |b: Bypass| Settings { bypass: b, ..s.clone() }.effective().into_owned();
        let e = one(Bypass { white_balance: true, ..Bypass::default() });
        assert_eq!((e.wb_temp, e.wb_tint, e.white_balance.clone(), e.raw.wb_mode.clone()), (0.0, 0.0, None, d.raw.wb_mode.clone()));
        assert_eq!((e.exposure, e.highlight_colour), (0.4, 0.8), "tone and highlights untouched");
        let e = one(Bypass { tone: true, ..Bypass::default() });
        assert_eq!((e.exposure, e.fill_light, e.raw.whites, e.wb_temp), (0.0, 0.0, 0.0, 0.2));
        let e = one(Bypass { highlights: true, ..Bypass::default() });
        assert_eq!((e.highlight_neutralize, e.highlight_colour, e.raw.highlight_recovery), (0.0, d.highlight_colour, d.raw.highlight_recovery));
        let e = one(Bypass { sharpening: true, ..Bypass::default() });
        assert_eq!((e.sharpen, e.sigma_sharpness, e.nr_luma), (0.0, 0.0, 1.0));
        let e = one(Bypass { noise: true, ..Bypass::default() });
        assert_eq!((e.nr_luma, e.detail_fine, e.raw.nr_luma, e.noise_brake, e.sharpen), (d.nr_luma, d.detail_fine, d.raw.nr_luma, d.noise_brake, 0.7));
        // the base key follows the settings in effect for the new fields as well
        for b in [Bypass { highlights: true, ..Bypass::default() }, Bypass { noise: true, ..Bypass::default() }] {
            let x = Settings { bypass: b, ..s.clone() };
            assert_eq!(x.spp_key_class(false), x.effective().spp_key_class(false));
            let p = std::path::Path::new("/nowhere/d.X3F");
            assert_eq!(x.own_key(p).nr, x.effective().own_key(p).nr);
        }
        // written and read back
        let all = Bypass { white_balance: true, tone: true, highlights: true, sharpening: true, noise: true, dehaze: true, ..Bypass::default() };
        let j = serde_json::to_string(&all).unwrap();
        assert_eq!(serde_json::from_str::<Bypass>(&j).unwrap(), all);
    }

    /// Switches of the black & white mix (Sigma `mix`, other cameras `gray_mix`) and the calibration: left out of the JSON while on (older edits read and render unchanged), off acts like neutral.
    #[test]
    fn bw_mix_and_calibration_switches() {
        let mut s = Settings { monochrome: true, mix: [0.6, 0.3, 0.1], ..Settings::default() };
        s.gray_mix[5] = -0.4;
        s.raw.calibration = [0.1, 0.2, 0.0, -0.1, 0.0, 0.0, 0.3];
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("bwMix") && !json.contains("\"calibration\":true") && !json.contains("\"calibration\":false"), "{json}");
        let old: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(old, s);
        assert_eq!(serde_json::to_string(&old).unwrap(), json, "byte-identical");
        assert!(matches!(old.effective(), std::borrow::Cow::Borrowed(_)));
        let d = Settings::default();
        let off = Settings { bypass: Bypass { bw_mix: true, ..Bypass::default() }, ..s.clone() };
        let neutral = Settings { mix: d.mix, gray_mix: d.gray_mix, ..s.clone() };
        assert_eq!(*off.effective(), Settings { bypass: off.bypass, ..neutral.clone() }.effective().into_owned());
        assert_eq!((off.effective().mix, off.effective().gray_mix, off.effective().raw.calibration), (d.mix, d.gray_mix, s.raw.calibration));
        // the Sigma base key (layer mix of black & white) follows the settings in effect
        assert_eq!(off.spp_key_class(false), off.effective().spp_key_class(false));
        assert_eq!(off.spp_key_class(false), neutral.spp_key_class(false));
        let cal = Settings { bypass: Bypass { calibration: true, ..Bypass::default() }, ..s.clone() };
        assert_eq!((cal.effective().raw.calibration, cal.effective().mix), (d.raw.calibration, s.mix));
        let both = Bypass { bw_mix: true, calibration: true, ..Bypass::default() };
        let j = serde_json::to_string(&both).unwrap();
        assert!(j.contains("\"bwMix\":true") && j.contains("\"calibration\":true"));
        assert_eq!(serde_json::from_str::<Bypass>(&j).unwrap(), both);
    }

    /// A section shows "off" when an older or a new field switches it off; switching it on converts an older field
    /// into the new ones only where the rest of the image stays exactly the same.
    #[test]
    fn switching_sections_keeps_the_rest_of_the_image() {
        let base = Settings { wb_temp: 0.2, exposure: 0.4, sharpen: 0.7, nr_luma: 1.0, ..Settings::default() };
        // older "basic" off: white balance and tone show off
        let mut s = Settings { bypass: Bypass { basic: true, ..Bypass::default() }, ..base.clone() };
        assert!(s.bypass.off(Section::WhiteBalance) && s.bypass.off(Section::Tone));
        let before = s.effective().into_owned();
        s.set_section_off(Section::WhiteBalance, false);
        assert!(!s.bypass.off(Section::WhiteBalance) && s.bypass.off(Section::Tone), "tone stays off");
        assert_eq!((s.bypass.basic, s.bypass.tone), (false, true));
        let after = s.effective().into_owned();
        assert_eq!((after.exposure, after.wb_temp), (before.exposure, 0.2), "only the white balance came back");
        // "basic" also switched the highlight colour off: with a value there the conversion would change the image,
        // so the older field stays and the section remains off
        let mut s = Settings { highlight_colour: 0.9, bypass: Bypass { basic: true, ..Bypass::default() }, ..base.clone() };
        let before = s.effective().into_owned();
        s.set_section_off(Section::Tone, false);
        assert!(s.bypass.basic && s.bypass.off(Section::Tone));
        assert_eq!(*s.effective(), before);
        // older "details" off: sharpening on again keeps the noise off
        let mut s = Settings { bypass: Bypass { details: true, ..Bypass::default() }, ..base.clone() };
        s.set_section_off(Section::Sharpening, false);
        assert_eq!((s.bypass.details, s.bypass.noise, s.bypass.off(Section::Sharpening)), (false, true, false));
        let e = s.effective();
        assert_eq!((e.sharpen, e.nr_luma), (0.7, Settings::default().nr_luma));
        // off and on again with only new fields: back to the start, nothing left over
        let mut s = base.clone();
        for sec in [Section::WhiteBalance, Section::Tone, Section::Presence, Section::Highlights, Section::Sharpening, Section::Noise] {
            s.set_section_off(sec, true);
            assert!(s.bypass.off(sec));
            s.set_section_off(sec, false);
            assert!(!s.bypass.off(sec));
        }
        assert_eq!(s, base);
    }

    /// Presence switch and dehaze: an edit stored with presence off keeps dehaze acting (as it always
    /// did); switched off in 1.7 the presence switch also switches dehaze off, on again both act.
    #[test]
    fn presence_switch_and_dehaze() {
        let s = Settings { dehaze: 0.5, clarity: 0.3, ..Settings::default() };
        let old: Settings = serde_json::from_str(&serde_json::to_string(&Settings { bypass: Bypass { presence: true, ..Bypass::default() }, ..s.clone() }).unwrap()).unwrap();
        assert!(old.bypass.off(Section::Presence));
        assert_eq!((old.effective().dehaze, old.effective().clarity), (0.5, 0.0), "old edits unchanged");
        let mut new = s.clone();
        new.set_section_off(Section::Presence, true);
        assert_eq!((new.effective().dehaze, new.effective().clarity), (0.0, 0.3), "clarity is in Details since 1.8");
        new.set_section_off(Section::Presence, false);
        assert_eq!(*new.effective(), s);
        // the 1.7 field covers both sections: presence on again leaves clarity off (now by its own field)
        let mut o = old.clone();
        o.set_section_off(Section::Presence, false);
        assert_eq!((o.bypass.presence, o.bypass.clarity, o.bypass.off(Section::Presence), o.bypass.off(Section::Sharpening)), (false, true, false, true));
        assert_eq!((o.effective().dehaze, o.effective().clarity), (0.5, 0.0));
        o.set_section_off(Section::Sharpening, false);
        assert_eq!(*o.effective(), s);
    }

    /// Clarity and texture moved from "Präsenz" to "Details" (1.8): the Details switch covers them with the
    /// sharpening, the presence switch no longer does. An edit stored with the presence field of 1.7 renders as before
    /// and shows both sections off; switching Details on converts the field without changing the rest of the image.
    #[test]
    fn details_switch_covers_clarity_and_texture() {
        let mut s = Settings { clarity: 0.4, vibrance: 0.3, sharpen: 0.8, ..Settings::default() };
        s.raw.texture = 0.25;
        // new switches: each section only its own sliders
        let mut d = s.clone();
        d.set_section_off(Section::Sharpening, true);
        let e = d.effective();
        assert_eq!((e.clarity, e.raw.texture, e.sharpen, e.vibrance), (0.0, 0.0, 0.0, 0.3));
        assert!(!d.bypass.off(Section::Presence));
        let mut p = s.clone();
        p.set_section_off(Section::Presence, true);
        let e = p.effective();
        assert_eq!((e.clarity, e.raw.texture, e.sharpen, e.vibrance), (0.4, 0.25, 0.8, 0.0));
        assert!(!p.bypass.off(Section::Sharpening));
        // stored by 1.7 with presence off: same picture as then (clarity, texture, vibrance off; sharpening acts)
        let old: Settings = serde_json::from_str(r#"{"clarity":0.4,"vibrance":0.3,"sharpen":0.8,"raw":{"texture":0.25},"bypass":{"presence":true}}"#).unwrap();
        let e = old.effective();
        assert_eq!((e.clarity, e.raw.texture, e.sharpen, e.vibrance), (0.0, 0.0, 0.8, 0.0));
        assert!(old.bypass.off(Section::Presence) && old.bypass.off(Section::Sharpening));
        assert_eq!(old.reader_format(), Some(2), "unchanged edits keep the format of 1.7");
        let split = Settings { bypass: old.bypass.split_presence(), ..old.clone() };
        assert_eq!(*split.effective(), *old.effective(), "the split is exact");
        // Details on: clarity and texture come back, vibrance stays off by its own field
        let mut o = old.clone();
        o.set_section_off(Section::Sharpening, false);
        assert_eq!((o.bypass.presence, o.bypass.vibrance, o.bypass.off(Section::Sharpening), o.bypass.off(Section::Presence)), (false, true, false, true));
        let e = o.effective();
        assert_eq!((e.clarity, e.raw.texture, e.sharpen, e.vibrance), (0.4, 0.25, 0.8, 0.0));
        // the new fields need 1.8 to read them
        assert!(serde_json::to_string(&o).unwrap().starts_with(r#"{"readerFormat":3,"#));
        let back: Settings = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(back, o);
    }

    /// The base key with section switches is computed field by field; it must equal the key of the
    /// settings in effect for every switch, including "Basic" (the highlight sliders are part of the key).
    #[test]
    fn base_key_follows_effective_without_copy() {
        let mut s = Settings { nr_luma: 1.0, nr_chroma: -0.5, detail_fine: 1.4, detail_structure: 0.6, quattro_detail: 2, highlight_colour: 0.4, highlight_structure: -0.3, ca_mode: crate::lens::CaMode::Manual, ca_red: 1.0, ..Settings::default() };
        s.raw.lens_image = Some(true);
        s.raw.lens_profile = Some("lensfun:X".into());
        s.raw.ai_denoise = 0.5;
        let combos = [(false, false, false), (true, false, false), (false, true, false), (false, false, true), (true, true, true)];
        for (basic, lens, details) in combos {
            let b = Settings { bypass: Bypass { basic, lens, details, ..Bypass::default() }, ..s.clone() };
            for prepared in [false, true] {
                assert_eq!(b.spp_key_class(prepared), b.effective().spp_key_class(prepared), "basic {basic} lens {lens} details {details} prepared {prepared}");
                let p = std::path::Path::new("/nowhere/a.X3F");
                assert_eq!(b.spp_key_at(p, prepared), b.effective().spp_key_at(p, prepared));
            }
        }
    }

    /// "Details" off never changes the rendering path ("Foveon detail" on or off stays as it is) and adds no
    /// noise reduction; the app's `uses_spp` (raw settings) and the renderer (settings in effect) agree.
    #[test]
    fn details_off_keeps_the_path() {
        for denoise in [false, true] {
            let s = Settings { denoise, nr_luma: 1.0, bypass: Bypass { details: true, ..Bypass::default() }, ..Settings::default() };
            let e = s.effective();
            assert_eq!(e.denoise, denoise);
            assert_eq!(crate::Session::uses_spp(&s), crate::Session::uses_spp(&e));
            let p = std::path::Path::new("/nowhere/b.X3F");
            assert_eq!(s.own_key(p).nr, e.denoise_key(), "own pipeline: no noise reduction with Foveon detail off");
        }
    }

    /// The own pipeline corrects with exactly the lens key of Sigma's base (same geometry on every path).
    #[test]
    fn own_pipeline_has_the_base_lens_key() {
        let p = std::path::Path::new("/nowhere/c.X3F");
        let mut s = Settings::default();
        assert_eq!(s.own_key(p).lens, None);
        s.raw.lens_profile = Some("lensfun:X".into());
        assert!(s.own_key(p).lens.is_some());
        assert_eq!(s.own_key(p).lens, s.spp_key(p).lens);
        s.raw.lens_distortion = 0.5;
        assert_eq!(s.own_key(p).lens, s.spp_key(p).lens);
        s.bypass.lens = true;
        assert_eq!((s.own_key(p).lens, s.spp_key(p).lens), (None, None), "section off: no correction anywhere");
    }

    /// Foveon lens profile: off by default (Sigma photos stay bit-identical), on when switched on or a profile is
    /// assigned to the photo, never with the switch explicitly off.
    #[test]
    fn foveon_lens_key_is_off_unless_asked_for() {
        let mut s = Settings::default();
        assert_eq!(s.lens_geo_key(), None);
        assert_eq!(s.spp_key_class(false).lens, None);
        s.raw.lens_profile = Some("lensfun:X".into());
        assert_eq!(s.lens_geo_key().map(|k| (k.distortion, k.vignette)), Some((100, 100)));
        s.raw.lens_image = Some(false);
        assert_eq!(s.lens_geo_key(), None);
        s.raw.lens_profile = None;
        s.raw.lens_image = Some(true);
        assert!(s.lens_geo_key().is_some_and(|k| k.pin.is_none()));
        s.raw.lens_profile = Some(String::new());
        s.raw.lens_image = None;
        assert_eq!(s.lens_geo_key(), None, "explicitly no profile");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The recipe of origin and "film grain off" are fields of 1.11: 1.10 would drop them when it saves the photo again,
    /// so they raise the reader format; a photo without them keeps the format it always had.
    #[test]
    fn look_origin_and_film_grain_off_raise_the_reader_format() {
        let plain = Settings { exposure: 0.3, process: crate::process::LEGACY, ..Settings::default() };
        assert_eq!(plain.reader_format(), None);
        assert!(!serde_json::to_string(&plain).unwrap().contains("readerFormat"));
        let origin = Settings { look_origin: Some(LookOrigin { name: "Mein Look".into(), built_in: false }), ..plain.clone() };
        assert_eq!(origin.reader_format(), Some(4));
        assert!(serde_json::to_string(&origin).unwrap().starts_with(r#"{"readerFormat":4,"#));
        let mut grain_off = plain.clone();
        grain_off.bypass.film_grain = true;
        assert_eq!(grain_off.reader_format(), Some(4));
        // a 1.8 field stays at 3 without them
        let mut n18 = plain;
        n18.glow.amount = 0.4;
        assert_eq!(n18.reader_format(), Some(3));
    }

    #[test]
    fn look_origin_is_optional_and_roundtrips() {
        // settings stored before the field existed load without it, and stay byte-identical when written again
        let old = Settings::default();
        let json = serde_json::to_string(&old).unwrap();
        assert!(!json.contains("lookOrigin"));
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap().look_origin, None);
        let s = Settings { look_origin: Some(LookOrigin { name: "Mein Look".into(), built_in: false }), ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.look_origin, s.look_origin);
        let b = Settings { look_origin: Some(LookOrigin { name: "Portra".into(), built_in: true }), ..Settings::default() };
        assert!(serde_json::to_string(&b).unwrap().contains("\"builtIn\":true"));
    }
    use super::*;

    /// The base key follows monochrome (grey base), and every switch that changes the base
    /// changes the key.
    #[test]
    fn spp_key_follows_monochrome() {
        let colour = Settings::default();
        let mono = Settings { monochrome: true, ..Settings::default() };
        assert!(!colour.spp_key_class(false).mono);
        assert!(mono.spp_key_class(false).mono);
        assert_ne!(mono.spp_key_class(false), colour.spp_key_class(false));
        // settings of earlier versions with the field `methods` still load
        let old: Settings = serde_json::from_str(r#"{"methods":{"defects":"own"}}"#).unwrap();
        assert_eq!(old.spp_key_class(false), colour.spp_key_class(false));
        // Quattro/Classic: black and white and CA do not touch the base
        let q = Settings { ca_mode: crate::lens::CaMode::Manual, ca_red: 1.0, ..mono.clone() };
        assert_eq!(q.spp_key_class(true), colour.spp_key_class(true));
        assert_ne!(colour.spp_key_class(true), colour.spp_key_class(false), "keys of different classes never match");
        // monochrome drops CA from the key (as in SPP)
        let m2 = Settings { ca_mode: crate::lens::CaMode::Manual, ca_red: 1.0, ..mono.clone() };
        assert_eq!(m2.spp_key_class(false), mono.spp_key_class(false));
    }
}

#[cfg(test)]
mod binning_settings_tests {
    use super::*;

    #[test]
    fn binning_missing_means_auto_and_off_round_trips() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.binning, Binning::Auto);
        let off = Settings { binning: Binning::Off, ..Settings::default() };
        let text = serde_json::to_string(&off).unwrap();
        assert!(text.contains("\"binning\":\"off\""));
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap().binning, Binning::Off);
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("binning"));
        // key: only the Quattro/Classic class carries it
        assert_eq!(off.spp_key_class(true).binning, Binning::Off);
        assert_eq!(off.spp_key_class(false).binning, Binning::Auto);
        assert_eq!(serde_json::from_str::<Settings>("{\"binning\":\"on\"}").unwrap().binning, Binning::On);
    }

    #[test]
    fn detail_step_is_stored_only_away_from_the_middle_and_keys_the_quattro_base() {
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("quattro_detail"));
        let strong = Settings { quattro_detail: 2, ..Settings::default() };
        let text = serde_json::to_string(&strong).unwrap();
        assert!(text.contains("\"quattro_detail\":2"));
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap().quattro_detail, 2);
        assert_eq!(serde_json::from_str::<Settings>("{}").unwrap().quattro_detail, 0);
        assert_eq!(strong.spp_key_class(true).detail, 2);
        assert!(!strong.spp_key_class(true).neutral_noise());
        assert_eq!(strong.spp_key_class(false).detail, 0, "Merrill has no such step");
        assert_eq!(Settings { quattro_detail: 9, ..Settings::default() }.spp_key_class(true).detail, QUATTRO_DETAIL_RANGE);
    }
}

#[cfg(test)]
mod lens_profile_tests {
    use super::*;

    #[test]
    fn engine_is_written_only_when_set() {
        // existing photos stay byte-identical: no field while automatic
        let plain = serde_json::to_string(&Settings::default()).unwrap();
        assert!(!plain.contains("\"engine\""), "{plain}");
        let s = Settings { raw: RawAdjust { engine: Some("apple:8".into()), ..RawAdjust::default() }, ..Settings::default() };
        let j = serde_json::to_string(&s).unwrap();
        assert!(j.contains("\"engine\":\"apple:8\""), "{j}");
        let back: Settings = serde_json::from_str(&j).unwrap();
        assert_eq!(back.raw.engine.as_deref(), Some("apple:8"));
        // a document without the field (older versions) reads as automatic
        let old: Settings = serde_json::from_str(&plain).unwrap();
        assert_eq!(old.raw.engine, None);
        assert_eq!(serde_json::to_string(&old).unwrap(), plain);
    }

    #[test]
    fn settings_json_unchanged_without_lens_profile() {
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("lens_profile"));
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("lens_manual"));
        let s = Settings { raw: RawAdjust { lens_profile: Some("3fa9c0d1e2b4@2".into()), ..RawAdjust::default() }, ..Settings::default() };
        let t = serde_json::to_string(&s).unwrap();
        assert!(t.contains("\"lens_profile\":\"3fa9c0d1e2b4@2\""));
        assert_eq!(serde_json::from_str::<Settings>(&t).unwrap().raw.lens_profile.as_deref(), Some("3fa9c0d1e2b4@2"));
        assert_eq!(serde_json::from_str::<Settings>("{}").unwrap().raw.lens_profile, None);
    }
}

#[cfg(test)]
mod texture_key_tests {
    use super::*;

    #[test]
    fn detail_bands_reach_every_colour_base() {
        let d = Settings::default();
        assert_eq!(d.spp_key_class(false).texture, TEXTURE_NEUTRAL);
        let p = Settings { detail_fine: 0.3, detail_structure: 1.2, ..Settings::default() };
        assert_eq!(p.spp_key_class(false).texture, [30, 120]);
        assert_eq!(p.spp_key_class(true).texture, [30, 120]);
        assert_eq!(Settings { monochrome: true, ..p.clone() }.spp_key_class(true).texture, TEXTURE_NEUTRAL);
        assert_eq!(Settings { monochrome: true, ..p.clone() }.spp_key_class(false).texture, TEXTURE_NEUTRAL);
        // stored settings without the fields load as Sigma's detail; defaults are not written
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!((old.detail_fine, old.detail_structure), (1.0, 1.0));
        assert!(!serde_json::to_string(&d).unwrap().contains("detail_fine"));
    }
}

/// Serde form of [`crate::spp::SppEngine`] (defined in the pipeline crate, which has no serde): the engine interface
/// sends it inside [`SppKey`].
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(remote = "crate::spp::SppEngine")]
enum SppEngineDef {
    Reference,
    Fast,
}

#[cfg(test)]
mod variant_settings_tests {
    use super::*;

    #[test]
    fn variant_missing_means_standard_and_round_trips() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.variant, RenderVariant::Standard);
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("variant"));
        let s = Settings { variant: RenderVariant::Foveon2003, ..Settings::default() };
        let text = serde_json::to_string(&s).unwrap();
        assert!(text.contains("\"variant\":\"foveon2003\""), "{text}");
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap().variant, RenderVariant::Foveon2003);
    }

    /// The look "Foveon 2003" with its intensity is stored and read back (library / XMP), and a value written under the
    /// earlier name of the variant still reads.
    #[test]
    fn variant_with_intensity_round_trips_and_the_earlier_name_reads() {
        let s = Settings { variant: RenderVariant::Foveon2003, profile_amount: 0.4, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!((back.variant, back.profile_amount), (RenderVariant::Foveon2003, 0.4));
        let old: Settings = serde_json::from_str(r#"{"variant":"classic2003"}"#).unwrap();
        assert_eq!(old.variant, RenderVariant::Foveon2003);
    }

    /// The variant is part of the base key of the prepared classes, so a base of one variant is never taken for the
    /// other; Merrill ignores it.
    #[test]
    fn variant_is_part_of_the_base_key() {
        let a = Settings::default();
        let b = Settings { variant: RenderVariant::Foveon2003, ..Settings::default() };
        assert_ne!(a.spp_key_class(true), b.spp_key_class(true));
        assert_eq!(a.spp_key_class(true), a.clone().spp_key_class(true));
        assert_eq!(b.spp_key_class(true).variant, RenderVariant::Foveon2003);
        assert_eq!(a.spp_key_class(false), b.spp_key_class(false));
        assert_eq!(b.spp_key_class(false).variant, RenderVariant::Standard);
        // a base of the standard does not stand in for the variant's own base (but the engine may show it meanwhile)
        assert_ne!(develop_hash(&a.spp_key_class(true)), develop_hash(&b.spp_key_class(true)));
    }

    /// The look "Foveon 2003" of Merrill and Quattro only touches the output stage: whatever the variant or the intensity
    /// (`profile_amount`), the key of their base and its hash stay what they were on a photo without the look (the disk-cache text of
    /// the key: `diskcache` tests). So the hover preview of the look, a click on it and a change of its intensity never ask
    /// for another base. (A path that is no Classic file stands for Merrill and Quattro here.)
    #[test]
    fn the_slim_look_of_merrill_and_quattro_leaves_the_base_key_alone() {
        let path = std::path::Path::new("/nowhere/not-classic.X3F");
        for prepared in [false, true] {
            let plain = Settings::default().spp_key_at(path, prepared);
            for look in [
                Settings { variant: RenderVariant::Foveon2003, ..Settings::default() },
                Settings { variant: RenderVariant::Foveon2003, profile_amount: 0.3, ..Settings::default() },
                Settings { variant: RenderVariant::Foveon2003, profile_amount: 0.0, ..Settings::default() },
            ] {
                let key = look.spp_key_at(path, prepared);
                assert_eq!(key, plain, "prepared {prepared}");
                assert_eq!(develop_hash(&key), develop_hash(&plain));
            }
        }
    }

    fn develop_hash(k: &SppKey) -> u64 {
        crate::session::spp_key_hash(k)
    }
}
