//! An opened non-Sigma RAW with cached stages.
//!
//! - On open only the **preview** (binned per color instead of demosaicing, ≈ 2 MP, see
//!   [`raw::RawFile::basis`] with [`raw::development::Size::Preview`]) together with the matching
//!   noise profile. Slider moves only compute [`crate::render`] on this image.
//! - Noise reduction and lens correction of the preview ([`RawDoc::preview_stage`]) are computed once
//!   per slider state and cached.
//! - Full resolution (demosaic RCD/Markesteijn, capture sharpening) only when zooming and
//!   exporting ([`RawDoc::full_stage`]); [`RawDoc::release_memory`] releases it when switching images.

use pools::compute_path;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use develop::look::Geo;
use develop::{Rgb16, Settings};
use raw::development::{Demosaic, Size};
use raw::color::{self, M3};
use raw::lens::{Correction, LensOptions};
use raw::noise::{self, image_noise_model, image_profile, NoiseReduction};
#[cfg(test)]
use raw::noise::image_profile_exact;
use rayon::prelude::*;

/// Longest edge of the preview (≈ 2.8 MP at 3:2).
pub const PREVIEW_EDGE: usize = 2048;

/// Detail stages of the preview kept per image (≈ 34 MB each at 2048 px).
const PREVIEW_STAGES: usize = 2;

/// Linear, white-balanced camera RGB of one processing stage.
/// Pixels per band of the banded noise reduction of very large images ([`noise::apply_banded`]).
const NOISE_BAND_PIXELS: usize = 16_000_000;

static OUTPUT_ON_PROCESSOR: AtomicBool = AtomicBool::new(false);

/// Compute the output stage on the processor only (`true`), as without a GPU: the reference for comparisons of the
/// card paths (measurement tools); the look stage chooses for itself (`develop::look_gpu::cpu_only`).
pub fn output_on_processor(on: bool) {
    OUTPUT_ON_PROCESSOR.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// A crop of the full-resolution output computed on the GPU ([`RawDoc::region_developed`]).
pub(crate) struct RegionOutput {
    pub developed: crate::gpu::Developed,
    /// the crop as asked for, clamped to the stage (x, y, w, h)
    pub inner: [usize; 4],
    /// the rectangle computed: the crop with its margin
    pub ext: [usize; 4],
    /// geometry of `ext` for the look stage
    pub geo: Geo,
}

pub struct Stage {
    pub px: Vec<[f32; 3]>,
    pub w: usize,
    pub h: usize,
    pub profile: Option<noise::Profile>,
    /// luminance map (log2, soft) for shadows/highlights – computed on demand
    mask: std::sync::OnceLock<Vec<f32>>,
    /// the smooth part of that map for the whole image, from this (preview) stage – for parts at full resolution
    /// ([`RawDoc::region_input`]); computed on demand
    view_grid: std::sync::OnceLock<MaskGrid>,
    /// the smooth part of this stage's own map ([`Self::mask`], and the output on the card in parts) – on demand
    grid: std::sync::OnceLock<MaskGrid>,
    /// dehaze and tone equalizer analyses of this stage – computed on demand (`develop::companions`)
    companions: develop::companions::Companions,
    /// base layer for the noise brake (interleaved RGB) – computed on demand
    brake_base: std::sync::OnceLock<Vec<f32>>,
    /// Fill Light analysis of this stage (`crate::fill_light::Grid`) – computed on demand, for its weights and scale
    fill: Mutex<Option<Arc<crate::fill_light::Grid>>>,
    /// GPU output renders of this stage so far, and the stage kept on the GPU from the second one on (slider moves on
    /// the preview; a stage rendered only once – preloading, thumbnails – does not occupy GPU memory)
    gpu_renders: std::sync::atomic::AtomicU32,
    gpu_resident: Mutex<Option<Arc<crate::gpu::Resident>>>,
}

impl Stage {
    pub(crate) fn new(px: Vec<[f32; 3]>, w: usize, h: usize, profile: Option<noise::Profile>) -> Self {
        Self {
            px,
            w,
            h,
            profile,
            mask: std::sync::OnceLock::new(),
            view_grid: std::sync::OnceLock::new(),
            grid: std::sync::OnceLock::new(),
            companions: develop::companions::Companions::new(),
            brake_base: std::sync::OnceLock::new(),
            fill: Mutex::new(None),
            gpu_renders: std::sync::atomic::AtomicU32::new(0),
            gpu_resident: Mutex::new(None),
        }
    }

    /// Output stage on the GPU for this stage; from the second call on a preview-sized stage stays on the GPU (see
    /// `gpu_resident`).
    fn gpu_output(&self, out_data: &crate::gpu::OutputData) -> Option<crate::gpu::Developed> {
        if !crate::gpu::whole_fits(self.w * self.h) {
            return self.output_on_card([0, 0, self.w, self.h], out_data, false);
        }
        let resident = {
            let mut g = self.gpu_resident.lock().unwrap_or_else(|e| e.into_inner());
            // preview sizes only: a full-resolution stage (≈ 300 MB at 24 MP) is not kept twice
            let small = self.w.max(self.h) <= PREVIEW_EDGE;
            if small && g.is_none() && self.gpu_renders.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 1 {
                *g = crate::gpu::upload(&self.px, self.w, self.h).map(Arc::new);
            }
            g.clone()
        };
        match resident {
            Some(r) => crate::gpu::output_resident(&r, out_data),
            None => crate::gpu::output(&self.px, self.w, self.h, out_data),
        }
    }

    /// The output stage of the rectangle `rect` (x, y, w, h) of this whole stage on the card from its own pixels
    /// ([`crate::gpu::output_window`]), for a stage that is not on the card (too large for it, or computed on the
    /// processor). A rectangle that fits the card goes up in one piece (left there with `keep`); a larger one in bands
    /// of rows, each read back (then not with the X-Trans false colours, whose neighbourhood would cross the bands).
    /// The smooth luminance map comes from the whole stage ([`Self::mask_grid`]). `None`: no card, the noise brake
    /// (its base layer is made of the whole stage), a part failed – the processor computes.
    fn output_on_card(&self, rect: [usize; 4], out_data: &crate::gpu::OutputData, keep: bool) -> Option<crate::gpu::Developed> {
        use crate::gpu::Developed;
        let [x, y, rw, rh] = rect;
        if out_data.brake.is_some() || rw == 0 || rh == 0 {
            return None;
        }
        let full = [self.w, self.h];
        let grid = (out_data.toneq.is_none() && (out_data.shadows != 0.0 || out_data.highlights != 0.0)).then(|| self.mask_grid(out_data.camera_lum));
        let window = |r: [usize; 4]| -> std::borrow::Cow<'_, [[f32; 3]]> {
            if r[0] == 0 && r[2] == self.w {
                std::borrow::Cow::Borrowed(&self.px[r[1] * self.w..(r[1] + r[3]) * self.w])
            } else {
                std::borrow::Cow::Owned(raw::bands::cut(&self.px, self.w, 0, 0, r))
            }
        };
        if crate::gpu::whole_fits(rw * rh) {
            return crate::gpu::output_window(&window(rect), rect, full, grid, out_data, keep);
        }
        if out_data.false_color.is_some() {
            return None;
        }
        let rows = crate::gpu::band_rows(rw, 0)?.min(BAND_PIXELS / rw).max(16);
        let t = sysdirs::clock::Instant::now();
        let (mut enc, mut floats) = (Vec::new(), Vec::new());
        for y0 in (y..y + rh).step_by(rows) {
            let band = [x, y0, rw, rows.min(y + rh - y0)];
            match crate::gpu::output_window(&window(band), band, full, grid, out_data, false)? {
                Developed::Encoded(v) => enc.extend_from_slice(&v),
                Developed::Scene(v) | Developed::Wide(v) => floats.extend_from_slice(&v),
                Developed::Card(_) => return None,
            }
        }
        crate::timings::lap("GPU Ausgabe in Bändern", t.elapsed());
        Some(match out_data.kind {
            crate::gpu::OutKind::Encoded => Developed::Encoded(enc),
            crate::gpu::OutKind::Scene => Developed::Scene(floats),
            crate::gpu::OutKind::Wide => Developed::Wide(floats),
        })
    }

    /// Release the copy on the GPU (switching images).
    fn release_gpu(&self) {
        *self.gpu_resident.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.gpu_renders.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    /// Dehaze analysis of the whole stage (see `develop::dehaze`).
    pub fn haze(&self) -> &develop::dehaze::HazeField {
        self.companions.haze(|| self.picture())
    }

    /// Fog field of the whole stage for the depth map named `key` ([`develop::fog`]); `lum`: luminance weights of the
    /// camera RGB.
    pub fn fog_field(&self, key: &str, lum: [f32; 3], depth: Option<&masks::DepthData>, sky: Option<&develop::fog::SkyMask>) -> Arc<develop::fog::FogField> {
        self.companions.fog(key, || develop::fog::FogField::build(develop::fog::Input { data: self.px.as_flattened(), width: self.w, height: self.h, lum }, depth, sky))
    }

    fn picture(&self) -> develop::companions::Picture<'_> {
        develop::companions::Picture { data: self.px.as_flattened(), width: self.w, height: self.h }
    }

    /// Tone equalizer analysis of the whole stage for the mask setting `t` (see `develop::tone_eq`); the values are
    /// linear camera RGB, white = 1 before the exposure.
    pub fn toneq(&self, t: &develop::tone_eq::ToneEq) -> Arc<develop::tone_eq::Grid> {
        self.companions.toneq(self.picture(), 1.0, t)
    }

    /// Fill Light analysis of the whole stage for luminance weights `lum` and the scale `scale`
    /// ([`crate::fill_light::Grid::of`]), kept for the next call with the same values.
    pub fn fill_grid(&self, lum: [f32; 3], scale: f32) -> Arc<crate::fill_light::Grid> {
        let mut g = self.fill.lock().unwrap_or_else(|e| e.into_inner());
        match g.as_ref() {
            Some(grid) if grid.fits(lum, scale) => grid.clone(),
            _ => {
                let _t = crate::timings::Stage::new("CPU Fill-Light-Karte");
                let grid = Arc::new(crate::fill_light::Grid::of(&self.px, self.w, self.h, lum, scale));
                *g = Some(grid.clone());
                grid
            }
        }
    }

    /// Base layer of the stage for the noise brake (see `develop::lift::base_layer`).
    pub fn brake_base(&self) -> &[f32] {
        self.brake_base.get_or_init(|| {
            develop::lift::base_layer(self.px.as_flattened(), self.w, self.h, 6, 3.0)
        })
    }

    /// Crop `[x, y, w, h]` of the brake base layer.
    pub fn brake_base_crop(&self, x: usize, y: usize, w: usize, h: usize) -> Vec<f32> {
        let b = self.brake_base();
        (y..y + h).flat_map(|yy| b[(yy * self.w + x) * 3..(yy * self.w + x + w) * 3].iter().copied()).collect()
    }

    /// Soft luminance map (log2 of the luminance before exposure): heavily smoothed, with
    /// some pixel contribution, so that shadows/highlights act locally without wide halos.
    pub fn mask(&self, lum: [f32; 3]) -> &[f32] {
        self.mask.get_or_init(|| {
            let _t = crate::timings::Stage::new("CPU Helligkeitskarte");
            let (w, h) = (self.w, self.h);
            let l = log_luminance(&self.px, lum);
            self.grid.get_or_init(|| MaskGrid::of(|i| l[i], w, h)).expand(&l, w, h, [0, 0])
        })
    }

    /// The smooth part of [`Self::mask`] alone (⌈w/k⌉ × ⌈h/k⌉ cells, row by row; the same values the card computes
    /// for the whole stage): what the output stage of a part of this stage on the card reads of the whole one
    /// ([`crate::gpu::output_window`]). Computed without the per-pixel map.
    pub(crate) fn mask_grid(&self, lum: [f32; 3]) -> &[f32] {
        let px = &self.px;
        &self.grid.get_or_init(|| MaskGrid::of(|i| log_lum(px[i], lum), self.w, self.h)).b
    }

    /// The smooth part of the luminance map of the whole image of `full` pixels, from this stage (a preview of it):
    /// the same grid [`Self::mask`] makes from the whole stage, with the preview's pixels averaged into its cells.
    fn view_grid(&self, lum: [f32; 3], full: [usize; 2]) -> &MaskGrid {
        self.view_grid.get_or_init(|| {
            let l = log_luminance(&self.px, lum);
            MaskGrid::from_view(&l, self.w, self.h, full)
        })
    }
}

/// log2 luminance of a stage (the input of the luminance map).
fn log_luminance(px: &[[f32; 3]], lum: [f32; 3]) -> Vec<f32> {
    px.par_iter().map(|p| log_lum(*p, lum)).collect()
}

/// log2 luminance of one pixel (the input of the luminance map).
#[inline]
fn log_lum(p: [f32; 3], lum: [f32; 3]) -> f32 {
    (lum[0] * p[0] + lum[1] * p[1] + lum[2] * p[2]).max(1e-7).log2()
}

/// The smooth part of the luminance map: the log luminance averaged into cells of `k` pixels (≈ 128 cells on the long
/// edge), blurred.
struct MaskGrid {
    b: Vec<f32>,
    sw: usize,
    sh: usize,
    k: usize,
}

impl MaskGrid {
    fn cell(w: usize, h: usize) -> (usize, usize, usize) {
        let k = (w.max(h) / 128).max(1);
        (k, w.div_ceil(k), h.div_ceil(k))
    }

    fn blurred(small: Vec<f32>, sw: usize, sh: usize, k: usize) -> MaskGrid {
        let mut b = small;
        for _ in 0..3 {
            b = crate::render::box_blur(&b, sw, sh, 2);
        }
        MaskGrid { b, sw, sh, k }
    }

    /// From the log luminance `l` (by pixel index) of the whole stage (`w × h`).
    fn of(l: impl Fn(usize) -> f32 + Sync, w: usize, h: usize) -> MaskGrid {
        let (k, sw, sh) = Self::cell(w, h);
        let mut small = vec![0f32; sw * sh];
        small.par_chunks_mut(sw).enumerate().for_each(|(by, row)| {
            for (bx, o) in row.iter_mut().enumerate() {
                let (mut s, mut n) = (0f32, 0f32);
                for y in by * k..((by + 1) * k).min(h) {
                    for x in bx * k..((bx + 1) * k).min(w) {
                        s += l(y * w + x);
                        n += 1.0;
                    }
                }
                *o = s / n.max(1.0);
            }
        });
        Self::blurred(small, sw, sh, k)
    }

    /// From the log luminance `l` of a preview (`pw × ph`) of an image of `full` pixels: the grid of the whole image,
    /// each preview pixel counted in the cell its centre falls in (cells no preview pixel falls in: from a neighbour).
    fn from_view(l: &[f32], pw: usize, ph: usize, full: [usize; 2]) -> MaskGrid {
        let (k, sw, sh) = Self::cell(full[0], full[1]);
        let (fx, fy) = (full[0] as f32 / pw.max(1) as f32, full[1] as f32 / ph.max(1) as f32);
        let mut sum = vec![0f32; sw * sh];
        let mut n = vec![0f32; sw * sh];
        for y in 0..ph {
            let by = ((((y as f32 + 0.5) * fy) as usize) / k).min(sh - 1);
            for x in 0..pw {
                let bx = ((((x as f32 + 0.5) * fx) as usize) / k).min(sw - 1);
                sum[by * sw + bx] += l[y * pw + x];
                n[by * sw + bx] += 1.0;
            }
        }
        let mut small: Vec<f32> = sum.iter().zip(&n).map(|(s, n)| if *n > 0.0 { s / n } else { f32::NAN }).collect();
        // a preview coarser than the grid leaves cells empty: the nearest filled one in the row, then in the column
        for pass in 0..2 {
            for i in 0..sw * sh {
                if small[i].is_nan() {
                    let (x, y) = (i % sw, i / sw);
                    let near = if pass == 0 { (0..sw).filter(|&xx| !small[y * sw + xx].is_nan()).min_by_key(|&xx| xx.abs_diff(x)).map(|xx| y * sw + xx) } else { (0..sh).filter(|&yy| !small[yy * sw + x].is_nan()).min_by_key(|&yy| yy.abs_diff(y)).map(|yy| yy * sw + x) };
                    if let Some(j) = near {
                        small[i] = small[j];
                    }
                }
            }
        }
        small.iter_mut().filter(|v| v.is_nan()).for_each(|v| *v = 0.0);
        Self::blurred(small, sw, sh, k)
    }

    /// The luminance map of `w × h` pixels at `origin` of the whole image: the grid bilinear, plus some of the pixels'
    /// own log luminance `l`.
    fn expand(&self, l: &[f32], w: usize, h: usize, origin: [usize; 2]) -> Vec<f32> {
        let (b, sw, sh, k) = (&self.b, self.sw, self.sh, self.k);
        let mut out = vec![0f32; w * h];
        out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let fy = (((y + origin[1]) as f32 + 0.5) / k as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
            let (y0, ty) = (fy as usize, fy.fract());
            let y1 = (y0 + 1).min(sh - 1);
            for (x, o) in row.iter_mut().enumerate() {
                let fx = (((x + origin[0]) as f32 + 0.5) / k as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
                let (x0, tx) = (fx as usize, fx.fract());
                let x1 = (x0 + 1).min(sw - 1);
                let a = b[y0 * sw + x0] * (1.0 - tx) + b[y0 * sw + x1] * tx;
                let c = b[y1 * sw + x0] * (1.0 - tx) + b[y1 * sw + x1] * tx;
                let smooth = a * (1.0 - ty) + c * ty;
                let p = l[y * w + x];
                *o = smooth + 0.35 * (p - smooth).clamp(-2.0, 2.0);
            }
        });
        out
    }
}

/// Most pixels of one band of the output stage on the card ([`Stage::output_on_card`]): short jobs (a display driver
/// resets a card whose job runs for seconds), few enough calls to cost nothing.
const BAND_PIXELS: usize = 16_000_000;

/// Reach (pixels) of the noise brake's base layer (`develop::lift::base_layer`, radius 6, at half size on large
/// images) with room for its interpolation: a part of the detail stage holds this much around the crop's margin.
const BRAKE_REACH: usize = 32;

/// The settings of the output without film, against which a film below full intensity is blended.
fn without_film(se: &Settings) -> Settings {
    let mut n = se.clone();
    n.film.active = false;
    n.profile_amount = 1.0;
    // the false colours follow once on the blend (as render.rs)
    n.raw.false_color = 0.0;
    n
}

/// Key of the detail stage (noise reduction, lens correction).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DetailKey {
    nr: [u32; 4],
    lens: Option<(u32, u32, bool)>,
    /// effective assignment of an own lens profile ([`pin_hash`]; 0 = automatic)
    pin: u64,
    /// Apple path: rendering of the engine (version, white balance; [`apple::AppleDev::key`]); 0 = graineo
    apple: u64,
    /// neural denoising in percent ([`crate::ai_denoise`]); 0 = off
    pub(crate) ai: u32,
    /// capture sharpening at full resolution (off for the linear rendering)
    sharpen: bool,
    /// manual lens sliders (distortion, red, blue; [`Settings`] `lens_manual_*`), rounded
    manual: [i32; 3],
    /// highlight reconstruction for large blown areas ([`develop::HighlightRecovery::Segments`]); graineo's own RAW
    /// decoding only
    pub(crate) hl: bool,
    /// the colour noise reduction keeps the luminance per pixel ([`develop::process::color_nr_keeps_luminance`])
    keep_luma: bool,
}

/// Preview and full-resolution base with the segmentation-based highlight reconstruction (the standard bases are
/// `RawDoc::preview` and `RawDoc::full`).
#[derive(Default)]
pub(crate) struct SegBases {
    preview: Mutex<Option<Arc<Stage>>>,
    full: Mutex<Option<Arc<Stage>>>,
}

/// Registry that turns the assignment text (`"id@version"`, `""`) into a number for the `Copy` key and back.
fn pins() -> &'static Mutex<std::collections::HashMap<u64, String>> {
    static P: std::sync::OnceLock<Mutex<std::collections::HashMap<u64, String>>> = std::sync::OnceLock::new();
    P.get_or_init(Default::default)
}

fn pin_hash(pin: Option<&str>) -> u64 {
    let Some(t) = pin else { return 0 };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in t.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let h = h | 1; // never 0
    if let Ok(mut m) = pins().lock() {
        m.entry(h).or_insert_with(|| t.to_string());
    }
    h
}

fn pin_text(h: u64) -> Option<String> {
    if h == 0 {
        return None;
    }
    pins().lock().ok().and_then(|m| m.get(&h).cloned())
}

impl DetailKey {
    pub fn from_settings(s: &Settings) -> Self {
        let r = &s.raw;
        let manual = [r.lens_manual_distortion, r.lens_manual_ca_red, r.lens_manual_ca_blue].map(|v| v.round().clamp(-100.0, 100.0) as i32);
        Self {
            nr: [r.nr_luma, r.nr_luma_detail, r.nr_color, r.nr_color_detail].map(|v| v.round().clamp(0.0, 100.0) as u32),
            // the manual sliders act without a profile too: profile parts 0, the key still asks for a correction
            lens: if r.lens {
                Some(((r.lens_distortion * 100.0).round() as u32, (r.lens_vignette * 100.0).round() as u32, r.lens_ca))
            } else if manual != [0; 3] {
                Some((0, 0, false))
            } else {
                None
            },
            manual,
            pin: pin_hash(r.lens_profile.as_deref()),
            apple: 0,
            ai: crate::ai_denoise::percent(s),
            sharpen: s.raw.look != crate::learn::LINEAR_LOOK,
            hl: s.raw.highlight_recovery == develop::HighlightRecovery::Segments,
            keep_luma: develop::process::color_nr_keeps_luminance(s),
        }
    }
    fn noise(&self) -> NoiseReduction {
        NoiseReduction { luminance: self.nr[0] as f32, luminance_detail: self.nr[1] as f32, color: self.nr[2] as f32, color_detail: self.nr[3] as f32 }
    }
}

