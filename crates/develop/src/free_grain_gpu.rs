//! The film grain without a film on the graphics card ([`crate::free_grain`] is the reference and the fallback).
//!
//! One pass over the image that is already resident (the look chain, [`crate::look_chain`]) or goes up for this pass
//! alone ([`run_u16`], [`run_f32`]): the luminance of each pixel becomes the density of the negative, the kernel of
//! the film model computes the grain of the pixel from its position in the full picture (`look_gpu_grain.wgsl`, the
//! same hash and arithmetic as `spektrafilm_model::grain`), the grain is blurred like the dye clouds and goes back as
//! a gain on the linear colours. Nothing comes back to the processor between the steps.
//!
//! Differences from the processor (see the equivalence tests): the card's `pow`, and a blur by the truncated kernel where the processor switches to a recursive filter above σ = 3 (the sizes
//! the slider reaches stay far below that at full size; kernels wider than the card's parameter block count as no
//! card, [`Plan::new`] returns `None` and the processor computes the whole stage).

use crate::free_grain::{self, Params};
use crate::look::Geo;
use crate::look_gpu::{Params as P, Resident, F0, F1, F2, F3, F7, TAPS, U0};
use crate::{Rgb16, Settings};
use spektrafilm_gpu::{GRAIN_CLASS_STEPS, GRAIN_MAX_CLASSES};

/// One blurred noise field of the grain: the size class (`None`: the only size) and its blur taps.
struct Field {
    class: Option<usize>,
    taps: Option<Vec<f32>>,
}

/// What the card computes for one rendering.
pub(crate) struct Plan {
    params: Params,
    fields: Vec<Field>,
}

/// Taps of the Gaussian of `sigma` as the processor's FIR filter builds them (radius `3σ + 0.5`, normalised); `None`
/// when they do not fit the parameter block of a dispatch.
fn taps(sigma: f32) -> Option<Vec<f32>> {
    let radius = (3.0 * sigma + 0.5) as usize;
    if 2 * radius + 1 > TAPS {
        return None;
    }
    let s2 = 2.0 * sigma * sigma;
    let mut k: Vec<f32> = (0..2 * radius + 1).map(|i| {
        let x = i as f32 - radius as f32;
        (-x * x / s2).exp()
    }).collect();
    let sum: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= sum);
    Some(k)
}

impl Plan {
    /// The plan for these settings, `None` when the grain does not act or the card cannot compute it.
    pub(crate) fn new(s: &Settings, geo: Geo) -> Option<Plan> {
        if !free_grain::active(s) {
            return None;
        }
        let params = free_grain::params(s, geo)?;
        let fields = match &params.classes {
            // one size: the grain minus its density, blurred as the dye clouds (the processor blurs both and subtracts)
            None => vec![Field { class: None, taps: if params.blur > 0.4 { Some(taps(params.blur)?) } else { None } }],
            Some(c) => (0..c.n as usize).map(|i| Some(Field { class: Some(i), taps: if c.class_sigma[i] > 0.05 { Some(taps(c.class_sigma[i])?) } else { None } })).collect::<Option<Vec<_>>>()?,
        };
        Some(Plan { params, fields })
    }

