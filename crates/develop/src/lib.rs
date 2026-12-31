//! Development of Merrill raw data.
//!
//! Pipeline:
//! 1. [`linearize`]: subtract the black level, apply spatial gain and radial colour
//!    shading, crop to the image area, normalise to the sensor saturation
//!    → linear camera image (still without white balance). Defective pixels
//!    are replaced in the raw data beforehand ([`defects::replace_bad_pixels_raw`]),
//!    then optionally [`denoise::denoise`].
//! 2. [`render`]: white balance, Fill Light, colour matrix (incl. colour mode) or
//!    monochrome mix, highlight neutralisation, Sigma tone curve, sRGB gamma.
//!    Alternatively sensor views ([`View`]) for exploring the three layers.
//! 3. Output via [`export`].
//!
//! [`Session`] bundles this for an open image and keeps expensive
//! intermediate results.
//!
//! Not yet included: defect clusters, highlight reconstruction.
//! Sigma's sharpness slider acts on the SPP base ([`sharpness`]).

use x3f_core::wasm_fma::output::Fma as _;

pub mod analysis;
pub mod analysis_gpu;
pub mod companions;
mod gpu_kernels;
pub mod denoise_gpu;
pub mod auto;
pub mod auto_look;
pub mod tone_levels;
pub mod calib;
mod classic_highlights;
pub mod classic_new;
pub mod curve;
pub mod color_checker;
pub mod color_eq;
pub mod color_balance;
pub mod output_sharpen;
pub mod upscale;
pub mod foveon_texture;
pub mod foveon_2003;
pub mod foveon_noise_model;
pub mod foveon_wavelet;
mod foveon_wavelet_gpu;
pub mod damaged;
pub mod defects;
pub mod defringe;
pub mod detail_sharpen;
pub mod detail_stats;
pub mod spp_defringe;
pub mod atmosphere;
pub mod experimental;
pub mod fog;
mod fog_counts;
pub mod dehaze;
pub mod skin;
pub mod glow;
pub mod harmony;
pub mod lens_deblur;
pub mod ai_denoise;
pub mod denoise;
pub mod diskcache;
pub mod dng;
pub mod export;
pub mod fastmath;
pub mod exr;
pub mod filllight;
pub mod guides;
pub mod film;
pub mod free_grain;
pub(crate) mod free_grain_gpu;
pub mod grain_detail;
pub mod highlight_post;
mod highlight_preview;
pub mod highlight_rebuild;
pub mod highlight_return;
mod highlight_fringe;
mod highlight_spread;
pub mod quattro_highlights;
#[cfg(test)]
mod highlight_chart;
mod highlight_solver;
pub mod merrill_highlights;
pub mod merrill_source;
pub mod as_shot;
pub mod geometry;
pub mod geometry_gpu;
pub mod inspect;
pub mod jxl;
pub mod webp;
pub mod jpeg_par;
pub mod analog;
pub mod layers;
pub mod lens;
pub mod lift;
pub mod local_contrast;
pub mod look;
pub mod local;
pub mod mask_grading;
pub mod spots;
pub mod spots_card;
mod srgb16;
pub mod removal_memo;
pub mod matrix;
pub mod mono;
pub mod quattro_cache;
pub mod quattro_color;
pub mod quattro_nr;
pub mod quattro_noise;
pub mod quattro_grid;
pub mod quattro_grid_gpu;
pub mod quattro_hi;
pub mod quattro_lce;
pub mod quattro_speckle;
pub mod quattro_wb;
pub mod png16;
pub mod process;
pub mod profile;
pub mod quattro;
pub mod rawlayers;
pub mod region;
pub mod reveal;
pub mod resize;
mod resize_gpu;
pub mod look_chain;
pub mod look_tiles;
mod look_detail_gpu;
pub mod look_gpu;
pub mod look_pixel;
pub mod session;
pub mod settings;
pub mod sfd;
pub mod sharpness;
pub mod sigma_out;
pub mod sigma_out_gpu;
pub mod size_fit;
pub mod simd;
pub mod spp;
pub mod visual_equivalence;
pub mod sppa;
pub mod tiffw;
pub mod tone_eq;
pub mod sh_zones;
pub mod ucs;
pub mod upright;
pub mod xmp;
pub mod wide_angle;

use rayon::prelude::*;
use x3f::RawImage;

pub use calib::{CalFacts, Calibration};
/// Test switch for the alternative Merrill parts (see `x3f_core::merrill_new`).
pub use x3f_core::merrill_new;
pub use curve::ToneCurve;
use matrix::Mat3;
pub use session::Session;
pub use spp::SppEngine;
pub use settings::{Binning, RenderVariant, GradeFine, HdrOutput, HighlightRecovery, HighlightSliders, NoiseBrake, OwnKey, Settings, SppKey, View, NR_OFF, TEXTURE_NEUTRAL};

/// Linear camera image: three planes, black = 0, sensor saturation = 1.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Linear {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
    /// SPP counts only: Sigma's detail image "L" for the sharpness slider
    /// ([`sharpness`]), same size as the image.
    pub detail: Option<std::sync::Arc<sharpness::SharpDetail>>,
    /// Dehaze analysis of this image ([`dehaze::HazeField`]), computed once on the full image and cropped/downscaled
    /// with it so that every crop and preview uses the same haze colour and map
    pub haze: Option<std::sync::Arc<dehaze::HazeField>>,
    /// Tone equalizer mask of this image ([`tone_eq::Mask`]): a view into the analysis of the whole image, cropped and
    /// downscaled with it (like `haze`)
    pub toneq: Option<tone_eq::Mask>,
    /// The fog field of the whole photo ([`fog`]) with the place of this picture in it: made once from the whole
    /// picture and shared by its crops and previews. Never stored.
    #[serde(skip)]
    pub fog: Option<fog::FogRef>,
    /// What the return of too bright highlights knows of the whole photo ([`highlight_return::Carried`]) with the place of
    /// this picture in it; shared by crops and previews like the fog field
    #[serde(default)]
    pub highlights: Option<highlight_return::Carried>,
    /// Grey base of Sigma's monochrome processing: all three channels hold
    /// the grey value in counts, already sharpened; see [`spp::working_key`]
    pub mono: bool,
}

impl Linear {
    /// `Err` for a picture without pixels or with a data length that does not fit its size. A working image (Sigma's
    /// base, a preview) is only ever used, installed or stored when it passes: rendering from an empty one fails deep
    /// inside the output stage (rows of width 0), and a stored one would come back on every opening.
    pub fn check_filled(&self) -> Result<(), String> {
        if self.width == 0 || self.height == 0 || self.data.len() != self.width * self.height * 3 {
            return Err(format!("empty working image ({} × {}, {} values)", self.width, self.height, self.data.len()));
        }
        Ok(())
    }

    pub fn pixel(&self, x: usize, y: usize) -> [f32; 3] {
        let i = (y * self.width + x) * 3;
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }

    /// Copy a rectangular crop.
    pub fn crop(&self, x: usize, y: usize, w: usize, h: usize) -> Linear {
        let mut data = Vec::with_capacity(w * h * 3);
        for yy in y..y + h {
            data.extend_from_slice(&self.data[(yy * self.width + x) * 3..(yy * self.width + x + w) * 3]);
        }
        let detail = self.detail.as_ref().map(|d| std::sync::Arc::new(d.crop(self.width, x, y, w, h)));
        let haze = self.haze.as_ref().map(|f| std::sync::Arc::new(f.crop(x, y, w, h)));
        let toneq = self.toneq.as_ref().map(|m| m.crop(x, y, w, h));
        let fog = self.fog.as_ref().map(|f| f.crop(x, y));
        let highlights = self.highlights.as_ref().map(|c| c.crop(x, y));
        Linear { mono: self.mono, width: w, height: h, data, detail, haze, toneq, fog, highlights }
    }

    /// Downscale by an integer factor (mean over blocks).
    pub fn downsample(&self, factor: usize) -> Linear {
        if factor <= 1 {
            return self.clone();
        }
        let (w, h) = (self.width / factor, self.height / factor);
        let n = (factor * factor) as f32;
        let mut data = vec![0f32; w * h * 3];
        data.par_chunks_mut(w * 3).enumerate().for_each(|(y, line)| {
            for x in 0..w {
                let mut s = [0f32; 3];
                for yy in y * factor..(y + 1) * factor {
                    let row = &self.data[(yy * self.width + x * factor) * 3..(yy * self.width + (x + 1) * factor) * 3];
                    for p in row.chunks_exact(3) {
                        s[0] += p[0];
                        s[1] += p[1];
                        s[2] += p[2];
                    }
                }
                line[x * 3..x * 3 + 3].copy_from_slice(&[s[0] / n, s[1] / n, s[2] / n]);
            }
        });
        let haze = self.haze.as_ref().map(|f| std::sync::Arc::new(f.downsample(factor, w, h)));
        let toneq = self.toneq.as_ref().map(|m| m.downsample(factor, w, h));
        let fog = self.fog.as_ref().map(|f| f.downsampled(factor));
        let highlights = self.highlights.as_ref().map(|c| c.downsampled(factor));
        Linear { mono: self.mono, width: w, height: h, data, detail: None, haze, toneq, fog, highlights }
    }
}

/// Raw value from which a sample of layer `c` counts as clipped in the own pipeline (Merrill; `None` for the prepared
/// cameras, whose highlights are handled while being prepared): [`highlight_rebuild::CLIP_SHARE`] of the saturation
/// above black. Such a sample is linearised to at least 1 (saturation), whatever the spatial gain and colour shading
/// of its place: a blown sky lies where those gains are below 1 (towards the middle of the frame), its clipped top
/// layer came out at about 0.95 there, the clip glide ([`glide_clipped`]) only reached about 70 % and the sky turned
/// yellow in the fast first picture while the exact pipeline showed it white. Also read by the app to mark clipped
/// RAW values under the pointer.
pub fn raw_clip(cal: &Calibration) -> Option<[f32; 3]> {
    (!cal.is_prepared()).then(|| cal.black.map(|b| (b + highlight_rebuild::CLIP_SHARE as f64 * cal.saturation) as f32))
}

pub fn linearize(raw: &RawImage, cal: &Calibration) -> Linear {
    linearize_full(raw, cal, raw_clip(cal))
}

fn linearize_full(raw: &RawImage, cal: &Calibration, clip: Option<[f32; 3]>) -> Linear {
    let [x0, y0, x1, y1] = cal.active;
    let (width, height) = (x1 - x0 + 1, y1 - y0 + 1);
    let black: [f32; 3] = cal.black.map(|b| b as f32);
    let inv_sat = 1.0 / cal.saturation as f32;
    let clip = clip.unwrap_or([f32::INFINITY; 3]);
    let mut data = vec![0f32; width * height * 3];
    data.par_chunks_mut(width * 3).enumerate().for_each(|(y, line)| {
        let sy = y0 + y;
        let rows: Option<[Vec<f32>; 3]> =
            cal.spatial.as_ref().map(|t| std::array::from_fn(|c| t[c].row(sy, raw.rows)));
        for x in 0..width {
            let sx = x0 + x;
            let p = raw.pixel(sy, sx);
            let (sr, sb) = cal.shading.map_or((1.0, 1.0), |s| s.factors(sx, sy));
            let shade = [sr, 1.0, sb];
            for c in 0..3 {
                let g = match (&cal.spatial, &rows) {
                    (Some(t), Some(r)) => t[c].at_row(&r[c], sx, raw.columns),
                    _ => 1.0,
                };
                let v = (p[c] as f32 - black[c]) * g * shade[c] * inv_sat;
                line[x * 3 + c] = if p[c] as f32 >= clip[c] { v.max(1.0) } else { v };
            }
        }
    });
    Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width, height, data, detail: None }
}

/// Like [`linearize`], but directly downscaled by `factor` (mean over blocks of the raw data).
/// Spatial gain and colour shading are evaluated per block at its centre.
/// For the preview: fast and without the full floating-point image.
pub fn linearize_scaled(raw: &RawImage, cal: &Calibration, factor: usize) -> Linear {
    linearize_from(raw, cal, factor, raw_clip(cal))
}

/// [`linearize_scaled`] with clipped samples at the value the sensor stored: input of the highlight reconstruction.
pub(crate) fn linearize_measured(raw: &RawImage, cal: &Calibration, factor: usize) -> Linear {
    linearize_from(raw, cal, factor, None)
}

fn linearize_from(raw: &RawImage, cal: &Calibration, factor: usize, clip: Option<[f32; 3]>) -> Linear {
    if factor <= 1 {
        return linearize_full(raw, cal, clip);
    }
    let [x0, y0, x1, y1] = cal.active;
    let (width, height) = ((x1 - x0 + 1) / factor, (y1 - y0 + 1) / factor);
    let black: [f32; 3] = cal.black.map(|b| b as f32);
    let norm = 1.0 / (cal.saturation as f32 * (factor * factor) as f32);
    let sat = cal.saturation as f32;
    // clipped samples per block (from `clip` on): their count and raw sum
    let mut data = vec![0f32; width * height * 3];
    data.par_chunks_mut(width * 3).enumerate().for_each(|(y, line)| {
        let sy0 = y0 + y * factor;
        let cy = sy0 + factor / 2;
        let rows: Option<[Vec<f32>; 3]> =
            cal.spatial.as_ref().map(|t| std::array::from_fn(|c| t[c].row(cy, raw.rows)));
        let mut acc = vec![[0u32; 3]; width];
        let mut clipped = vec![[(0u32, 0u32); 3]; if clip.is_some() { width } else { 0 }];
        for sy in sy0..sy0 + factor {
            let base = sy * raw.columns + x0;
            for c in 0..3 {
                let plane = &raw.planes[c][base..base + width * factor];
                for (x, block) in plane.chunks_exact(factor).enumerate() {
                    acc[x][c] += block.iter().map(|&v| v as u32).sum::<u32>();
                }
                if let Some(cl) = clip {
                    let t = cl[c].ceil() as u16;
                    for (x, block) in plane.chunks_exact(factor).enumerate() {
                        for &v in block.iter().filter(|&&v| v >= t) {
                            clipped[x][c].0 += 1;
                            clipped[x][c].1 += v as u32;
                        }
                    }
                }
            }
        }
        let n = (factor * factor) as f32;
        for x in 0..width {
            let cx = x0 + x * factor + factor / 2;
            let (sr, sb) = cal.shading.map_or((1.0, 1.0), |s| s.factors(cx, cy));
            let shade = [sr, 1.0, sb];
            for c in 0..3 {
                let g = match (&cal.spatial, &rows) {
                    (Some(t), Some(r)) => t[c].at_row(&r[c], cx, raw.columns),
                    _ => 1.0,
                };
                let gs = g * shade[c];
                line[x * 3 + c] = match clipped.get(x).map(|k| k[c]) {
                    // a clipped sample counts at least as saturation (see [`linearize`])
                    Some((k, sum)) if k > 0 => {
                        let kf = k as f32;
                        let clipped_part = ((sum as f32 - black[c] * kf) * gs).max(kf * sat);
                        ((acc[x][c] as f32 - sum as f32 - black[c] * (n - kf)) * gs + clipped_part) * norm
                    }
                    _ => (acc[x][c] as f32 - black[c] * n) * gs * norm,
                };
            }
        }
    });
    Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width, height, data, detail: None }
}