pub struct RawDoc {
    pub path: PathBuf,
    /// Path under which the image is listed in the library (Lightroom catalog, XMP): for an
    /// archived RAW opened from the cache the original location, otherwise equal to `path`
    pub logical_path: PathBuf,
    pub info: raw::Info,
    /// camera orientation in quarter turns clockwise (EXIF orientation; mirroring is dropped)
    pub orientation: u8,
    /// size at full resolution (cropped)
    pub full_size: [usize; 2],
    pub preview: Arc<Stage>,
    /// picture style of the shot and the matching bundled look (`camera/style`); the look is only offered
    /// ("As camera"), never applied by itself
    pub picture_style: Option<raw::picture_style::PictureStyle>,
    pub auto_look: Option<String>,
    /// key of a learned look for this shot (`camera/style`, see [`raw::learn_look::style_key`]); the learned look of
    /// that key, when switched on, is the standard development of an unedited (neutral) photo ([`crate::learn`])
    pub learn_key: Option<String>,
    /// plain development without any per-camera colour correction (no learned look, no hue table, no saturation
    /// factor): the base learned looks are fitted on ([`crate::learn`])
    pub plain: std::sync::atomic::AtomicBool,
    /// all bundled looks of this camera
    pub looks: Vec<String>,
    /// as-shot white balance as (Kelvin, tint)
    pub as_shot: (f32, f32),
    /// automatic white balance (camera neutral, from the preview)
    pub auto_neutral: [f32; 3],
    /// base exposure of the standard development in EV (without sliders); see [`Self::base_ev_for`]
    pub base_ev: f32,
    /// part of `base_ev` that Lightroom does not apply (FinePix X100 dynamic range modes): photos with Lightroom start
    /// values subtract it
    pub(crate) lr_offset: f32,
    pub(crate) cam_xyz_shot: M3,
    /// built-in neutral correction of the standard development (X100, GR III), linear sRGB
    pub(crate) std_look: Option<Arc<raw::development::LookLut>>,
    /// shooting data for the UI
    pub info_rows: Vec<(String, String)>,
    pub summary: String,
    /// finished image (JPEG/HEIC/TIFF/PNG): without demosaic, tone curve, lens profile, camera look
    pub finished: bool,
    /// HDR gain map of the file (iPhone etc.), read only when asked for ([`Self::hdr`])
    hdr: SourceHdr,
    /// finished image whose own pixels go above SDR white (floating-point TIFF): HDR has something to show
    pub above_white: bool,
    file: Mutex<Option<raw::RawFile>>,
    /// a finished image opened at a reduced size ([`Self::open_image`]): its file, read once, from which the full
    /// resolution is decoded when it is asked for (zoom, export, work ahead) – a photo on a slow drive is not read twice
    encoded: Option<Arc<Vec<u8>>>,
    full: Mutex<Option<Arc<Stage>>>,
    full_detail: Mutex<Option<(DetailKey, Arc<Stage>)>>,
    /// detail stage of the last full-resolution rendering computed on the GPU, still there: a full rendering or a crop
    /// with the same detail state (only output sliders moved) runs only the output kernels on it
    /// ([`RawDoc::render_full_gpu`]); given back by the memory book ([`crate::full_card`])
    full_gpu: crate::full_card::FullCard,
    /// held while the full resolution is being computed: a second request (zoom while it is prepared in the
    /// background) waits for the first instead of computing it again
    full_busy: Mutex<()>,
    /// the last [`PREVIEW_STAGES`] detail stages of the preview, newest first: a short look at another noise-reduction or
    /// lens state (hovering a preset, version strip) does not throw away the stage the sliders work on
    preview_detail: Mutex<Vec<(DetailKey, Arc<Stage>)>>,
    /// parts of the detail stage at full resolution computed on their own (weak computers zoomed in,
    /// [`Self::render_region_in`]): detail state, box (x, y, w, h), its pixels; newest last, at most [`Self::PARTS`]
    parts: Mutex<Vec<(DetailKey, [usize; 4], Arc<Stage>)>>,
    /// the view stage at half resolution of a large JPEG ([`half::HalfStage`], weak computers below 50 %)
    half: half::HalfStage,
    /// finished images: the noise model of the whole image, estimated only once a noise reduction is set
    /// ([`Self::stage_profile`]; finished images start without one, `Settings::finished_start`): for the full
    /// resolution from its own pixels, for the view stages (preview, half) once from what is there
    finished_noise: [std::sync::OnceLock<Option<noise::NoiseModel>>; 2],
    /// bases with the highlight reconstruction for large blown areas ([`SegBases`]), computed on request
    seg: SegBases,
    correction: Mutex<Option<(DetailKey, Option<Arc<Correction>>, Option<&'static str>)>>,
    looks_cache: Mutex<Vec<(String, Arc<raw::looks::Look>)>>,
    /// tone curve matched to the camera's rendering (`learn::MATCHED_LOOK`), once computed
    matched: Mutex<Option<Result<Arc<raw::looks::Look>, String>>>,
    /// Apple path: the system RAW engine decodes instead of graineo ([`apple`]); `None` = graineo
    pub apple: Option<Arc<apple::AppleDev>>,
    /// the value of `RawAdjust::engine` this document was opened for ([`Self::engine_fits`])
    pub engine_request: Option<String>,
    /// neural denoising of this photo ([`crate::ai_denoise`]), computed once at full resolution
    pub(crate) ai: crate::ai_denoise::Caches,
    /// merged photo (HDR): the pixels come from the merge, camera data from the reference frame ([`crate::merged`])
    pub merged: Option<Arc<Merged>>,
}

/// Version of [`CameraData`] (a file of another version is not read).
const CAMERA_DATA_VERSION: u32 = 1;

/// What the development of a merged photo takes from its reference frame beyond the pixels: sensor and colour data,
/// shooting data, looks. Stored beside every computed result (`<key>-camera.json`), so that the result opens and
/// exports when the reference file is gone. Not stored: what only the file itself can give (the lens correction
/// data of the camera, DNG profile tables).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CameraData {
    version: u32,
    format: String,
    maker: String,
    model: String,
    mode: String,
    width: usize,
    height: usize,
    channels: usize,
    bits: usize,
    xtrans: bool,
    cfa: String,
    cfa_size: (usize, usize),
    black: Vec<f32>,
    black_pattern: (usize, usize, usize),
    white: Vec<f32>,
    wb: Option<[f32; 3]>,
    matrix: Option<(String, [[f32; 3]; 3])>,
    matrix_illuminants: Vec<String>,
    orientation: u16,
    active: Option<[usize; 4]>,
    crop: Option<[usize; 4]>,
    baseline_exposure: f32,
    iso: Option<u32>,
    exposure_time: Option<f32>,
    aperture: Option<f32>,
    focal_length: Option<f32>,
    distance: Option<f32>,
    lens_maker: Option<String>,
    lens: Option<String>,
    lens_db: Option<String>,
    capture_date: Option<String>,
    serial_number: Option<String>,
    calibration: Vec<(f32, M3, Option<M3>)>,
    analog_balance: Option<[f32; 3]>,
    fuji_dr: Option<u16>,
    full_size: [usize; 2],
    style: Option<(String, String, String)>,
    auto_look: Option<String>,
    learn_key: Option<String>,
    as_shot: (f32, f32),
    base_ev: f32,
    lr_offset: f32,
    cam_xyz_shot: M3,
    info_rows: Vec<(String, String)>,
    summary: String,
}

impl CameraData {
    /// Is this a file of the version this build reads?
    pub(crate) fn readable(&self) -> bool {
        self.version == CAMERA_DATA_VERSION
    }
}

/// The merge behind a merged document.
#[derive(Debug)]
pub struct Merged {
    pub source: crate::merged::MergedSource,
    pub meta: crate::merged::Meta,
    /// the reference frame is not there: the camera data comes from the cache ([`CameraData`]) and only what the cache
    /// holds can be shown – nothing is merged anew, the lens correction of the file is not available
    pub offline: bool,
    /// the document was opened for an output the user asked for (export, print, copy): its full resolution is merged
    /// also when the user cancelled that result before. The document on screen is not: what it needs by itself (the
    /// sharp picture, previews) never starts a merge the user stopped.
    pub asked: std::sync::atomic::AtomicBool,
    /// the merge is not computed yet: the pixels are those of the reference frame until it is there (the app starts
    /// the computation and puts the result in place)
    pub pending: bool,
}

pub(crate) use photo_meta::orientation::exif_quarters as quarters;

/// Non-Sigma RAW (extension)?
pub fn is_raw(p: &Path) -> bool {
    photo_meta::formats::is_raw_extension(p.extension().and_then(|e| e.to_str()).unwrap_or(""))
}

/// Finished image (JPEG, HEIC, TIFF, PNG) that can be edited here?
pub fn is_image(p: &Path) -> bool {
    crate::host::get().is_finished_image_extension(p.extension().and_then(|e| e.to_str()).unwrap_or(""))
}

/// lensfun for finished images: found profile and why it applies (or not) automatically.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LensStatus {
    pub profile: Option<String>,
    pub reason: String,
    pub default_on: bool,
}

/// What the lens tools show of the correction in use once it is determined (it is computed with the development):
/// the source ("Kamera", "lensfun" …, `None` = no correction) and the source per part (geometry incl. lateral colour,
/// vignetting).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LensReport {
    pub source: Option<String>,
    pub parts: (Option<String>, Option<String>),
}

/// HDR gain map as a factor map at preview size: log2(HDR/SDR) of the luminance per pixel. The
/// development acts on the SDR image; the display on an EDR screen multiplies the
/// developed (linear) image by 2^(map · k), k = available/maximum headroom (≤ 1).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HdrMap {
    pub w: usize,
    pub h: usize,
    pub log2: Vec<f32>,
    /// largest brightening (linear, e.g. 3.8)
    pub headroom: f32,
    pub iso: bool,
    /// log2 headroom of base and alternate (for the weight per screen)
    pub base_headroom: f32,
    pub alt_headroom: f32,
}

/// The HDR gain map of a finished image's file, read the first time it is asked for: the HDR display, an export with
/// HDR, the automatic HDR switch ([`crate::export::hdr_auto`]) – not on every opening (a second pass over the file
/// that decodes the map). A cheap look decides first whether the file may have one at all
/// (`library::imageio_common::may_have_gain_map`).
#[derive(Default)]
pub(crate) struct SourceHdr {
    /// the file and the preview size the map is read for; `None`: no map
    from: Option<(PathBuf, usize, usize)>,
    map: std::sync::OnceLock<Option<Arc<HdrMap>>>,
}

impl SourceHdr {
    fn lazy(path: &Path, w: usize, h: usize) -> SourceHdr {
        SourceHdr { from: photo_meta::image::may_have_gain_map(path).then(|| (path.to_path_buf(), w, h)), map: Default::default() }
    }

    fn get(&self) -> Option<Arc<HdrMap>> {
        self.map.get_or_init(|| self.from.as_ref().and_then(|(p, w, h)| HdrMap::read(p, *w, *h)).map(Arc::new)).clone()
    }

    /// Read already (tests: opening reads nothing).
    pub fn read_yet(&self) -> bool {
        self.map.get().is_some()
    }
}

impl RawDoc {
    /// The HDR gain map of the file (iPhone, Ultra HDR …): brightening per preview pixel relative to the SDR image; read
    /// the first time it is asked for ([`SourceHdr`]).
    pub fn hdr(&self) -> Option<Arc<HdrMap>> {
        self.hdr.get()
    }

    /// Was the file's gain map read already (tests)?
    pub fn hdr_read_yet(&self) -> bool {
        self.hdr.read_yet()
    }
}

impl HdrMap {
    fn read(path: &Path, w: usize, h: usize) -> Option<HdrMap> {
        let info = crate::host::get().image_hdr_info(path)?;
        let gm = crate::host::get().image_gain_map(path)?;
        // the map comes from the file (or the system's reader): no map of size 0 or shorter than its size says
        if gm.w == 0 || gm.h == 0 || gm.log2.len() < gm.w * gm.h || !gm.alternate_headroom.is_finite() {
            return None;
        }
        // to preview size (bilinear; the map is smooth)
        let mut log2 = Vec::with_capacity(w * h);
        for y in 0..h {
            let fy = ((y as f32 + 0.5) * gm.h as f32 / h as f32 - 0.5).clamp(0.0, (gm.h - 1) as f32);
            let (y0, ty) = (fy.floor() as usize, fy.fract());
            let y1 = (y0 + 1).min(gm.h - 1);
            for x in 0..w {
                let fx = ((x as f32 + 0.5) * gm.w as f32 / w as f32 - 0.5).clamp(0.0, (gm.w - 1) as f32);
                let (x0, tx) = (fx.floor() as usize, fx.fract());
                let x1 = (x0 + 1).min(gm.w - 1);
                let v = |xx: usize, yy: usize| gm.log2[yy * gm.w + xx];
                let a = v(x0, y0) + tx * (v(x1, y0) - v(x0, y0));
                let b = v(x0, y1) + tx * (v(x1, y1) - v(x0, y1));
                log2.push(a + ty * (b - a));
            }
        }
        Some(HdrMap { w, h, log2, headroom: info.headroom.max(gm.alternate_headroom.exp2()), iso: info.iso, base_headroom: gm.base_headroom, alt_headroom: gm.alternate_headroom })
    }

    /// Weight of the map for a screen with `display_headroom` (linear headroom, 1 = SDR):
    /// ISO 21496-1, linear in log2 between base and alternate headroom.
    pub fn weight(&self, display_headroom: f32) -> f32 {
        let d = (self.alt_headroom - self.base_headroom).max(1e-3);
        ((display_headroom.max(1.0).log2() - self.base_headroom) / d).clamp(0.0, 1.0)
    }
}

/// Editable with `rawdev` (RAW or finished image)?
pub fn is_editable(p: &Path) -> bool {
    is_raw(p) || is_image(p)
}

/// Info for a finished image: linear sRGB as "camera RGB" (matrix XYZ → sRGB, white balance
/// neutral), so that the same chain (white balance by the DNG method, working space) applies.
pub(crate) fn info_for_image(path: &Path, w: usize, h: usize, o: u32) -> raw::Info {
    let e = crate::host::get().image_properties(path).unwrap_or_default();
    let xyz_srgb = color::inv(&color::srgb_to_xyz_d65()).expect("sRGB");
    let format = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_uppercase();
    raw::Info {
        format,
        maker: e.maker.clone().unwrap_or_default(),
        model: e.camera.clone().unwrap_or_default(),
        mode: String::new(),
        width: w,
        height: h,
        channels: 3,
        bits: 16,
        sensor: raw::Sensor::Linear,
        cfa: String::new(),
        cfa_size: (0, 0),
        black: Vec::new(),
        black_pattern: (1, 1, 1),
        white: vec![1.0],
        wb: Some([1.0; 3]),
        matrix: Some(("D65".into(), xyz_srgb)),
        matrix_illuminants: vec!["D65".into()],
        orientation: o as u16,
        active: None,
        crop: None,
        fuji_rotated: false,
        baseline_exposure: 0.0,
        dng_profile: Vec::new(),
        exif: raw::Exif {
            iso: e.iso.map(|v| v as u32),
            exposure_time: e.time.map(|v| v as f32),
            aperture: e.aperture.map(|v| v as f32),
            focal_length: e.focal.map(|v| v as f32),
            distance: None,
            lens_maker: None,
            lens: e.lens.clone(),
            lens_db: None,
            capture_date: e.capture.clone(),
            serial_number: None,
        },
        corrections: Vec::new(),
        calibration: vec![color::Calibration { kelvin: 6504.0, color: xyz_srgb, forward: None }],
        analog_balance: None,
        fuji_dr: None,
    }
}

/// Error text of an output of a merged photo whose result is not there and cannot be computed.
pub const MERGE_NOT_READY: &str = "HDR-Ergebnis fehlt im Cache";

/// The document for an output: `first` as opened; when it stands in for something still to be computed
/// (`pending` names it) that is computed and the document opened again. A document still pending after that is an
/// error, never the output.
fn settle_for_output<D, P>(first: Option<D>, pending: impl Fn(&D) -> Option<P>, compute: impl FnOnce(&P) -> Result<(), String>, reopen: impl FnOnce() -> Result<Option<D>, String>) -> Result<Option<D>, String> {
    let Some(doc) = first else { return Ok(None) };
    let Some(p) = pending(&doc) else { return Ok(Some(doc)) };
    drop(doc);
    compute(&p)?;
    match reopen()? {
        Some(d) if pending(&d).is_some() => Err(MERGE_NOT_READY.into()),
        other => Ok(other),
    }
}

impl RawDoc {
    /// Is this the document of a merged photo whose result is not there yet – the reference frame standing in while
    /// the app computes the merge? Its pixels are a single exposure: they may be shown while waiting, but are never
    /// stored or handed out as a picture of the merged photo (grid and large previews, copies, the remote view).
    pub fn stands_in(&self) -> bool {
        self.merged.as_ref().is_some_and(|m| m.pending)
    }

    /// Open: decode, preview, white balance values, picture style. `keep_going`: abort while browsing. Automatic
    /// engine (graineo, Apple only for files graineo cannot decode); see [`Self::open_for`].
    pub fn open(path: &Path, keep_going: &dyn Fn() -> bool) -> Result<Option<RawDoc>, String> {
        Self::open_for(path, &Settings::default(), keep_going)
    }

    /// Open with the engine of the settings (`RawAdjust::engine`, see [`apple::Choice`]); the white balance of the
    /// settings is the first rendering of the Apple path.
    pub fn open_for(path: &Path, s: &Settings, keep_going: &dyn Fn() -> bool) -> Result<Option<RawDoc>, String> {
        Self::open_sized(path, s, false, keep_going)
    }

    /// [`Self::open_for`] for a view that needs the full resolution only when asked for (weak computers, the planner's
    /// `keep_decoded_full`): a large JPEG is decoded at a reduced size for the preview, its whole image later from the
    /// file read here once ([`Self::open_image`]). Every other photo opens as with [`Self::open_for`].
    pub fn open_preview_for(path: &Path, s: &Settings, keep_going: &dyn Fn() -> bool) -> Result<Option<RawDoc>, String> {
        Self::open_sized(path, s, true, keep_going)
    }

    fn open_sized(path: &Path, s: &Settings, reduced: bool, keep_going: &dyn Fn() -> bool) -> Result<Option<RawDoc>, String> {
        let request = s.raw.engine.clone();
        let mut doc = match Self::open_engine(path, s, reduced, keep_going) {
            Ok(Some(d)) => d,
            other => return other,
        };
        doc.engine_request = request;
        Ok(Some(doc))
    }

    /// Open for an output (export, print): like [`Self::open_for`], but a merged photo whose result is not in the cache
    /// is merged first (blocking, from its sources) – the reference frame that stands in while the app computes is
    /// never the output. When the merge cannot be computed the error says so. The neural denoising the settings ask for
    /// is there too ([`crate::ai_denoise::ensure`]): it may take long, `keep_going` ends the wait.
    pub fn open_for_output(path: &Path, s: &Settings, keep_going: &dyn Fn() -> bool) -> Result<Option<RawDoc>, String> {
        let doc = Self::open_ahead_for_output(path, s, keep_going)?;
        if let Some(d) = &doc {
            crate::ai_denoise::ensure(d, s, keep_going)?;
        }
        Ok(doc)
    }

