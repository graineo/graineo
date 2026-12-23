//! Film grain without a film chosen (1.12, "Korn" in "Effekte", kind "Film").
//!
//! The grain kernel of the film model (`spektrafilm_model::grain`, the one the Film Lab uses; no copy) runs on the
//! finished picture instead of the negative: the brightness of each pixel (linear luminance `Y`) becomes the density
//! of a black-and-white negative `D = D_MAX - clamp(-log10 Y, 0, D_MAX)` (bright = dense, dark = thin, as in the
//! negative the print comes from), the kernel adds its grain to this density, and the change of density `ΔD` goes back
//! as a gain `10^ΔD` on the linear red, green and blue alike. So the grain is neutral (no colour), changes no tone
//! (zero-mean, the softening of the model's dye clouds is subtracted again) and sits where a print shows it: hardly in
//! white, hardly in deep black (the share of developed crystals `p = D / D_MAX` leaves no room there), and with the
//! model "Wie Film" coarser in the shadows (thin negative: few large crystals) and finer in the lights.
//!
//! The emulsion is the reference film [`REFERENCE_STOCK`] (grain strength and crystal size classes from its profile).
//! Size and position are relative to the whole picture like on a 35 mm negative: the pixel of the full picture is
//! `36 mm / long edge` on the film; preview, crop and export of any size show the same grain in the same size, and a
//! crop at full resolution computes exactly the grain of the same place of the whole picture (position hash,
//! [`reach`] around a crop). The processor computes it here, the reference and the fallback; the card computes the same
//! grains as one pass of the look chain ([`crate::free_grain_gpu`], `look_gpu_grain.wgsl`).

use crate::look::Geo;
use crate::settings::{GrainKind, Settings};
use crate::Rgb16;
use rayon::prelude::*;
use spektrafilm_gpu::{ComputeBackend, GrainClasses};
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f32, to_f32, Scalar};
use std::sync::OnceLock;

/// The emulsion whose grain the picture gets: a fast black-and-white negative film of the project (ISO 400), the
/// strength and the crystal size classes are read from its profile.
const REFERENCE_STOCK: &str = "kodak_trix_400";
/// Film format of the reference negative on its long edge (mm): 35 mm.
const FORMAT_MM: f32 = 36.0;
/// Density range of the negative: white = `D_MAX` (all crystals developed, no grain), the darkest tone `10^-D_MAX` =
/// 0.0063 (≈ −7.3 EV below white) = 0 (none developed, no grain).
pub(crate) const D_MAX: f32 = 2.2;
/// Grain strength of the film (the Film Lab's "Korn", 1 = the film's graininess) at `grain_amount` 1: the slider
/// reaches the Film Lab's range 0 … 2, its middle is the film's own graininess.
const STRENGTH: f32 = 2.0;
/// Rows per band: the density image of one band (3 channels of the kernel) stays small whatever the picture size.
const BAND: usize = 512;

/// What the profile of the reference film gives.
struct Reference {
    /// profile field `grain_scale` (graininess calibrated to the datasheet), 1 without
    calibration: f64,
    classes: Option<spektrafilm_core::params::GrainSizeClasses>,
}

fn reference() -> Option<&'static Reference> {
    static REF: OnceLock<Option<Reference>> = OnceLock::new();
    REF.get_or_init(|| {
        let p = crate::film::load_profile(REFERENCE_STOCK).ok()?;
        Some(Reference { calibration: p.info.grain_scale.unwrap_or(1.0), classes: p.info.grain_size_classes })
    })
    .as_ref()
}

/// Does the film grain act for these settings? (No film chosen: with one the film carries the grain,
/// [`Settings::effective`]; and the film data are there.) The look stage takes the whole processor path then.
pub fn active(s: &Settings) -> bool {
    s.grain_kind == GrainKind::Film && s.grain_amount > 0.0 && !s.film.is_active() && crate::film::film_available() && reference().is_some()
}

/// Parameters of the kernel for one picture position.
pub(crate) struct Params {
    pixel_um: f32,
    area_um2: f64,
    /// blur of the dye clouds in pixels
    pub(crate) blur: f32,
    /// size classes ("Wie Film"); `None`: one size ("Gleichmäßig")
    pub(crate) classes: Option<GrainClasses>,
    /// pixels of the picture as the kernel's position hash sees them: `[x, y, full width]` of the first pixel
    pub(crate) origin: [u32; 3],
}

pub(crate) const UNIFORMITY: f32 = 0.97;
/// Scale of the particle area of every channel in the kernel call.
const PARTICLE_SCALE: f64 = 1.6;

impl Params {
    /// Grains per pixel (what the kernel computes from pixel and particle area; the card gets the same number).
    pub(crate) fn particles_per_pixel(&self) -> f32 {
        let pixel_area = (self.pixel_um as f64) * (self.pixel_um as f64);
        (pixel_area / (self.area_um2 * PARTICLE_SCALE)) as f32
    }
}