/// Fully developed image, sRGB-encoded, 16 bit per channel.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Rgb16 {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u16>,
}

impl Rgb16 {
    pub fn to_rgb8(&self) -> Vec<u8> {
        self.data.par_iter().map(|&v| ((v as u32 * 255 + 32767) / 65535) as u8).collect()
    }

    /// [`Self::to_rgb8`] with triangular dither of ±1 step (fixed pattern from the pixel position): smooth, almost
    /// noise-free gradients (a sky merged from several exposures) show no contour steps on an 8-bit display. The mean
    /// stays the same.
    pub fn to_rgb8_dithered(&self) -> Vec<u8> {
        self.data
            .par_iter()
            .enumerate()
            .map(|(i, &v)| {
                let hash = |mut x: u32| {
                    x ^= x >> 16;
                    x = x.wrapping_mul(0x7feb_352d);
                    x ^= x >> 15;
                    x = x.wrapping_mul(0x846c_a68b);
                    x ^ (x >> 16)
                };
                let a = hash(i as u32 * 2 + 1) as f32 / u32::MAX as f32;
                let b = hash(i as u32 * 2 + 2) as f32 / u32::MAX as f32;
                (v as f32 * 255.0 / 65535.0 + a - b + 0.5).floor().clamp(0.0, 255.0) as u8
            })
            .collect()
    }
}