    /// [`Self::open_for_output`] for the next photo of a batch: without the neural denoising, which waits for its turn
    /// (the caller asks for it with [`crate::ai_denoise::ensure`]).
    pub fn open_ahead_for_output(path: &Path, s: &Settings, keep_going: &dyn Fn() -> bool) -> Result<Option<RawDoc>, String> {
        let open = || Self::open_for(path, s, keep_going);
        let doc = settle_for_output(
            open()?,
            |d| d.merged.as_ref().filter(|m| m.pending).map(|m| m.source.clone()),
            // (through the app's one entrance for merges: never beside another merge)
            |src| crate::merged::compute_output(src, true).map(|_| ()),
            open,
        )?;
        if let Some(m) = doc.as_ref().and_then(|d| d.merged.as_ref()) {
            m.asked.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(doc)
    }

    fn open_engine(path: &Path, s: &Settings, reduced: bool, keep_going: &dyn Fn() -> bool) -> Result<Option<RawDoc>, String> {
        // a merged photo has no file of its own (library file without a file on disk): the recipe decides, not the
        // disk – a file that got onto its path (an export into the folder of the sources) is never taken for it.
        // The library is asked only for a path that is not there or carries the name of a merged photo.
        if !path.exists() || photo_meta::merge::has_merge_name(path) {
            if let Some(src) = crate::merged::lookup(path) {
                return Self::open_merged(path, src, keep_going);
            }
        }
        if is_image(path) {
            return Self::open_image(path, reduced).map(Some);
        }
        let choice = apple::Choice::parse(s.raw.engine.as_deref());
        if let apple::Choice::Apple(v) = &choice {
            if apple::available() {
                // why graineo cannot decode the file (header only, no pixel data)
                let blocked = raw::check_decodable(path).err().map(|e| match e {
                    raw::Error::Unsupported(why) => why,
                    e => e.to_string(),
                });
                match apple::open(path, s, v.as_deref(), apple::Reason::Chosen, blocked) {
                    Ok(d) => return Ok(Some(d)),
                    // not supported (any more) or failed: graineo, the entry stays (the UI says so)
                    Err(e) => eprintln!("apple raw {}: {e} – graineo", path.display()),
                }
            }
        }
        let t = sysdirs::clock::Instant::now();
        let f = match raw::RawFile::open(path) {
            Ok(f) => f,
            // a file graineo cannot decode (Nikon High Efficiency, implausible decoder result, a camera the decoder does
            // not know yet): the system engine, if it knows the file
            Err(raw::Error::Unsupported(why)) if (why == raw::NIKON_HE || why == raw::DECODE_IMPLAUSIBLE || raw::unknown_camera(&why).is_some()) && apple::available() => {
                return match apple::open(path, s, None, apple::Reason::Fallback, Some(why.clone())) {
                    Ok(d) => Ok(Some(d)),
                    Err(e) => {
                        eprintln!("apple raw fallback {}: {e}", path.display());
                        Err(raw::Error::Unsupported(why).to_string())
                    }
                };
            }
            Err(e) => return Err(e.to_string()),
        };
        crate::timings::lap("CPU read RAW file", t.elapsed());
        if !keep_going() {
            return Ok(None);
        }
        let info = f.info.clone();
        crate::linear_highlights::remember(path, info.sensor);
        let b = f.basis(Demosaic::Auto, true, true, Size::Preview(PREVIEW_EDGE)).map_err(|e| e.to_string())?;
        // stages of the binned preview for measurements (no-op unless `timings::collect` is on)
        for (n, d) in &b.timings {
            crate::timings::lap(&format!("CPU {n}"), *d);
        }
        if !keep_going() {
            return Ok(None);
        }
        let wb = info.wb.unwrap_or([1.0; 3]);
        let n_shot = [wb[1] / wb[0], 1.0, wb[1] / wb[2]];
        let as_shot = crate::wb::temp_from_neutral(&info, n_shot).unwrap_or((5500.0, 0.0));
        let cam_xyz_shot = f.color_dng(wb).map(|c| c.camera_to_xyz_d50).unwrap_or(color::diag([1.0; 3]));
        let auto_neutral = auto_neutral(&b.px, wb).unwrap_or(n_shot);
        let mut base_ev = raw::development::BASE_EV + raw::development::camera_ev_for(&info.maker, &info.model, info.baseline_exposure) + info.baseline_exposure;
        base_ev += raw::development::fuji_compensation(&info.maker, &info.model, info.exif.iso, info.fuji_dr);
        let lr_offset = raw::development::fuji_lightroom_offset(&info.maker, &info.model, info.exif.iso, info.fuji_dr);
        let std_look = raw::development::camera_look(&info.maker, &info.model).map(|l| Arc::new(raw::development::LookLut::new(&l)));
        let picture_style = raw::picture_style::read(path);
        let short = raw::picture_style::camera_short(&info.maker, &info.model);
        let looks: Vec<String> = crate::looks::names_for_camera(&short);
        let auto_look = picture_style.as_ref().map(|b| format!("{}/{}", b.camera_short(), b.style)).filter(|n| looks.contains(n));
        let learn_key = picture_style.as_ref().filter(|b| raw::learn_look::learnable_style(b)).map(|b| format!("{}/{}", b.camera_short(), raw::learn_look::style_key(b)));
        let (info_rows, summary) = info_texts(&info, picture_style.as_ref(), as_shot);
        let full_size = [b.full.0, b.full.1];
        let preview = Arc::new(Stage::new(b.px, b.width, b.height, b.profile));
        if std::env::var_os("GRAINEO_LOG").is_some() {
            eprintln!("raw open {}: {:.0?} ({}×{} preview, {:?})", path.display(), t.elapsed(), preview.w, preview.h, b.timings);
        }
        Ok(Some(RawDoc {
            path: path.to_path_buf(),
            logical_path: path.to_path_buf(),
            orientation: quarters(info.orientation),
            info,
            full_size,
            preview,
            picture_style,
            auto_look,
            learn_key,
            plain: Default::default(),
            looks,
            as_shot,
            auto_neutral,
            base_ev,
            lr_offset,
            cam_xyz_shot,
            std_look,
            info_rows,
            summary,
            finished: false,
            hdr: SourceHdr::default(),
            above_white: false,
            file: Mutex::new(Some(f)),
            encoded: None,
            full: Mutex::new(None),
            full_detail: Mutex::new(None),
            full_gpu: Default::default(),
            full_busy: Mutex::new(()),
            preview_detail: Mutex::new(Vec::new()),
            parts: Mutex::new(Vec::new()),
            half: Default::default(),
            finished_noise: Default::default(),
            seg: SegBases::default(),
            correction: Mutex::new(None),
            looks_cache: Mutex::new(Vec::new()),
            matched: Mutex::new(None),
            apple: None,
            engine_request: None,
            ai: Default::default(),
            merged: None,
        }))
    }

    /// Open a finished image (JPEG, HEIC, TIFF, PNG): linear, without tone curve and camera look.
    /// `reduced`: a large JPEG decoded at a reduced size ([`Self::open_preview_for`]).
    fn open_image(path: &Path, reduced: bool) -> Result<RawDoc, String> {
        // a JPEG large enough: decoded at a reduced size (DCT scaling, `library::imageio::linear_reduced_from`) for the
        // preview; the whole image only when the full resolution is asked for, from the file read here once.
        // `GRAINEO_JPEG_FULL_OPEN=1`: decoded whole as before (comparisons).
        let mut read = None;
        if reduced && std::env::var_os("GRAINEO_JPEG_FULL_OPEN").is_none() {
            if let Some(bytes) = sysdirs::vfs::read(path).ok().map(Arc::new) {
                read = Some(bytes.clone());
                // at least twice the preview edge: most of the reduction stays the linear averaging of `downscale`
                // (DCT scaling alone averages in the encoded values; measured: ΔE00 p99 ≈ 2 at the preview's edges)
                if let Some(r) = crate::host::get().image_linear_reduced_from(&bytes, 2 * PREVIEW_EDGE) {
                    let o = crate::host::get().image_properties(path).and_then(|e| e.orientation).unwrap_or(1);
                    return Ok(Self::image_doc(path, r.full, o, (&r.px, r.size), None, Some(bytes)));
                }
            }
        }
        // not reducible: decoded whole, from the bytes already read where the decoder takes them (not read twice)
        let from_bytes = read.as_deref().and_then(|b| crate::host::get().image_linear_full_from(b)).map(|(w, h, px)| (w, h, px, crate::host::get().image_properties(path).and_then(|e| e.orientation).unwrap_or(1)));
        let (w, h, px, o) = match from_bytes {
            Some(d) => d,
            None => crate::host::get().image_linear_full(path).ok_or_else(|| format!("{}: Bild nicht lesbar", path.display()))?,
        };
        // the noise model only once a noise reduction is set ([`Self::stage_profile`])
        let full = Arc::new(Stage::new(px, w, h, None));
        Ok(Self::image_doc(path, [w, h], o, (&full.px, [w, h]), Some(full.clone()), None))
    }

    /// The document of a finished image of `full` pixels: preview made from `src` (the whole image or a reduced
    /// decode), the decoded whole image when it is there, or the file to decode it from later. The noise model follows
    /// when a noise reduction is set ([`Self::stage_profile`]).
    fn image_doc(path: &Path, full_size: [usize; 2], o: u32, src: (&[[f32; 3]], [usize; 2]), full: Option<Arc<Stage>>, encoded: Option<Arc<Vec<u8>>>) -> RawDoc {
        let [w, h] = full_size;
        let info = info_for_image(path, w, h, o);
        let f = (PREVIEW_EDGE as f32 / w.max(h) as f32).min(1.0);
        let (pw, ph) = (((w as f32 * f).round() as usize).max(1), ((h as f32 * f).round() as usize).max(1));
        let small = raw::development::downscale(src.0, src.1[0], src.1[1], pw, ph);
        let cam_xyz_shot = color::determine([1.0; 3], &info.calibration, &color::diag([1.0; 3])).map(|c| c.camera_to_xyz_d50).unwrap_or(color::diag([1.0; 3]));
        let (info_rows, summary) = info_texts(&info, None, crate::wb::image_white());
        // the file's gain map: only where the file may have one, and read only when asked for ([`Self::hdr`])
        let hdr = SourceHdr::lazy(path, pw, ph);
        // floating-point originals (TIFF) may carry light above SDR white; 8/16-bit images end at 1.0
        let above_white = small.iter().any(|p| p[0].max(p[1]).max(p[2]) > 1.001);
        RawDoc {
            path: path.to_path_buf(),
            logical_path: path.to_path_buf(),
            orientation: quarters(info.orientation),
            info,
            full_size: [w, h],
            preview: Arc::new(Stage::new(small, pw, ph, None)),
            picture_style: None,
            auto_look: None,
            learn_key: None,
            plain: Default::default(),
            looks: Vec::new(),
            as_shot: crate::wb::image_white(),
            auto_neutral: [1.0; 3],
            base_ev: 0.0,
            lr_offset: 0.0,
            cam_xyz_shot,
            std_look: None,
            info_rows,
            summary,
            finished: true,
            hdr,
            above_white,
            file: Mutex::new(None),
            encoded,
            full: Mutex::new(full),
            full_detail: Mutex::new(None),
            full_gpu: Default::default(),
            full_busy: Mutex::new(()),
            preview_detail: Mutex::new(Vec::new()),
            parts: Mutex::new(Vec::new()),
            half: Default::default(),
            finished_noise: Default::default(),
            seg: SegBases::default(),
            correction: Mutex::new(None),
            looks_cache: Mutex::new(Vec::new()),
            matched: Mutex::new(None),
            apple: None,
            engine_request: None,
            ai: Default::default(),
            merged: None,
        }
    }

    /// Open a merged photo ([`crate::merged`]): the reference RAW for camera, colour, looks and lens; the pixels from the
    /// merge (cache, computed again from the sources when the cache is gone).
    pub fn open_merged(path: &Path, src: crate::merged::MergedSource, keep_going: &dyn Fn() -> bool) -> Result<Option<RawDoc>, String> {
        let reference = src.reference();
        let cached = crate::merged::read_meta(&src.key).and_then(|m| Some((m, crate::merged::read_preview(&src.key)?)));
        if cached.is_some() {
            crate::merged::used(&src);
        }
        // the reference as an ordinary RAW: camera data, white balance, looks, lens. When it is not there (the source
        // was deleted, its drive is not connected) a result in the cache still opens, with the camera data stored
        // beside it – the finished picture does not depend on its sources.
        let opened = if !reference.is_file() {
            Err(format!("{}: Quelle fehlt", reference.display()))
        } else if crate::foveon_frames::is_foveon(&reference) {
            // Foveon: the reference's camera data and colour; its pixels never stand in (they are not developed here)
            Self::foveon_reference(&reference).map(Some)
        } else if src.focus.is_some() && is_image(&reference) {
            Self::finished_reference(&reference).map(Some)
        } else {
            Self::open_engine(&reference, &Settings::default(), false, keep_going)
        };
        let (mut doc, offline) = match opened {
            Ok(Some(d)) => (d, false),
            Ok(None) => return Ok(None),
            Err(e) => match cached.as_ref().and_then(|_| crate::merged::read_camera(&src.key)) {
                Some(c) => (Self::from_camera(c, &reference), true),
                None => return Err(e),
            },
        };
        if doc.apple.is_some() || doc.finished && src.focus.is_none() {
            return Err("HDR: Referenzbild nicht als Mosaik lesbar".into());
        }
        let label = merged_label(&src);
        let Some((meta, pv)) = cached else {
            // not computed yet (a merge just started, or the cache is gone): the reference stands in, never a wait here;
            // the app computes the merge and puts it in place (`hdr_live.rs`)
            let meta = crate::merged::Meta { summary: hdr::Summary { reference: crate::merged::reference_index(src.settings.reference, || None, src.sources.len()), ev: Vec::new(), shift: Vec::new(), warnings: Vec::new() }, headroom: 1.0, algo: hdr::ALGO_VERSION, pattern: [[1; 6]; 6], base: None, focus: None };
            doc.path = path.to_path_buf();
            doc.logical_path = path.to_path_buf();
            doc.summary = merged_summary(label, &doc.summary, src.sources.len());
            if doc.preview.w == 0 || doc.preview.h == 0 {
                // Foveon reference: no pixels of its own. A small neutral grey frame with the photo's aspect stands in
                // until the merge arrives (an empty stage would break the preview, histograms and tone map).
                let [fw, fh] = doc.full_size;
                let long = fw.max(fh).max(1) as f32;
                let (w, h) = (((fw as f32 / long) * 64.0).round().max(1.0) as usize, ((fh as f32 / long) * 64.0).round().max(1.0) as usize);
                doc.preview = Arc::new(Stage::new(vec![[0.18; 3]; w * h], w, h, None));
            }
            doc.merged = Some(Arc::new(Merged { source: src, meta, pending: true, offline: false, asked: Default::default() }));
            return Ok(Some(doc));
        };
        if !offline {
            // (kept beside the result for the day the reference is gone)
            crate::merged::write_camera(&src.key, &doc.camera_data());
        }
        doc.full_size = meta.size().unwrap_or(doc.full_size);
        // (a finished picture is opened with its pixels, those of the reference)
        (doc.full, doc.encoded) = (Mutex::new(None), None);
        let profile = crate::merged::profile(&meta, &doc.info, pv.noise, pv.w, doc.full_size[0]);
        let wb = doc.info.wb.unwrap_or([1.0; 3]);
        if !doc.finished {
            doc.auto_neutral = auto_neutral(&pv.px, wb).unwrap_or(doc.auto_neutral);
        }
        doc.preview = Arc::new(Stage::new(pv.px, pv.w, pv.h, Some(profile)));
        doc.path = path.to_path_buf();
        doc.logical_path = path.to_path_buf();
        doc.summary = merged_summary(label, &doc.summary, src.sources.len());
        doc.merged = Some(Arc::new(Merged { source: src, meta, pending: false, offline, asked: Default::default() }));
        Ok(Some(doc))
    }

    /// The reference of a stack of finished pictures: opened as such, but its gain map belongs to it alone.
    fn finished_reference(reference: &Path) -> Result<RawDoc, String> {
        let mut doc = Self::open_image(reference, true)?;
        doc.hdr = SourceHdr::default();
        doc.above_white = false;
        Ok(doc)
    }

    /// The reference of a Foveon merge (X3F): camera data and colour as the general path reads them
    /// ([`crate::foveon_frames::info`]), no pixels (the merge supplies them).
    fn foveon_reference(reference: &Path) -> Result<RawDoc, String> {
        let s = develop::Session::open(reference).map_err(|e| format!("{}: {e}", reference.display()))?;
        let [w, h] = s.size();
        let info = crate::foveon_frames::info(reference, &s.cal, w, h).map_err(|e| e.to_string())?;
        drop(s);
        let wb = info.wb.unwrap_or([1.0; 3]);
        let n_shot = [wb[1] / wb[0], 1.0, wb[1] / wb[2]];
        let as_shot = crate::wb::temp_from_neutral(&info, n_shot).unwrap_or((5500.0, 0.0));
        let cam_xyz_shot = color::determine([1.0 / wb[0], 1.0 / wb[1], 1.0 / wb[2]], &info.calibration, &color::diag([1.0; 3])).map(|c| c.camera_to_xyz_d50).unwrap_or(color::diag([1.0; 3]));
        let (info_rows, summary) = info_texts(&info, None, as_shot);
        let i = &info;
        let c = CameraData {
            version: CAMERA_DATA_VERSION,
            format: i.format.clone(),
            maker: i.maker.clone(),
            model: i.model.clone(),
            mode: i.mode.clone(),
            width: i.width,
            height: i.height,
            channels: i.channels,
            bits: i.bits,
            xtrans: false,
            cfa: i.cfa.clone(),
            cfa_size: i.cfa_size,
            black: i.black.clone(),
            black_pattern: i.black_pattern,
            white: i.white.clone(),
            wb: i.wb,
            matrix: i.matrix.clone(),
            matrix_illuminants: i.matrix_illuminants.clone(),
            orientation: i.orientation,
            active: None,
            crop: None,
            baseline_exposure: 0.0,
            iso: i.exif.iso,
            exposure_time: i.exif.exposure_time,
            aperture: i.exif.aperture,
            focal_length: i.exif.focal_length,
            distance: None,
            lens_maker: None,
            lens: i.exif.lens.clone(),
            lens_db: None,
            capture_date: i.exif.capture_date.clone(),
            serial_number: i.exif.serial_number.clone(),
            calibration: i.calibration.iter().map(|c| (c.kelvin, c.color, c.forward)).collect(),
            analog_balance: None,
            fuji_dr: None,
            full_size: [w, h],
            style: None,
            auto_look: None,
            learn_key: None,
            as_shot,
            base_ev: raw::development::BASE_EV,
            lr_offset: 0.0,
            cam_xyz_shot,
            info_rows,
            summary,
        };
        Ok(Self::from_camera(c, reference))
    }

    /// What a merged photo needs of its reference frame beyond the pixels (see [`CameraData`]).
    pub(crate) fn camera_data(&self) -> CameraData {
        let i = &self.info;
        let region = |r: &raw::Region| [r.x, r.y, r.w, r.h];
        CameraData {
            version: CAMERA_DATA_VERSION,
            format: i.format.clone(),
            maker: i.maker.clone(),
            model: i.model.clone(),
            mode: i.mode.clone(),
            width: i.width,
            height: i.height,
            channels: i.channels,
            bits: i.bits,
            xtrans: i.sensor == raw::Sensor::XTrans,
            cfa: i.cfa.clone(),
            cfa_size: i.cfa_size,
            black: i.black.clone(),
            black_pattern: i.black_pattern,
            white: i.white.clone(),
            wb: i.wb,
            matrix: i.matrix.clone(),
            matrix_illuminants: i.matrix_illuminants.clone(),
            orientation: i.orientation,
            active: i.active.as_ref().map(region),
            crop: i.crop.as_ref().map(region),
            baseline_exposure: i.baseline_exposure,
            iso: i.exif.iso,
            exposure_time: i.exif.exposure_time,
            aperture: i.exif.aperture,
            focal_length: i.exif.focal_length,
            distance: i.exif.distance,
            lens_maker: i.exif.lens_maker.clone(),
            lens: i.exif.lens.clone(),
            lens_db: i.exif.lens_db.clone(),
            capture_date: i.exif.capture_date.clone(),
            serial_number: i.exif.serial_number.clone(),
            calibration: i.calibration.iter().map(|c| (c.kelvin, c.color, c.forward)).collect(),
            analog_balance: i.analog_balance,
            fuji_dr: i.fuji_dr,
            full_size: self.full_size,
            style: self.picture_style.as_ref().map(|p| (p.maker.clone(), p.model.clone(), p.style.clone())),
            auto_look: self.auto_look.clone(),
            learn_key: self.learn_key.clone(),
            as_shot: self.as_shot,
            base_ev: self.base_ev,
            lr_offset: self.lr_offset,
            cam_xyz_shot: self.cam_xyz_shot,
            info_rows: self.info_rows.clone(),
            summary: self.summary.clone(),
        }
    }

    /// A document without a file from stored camera data: for a merged photo whose reference frame is gone. The
    /// pixels are set by the caller.
    fn from_camera(c: CameraData, reference: &Path) -> RawDoc {
        let region = |r: [usize; 4]| raw::Region { x: r[0], y: r[1], w: r[2], h: r[3] };
        let finished = is_image(reference);
        let foveon = c.format == "X3F";
        let info = raw::Info {
            format: c.format,
            maker: c.maker,
            model: c.model,
            mode: c.mode,
            width: c.width,
            height: c.height,
            channels: c.channels,
            bits: c.bits,
            // a Foveon reference (X3F) has no mosaic: three layers per pixel
            sensor: if foveon || finished {
                raw::Sensor::Linear
            } else if c.xtrans {
                raw::Sensor::XTrans
            } else {
                raw::Sensor::Bayer
            },
            cfa: c.cfa,
            cfa_size: c.cfa_size,
            black: c.black,
            black_pattern: c.black_pattern,
            white: c.white,
            wb: c.wb,
            matrix: c.matrix,
            matrix_illuminants: c.matrix_illuminants,
            orientation: c.orientation,
            active: c.active.map(region),
            crop: c.crop.map(region),
            fuji_rotated: false,
            baseline_exposure: c.baseline_exposure,
            dng_profile: Vec::new(),
            exif: raw::Exif {
                iso: c.iso,
                exposure_time: c.exposure_time,
                aperture: c.aperture,
                focal_length: c.focal_length,
                distance: c.distance,
                lens_maker: c.lens_maker,
                lens: c.lens,
                lens_db: c.lens_db,
                capture_date: c.capture_date,
                serial_number: c.serial_number,
            },
            corrections: Vec::new(),
            calibration: c.calibration.into_iter().map(|(kelvin, color, forward)| color::Calibration { kelvin, color, forward }).collect(),
            analog_balance: c.analog_balance,
            fuji_dr: c.fuji_dr,
        };
        let wb = info.wb.unwrap_or([1.0; 3]);
        let std_look = raw::development::camera_look(&info.maker, &info.model).map(|l| Arc::new(raw::development::LookLut::new(&l)));
        let looks: Vec<String> = crate::looks::names_for_camera(&raw::picture_style::camera_short(&info.maker, &info.model));
        RawDoc {
            path: reference.to_path_buf(),
            logical_path: reference.to_path_buf(),
            orientation: quarters(info.orientation),
            full_size: c.full_size,
            preview: Arc::new(Stage::new(Vec::new(), 0, 0, None)),
            picture_style: c.style.map(|(maker, model, style)| raw::picture_style::PictureStyle { maker, model, style, details: Vec::new() }),
            auto_look: c.auto_look,
            learn_key: c.learn_key,
            plain: Default::default(),
            looks,
            as_shot: c.as_shot,
            auto_neutral: [wb[1] / wb[0], 1.0, wb[1] / wb[2]],
            base_ev: c.base_ev,
            lr_offset: c.lr_offset,
            cam_xyz_shot: c.cam_xyz_shot,
            std_look,
            info_rows: c.info_rows,
            summary: c.summary,
            finished,
            hdr: SourceHdr::default(),
            above_white: false,
            file: Mutex::new(None),
            encoded: None,
            full: Mutex::new(None),
            full_detail: Mutex::new(None),
            full_gpu: Default::default(),
            full_busy: Mutex::new(()),
            preview_detail: Mutex::new(Vec::new()),
            parts: Mutex::new(Vec::new()),
            half: Default::default(),
            finished_noise: Default::default(),
            seg: SegBases::default(),
            correction: Mutex::new(None),
            looks_cache: Mutex::new(Vec::new()),
            matched: Mutex::new(None),
            apple: None,
            engine_request: None,
            ai: Default::default(),
            merged: None,
            info,
        }
    }

    /// The same merged photo with other pixels (a change of its recipe): camera data, looks and orientation stay, the
    /// stages of the old pixels go. `full`: the full resolution, when it is there already (otherwise it is read from
    /// the cache or computed when needed).
    /// `preview`: `None` keeps the preview of this document (only the full resolution is new).
    pub fn with_merged(&self, preview: Option<&hdr::Merged>, full: Option<&hdr::Merged>, source: crate::merged::MergedSource, meta: crate::merged::Meta) -> RawDoc {
        let wb = self.info.wb.unwrap_or([1.0; 3]);
        let full_size = meta.size().unwrap_or(self.full_size);
        let stage = preview.map(|p| {
            let prof = crate::merged::profile(&meta, &self.info, p.noise, p.w, full_size[0]);
            Arc::new(Stage::new(p.px.clone(), p.w, p.h, Some(prof)))
        });
        let full = full.map(|f| {
            let prof = crate::merged::profile(&meta, &self.info, f.noise, f.w, f.w);
            Arc::new(Stage::new(f.px.clone(), f.w, f.h, Some(prof)))
        });
        RawDoc {
            path: self.path.clone(),
            logical_path: self.logical_path.clone(),
            info: self.info.clone(),
            orientation: self.orientation,
            full_size,
            preview: stage.unwrap_or_else(|| self.preview.clone()),
            picture_style: self.picture_style.clone(),
            auto_look: self.auto_look.clone(),
            learn_key: self.learn_key.clone(),
            plain: std::sync::atomic::AtomicBool::new(self.plain.load(std::sync::atomic::Ordering::Relaxed)),
            looks: self.looks.clone(),
            as_shot: self.as_shot,
            auto_neutral: preview.and_then(|p| auto_neutral(&p.px, wb)).unwrap_or(self.auto_neutral),
            base_ev: self.base_ev,
            lr_offset: self.lr_offset,
            cam_xyz_shot: self.cam_xyz_shot,
            std_look: self.std_look.clone(),
            info_rows: self.info_rows.clone(),
            summary: merged_summary(merged_label(&source), &self.summary, source.sources.len()),
            finished: self.finished,
            hdr: SourceHdr::default(),
            above_white: self.above_white,
            file: Mutex::new(None),
            encoded: None,
            full: Mutex::new(full),
            full_detail: Mutex::new(None),
            full_gpu: Default::default(),
            full_busy: Mutex::new(()),
            seg: SegBases::default(),
            preview_detail: Mutex::new(if preview.is_none() { self.preview_detail.lock().unwrap_or_else(|e| e.into_inner()).clone() } else { Vec::new() }),
            parts: Mutex::new(Vec::new()),
            half: Default::default(),
            finished_noise: Default::default(),
            correction: Mutex::new(None),
            looks_cache: Mutex::new(self.looks_cache.lock().unwrap_or_else(|e| e.into_inner()).clone()),
            matched: Mutex::new(self.matched.lock().unwrap_or_else(|e| e.into_inner()).clone()),
            apple: None,
            engine_request: self.engine_request.clone(),
            ai: Default::default(),
            merged: Some(Arc::new(Merged { source, meta, pending: false, offline: self.merged.as_ref().is_some_and(|m| m.offline), asked: std::sync::atomic::AtomicBool::new(self.merged.as_ref().is_some_and(|m| m.asked.load(std::sync::atomic::Ordering::Relaxed))) })),
        }
    }

    /// Clip level of the stage for the capture sharpening (pixels at or above it are left alone): the white of the
    /// file, for a merged photo the white of its darkest frame.
    fn sharpen_clip(&self) -> f32 {
        let wb = self.info.wb.unwrap_or([1.0; 3]);
        0.95 * wb[1].min(wb[0]).min(wb[2]) * self.merged.as_ref().map_or(1.0, |m| m.meta.headroom.max(1.0))
    }

    /// Was this document opened for the engine the settings call for (`RawAdjust::engine`)? If not, the app opens the
    /// photo again. An automatic fallback whose version was pinned afterwards still fits.
    pub fn engine_fits(&self, s: &Settings) -> bool {
        let pin = self.apple.as_ref().map(|a| (a.reason == apple::Reason::Fallback, a.pin_value()));
        crate::facts::engine_fits(self.finished, &self.engine_request, pin.as_ref().map(|(f, p)| (*f, p.as_str())), s)
    }

    /// Is the decoded whole image of a finished image held (opened whole, or decoded since)?
    pub fn holds_decoded_full(&self) -> bool {
        self.full.lock().unwrap().is_some()
    }

    /// A finished image (JPEG, HEIC, TIFF, PNG) gives back its full resolution decoded on opening (12 bytes per pixel,
    /// ≈ 600 MB at 50 MP) until it is needed – zoom, export: it is then decoded again ([`Self::full_base`]).
    /// The preview stage stays. Nothing happens for RAWs and merged photos.
    pub fn drop_decoded_full(&self) {
        if self.finished && self.merged.is_none() {
            *self.full.lock().unwrap() = None;
        }
    }

    /// What preparing the full resolution of these settings needs in memory (`pools::need`, the one estimate of the
    /// planner, of the room checks of work ahead and of the card's book); nothing when it is there already.
    pub fn full_need(&self, s: &Settings) -> pools::need::Need {
        use pools::need::{full_resolution, Need, Way};
        if self.full_ready(s) {
            return Need::default();
        }
        full_resolution(self.full_need_way(s), Self::card_computes(), (self.full_size[0] * self.full_size[1]) as u64)
    }

    /// What the whole image of the zoomed view needs on top of the prepared full resolution (`pools::need`).
    pub fn whole_need(&self, s: &Settings) -> pools::need::Need {
        pools::need::whole_image(self.full_need_way(s), Self::card_computes(), (self.full_size[0] * self.full_size[1]) as u64)
    }

    /// The graphics card computes (allowed and there).
    fn card_computes() -> bool {
        pools::gpu_allowed() && crate::gpu::gpu().is_some()
    }

    /// The way the full resolution of these settings is computed ([`Self::full_need`]).
    pub fn full_need_way(&self, s: &Settings) -> pools::need::Way {
        use pools::need::Way;
        let key = self.detail_key(s);
        if self.finished || self.merged.is_some() {
            // the same test as `full_stage`: without noise reduction and lens correction the base is the detail stage
            Way::Finished { decoded_held: self.full.lock().unwrap().is_some(), detail: key.noise().active() || key.lens.is_some() }
        } else if matches!(self.info.sensor, raw::Sensor::XTrans) {
            Way::XTrans { detail: key.noise().active() }
        } else {
            Way::Bayer { detail: key.noise().active() }
        }
    }

    /// Give back only the full resolution of the raw stage.
    pub(crate) fn forget_full_base(&self) {
        *self.full.lock().unwrap() = None;
    }

    /// Release large intermediate states (full resolution, decoded file).
    pub fn release_memory(&self) {
        if let Some(a) = &self.apple {
            a.release();
        }
        for (_, st) in self.preview_detail.lock().unwrap().iter() {
            st.release_gpu();
        }
        *self.full.lock().unwrap() = None;
        *self.seg.full.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.full_detail.lock().unwrap() = None;
        self.parts.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.half.clear();
        self.full_gpu.clear();
        *self.file.lock().unwrap() = None;
        self.ai.release();
    }

    /// Base exposure for these settings: with Lightroom start values without the part Lightroom does not apply, so a
    /// photo edited in Lightroom keeps its brightness.
    pub fn base_ev_for(&self, s: &Settings) -> f32 {
        if s.raw.from_lightroom {
            self.base_ev - self.lr_offset
        } else {
            self.base_ev
        }
    }

    /// Camera neutral of the chosen white balance.
    pub fn target_neutral(&self, s: &Settings) -> Option<[f32; 3]> {
        // Apple path: the engine balanced already ([`apple::white_for`])
        if self.apple.is_some() {
            return None;
        }
        let r = &s.raw;
        match r.wb_mode.as_str() {
            "as_shot" | "" => None,
            "auto" => Some(self.auto_neutral),
            "custom" => crate::wb::neutral_for(&self.info, r.temperature, r.tint),
            v => crate::wb::preset(v).and_then(|(k, t)| crate::wb::neutral_for(&self.info, k, t)),
        }
    }

    /// (Kelvin, tint) of the chosen white balance (for the sliders).
    pub fn temp_tint(&self, s: &Settings) -> (f32, f32) {
        crate::facts::temp_tint(s, self.as_shot, self.auto_temp_tint())
    }

    /// (Kelvin, tint) of the automatic white balance (Apple path: the engine balanced already, as shot).
    pub fn auto_temp_tint(&self) -> (f32, f32) {
        if self.apple.is_some() {
            return self.as_shot;
        }
        crate::wb::temp_from_neutral(&self.info, self.auto_neutral).unwrap_or(self.as_shot)
    }

    /// Effective look name (or `None` = neutral). An unedited photo (`""`) starts neutral: the camera look
    /// ([`Self::auto_look`]) is applied only when it is chosen, then it is stored by name.
    pub fn look_name(&self, s: &Settings) -> Option<String> {
        crate::facts::look_name(s)
    }

    /// The learned look that is the standard of this shot's camera and style (switched on), with its strength.
    /// `None` for finished images, the plain development ([`Self::plain`]) and without a learned look.
    /// Linear scene rendering chosen ([`crate::learn::LINEAR_LOOK`]; RAWs only).
    pub fn is_linear(&self, s: &Settings) -> bool {
        !self.finished && s.raw.look == crate::learn::LINEAR_LOOK
    }

    pub fn learned_look(&self) -> Option<(Arc<raw::looks::Look>, f32)> {
        if self.plain.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        crate::facts::learned_active(self.finished, self.learn_key.as_deref())
    }

    pub(crate) fn look_for(&self, s: &Settings) -> Option<Arc<raw::looks::Look>> {
        let name = self.look_name(s)?;
        if name == crate::learn::IDENTITY_LOOK {
            return Some(Arc::new(crate::learn::identity_look()));
        }
        if name == crate::learn::MATCHED_LOOK {
            return self.matched_look();
        }
        let cache_name = if name.starts_with("film:") { format!("{}:{name}",raw::film_profile::generation()) } else { name.clone() };
        let mut c = self.looks_cache.lock().unwrap();
        if let Some((_, l)) = c.iter().find(|(n, _)| *n == cache_name) {
            return Some(l.clone());
        }
        // `film:<UUID>`: film profile (Camera Raw look with RGB table) from the user's files
        // own looks in the data folder before bundled ones (`crate::looks`)
        let l = crate::looks::find(&name).or_else(|| raw::film_profile::look_for_names(&name).map(Arc::new))?;
        if name.starts_with("film:") {c.retain(|(n,_)| !n.contains(":film:"));}
        c.push((cache_name, l.clone()));
        Some(l)
    }

    /// The tone curve matched to the camera's rendering of this photo ([`crate::learn::MATCHED_LOOK`]), computed once
    /// per opened photo (no lock is held while it renders the plain development). `None` if it cannot be computed
    /// (no camera rendering, alignment too weak): the development stays neutral, [`Self::matched_error`] says why.
    pub fn matched_look(&self) -> Option<Arc<raw::looks::Look>> {
        if let Some(r) = self.matched.lock().unwrap().as_ref() {
            return r.as_ref().ok().cloned();
        }
        let r = crate::learn::matched_look(self).map(Arc::new);
        if let Err(e) = &r {
            eprintln!("matched curve {}: {e}", self.path.display());
        }
        let out = r.as_ref().ok().cloned();
        *self.matched.lock().unwrap() = Some(r);
        out
    }

    /// Why the matched tone curve could not be computed (after a try).
    pub fn matched_error(&self) -> Option<String> {
        self.matched.lock().unwrap().as_ref().and_then(|r| r.as_ref().err().cloned())
    }

    /// Lens correction for full size (cached) and its source ("Kamera", "lensfun" …).
    pub fn correction(&self, key: DetailKey) -> (Option<Arc<Correction>>, Option<&'static str>) {
        let mut g = self.correction.lock().unwrap();
        if let Some((k, corr, q)) = g.as_ref() {
            if k.lens == key.lens && k.pin == key.pin && k.manual == key.manual {
                return (corr.clone(), *q);
            }
        }
        let res = key.lens.and_then(|(d, v, ca)| {
            let o = LensOptions { distortion: d as f32 / 100.0, vignette: v as f32 / 100.0, lateral_ca: ca, backup_enabled: false, pinned: pin_text(key.pin), manual: key.manual.map(|v| v as f32), ..Default::default() };
            // a focus stack may show a part of the picture the lens drew
            let part = self.merged.as_ref().and_then(|m| m.meta.focus.as_ref()).and_then(|f| f.part());
            let [w, h] = part.map_or(self.full_size, |p| p.0);
            // (a merged photo whose reference file is gone: the lens data of the file is not there, lensfun stands in)
            let k = if self.finished || self.apple.is_some() || self.merged.as_ref().is_some_and(|m| m.offline) {
                let i = &self.info;
                raw::lens::lensfun_img(&i.maker, &i.model, i.exif.lens.as_deref(), i.exif.focal_length, i.exif.aperture, w, h, &o)?.0
            } else {
                self.file_or_reopen()?.as_ref()?.lens_correction(w, h, &o)?
            };
            Some(Arc::new(match part {
                Some((_, r)) => k.part(r),
                None => k,
            }))
        });
        let source = res.as_ref().and_then(|k| k.geometry.as_ref().or(k.vignette.as_ref()).map(|t| t.kind.short()));
        *g = Some((key, res.clone(), source));
        (res, source)
    }

    /// Effective assignment of an own lens profile: the photo's own before the rules (`""` = none, `None` = automatic).
    pub fn lens_pin(&self, s: &Settings) -> Option<String> {
        if self.finished {
            // finished images: only a manually chosen lensfun lens counts (own and Adobe profiles are for RAWs)
            return s.raw.lens_profile.clone().filter(|p| p.starts_with(raw::lens::PIN_LENSFUN));
        }
        let i = &self.info;
        lensprof::assign::effective(&i.maker, &i.model, i.exif.lens.as_deref(), s.raw.lens_profile.as_deref())
    }

    /// Camera and lens name of the file as the lens assignment sees them.
    pub fn lens_identity(&self) -> (String, String, Option<String>) {
        let i = &self.info;
        (i.maker.clone(), i.model.clone(), i.exif.lens.clone())
    }

    /// Luminance weights for the colour noise reduction of this detail state ([`noise::apply`]): `None` for edits of
    /// older process versions (they render as before).
    pub(crate) fn keep_luminance(&self, key: DetailKey) -> Option<[f32; 3]> {
        key.keep_luma.then(|| self.luminance_weights())
    }

    /// Luminance weights of the base's linear RGB: for a RAW the Y row of its camera → XYZ (D65) matrix at the as-shot
    /// white balance (the base is white-balanced as shot); finished images are linear sRGB.
    fn luminance_weights(&self) -> [f32; 3] {
        if self.finished {
            return noise::REC709_LUMINANCE;
        }
        noise::luminance_weights(self.lum())
    }

    /// Key of the detail stage; for finished images the lensfun decision applies
    /// ([`RawDoc::lens_status`]: automatically off until the user switches it on). The neural denoising is part of it
    /// only while the document holds its image: until then the photo is developed without it, nothing here waits
    /// ([`crate::ai_denoise`]; outputs make sure of it first, [`crate::ai_denoise::ensure`]).
    pub fn detail_key(&self, s: &Settings) -> DetailKey {
        let mut k = self.detail_key_asked(s);
        if k.ai > 0 && !self.ai.full_here() {
            k.ai = 0;
        }
        k
    }

    fn detail_key_asked(&self, s: &Settings) -> DetailKey {
        // switched-off sections (lens corrections, details) at their defaults
        let eff = self.effective_settings(s);
        let s = &*eff;
        let mut k = DetailKey::from_settings(s);
        k.pin = pin_hash(self.lens_pin(s).as_deref());
        k.apple = self.apple.as_ref().map_or(0, |a| a.key(s));
        // the highlight method only exists for the mosaic of a RAW graineo decodes
        if self.finished || self.apple.is_some() || self.merged.is_some() {
            k.hl = false;
        }
        // neural denoising only where it can run (RAW decoded by graineo)
        if k.ai > 0 && !crate::ai_denoise::applicable(self) {
            k.ai = 0;
        }
        if self.finished {
            let on = s.raw.lens_image.unwrap_or_else(|| self.lens_status().default_on);
            if !on {
                k.lens = (k.manual != [0; 3]).then_some((0, 0, false));
            } else if k.lens.is_none() || k.lens == Some((0, 0, false)) {
                let r = &s.raw;
                k.lens = Some(((r.lens_distortion * 100.0).round() as u32, (r.lens_vignette * 100.0).round() as u32, r.lens_ca));
            }
        }
        k
    }

    /// lensfun for finished images: profile (if present), reason for the automatic decision.
    pub fn lens_status(&self) -> LensStatus {
        let i = &self.info;
        let profile = raw::lens::lensfun_profile(&i.maker, &i.model, i.exif.lens.as_deref(), i.exif.focal_length, i.exif.aperture).map(|p| p.1);
        let h = i.maker.to_ascii_lowercase();
        let phone = ["apple", "google", "samsung", "huawei", "xiaomi", "oneplus", "oppo", "vivo", "honor", "motorola", "nothing"].iter().any(|t| h.contains(t))
            || i.model.to_ascii_lowercase().contains("iphone");
        let corrected = ["fujifilm", "olympus", "om digital", "panasonic", "leica", "ricoh", "sony"].iter().any(|t| h.contains(t));
        let reason = if phone {
            "Aus: das Telefon hat das Bild schon korrigiert"
        } else if profile.is_none() {
            "Kein lensfun-Profil für Kamera und Objektiv"
        } else if corrected {
            "Aus: diese Kamera korrigiert ihre JPEGs selbst"
        } else if self.info.format.starts_with("TIF") {
            "Aus: TIFF meist aus einem RAW-Programm – nur einschalten, wenn Verzeichnung sichtbar ist"
        } else {
            "Aus: ob die Kamera schon korrigiert hat, steht nicht in der Datei – bei sichtbarer Verzeichnung einschalten"
        };
        LensStatus { profile, reason: reason.into(), default_on: false }
    }

    /// Source of the lens profile for the UI (without recomputing, if already known).
    pub fn lens_source(&self, s: &Settings) -> Option<&'static str> {
        let mut k = DetailKey::from_settings(s);
        k.pin = pin_hash(self.lens_pin(s).as_deref());
        if k.lens.is_none() {
            k.lens = Some((100, 100, true));
        }
        self.correction(k).1
    }

