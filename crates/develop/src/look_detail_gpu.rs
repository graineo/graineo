//! The iterative detail stages of the resident look chain ([`crate::look_chain`]) on the graphics card: removing lens
//! blur ([`crate::lens_deblur`]), the halo-free sharpening at full size ([`crate::detail_sharpen`]) and the removal of
//! colour fringes ([`crate::defringe`]). Kernels in `look_gpu_detail.wgsl`.
//!
//! Each iteration is a few dispatches on buffers that stay on the card; the estimate alternates between two buffers
//! (ping-pong). The batches are cut into slices of bounded card time by [`crate::look_gpu::Batch`] (the window keeps
//! drawing, Windows does not reset the driver for a long submit). The processor functions stay the reference and the
//! fallback; the differences are rounding (sums in another order, the card's `sqrt`) and stay below one 16-bit step
//! almost everywhere (equivalence tests in `look_chain_tests.rs`).
//!
//! The deblurring measures the conductance scale and the noise model on the photo in front of it, as the processor
//! does: the sampled gradients and the 16 × 16 block statistics are computed on the card and only they come back
//! (a few hundred kB, not the image); median and fit run on the processor with the same functions.

use crate::detail_sharpen::{Kernel, NoiseLevel};
use crate::look_gpu::{Batch, Params, Resident, F0, F1, F2, F3, F4, F5, F7, U0};

/// Minimum and maximum of `src` over the square neighbourhood of radius `r` (window cut at the image edge, as
/// [`crate::detail_sharpen::min_max`]) into `lo` and `hi`.
#[allow(clippy::too_many_arguments)]
fn min_max(b: &mut Batch, res: &Resident, src: &wgpu::Buffer, lo: &wgpu::Buffer, hi: &wgpu::Buffer, w: usize, h: usize, r: usize) {
    let bytes = (w * h) as u64 * 4;
    let (row_lo, row_hi) = (res.buffer("detail row min", bytes), res.buffer("detail row max", bytes));
    let p = Params::new().u(0, w).u(1, h).u(2, r);
    b.run_2d("dt_minmax_h", p, w, h, &[(F0, src), (F1, &row_lo), (F2, &row_hi)]);
    b.run_2d("dt_minmax_v", p, w, h, &[(F1, &row_lo), (F2, &row_hi), (F3, lo), (F4, hi)]);
}

/// [`crate::lens_deblur::apply`] on the resident luminance `t` (0 … 1, `w` × `h`), in place. `false`: the card failed.
pub(crate) fn deblur(res: &mut Resident, t: &wgpu::Buffer, w: usize, h: usize, p: crate::lens_deblur::Params) -> bool {
    if !p.active() || w < 4 || h < 4 {
        return true;
    }
    let _t = pools::gpu_timing::Span::start("look chain deblur");
    let n = w * h;
    let bytes = n as u64 * 4;
    // the photo's statistics (gradient samples, block means and variances), read back together
    let step = crate::detail_sharpen::gradient_step(n);
    let samples = n.div_ceil(step);
    let (bw, bh) = (crate::lift::noise_blocks(w), crate::lift::noise_blocks(h));
    let blocks = bw * bh;
    let grad = res.buffer("deblur gradients", samples as u64 * 4);
    let block_stats = res.buffer("deblur blocks", (blocks.max(1) * 2) as u64 * 4);
    let stats = res.buffer("deblur statistics", (samples + blocks * 2) as u64 * 4);
    let mut b = res.batch();
    b.run("db_grad_samples", Params::new().u(0, w).u(1, h).u(2, step).u(3, samples), samples, &[(F0, t), (F1, &grad)]);
    b.copy(&grad, 0, &stats, 0, samples as u64 * 4);
    if blocks > 0 {
        b.run("db_blocks", Params::new().u(0, w).u(1, h).u(2, bw).u(3, blocks), blocks, &[(F0, t), (F2, &block_stats)]);
        b.copy(&block_stats, 0, &stats, samples as u64 * 4, blocks as u64 * 8);
    }
    b.submit();
    let mut v = vec![0f32; samples + blocks * 2];
    if !res.read(&stats, bytemuck::cast_slice_mut(&mut v)) {
        return false;
    }
    let kappa = crate::detail_sharpen::gradient_scale_from(v[..samples].to_vec());
    let (a, bb) = crate::lift::noise_model_from_blocks(v[samples..].chunks_exact(2).map(|c| (c[0], c[1])).collect());
    // as `NoiseLevel::measure_kernel`: without a usable model no threshold
    let (a, bb) = if a == 0.0 && bb == 1.0 { (0.0, 0.0) } else { (a, bb) };
    let [a, bb, response, _] = NoiseLevel::from_model((a, bb), &Kernel::Whole(1, crate::look::blur), 1.0).model();
    let beta = crate::lens_deblur::BETA * p.amount * p.radius.min(1.0);
    let k_noise = p.noise * crate::lens_deblur::NOISE_STRICT;

    let photo = res.buffer("deblur photo", bytes);
    let (lo, hi) = (res.buffer("deblur min", bytes), res.buffer("deblur max", bytes));
    let tmp = res.buffer("deblur tmp", bytes);
    let other = res.buffer("deblur estimate", bytes);
    let mut b = res.batch();
    b.copy(t, 0, &photo, 0, bytes);
    min_max(&mut b, res, &photo, &lo, &hi, w, h, 2);
    let step_p = Params::new().u(0, w).u(1, h).f(2, beta).f(3, kappa).f(4, a).f(5, bb).f(6, response).f(7, k_noise);
    let (mut cur, mut next) = (t.clone(), other);
    for _ in 0..crate::lens_deblur::STEPS {
        b.run_2d("db_blur_h", Params::new().u(0, w).u(1, h), w, h, &[(F0, &cur), (F1, &tmp)]);
        b.run("db_step", step_p, n, &[(F0, &cur), (F1, &tmp), (F2, &photo), (F3, &lo), (F4, &hi), (F5, &next)]);
        std::mem::swap(&mut cur, &mut next);
    }
    // an odd number of steps ends in the other buffer
    if crate::lens_deblur::STEPS % 2 == 1 {
        b.copy(&cur, 0, t, 0, bytes);
    }
    b.submit();
    true
}