pub(crate) fn params(s: &Settings, geo: Geo) -> Option<Params> {
    let r = reference()?;
    let scale = geo.scale.max(1e-3);
    let size = s.grain_size.clamp(0.3, 4.0);
    let strength = (s.grain_amount.clamp(0.0, 1.0) * STRENGTH * preview_damping(scale)) as f64 * r.calibration;
    let blur = 0.65 * size / scale;
    let full_edge = geo.full_w.max(geo.full_h).max(1) as f32;
    let even = s.grain_model_free == crate::film::GRAIN_EVEN;
    let classes = match (&r.classes, even) {
        (Some(c), false) => Some(GrainClasses::single_hit(c.classes, c.area_spread, c.speed_exponent, false, [UNIFORMITY; 3], blur)),
        _ => None,
    };
    let [ox, oy] = geo.origin();
    Some(Params {
        pixel_um: FORMAT_MM * 1000.0 * scale / full_edge,
        area_um2: 0.2 * strength * strength * (size * size) as f64,
        blur,
        classes,
        origin: [ox as u32, oy as u32, (geo.full_w as f32 / scale).round().max(1.0) as u32],
    })
}

/// Factor on the strength for a picture rendered smaller than the full picture (preview: `scale` full pixels per
/// pixel). The kernel blurs the grain after it has counted the crystals per pixel, so a coarse pixel shows more grain
/// than the same place averaged down from the full-resolution render; measured (σ of L* of a flat patch, amounts 0.3 and
/// 0.7, −3 … 0 EV against the full-resolution render averaged down to the same size): 1.44 at scale 2, 1.23 at 3,
/// 1.13 at 4, 1.08 at 5, 1 at 1. The reciprocal, interpolated, keeps the preview's grain as strong as the export's.
fn preview_damping(scale: f32) -> f32 {
    const TABLE: [(f32, f32); 6] = [(1.0, 1.0), (2.0, 1.44), (3.0, 1.23), (4.0, 1.13), (5.0, 1.08), (8.0, 1.0)];
    if scale <= 1.0 {
        return 1.0;
    }
    let i = TABLE.iter().position(|&(k, _)| k >= scale).unwrap_or(TABLE.len() - 1);
    let (k1, r1) = TABLE[i];
    let (k0, r0) = TABLE[i.saturating_sub(1)];
    let r = if k1 > k0 { r0 + (r1 - r0) * ((scale - k0) / (k1 - k0)).clamp(0.0, 1.0) } else { r1 };
    1.0 / r
}

/// Pixels around a crop at full resolution that the grain needs to come out inside the crop exactly as in the whole
/// picture (the blur of the dye clouds), 0 when the grain does not act ([`crate::region`]).
pub fn reach(s: &Settings) -> usize {
    if !active(s) {
        return 0;
    }
    match params(s, Geo::full(1, 1)) {
        Some(p) => sigma_max(&p).map_or(0, |sg| (4.0 * sg).ceil() as usize + 2),
        None => 0,
    }
}

pub(crate) fn sigma_max(p: &Params) -> Option<f32> {
    Some(match &p.classes {
        Some(c) => c.class_sigma[..c.n as usize].iter().fold(c.mean_sigma, |m, &v| m.max(v)),
        None => p.blur,
    })
}

/// Rows of a picture: its linear luminance and the application of the gain.
trait Rows: Sync {
    fn width(&self) -> usize;
    fn height(&self) -> usize;
    /// linear luminance of row `y` into `out`
    fn luminance(&self, y: usize, out: &mut [f32]);
    /// row `y` times the linear gain of each pixel, in the encoded values of the picture
    fn gain(&mut self, y: usize, g: &[f32]);
}

struct Rows16<'a>(&'a mut Rgb16);

impl Rows for Rows16<'_> {
    fn width(&self) -> usize {
        self.0.width
    }
    fn height(&self) -> usize {
        self.0.height
    }
    fn luminance(&self, y: usize, out: &mut [f32]) {
        let w = self.0.width;
        for (o, p) in out.iter_mut().zip(self.0.data[y * w * 3..(y + 1) * w * 3].chunks_exact(3)) {
            *o = linear_luminance([p[0] as f32 / 65535.0, p[1] as f32 / 65535.0, p[2] as f32 / 65535.0]);
        }
    }
    fn gain(&mut self, y: usize, g: &[f32]) {
        let w = self.0.width;
        for (p, &g) in self.0.data[y * w * 3..(y + 1) * w * 3].chunks_exact_mut(3).zip(g) {
            for v in p {
                *v = (graineo_color::srgb_encode(graineo_color::srgb_decode(*v as f32 / 65535.0) * g) * 65535.0 + 0.5).clamp(0.0, 65535.0) as u16;
            }
        }
    }
}

struct RowsF32<'a> {
    data: &'a mut [f32],
    width: usize,
    height: usize,
}