    /// Source of the lens profile, if already determined (without waiting or computing):
    /// `None` = not known yet, `Some(None)` = no profile.
    pub fn lens_source_known(&self) -> Option<Option<&'static str>> {
        let g = self.correction.try_lock().ok()?;
        g.as_ref().map(|(_, _, q)| *q)
    }

    /// Names of the sources of the lens correction per part (geometry incl. lateral colour, vignetting), if already
    /// determined: `None` = not known yet.
    pub fn lens_parts_known(&self) -> Option<(Option<String>, Option<String>)> {
        let g = self.correction.try_lock().ok()?;
        g.as_ref().map(|(_, c, _)| (c.as_ref().and_then(|c| c.geometry.as_ref().map(|p| p.source.clone())), c.as_ref().and_then(|c| c.vignette.as_ref().map(|p| p.source.clone()))))
    }

    /// [`LensReport`] once the correction is determined (`None` = not yet, or busy right now). One rule with
    /// [`Self::lens_source_known`] and [`Self::lens_parts_known`].
    pub fn lens_report(&self) -> Option<LensReport> {
        let source = self.lens_source_known()?;
        let parts = self.lens_parts_known()?;
        Some(LensReport { source: source.map(str::to_string), parts })
    }

    fn file_or_reopen(&self) -> Option<std::sync::MutexGuard<'_, Option<raw::RawFile>>> {
        if self.finished || self.apple.is_some() {
            return None;
        }
        let mut g = self.file.lock().unwrap();
        if g.is_none() {
            // merged photo: the reference frame (camera data, lens profile)
            let p = self.merged.as_ref().map_or_else(|| self.path.clone(), |m| m.source.reference());
            *g = raw::RawFile::open(&p).ok();
        }
        Some(g)
    }

    fn detail(&self, base: &Stage, key: DetailKey, full: bool) -> Stage {
        let log = std::env::var_os("GRAINEO_LOG").is_some();
        let mut t = sysdirs::clock::Instant::now();
        let mut lap_time = |name: &str| {
            if log {
                eprintln!("rawdev detail {}×{} {name}: {:.0?}", base.w, base.h, t.elapsed());
            }
            t = sysdirs::clock::Instant::now();
        };
        let (w, h) = (base.w, base.h);
        // full resolution: all three steps on the GPU (CPU remains reference and fallback)
        if full {
            let sch = raw::sharpness::Sharpness::default();
            let corr_opt = if key.lens.is_some() { self.correction(key).0 } else { None };
            let fits = corr_opt.as_ref().is_none_or(|k| (k.width, k.height) == (w, h));
            let grid = corr_opt.as_ref().filter(|_| fits).map(|k| k.grid(lens_grid_step()));
            let job = crate::gpu::Job {
                noise: self.noise_profile(base, key).and_then(|p| raw::noise::parameter(&p, &key.noise(), w, h, self.keep_luminance(key))),
                sharpen: (!self.finished && key.sharpen).then(|| (sch.strength, raw::sharpness::kernel(sch.sigma), sch.iterations, sch.threshold, self.sharpen_clip())),
                lens: grid.as_ref(),
            };
            // the stage stays on the card as well when the output runs there (crops and whole renderings of this
            // state); otherwise only its values come back
            let keep = self.keeps_full_on_card();
            let computed = (fits && crate::gpu::whole_fits(w * h)).then(|| if keep { crate::gpu::detail_resident(&base.px, w, h, &job).map(|(px, r)| (px, Some(r))) } else { crate::gpu::detail(&base.px, w, h, &job).map(|px| (px, None)) }).flatten();
            if let Some((px, resident)) = computed {
                lap_time("GPU: Rauschminderung, Grundschärfe, Objektiv");
                if let Some(r) = resident {
                    self.keep_full_resident(key, r, true);
                }
                return Stage::new(px, w, h, None);
            }
        }
        // the whole stage does not fit the card: noise reduction and base sharpening in bands on the card, the lens
        // correction on the processor below
        let profile = self.noise_profile(base, key);
        let sharpen = full && !self.finished && key.sharpen;
        let on_card = if full { self.detail_bands_on_card(base, key, profile.as_ref(), sharpen) } else { None };
        if on_card.is_some() {
            lap_time("GPU in Bändern: Rauschminderung, Grundschärfe");
        }
        let card = on_card.is_some();
        // very large images: the noise reduction in bands (same pixels, its temporary planes for one band only)
        let banded = !card && w * h >= crate::strip_export::FROM_PIXELS && key.noise().active() && profile.is_some();
        let mut px = match on_card {
            Some(px) => px,
            None if banded => vec![[0.0; 3]; w * h],
            None => base.px.clone(),
        };
        lap_time("kopieren");
        let work = (!card && (profile.is_some() || sharpen)) || key.lens.is_some();
        let _step = work.then(|| {
            use compute_path::Cause::Planned;
            let cause = if !full { Some(Planned("fitted view")) } else if card { Some(Planned("lens correction of a picture too large for the card")) } else { None };
            compute_path::on_processor(pools::Stage::RawDetail, cause)
        });
        if let Some(p) = profile.as_ref().filter(|_| !card) {
            let _t = crate::timings::Stage::new(if full { "CPU Rauschminderung" } else { "CPU Rauschminderung (Vorschau)" });
            if banded {
                noise::apply_banded(&base.px, &mut px, w, h, p, &key.noise(), self.keep_luminance(key), NOISE_BAND_PIXELS / w);
            } else {
                noise::apply(&mut px, w, h, p, &key.noise(), self.keep_luminance(key));
            }
            lap_time("Rauschminderung");
        }
        if sharpen && !card {
            let _t = crate::timings::Stage::new("CPU Schärfe");
            raw::sharpness::apply(&mut px, w, h, &raw::sharpness::Sharpness::default(), self.sharpen_clip());
            lap_time("Grundschärfe");
        }
        if key.lens.is_some() {
            if let (Some(k), _) = self.correction(key) {
                let _t = crate::timings::Stage::new(if full { "CPU Objektiv" } else { "CPU Objektiv (Vorschau)" });
                k.apply_scaled(&mut px, w, h);
                lap_time("Objektiv");
            }
        }
        Stage::new(px, w, h, None)
    }

    /// Noise reduction and base sharpening of a full-resolution `base` on the card in bands of rows
    /// ([`crate::gpu::detail_in_bands`]), for a stage that does not fit the card as a whole; `None` when there is
    /// nothing to do there, no card, or a band failed (the processor computes the whole stage).
    fn detail_bands_on_card(&self, base: &Stage, key: DetailKey, profile: Option<&noise::Profile>, sharpen: bool) -> Option<Vec<[f32; 3]>> {
        let (w, h) = (base.w, base.h);
        let noise = profile.and_then(|p| raw::noise::parameter(p, &key.noise(), w, h, self.keep_luminance(key)));
        if (noise.is_none() && !sharpen) || crate::gpu::whole_fits(w * h) {
            return None;
        }
        let sch = raw::sharpness::Sharpness::default();
        let job = crate::gpu::Job { noise, sharpen: sharpen.then(|| (sch.strength, raw::sharpness::kernel(sch.sigma), sch.iterations, sch.threshold, self.sharpen_clip())), lens: None };
        let m = raw::bands::Margins::SAFE;
        let margin = if job.noise.is_some() { m.noise } else { 0 } + if sharpen { m.sharpen } else { 0 };
        crate::gpu::detail_in_bands(&base.px, w, h, &job, margin)
    }

    /// Preview after noise reduction/lens correction (cached per slider state).
    /// Dehaze analysis for a rectangle of a stage of size `w × h`: always from the preview stage (one analysis for
    /// preview, crops, export and the GPU), resampled to the rectangle.
    pub fn haze_for(&self, s: &Settings, w: usize, h: usize, region: [usize; 4]) -> Option<develop::dehaze::HazeField> {
        (s.dehaze != 0.0).then(|| self.preview_stage(s).haze().resample(w, h, region))
    }

    /// The fog ([`develop::fog`]) for a rectangle of a stage of size `w × h`: the field always from the preview stage
    /// (one analysis for preview, crops and export), the numbers of the sliders for the rectangle's place in the
    /// photo. `None` when the fog is off or its depth map is not there yet (the photo shows no fog meanwhile).
    pub fn fog_for(&self, s: &Settings, w: usize, h: usize, region: [usize; 4]) -> Option<crate::render::FogRun> {
        if !develop::atmosphere::active(s) {
            return None;
        }
        let a = &s.atmosphere;
        let depth = if a.depth { Some(masks::raster::resolve_depth(&a.depth_map)?) } else { None };
        let key = develop::atmosphere::field_key(s);
        let sky = develop::atmosphere::sky_mask(s);
        let lum = self.lum();
        let field = self.preview_stage(s).fog_field(&key, lum, depth.as_deref(), sky.as_ref());
        let place = develop::fog::Place { full: [w as f32, h as f32], offset: [region[0] as f32, region[1] as f32] };
        let space = crate::render::Params::new(self, s).fog_space(lum)?;
        let px = develop::fog::FogPx::new(a, &field, &space, place);
        Some(crate::render::FogRun { field, px, lum })
    }

    /// Fill Light for a rectangle of a stage of size `w × h`: always from the preview stage (one analysis for preview,
    /// crops, export and the GPU, [`crate::fill_light`]). `None` when the slider is at 0.
    pub fn fill_for(&self, s: &Settings, w: usize, h: usize, region: [usize; 4]) -> Option<crate::fill_light::FillField> {
        if s.fill_light == 0.0 {
            return None;
        }
        let grid = self.preview_stage(s).fill_grid(self.lum(), self.fill_scale(s));
        Some(crate::fill_light::FillField::new(grid, s.fill_light, [w, h], region))
    }

    /// Fill Light of `px` (`w × h`) as a whole image of its own (where no preview stage stands behind it).
    pub(crate) fn fill_of(&self, px: &[[f32; 3]], w: usize, h: usize, s: &Settings) -> crate::fill_light::FillField {
        let grid = std::sync::Arc::new(crate::fill_light::Grid::of(px, w, h, self.lum(), self.fill_scale(s)));
        crate::fill_light::FillField::new(grid, s.fill_light, [w, h], [0, 0, w, h])
    }

    /// Camera RGB → counts of the Fill Light map: middle gray of the standard development at the map's middle level.
    fn fill_scale(&self, s: &Settings) -> f32 {
        crate::fill_light::scale_for(self.base_ev_for(s))
    }

    /// The fog for the GPU output stage of a whole stage of `w × h` pixels ([`develop::fog::pack`]).
    fn gpu_fog(&self, s: &Settings, w: usize, h: usize) -> Option<Vec<f32>> {
        self.fog_for(s, w, h, [0, 0, w, h]).map(|f| develop::fog::pack(&f.field, &f.px))
    }

    /// Fill Light for the GPU output stage of a whole stage of `w × h` pixels ([`crate::fill_light::FillField::pack`]).
    fn gpu_fill(&self, s: &Settings, w: usize, h: usize) -> Option<Vec<f32>> {
        self.fill_for(s, w, h, [0, 0, w, h]).map(|f| f.pack())
    }

    /// Tone equalizer mask for a rectangle of a stage of size `w × h`: always from the preview stage (one analysis for
    /// preview, crops and export), resampled to the rectangle.
    pub fn toneq_for(&self, s: &Settings, w: usize, h: usize, region: [usize; 4]) -> Option<crate::render::ToneMasks> {
        if !crate::render::toneq_needed(s) {
            return None;
        }
        let st = self.preview_stage(s);
        let mask = |t: &develop::tone_eq::ToneEq| develop::tone_eq::Mask::resample(st.toneq(t), w, h, region);
        Some(crate::render::ToneMasks {
            eq: develop::tone_eq::needed(s).then(|| mask(&s.tone_eq)),
            sh: crate::render::sh_needed(s).then(|| mask(&crate::render::sh_mask_settings())),
        })
    }

    /// Dehaze parameters for the GPU output stage (same analysis as [`Self::haze_for`]).
    /// Tone equalizer of process 3 (with its Shadows/Highlights, [`crate::render::sh_curve`]) for the GPU output stage
    /// of a whole stage of size `w × h`, packed ([`develop::tone_eq::Apply::pack`]); `None` when it changes nothing
    /// (processes 1 and 2 never get here: [`crate::render::Params::gpu_data`] leaves their tone equalizer to the CPU).
    fn gpu_toneq(&self, s: &Settings, w: usize, h: usize) -> Option<Vec<f32>> {
        if !develop::process::narrow_tone_zones(s) || s.tone_eq_mask {
            return None;
        }
        let tm = self.toneq_for(s, w, h, [0, 0, w, h])?;
        let ev = self.base_ev_for(s) + s.exposure as f32;
        let packs: Vec<Vec<f32>> = [tm.eq.as_ref().map(|m| develop::tone_eq::Apply::new(&s.tone_eq, m, ev, false)), crate::render::sh_apply(s, &tm, ev)]
        .into_iter()
        .flatten()
        .filter(|t| t.active())
        .map(|t| t.pack())
        .collect();
        // layout of gpu_out.wgsl teq_gain: [offset of the second pack (0 = none), first pack, second pack]
        let first = packs.first()?;
        let mut v = vec![if packs.len() > 1 { (1 + first.len()) as f32 } else { 0.0 }];
        for p in &packs {
            v.extend_from_slice(p);
        }
        Some(v)
    }

    fn gpu_haze(&self, s: &Settings) -> Option<develop::dehaze::Dehaze> {
        if s.dehaze == 0.0 {
            return None;
        }
        self.preview_stage(s).haze().at(s.dehaze, s.sky_protect, [1.0; 3])
    }

    pub fn preview_stage(&self, s: &Settings) -> Arc<Stage> {
        let mut key = self.preview_key(s);
        let denoised = (key.ai > 0).then(|| crate::ai_denoise::preview(self, key.ai)).flatten();
        if denoised.is_none() {
            // (given back since the key was made)
            key.ai = 0;
        }
        {
            let mut c = self.preview_detail.lock().unwrap();
            if let Some(i) = c.iter().position(|(k, _)| *k == key) {
                let e = c.remove(i);
                let st = e.1.clone();
                c.insert(0, e);
                return st;
            }
        }
        let base = match &self.apple {
            Some(a) => a.preview_for(s).unwrap_or_else(|e| {
                eprintln!("apple raw preview {}: {e}", self.path.display());
                self.preview.clone()
            }),
            None if denoised.is_some() => denoised.unwrap_or_else(|| self.preview.clone()),
            None if key.hl => self.seg_preview().unwrap_or_else(|e| {
                eprintln!("highlights (large areas) {}: {e}", self.path.display());
                self.preview.clone()
            }),
            None => self.preview.clone(),
        };
        let st = Arc::new(self.detail(&base, key, false));
        let mut c = self.preview_detail.lock().unwrap();
        c.retain(|(k, _)| *k != key);
        c.insert(0, (key, st.clone()));
        c.truncate(PREVIEW_STAGES);
        st
    }

    /// Key of the preview's detail stage: as [`Self::detail_key`]; the neural denoising needs only its preview here.
    fn preview_key(&self, s: &Settings) -> DetailKey {
        let mut key = self.detail_key_asked(s);
        if key.ai > 0 && !self.ai.preview_here(key.ai) {
            key.ai = 0;
        }
        key
    }

    /// Does the preview detail stage already have this state?
    pub fn preview_ready(&self, s: &Settings) -> bool {
        let key = self.preview_key(s);
        self.preview_detail.lock().unwrap().iter().any(|(k, _)| *k == key)
    }

    /// The noise profile a detail stage of `st` uses for the noise reduction of `key`: the stage's own, or – for a
    /// finished image – the one of the image's noise model at the stage's scale, estimated the first time a noise
    /// reduction is set (opening estimates nothing). `None` without a noise reduction.
    pub(crate) fn noise_profile(&self, st: &Stage, key: DetailKey) -> Option<noise::Profile> {
        if !key.noise().active() {
            return None;
        }
        self.stage_profile(st)
    }

    /// The noise profile of a stage (see [`Self::noise_profile`]); estimates a finished image's model if needed.
    pub fn stage_profile(&self, st: &Stage) -> Option<noise::Profile> {
        if st.profile.is_some() || !self.finished || self.merged.is_some() {
            return st.profile.clone();
        }
        // the full resolution measures its own pixels (as before: the same profile however the photo was opened, crops
        // at 100 % stay bit-identical); the view stages share one estimate
        let full = st.w == self.full_size[0] && st.h == self.full_size[1];
        let model = if full {
            (*self.finished_noise[0].get_or_init(|| image_noise_model(&st.px, st.w, st.h)))?
        } else {
            (*self.finished_noise[1].get_or_init(|| self.estimate_finished_noise()))?
        };
        Some(image_profile(model, st.w as f32 / self.full_size[0].max(1) as f32))
    }

    /// The noise profile of a stage only where it is known without estimating (the detail graph's layers).
    pub fn known_profile(&self, st: &Stage) -> Option<noise::Profile> {
        if st.profile.is_some() || !self.finished || self.finished_noise[1].get().is_some() {
            return self.stage_profile(st);
        }
        None
    }

    /// Can the noise reduction work on this photo (a profile, or a finished image whose model follows on demand)?
    pub fn noise_possible(&self) -> bool {
        self.preview.profile.is_some() || (self.finished && self.merged.is_none())
    }

    /// The noise model of a finished image: from the full resolution where it is held (as before), else from the
    /// preview with its averaging undone (averaging n pixels divides the variance by n).
    fn estimate_finished_noise(&self) -> Option<noise::NoiseModel> {
        if let Some(f) = self.full.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return image_noise_model(&f.px, f.w, f.h);
        }
        let p = &self.preview;
        let k = self.full_size[0] as f32 / p.w.max(1) as f32;
        image_noise_model(&p.px, p.w, p.h).map(|m| noise::NoiseModel { b: m.b.map(|b| b * k * k), ..m })
    }

    /// Full resolution after demosaicing (cached).
    pub fn full_base(&self) -> Result<Arc<Stage>, String> {
        if self.apple.is_some() {
            return self.full_base_for(&Settings::default());
        }
        if let Some(v) = self.full.lock().unwrap().as_ref() {
            return Ok(v.clone());
        }
        let _busy = self.full_busy.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = self.full.lock().unwrap().as_ref() {
            return Ok(v.clone());
        }
        // (a merge not computed yet shows its reference: the full resolution is the reference's as well)
        if let Some(m) = self.merged.as_ref().filter(|m| !m.pending) {
            let key = &m.source.key;
            let asked = m.asked.load(std::sync::atomic::Ordering::Relaxed);
            if !crate::merged::cached(key) {
                crate::merged::compute_output(&m.source, asked)?;
            }
            let r = match crate::merged::read_full(key) {
                Some(r) => r,
                // the file is there and does not read (damaged): computed again, once
                None => {
                    crate::merged::forget_full(key);
                    crate::merged::compute_output(&m.source, asked)?;
                    crate::merged::read_full(key).ok_or(MERGE_NOT_READY)?
                }
            };
            let profile = crate::merged::profile(&m.meta, &self.info, r.noise, r.w, r.w);
            let st = Arc::new(Stage::new(r.px, r.w, r.h, Some(profile)));
            *self.full.lock().unwrap() = Some(st.clone());
            return Ok(st);
        }
        if self.finished {
            // from the file read on opening where there is one (the same decoder, the same values), else from disk
            let (w, h, px) = match self.encoded.as_deref().and_then(|b| crate::host::get().image_linear_full_from(b)) {
                Some(d) => d,
                None => crate::host::get().image_linear_full(&self.path).map(|(w, h, px, _)| (w, h, px)).ok_or("Bild nicht lesbar")?,
            };
            let st = Arc::new(Stage::new(px, w, h, None));
            *self.full.lock().unwrap() = Some(st.clone());
            return Ok(st);
        }
        let g = self.file_or_reopen().ok_or("Datei")?;
        let f = g.as_ref().ok_or("Datei nicht lesbar")?;
        // demosaic on the GPU where available (X-Trans: Markesteijn); CPU remains reference and fallback.
        // Bayer RCD stays on the CPU here: this base has to come back to the processor, and the round trip (mosaic
        // up, three floats per pixel back) costs more than the GPU saves – measured with the first 100 % crop
        // (December 2026): X100 12 MP 115 → 88 ms, GFX 50S II 51 MP 465–771 → 318–346 ms. The GPU RCD runs where
        // its result stays on the card (the mosaic path of `full_developed`).
        let gpu_demosaic = pools::exec::stage(pools::Stage::RawDemosaic) && crate::gpu::gpu().is_some();
        let on_card = std::sync::atomic::AtomicBool::new(false);
        let hook = |m: &[f32], w: usize, h: usize, pat: [[u8; 6]; 6], d: Demosaic| -> Option<Vec<[f32; 3]>> {
            match d {
                Demosaic::Markesteijn3 if gpu_demosaic => crate::gpu::xtrans::markesteijn(m, w, h, pat).inspect(|_| on_card.store(true, std::sync::atomic::Ordering::Relaxed)),
                _ => None,
            }
        };
        let b = f.base_with(Demosaic::Auto, true, true, Size::Full, Some(&hook)).map_err(|e| e.to_string())?;
        // the mosaic stages kept since opening are needed again only by the mosaic path (every full rendering)
        if !matches!(self.info.sensor, raw::Sensor::XTrans | raw::Sensor::Bayer) {
            f.forget_prepared();
        }
        drop(g);
        for (n, t) in &b.timings {
            crate::timings::lap(&format!("CPU {n}"), *t);
        }
        self.note_demosaic(&b.timings, on_card.into_inner());
        let st = Arc::new(Stage::new(b.px, b.width, b.height, b.profile));
        *self.full.lock().unwrap() = Some(st.clone());
        Ok(st)
    }

    /// Full resolution of the raw stage for these settings: graineo's (independent of the settings) or the Apple
    /// engine's (rendered once per white balance).
    pub fn full_base_for(&self, s: &Settings) -> Result<Arc<Stage>, String> {
        match &self.apple {
            Some(a) => a.full_for(s),
            None => self.own_full_base(self.detail_key(s)),
        }
    }

    /// The base of the detail stage `key`. One key for the base and the stage computed from it: the denoised image can
    /// arrive between two looks at [`Self::detail_key`].
    fn full_base_of(&self, s: &Settings, key: DetailKey) -> Result<Arc<Stage>, String> {
        match &self.apple {
            Some(a) => a.full_for(s),
            None => self.own_full_base(key),
        }
    }

    fn own_full_base(&self, key: DetailKey) -> Result<Arc<Stage>, String> {
        match key.ai {
            0 if key.hl => self.seg_full(),
            0 => self.full_base(),
            // neural denoising: computed once at full resolution, mixed with the original
            p => crate::ai_denoise::base(self, p),
        }
    }

    /// Preview base with the highlight reconstruction for large blown areas (binned like [`RawDoc::preview`], computed
    /// once from the same mosaic stage as the full resolution, so preview and export agree).
    fn seg_preview(&self) -> Result<Arc<Stage>, String> {
        if let Some(st) = self.seg.preview.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            return Ok(st.clone());
        }
        let g = self.file_or_reopen().ok_or("Datei")?;
        let f = g.as_ref().ok_or("Datei nicht lesbar")?;
        f.set_highlight_mode(raw::highlights::Mode::Segments);
        let b = f.basis(Demosaic::Auto, true, true, Size::Preview(PREVIEW_EDGE));
        f.set_highlight_mode(raw::highlights::Mode::Opposed);
        let b = b.map_err(|e| e.to_string())?;
        drop(g);
        let st = Arc::new(Stage::new(b.px, b.width, b.height, b.profile));
        *self.seg.preview.lock().unwrap_or_else(|e| e.into_inner()) = Some(st.clone());
        Ok(st)
    }

    /// The demosaic of a full-resolution base in the list of computing steps, from the `timings` of the base: X-Trans only
    /// when the card did not take it (the card counts its own), Bayer always (see [`Self::full_base`]).
    fn note_demosaic(&self, timings: &[(&'static str, std::time::Duration)], on_card: bool) {
        let stage = pools::Stage::RawDemosaic;
        let cause = match self.info.sensor {
            raw::Sensor::Bayer => compute_path::Cause::Planned("Bayer: the way back costs more than the card saves"),
            raw::Sensor::XTrans if on_card => return,
            raw::Sensor::XTrans => compute_path::cause(stage),
            _ => return,
        };
        if let Some((_, t)) = timings.iter().find(|(n, _)| n.contains("emosa")) {
            compute_path::ran(stage, Some(cause), *t);
        }
    }

    /// Full-resolution base with the highlight reconstruction for large blown areas (cached like [`RawDoc::full_base`]).
    fn seg_full(&self) -> Result<Arc<Stage>, String> {
        if let Some(st) = self.seg.full.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            return Ok(st.clone());
        }
        let g = self.file_or_reopen().ok_or("Datei")?;
        let f = g.as_ref().ok_or("Datei nicht lesbar")?;
        let gpu_demosaic = pools::exec::stage(pools::Stage::RawDemosaic) && crate::gpu::gpu().is_some();
        let on_card = std::sync::atomic::AtomicBool::new(false);
        let hook = |m: &[f32], w: usize, h: usize, pat: [[u8; 6]; 6], d: Demosaic| -> Option<Vec<[f32; 3]>> {
            if gpu_demosaic && d == Demosaic::Markesteijn3 {
                crate::gpu::xtrans::markesteijn(m, w, h, pat).inspect(|_| on_card.store(true, std::sync::atomic::Ordering::Relaxed))
            } else {
                None
            }
        };
        f.set_highlight_mode(raw::highlights::Mode::Segments);
        let b = f.base_with(Demosaic::Auto, true, true, Size::Full, Some(&hook));
        f.set_highlight_mode(raw::highlights::Mode::Opposed);
        let b = b.map_err(|e| e.to_string())?;
        f.forget_prepared();
        drop(g);
        for (n, t) in &b.timings {
            crate::timings::lap(&format!("CPU {n}"), *t);
        }
        let st = Arc::new(Stage::new(b.px, b.width, b.height, b.profile));
        *self.seg.full.lock().unwrap_or_else(|e| e.into_inner()) = Some(st.clone());
        Ok(st)
    }

    /// Full resolution after noise reduction, sharpening, lens correction (cached per slider state).
    pub fn full_stage(&self, s: &Settings) -> Result<Arc<Stage>, String> {
        let key = self.detail_key(s);
        if let Some((k, st)) = self.full_detail.lock().unwrap().as_ref() {
            if *k == key {
                return Ok(st.clone());
            }
        }
        let b = self.full_base_of(s, key)?;
        let _busy = self.full_busy.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, st)) = self.full_detail.lock().unwrap().as_ref() {
            if *k == key {
                return Ok(st.clone());
            }
        }
        // a finished image without noise reduction and lens correction: the detail stage is the base itself (no
        // second full-resolution copy, 12 bytes per pixel)
        let st = if self.finished && !key.noise().active() && key.lens.is_none() { b } else { Arc::new(self.detail(&b, key, true)) };
        // a very large finished image keeps only one full-resolution stage: its original pixels are read from the file
        // again should another detail state need them ([`Self::full_base`]), instead of holding 12 bytes per pixel more
        if self.finished && st.w * st.h >= crate::strip_export::FROM_PIXELS && self.full.lock().unwrap().as_ref().is_some_and(|f| !Arc::ptr_eq(f, &st)) {
            *self.full.lock().unwrap() = None;
        }
        *self.full_detail.lock().unwrap() = Some((key, st.clone()));
        Ok(st)
    }

    /// Recompute the detail stage at full resolution, without cache (measurements, tests).
    pub fn full_stage_fresh(&self, s: &Settings) -> Result<Stage, String> {
        let key = self.detail_key(s);
        let b = self.full_base_of(s, key)?;
        Ok(self.detail(&b, key, true))
    }

    /// Full resolution already available for this state?
    pub fn full_ready(&self, s: &Settings) -> bool {
        self.full_detail.lock().unwrap().as_ref().is_some_and(|(k, _)| *k == self.detail_key(s))
    }

    /// Camera RGB, white-balanced as shot, to linear sRGB: the plain colour of the photo, without look or settings.
    pub fn shot_to_srgb(&self) -> M3 {
        color::mul(&color::xyz_d50_to(&color::srgb_to_xyz_d65()), &self.cam_xyz_shot)
    }

    pub fn lum(&self) -> [f32; 3] {
        let ws = color::rec2020_to_xyz_d65();
        let m = color::mul(&color::xyz_d50_to(&ws), &self.cam_xyz_shot);
        // luminance of the working space as weights on the camera RGB
        let y = ws[1];
        [0, 1, 2].map(|c| y[0] * m[0][c] + y[1] * m[1][c] + y[2] * m[2][c])
    }

    /// Developed preview (with look stage), in sensor orientation. The output stage runs on the GPU (the same kernels as
    /// the export, see [`Self::render_stage_gpu`]); the CPU ([`Self::render_stage`]) computes without a GPU, with
    /// `GRAINEO_GPU_FUSION=0` and for slider states the GPU stage does not cover (finished images, black & white
    /// mixer, shadow tint).
    pub fn render_preview(&self, s: &Settings) -> Rgb16 {
        let st = self.preview_stage(s);
        if let Some(img) = self.render_stage_gpu(&st, s) {
            return img;
        }
        self.render_stage(&st, s)
    }

    /// Sharpening statistics of this photo for a rendering ([`develop::detail_stats`]): a whole image of the preview
    /// stage's size (`whole` = its size) is the canonical rendering and measures them; every other rendering first makes
    /// sure they exist (rendering the preview once if not) and reads them. `s`: the effective settings.
    pub fn detail_for(&self, s: &Settings, whole: Option<(usize, usize)>) -> Option<develop::detail_stats::DetailRef> {
        use develop::detail_stats as ds;
        // a merged photo (HDR, panorama) carries the path of its reference frame: a variant of its own
        let src = ds::source_id(&self.path, if self.merged.is_some() { 2 } else { 0 });
        if whole == Some((self.preview.w, self.preview.h)) {
            ds::begin(src, s);
            return ds::DetailRef::measure(src);
        }
        // a canonical preview of this state is running (the view's preview job): wait for its value instead of
        // rendering the preview a second time
        if ds::wait_ready(src, s, std::time::Duration::from_secs(10)) {
            return ds::DetailRef::read(src);
        }
        // a whole image smaller than the preview (thumbnails, variants, contact sheet, auto values): measures on
        // itself (`detail_stats::resolve`), never a full preview with film for a thumbnail
        if whole.is_some_and(|(w, h)| w * h < self.preview.w * self.preview.h) {
            return ds::DetailRef::read(src);
        }
        // crops and full resolution (zoom, export): the canonical value, rendered once if nothing else provides it
        drop(self.render_preview(s));
        ds::DetailRef::read(src)
    }

    /// Fully develop one stage (preview or full resolution).
    pub fn render_stage(&self, st: &Stage, s: &Settings) -> Rgb16 {
        let eff = self.effective_settings(s);
        let s = &*eff;
        let geo = Geo { full_w: self.full_size[0], full_h: self.full_size[1], off_x: 0, off_y: 0, scale: self.full_size[0] as f32 / st.w as f32, camera: self.orientation, detail: self.detail_for(s, Some((st.w, st.h))) };
        let mask = st.mask(self.lum());
        // The noise brake acts on fine colour noise that a downscaled preview averages out anyway: only at
        // (nearly) full resolution, so slider changes in the fitted view stay fast.
        let no_brake;
        let s = if geo.scale > 1.5 && crate::render::brake_active(s) {
            no_brake = develop::Settings { noise_brake: develop::NoiseBrake::Off, ..s.clone() };
            &no_brake
        } else {
            s
        };
        let haze = self.haze_for(s, st.w, st.h, [0, 0, st.w, st.h]);
        let fill = self.fill_for(s, st.w, st.h, [0, 0, st.w, st.h]);
        let toneq = self.toneq_for(s, st.w, st.h, [0, 0, st.w, st.h]);
        let base = crate::render::brake_active(s).then(|| st.brake_base().to_vec());
        let fog = self.fog_for(s, st.w, st.h, [0, 0, st.w, st.h]);
        crate::render::render_finished_haze(self, &st.px, st.w, st.h, mask, s, geo, haze.as_ref(), fill.as_ref(), toneq.as_ref(), fog.as_ref(), base)
    }

    /// Histogram of the tone equalizer's zone brightness over the preview (bins of `develop::tone_eq::hist_bin`), for
    /// the graph in Edit. Computed separately from the render (which may run on the GPU) with the same steps that
    /// lead to the equalizer in [`Self::render_stage`]: dehaze and noise brake, then the mask of the preview stage and
    /// the same exposure offset. `None` for another view than the developed image. With it the zone map of the preview
    /// (zone brightness on a coarse grid, for the marker of the pixel under the pointer).
    pub fn zone_histogram(&self, s: &Settings) -> Option<(Vec<u32>, Option<develop::tone_eq::ZoneMap>)> {
        if s.view != develop::View::Developed {
            return None;
        }
        let st = self.preview_stage(s);
        let eff = self.effective_settings(s);
        let s = &*eff;
        let scale = self.full_size[0] as f32 / st.w as f32;
        // the steps before the equalizer, with the equalizer itself left out (same settings otherwise)
        // (Shadows/Highlights of process 3 act through the equalizer as well: left out too)
        let mut before = develop::Settings { tone_eq: develop::tone_eq::ToneEq { amount: 0.0, zones: [0.0; develop::tone_eq::ZONES], ..s.tone_eq.clone() }, ..s.clone() };
        if develop::process::narrow_tone_zones(&before) {
            (before.shadow, before.highlight) = (0.0, 0.0);
        }
        if scale > 1.5 && crate::render::brake_active(&before) {
            before.noise_brake = develop::NoiseBrake::Off;
        }
        let mask = st.mask(self.lum());
        let haze = self.haze_for(&before, st.w, st.h, [0, 0, st.w, st.h]);
        let base = crate::render::brake_active(&before).then(|| st.brake_base().to_vec());
        let fill = self.fill_for(&before, st.w, st.h, [0, 0, st.w, st.h]);
        let fog = self.fog_for(&before, st.w, st.h, [0, 0, st.w, st.h]);
        let prepared = crate::render::prepare(self, &st.px, st.w, st.h, mask, &before, haze.as_ref(), fill.as_ref(), None, fog.as_ref(), base);
        let px: &[[f32; 3]] = prepared.as_deref().unwrap_or(&st.px);
        let m = develop::tone_eq::Mask::resample(st.toneq(&s.tone_eq), st.w, st.h, [0, 0, st.w, st.h]);
        let t = develop::tone_eq::Apply::new(&s.tone_eq, &m, self.base_ev_for(s) + s.exposure as f32, false);
        let sink = develop::tone_eq::HistSink::new();
        sink.add_image(&t, st.w, st.h, |x, y| px[y * st.w + x]);
        Some((sink.take()?, sink.take_map()))
    }

    /// Downscaled detail stage (thumbnails in the profile browser).
    pub fn small(&self, s: &Settings, edge: usize) -> Stage {
        let st = self.preview_stage(s);
        let f = (edge as f32 / st.w.max(st.h) as f32).min(1.0);
        let (w, h) = (((st.w as f32 * f).round() as usize).max(1), ((st.h as f32 * f).round() as usize).max(1));
        Stage::new(raw::development::downscale(&st.px, st.w, st.h, w, h), w, h, None)
    }

    /// Scene-linear sRGB of a stage for the film simulation (thumbnails of all films).
    pub fn film_scene(&self, st: &Stage, s: &Settings) -> (develop::Linear, Geo) {
        let p = crate::render::Params::new(self, s);
        let mask = st.mask(self.lum());
        let geo = Geo { full_w: self.full_size[0], full_h: self.full_size[1], off_x: 0, off_y: 0, scale: self.full_size[0] as f32 / st.w as f32, camera: self.orientation, detail: None };
        (crate::render::scene_linear(&p, &st.px, st.w, st.h, mask), geo)
    }

    /// Film grain on an enlarged, linear crop instead of enlarged output pixels.
    pub fn render_grain_region(&self,s:&Settings,region:[usize;4],factor:usize)->Result<Rgb16,String>{
        if factor<=1 || !s.film.is_active() || develop::local::active(s){return self.render_region(s,region)}
        let st=self.full_stage(s)?;let eff=self.effective_settings(s);let s=&*eff;
        let [x,y,w,h]=region;let x=x.min(st.w-1);let y=y.min(st.h-1);let w=w.max(1).min(st.w-x);let h=h.max(1).min(st.h-y);
        let m=develop::film::margin(&s.film,st.w,st.h);let ex=x.saturating_sub(m);let ey=y.saturating_sub(m);let ew=(x+w+m).min(st.w)-ex;let eh=(y+h+m).min(st.h)-ey;
        let map=st.mask(self.lum());let mut px=Vec::with_capacity(ew*eh*3);let mut mk=Vec::with_capacity(ew*eh*3);
        for yy in ey..ey+eh {for xx in ex..ex+ew{px.extend_from_slice(&st.px[yy*st.w+xx]);mk.extend_from_slice(&[map[yy*st.w+xx];3]);}}
        let make=|data|develop::Linear{ mono: false, haze: None, toneq: None, fog: None, highlights: None,width:ew,height:eh,data,detail:None};
        let up=develop::grain_detail::upscale(&make(px),factor)?;let mask=develop::grain_detail::upscale(&make(mk),factor)?;
        let px:Vec<[f32;3]>=up.data.chunks_exact(3).map(|p|[p[0],p[1],p[2]]).collect();let mk:Vec<f32>=mask.data.chunks_exact(3).map(|p|p[0]).collect();
        let geo=Geo{detail:self.detail_for(s,None),..develop::grain_detail::geometry([st.w,st.h],[ex,ey],self.orientation,factor)};
        let img=crate::render::render_finished(self,&px,up.width,up.height,&mk,s,geo);
        Ok(crop_rgb(&img,(x-ex)*factor,(y-ey)*factor,w*factor,h*factor))
    }

    /// Crop at full resolution (x, y, w, h in image pixels).
    /// Parts of the detail stage held at most ([`Self::render_region_in`]).
    pub const PARTS: usize = 4;

    /// Can a part of the detail stage of these settings be computed on its own, equal to the same part of the whole
    /// stage, and the crop's output stage come from it? graineo's own development of a Bayer or X-Trans RAW or of a
    /// finished image (not the Apple engine, a merged photo, neural denoising or the highlight reconstruction for large
    /// areas), and settings whose output reads nothing of the whole stage: no Shadows/Highlights (their brightness map
    /// is made of the whole stage), no noise brake, no film, no local adjustments.
    pub fn part_possible(&self, s: &Settings) -> bool {
        crate::facts::part_possible(&crate::facts::PartFacts::of(self), s)
    }

    /// Does the graphics card compute the detail stage (then the whole stage is about as fast as a part on the
    /// processor; the view's planner asks for the whole stage)? Not when the whole stage does not fit the card's budget
    /// (`pools::gpu_ledger`, e.g. 50 MP on a 2-GB card, or after an out-of-memory error lowered it): the card would
    /// refuse it, and the zoomed view then computes only its part ([`Self::part_stage`]) instead of the whole stage on
    /// the processor.
    pub fn detail_on_card(&self) -> bool {
        let need = (self.full_size[0] * self.full_size[1]) as u64 * pools::GPU_BYTES_PER_PIXEL;
        !self.finished && Self::card_computes() && need <= pools::gpu_ledger::process_book().budget()
    }

    /// The part `need` (x, y, w, h) of the detail stage of these settings: a held part that contains it, else the part
    /// computed on its own on the processor ([`raw::bands`]: demosaic, noise reduction, capture sharpening and lens
    /// correction on boxes with their margins) and held. Its pixels equal the same part of [`Self::full_stage`]
    /// computed on the processor.
    fn part_stage(&self, s: &Settings, need: [usize; 4]) -> Result<(Arc<Stage>, [usize; 4]), String> {
        let key = self.detail_key(s);
        let contains = |o: [usize; 4], i: [usize; 4]| i[0] >= o[0] && i[1] >= o[1] && i[0] + i[2] <= o[0] + o[2] && i[1] + i[3] <= o[1] + o[3];
        if let Some((_, b, st)) = self.parts.lock().unwrap_or_else(|e| e.into_inner()).iter().rev().find(|(k, b, _)| *k == key && contains(*b, need)) {
            return Ok((st.clone(), *b));
        }
        let t = sysdirs::clock::Instant::now();
        let [fw, fh] = self.full_size;
        let lens = if key.lens.is_some() { self.correction(key).0.filter(|k| (k.width, k.height) == (fw, fh)) } else { None };
        let keep = self.keep_luminance(key);
        let px = if self.finished {
            let base = self.full_base()?;
            let profile = self.noise_profile(&base, key);
            let d = raw::bands::Detail { noise: profile.as_ref().map(|p| (p, key.noise(), keep)), sharpen: None, lens: lens.as_deref() };
            raw::bands::detail_part(&base.px, base.w, base.h, &d, need, raw::bands::Margins::SAFE)
        } else {
            let g = self.file_or_reopen().ok_or("Datei")?;
            let f = g.as_ref().ok_or("Datei nicht lesbar")?;
            let b = f.base_mosaic(true).map_err(|e| e.to_string())?;
            drop(g);
            let mp = b.mosaic.as_ref().ok_or("kein Mosaik")?;
            let m = raw::bands::Mosaic { norm: &mp.norm, w: mp.w, h: mp.h, pat: mp.pat, sensor: mp.sensor, demosaic: b.demosaic, crop: mp.crop };
            let sharpen = key.sharpen.then(|| (raw::sharpness::Sharpness::default(), self.sharpen_clip()));
            let d = raw::bands::Detail { noise: b.profile.as_ref().map(|p| (p, key.noise(), keep)), sharpen, lens: lens.as_deref() };
            raw::bands::stage_part(&m, &d, need, raw::bands::Margins::SAFE)
        };
        let st = Arc::new(Stage::new(px, need[2], need[3], None));
        if std::env::var_os("GRAINEO_LOG").is_some() {
            eprintln!("rawdev part {need:?} ({:.1} MP of {:.1} MP): {:.0?}", (need[2] * need[3]) as f64 / 1e6, (fw * fh) as f64 / 1e6, t.elapsed());
        }
        let mut parts = self.parts.lock().unwrap_or_else(|e| e.into_inner());
        parts.retain(|(k, b, _)| *k == key && !contains(need, *b));
        parts.push((key, need, st.clone()));
        while parts.len() > Self::PARTS {
            parts.remove(0);
        }
        Ok((st, need))
    }

    /// The parts of the detail stage held for these settings (x, y, w, h).
    pub fn parts_for(&self, s: &Settings) -> Vec<[usize; 4]> {
        let key = self.detail_key(s);
        self.parts.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(k, _, _)| *k == key).map(|(_, b, _)| *b).collect()
    }

    /// [`Self::render_region`] where the view's planner asked only for a part of the detail stage (`part`: x, y, w, h,
    /// the crop plus the reach of the output stages; `detail_plan::stage_extent`): unless the whole stage of these
    /// settings is there or a part cannot be computed, only that part is computed ([`Self::part_stage`]) and the crop's
    /// output stage runs on it. The same pixels as from the whole stage computed on the processor.
    pub fn render_region_in(&self, s: &Settings, region: [usize; 4], part: Option<[usize; 4]>) -> Result<Rgb16, String> {
        let Some(p) = part.filter(|_| !self.full_ready(s) && self.part_possible(s) && !self.detail_on_card()) else {
            return self.render_region(s, region);
        };
        let eff = self.effective_settings(s);
        let (st, b) = self.part_stage(s, union(p, Self::part_extent(&eff, self.full_size, region)))?;
        Ok(self.render_region_cpu(&st, [b[0], b[1]], s, region))
    }

    /// What a part of the detail stage must hold for a crop `region`: the crop with its margin
    /// ([`Self::region_extent`]), and the reach of the noise brake's base layer, which a part computes from its own
    /// pixels ([`Stage::brake_base`]).
    fn part_extent(s: &Settings, full: [usize; 2], region: [usize; 4]) -> [usize; 4] {
        let (_, ext) = Self::region_extent(s, full, region);
        if !crate::render::brake_active(s) {
            return ext;
        }
        let m = BRAKE_REACH;
        let (x, y) = (ext[0].saturating_sub(m), ext[1].saturating_sub(m));
        [x, y, (ext[0] + ext[2] + m).min(full[0]) - x, (ext[1] + ext[3] + m).min(full[1]) - y]
    }

    /// The pixels and the luminance map of the crop `ext` (whole-image coordinates) of a detail stage `st` whose first
    /// pixel is at `origin`. The whole stage: its own map. A part (weak computers zoomed in, [`Self::part_possible`]):
    /// the map's smooth part – a whole-image companion – from the preview stage, its pixel part from the part (a view
    /// stage: crops of the whole stage, the export and strong computers use the map of the whole stage); without
    /// shadows/highlights the map is not used and stays 0.
    pub(crate) fn region_input(&self, st: &Stage, origin: [usize; 2], s: &Settings, ext: [usize; 4]) -> (Vec<[f32; 3]>, Vec<f32>) {
        let [ex, ey, ew, eh] = ext;
        let (ox, oy) = (origin[0], origin[1]);
        let whole = origin == [0, 0] && [st.w, st.h] == self.full_size;
        let mut px = Vec::with_capacity(ew * eh);
        for yy in ey..ey + eh {
            let row = (yy - oy) * st.w + ex - ox;
            px.extend_from_slice(&st.px[row..row + ew]);
        }
        let mk = if whole {
            let m = st.mask(self.lum());
            (ey..ey + eh).flat_map(|yy| m[yy * st.w + ex..yy * st.w + ex + ew].iter().copied()).collect()
        } else if s.shadow != 0.0 || s.highlight != 0.0 {
            let preview = self.preview_stage(s);
            preview.view_grid(self.lum(), self.full_size).expand(&log_luminance(&px, self.lum()), ew, eh, [ex, ey])
        } else {
            vec![0.0; ew * eh]
        };
        (px, mk)
    }

    pub fn render_region(&self, s: &Settings, region: [usize; 4]) -> Result<Rgb16, String> {
        // local adjustments: crop plus their filter reach (`local::margin`); retouching needs the whole image
        if develop::local::active(s) && !develop::local::region_possible(s) {let full=self.render_full(s)?;return Ok(develop::local::crop(&full,region));}
        // the detail stage of this state is on the card: output, look and crop there
        if let Some(img) = self.render_region_gpu(s, region, None) {
            return Ok(img);
        }
        // first crop of this detail state: computing the stage leaves it on the card (`gpu::detail_resident`), so
        // the crop's output runs there as for every later crop
        let st = self.full_stage(s)?;
        if let Some(img) = self.render_region_gpu(s, region, Some(&st)) {
            return Ok(img);
        }
        Ok(self.render_region_cpu(&st, [0, 0], s, region))
    }

    /// The output stage of the crop `region` on the processor from a detail stage `st` whose first pixel is at `origin`
    /// of the whole stage (the whole stage: `[0, 0]`; a part: its whole-image companions from the preview,
    /// [`Self::region_input`]).
    fn render_region_cpu(&self, st: &Stage, origin: [usize; 2], s: &Settings, region: [usize; 4]) -> Rgb16 {
        let eff = self.effective_settings(s);
        let s = &*eff;
        let whole = origin == [0, 0] && [st.w, st.h] == self.full_size;
        let full = if whole { [st.w, st.h] } else { self.full_size };
        let ([x, y, w, h], [ex, ey, ew, eh]) = Self::region_extent(s, full, region);
        let (ox, oy) = (origin[0], origin[1]);
        let (px, mk) = self.region_input(st, origin, s, [ex, ey, ew, eh]);
        let geo = Geo { full_w: full[0], full_h: full[1], off_x: ex, off_y: ey, scale: 1.0, camera: self.orientation, detail: self.detail_for(s, None) };
        let haze = self.haze_for(s, full[0], full[1], [ex, ey, ew, eh]);
        let fill = self.fill_for(s, full[0], full[1], [ex, ey, ew, eh]);
        let toneq = self.toneq_for(s, full[0], full[1], [ex, ey, ew, eh]);
        let base = crate::render::brake_active(s).then(|| st.brake_base_crop(ex - ox, ey - oy, ew, eh));
        let fog = self.fog_for(s, full[0], full[1], [ex, ey, ew, eh]);
        let img = crate::render::render_finished_haze(self, &px, ew, eh, &mk, s, geo, haze.as_ref(), fill.as_ref(), toneq.as_ref(), fog.as_ref(), base);
        if (ex, ey, ew, eh) == (x, y, w, h) { img } else { crop_rgb(&img, x - ex, y - ey, w, h) }
    }

    /// The part of the detail stage the wide-gamut crop renderer reads (`crate::color::render_region_encoded`): as
    /// [`Self::render_region_in`], `None` where the whole stage is used.
    pub(crate) fn region_part(&self, s: &Settings, region: [usize; 4], part: Option<[usize; 4]>) -> Result<Option<(Arc<Stage>, [usize; 2])>, String> {
        let Some(p) = part.filter(|_| !self.full_ready(s) && self.part_possible(s) && !self.detail_on_card()) else { return Ok(None) };
        let eff = self.effective_settings(s);
        let (st, b) = self.part_stage(s, union(p, Self::part_extent(&eff, self.full_size, region)))?;
        Ok(Some((st, [b[0], b[1]])))
    }

    /// The crop `region` (x, y, w, h) of a stage of `full` pixels clamped to the stage, and the rectangle with the margin
    /// ([`Self::region_margin`]) that is computed around it and cut off afterwards. `s`: the effective settings.
    pub(crate) fn region_extent(s: &Settings, full: [usize; 2], region: [usize; 4]) -> ([usize; 4], [usize; 4]) {
        let [x, y, w, h] = region;
        let (x, y) = (x.min(full[0] - 1), y.min(full[1] - 1));
        let (w, h) = (w.min(full[0] - x).max(1), h.min(full[1] - y).max(1));
        let m = Self::region_margin(s, full);
        let (ex, ey) = (x.saturating_sub(m), y.saturating_sub(m));
        ([x, y, w, h], [ex, ey, (x + w + m).min(full[0]) - ex, (y + h + m).min(full[1]) - ey])
    }

    /// [`Self::render_region`] on the GPU from the detail stage kept there ([`Self::region_developed`]) or else, given
    /// the whole stage `st` on the processor, from the crop of it ([`Self::region_developed_window`]): output stage of
    /// the crop with its margin, look chain on the card (or the steps that need the processor after reading it back, as
    /// [`Self::finish_fused`]), margin cut off. `None`: not on the card – the processor computes.
    fn render_region_gpu(&self, s: &Settings, region: [usize; 4], st: Option<&Stage>) -> Option<Rgb16> {
        let eff = self.effective_settings(s);
        let se = &*eff;
        if se.film.is_active() {
            return self.film_region_gpu(s, se, region, st);
        }
        let (kind, keep) = (crate::gpu::OutKind::Encoded, self.look_on_card(se));
        let crop = self.region_developed(s, se, region, kind, keep).or_else(|| self.region_developed_window(st?, se, region, kind, keep))?;
        let [ex, ey, ew, eh] = crop.ext;
        let [x, y, w, h] = crop.inner;
        let (img, _) = self.finish_fused(se, crop.developed, ew, eh, crop.geo, None)?;
        Some(if (ex, ey, ew, eh) == (x, y, w, h) { img } else { crop_rgb(&img, x - ex, y - ey, w, h) })
    }

    /// [`Self::render_region_gpu`] with a film: scene of the crop, film and look on the card.
    fn film_region_gpu(&self, s: &Settings, se: &Settings, region: [usize; 4], st: Option<&Stage>) -> Option<Rgb16> {
        if std::env::var("GRAINEO_RAW_REGION_CARD").as_deref() == Ok("0") {
            return None;
        }
        let resident = self.full_resident(self.detail_key(s));
        let full = match (&resident, st) {
            (Some(r), _) => [r.w, r.h],
            (None, Some(st)) if [st.w, st.h] == self.full_size => self.full_size,
            _ => return None,
        };
        // the same rectangle for the scene and the output without film (whose own margin would be smaller)
        let ([x, y, w, h], ext) = Self::region_extent(se, full, region);
        if !self.film_on_card(se, ext[2] * ext[3], true) {
            return None;
        }
        let output = |s: &Settings, kind| {
            let od = self.region_out_data(s, full, kind, true)?;
            match (&resident, st) {
                (Some(r), _) => crate::gpu::output_resident_region(r, Some(ext), &od),
                (None, Some(st)) => st.output_on_card(ext, &od, true),
                _ => None,
            }
        };
        let crate::gpu::Developed::Card(scene) = output(se, crate::gpu::OutKind::Scene)? else { return None };
        let base = || output(&without_film(se), crate::gpu::OutKind::Encoded);
        let (img, _) = self.film_and_look_on_card(se, scene, self.region_geo(se, full, ext), None, base)?;
        Some(if ext == [x, y, w, h] { img } else { crop_rgb(&img, x - ext[0], y - ext[1], w, h) })
    }

    /// Margin in pixels [`Self::render_region`] computes around a crop of an image of `full` pixels (`s`: the effective
    /// settings): film (halation) and the legacy texture, plus the reach of every look stage with a neighbourhood.
    pub fn region_margin(s: &Settings, full: [usize; 2]) -> usize {
        let m = if s.film.is_active() { develop::film::margin(&s.film, full[0], full[1]) } else { 8 };
        m + develop::region::margin(s, full)
    }

    /// Full resolution, whole image (export).
    pub fn render_full(&self, s: &Settings) -> Result<Rgb16, String> {
        self.render_full_then(s, None).map(|(img, _)| img)
    }

    /// [`Self::render_full`] with crop, rotation and perspective applied ([`develop::geometry::apply`]), as exports and
    /// large previews need it. When the output stage leaves its image on the card, output → look → geometry run there
    /// with one read back.
    pub fn render_full_cropped(&self, s: &Settings) -> Result<Rgb16, String> {
        let frame = develop::geometry::Frame::from_settings(s, self.full_size[0], self.full_size[1], self.orientation);
        if frame.is_identity() {
            return self.render_full(s);
        }
        let crop = develop::geometry_gpu::Crop { frame };
        let (img, cropped) = self.render_full_then(s, Some(&crop))?;
        Ok(if cropped { img } else { develop::geometry::apply(img, s, self.orientation) })
    }

    /// The whole image followed by `tail` on the card when the image is there anyway; the flag says whether `tail`
    /// was applied (otherwise the caller applies it on the processor).
    fn render_full_then(&self, s: &Settings, tail: Option<&dyn pools::GpuStage>) -> Result<(Rgb16, bool), String> {
        crate::film_profiles::check(s)?;
        if let Some(done) = self.render_full_gpu(s, tail)? {
            return Ok(done);
        }
        let st = self.full_stage(s)?;
        // stage already computed (e.g. after a crop of the zoomed view): output stage on the GPU from it – the same
        // kernels as the fused path, so view and export match
        if let Some(done) = self.render_stage_gpu_then(&st, s, tail) {
            return Ok(done);
        }
        Ok((self.render_stage(&st, s), false))
    }

    /// Output stage of a computed stage (preview or full resolution) on the GPU (as [`Self::render_stage`]). `None`: no
    /// GPU or a slider state only the CPU can do.
    pub fn render_stage_gpu(&self, st: &Stage, s: &Settings) -> Option<Rgb16> {
        self.render_stage_gpu_then(st, s, None).map(|(img, _)| img)
    }

    /// [`Self::render_stage_gpu`] followed by `tail` (see [`Self::render_full_then`]).
    fn render_stage_gpu_then(&self, st: &Stage, s: &Settings, tail: Option<&dyn pools::GpuStage>) -> Option<(Rgb16, bool)> {
        let eff = self.effective_settings(s);
        let se = &*eff;
        let geo = self.full_geo(se, st.w, st.h);
        let kind = if se.film.is_active() { crate::gpu::OutKind::Scene } else { crate::gpu::OutKind::Encoded };
        let film_card = self.film_on_card(se, st.w * st.h, crate::render::full_resolution(geo));
        let mut developed = self.stage_developed(st, se, kind, film_card || self.look_on_card(se))?;
        if film_card {
            if let crate::gpu::Developed::Card(scene) = developed {
                let base = || self.stage_developed(st, &without_film(se), crate::gpu::OutKind::Encoded, true);
                if let Some(done) = self.film_and_look_on_card(se, scene, geo, tail, base) {
                    return Some(done);
                }
                // the film did not run there: the scene once more for the way over the processor
                developed = self.stage_developed(st, se, kind, false)?;
            }
        }
        let mut img = match developed {
            crate::gpu::Developed::Card(image) => {
                let t = sysdirs::clock::Instant::now();
                let done = develop::look::apply_on_card(&image, se, geo, tail);
                crate::timings::lap("Ausgabe: Look-Kette auf der Karte", t.elapsed());
                return done;
            }
            crate::gpu::Developed::Encoded(data) => Rgb16 { width: st.w, height: st.h, data },
            crate::gpu::Developed::Wide(_) => return None,
            // film: scene-linear sRGB from the GPU, then the film simulation (as render.rs `output`, blended against the
            // output without film below full intensity)
            crate::gpu::Developed::Scene(data) => {
                let base = || self.stage_developed(st, &without_film(se), crate::gpu::OutKind::Encoded, false)?.encoded();
                let mut img = self.film_from_scene(se, data, st.w, st.h, geo, base)?;
                self.false_color_after_film(&mut img, se, geo);
                img
            }
        };
        let t = sysdirs::clock::Instant::now();
        if se.raw.texture != 0.0 && !develop::process::modern(se) {
            crate::render::structure(&mut img, se.raw.texture, geo.scale);
        }
        develop::look::apply(&mut img, se, geo);
        crate::timings::lap("Ausgabe: Nachstufe (CPU)", t.elapsed());
        Some((img, false))
    }

    /// The output stage of a computed stage (preview or full resolution) on the GPU, delivering `kind` (left on the card
    /// with `keep`); `se`: the effective settings. The noise brake only near full resolution (as
    /// [`Self::render_stage`]). `None`: no GPU or a slider state only the CPU can do.
    pub(crate) fn stage_developed(&self, st: &Stage, se: &Settings, kind: crate::gpu::OutKind, keep: bool) -> Option<crate::gpu::Developed> {
        if !self.gpu_output_possible() {
            return None;
        }
        let t = sysdirs::clock::Instant::now();
        let mut od = crate::render::Params::new(self, se).gpu_data(self.lum())?;
        od.haze = self.gpu_haze(se);
        od.fill = self.gpu_fill(se, st.w, st.h);
        od.fog = self.gpu_fog(se, st.w, st.h);
        od.toneq = self.gpu_toneq(se, st.w, st.h);
        od.kind = kind;
        od.keep = keep;
        if self.full_size[0] as f32 / st.w as f32 > 1.5 {
            od.brake = None;
        }
        // image pixels only (as `render::full_resolution`): not the downscaled preview stage
        od.false_color = self.false_color_strength(se, (self.full_size[0] as f32 / st.w as f32 - 1.0).abs() <= 1e-3);
        crate::timings::lap("Ausgabe: Parameter und Tabellen (CPU)", t.elapsed());
        let t = sysdirs::clock::Instant::now();
        let developed = st.gpu_output(&od);
        crate::timings::lap("Ausgabe: GPU gesamt", t.elapsed());
        developed
    }

    /// Can the output stage leave its 16-bit image on the card for the look chain ([`crate::gpu::OutputData::keep`])?
    /// Not with the film, which has its own way ([`Self::film_on_card`]), nor with the texture of process 1 (the X-Trans
    /// false colours run inside the output job, [`crate::gpu::OutputData::false_color`]). `GRAINEO_RAW_LOOK_CARD=0`:
    /// always read back (comparisons).
    fn look_on_card(&self, se: &Settings) -> bool {
        let texture = se.raw.texture != 0.0 && !develop::process::modern(se);
        !se.film.is_active() && !texture && std::env::var("GRAINEO_RAW_LOOK_CARD").as_deref() != Ok("0")
    }

    /// Can the film run on the scene on the card, with everything between output and look ([`develop::film::on_card`])?
    /// Not with the steps only the processor has: the texture of process 1 and the X-Trans false colours after the film.
    fn film_on_card(&self, se: &Settings, pixels: usize, full_resolution: bool) -> bool {
        let texture = se.raw.texture != 0.0 && !develop::process::modern(se);
        !texture
            && self.false_color_strength(se, full_resolution).is_none()
            && self.gpu_output_possible()
            && develop::film::on_card::possible(&se.film, pixels)
            && std::env::var("GRAINEO_RAW_LOOK_CARD").as_deref() != Ok("0")
    }

    /// Film and look of the scene the output stage left on the card, there to the end with one read back; below full film
    /// intensity blended against `base` (the output without film, asked for only then, also on the card). `None`: a step
    /// did not run on the card or its work was lost – the caller computes as without it.
    fn film_and_look_on_card(&self, se: &Settings, scene: pools::GpuImage, geo: Geo, tail: Option<&dyn pools::GpuStage>, base: impl FnOnce() -> Option<crate::gpu::Developed>) -> Option<(Rgb16, bool)> {
        use develop::film::on_card;
        let errors = pools::gpu_errors();
        let t = sysdirs::clock::Instant::now();
        let film = on_card::develop(scene, &se.film, geo)?;
        let base = match se.profile_amount < 1.0 {
            true => match base()? {
                crate::gpu::Developed::Card(image) => Some(image),
                _ => return None,
            },
            false => None,
        };
        let image = on_card::finish(&film, &se.film, base.as_ref().map(|b| (b, se.profile_amount)))?;
        drop((film, base));
        let done = develop::look::apply_on_card(&image, se, geo, tail)?;
        crate::timings::lap("Ausgabe: Film und Look-Kette auf der Karte", t.elapsed());
        (pools::gpu_errors() == errors).then_some(done)
    }

    /// Strength of the X-Trans false colour suppression ([`crate::false_color`]) for an output whose pixels are image
    /// pixels (`full_resolution`: full resolution or a crop of it; the downscaled preview bins the pixels and has none),
    /// or `None`. The one place that decides it for the 16-bit and the wide output, on the card and on the processor.
    pub(crate) fn false_color_strength(&self, se: &Settings, full_resolution: bool) -> Option<f32> {
        (self.info.sensor == raw::Sensor::XTrans && se.raw.false_color > 0.0 && full_resolution).then_some(se.raw.false_color)
    }

    /// The false colours after the film simulation on the processor (the output job delivered the scene without them).
    fn false_color_after_film(&self, img: &mut Rgb16, se: &Settings, geo: Geo) {
        if let Some(strength) = self.false_color_strength(se, crate::render::full_resolution(geo)) {
            crate::false_color::suppress(img, strength);
        }
    }

    /// The steps after the fused output stage: from the card into the look chain ([`develop::look::apply_on_card`],
    /// with `tail`), or for an image that came back (film, false colours, texture) those steps and the look on the
    /// processor (flag `false`: `tail` not applied).
    fn finish_fused(&self, se: &Settings, developed: crate::gpu::Developed, w: usize, h: usize, geo: Geo, tail: Option<&dyn pools::GpuStage>) -> Option<(Rgb16, bool)> {
        let mut img = match developed {
            // only at full film intensity ([`Self::render_full_gpu`])
            crate::gpu::Developed::Card(scene) if se.film.is_active() => return self.film_and_look_on_card(se, scene, geo, tail, || None),
            crate::gpu::Developed::Card(image) => return develop::look::apply_on_card(&image, se, geo, tail),
            crate::gpu::Developed::Encoded(data) => Rgb16 { width: w, height: h, data },
            crate::gpu::Developed::Scene(data) => {
                let mut img = self.film_from_scene(se, data, w, h, geo, || None)?;
                self.false_color_after_film(&mut img, se, geo);
                img
            }
            crate::gpu::Developed::Wide(_) => return None,
        };
        if se.raw.texture != 0.0 && !develop::process::modern(se) {
            crate::render::structure(&mut img, se.raw.texture, geo.scale);
        }
        develop::look::apply(&mut img, se, geo);
        Some((img, false))
    }

    /// Film simulation on the scene-linear sRGB the GPU delivered ([`crate::gpu::OutputData::scene`]), as render.rs
    /// `output` + `render_finished_haze`: below full intensity blended against `base` (the output without film).
    /// `None`: the film failed or the base is missing – the caller computes on the CPU (which reports the error).
    fn film_from_scene(&self, se: &Settings, data: Vec<f32>, w: usize, h: usize, geo: Geo, base: impl FnOnce() -> Option<Vec<u16>>) -> Option<Rgb16> {
        let scene = develop::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w, height: h, data, detail: None };
        let mut img = develop::film::develop(&scene, &se.film, geo).ok()?;
        if se.profile_amount < 1.0 {
            let b = Rgb16 { width: w, height: h, data: base()? };
            develop::profile::blend(&mut img, &b, se.profile_amount.clamp(0.0, 1.0));
        }
        Some(img)
    }

    /// Full resolution in one go on the GPU: noise reduction, base sharpening, lens and the whole
    /// output stage (luminance map, tone, color, look) without an intermediate stage on the CPU. `None`: not possible
    /// (no GPU, finished image, film below full intensity, stage already computed) – then the CPU computes as before.
    /// Texture and the look stage (curve, HSL, color grading, effects) run on the CPU afterwards.
    fn render_full_gpu(&self, s: &Settings, tail: Option<&dyn pools::GpuStage>) -> Result<Option<(Rgb16, bool)>, String> {
        let eff = self.effective_settings(s);
        let se = &*eff;
        // film below full intensity also needs the output without film: via the computed stage (render_stage_gpu)
        if se.film.is_active() && se.profile_amount < 1.0 {
            return Ok(None);
        }
        let kind = if se.film.is_active() { crate::gpu::OutKind::Scene } else { crate::gpu::OutKind::Encoded };
        let Some((developed, w, h)) = self.full_developed(s, se, kind, self.look_on_card(se) || self.film_on_card(se, self.full_size[0] * self.full_size[1], true))? else { return Ok(None) };
        let geo = self.full_geo(se, w, h);
        Ok(self.finish_fused(se, developed, w, h, geo, tail))
    }

    /// Geometry of a whole rendering of `w` × `h` pixels.
    fn full_geo(&self, se: &Settings, w: usize, h: usize) -> Geo {
        Geo { full_w: self.full_size[0], full_h: self.full_size[1], off_x: 0, off_y: 0, scale: self.full_size[0] as f32 / w as f32, camera: self.orientation, detail: self.detail_for(se, Some((w, h))) }
    }

    /// May the output stage run on the GPU at all (not with `GRAINEO_GPU_FUSION=0` or without a GPU)? Finished images
    /// too since 1.9.2: their contrast around middle gray takes the place of the tone curve in the same kernels
    /// ([`crate::gpu::OutputData::finished`]).
    fn gpu_output_possible(&self) -> bool {
        !OUTPUT_ON_PROCESSOR.load(std::sync::atomic::Ordering::Relaxed) && pools::exec::stage(pools::Stage::RawFusion) && crate::gpu::gpu().is_some()
    }

    /// The output stage of the whole image at full resolution on the GPU, delivering `kind` (left on the card with
    /// `keep`), with its size: from the detail stage kept on the GPU when there is one for this detail state (only
    /// output sliders moved since), else in one job from the mosaic or the base (noise reduction, base sharpening,
    /// lens and the output stage without an intermediate stage on the CPU). `None`: not possible (no GPU, finished
    /// image, a slider state only the CPU can do, stage already computed on the CPU without a copy on the card) – the
    /// caller computes from the stage.
    pub(crate) fn full_developed(&self, s: &Settings, se: &Settings, kind: crate::gpu::OutKind, keep: bool) -> Result<Option<(crate::gpu::Developed, usize, usize)>, String> {
        if !self.gpu_output_possible() {
            return Ok(None);
        }
        let key = self.detail_key(s);
        let out_data = |w: usize, h: usize| {
            let mut o = crate::render::Params::new(self, se).gpu_data(self.lum())?;
            o.haze = self.gpu_haze(se);
            o.fill = self.gpu_fill(se, w, h);
            o.fog = self.gpu_fog(se, w, h);
            o.toneq = self.gpu_toneq(se, w, h);
            o.kind = kind;
            o.keep = keep;
            o.false_color = self.false_color_strength(se, true);
            Some(o)
        };
        // the detail stage of this state is still on the GPU (only output sliders moved since): output kernels only
        if let Some(r) = self.full_resident(key) {
            let Some(od) = out_data(r.w, r.h) else { return Ok(None) };
            let t = sysdirs::clock::Instant::now();
            let developed = crate::gpu::output_resident(&r, &od);
            crate::timings::lap("GPU Ausgabe auf gehaltener Detailstufe", t.elapsed());
            if let Some(d) = developed {
                return Ok(Some((d, r.w, r.h)));
            }
        }
        if self.full_ready(s) {
            return Ok(None);
        }
        // X-Trans and Bayer: mosaic directly to the GPU (demosaic, detail, output without a detour via the CPU)
        // (not for a merged photo: its pixels are not the file's mosaic)
        if matches!(self.info.sensor, raw::Sensor::XTrans | raw::Sensor::Bayer) && key.ai == 0 && !key.hl && self.merged.is_none() && pools::exec::stage(pools::Stage::RawDemosaic) {
            if let Some(done) = self.full_developed_mosaic(key, &out_data)? {
                return Ok(Some(done));
            }
        }
        let b = self.full_base_of(s, key)?;
        let (w, h) = (b.w, b.h);
        let sch = raw::sharpness::Sharpness::default();
        let corr_opt = if key.lens.is_some() { self.correction(key).0 } else { None };
        // the whole job must fit the card; else the detail stage comes in bands ([`Self::detail`]) and the output from
        // it in bands or windows
        if !corr_opt.as_ref().is_none_or(|k| (k.width, k.height) == (w, h)) || !crate::gpu::whole_fits(w * h) {
            return Ok(None);
        }
        let grid = corr_opt.as_ref().map(|k| k.grid(lens_grid_step()));
        // the same steps as [`Self::detail`]: a finished image's noise profile is estimated from its pixels, and it
        // has no capture sharpening
        let job = crate::gpu::Job {
            noise: self.noise_profile(&b, key).and_then(|p| raw::noise::parameter(&p, &key.noise(), w, h, self.keep_luminance(key))),
            sharpen: (!self.finished && key.sharpen).then(|| (sch.strength, raw::sharpness::kernel(sch.sigma), sch.iterations, sch.threshold, self.sharpen_clip())),
            lens: grid.as_ref(),
        };
        let Some(od) = out_data(w, h) else { return Ok(None) };
        let Some((developed, resident)) = crate::gpu::full(&b.px, w, h, &job, &od) else { return Ok(None) };
        self.keep_full_resident(key, resident, false);
        Ok(Some((developed, w, h)))
    }

    /// The detail stage of `key` kept on the GPU ([`Self::keep_full_resident`]); when the memory book gave it back
    /// while its values are still on the processor, uploaded again from there.
    fn full_resident(&self, key: DetailKey) -> Option<Arc<crate::gpu::Resident>> {
        let detail = self.full_detail.lock().unwrap().as_ref().filter(|(k, _)| *k == key).map(|(_, st)| st.clone());
        self.full_gpu.get_or_restore(key, detail.as_deref().map(|st| (st.px.as_slice(), st.w, st.h)))
    }

    /// A crop of the full-resolution output on the GPU from the detail stage kept there: `region` (x, y, w, h) with the
    /// margin of [`Self::region_extent`], pixels of the whole-stage output (luminance map, noise brake, tone equalizer
    /// of the whole stage), delivered as `kind` (left on the card with `keep`). `None`: no detail stage of this state
    /// on the GPU, or a slider state only the CPU can do – the caller computes the crop on the processor.
    pub(crate) fn region_developed(&self, s: &Settings, se: &Settings, region: [usize; 4], kind: crate::gpu::OutKind, keep: bool) -> Option<RegionOutput> {
        if !self.region_on_card(se) {
            return None;
        }
        let r = self.full_resident(self.detail_key(s))?;
        let (inner, ext) = Self::region_extent(se, [r.w, r.h], region);
        let od = self.region_out_data(se, [r.w, r.h], kind, keep)?;
        let t = sysdirs::clock::Instant::now();
        let developed = crate::gpu::output_resident_region(&r, Some(ext), &od)?;
        crate::timings::lap("GPU Ausgabe Ausschnitt auf gehaltener Detailstufe", t.elapsed());
        Some(RegionOutput { developed, inner, ext, geo: self.region_geo(se, [r.w, r.h], ext) })
    }

    /// [`Self::region_developed`] for a whole stage `st` that is on the processor only (too large for the card, or a
    /// finished image whose stage is its decoded pixels): the crop with its margin goes up alone
    /// ([`crate::gpu::output_window`]), with what the output reads of the whole stage (the smooth luminance map, tone
    /// equalizer, dehaze). The same pixels as the crop of the stage on the card. `None`: not on the card (also with the
    /// noise brake, whose base layer is made of the whole stage) – the processor computes.
    fn region_developed_window(&self, st: &Stage, se: &Settings, region: [usize; 4], kind: crate::gpu::OutKind, keep: bool) -> Option<RegionOutput> {
        if !self.region_on_card(se) || [st.w, st.h] != self.full_size {
            return None;
        }
        let full = [st.w, st.h];
        let (inner, ext) = Self::region_extent(se, full, region);
        let od = self.region_out_data(se, full, kind, keep)?;
        let t = sysdirs::clock::Instant::now();
        let developed = st.output_on_card(ext, &od, keep)?;
        crate::timings::lap("GPU Ausgabe Ausschnitt (hochgeladen)", t.elapsed());
        Some(RegionOutput { developed, inner, ext, geo: self.region_geo(se, full, ext) })
    }

    /// May a crop's output stage run on the card for these effective settings (not with film, which has its own way
    /// ([`Self::film_region_gpu`]), not with
    /// `GRAINEO_RAW_REGION_CARD=0`)?
    fn region_on_card(&self, se: &Settings) -> bool {
        self.gpu_output_possible() && !se.film.is_active() && std::env::var("GRAINEO_RAW_REGION_CARD").as_deref() != Ok("0")
    }

    /// The output parameters of a crop of the whole stage of `full` pixels (luminance map, tone equalizer of the whole
    /// stage). `None`: a slider state only the processor can do.
    fn region_out_data(&self, se: &Settings, full: [usize; 2], kind: crate::gpu::OutKind, keep: bool) -> Option<crate::gpu::OutputData> {
        let mut od = crate::render::Params::new(self, se).gpu_data(self.lum())?;
        od.haze = self.gpu_haze(se);
        od.fill = self.gpu_fill(se, full[0], full[1]);
        od.fog = self.gpu_fog(se, full[0], full[1]);
        od.toneq = self.gpu_toneq(se, full[0], full[1]);
        od.kind = kind;
        od.keep = keep;
        od.false_color = self.false_color_strength(se, true);
        Some(od)
    }

    /// Geometry of the crop `ext` of the whole stage of `full` pixels for the look stage.
    fn region_geo(&self, se: &Settings, full: [usize; 2], ext: [usize; 4]) -> Geo {
        Geo { full_w: full[0], full_h: full[1], off_x: ext[0], off_y: ext[1], scale: 1.0, camera: self.orientation, detail: self.detail_for(se, None) }
    }

    /// Keep the detail stage computed on the GPU there for the next rendering of the same detail state (see
    /// [`Self::keeps_full_on_card`]); `copy_on_processor`: its values were read back as well ([`crate::full_card`]).
    fn keep_full_resident(&self, key: DetailKey, r: crate::gpu::Resident, copy_on_processor: bool) {
        if !self.keeps_full_on_card() {
            return;
        }
        self.full_gpu.keep(key, r, copy_on_processor);
    }

    /// Is a detail stage computed on the card kept there? Only where the output reads it there
    /// ([`Self::gpu_output_possible`]: not for an output on the processor, without a GPU); not for
    /// the Apple engine (its base changes with the white balance) or a merged photo. `GRAINEO_GPU_KEEP_DETAIL=0`:
    /// never (measurements).
    fn keeps_full_on_card(&self) -> bool {
        self.gpu_output_possible() && self.apple.is_none() && self.merged.is_none() && std::env::var("GRAINEO_GPU_KEEP_DETAIL").as_deref() != Ok("0")
    }

    /// The mosaic path of [`RawDoc::full_developed`] (X-Trans: Markesteijn, Bayer: RCD on the GPU).
    fn full_developed_mosaic(&self, key: DetailKey, out_data: &dyn Fn(usize, usize) -> Option<crate::gpu::OutputData>) -> Result<Option<(crate::gpu::Developed, usize, usize)>, String> {
        let g = self.file_or_reopen().ok_or("Datei")?;
        let f = g.as_ref().ok_or("Datei nicht lesbar")?;
        let b = f.base_mosaic(true).map_err(|e| e.to_string())?;
        drop(g);
        for (n, t) in &b.timings {
            crate::timings::lap(&format!("CPU {n}"), *t);
        }
        let Some(m) = b.mosaic.as_ref() else { return Ok(None) };
        let (w, h) = (b.width, b.height);
        let sch = raw::sharpness::Sharpness::default();
        let corr_opt = if key.lens.is_some() { self.correction(key).0 } else { None };
        if !corr_opt.as_ref().is_none_or(|k| (k.width, k.height) == (w, h)) {
            return Ok(None);
        }
        let grid = corr_opt.as_ref().map(|k| k.grid(lens_grid_step()));
        let job = crate::gpu::Job {
            noise: b.profile.as_ref().and_then(|p| raw::noise::parameter(p, &key.noise(), w, h, self.keep_luminance(key))),
            sharpen: key.sharpen.then(|| (sch.strength, raw::sharpness::kernel(sch.sigma), sch.iterations, sch.threshold, self.sharpen_clip())),
            lens: grid.as_ref(),
        };
        let Some(od) = out_data(w, h) else { return Ok(None) };
        let Some((developed, resident)) = crate::gpu::full_mosaic(m, &job, &od) else { return Ok(None) };
        self.keep_full_resident(key, resident, false);
        Ok(Some((developed, w, h)))
    }

    /// Disabled sections set to default (like [`Settings::effective`], plus own fields).
    pub fn effective_settings<'a>(&self, s: &'a Settings) -> std::borrow::Cow<'a, Settings> {
        Self::effective_of(s)
    }

    /// [`Self::effective_settings`] (the same for every document).
    pub fn effective_of(s: &Settings) -> std::borrow::Cow<'_, Settings> {
        if !s.bypass.any() && !s.tone_eq_mask {
            return std::borrow::Cow::Borrowed(s);
        }
        let basic = s.bypass.basic;
        // texture follows the presence and clarity switches in `Settings::effective` itself
        let mut e = s.effective().into_owned();
        if basic {
            let d = develop::settings::RawAdjust::default();
            e.raw.wb_mode = d.wb_mode;
            e.raw.whites = 0.0;
            e.raw.blacks = 0.0;
        }
        std::borrow::Cow::Owned(e)
    }

    /// Image features for tuning the automatic tone (measurement command `auto-data`): log2 luminance at 19 quantiles of the
    /// preview (with base exposure), log mean of the middle 80 %, fractions blown/blocked, mean saturation,
    /// base exposure, log2 ISO.
    pub fn auto_features(&self) -> Option<Vec<f32>> {
        let st = &self.preview;
        let lum = self.lum();
        let g = self.base_ev.exp2();
        let mut y: Vec<f32> = st.px.iter().step_by(5).map(|p| (lum[0] * p[0] + lum[1] * p[1] + lum[2] * p[2]) * g).collect();
        if y.len() < 100 {
            return None;
        }
        let sat = {
            let (mut sum, mut n) = (0f64, 0f64);
            for p in st.px.iter().step_by(11) {
                let mx = p[0].max(p[1]).max(p[2]).max(1e-6);
                let mn = p[0].min(p[1]).min(p[2]);
                sum += ((mx - mn) / mx) as f64;
                n += 1.0;
            }
            (sum / n.max(1.0)) as f32
        };
        let n = y.len();
        let above = y.iter().filter(|v| **v > 1.0).count() as f32 / n as f32;
        let below = y.iter().filter(|v| **v < 0.002).count() as f32 / n as f32;
        let mean_lin = y.iter().sum::<f32>() / n as f32;
        y.sort_by(|a, b| a.total_cmp(b));
        let mut f: Vec<f32> = [0.001, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 0.95, 0.98, 0.99, 0.995, 0.999]
            .iter()
            .map(|q| y[((n - 1) as f32 * q) as usize].max(1e-6).log2())
            .collect();
        let (lo, hi) = (n / 10, n * 9 / 10);
        f.push(y[lo..hi].iter().map(|v| v.max(1e-6).ln()).sum::<f32>() / (hi - lo) as f32 / std::f32::consts::LN_2);
        f.extend([mean_lin.max(1e-6).log2(), above, below, sat, self.base_ev, (self.info.exif.iso.unwrap_or(100) as f32).max(1.0).log2()]);
        Some(f)
    }

    /// Automatic tone of a merged photo with linear output ([`hdr_auto_values`] at `strength`):
    /// `[exposure, highlights, shadows, whites, blacks]`, measured with the base exposure the photo is rendered with.
    pub fn auto_tone_hdr(&self, s: &Settings, strength: f32) -> Option<[f32; 5]> {
        // (a focus stack has the range of its frames)
        if self.merged.as_ref().is_some_and(|m| m.source.focus.is_some()) {
            return None;
        }
        let lum = self.lum();
        let g = self.base_ev_for(s).exp2();
        let mut y: Vec<f32> = self.preview.px.iter().step_by(7).map(|p| (lum[0] * p[0] + lum[1] * p[1] + lum[2] * p[2]) * g).collect();
        hdr_auto_values(&mut y).map(|v| hdr_auto_scaled(v, strength))
    }

    /// Automatic look ("Auto", ⌘U): all tone and colour sliders solved together (see [`develop::auto_look`]), measured
    /// on a small rendering of the preview with the remaining settings of `s`. The starting point carries the part of
    /// the base exposure that Lightroom start values leave out (see [`Self::base_ev_for`]), so such photos are measured
    /// as bright as without them. Two renderings of the analysis image. Returns: changed?
    pub fn auto_tone(&self, s: &mut Settings) -> bool {
        match self.auto_look(s) {
            Some(x) => {
                develop::auto_look::apply(&x, s);
                true
            }
            None => false,
        }
    }

    /// The solved slider vector of [`Self::auto_tone`] (exposure already including the Lightroom offset).
    pub fn auto_look(&self, s: &Settings) -> Option<develop::auto_look::Vector> {
        use develop::auto_look as al;
        let offset = (self.base_ev - self.base_ev_for(s)) as f64;
        let iso = self.info.exif.iso.unwrap_or(100) as f64;
        let free = al::curve_free(s);
        let mut x = self.with_look_render(s, |r| al::solve(al::Pipeline::Raw, iso, free, r))?;
        x[0] = ((x[0] + offset) * 20.0).round() / 20.0;
        Some(x)
    }

    /// Hand the analysis rendering of [`Self::auto_look`] (slider vector → features; exposure relative to the
    /// Lightroom offset) to `f` (also for the measurement of the sensitivities in the check tool).
    pub fn with_look_render<R>(&self, s: &Settings, f: impl FnOnce(&mut dyn FnMut(&develop::auto_look::Vector) -> Option<develop::auto_look::Features>) -> R) -> R {
        use develop::auto_look as al;
        let offset = (self.base_ev - self.base_ev_for(s)) as f64;
        let base = Settings { exposure: 0.0, ..s.clone() };
        let small = self.small(&base, 320);
        let mut render = |x: &al::Vector| -> Option<al::Features> {
            let mut v = *x;
            v[0] += offset;
            let st = al::probe_settings(&base, &v);
            let img = self.render_stage(&small, &st);
            al::features(img.data.chunks_exact(3).map(|p| [0, 1, 2].map(|c| al::end_points(p[c] as f32 / 65535.0, x))))
        };
        f(&mut render)
    }
}