fn srgb_encode(x: f32) -> f32 {
    if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB encoding as a table over linear 0..1.
struct EncodeLut(Vec<u16>);

impl EncodeLut {
    const N: usize = 1 << 16;
    fn new() -> Self {
        Self((0..=Self::N).map(|i| (srgb_encode(i as f32 / Self::N as f32) * 65535.0 + 0.5) as u16).collect())
    }
    #[inline]
    fn get(&self, v: f32) -> u16 {
        self.0[(v.clamp(0.0, 1.0) * Self::N as f32) as usize]
    }
}

/// Dehaze normalisation ([`dehaze::HazeField::at`]) for data `p` that reach the output RGB as `m · (p · gain)`: the
/// neutral (1, 1, 1) of the output in data units, scaled so that its largest channel is `level` (clip white).
fn haze_norm(m: &Mat3, gain: [f32; 3], level: f32) -> [f32; 3] {
    let Some(inv) = m.inverse() else { return [1.0 / level.max(1e-12); 3] };
    let v = inv.apply([1.0; 3]);
    let p: [f64; 3] = std::array::from_fn(|c| v[c] / (gain[c] as f64).max(1e-12));
    let hi = p[0].max(p[1]).max(p[2]);
    if !(hi > 0.0) || p.iter().any(|x| !(*x > 0.0)) {
        return [1.0 / level.max(1e-12); 3];
    }
    p.map(|x| (hi / (x * level as f64)) as f32)
}

/// Develops `lin` with the settings `s`. `fill_map` is the log gain map from
/// [`filllight::log_gain_map`] for exactly this image (required if Fill Light ≠ 0).
pub fn render(lin: &Linear, cal: &Calibration, s: &Settings, fill_map: Option<&[f32]>) -> Rgb16 {
    if s.view != View::Developed {
        return render_sensor_view(lin, s);
    }
    render_impl(lin, cal, s, fill_map, Out::Tone).tone()
}

/// Like [`render`], but with true 16-bit gradations for export: the tone curve is interpolated
/// between its table entries and the sRGB gamma evaluated exactly (instead of Sigma's integer
/// tables). Sigma's base takes the same output through [`render_counts_fine_with_haze`].
pub fn render_fine(lin: &Linear, cal: &Calibration, s: &Settings, fill_map: Option<&[f32]>) -> Rgb16 {
    if s.view != View::Developed {
        return render_sensor_view(lin, s);
    }
    render_impl(lin, cal, s, fill_map, Out::Fine).tone()
}

/// Like [`render`], but as extended (unclipped) sRGB-encoded floats for wide-gamut exports:
/// colours outside sRGB stay as values below 0 or above 1 (the tone curve is continued
/// point-symmetrically below 0 and linearly above its end). `fine` interpolates the tone curve.
pub fn render_wide(lin: &Linear, cal: &Calibration, s: &Settings, fill_map: Option<&[f32]>, fine: bool) -> Linear {
    render_impl(lin, cal, s, fill_map, Out::Wide { fine }).scene()
}

/// Like [`render`], but scene-linear right before Sigma's tone curve (input of the
/// film simulation, see [`film`]).
pub fn render_scene(lin: &Linear, cal: &Calibration, s: &Settings, fill_map: Option<&[f32]>) -> Linear {
    render_impl(lin, cal, s, fill_map, Out::Scene(film::scene_gain(cal, s))).scene()
}

/// The steps of the own pipeline between the sensor layers and the output curve that depend on the settings: one
/// source for the processor ([`render_impl`]) and the card ([`gpu_output_as`]).
struct OwnStage<'a> {
    /// layers (relative to saturation) to sensor counts, with the white balance
    gain: [f32; 3],
    /// layers to RGB: colour mode with temperature and tint, or the layer mixer
    to_rgb: Mat3,
    /// brightness reference of the exposure floor (see [`analog::exposure_floor`])
    floor_ref: Option<[f32; 9]>,
    dq: Option<&'a sigma_out::ColorDq>,
    /// fine correction of the colour mode (sd Quattro); `true`: on the gamma-encoded picture as an approximation,
    /// which is right on the linear values only once the highlights are reconstructed
    axes: Option<(&'a quattro_color::Axes, bool)>,
    /// layers at their clip level glide to neutral ([`glide_clipped`])
    glide: bool,
    /// colours fade towards the common white point ([`fade_to_neutral`])
    fade: Option<[f32; 3]>,
    gamut_white: Option<f32>,
}

impl<'a> OwnStage<'a> {
    fn of(lin: &Linear, cal: &'a Calibration, s: &Settings, mode_out: Out, scene: bool, tone: &[u16]) -> Self {
        // SPP computes in sensor counts: (raw − black) · 2 · WB (DP Merrill, WB/0.5;
        // SD1: WB/0.55 → `cal.count_scale`). The tone curve is a table over these counts
        // (psat = 2^ImageDepth − 1); exposure shifts the curve (x3fuse-core).
        let ratio = cal.output_ratio(s);
        let gain = std::array::from_fn(|c| (cal.count_scale * cal.wb_gain[c] * ratio[c]) as f32 * cal.saturation as f32);
        // White balance is in `gain` (sensor channels); the output matrix contains temperature/tint
        // Layer mixer: our own layer→RGB matrix replaces Sigma's colour matrix here, ColorDQ
        // is dropped (see [`layers`]); otherwise Sigma's path unchanged.
        // Sigma-Analog: black-and-white film exposed from the layers (see [`analog`]); takes precedence
        let analog_l = analog::layer_matrix(cal, s).filter(|_| scene);
        let floor_ref = analog_l.map(|_| analog::floor_reference(cal, s).to_f32());
        let layer_m = match analog_l {
            Some(l) => Some(analog::cam_to_input(cal, s, &l)),
            None => layers::active(s).map(|l| layers::cam_to_rgb(cal, s, l)),
        };
        let to_rgb = layer_m.unwrap_or_else(|| {
            let m = Mat3::diag(calib::temp_tint_gains(s.wb_temp, s.wb_tint)).mul(&cal.cam_to_srgb(s.color_mode.as_deref(), s.white_balance.as_deref()));
            // colour chart correction (calibration) after the camera colour
            color_checker::sigma_matrix(s).map_or(m, |k| k.mul(&m))
        });
        // Merrill (data straight from the sensor, not prepared): layers at their clip level glide to neutral.
        // Quattro: the prepared layers are cut at the common white point one after the other, which turns the hue;
        // towards it the colour fades. Neither once the highlights are reconstructed ([`highlight_preview`]).
        // Classic handles its highlights while prepared
        let rescued = lin.highlights.as_ref().is_some_and(|c| c.rescued);
        let cut = !rescued && layer_m.is_none();
        let axes = cal.mode(s.color_mode.as_deref()).axes.as_deref();
        Self {
            gain,
            floor_ref,
            dq: cal.color_dq.as_ref().filter(|_| layer_m.is_none() && !s.is_linear()),
            axes: axes.filter(|_| !s.is_linear() && !reveal::of_return(s) && std::env::var("GRAINEO_MULTIAXIS").map_or(true, |v| v != "0")).map(|a| (a, !rescued)),
            glide: cut && !cal.is_prepared(),
            fade: (cut && cal.to_white != [0.0; 3]).then_some(cal.to_white),
            // reconstructed highlights go beyond white in every colour: brought back there as in [`render_counts`]
            gamut_white: rescued.then(|| gamut_white(cal, s, mode_out, tone, cal.max_count())).flatten(),
            to_rgb,
        }
    }
}

/// Sensor level (before the channel gains) of a neutral that the curve `tone` renders as middle gray in the own pipeline.
fn own_neutral_mid(tone: &[u16], cal: &Calibration, s: &Settings, gain: [f32; 3]) -> f32 {
    // black and white: the mix and the ISO factor come between the channels and the curve
    let k = if s.monochrome { mono_luma([1.0; 3], s.normalized_mix(), cal.grey_gain as f32, f32::MAX) } else { 1.0 };
    tone_eq::brightness(std::array::from_fn(|c| tone_mid(tone) / k / gain[c]))
}

fn render_impl(lin: &Linear, cal: &Calibration, s: &Settings, fill_map: Option<&[f32]>, mode_out: Out) -> RenderOut {
    let s = &*reveal::with_its_film(s);
    let s = &*analog::treatment(cal, s);
    // what a film is exposed with: for the film itself, or to look at it (`with_its_film`)
    let scene = matches!(mode_out, Out::Scene(_)) || s.film.is_active() && reveal::of_return(s);
    let tone = output_tone(cal, s, cal.mode(s.color_mode.as_deref()));
    let (max_count, mono_max) = (cal.max_count(), if cal.is_prepared() { 65535.0 } else { 32767.0 });
    let gamma = gamma_lut();
    // Monochrome: Sigma multiplies the luminance by the ISO factor (CaptureISO/SensorISO); in the colour path it is part of the matrix
    let iso = cal.grey_gain as f32;
    let OwnStage { gain, to_rgb, floor_ref, dq, axes, glide, fade, gamut_white } = OwnStage::of(lin, cal, s, mode_out, scene, &tone);
    let m = to_rgb.to_f32();
    let out_m = output_q12(cal);
    let mix = s.normalized_mix();
    let fill = fill_map.filter(|_| s.fill_light != 0.0).map(|map| (map, filllight::FillLightCurve::new(s.fill_light)));
    // Optional highlight neutralisation (SPP: Highlight Control; default 1 = off).
    let k = s.highlight_neutralize.clamp(0.0, 1.0);
    let hc_own = k > 0.0 && x3f_core::merrill_new::active("hc");
    let presence = s.saturation != 0.0 || s.vibrance != 0.0;
    // SPP fringe correction (hue band desaturation, before colour adjustments)
    let spp_fringe = s.spp_defringe.prepare();
    // look "Foveon 2003" of Merrill and Quattro: output stage only (see [`foveon_2003`])
    let look_2003 = foveon_2003::Look::for_photo(cal, s).filter(|_| !scene);

    let (mut data, mut scene_data) = out_buffers(lin.width * lin.height * 3, mode_out.float_buffer());
    // Dehaze on the linear sensor values (same as in [`render_counts`])
    let haze_own;
    let haze_field = match (&lin.haze, s.dehaze != 0.0) {
        (_, false) => None,
        (Some(f), true) => Some(&**f),
        (None, true) => {
            haze_own = companions::haze(companions::Picture::of(lin));
            Some(&haze_own)
        }
    };
    // white-normalised camera RGB: the neutral of the output (1, 1, 1) back through the matrix and the channel gains,
    // scaled so that the neutral at sensor saturation is 1
    let dz = haze_field.and_then(|f| f.at(s.dehaze, s.sky_protect, haze_norm(&to_rgb, gain, 1.0)));
    let brake = s.noise_brake.exponents().filter(|_| s.fill_light > 0.0 && fill.is_some()).map(|(l, c)| lift::Brake::new(&lin.data, lin.width, lin.height, l, c));
    // Tone equalizer: exposure per brightness zone, mask of the whole image (attached, else computed for this image);
    // the data are normalised to sensor saturation (white = 1)
    // (also for the zone histogram of the tone equalizer graph when one is collected on this thread: gain stays 1)
    let hist = tone_eq::collector().filter(|_| s.view == View::Developed);
    let teq_mask = tone_eq::wanted(s).then(|| tone_eq::mask_for(lin.toneq.as_ref(), &lin.data, lin.width, lin.height, 1.0, &s.tone_eq));
    let teq = teq_mask.as_ref().map(|m| tone_eq::Apply::new(&s.tone_eq, m, (s.exposure + quattro_exposure_offset(cal, s)) as f32, s.tone_eq_mask));
    let sh_mask = teq_mask.as_ref().filter(|_| sh_zones::sigma_wanted(s)).map(sh_zones::mask);
    // zones relative to the output: the sensor level (before the channel gains) of a neutral that the curve renders
    // as middle gray sits at the zone of middle gray (exposure and contrast are in the curve)
    let sh = sh_mask.as_ref().map(|m| sh_zones::apply(s, m, own_neutral_mid(&tone, cal, s, gain)));
    let zone_map = hist.as_deref().and_then(|h| h.map(lin.width, lin.height));
    // too bright highlights back into the visible range, right before the tone curve
    let shown = highlight_return::view::View::of(lin, 1.0, cal, s, &tone, scene);
    let back = if shown.is_none() { highlight_return::Return::of(lin, 1.0, cal, s, &tone, scene) } else { None };
    out_rows(&mut data, &mut scene_data, lin.width * 3, mode_out, cal).zip(lin.data.par_chunks(lin.width * 3)).enumerate().for_each(|(y, (mut out, src))| {
        let mut zone_hist = hist.as_ref().map(|_| [0u32; tone_eq::HIST_BINS]);
        let zone_row = zone_map.filter(|m| m.row(y));
        for x in 0..lin.width {
            let px = y * lin.width + x;
            let mut p = [src[x * 3], src[x * 3 + 1], src[x * 3 + 2]];
            let mut bp = brake.as_ref().map(|b| b.base(px));
            if let Some(dz) = &dz {
                p = dz.pixel(px, p);
                bp = bp.map(|b| dz.pixel(px, b));
            }
            if let (Some(h), Some(t)) = (zone_hist.as_mut(), &teq) {
                let z = t.zone_ev(x, y, p);
                h[tone_eq::hist_bin(z)] += 1;
                if let Some(m) = zone_row {
                    m.put(x, y, z);
                }
            }
            let te = match &teq {
                Some(t) if t.show => {
                    out.grey(x, t.mask_grey(x, y, p));
                    continue;
                }
                Some(t) => t.gain(x, y, p),
                None => 1.0,
            };
            let te = te * sh.as_ref().map_or(1.0, |t| t.gain(x, y, p));
            let f = te * fill.as_ref().map_or(1.0, |(map, curve)| curve.factor(map[px]));
            let q = match (&brake, bp) {
                (Some(b), Some(bp)) => b.apply(p, bp, f),
                _ => [p[0] * f, p[1] * f, p[2] * f],
            };
            let mut v = [q[0] * gain[0], q[1] * gain[1], q[2] * gain[2]];
            if s.monochrome {
                let l = mono_luma(v, mix, iso, mono_max);
                if let Some(v) = &shown {
                    out.shown(x, v.grey(x, y, p, l));
                    continue;
                }
                let l = back.as_ref().map_or(l, |r| r.grey(x, y, p, l));
                out.mono(x, l, &tone, gamma);
                continue;
            }
            if glide {
                v = glide_clipped([src[x * 3], src[x * 3 + 1], src[x * 3 + 2]], v);
            } else if let Some(k) = fade {
                v = fade_to_neutral([0, 1, 2].map(|c| src[x * 3 + c] * k[c]), v);
            }
            let mut rgb = [
                m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
                m[3] * v[0] + m[4] * v[1] + m[5] * v[2],
                m[6] * v[0] + m[7] * v[1] + m[8] * v[2],
            ];
            if let Some((a, false)) = axes {
                a.apply(&mut rgb);
            }
            if let Some(r) = &floor_ref {
                rgb = [analog::exposure_floor(rgb[0], r[0] * v[0] + r[1] * v[1] + r[2] * v[2]); 3];
            }
            if let Some(dq) = dq {
                rgb = dq.apply(rgb);
            }
            if let Some(fr) = &spp_fringe {
                rgb = fr.apply(rgb);
            }
            if let Some(look) = &look_2003 {
                rgb = look.pixel(rgb, max_count);
            }
            if presence {
                rgb = apply_presence(rgb, s.saturation, s.vibrance);
            }
            if k > 0.0 {
                let level = 0.03125 * p[0] + 0.03125 * p[1] + 0.9375 * p[2];
                let (t, gray) = match hc_own {
                    true => (hc_own_weight(p) * k, v[0].max(v[1]).max(v[2])),
                    false => (((level - 0.62) / 0.24).clamp(0.0, 1.0) * k, 0.25 * v[0] + 0.5 * v[1] + 0.25 * v[2]),
                };
                if t > 0.0 {
                    for c in &mut rgb {
                        *c += t * (gray - *c);
                    }
                }
            }
            if let Some(v) = &shown {
                out.shown(x, v.pixel(x, y, p, rgb));
                continue;
            }
            if let Some(r) = &back {
                rgb = r.pixel(x, y, p, rgb);
            }
            if let Some(w) = gamut_white {
                rgb = highlight_gamut(rgb, w);
            }
            out.rgb(x, rgb, &tone, gamma, out_m.as_ref(), max_count);
        }
        if let (Some(h), Some(k)) = (&zone_hist, &hist) {
            k.add(h);
        }
        if let Some((a, true)) = axes {
            out.encoded_row(lin.width, |p| a.apply_u16(p));
        }
    });
    RenderOut::new(lin.width, lin.height, data, scene_data, mode_out.float_buffer())
}

/// Output stage on SPP counts (see [`spp::working`]): Fill Light, Sigma tone curve
/// with all sliders, gamma. `mode_matrix` is the colour matrix the counts were
/// produced with (used to go back to camera space for monochrome), `remap`
/// an optional conversion to a different colour mode (preview, until recomputed).
pub fn render_counts(
    counts: &Linear,
    cal: &Calibration,
    s: &Settings,
    mode_matrix: &Mat3,
    fill_map: Option<&[f32]>,
) -> Rgb16 {
    render_counts_impl(counts, cal, s, mode_matrix, fill_map, None, None, Out::Tone).tone()
}

/// Like [`render_counts`], but scene-linear right before Sigma's tone curve (input of the
/// film simulation, see [`film`]): linear sRGB, middle grey 0.184.
pub fn render_counts_scene(counts: &Linear, cal: &Calibration, s: &Settings, mode_matrix: &Mat3, fill_map: Option<&[f32]>) -> Linear {
    render_counts_impl(counts, cal, s, mode_matrix, fill_map, None, None, Out::Scene(film::scene_gain(cal, s))).scene()
}

/// [`render_counts`] with the dehaze analysis and the tone equalizer mask handed in (`haze`, `toneq`: of this image or
/// crop; take precedence over `counts.haze`/`counts.toneq`) – for a shared base that is read by several threads and must
/// not be changed.
pub fn render_counts_with_haze(counts: &Linear, cal: &Calibration, s: &Settings, mode_matrix: &Mat3, fill_map: Option<&[f32]>, haze: Option<&dehaze::HazeField>, toneq: Option<&tone_eq::Mask>) -> Rgb16 {
    render_counts_impl(counts, cal, s, mode_matrix, fill_map, haze, toneq, Out::Tone).tone()
}

/// [`render_counts_with_haze`] with true 16-bit gradations (tone curve interpolated between its table entries, exact
/// gamma, as [`render_fine`]) instead of Sigma's integer tables, whose index is a whole sensor count: a Merrill base
/// would otherwise have at most 4096 levels per channel. For 16-bit exports; the display and the reference checks
/// keep the tables.
pub fn render_counts_fine_with_haze(counts: &Linear, cal: &Calibration, s: &Settings, mode_matrix: &Mat3, fill_map: Option<&[f32]>, haze: Option<&dehaze::HazeField>, toneq: Option<&tone_eq::Mask>) -> Rgb16 {
    render_counts_impl(counts, cal, s, mode_matrix, fill_map, haze, toneq, Out::Fine).tone()
}

/// [`render_counts_scene`] with the dehaze analysis handed in (see [`render_counts_with_haze`]).
pub fn render_counts_scene_with_haze(counts: &Linear, cal: &Calibration, s: &Settings, mode_matrix: &Mat3, fill_map: Option<&[f32]>, haze: Option<&dehaze::HazeField>, toneq: Option<&tone_eq::Mask>) -> Linear {
    render_counts_impl(counts, cal, s, mode_matrix, fill_map, haze, toneq, Out::Scene(film::scene_gain(cal, s))).scene()
}

/// [`render_counts_with_haze`] as extended sRGB-encoded floats (see [`render_wide`]); Sigma's tone
/// table is used exactly as in the 16-bit output for values inside its range.
pub fn render_counts_wide_with_haze(counts: &Linear, cal: &Calibration, s: &Settings, mode_matrix: &Mat3, fill_map: Option<&[f32]>, haze: Option<&dehaze::HazeField>, toneq: Option<&tone_eq::Mask>) -> Linear {
    render_counts_impl(counts, cal, s, mode_matrix, fill_map, haze, toneq, Out::Wide { fine: false }).scene()
}

/// [`render_counts_wide_with_haze`] with the tone curve interpolated between its table entries (wide-gamut export).
pub fn render_counts_wide_fine_with_haze(counts: &Linear, cal: &Calibration, s: &Settings, mode_matrix: &Mat3, fill_map: Option<&[f32]>, haze: Option<&dehaze::HazeField>, toneq: Option<&tone_eq::Mask>) -> Linear {
    render_counts_impl(counts, cal, s, mode_matrix, fill_map, haze, toneq, Out::Wide { fine: true }).scene()
}

fn render_counts_impl(
    counts: &Linear,
    cal: &Calibration,
    s: &Settings,
    mode_matrix: &Mat3,
    fill_map: Option<&[f32]>,
    haze: Option<&dehaze::HazeField>,
    toneq: Option<&tone_eq::Mask>,
    mode_out: Out,
) -> RenderOut {
    let s = &*reveal::with_its_film(s);
    let s = &*analog::treatment(cal, s);
    // what a film is exposed with: for the film itself, or to look at it (`with_its_film`)
    let scene = matches!(mode_out, Out::Scene(_)) || s.film.is_active() && reveal::of_return(s);
    let mode = cal.mode(s.color_mode.as_deref());
    // sd Quattro colour mode fine correction: already part of the counts (linear colour stage, see `quattro::to_counts`)
    let classic_sigma = mode_out.is_tone() && !s.monochrome && !s.is_linear();
    let classic_new_from = classic_output(counts, cal, s, &mode).filter(|_| classic_sigma);
    let tone = output_tone(cal, s, mode);
    let (max_count, mono_max) = (cal.max_count(), if cal.is_prepared() { 65535.0 } else { 32767.0 });
    let gamma = gamma_lut();
    // Quattro: desaturate towards white instead of clipping channels (see [`gamut_white`])
    let gamut_white = gamut_white(cal, s, mode_out, &tone, max_count);
    // Monochrome: Sigma multiplies the luminance by the ISO factor (CaptureISO/SensorISO); in the colour path it is part of the matrix
    let iso = cal.grey_gain as f32;
    let inv = mode_matrix.inverse().unwrap_or(Mat3::IDENTITY);
    let to_cam = inv.to_f32();
    // colour mode/white balance remap, layer mixer or exposure floor (see [`output_remap`])
    let (remap, floor_ref) = output_remap(cal, s, &inv, scene);
    let ratio = cal.output_ratio(s).map(|r| r as f32);
    let presence = s.saturation != 0.0 || s.vibrance != 0.0;
    // SPP fringe correction: in SPP after sharpening, before colour adjustments, Fill Light and tone
    // curve; it only changes saturation (not hue or V), so the Fill Light gain before it does not matter
    let spp_fringe = s.spp_defringe.prepare();
    // look "Foveon 2003" of Merrill and Quattro: output stage only (see [`foveon_2003`])
    let look_2003 = foveon_2003::Look::for_photo(cal, s).filter(|_| !scene);
    let mix = s.normalized_mix();
    let fill = fill_map.filter(|_| s.fill_light != 0.0).map(|map| (map, filllight::FillLightCurve::new(s.fill_light)));
    let ev = 1.0f32; // exposure is in the tone curve
    let out_m = output_q12(cal);
    // Sigma's sharpness slider: on the counts before everything else
    // (sharpness 0 → nothing to do, bit-identical to the base).
    let sharp = counts.detail.as_deref().filter(|d| !counts.mono && d.l.len() == counts.width * counts.height).and_then(|d| Some((d, d.amounts(s.sigma_sharpness)?)));
    // alternative sharpening form (test switch GRAINEO_MERRILL_NEW=sharpness)
    let sharp_own = sharp.is_some() && x3f_core::merrill_new::active("sharpness");
    // Highlight neutralisation as in [`render`]: there the sensor level is taken from the normalised
    // raw values; here from the counts converted back to camera space, divided
    // by the same gain (count scale · white balance · saturation).
    let k = s.highlight_neutralize.clamp(0.0, 1.0);
    let hc_own = k > 0.0 && x3f_core::merrill_new::active("hc");
    let sat = cal.saturation as f32;
    let level_div: [f32; 3] = std::array::from_fn(|c| 1.0 / ((cal.count_scale * cal.wb_gain[c]) as f32 * sat).max(1e-6));
    // Grey base of Sigma's monochrome processing: grey image (mix, sharpening) computed first
    let grey = counts.mono.then(|| mono::grey(counts, s));
    let (mut data, mut scene_data) = out_buffers(counts.width * counts.height * 3, mode_out.float_buffer());
    // Experimental noise-aware brightening (GRAINEO_LIFT, only with GRAINEO_NO_DISK_CACHE, see lift.rs)
    let lifted = lift::from_env()
        .filter(|_| std::env::var_os("GRAINEO_NO_DISK_CACHE").is_some())
        .map(|p| lift::lift(&counts.data, counts.width, counts.height, &p));
    let src_data: &[f32] = lifted.as_deref().unwrap_or(&counts.data);
    // Classic sharpness in a downscaled preview (the counts carry only a marker with the scale, no
    // full-resolution high-pass): a high-pass of the preview's own linear codes
    let classic_preview_hp: Option<Vec<i16>> = classic_new_from.as_ref().and_then(|(_, m_from, hp, magnitude)| classic_preview_high_pass(counts, src_data, &to_cam, ratio, m_from, *hp, *magnitude, s.variant));
    // Dehaze: analysis handed in or attached to the counts (full base and its crops), else computed for this whole image
    let haze_own;
    let haze_field = match (haze.or(counts.haze.as_deref()), s.dehaze != 0.0) {
        (_, false) => None,
        (Some(f), true) => Some(f),
        (None, true) => {
            haze_own = companions::haze(companions::Picture::of(counts));
            Some(&haze_own)
        }
    };
    // fog of the scene: before every regulator, in count units ([`fog_counts`]); Classic does not take it yet
    let fog = classic_new_from.is_none().then(|| fog_counts::CountsFog::of(counts, s)).flatten();
    // white-normalised: the counts are output RGB (neutral = equal) unless `remap` changes colour mode or white balance
    let dz = haze_field.and_then(|f| f.at(s.dehaze, s.sky_protect, haze_norm(&cal.output_matrix(s).mul(&inv), [1.0; 3], cal.max_count())));
    // Noise brake for Fill Light: base/detail split of the input (see lift::Brake)
    let brake = s.noise_brake.exponents().filter(|_| s.fill_light > 0.0 && fill.is_some()).map(|(l, c)| lift::Brake::new(src_data, counts.width, counts.height, l, c));
    // Tone equalizer on the counts (white = highest count): mask handed in, attached, or computed for this image
    let hist = tone_eq::collector().filter(|_| s.view == View::Developed);
    let teq_mask = tone_eq::wanted(s).then(|| tone_eq::mask_for(toneq.or(counts.toneq.as_ref()), src_data, counts.width, counts.height, cal.max_count(), &s.tone_eq));
    let teq = teq_mask.as_ref().map(|m| tone_eq::Apply::new(&s.tone_eq, m, (s.exposure + quattro_exposure_offset(cal, s)) as f32, s.tone_eq_mask));
    let sh_mask = teq_mask.as_ref().filter(|_| sh_zones::sigma_wanted(s)).map(sh_zones::mask);
    // zones relative to the output: the count that the curve renders as middle gray sits at the zone of middle gray
    // (exposure and contrast are in the curve)
    let sh = sh_mask.as_ref().map(|m| sh_zones::apply(s, m, counts_neutral_mid(&tone, cal, s, counts, &to_cam)));
    let zone_map = hist.as_deref().and_then(|h| h.map(counts.width, counts.height));
    // too bright highlights back into the visible range, right before the gamut limit and the tone curve
    let shown = highlight_return::view::View::of(counts, max_count, cal, s, &tone, scene);
    let back = if shown.is_none() { highlight_return::Return::of(counts, max_count, cal, s, &tone, scene) } else { None };
    out_rows(&mut data, &mut scene_data, counts.width * 3, mode_out, cal).zip(src_data.par_chunks(counts.width * 3)).enumerate().for_each(|(y, (mut out, src))| {
        let mut zone_hist = hist.as_ref().map(|_| [0u32; tone_eq::HIST_BINS]);
        let zone_row = zone_map.filter(|m| m.row(y));
        for x in 0..counts.width {
            let mut p = [src[x * 3], src[x * 3 + 1], src[x * 3 + 2]];
            if let Some(g) = &grey {
                p = [g[y * counts.width + x]; 3];
            }
            if let Some((d, (amt0, amt))) = sharp {
                p = if sharp_own {
                    sharpness::own_sharpen_px(p, d.l[y * counts.width + x], amt - amt0)
                } else {
                    sharpness::resharpen_px(p, d.l[y * counts.width + x], amt0, amt)
                };
            }
            let px = y * counts.width + x;
            let mut bp = brake.as_ref().map(|b| b.base(px));
            if let Some(fog) = &fog {
                p = fog.pixel(p, x, y);
                bp = bp.map(|b| fog.pixel(b, x, y));
            }
            if let Some(dz) = &dz {
                p = dz.pixel(px, p);
                bp = bp.map(|b| dz.pixel(px, b));
            }
            if let (Some(h), Some(t)) = (zone_hist.as_mut(), &teq) {
                let z = t.zone_ev(x, y, p);
                h[tone_eq::hist_bin(z)] += 1;
                if let Some(m) = zone_row {
                    m.put(x, y, z);
                }
            }
            let te = match &teq {
                Some(t) if t.show => {
                    out.grey(x, t.mask_grey(x, y, p));
                    continue;
                }
                Some(t) => t.gain(x, y, p),
                None => 1.0,
            };
            let te = te * sh.as_ref().map_or(1.0, |t| t.gain(x, y, p));
            let f = ev * te * fill.as_ref().map_or(1.0, |(map, curve)| curve.factor(map[px]));
            let mut rgb = match (&brake, bp) {
                (Some(b), Some(bp)) => b.apply(p, bp, f),
                _ => [p[0] * f, p[1] * f, p[2] * f],
            };
            if grey.is_some() {
                // grey base: the grey value is final (colour settings during a switch show it neutral)
                let l = (rgb[0] + rgb[1] + rgb[2]) / 3.0;
                if let Some(v) = &shown {
                    out.shown(x, v.grey(x, y, p, l));
                } else if s.monochrome {
                    let l = l.clamp(0.0, mono_max);
                    out.mono(x, back.as_ref().map_or(l, |r| r.grey(x, y, p, l)), &tone, gamma);
                } else {
                    out.rgb(x, [l; 3], &tone, gamma, out_m.as_ref(), max_count);
                }
                continue;
            }
            if s.monochrome {
                let m = &to_cam;
                let v = [
                    (m[0] * rgb[0] + m[1] * rgb[1] + m[2] * rgb[2]) * ratio[0],
                    (m[3] * rgb[0] + m[4] * rgb[1] + m[5] * rgb[2]) * ratio[1],
                    (m[6] * rgb[0] + m[7] * rgb[1] + m[8] * rgb[2]) * ratio[2],
                ];
                let l = mono_luma(v, mix, iso, mono_max);
                if let Some(v) = &shown {
                    out.shown(x, v.grey(x, y, p, l));
                    continue;
                }
                let l = back.as_ref().map_or(l, |r| r.grey(x, y, p, l));
                out.mono(x, l, &tone, gamma);
                continue;
            }
            if let (Some((outp, m_from, hp, magnitude)), RowOut::Tone(o) | RowOut::Fine(o, _)) = (&classic_new_from, &mut out) {
                let m = &to_cam;
                let mut v = [
                    (m[0] * rgb[0] + m[1] * rgb[1] + m[2] * rgb[2]) * ratio[0],
                    (m[3] * rgb[0] + m[4] * rgb[1] + m[5] * rgb[2]) * ratio[1],
                    (m[6] * rgb[0] + m[7] * rgb[1] + m[8] * rgb[2]) * ratio[2],
                ];
                if s.vibrance != 0.0 {
                    v = apply_presence(v, 0.0, s.vibrance);
                }
                let m = m_from;
                let lin: [f32; 3] = std::array::from_fn(|r| m[r * 3] * v[0] + m[r * 3 + 1] * v[1] + m[r * 3 + 2] * v[2]);
                let hp_px = hp.map(|hp| hp[px]).or_else(|| classic_preview_hp.as_ref().map(|v| v[px]));
                let from_px = match hp_px {
                    Some(h) => outp.pixel_with_sharpness(lin, h, *magnitude),
                    None => outp.pixel(lin.map(|l| l.round() as i32)),
                };
                o[x * 3..x * 3 + 3].copy_from_slice(&from_px);
                continue;
            }
            if let Some(m) = &remap {
                let input = rgb;
                rgb = [
                    m[0] * rgb[0] + m[1] * rgb[1] + m[2] * rgb[2],
                    m[3] * rgb[0] + m[4] * rgb[1] + m[5] * rgb[2],
                    m[6] * rgb[0] + m[7] * rgb[1] + m[8] * rgb[2],
                ];
                if let Some(r) = &floor_ref {
                    rgb = [analog::exposure_floor(rgb[0], r[0] * input[0] + r[1] * input[1] + r[2] * input[2]); 3];
                }
            }
            if let Some(fr) = &spp_fringe {
                rgb = fr.apply(rgb);
            }
            if let Some(look) = &look_2003 {
                rgb = look.pixel(rgb, max_count);
            }
            if presence {
                rgb = apply_presence(rgb, s.saturation, s.vibrance);
            }
            if k > 0.0 {
                let m = &to_cam;
                let q = [p[0] * f, p[1] * f, p[2] * f];
                let cam = [
                    m[0] * q[0] + m[1] * q[1] + m[2] * q[2],
                    m[3] * q[0] + m[4] * q[1] + m[5] * q[2],
                    m[6] * q[0] + m[7] * q[1] + m[8] * q[2],
                ];
                let lv = [cam[0] * level_div[0], cam[1] * level_div[1], cam[2] * level_div[2]];
                let level = 0.03125 * lv[0] + 0.03125 * lv[1] + 0.9375 * lv[2];
                let t = if hc_own { hc_own_weight(lv) * k } else { ((level - 0.62) / 0.24).clamp(0.0, 1.0) * k };
                if t > 0.0 {
                    let v = [cam[0] * ratio[0], cam[1] * ratio[1], cam[2] * ratio[2]];
                    let gray = if hc_own { v[0].max(v[1]).max(v[2]) } else { 0.25 * v[0] + 0.5 * v[1] + 0.25 * v[2] };
                    for c in &mut rgb {
                        *c += t * (gray - *c);
                    }
                }
            }
            if let Some(v) = &shown {
                out.shown(x, v.pixel(x, y, p, rgb));
                continue;
            }
            if let Some(r) = &back {
                rgb = r.pixel(x, y, p, rgb);
            }
            if let Some(w) = gamut_white {
                rgb = highlight_gamut(rgb, w);
            }
            out.rgb(x, rgb, &tone, gamma, out_m.as_ref(), max_count);
        }
        if let (Some(h), Some(k)) = (&zone_hist, &hist) {
            k.add(h);
        }
    });
    RenderOut::new(counts.width, counts.height, data, scene_data, mode_out.float_buffer())
}

/// Sigma's Classic output step for these settings ([`classic_new::output`]): the step, the matrix from the counts to the
/// chain's linear codes, the chain's high-pass where it fits the counts and the sharpness is not neutral, and the
/// sharpness amount. `None` without the chain's output step (other cameras, or the chain was not available).
fn classic_output<'a>(counts: &'a Linear, cal: &Calibration, s: &Settings, mode: &calib::ColorMode) -> Option<(std::sync::Arc<classic_new::output::Output>, [f32; 9], Option<&'a [i16]>, i32)> {
    let (c, basis) = mode.classic.as_deref().zip(mode.classic_output.as_deref())?;
    let k: [f64; 3] = std::array::from_fn(|i| c.wb_gain[i] / (c.k_raw[i] * cal.wb_gain[i]));
    let g: [f64; 3] = std::array::from_fn(|i| cal.count_scale * cal.wb_gain[i] * cal.saturation);
    let m: [f32; 9] = std::array::from_fn(|i| (f64::from(c.a[i]) / (k[i % 3] * g[i % 3]) * 4096.0) as f32);
    // colour adjustment: the gains behind temperature/tint (their scale does not matter, the step
    // normalises them to the image mean); saturation in the settings is half of Sigma's slider
    let slider = classic_new::output::Slider {
        exposure: s.exposure,
        contrast: s.contrast,
        shadows: s.shadow,
        highlights: s.highlight,
        whites: s.raw.whites,
        blacks: s.raw.blacks,
        saturation: f64::from(s.saturation) * 2.0,
        sharpness: f64::from(s.sigma_sharpness),
        fill_light: f64::from(s.fill_light),
        color_balance: calib::temp_tint_gains(s.wb_temp, s.wb_tint),
    };
    // sharpness: the chain ran with amount 1.0; its high-pass rides along with the counts and is
    // added again with the slider's amount (full resolution and crops; downscaled previews get a
    // high-pass of their own, [`classic_preview_high_pass`])
    let hp = counts.detail.as_deref().filter(|d| d.is_classic_high_pass() && d.l.len() == counts.width * counts.height).map(|d| d.l.as_slice());
    let magnitude = classic_new::detail::magnitude(sharpness::quantize(s.sigma_sharpness));
    Some((basis.output(&slider, false, s.variant, s.profile_amount), m, hp.filter(|_| magnitude != 1 << 14), magnitude))
}