/// The halo-free sharpening of [`crate::detail_sharpen::apply`] with a whole detail radius `r` (the export and crops at
/// full size) on the resident luminance `t`, in place: [`crate::detail_sharpen::STEPS`] steps of reversed diffusion,
/// each limited to the neighbourhood range of the unsharpened image. `amount` as there (×1.2), `edge`: threshold of
/// the edge mask (`None`: no mask), `noise`: the noise model `[a, b, response, factor]`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn halo_free(res: &Resident, t: &wgpu::Buffer, w: usize, h: usize, r: usize, amount: f32, kappa: f32, edge: Option<f32>, noise: Option<[f32; 4]>) {
    let _t = pools::gpu_timing::Span::start("look chain halo-free");
    let n = w * h;
    let bytes = n as u64 * 4;
    let (lo, hi) = (res.buffer("halo-free min", bytes), res.buffer("halo-free max", bytes));
    let (mut base, mut tmp) = (res.buffer("halo-free base", bytes), res.buffer("halo-free tmp", bytes));
    let mask = res.buffer("halo-free edge", if edge.is_some() { bytes } else { 16 });
    let other = res.buffer("halo-free estimate", bytes);
    let mut b = res.batch();
    // range of the neighbourhood (radius r + 1) of the original: the variance limit
    min_max(&mut b, res, t, &lo, &hi, w, h, r + 1);
    if let Some(thr) = edge {
        b.run("hf_edge", Params::new().u(0, w).u(1, h).f(2, thr), n, &[(F0, t), (F1, &mask)]);
    }
    let k = amount / crate::detail_sharpen::STEPS as f32 * crate::detail_sharpen::HALO_FREE_GAIN;
    let [a, bb, response, factor] = noise.unwrap_or([0.0; 4]);
    let step_p = Params::new().u(0, w).u(1, h).f(2, k).f(3, kappa).u(4, noise.is_some() as usize).f(5, a).f(6, bb).f(7, response).f(8, factor).u(9, edge.is_some() as usize);
    let (mut cur, mut next) = (t.clone(), other);
    for _ in 0..crate::detail_sharpen::STEPS {
        b.copy(&cur, 0, &base, 0, bytes);
        for _ in 0..3 {
            crate::look_chain::boxes(&mut b, &mut base, &mut tmp, w, h, 1, r, 0.0);
        }
        b.run("hf_step", step_p, n, &[(F0, &cur), (F1, &base), (F2, &lo), (F3, &hi), (F4, &mask), (F5, &next)]);
        std::mem::swap(&mut cur, &mut next);
    }
    if crate::detail_sharpen::STEPS % 2 == 1 {
        b.copy(&cur, 0, t, 0, bytes);
    }
    b.submit();
}

/// [`crate::defringe::apply`] on the resident 16-bit image (packed two values per word), in place.
/// `float`: the image holds extended floats (3 per pixel, `defringe::wide`), else 16-bit packed values.
pub(crate) fn defringe(res: &Resident, image: &wgpu::Buffer, w: usize, h: usize, plan: &crate::defringe::Plan, float: bool) {
    let _t = pools::gpu_timing::Span::start("look chain defringe");
    let n = w * h;
    let bytes = n as u64 * 4;
    let [packed, member, row_max, row_min, row_sum] = ["defringe packed", "defringe membership", "defringe row max", "defringe row min", "defringe row sum"].map(|l| res.buffer(l, bytes));
    let mut p = Params::new().u(0, w).u(1, h).u(2, plan.r).u(3, plan.r2).f(11, plan.t0).f(12, plan.t1).f(13, plan.norm);
    let bands = plan.bands();
    p = p.u(4, bands.len());
    for (k, [lo, hi, s]) in bands.into_iter().enumerate().take(2) {
        p = p.f(5 + 3 * k, lo).f(6 + 3 * k, hi).f(7 + 3 * k, s);
    }
    let mut b = res.batch();
    if float {
        b.run("df_pack_f32", p, n, &[(F7, image), (F1, &packed), (F2, &member)]);
    } else {
        b.run("df_pack", p, n, &[(U0, image), (F1, &packed), (F2, &member)]);
    }
    b.run_2d("df_run_h", p, w, h, &[(F1, &packed), (F3, &row_max), (F4, &row_min)]);
    b.run_2d("df_sum_h", p, w, h, &[(F2, &member), (F5, &row_sum)]);
    if float {
        b.run("df_apply_f32", p, n, &[(F7, image), (F1, &packed), (F3, &row_max), (F4, &row_min), (F5, &row_sum)]);
    } else {
        b.run("df_apply_u16", p, n.div_ceil(2), &[(U0, image), (F1, &packed), (F3, &row_max), (F4, &row_min), (F5, &row_sum)]);
    }
    b.submit();
}