/// Automatic tone of a linear merge (HDR) at full strength, from the luminance `y` of its preview after the base
/// exposure (1 = white of the tone curve): `[exposure, highlights, shadows, whites, blacks]`.
/// - exposure: the log mean of the middle 80 % to a balanced middle grey (as "Auto");
/// - highlights: the 99.5 % highlight brought down to just above white (the slider lowers bright surroundings by up
///   to 1.5 EV), what is left over goes to whites (up to 1.1 EV more), beyond that to a lower exposure (up to 2 EV);
/// - shadows: the 2 % shadow lifted to about −4 EV under middle grey and the 10 % shadow to about −2.4 EV (up to
///   1.6 EV); blacks a little down by a tenth of the shadow lift (the blacks slider sets the black point firmly
///   since 1.5.1; a tenth now acts about like the former quarter), so the deepest blacks stay black and the picture does not turn grey.
///
/// `None` with too few pixels.
pub fn hdr_auto_values(y: &mut [f32]) -> Option<[f32; 5]> {
    if y.len() < 100 {
        return None;
    }
    y.sort_by(|a, b| a.total_cmp(b));
    let q = |f: f32| y[((y.len() - 1) as f32 * f) as usize].max(1e-6);
    let (lo, hi) = (y.len() / 10, y.len() * 9 / 10);
    let mean = (y[lo..hi].iter().map(|v| v.max(1e-6).ln()).sum::<f32>() / (hi - lo) as f32).exp();
    let mut ev = (0.16 / mean).log2().clamp(-2.5, 2.5);
    let bright = q(0.995) * ev.exp2();
    let need_hi = (bright.log2() - 0.5).max(0.0);
    let highlights = -(need_hi / 1.5).min(1.0);
    let rest = (need_hi - 1.5).max(0.0);
    let whites = -(rest / 1.1).min(1.0);
    // more range than highlights and whites can take (a linear merge can hold 3 EV and more over white): the rest
    // comes off the exposure (at most 2 EV), the shadows below take it back
    ev -= (rest - 1.1).clamp(0.0, 2.0);
    // the deepest 2 % to about −4 EV under middle grey, the darkest 10 % (a ground in shadow) to about −2.4 EV
    let need_lo = (0.01 / (q(0.02) * ev.exp2())).log2().max((0.03 / (q(0.1) * ev.exp2())).log2()).max(0.0);
    let shadows = (need_lo / 1.6).min(1.0);
    let blacks = -0.1 * shadows;
    Some([ev, highlights, shadows, whites, blacks])
}