/// Classic sharpness in a downscaled preview (the counts carry only a marker with the scale, no full-resolution
/// high-pass): a high-pass of the preview's own linear codes. `None` where the chain's high-pass fits or the sharpness
/// is neutral.
#[allow(clippy::too_many_arguments)]
fn classic_preview_high_pass(counts: &Linear, src: &[f32], to_cam: &[f32; 9], ratio: [f32; 3], m_from: &[f32; 9], chain_hp: Option<&[i16]>, magnitude: i32, variant: RenderVariant) -> Option<Vec<i16>> {
    if chain_hp.is_some() || magnitude == 1 << 14 {
        return None;
    }
    let d = counts.detail.as_deref().filter(|d| d.is_classic_high_pass() && d.l.is_empty())?;
    let m = to_cam;
    let codes: Vec<[f32; 3]> = src
        .par_chunks(3)
        .map(|p| {
            let v = [
                (m[0] * p[0] + m[1] * p[1] + m[2] * p[2]) * ratio[0],
                (m[3] * p[0] + m[4] * p[1] + m[5] * p[2]) * ratio[1],
                (m[6] * p[0] + m[7] * p[1] + m[8] * p[2]) * ratio[2],
            ];
            std::array::from_fn(|r| m_from[r * 3] * v[0] + m_from[r * 3 + 1] * v[1] + m_from[r * 3 + 2] * v[2])
        })
        .collect();
    Some(classic_new::detail::preview_high_pass(&codes, counts.width, counts.height, d.scale, variant))
}

/// Sigma's output stage of [`render_counts`] / [`render_counts_fine_with_haze`] on the graphics card
/// ([`sigma_out`]`_gpu`), for `region` of `counts` (`None` = whole image) with the Fill Light map `fill_map` of the whole
/// image; the 16-bit result stays on the card. `None` when a step outside the kernel is on (the whole stage then
/// computes on the processor), the image is small, or the card cannot. `keep`: leave the counts on the card for the
/// next rendering (the base and the fitted preview).
#[allow(clippy::too_many_arguments)]
pub fn gpu_output(counts: &Linear, region: Option<[usize; 4]>, cal: &Calibration, s: &Settings, mode_matrix: &Mat3, fill_map: Option<&[f32]>, fine: bool, keep: bool) -> Option<sigma_out_gpu::Output> {
    sigma_out_gpu::settled(|| counts_output(counts, region, cal, s, mode_matrix, fill_map, fine, keep)).ok()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn counts_output(counts: &Linear, region: Option<[usize; 4]>, cal: &Calibration, s: &Settings, mode_matrix: &Mat3, fill_map: Option<&[f32]>, fine: bool, keep: bool) -> sigma_out_gpu::OnCard<sigma_out_gpu::Output> {
    gpu_output_as(counts, region, cal, s, Some(mode_matrix), fill_map, None, None, if fine { Out::Fine } else { Out::Tone }, keep)
}

/// [`counts_output`] for the wide-gamut display and export: the output of [`render_counts_wide_with_haze`] (`fine`:
/// [`render_counts_wide_fine_with_haze`]) as extended sRGB-encoded floats on the card
/// ([`sigma_out_gpu::Output::read_f32`], or on into [`look::wide::apply_resident`]). `None` as there, and for
/// monochrome and Classic cameras (no wide output). `haze` / `toneq`: the analyses of the whole image when they do not
/// travel with `counts` (Sigma's base keeps them beside its counts), as in [`render_counts_wide_with_haze`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn counts_output_wide(counts: &Linear, region: Option<[usize; 4]>, cal: &Calibration, s: &Settings, mode_matrix: &Mat3, fill_map: Option<&[f32]>, haze: Option<&dehaze::HazeField>, toneq: Option<&tone_eq::Mask>, fine: bool, keep: bool) -> sigma_out_gpu::OnCard<sigma_out_gpu::Output> {
    gpu_output_as(counts, region, cal, s, Some(mode_matrix), fill_map, haze, toneq, Out::Wide { fine }, keep)
}