    /// Records the grain on the resident image `image` (16-bit packed, or encoded floats when `float`), in place.
    /// `false`: a buffer or the table could not be made (the image is then unchanged only if nothing was submitted:
    /// the caller treats it as a failed job).
    pub(crate) fn record(&self, res: &Resident, image: &wgpu::Buffer, w: usize, h: usize, float: bool) -> bool {
        let n = w * h;
        let p = &self.params;
        let table = match &p.classes {
            Some(c) => match res.upload("grain classes", bytemuck::cast_slice(&c.lut[..(GRAIN_CLASS_STEPS + 1) * GRAIN_MAX_CLASSES])) {
                Some(t) => Some(t),
                None => return false,
            },
            None => None,
        };
        let noise = res.buffer("grain noise", n as u64 * 4);
        let tmp = res.buffer("grain scratch", n as u64 * 4);
        let sum = res.buffer("grain sum", n as u64 * 4);
        let base = P::new()
            .u(0, n)
            .u(1, w)
            .u(2, p.origin[0] as usize)
            .u(3, p.origin[1] as usize)
            .u(4, p.origin[2] as usize)
            .f(5, p.particles_per_pixel())
            .f(6, free_grain::D_MAX)
            .f(7, free_grain::UNIFORMITY);
        let (px, hashed, class) = if float { (F7, "fg_hashed_f32", "fg_class_f32") } else { (U0, "fg_hashed_u16", "fg_class_u16") };
        let mut b = res.batch();
        b.clear(&sum);
        for f in &self.fields {
            match (f.class, &table, &p.classes) {
                (Some(cls), Some(t), Some(c)) => {
                    let params = base.u(8, cls).f(9, c.var_factor[0][cls]).u(10, GRAIN_CLASS_STEPS).u(11, GRAIN_MAX_CLASSES);
                    b.run(class, params, n, &[(px, image), (F1, &noise), (F2, t)]);
                }
                _ => b.run(hashed, base, n, &[(px, image), (F1, &noise)]),
            }
            if let Some(k) = &f.taps {
                let pr = P::new().u(0, w).u(1, h).u(3, k.len() / 2).taps(k);
                b.run_2d("fg_blur_h", pr, w, h, &[(F0, &noise), (F1, &tmp)]);
                b.run_2d("fg_blur_v", pr, w, h, &[(F0, &tmp), (F1, &noise)]);
            }
            b.run("fg_add", P::new().u(0, n), n, &[(F1, &noise), (F3, &sum)]);
        }
        if float {
            b.run("fg_apply_f32", P::new().u(0, n * 3), n * 3, &[(F7, image), (F3, &sum)]);
        } else {
            b.run("fg_apply_u16", P::new().u(0, n * 3), (n * 3).div_ceil(2), &[(U0, image), (F3, &sum)]);
        }
        b.submit();
        true
    }
}

/// The grain on a finished 16-bit picture by itself on the card (look stage on the processor around it, small crops
/// excepted): `true` when it was applied, `false` (picture unchanged) when the processor has to do it.
pub(crate) fn run_u16(img: &mut Rgb16, s: &Settings, geo: Geo) -> bool {
    let (w, h) = (img.width, img.height);
    alone(w, h, s, geo, |res, plan| {
        let image = res.upload("grain image", bytemuck::cast_slice(&img.data))?;
        if !plan.record(res, &image, w, h, false) {
            return None;
        }
        res.read(&image, bytemuck::cast_slice_mut(&mut img.data)).then_some(())
    })
}

/// [`run_u16`] on extended encoded floats, 3 per pixel.
pub(crate) fn run_f32(data: &mut [f32], w: usize, h: usize, s: &Settings, geo: Geo) -> bool {
    if data.len() != w * h * 3 {
        return false;
    }
    alone(w, h, s, geo, |res, plan| {
        let image = res.upload("grain image", bytemuck::cast_slice(data))?;
        if !plan.record(res, &image, w, h, true) {
            return None;
        }
        res.read(&image, bytemuck::cast_slice_mut(data)).then_some(())
    })
}

fn alone(w: usize, h: usize, s: &Settings, geo: Geo, mut job: impl FnMut(&mut Resident, &Plan) -> Option<()>) -> bool {
    let n = w * h;
    if n < crate::look_pixel::GPU_MIN_PIXELS || w < 4 || h < 4 || !pools::gpu_allowed() {
        return false;
    }
    let Some(plan) = Plan::new(s, geo) else { return false };
    pools::gpu_health::retry("film grain", || {
        let mut res = Resident::start(n, n as u64 * 12)?;
        job(&mut res, &plan)
    })
    .is_some()
}