/// [`hdr_auto_values`] at `strength` (0 … 1, 0 = all neutral): every value scaled, rounded to the slider steps
/// (exposure 0.05 EV, the others 1 %).
pub fn hdr_auto_scaled(full: [f32; 5], strength: f32) -> [f32; 5] {
    let k = strength.clamp(0.0, 1.0);
    let mut v = full.map(|x| x * k);
    v[0] = (v[0] * 20.0).round() / 20.0;
    for x in v.iter_mut().skip(1) {
        *x = (*x * 100.0).round() / 100.0;
    }
    // no "-0" in the sliders
    v.map(|x| if x == 0.0 { 0.0 } else { x })
}

/// Automatic white balance: gray world over the mid luminances (without blown and
/// very dark areas), weighted towards weakly saturated pixels. Returns: camera neutral.
fn auto_neutral(px: &[[f32; 3]], wb: [f32; 3]) -> Option<[f32; 3]> {
    let mut s = [0f64; 3];
    let mut n = 0f64;
    for p in px.iter().step_by(3) {
        let cam = [p[0] / wb[0], p[1] / wb[1], p[2] / wb[2]];
        let mx = p[0].max(p[1]).max(p[2]);
        let mn = p[0].min(p[1]).min(p[2]);
        if mx > 0.9 || mx < 0.01 {
            continue;
        }
        // strongly saturated colors count less (colorful areas would bias it otherwise)
        let sat = (mx - mn) / mx.max(1e-6);
        let wt = (1.0 - sat).max(0.05) as f64;
        for c in 0..3 {
            s[c] += cam[c] as f64 * wt;
        }
        n += wt;
    }
    (n > 10.0 && s[1] > 0.0).then(|| [(s[0] / s[1]) as f32, 1.0, (s[2] / s[1]) as f32])
}