/// [`render`] of the own pipeline's sensor layers (the fast preview, every picture without noise reduction) on the
/// graphics card, like [`counts_output`]; `fine`: [`render_fine`].
pub(crate) fn own_output(lin: &Linear, region: Option<[usize; 4]>, cal: &Calibration, s: &Settings, fill_map: Option<&[f32]>, fine: bool) -> sigma_out_gpu::OnCard<sigma_out_gpu::Output> {
    gpu_output_as(lin, region, cal, s, None, fill_map, None, None, if fine { Out::Fine } else { Out::Tone }, true)
}

/// [`own_output`] with the wide-gamut output ([`render_wide`]).
pub(crate) fn own_output_wide(lin: &Linear, region: Option<[usize; 4]>, cal: &Calibration, s: &Settings, fill_map: Option<&[f32]>, fine: bool) -> sigma_out_gpu::OnCard<sigma_out_gpu::Output> {
    gpu_output_as(lin, region, cal, s, None, fill_map, None, None, Out::Wide { fine }, true)
}

/// The zone histogram (and zone map) of the tone equalizer graph for an output computed on the card: the same zone
/// brightness per pixel as the processor path counts in its loop ([`render_counts_impl`]: counts, dehaze, the mask), in
/// a pass of its own (whole counts only).
fn counts_zone_pass(counts: &Linear, white: f32, cal: &Calibration, s: &Settings, dz: Option<&dehaze::Dehaze>, fog: Option<&fog_counts::CountsFog>, toneq: Option<&tone_eq::Mask>, sink: &tone_eq::HistSink) {
    let (w, h) = (counts.width, counts.height);
    let mask = tone_eq::mask_for(toneq.or(counts.toneq.as_ref()), &counts.data, w, h, white, &s.tone_eq);
    let teq = tone_eq::Apply::new(&s.tone_eq, &mask, (s.exposure + quattro_exposure_offset(cal, s)) as f32, false);
    let data = &counts.data;
    sink.add_image(&teq, w, h, |x, y| {
        let i = (y * w + x) * 3;
        let mut p = [data[i], data[i + 1], data[i + 2]];
        if let Some(f) = fog {
            p = f.pixel(p, x, y);
        }
        match dz {
            Some(dz) => dz.pixel(y * w + x, p),
            None => p,
        }
    });
}

/// The steps of Sigma's output stage that only exist on the processor, by the settings alone. `fill`: a Fill Light map is there.
pub(crate) fn settings_on_processor(s: &Settings, fill: bool) -> Option<&'static str> {
    if s.noise_brake.exponents().is_some() && s.fill_light > 0.0 && fill {
        Some("noise brake")
    } else if tone_eq::wanted(s) && s.tone_eq_mask {
        // only the mask view; a zone histogram for the panel's graph is counted beside the card in its own pass
        // ([`counts_zone_pass`]), so an open graph never sends the whole output to the processor
        Some("tone equalizer mask view")
    } else if s.highlight_neutralize > 0.0 && x3f_core::merrill_new::active("hc") {
        // the own highlight-control form (test switch)
        Some("highlight control (test form)")
    } else if s.spp_defringe.prepare().is_some() {
        Some("fringe correction")
    } else {
        None
    }
}

/// `mode_matrix`: the colour matrix the counts were made with; `None`: `counts` are the sensor layers of the own pipeline
/// ([`render_impl`]), relative to saturation.
#[allow(clippy::too_many_arguments)]
fn gpu_output_as(counts: &Linear, region: Option<[usize; 4]>, cal: &Calibration, s: &Settings, mode_matrix: Option<&Mat3>, fill_map: Option<&[f32]>, haze: Option<&dehaze::HazeField>, toneq: Option<&tone_eq::Mask>, mode_out: Out, keep: bool) -> sigma_out_gpu::OnCard<sigma_out_gpu::Output> {
    use pools::compute_path::Cause;
    if !sigma_out_gpu::enabled() {
        return Err(pools::compute_path::cause(pools::Stage::SigmaOut));
    }
    if s.view != View::Developed {
        return Err(Cause::Planned("view"));
    }
    if counts.mono {
        return Err(Cause::Planned("grey base"));
    }
    let s = &*reveal::with_its_film(s);
    let s = &*analog::treatment(cal, s);
    let wide = matches!(mode_out, Out::Wide { .. });
    let fine = matches!(mode_out, Out::Fine | Out::Wide { fine: true });
    let shown = reveal::of_return(s);
    let scene = shown && s.film.is_active();
    if wide && (s.monochrome || cal.is_classic()) {
        return Err(Cause::Planned("no wide output"));
    }
    let mode = cal.mode(s.color_mode.as_deref());
    // the Classic output step only for the 16-bit output (as `render_counts_impl`)
    let of_counts = mode_matrix.is_some();
    let classic = of_counts && !wide && mode.classic.is_some() && mode.classic_output.is_some() && !s.monochrome && !s.is_linear();
    let sharp = counts.detail.as_deref().filter(|d| of_counts && d.l.len() == counts.width * counts.height).and_then(|d| d.amounts(s.sigma_sharpness)).is_some();
    let fill = fill_map.filter(|_| s.fill_light != 0.0);
    if sharp {
        return Err(Cause::Planned("sharpness"));
    }
    if of_counts && lift::from_env().is_some() && std::env::var_os("GRAINEO_NO_DISK_CACHE").is_some() {
        return Err(Cause::Planned("lift"));
    }
    if let Some(what) = settings_on_processor(s, fill.is_some()) {
        return Err(Cause::Planned(what));
    }
    if s.fill_light != 0.0 && fill.is_none() {
        return Err(Cause::Planned("fill light map missing"));
    }
    let zone_sink = tone_eq::collector().filter(|_| tone_eq::wanted(s));
    if zone_sink.is_some() && region.is_some() {
        // a crop never collects the graph's histogram (only the preview render does): as before, on the processor
        return Err(Cause::Planned("zone histogram of a crop"));
    }
    let tone = output_tone(cal, s, mode);
    let max_count = cal.max_count();
    // what differs between the counts of Sigma's base and the layers of the own pipeline: the value of white, the way to
    // RGB, the neutral of the output in the source
    let own = (!of_counts).then(|| OwnStage::of(counts, cal, s, mode_out, scene, &tone));
    let white = if of_counts { max_count } else { 1.0 };
    let inv = mode_matrix.and_then(|m| m.inverse()).unwrap_or(Mat3::IDENTITY);
    let (remap, floor_ref) = match &own {
        Some(o) => (Some(o.to_rgb.to_f32()), o.floor_ref),
        None => output_remap(cal, s, &inv, scene),
    };
    if floor_ref.is_some() {
        return Err(Cause::Planned("film exposed from the layers"));
    }
    let gamut = own.as_ref().map_or_else(|| gamut_white(cal, s, mode_out, &tone, max_count), |o| o.gamut_white);
    let presence = s.saturation != 0.0 || s.vibrance != 0.0;
    // the look "Foveon 2003" of Merrill and Quattro (output stage only, as on the processor)
    let look_2003 = foveon_2003::Look::for_photo(cal, s).filter(|_| !scene);
    // dehaze: analysis attached to the counts (base and preview) or computed for them, as in `render_counts_impl`
    let dehaze = (s.dehaze != 0.0)
        .then(|| {
            let computed;
            let field = match haze.or(counts.haze.as_deref()) {
                Some(f) => f,
                None => {
                    computed = companions::haze(companions::Picture::of(counts));
                    &computed
                }
            };
            let norm = match &own {
                Some(o) => haze_norm(&o.to_rgb, o.gain, white),
                None => haze_norm(&cal.output_matrix(s).mul(&inv), [1.0; 3], white),
            };
            field.at(s.dehaze, s.sky_protect, norm)
        })
        .flatten();
    // tone equalizer and Shadows/Highlights of process 5 (an added curve on its own mask): the gains of `tone_eq::Apply`
    // packed as for the Bayer/X-Trans output stage ([offset of the second pack, first pack, second pack]); positions
    // are those of the whole counts, so the mask is the one of the whole image
    let teq = tone_eq::wanted(s)
        .then(|| {
            let mask = tone_eq::mask_for(toneq.or(counts.toneq.as_ref()), &counts.data, counts.width, counts.height, white, &s.tone_eq);
            let eq = tone_eq::needed(s).then(|| tone_eq::Apply::new(&s.tone_eq, &mask, (s.exposure + quattro_exposure_offset(cal, s)) as f32, false)).filter(|a| a.active());
            if eq.as_ref().is_some_and(|a| a.pack()[tone_eq::PACK_EXTRA] != 0.0) {
                return Err(());
            }
            let sh_mask = sh_zones::sigma_wanted(s).then(|| sh_zones::mask(&mask));
            let sh = sh_mask.as_ref().map(|m| {
                let mid = own.as_ref().map_or_else(|| counts_neutral_mid(&tone, cal, s, counts, &inv.to_f32()), |o| own_neutral_mid(&tone, cal, s, o.gain));
                sh_zones::apply(s, m, mid)
            });
            let packs: Vec<Vec<f32>> = [eq, sh].into_iter().flatten().map(|a| a.pack()).collect();
            let Some(first) = packs.first() else { return Ok(None) };
            let mut v = vec![if packs.len() > 1 { (1 + first.len()) as f32 } else { 0.0 }];
            for p in &packs {
                v.extend_from_slice(p);
            }
            Ok(Some(v))
        })
        .transpose();
    let Ok(teq) = teq else {
        return Err(Cause::Planned("tone equalizer detail"));
    };
    let teq = teq.flatten();

    let neutralize = s.highlight_neutralize.clamp(0.0, 1.0);
    let sat = cal.saturation as f32;
    let level_div: [f32; 3] = std::array::from_fn(|c| 1.0 / ((cal.count_scale * cal.wb_gain[c]) as f32 * sat).max(1e-6));
    // the wide output takes the float matrix as the fine one, never the Q12 one (`RowOut::Wide`)
    let q12 = output_q12(cal).filter(|_| !fine && !wide);
    let adobe = cal.output_to_srgb.map(|m| m.to_f32()).filter(|_| fine || wide);
    let flag = |on: bool, f: u32| if on { f } else { 0 };
    let flags = flag(remap.is_some(), sigma_out_gpu::F_REMAP)
        | flag(presence, sigma_out_gpu::F_PRESENCE)
        | flag(gamut.is_some(), sigma_out_gpu::F_GAMUT)
        | flag(q12.is_some(), sigma_out_gpu::F_Q12)
        | flag(fill.is_some(), sigma_out_gpu::F_FILL)
        | flag(s.monochrome, sigma_out_gpu::F_MONO)
        | flag(fine, sigma_out_gpu::F_FINE)
        | flag(adobe.is_some(), sigma_out_gpu::F_ADOBE)
        | flag(dehaze.is_some(), sigma_out_gpu::F_DEHAZE)
        | flag(teq.is_some(), sigma_out_gpu::F_TEQ)
        | flag(neutralize > 0.0 && !s.monochrome, sigma_out_gpu::F_NEUTRALIZE)
        | flag(wide, sigma_out_gpu::F_WIDE)
        | flag(look_2003.is_some(), sigma_out_gpu::F_FOVEON_2003);
    // Classic: the chain's output step instead of the tone table (tables and fine alike, as on the processor)
    let classic_plan = classic.then(|| classic_output(counts, cal, s, &mode)).flatten().map(|(output, from_counts, hp, magnitude)| {
        let own = classic_preview_high_pass(counts, &counts.data, &inv.to_f32(), cal.wb_ratio(s).map(|r| r as f32), &from_counts, hp, magnitude, s.variant);
        let high_pass = match (hp, own) {
            (Some(h), _) => Some(sigma_out_gpu::HighPass::Chain(h)),
            (None, Some(o)) => Some(sigma_out_gpu::HighPass::Own(o)),
            (None, None) => None,
        };
        sigma_out_gpu::ClassicPlan { output, from_counts, high_pass, magnitude }
    });
    if classic && classic_plan.is_none() {
        return Err(Cause::Planned("output step of the older cameras missing"));
    }
    let flags = flags | flag(classic_plan.is_some(), sigma_out_gpu::F_CLASSIC);
    // fog of the scene, as on the processor (not with the Classic chain's output step)
    let scene_fog = fog_counts::CountsFog::of(counts, s).filter(|_| of_counts && classic_plan.is_none());
    let fog = scene_fog.as_ref().map(|f| f.pack());
    let flags = flags | flag(fog.is_some(), sigma_out_gpu::F_FOG);
    let back = highlight_return::Return::of(counts, white, cal, s, &tone, scene).map(|r| r.pack());
    if shown && back.is_none() {
        return Err(Cause::Planned("highlights not measured"));
    }
    let flags = flags | flag(back.is_some(), sigma_out_gpu::F_RETURN) | flag(shown, sigma_out_gpu::F_VIEW);
    let plan = sigma_out_gpu::Plan {
        flags,
        max_count,
        mono_max: if cal.is_prepared() { 65535.0 } else { 32767.0 },
        gamut_white: gamut.unwrap_or(0.0),
        saturation: s.saturation,
        vibrance: s.vibrance,
        iso: cal.grey_gain as f32,
        fill: filllight::FillLightCurve::new(s.fill_light).params(),
        remap: remap.unwrap_or([0.0; 9]),
        to_cam: inv.to_f32(),
        ratio: cal.output_ratio(s).map(|r| r as f32),
        mix: s.normalized_mix(),
        q12: q12.unwrap_or([0; 9]),
        adobe: adobe.unwrap_or([0.0; 9]),
        dehaze,
        neutralize,
        level_div,
        tone_eq: teq,
        tone,
        classic: classic_plan,
        look_2003,
        fog,
        back,
        own: own.map(|o| sigma_out_gpu::Own {
            gain: o.gain,
            glide: o.glide,
            fade: o.fade,
            axes: o.axes.map(|(a, encoded)| (a.numbers(), encoded)),
            quiet: o.dq.map(|d| d.pack()),
        }),
    };
    let out = sigma_out_gpu::run(counts, region, fill, &plan, keep)?;
    // only once the card made the output (a failure goes to the processor path, which counts the zones in its loop)
    if let Some(sink) = &zone_sink {
        counts_zone_pass(counts, white, cal, s, plan.dehaze.as_ref(), scene_fog.as_ref(), toneq, sink);
    }
    Ok(out)
}