impl Rows for RowsF32<'_> {
    fn width(&self) -> usize {
        self.width
    }
    fn height(&self) -> usize {
        self.height
    }
    fn luminance(&self, y: usize, out: &mut [f32]) {
        let w = self.width;
        for (o, p) in out.iter_mut().zip(self.data[y * w * 3..(y + 1) * w * 3].chunks_exact(3)) {
            *o = linear_luminance([p[0], p[1], p[2]]);
        }
    }
    fn gain(&mut self, y: usize, g: &[f32]) {
        let w = self.width;
        for (p, &g) in self.data[y * w * 3..(y + 1) * w * 3].chunks_exact_mut(3).zip(g) {
            for v in p {
                *v = graineo_color::srgb_encode(graineo_color::srgb_decode(*v) * g);
            }
        }
    }
}

#[inline]
fn linear_luminance(c: [f32; 3]) -> f32 {
    use graineo_color::srgb_decode as d;
    0.2126 * d(c[0]) + 0.7152 * d(c[1]) + 0.0722 * d(c[2])
}

/// Density of the negative for a luminance: [`D_MAX`] at white and above, 0 at the darkest tone and below.
#[inline]
fn density(y: f32) -> f32 {
    D_MAX - (-y.max(1e-6).log10()).clamp(0.0, D_MAX)
}

/// The grain on a finished 16-bit sRGB picture at position `geo` (look stage, after the per-pixel loop).
pub fn apply_rgb16(img: &mut Rgb16, s: &Settings, geo: Geo) {
    if active(s) && !crate::free_grain_gpu::run_u16(img, s, geo) {
        run(&mut Rows16(img), s, geo);
    }
}

/// [`apply_rgb16`] on the processor only: the reference of the equivalence tests.
pub fn apply_rgb16_reference(img: &mut Rgb16, s: &Settings, geo: Geo) {
    if active(s) {
        run(&mut Rows16(img), s, geo);
    }
}

/// [`apply_rgb16`] on the extended encoded floats of the wide look ([`crate::look::wide`]).
pub fn apply_f32(data: &mut [f32], width: usize, height: usize, s: &Settings, geo: Geo) {
    if active(s) && data.len() == width * height * 3 && !crate::free_grain_gpu::run_f32(data, width, height, s, geo) {
        run(&mut RowsF32 { data, width, height }, s, geo);
    }
}

fn run(img: &mut dyn Rows, s: &Settings, geo: Geo) {
    let Some(p) = params(s, geo) else { return };
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return;
    }
    let margin = sigma_max(&p).map_or(0, |sg| (4.0 * sg).ceil() as usize + 2);
    // every band reads the picture as it was: the gains are applied after the last band
    let mut gains = vec![1f32; w * h];
    let mut y0 = 0;
    while y0 < h {
        let y1 = (y0 + BAND).min(h);
        let (e0, e1) = (y0.saturating_sub(margin), (y1 + margin).min(h));
        let delta = band_delta(&*img, &p, e0, e1);
        gains[y0 * w..y1 * w].par_iter_mut().zip(delta[(y0 - e0) * w..(y1 - e0) * w].par_iter()).for_each(|(g, &d)| *g = 10f32.powf(d));
        y0 = y1;
    }
    for y in 0..h {
        img.gain(y, &gains[y * w..(y + 1) * w]);
    }
}

/// The change of density `ΔD` of rows `e0 .. e1` through the grain.
fn band_delta(img: &dyn Rows, p: &Params, e0: usize, e1: usize) -> Vec<f32> {
    let (w, bh) = (img.width(), e1 - e0);
    let mut d = vec![0f32; w * bh];
    d.par_chunks_mut(w).enumerate().for_each(|(i, row)| {
        img.luminance(e0 + i, row);
        for v in row {
            *v = density(*v);
        }
    });
    let src = ImageBuf::from_data(w as u32, bh as u32, d.iter().flat_map(|&v| [from_f32(v); 3]).collect::<Vec<Scalar>>());
    let origin = [p.origin[0], p.origin[1] + e0 as u32, p.origin[2]];
    let backend = &spektrafilm_gpu::cpu_backend::CpuBackend;
    let area = p.area_um2;
    // the density without the grain but with the softening of the model's dye clouds: the reference the grain is measured against
    let (out, base) = match &p.classes {
        Some(c) => {
            let out = spektrafilm_model::grain::apply_grain_classes(&src, p.pixel_um, area, [PARTICLE_SCALE; 3], [0.0; 3], [D_MAX as f64; 3], [UNIFORMITY as f64; 3], p.blur, true, origin, c, backend);
            let base = if c.mean_sigma > 0.05 { backend.gaussian_blur(&src, c.mean_sigma) } else { src };
            (out, base)
        }
        None => {
            let out = spektrafilm_model::grain::apply_grain_hashed(&src, p.pixel_um, area, [PARTICLE_SCALE; 3], [0.0; 3], [D_MAX as f64; 3], [UNIFORMITY as f64; 3], p.blur, 1, true, origin, backend);
            let base = if p.blur > 0.4 { backend.gaussian_blur(&src, p.blur) } else { src };
            (out, base)
        }
    };
    out.data.chunks_exact(3).zip(base.data.chunks_exact(3)).map(|(o, b)| to_f32(o[0]) - to_f32(b[0])).collect()
}

#[cfg(test)]
#[path = "free_grain_tests.rs"]
mod tests;