fn info_texts(i: &raw::Info, style: Option<&raw::picture_style::PictureStyle>, as_shot: (f32, f32)) -> (Vec<(String, String)>, String) {
    let e = &i.exif;
    // a value of 0 is "unknown" (manual lenses report aperture 0): left out, never "f/0"
    let lap_time_v = e.exposure_time.filter(|z| *z > 0.0).map(|z| if z >= 1.0 { format!("{z:.1} s").replace(".0 s", " s") } else { format!("1/{:.0} s", 1.0 / z) });
    let aperture_v = e.aperture.filter(|b| *b > 0.0).map(|b| format!("f/{b:.1}").replace(".0", ""));
    let iso_v = e.iso.filter(|v| *v > 0).map(|v| format!("ISO {v}"));
    let bw_v = e.focal_length.filter(|b| *b > 0.0).map(|b| format!("{b:.0} mm"));
    let summary = [&lap_time_v, &aperture_v, &iso_v, &bw_v].iter().filter_map(|v| v.as_deref()).collect::<Vec<_>>().join(" · ");
    let exposure = [&lap_time_v, &aperture_v, &iso_v].iter().filter_map(|v| v.as_deref()).collect::<Vec<_>>().join(" · ");
    let exposure = if exposure.is_empty() { "–".to_string() } else { exposure };
    let bw = bw_v.unwrap_or_else(|| "–".into());
    let mut rows = vec![
        ("Kamera".to_string(), raw::camera_display(&i.maker, &i.model)),
        ("Aufnahme".into(), e.capture_date.clone().unwrap_or_else(|| "–".into())),
        ("Belichtung".into(), exposure),
        ("Brennweite".into(), bw.clone()),
        ("Objektiv".into(), e.lens.clone().or_else(|| e.lens_db.clone()).unwrap_or_else(|| "–".into())),
        ("Weißabgleich".into(), format!("{:.0} K · Tönung {:+.0}", as_shot.0, as_shot.1)),
        ("Format".into(), format!("{} · {} · {}×{}", i.format, match i.sensor {
            raw::Sensor::Bayer => "Bayer",
            raw::Sensor::XTrans => "X-Trans",
            raw::Sensor::Linear => "linear",
            raw::Sensor::Mono => "monochrom",
            raw::Sensor::OtherMosaic => "anderes Mosaik",
        }, i.width, i.height)),
    ];
    if let Some(b) = style {
        rows.push(("Bildstil".into(), b.style.clone()));
    }
    if let Some(s) = &e.serial_number {
        rows.push(("Seriennummer".into(), s.clone()));
    }
    (rows, summary)
}