/// Quattro: the count at which bright colours beyond the output range are brought into it by desaturating towards
/// white instead of clipping channels ([`highlight_gamut`]); `None` where channels clip (`GRAINEO_QUATTRO_GAMUT=0`).
fn gamut_white(cal: &Calibration, s: &Settings, mode_out: Out, tone: &[u16], max_count: f32) -> Option<f32> {
    (cal.is_quattro() && !s.monochrome && !matches!(mode_out, Out::Scene(_)) && std::env::var("GRAINEO_QUATTRO_GAMUT").map_or(true, |v| v != "0"))
        .then(|| tone_white(tone, max_count))
        .filter(|w| *w > 0.0)
}

/// Matrix from the counts (computed with the colour mode matrix whose inverse is `inv`) to the output: `None` when the
/// counts already are the output. Different colour mode or white balance than when computing the counts: back to
/// camera space, channel gain, new matrix. Layer mixer: our own layer→RGB matrix instead of Sigma's (see [`layers`]);
/// for the scene output (`scene`) of the analog mode its input matrix, plus the brightness reference of the exposure
/// floor (see [`analog::exposure_floor`]) as second value.
fn output_remap(cal: &Calibration, s: &Settings, inv: &Mat3, scene: bool) -> (Option<[f32; 9]>, Option<[f32; 9]>) {
    let ratio = cal.wb_ratio(s);
    let target = cal.output_matrix(s).mul(inv);
    let remap = (target.0.iter().zip(Mat3::IDENTITY.0.iter()).any(|(a, b)| (a - b).abs() > 1e-9)).then(|| target.to_f32());
    let analog_l = analog::layer_matrix(cal, s).filter(|_| scene);
    let floor_ref = analog_l.map(|_| analog::floor_reference(cal, s).mul(&Mat3::diag(ratio)).mul(inv).to_f32());
    let remap = match (analog_l, layers::active(s)) {
        (Some(l), _) => Some(analog::cam_to_input(cal, s, &l).mul(&Mat3::diag(ratio)).mul(inv).to_f32()),
        (None, Some(l)) => Some(layers::cam_to_rgb(cal, s, l).mul(&Mat3::diag(ratio)).mul(inv).to_f32()),
        (None, None) => remap,
    };
    (remap, floor_ref)
}

/// Alternative Highlight Control (test switch `GRAINEO_MERRILL_NEW=hc`), with the ramp of dcraw's
/// "adjust the brighter pixels" (D. Coffin, dcraw.c, GPL-2+): the weight rises with the level `hi` of the
/// brightest layer (relative to saturation) as `(1 − (1 − u)²)²`, `u = (hi − HC_START)/HC_WIDTH`, and the
/// pixel moves towards its brightest layer (neutral and bright, as in dcraw). Start and width measured
/// against the default form (`graineo-dev merrill-new-fit`, 7 Merrill files: rms of the weight 0.014).
#[inline]
fn hc_own_weight(levels: [f32; 3]) -> f32 {
    let hi = levels[0].max(levels[1]).max(levels[2]);
    let u = ((hi - HC_START) / HC_WIDTH).clamp(0.0, 1.0);
    let i = 1.0 - (1.0 - u) * (1.0 - u);
    i * i
}

/// Quick pipeline, Merrill: a layer standing at the sensor's clip level carries no colour information any more (the
/// top layer clips first; with its value too low the colour matrix turns bright foliage into flat full yellow without
/// any drawing). Such a pixel glides towards the bottom layer, i.e. towards neutral, as the highlight stage of the exact
/// pipeline does: weight = smoothstep of the brightest layer level `raw` (relative to sensor saturation) between
/// [`CLIP_GLIDE_START`] and 1, applied to the white-balanced layers `v`. Pixels below the start are returned unchanged.
#[inline]
fn glide_clipped(raw: [f32; 3], v: [f32; 3]) -> [f32; 3] {
    let hi = raw[0].max(raw[1]).max(raw[2]);
    if hi <= CLIP_GLIDE_START {
        return v;
    }
    let t = ((hi - CLIP_GLIDE_START) / (1.0 - CLIP_GLIDE_START)).min(1.0);
    let w = t * t * (3.0 - 2.0 * t);
    v.map(|c| c + w * (v[0] - c))
}

/// Quick pipeline, Quattro: the white-balanced layers `v` on their way to the neutral of the highest one, by its `level`
/// (share of the common white point). What lies beyond that point is lost there; the exact pipeline reconstructs it
/// ([`quattro_highlights`]).
#[inline]
fn fade_to_neutral(level: [f32; 3], v: [f32; 3]) -> [f32; 3] {
    let t = ((level[0].max(level[1]).max(level[2]) - FADE_START) / (FADE_END - FADE_START)).clamp(0.0, 1.0);
    let (w, most) = (t * t * (3.0 - 2.0 * t), v[0].max(v[1]).max(v[2]));
    v.map(|c| c + w * (most - c))
}

/// Start and end of [`fade_to_neutral`] (the end a little below the cut, which noise blurs).
const FADE_START: f32 = 0.85;
const FADE_END: f32 = 0.98;

/// Start of [`glide_clipped`] (layer level relative to sensor saturation).
const CLIP_GLIDE_START: f32 = 0.85;

/// [`hc_own_weight`]: start and width of the ramp (levels relative to saturation).
pub const HC_START: f32 = 0.61;
pub const HC_WIDTH: f32 = 0.34;

/// Quattro: exposure correction for the chosen white balance ([`Calibration::sigma_wb_ev`]): the white balance gains
/// are normalised to the middle layer (green = 1, the usual convention of raw converters).
fn quattro_exposure_offset(cal: &Calibration, s: &Settings) -> f64 {
    if cal.sigma_wb_ev.is_empty() {
        return 0.0;
    }
    let find = |n: &str| cal.sigma_wb_ev.iter().find(|(k, _)| k == n).map(|(_, v)| *v);
    s.white_balance.as_deref().and_then(find).or_else(|| find(&cal.wb_name)).unwrap_or(0.0)
}

/// Grey value of the monochrome mix (counts): mix, ISO factor, clamped.
#[inline]
fn mono_luma(v: [f32; 3], mix: [f32; 3], iso: f32, max: f32) -> f32 {
    ((mix[0] * v[0].max(0.0) + mix[1] * v[1].max(0.0) + mix[2] * v[2].max(0.0)) * iso).clamp(0.0, max)
}

/// Grey value of a pixel of the counts for black and white with the settings `s`, as the output stage mixes it.
pub(crate) fn grey_of_counts(cal: &Calibration, s: &Settings) -> impl Fn([f32; 3]) -> f32 + Sync {
    let m = cal.output_matrix(s).inverse().unwrap_or(Mat3::IDENTITY).to_f32();
    let (ratio, mix) = (cal.output_ratio(s).map(|r| r as f32), s.normalized_mix());
    let (iso, max) = (cal.grey_gain as f32, if cal.is_prepared() { 65535.0 } else { 32767.0 });
    move |p| {
        let v = std::array::from_fn(|i| (m[i * 3] * p[0] + m[i * 3 + 1] * p[1] + m[i * 3 + 2] * p[2]) * ratio[i]);
        mono_luma(v, mix, iso, max)
    }
}

/// Result of the output stage: finished with Sigma's tone curve or scene-linear for the film.
enum RenderOut {
    Tone(Rgb16),
    Scene(Linear),
}

impl RenderOut {
    fn new(width: usize, height: usize, data: Vec<u16>, scene_data: Vec<f32>, scene: bool) -> Self {
        if scene {
            RenderOut::Scene(Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width, height, data: scene_data, detail: None })
        } else {
            RenderOut::Tone(Rgb16 { width, height, data })
        }
    }
    fn tone(self) -> Rgb16 {
        match self {
            RenderOut::Tone(img) => img,
            RenderOut::Scene(_) => unreachable!("Tonkurven-Ausgabe erwartet"),
        }
    }
    fn scene(self) -> Linear {
        match self {
            RenderOut::Scene(lin) => lin,
            RenderOut::Tone(_) => unreachable!("szenen-lineare Ausgabe erwartet"),
        }
    }
}

/// Output buffer: only the one needed is allocated.
fn out_buffers(n: usize, scene: bool) -> (Vec<u16>, Vec<f32>) {
    if scene { (Vec::new(), vec![0f32; n]) } else { (vec![0u16; n], Vec::new()) }
}

/// Rows of the output buffer as a parallel sequence of [`RowOut`].
fn out_rows<'a>(
    data: &'a mut [u16],
    scene_data: &'a mut [f32],
    row: usize,
    mode: Out,
    cal: &Calibration,
) -> impl IndexedParallelIterator<Item = RowOut<'a>> {
    use rayon::iter::Either;
    // Adobe RGB shots: the counts are interpreted as Adobe RGB (as SPP does) → linear to sRGB
    let adobe = cal.output_to_srgb.map(|m| m.to_f32());
    match mode {
        Out::Tone | Out::Fine => {
            let fine = matches!(mode, Out::Fine);
            Either::Left(data.par_chunks_mut(row).map(move |r| if fine { RowOut::Fine(r, adobe) } else { RowOut::Tone(r) }))
        }
        Out::Wide { .. } | Out::Scene(_) => Either::Right(scene_data.par_chunks_mut(row).map(move |r| match mode {
            Out::Wide { fine } => RowOut::Wide(r, fine, adobe),
            Out::Scene(gain) => RowOut::Scene(r, gain, adobe),
            _ => unreachable!(),
        })),
    }
}