/// Rectangle from a 16-bit image.
pub fn crop_rgb(img: &Rgb16, x: usize, y: usize, w: usize, h: usize) -> Rgb16 {
    let mut data = Vec::with_capacity(w * h * 3);
    for yy in y..y + h {
        data.extend_from_slice(&img.data[(yy * img.width + x) * 3..(yy * img.width + x + w) * 3]);
    }
    Rgb16 { width: w, height: h, data }
}

#[path="sharpen_study.rs"]
pub mod sharpen_study;

/// The system RAW engine of macOS as decoding stage (Apple path); a child of this module for the document's fields
#[path = "apple.rs"]
pub mod apple;
#[path = "doc_half.rs"]
pub mod half;

/// Spacing of the lens correction grid on the GPU in pixels (8; `GRAINEO_LENS_GRID=n` for measurements).
fn lens_grid_step() -> usize {
    std::env::var("GRAINEO_LENS_GRID").ok().and_then(|v| v.parse().ok()).filter(|v| *v >= 1).unwrap_or(8)
}

/// What a merged photo is called in its summary line.
fn merged_label(src: &crate::merged::MergedSource) -> &'static str {
    if src.focus.is_some() { "Fokus" } else { "HDR" }
}

/// The summary line of a merged photo: "HDR · <frames> · <summary of the reference>". An existing "HDR · n · " prefix
/// is replaced (QA 1.5.0-test.5: after a frame was left out the line still said "HDR · 7").
fn merged_summary(label: &str, summary: &str, frames: usize) -> String {
    let rest = summary.strip_prefix(label).and_then(|s| s.strip_prefix(" · ")).and_then(|s| s.split_once(" · ")).filter(|(n, _)| n.parse::<usize>().is_ok()).map_or(summary, |(_, r)| r);
    format!("{label} · {frames} · {rest}")
}

#[cfg(test)]
mod merged_summary_tests {
    #[test]
    fn frame_count_follows_the_sources() {
        assert_eq!(super::merged_summary("HDR", "1/20 s · f/18", 7), "HDR · 7 · 1/20 s · f/18");
        assert_eq!(super::merged_summary("HDR", "HDR · 7 · 1/20 s · f/18", 6), "HDR · 6 · 1/20 s · f/18");
        assert_eq!(super::merged_summary("HDR", "", 3), "HDR · 3 · ");
        assert_eq!(super::merged_summary("Fokus", "Fokus · 40 · f/8", 38), "Fokus · 38 · f/8");
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use std::cell::Cell;

    /// An output never takes the stand-in of a merge that is not computed: the merge is computed and the photo opened
    /// again; when it still is not there the output fails with a reason. Ordinary photos are opened once.
    #[test]
    fn output_waits_for_the_merge_or_fails() {
        #[derive(Debug, PartialEq)]
        struct Doc(&'static str, bool);
        let pending = |d: &Doc| d.1.then_some(d.0);
        // an ordinary photo, a merge from the cache: taken as opened, nothing computed
        let computed = Cell::new(0);
        let compute = |_: &&str| {
            computed.set(computed.get() + 1);
            Ok(())
        };
        let r = settle_for_output(Some(Doc("photo", false)), pending, compute, || panic!("not opened twice"));
        assert_eq!((r, computed.get()), (Ok(Some(Doc("photo", false))), 0));
        // the stand-in: computed, then the merge itself
        let r = settle_for_output(Some(Doc("reference", true)), pending, compute, || Ok(Some(Doc("merge", false))));
        assert_eq!((r, computed.get()), (Ok(Some(Doc("merge", false))), 1));
        // the merge cannot be computed (a source is missing): the reason, no output
        let r = settle_for_output(Some(Doc("reference", true)), pending, |_| Err("Quelle fehlt: a.CR2".into()), || panic!("not opened again"));
        assert_eq!(r, Err("Quelle fehlt: a.CR2".to_string()));
        // computed, but still not there (the cache could not be written): an error, never the stand-in
        let r = settle_for_output(Some(Doc("reference", true)), pending, |_| Ok(()), || Ok(Some(Doc("reference", true))));
        assert_eq!(r, Err(MERGE_NOT_READY.to_string()));
        // opening was cancelled
        let r = settle_for_output(None::<Doc>, pending, |_| Ok(()), || panic!());
        assert_eq!(r, Ok(None));
    }
}

#[cfg(test)]
mod profile_scale_tests {
    use super::*;

    /// A strongly downscaled panorama: the reduced simulation gives (nearly) the same noise levels as the exact
    /// one, at a fraction of the size.
    #[test]
    fn small_scale_profile_matches_exact_simulation() {
        let m = noise::NoiseModel { a: [0.0; 3], b: [4e-4, 3e-4, 5e-4] };
        let f = 0.1;
        let exact = image_profile_exact(m, f);
        let fast = image_profile(m, f);
        // compare in image units: the stabilising transform divides by √b of the model
        for c in 0..3 {
            let bm = (m.b[0] + m.b[1] + m.b[2]) / 3.0;
            let bf = (fast.model.b[0] + fast.model.b[1] + fast.model.b[2]) / 3.0;
            for l in 0..2 {
                let e = exact.sigma[c][l] * bm.sqrt();
                let q = fast.sigma[c][l] * bf.sqrt();
                assert!((q / e - 1.0).abs() < 0.2, "channel {c} level {l}: exact {e}, reduced {q}");
            }
        }
    }
}

#[cfg(test)]
mod hdr_auto_tests {
    use super::*;

    /// A wide scene (shadows 8 EV under white, highlights 4 EV over it): full strength pulls the highlights down and
    /// lifts the shadows; the strength scales every value, 0 is neutral.
    #[test]
    fn hdr_automatic_scales_with_strength() {
        let mut y: Vec<f32> = (0..2000).map(|i| (-8.0 + 12.0 * i as f32 / 1999.0).exp2() * 0.5).collect();
        let full = hdr_auto_values(&mut y).unwrap();
        assert!(full[1] < -0.5, "highlights down: {full:?}");
        assert!(full[2] > 0.2, "shadows up: {full:?}");
        assert!(full[4] <= 0.0, "blacks never lifted: {full:?}");
        assert_eq!(hdr_auto_scaled(full, 0.0), [0.0; 5], "0 % is off");
        let half = hdr_auto_scaled(full, 0.5);
        let one = hdr_auto_scaled(full, 1.0);
        for i in 0..5 {
            assert!((half[i] - full[i] / 2.0).abs() <= 0.026, "{i}: {half:?} {full:?}");
            assert!((one[i] - full[i]).abs() <= 0.026, "{i}: {one:?} {full:?}");
        }
        // a scene that fits (no highlights over white, no deep shadows) gets no highlights/shadows
        let mut flat: Vec<f32> = (0..2000).map(|i| 0.05 + 0.4 * i as f32 / 1999.0).collect();
        let f = hdr_auto_values(&mut flat).unwrap();
        assert_eq!((f[1], f[2], f[3]), (0.0, 0.0, 0.0), "{f:?}");
        assert!(hdr_auto_values(&mut [0.5; 10]).is_none());
    }
}

#[cfg(test)]
mod auto_tone_tests {
    use super::*;

    /// "Auto" measures with the base exposure the photo is rendered with: with Lightroom start values of an X100 in
    /// DR200/DR400 (`lr_offset` 1 or 2 EV less) it must ask for that much more exposure, otherwise the result is 1–2 EV
    /// too dark. Photos without the offset, or without Lightroom start values, are unchanged.
    #[test]
    fn auto_tone_measures_with_the_rendered_base_exposure() {
        let dir = sysdirs::temp_dir().join(format!("graineo-auto-tone-{}-{}", sysdirs::process::id(), sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).unwrap().as_nanos()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let png = dir.join("grey.jpg");
        // a dark grey with some structure: the automatic exposure is well inside its ±2.5 EV range
        let img = image::RgbImage::from_fn(96, 64, |x, y| {
            let v = 100 + ((x * 3 + y * 5) % 24) as u8;
            image::Rgb([v, v, v])
        });
        img.save(&png).unwrap();
        let mut doc = RawDoc::open(&png, &|| true).unwrap().unwrap();
        let auto = |doc: &RawDoc, from_lightroom: bool| {
            let mut s = Settings::default();
            s.raw.from_lightroom = from_lightroom;
            assert!(doc.auto_tone(&mut s));
            s.exposure
        };
        let (plain, lr) = (auto(&doc, false), auto(&doc, true));
        assert_eq!(plain, lr, "no offset: Lightroom start values change nothing");
        assert!(plain.abs() < 2.0, "{plain}");
        for offset in [1.0f32, 2.0] {
            doc.lr_offset = offset;
            assert_eq!(auto(&doc, false), plain, "without Lightroom start values the offset does not apply");
            let with = auto(&doc, true);
            assert!((with - plain - offset as f64).abs() < 0.051, "offset {offset}: {plain} → {with}");
        }
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod extension_tests {
    use std::path::Path;

    /// Nikon NEF and NRW (Coolpix) open in the RAW development, in any case.
    #[test]
    fn nikon_files_are_raw() {
        for name in ["a.NEF", "a.nef", "a.NRW", "a.nrw"] {
            assert!(super::is_raw(Path::new(name)), "{name}");
        }
        assert!(!super::is_raw(Path::new("a.jpg")));
    }
}

#[cfg(test)]
mod linear_tests {
    use super::*;

    /// The linear scene rendering leaves out the capture sharpening (own detail stage), other looks keep it.
    #[test]
    fn linear_look_has_no_capture_sharpening() {
        let mut s = Settings::default();
        assert!(DetailKey::from_settings(&s).sharpen);
        s.raw.look = crate::learn::LINEAR_LOOK.into();
        let k = DetailKey::from_settings(&s);
        assert!(!k.sharpen);
        assert_ne!(k, DetailKey::from_settings(&Settings::default()));
    }
}

/// The smallest rectangle (x, y, w, h) holding `a` and `b`.
fn union(a: [usize; 4], b: [usize; 4]) -> [usize; 4] {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
    [x0, y0, x1 - x0, y1 - y0]
}