/// Target of an image row: Sigma's tone curve + gamma (16 bit) or scene-linear (film simulation;
/// factor to middle grey 0.184 and optional Adobe RGB→sRGB matrix).
enum RowOut<'a> {
    Tone(&'a mut [u16]),
    /// 16 bit with interpolated tone curve and exact gamma; optional output matrix in float
    Fine(&'a mut [u16], Option<[f32; 9]>),
    /// extended sRGB-encoded floats (wide-gamut export); `bool`: interpolate the tone curve
    Wide(&'a mut [f32], bool, Option<[f32; 9]>),
    Scene(&'a mut [f32], f32, Option<[f32; 9]>),
}

/// Kind of output of the render stage.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Out {
    /// Sigma's tone curve and gamma tables, 16 bit
    Tone,
    /// as `Tone`, but interpolated tone curve and exact gamma (true 16-bit gradations)
    Fine,
    /// extended sRGB-encoded floats for wide-gamut exports
    Wide { fine: bool },
    /// scene-linear for the film simulation and float exports (gain to middle grey)
    Scene(f32),
}

impl Out {
    fn is_tone(self) -> bool {
        matches!(self, Out::Tone | Out::Fine)
    }
    fn float_buffer(self) -> bool {
        matches!(self, Out::Wide { .. } | Out::Scene(_))
    }
}

/// Tone curve between its table entries (linear interpolation over the counts).
#[inline]
fn tone_fine(v: f32, tone: &[u16]) -> f32 {
    let v = v.max(0.0);
    let i = v as usize;
    if i + 1 >= tone.len() {
        return tone[tone.len() - 1] as f32;
    }
    let f = v - i as f32;
    tone[i] as f32 + f * (tone[i + 1] as f32 - tone[i] as f32)
}

/// Tone curve over the whole real axis for wide-gamut output: inside `0..=max` as in the 16-bit
/// output (table or interpolated), above `max` continued proportionally, below 0 point-symmetric.
#[inline]
fn tone_wide(v: f32, tone: &[u16], max: f32, fine: bool) -> f32 {
    let at = |a: f32| if fine { tone_fine(a, tone) } else { tone[sigma_out::tone_index(a)] as f32 };
    let a = v.abs();
    let t = if a <= max { at(a) } else { at(max) * a / max.max(1.0) };
    if v < 0.0 { -t } else { t }
}

/// Exact sRGB gamma of a tone value (scale of Sigma's table: value / 65536), rounded to 16 bits.
#[inline]
fn gamma_fine(t: f32) -> u16 {
    (srgb_encode((t / 65536.0).clamp(0.0, 1.0)) * 65535.0 + 0.5) as u16
}

#[inline]
fn mat_px(m: &[f32; 9], v: [f32; 3]) -> [f32; 3] {
    [m[0] * v[0] + m[1] * v[1] + m[2] * v[2], m[3] * v[0] + m[4] * v[1] + m[5] * v[2], m[6] * v[0] + m[7] * v[1] + m[8] * v[2]]
}

impl RowOut<'_> {
    #[inline]
    fn mono(&mut self, x: usize, l: f32, tone: &[u16], gamma: &[u16]) {
        match self {
            RowOut::Tone(out) => out[x * 3..x * 3 + 3].fill(gamma[tone[sigma_out::tone_index(l)] as usize]),
            RowOut::Fine(out, _) => out[x * 3..x * 3 + 3].fill(gamma_fine(tone_fine(l, tone))),
            RowOut::Wide(out, fine, _) => out[x * 3..x * 3 + 3].fill(graineo_color::srgb_encode(tone_wide(l, tone, (tone.len() - 1) as f32, *fine) / 65536.0)),
            RowOut::Scene(out, k, _) => out[x * 3..x * 3 + 3].fill(l * *k),
        }
    }

    /// A neutral grey `v` (display-encoded 0 … 1) at pixel `x`, past the tone curve (tone equalizer "show mask").
    fn grey(&mut self, x: usize, v: f32) {
        self.shown(x, [v; 3]);
    }

    /// The same for a colour (the picture of "Lichter zurückholen").
    fn shown(&mut self, x: usize, v: [f32; 3]) {
        let v = v.map(|v| v.clamp(0.0, 1.0));
        match self {
            RowOut::Tone(out) | RowOut::Fine(out, _) => out[x * 3..x * 3 + 3].copy_from_slice(&v.map(|v| (v * 65535.0 + 0.5) as u16)),
            RowOut::Wide(out, ..) => out[x * 3..x * 3 + 3].copy_from_slice(&v),
            RowOut::Scene(out, ..) => out[x * 3..x * 3 + 3].copy_from_slice(&v.map(|v| v.powf(2.2))),
        }
    }

    /// A change of the finished (gamma-encoded) 16-bit row of `w` pixels; not for the film input.
    fn encoded_row(&mut self, w: usize, f: impl Fn(&mut [u16])) {
        match self {
            RowOut::Tone(out) | RowOut::Fine(out, _) => f(&mut out[..w * 3]),
            // on the clipped 16-bit pixels; the change is carried over to the extended values
            RowOut::Wide(out, ..) => {
                let p = &mut out[..w * 3];
                let q: Vec<u16> = p.iter().map(|v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).collect();
                let mut r = q.clone();
                f(&mut r);
                for i in 0..p.len() {
                    p[i] += (r[i] as f32 - q[i] as f32) / 65535.0;
                }
            }
            RowOut::Scene(..) => {}
        }
    }

    #[inline]
    fn rgb(&mut self, x: usize, rgb: [f32; 3], tone: &[u16], gamma: &[u16], m: Option<&[i32; 9]>, max_count: f32) {
        match self {
            RowOut::Tone(out) => write_px(&mut out[x * 3..x * 3 + 3], rgb, tone, gamma, m, max_count),
            RowOut::Fine(out, adobe) => {
                let t = rgb.map(|v| tone_fine(v.clamp(0.0, max_count), tone));
                let t = match adobe {
                    Some(a) => mat_px(a, t),
                    None => t,
                };
                for c in 0..3 {
                    out[x * 3 + c] = gamma_fine(t[c]);
                }
            }
            RowOut::Wide(out, fine, adobe) => {
                let t = rgb.map(|v| tone_wide(v, tone, max_count, *fine));
                let t = match adobe {
                    Some(a) => mat_px(a, t),
                    None => t,
                };
                for c in 0..3 {
                    out[x * 3 + c] = graineo_color::srgb_encode(t[c] / 65536.0);
                }
            }
            RowOut::Scene(out, k, adobe) => {
                let v = match adobe {
                    Some(a) => [
                        a[0] * rgb[0] + a[1] * rgb[1] + a[2] * rgb[2],
                        a[3] * rgb[0] + a[4] * rgb[1] + a[5] * rgb[2],
                        a[6] * rgb[0] + a[7] * rgb[1] + a[8] * rgb[2],
                    ],
                    None => rgb,
                };
                out[x * 3..x * 3 + 3].copy_from_slice(&[v[0] * *k, v[1] * *k, v[2] * *k]);
            }
        }
    }
}

/// Smallest count that the tone curve `tone` renders at least as bright as middle gray (18.45 % of output white,
/// linear): where middle gray sits among the counts.
fn tone_mid(tone: &[u16]) -> f32 {
    tone.iter().position(|&v| v as f32 >= raw::tone::MID_GRAY * 65535.0).map_or(1.0, |i| i.max(1) as f32)
}

/// Count of a neutral in `counts` that the output renders as middle gray ([`tone_mid`] is the count at the curve). In
/// black and white from colour counts (Quattro, Classic) the neutral first goes back to the camera channels (`to_cam`),
/// through the layer mix and the ISO factor; the grey base of Merrill holds the finished grey value already.
fn counts_neutral_mid(tone: &[u16], cal: &Calibration, s: &Settings, counts: &Linear, to_cam: &[f32; 9]) -> f32 {
    let mid = tone_mid(tone);
    if !s.monochrome || counts.mono {
        return mid;
    }
    let ratio = cal.output_ratio(s);
    let neutral = std::array::from_fn(|r| (to_cam[r * 3] + to_cam[r * 3 + 1] + to_cam[r * 3 + 2]) * ratio[r] as f32);
    mid / mono_luma(neutral, s.normalized_mix(), cal.grey_gain as f32, f32::MAX).max(1e-6)
}

/// Smallest count at which the tone curve `tone` reaches its top value (output white), at most `max_count`.
fn tone_white(tone: &[u16], max_count: f32) -> f32 {
    let n = (max_count as usize + 1).min(tone.len());
    let Some(&top) = tone[..n].iter().max() else {
        return 0.0;
    };
    tone[..n].iter().position(|&t| t >= top).map_or(0.0, |i| i as f32)
}

/// [`highlight_gamut`]: chroma (relative to the largest that fits) from which it is compressed softly.
const GAMUT_SOFT: f32 = 0.8;
/// [`highlight_gamut`]: share of white from which the luminance of coloured pixels rolls off towards white.
const GAMUT_SHOULDER: f32 = 0.9;
/// From this share of the output white on, [`highlight_gamut`] starts.
const GAMUT_KNEE: f32 = 0.8;

/// Bright colours that leave the output range (a channel above `white` or below 0, linear RGB counts). Clipping
/// each channel turns a bright saturated colour into a flat full tone (0/255/255) without any drawing. Instead the
/// pixel is split into its luminance `y` and its chroma `rgb − y` (hue kept):
/// - the target luminance follows `y` up to white; for coloured pixels it rolls off softly above [`GAMUT_SHOULDER`]
///   · `white` towards white (never reaching it), so a colour brighter than white stays a light colour, distinct from
///   white text on it, and still gets lighter the brighter it is;
/// - the chroma is compressed softly from [`GAMUT_SOFT`] of the largest that fits on, and then only reduced as far as
///   the target luminance needs to fit into the output range: the output brightens monotonically with the input
///   (no plateau where different brightnesses map to one colour, no steps when the input varies slightly);
/// - the chroma never exceeds that of the clipped pixel (max − min after clipping), so areas that clipping shows
///   white stay white;
/// - pixels inside the output range with moderate chroma and neutral pixels up to white are unchanged.
/// The change fades in with smoothstep between [`GAMUT_KNEE`] · `white` and `white` of the largest channel; darker
/// pixels are unchanged.
#[inline]
fn highlight_gamut(rgb: [f32; 3], white: f32) -> [f32; 3] {
    let hi = rgb[0].max(rgb[1]).max(rgb[2]);
    let knee = GAMUT_KNEE * white;
    if hi <= knee {
        return rgb;
    }
    let soft = |x: f32, a: f32| if x <= a { x } else { a + (1.0 - a) * (1.0 - (-(x - a) / (1.0 - a)).exp()) };
    let y = (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]).max(0.0);
    let d = rgb.map(|v| v - y);
    let (d_hi, d_lo) = (d[0].max(d[1]).max(d[2]).max(0.0), d[0].min(d[1]).min(d[2]).min(0.0));
    let span = d_hi - d_lo;
    // chroma relative to the largest that fits (1 = touches black and white at once)
    let r = span / white;
    if r <= GAMUT_SOFT && rgb.iter().all(|v| (0.0..=white).contains(v)) {
        return rgb;
    }
    let mut k = if r <= GAMUT_SOFT { 1.0 } else { soft(r, GAMUT_SOFT) / r };
    // target luminance: as is for neutral pixels, with a soft shoulder for coloured ones
    let l = y / white;
    let c = (r / 0.25).min(1.0);
    let g = white * ((1.0 - c) * l.min(1.0) + c * soft(l, GAMUT_SHOULDER));
    if d_hi > 0.0 {
        k = k.min((white - g) / d_hi);
    }
    if d_lo < 0.0 {
        k = k.min(g / -d_lo);
    }
    // never more colourful than the clipped pixel
    let clipped = rgb.map(|v| v.clamp(0.0, white));
    let spread_clipped = clipped[0].max(clipped[1]).max(clipped[2]) - clipped[0].min(clipped[1]).min(clipped[2]);
    if k * span > spread_clipped {
        k = spread_clipped / span.max(1e-6);
    }
    let k = k.max(0.0);
    let fitted = d.map(|dc| g + k * dc);
    let t = ((hi - knee) / (white - knee)).clamp(0.0, 1.0);
    let t = t * t * (3.0 - 2.0 * t);
    std::array::from_fn(|c| rgb[c] + t * (fitted[c] - rgb[c]))
}

/// Saturation (uniform) and vibrance (stronger for pale colours) in the linear
/// output space, around the Rec. 709 luminance.
#[inline]
fn apply_presence(rgb: [f32; 3], saturation: f32, vibrance: f32) -> [f32; 3] {
    let y = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    let (mx, mn) = (rgb[0].max(rgb[1]).max(rgb[2]), rgb[0].min(rgb[1]).min(rgb[2]));
    let current = if mx > 1e-6 { ((mx - mn) / mx).clamp(0.0, 1.0) } else { 0.0 };
    let v = if vibrance > 0.0 { vibrance * (1.0 - current).powi(2) } else { vibrance * current };
    let k = ((1.0 + saturation) * (1.0 + v)).max(0.0);
    [y + (rgb[0] - y) * k, y + (rgb[1] - y) * k, y + (rgb[2] - y) * k]
}

/// Output matrix after the tone curve in Q12 as in SPP, only for Adobe RGB shots.
fn output_q12(cal: &Calibration) -> Option<[i32; 9]> {
    cal.output_to_srgb.map(|m| m.0.map(|v| v.fma(4096.0, 0.5) as i32))
}

/// Tone curve, optional output matrix (Q12), gamma for one pixel.
#[inline]
fn write_px(out: &mut [u16], rgb: [f32; 3], tone: &[u16], gamma: &[u16], m: Option<&[i32; 9]>, max_count: f32) {
    let t = rgb.map(|v| tone[sigma_out::tone_index(v.clamp(0.0, max_count))]);
    match m {
        None => {
            for c in 0..3 {
                out[c] = gamma[t[c] as usize];
            }
        }
        Some(m) => {
            for r in 0..3 {
                let mut sum = 2048_i32;
                for c in 0..3 {
                    sum = sum.wrapping_add(m[3 * r + c].wrapping_mul(t[c] as i32));
                }
                out[r] = gamma[(sum >> 12).clamp(0, 65535) as usize];
            }
        }
    }
}

pub(crate) fn gamma_lut() -> &'static [u16] {
    static LUT: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    LUT.get_or_init(sigma_out::srgb_gamma_lut)
}

/// Tone table of the output stage: Sigma's tone curve of the colour mode, or for the linear rendering
/// ([`Settings::is_linear`]) a straight line through the scene-linear values (middle grey where the film simulation puts
/// it, white = 1, clipped above), with the contrast slider as a slope around middle grey.
fn output_tone(cal: &Calibration, s: &Settings, mode: &calib::ColorMode) -> std::sync::Arc<Vec<u16>> {
    let shifted;
    let ts = match quattro_exposure_offset(cal, s) {
        0.0 => s,
        off => {
            shifted = Settings { exposure: s.exposure + off, ..s.clone() };
            &shifted
        }
    };
    if s.is_linear() {
        return linear_tone_lut(film::scene_gain(cal, ts), s.contrast as f32);
    }
    cached_tone_lut(&mode.tone, ts, if s.monochrome { 0.0 } else { mode.contrast }, cal.pixel_saturation, cal.is_prepared())
}

/// Straight tone table: count `i` → linear light `i · gain` (0 … 65535), contrast `c` (−1 … +1) as a slope in log
/// space around middle grey 0.184.
fn linear_tone_lut(gain: f32, c: f32) -> std::sync::Arc<Vec<u16>> {
    let k = 1.0 + 0.6 * c.clamp(-1.0, 1.0);
    std::sync::Arc::new(
        (0..65536)
            .map(|i| {
                let y = i as f32 * gain;
                let y = if k == 1.0 || y <= 0.0 { y } else { 0.184 * (y / 0.184).powf(k) };
                (y.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
            })
            .collect(),
    )
}

/// Tone table of Sigma's curve with the whites/blacks of `s` on top ([`tone_levels`]; neutral: Sigma's table itself).
pub(crate) fn cached_tone_lut(row: &calib::ToneRow, s: &Settings, mode_contrast: f64, psat: f64, quattro: bool) -> std::sync::Arc<Vec<u16>> {
    tone_levels::with_levels(sigma_tone_lut(row, s, mode_contrast, psat, quattro), s.raw.whites, s.raw.blacks)
}

/// Tone curve LUT with a small cache (generating it costs a few ms).
fn sigma_tone_lut(row: &calib::ToneRow, s: &Settings, mode_contrast: f64, psat: f64, quattro: bool) -> std::sync::Arc<Vec<u16>> {
    use std::sync::{Arc, Mutex};
    type Key = [u64; 13];
    static CACHE: Mutex<Vec<(Key, Arc<Vec<u16>>)>> = Mutex::new(Vec::new());
    // Shadows/Highlights act on the tone equalizer's mask ([`sh_zones`], colour since process 5, black and white since 6),
    // not in the curve
    let (shadow, highlight) = if process::sigma_local_sh(s) { (0.0, 0.0) } else { (s.shadow, s.highlight) };
    let key: Key = [
        row.start_bits(), row.f_end.to_bits(), row.steep.to_bits(), row.steep2.to_bits(), row.brk.to_bits(),
        row.scale.to_bits(), s.exposure.to_bits(), (s.contrast + mode_contrast).to_bits(), shadow.to_bits(),
        highlight.to_bits(), s.monochrome as u64, psat.to_bits(), quattro as u64,
    ];
    if let Some(t) = row.bracket.or_else(sfd::bracket_tone).filter(|_| quattro && !s.monochrome) {
        // merged bracket: its own tone curve (`sfd`)
        return sfd::cached_lut(&t, s.exposure, s.contrast + mode_contrast, shadow, highlight);
    }
    if let Some((_, lut)) = CACHE.lock().unwrap().iter().find(|(k, _)| *k == key) {
        return lut.clone();
    }
    let shape = sigma_out::ToneShape {
        start: row.f_start,
        end: row.f_end,
        steepness: row.steep,
        steepness2: row.steep2,
        breakpoint: row.brk,
        scale: row.scale,
    };
    let settings = sigma_out::ToneSettings {
        pixel_saturation: psat,
        exposure: s.exposure,
        shadows: shadow,
        contrast: s.contrast + mode_contrast,
        highlights: highlight,
        mono: s.monochrome,
        quattro,
    };
    let lut = Arc::new(sigma_out::tone_lut(shape, settings).unwrap_or_else(|| (0..65536).map(|i| i.min(65535) as u16).collect()));
    let mut cache = CACHE.lock().unwrap();
    if cache.len() >= 16 {
        cache.remove(0);
    }
    cache.push((key, lut.clone()));
    lut
}

/// Sensor views: a single layer or all three as R/G/B, without white balance,
/// colour matrix and tone curve, only with a brightness factor and sRGB gamma for display.
fn render_sensor_view(lin: &Linear, s: &Settings) -> Rgb16 {
    let enc = EncodeLut::new();
    let gain = 2f32.powf(s.view_gain_ev);
    let mut data = vec![0u16; lin.width * lin.height * 3];
    data.par_chunks_mut(3).zip(lin.data.par_chunks(3)).for_each(|(o, p)| match s.view {
        View::Layer(c) => o.fill(enc.get(p[c.min(2)] * gain)),
        // Raw clipping: image in muted grey, saturated layers in colour (bottom red, middle green, top blue)
        View::Clipping => {
            let clip = [p[0] >= 0.97, p[1] >= 0.97, p[2] >= 0.97];
            if clip.iter().any(|&c| c) {
                for c in 0..3 {
                    o[c] = if clip[c] { 65535 } else { 6000 };
                }
            } else {
                o.fill(enc.get(p[2] * 0.35));
            }
        }
        // Colour share: each layer divided by the brightest; shows how the sensor
        // "sees" colour independent of brightness (dark areas masked out)
        View::Chroma => {
            let m = p[0].max(p[1]).max(p[2]);
            if m < 0.004 {
                o.fill(0);
            } else {
                for c in 0..3 {
                    o[c] = enc.get(p[c] / m);
                }
            }
        }
        // Top layer (B) as blue, bottom (R) as red; that is where the spectral centroids lie.
        _ => {
            o[0] = enc.get(p[0] * gain);
            o[1] = enc.get(p[1] * gain);
            o[2] = enc.get(p[2] * gain);
        }
    });
    Rgb16 { width: lin.width, height: lin.height, data }
}

/// Histogram per layer over 0 … saturation (linear), `bins` classes.
pub fn layer_histograms(lin: &Linear, bins: usize) -> [Vec<u32>; 3] {
    let mut h: [Vec<u32>; 3] = std::array::from_fn(|_| vec![0; bins]);
    for p in lin.data.chunks_exact(3) {
        for c in 0..3 {
            let i = ((p[c].clamp(0.0, 1.0)) * (bins - 1) as f32) as usize;
            h[c][i] += 1;
        }
    }
    h
}

/// The system's sRGB ICC profile (macOS or Windows), if present.
pub fn srgb_icc() -> Option<Vec<u8>> {
    if cfg!(windows) {
        let win = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        sysdirs::vfs::read(win.join("System32\\spool\\drivers\\color\\sRGB Color Space Profile.icm")).ok()
    } else {
        sysdirs::vfs::read("/System/Library/ColorSync/Profiles/sRGB Profile.icc").ok()
    }
}

/// Camera (without white balance) → XYZ (D65) for the DNG colour description.
pub fn camera_to_xyz(cal: &Calibration, mode: Option<&str>) -> Mat3 {
    Mat3::SRGB_TO_XYZ.mul(&cal.mode(mode).cam_to_srgb).mul(&Mat3::diag(cal.wb_gain))
}

/// White balance eyedropper: channel gain (relative to the selected preset) that makes the
/// camera values `cam` (linear, without white balance, 0…1) neutral grey after the colour matrix.
/// Whether the spot is bright enough and not blown out is judged by the measurement (`engine::wb_probe`), which knows
/// the scatter of the patch and the ISO; here `None` only if no gain can make it neutral (a channel at or below black).
pub fn pick_white_balance(cal: &Calibration, s: &Settings, cam: [f64; 3]) -> Option<[f32; 3]> {
    if cam.iter().any(|&v| !v.is_finite() || v <= 0.0) {
        return None;
    }
    let preset = cal.wb(s.white_balance.as_deref());
    let m = cal.cam_to_srgb(s.color_mode.as_deref(), s.white_balance.as_deref()).inverse()?;
    let want = m.apply([1.0, 1.0, 1.0]);
    let w: [f64; 3] = std::array::from_fn(|c| preset.gain[c] * cam[c]);
    let r: [f64; 3] = std::array::from_fn(|c| want[c] / w[c]);
    if r.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return None;
    }
    // Green stays fixed so that brightness hardly changes
    Some(r.map(|v| (v / r[1]) as f32))
}

#[cfg(test)]
mod gamut_tests {
    use super::{highlight_gamut, tone_white};

    const W: f32 = 50_000.0;

    #[test]
    fn dark_and_fitting_pixels_unchanged() {
        assert_eq!(highlight_gamut([0.7 * W, 0.2 * W, -0.1 * W], W), [0.7 * W, 0.2 * W, -0.1 * W]);
        assert_eq!(highlight_gamut([0.9 * W, 0.85 * W, 0.8 * W], W), [0.9 * W, 0.85 * W, 0.8 * W]);
        // neutral beyond white stays neutral (clipped later as before)
        let n = highlight_gamut([1.3 * W; 3], W);
        assert!(n.iter().all(|v| (v - W).abs() < 1.0), "{n:?}");
    }

    #[test]
    fn clipped_layer_glides_to_bottom_layer() {
        let v = [5000.0, 7000.0, 3000.0];
        // below the start: unchanged (bit for bit)
        assert_eq!(super::glide_clipped([0.4, 0.85, 0.6], v), v);
        // at the clip level: all layers at the bottom layer (neutral)
        assert_eq!(super::glide_clipped([0.4, 0.8, 1.0], v), [5000.0; 3]);
        // in between: soft and monotone
        let a = super::glide_clipped([0.4, 0.8, 0.9], v);
        let b = super::glide_clipped([0.4, 0.8, 0.95], v);
        assert!(a[1] < v[1] && b[1] < a[1] && b[1] > 5000.0);
        assert!(a[2] > v[2] && b[2] > a[2] && b[2] < 5000.0);
        assert_eq!(a[0], 5000.0);
    }

    #[test]
    fn a_cut_layer_fades_to_neutral() {
        let v = [6000.0, 3000.0, 1000.0];
        assert_eq!(super::fade_to_neutral([0.85, 0.4, 0.1], v), v);
        assert_eq!(super::fade_to_neutral([1.0, 0.4, 0.1], v), [6000.0; 3]);
        // on the way the order of the layers, and with it the hue, stays
        let a = super::fade_to_neutral([0.92, 0.4, 0.1], v);
        assert!(a[0] == 6000.0 && a[1] > v[1] && a[2] > v[2] && a[1] > a[2]);
    }

    #[test]
    fn bright_saturated_colour_fits_keeps_hue_and_stays_graded() {
        // bright cyan beyond the output range (red below 0, green and blue above white)
        let a = highlight_gamut([-0.3 * W, 1.1 * W, 1.6 * W], W);
        let b = highlight_gamut([-0.3 * W, 1.0 * W, 1.45 * W], W);
        for p in [a, b] {
            assert!(p.iter().all(|v| (-1.0..=W + 1.0).contains(v)), "{p:?}");
            // still cyan: red lowest, blue highest
            assert!(p[0] < p[1] && p[1] < p[2], "{p:?}");
        }
        // different inputs stay different (no flat full tone)
        assert!((a[0] - b[0]).abs() > 100.0 || (a[1] - b[1]).abs() > 100.0, "{a:?} {b:?}");
        // far brighter than white: nearly white
        let c = highlight_gamut([1.0 * W, 3.0 * W, 4.0 * W], W);
        assert!(c.iter().all(|v| *v > 0.9 * W), "{c:?}");
    }

    #[test]
    fn brighter_input_never_gives_a_darker_or_equal_flat_output() {
        // a cyan and a light blue along increasing exposure: the output keeps getting lighter (no plateau, no steps)
        for base in [[-0.15, 0.55, 0.8], [0.1, 0.6, 0.75], [0.9, 0.8, -0.05]] {
            let mut last = -1.0f32;
            for i in 0..40 {
                let s = 1.0 + i as f32 * 0.05;
                let o = highlight_gamut(base.map(|v| v * s * W), W).map(|v| v.clamp(0.0, W));
                let sum = o[0] + o[1] + o[2];
                assert!(sum >= last - 1.0, "{base:?} s {s}: {o:?}");
                // until it is nearly white
                if s >= 1.4 && s <= 2.4 && sum < 2.95 * W {
                    assert!(sum > last + 50.0, "plateau at {base:?} s {s}: {o:?}");
                }
                last = sum;
            }
        }
    }

    #[test]
    fn white_of_the_tone_curve() {
        let tone: Vec<u16> = (0..1000u32).map(|i| (i * 100).min(60_000) as u16).collect();
        assert_eq!(tone_white(&tone, 999.0), 600.0);
    }
}

#[cfg(test)]
mod linear_tests {
    use super::*;

    /// The straight tone table: proportional below white, clipped above, contrast 0 leaves it straight, contrast
    /// keeps middle grey.
    #[test]
    fn linear_table_is_straight_and_keeps_middle_grey() {
        let g = 1.0 / 10000.0;
        let t = linear_tone_lut(g, 0.0);
        assert_eq!(t[0], 0);
        assert_eq!(t[5000], 32768);
        assert_eq!(t[10000], 65535);
        assert_eq!(t[40000], 65535);
        assert!(t.windows(2).all(|w| w[0] <= w[1]));
        let c = linear_tone_lut(g, 0.5);
        let grey = (0.184 / g) as usize;
        assert!((c[grey] as i32 - t[grey] as i32).abs() <= 8);
        assert!(c[grey / 4] < t[grey / 4], "more contrast: shadows darker");
    }

    #[test]
    fn linear_mode_takes_the_neutral_matrix() {
        assert_eq!(settings::matrix_mode(Some(settings::LINEAR_MODE)), Some(profile::NEUTRAL_MODE));
        assert_eq!(settings::matrix_mode(Some("Vivid")), Some("Vivid"));
        let s = Settings { color_mode: Some(settings::LINEAR_MODE.into()), ..Settings::default() };
        assert!(s.is_linear());
        assert!(!Settings { monochrome: true, ..s.clone() }.is_linear());
        assert_eq!(s.spp_key_class(false).mode.as_deref(), Some(profile::NEUTRAL_MODE), "same base as the neutral mode");
    }
}

#[cfg(test)]
mod dither_tests {
    use super::Rgb16;

    /// A very flat gradient: without dither long plateaus of one code, with dither short runs and the same mean.
    #[test]
    fn dither_breaks_plateaus_and_keeps_the_mean() {
        let w = 4096;
        let data: Vec<u16> = (0..w).flat_map(|x| [(40000 + x * 256 / w) as u16; 3]).collect();
        let img = Rgb16 { width: w, height: 1, data };
        let runs = |v: &[u8]| {
            let g: Vec<u8> = v.iter().step_by(3).copied().collect();
            let mut n = 1usize;
            let mut cnt = 1usize;
            for k in 1..g.len() {
                if g[k] != g[k - 1] {
                    cnt += 1;
                }
                n += 1;
            }
            n as f64 / cnt as f64
        };
        let plain = img.to_rgb8();
        let dith = img.to_rgb8_dithered();
        assert!(runs(&plain) > 500.0, "{}", runs(&plain));
        assert!(runs(&dith) < 5.0, "{}", runs(&dith));
        let mean = |v: &[u8]| v.iter().map(|x| *x as f64).sum::<f64>() / v.len() as f64;
        assert!((mean(&plain) - mean(&dith)).abs() < 0.05);
    }
}

/// Hand graineo's GPU rules to the GPU paths of the vendored Sigma noise reductions, which use their own wgpu: the graphics card chosen in the settings (`pools::set_adapter_choice`) and the GPU error count
/// (`pools::gpu_errors`, which also counts work the driver discarded silently), so their jobs fail and take the
/// processor instead of returning stale buffer contents. The app calls it at the start, before any GPU device; the
/// Sigma paths call it too (graineo-dev, tests), later calls change nothing.
pub fn install_gpu_hooks() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        x3f_core::set_adapter_pick(pools::pick_chosen_adapter);
        x3f_core::set_gpu_error_count(pools::gpu_errors);
        // the Sigma noise reductions and the Merrill preparation take the card's turn (`pools::card`) before they lock
        // their own context, and book the buffers they keep on the card in the device's memory book (resident: the
        // prepared image of a photo, given back by `merrill_source`; otherwise their cached work and readback buffers,
        // counted with the pool class and given back by `spp`'s owner). The noise reduction leaves its result on the
        // card only while the Sigma output stage reads it there.
        x3f_core::set_gpu_host(x3f_core::GpuHost {
            turn: |what| (what.starts_with("Sigma NLM") || spp::gpu_ready()).then(|| pools::card::turn(what)).flatten().map(|t| Box::new(t) as Box<dyn std::any::Any>),
            book: |bytes, resident| {
                let dev = pools::shared_gpu().ok()?;
                spp::register_gpu_owner(dev);
                dev.ledger.make_room(bytes);
                let class = if resident { pools::gpu_ledger::Class::Resident } else { pools::gpu_ledger::Class::Pool };
                Some(Box::new(dev.ledger.book_anyway(class, bytes)))
            },
            keep_result: sigma_out_gpu::keeps_base_on_card,
        });
        // the Merrill tile noise reduction computes on the process's device, so its result stays there for the
        // Sigma output stage (`sigma_out_gpu::adopt`)
        #[cfg(feature = "spp-gpu")]
        x3f_core::set_shared_device(|| {
            let dev = pools::shared_gpu().ok()?;
            Some(x3f_core::SharedDevice { device: dev.device.clone(), queue: dev.queue.clone(), name: format!("{} ({:?})", dev.info.name, dev.info.backend), mappable: dev.direct_mapping(), generation: dev.generation })
        });
    });
}

/// Hands every GPU path of this crate to the warm-up list ([`pools::gpu_warm`]); Sigma paths first, so that a session
/// opening no particular format still starts with the noise reduction's device.
pub fn register_gpu_warm_up() {
    pools::gpu_warm::register(&[
        &spp::GPU_WARM,
        &sigma_out_gpu::WARM[0],
        &sigma_out_gpu::WARM[1],
        &sigma_out_gpu::WARM[2],
        &sigma_out_gpu::WARM[3],
        &sigma_out_gpu::WARM[4],
        &geometry_gpu::WARM,
        &quattro_hi::gpu::WARM,
        &quattro_hi::grid_gpu::WARM,
        &quattro_grid_gpu::WARM,
        &classic_new::region_gpu::WARM,
        &classic_new::chain_gpu::WARM,
        &look_gpu::WARM,
        &look_pixel::WARM,
        &analysis_gpu::WARM,
        &denoise_gpu::WARM,
        &resize_gpu::WARM,
        &foveon_wavelet_gpu::WARM,
        &masks::resident::WARM,
    ]);
}
