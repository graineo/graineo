//! Sharpening of the look stage ("Sharpen" section, detail graph): the classic unsharp mask, a halo-free method and a
//! noise threshold per detail size (1.8).
//!
//! - **Classic** is the unsharp mask with edge mask that has always run here; without the noise threshold it runs
//!   exactly as before (same operations in the same order), so old edits stay bit-identical.
//! - **Halo-free** sharpens by running a diffusion backwards: in a few small steps the high-frequency part is added
//!   back, weighted by a conductance that falls with the local gradient, and every step is limited to the range of the
//!   neighbourhood of the unsharpened image. Bright and dark rims next to edges (halos) cannot form, because no pixel
//!   leaves the range its neighbours span. Idea after the "diffuse or sharpen" module of darktable
//!   (src/iop/diffuse.c, GPL-3.0-or-later, © Aurélien Pierre and the darktable developers): sharpening as reversed
//!   anisotropic diffusion with a variance limit. This is a reduced form (one isotropic order, conductance after
//!   Perona–Malik, the variance limit as a min/max clamp), not a port of that module.
//! - **Noise threshold** sharpens only what lies above the noise of the photo at that detail size: the detail layer is
//!   soft-thresholded, `sign(d)·max(|d| − T, 0)`, with `T` = factor × noise of the layer at the local brightness.
//!   The soft threshold follows the wavelet threshold of darktable's "equalizer"/atrous module (src/iop/atrous.c,
//!   GPL-3.0-or-later). The noise comes from the photo itself: the signal-dependent model `var = a·Y + b` of
//!   [`crate::lift::noise_model`], measured on the image in front of the sharpening (so it follows camera, ISO and
//!   every earlier step, also the noise reduction), scaled to the detail size by the response of the same blur to
//!   white noise.
//! - The noise model and the conductance scale of the halo-free method are measured once on the whole photo and
//!   carried to the scale of each rendering ([`crate::detail_stats`]), so preview, crops and export share them.

use rayon::prelude::*;

/// Sharpening method; stored only when it differs from [`Method::Classic`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    #[default]
    Classic,
    HaloFree,
}

impl Method {
    pub fn is_classic(&self) -> bool {
        *self == Method::Classic
    }
}

/// Highest noise threshold factor (slider "Rauschschwelle" 0 … 300 %).
pub const NOISE_MAX: f32 = 3.0;
/// "Auto": the threshold at the photo's own noise level, the initial value of new edits.
pub const NOISE_AUTO: f32 = 1.0;

/// Blur used by the look stage (box blur three times), passed in so both look paths share it.
pub type Blur = fn(&[f32], usize, usize, usize) -> Vec<f32>;

/// Parameters of one sharpening pass (from [`crate::Settings`]; radius already in output pixels).
#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub amount: f32,
    pub radius: f32,
    pub mask: f32,
    pub method: Method,
    pub noise: f32,
    /// Full image pixels per output pixel (for the statistics of [`crate::detail_stats`]).
    pub scale: f32,
}

impl Params {
    /// `scale`: full image pixels per output pixel. The full-size radius is rounded to whole pixels as the export
    /// always did (bit-identical); a reduced preview gets that radius scaled down, fractional, so it sharpens the same
    /// detail sizes as the export instead of at least one preview pixel.
    pub fn from_settings(s: &crate::Settings, scale: f32) -> Self {
        let full = s.sharpen_radius.clamp(0.5, 3.0).round().max(1.0);
        Params {
            amount: s.sharpen,
            radius: full / scale.max(1.0),
            mask: s.sharpen_mask,
            method: s.sharpen_method,
            noise: s.sharpen_noise.clamp(0.0, NOISE_MAX),
            scale: scale.max(1.0),
        }
    }

    /// Does this pass change anything? (Also in a reduced preview, with the scaled-down radius.)
    pub fn active(&self) -> bool {
        self.amount > 0.0 && self.radius > 0.0
    }

    /// Does this pass use image statistics (noise model, conductance scale)? See [`crate::detail_stats::needed`].
    pub fn uses_stats(&self) -> bool {
        self.active() && (self.noise > 0.0 || !self.method.is_classic())
    }
}

/// Sharpens the luminance `target` (0 … 1) in place. `stats`: the photo's statistics ([`crate::detail_stats`]);
/// `None` measures them on `target` itself.
pub fn apply(target: &mut [f32], w: usize, h: usize, p: Params, blur: Blur, stats: Option<crate::detail_stats::DetailStats>) {
    if !p.active() || w < 4 || h < 4 {
        return;
    }
    let k = Kernel::new(p.radius, blur);
    let amount = p.amount.clamp(0.0, 2.0) * 1.2;
    let edge = edge_weight(target, w, h, p.mask);
    let stats = p.uses_stats().then(|| stats.unwrap_or_else(|| crate::detail_stats::DetailStats::measure(target, w, h, p.scale)));
    let noise = stats.filter(|_| p.noise > 0.0).map(|st| NoiseLevel::from_model(st.noise_at(p.scale), &k, p.noise));
    match p.method {
        Method::Classic => {
            let base = k.blur(target, w, h);
            target.par_iter_mut().enumerate().for_each(|(i, t)| {
                let d = *t - base[i];
                let d = noise.as_ref().map_or(d, |n| n.shrink(d, *t));
                *t += amount * edge.as_ref().map_or(1.0, |e| e[i]) * d;
            });
        }
        // in a reduced preview the neighbourhood limit cannot be narrower than one preview pixel (several full
        // pixels), so the reversed diffusion would sharpen far more than the reduced export shows; there the halos it
        // prevents are below one pixel anyway, and the classic step with the scaled-down radius matches the export
        Method::HaloFree if matches!(k, Kernel::Fraction(_)) => {
            let base = k.blur(target, w, h);
            let (lo, hi) = min_max(target, w, h, 1);
            target.par_iter_mut().enumerate().for_each(|(i, t)| {
                let d = *t - base[i];
                let d = noise.as_ref().map_or(d, |n| n.shrink(d, *t));
                *t = (*t + amount * edge.as_ref().map_or(1.0, |e| e[i]) * d).clamp(lo[i], hi[i]);
            });
        }
        Method::HaloFree => {
            let kappa = stats.map_or(0.01, |st| st.kappa_at(p.scale));
            halo_free(target, w, h, &k, amount, kappa, edge.as_deref(), noise.as_ref())
        }
    }
}

/// The grey picture of the sharpening while "Maskieren" or "Rauschschwelle" is dragged with ⌥ ([`crate::reveal`]),
/// one value 0 … 1 per pixel of the luminance `target` in front of the sharpening:
/// - [`Reveal::SharpenMask`](crate::reveal::Reveal::SharpenMask): the edge mask, white = sharpened fully (all white
///   without masking);
/// - [`Reveal::NoiseThreshold`](crate::reveal::Reveal::NoiseThreshold): how far the detail lies above the threshold,
///   white = clearly above (sharpened), black = within the noise (left alone). The ramp is half a noise σ wide, so at
///   threshold 0 nearly everything (also the noise) shows white.
///
/// Also at amount 0: the picture shows where the sharpening would act. `None` for any other picture.
pub fn reveal(target: &[f32], w: usize, h: usize, p: Params, blur: Blur, stats: Option<crate::detail_stats::DetailStats>, kind: crate::reveal::Reveal) -> Option<Vec<f32>> {
    use crate::reveal::Reveal;
    if w < 4 || h < 4 {
        return None;
    }
    match kind {
        Reveal::SharpenMask => Some(edge_weight(target, w, h, p.mask).unwrap_or_else(|| vec![1.0; w * h])),
        Reveal::NoiseThreshold => {
            let k = Kernel::new(p.radius, blur);
            let st = stats.unwrap_or_else(|| crate::detail_stats::DetailStats::measure(target, w, h, p.scale));
            let noise = NoiseLevel::from_model(st.noise_at(p.scale), &k, p.noise);
            let base = k.blur(target, w, h);
            Some(
                target
                    .par_iter()
                    .zip(base.par_iter())
                    .map(|(&t, &b)| {
                        let sigma = noise.sigma(t);
                        (((t - b).abs() - p.noise * sigma) / (0.5 * sigma).max(1e-4)).clamp(0.0, 1.0)
                    })
                    .collect(),
            )
        }
        _ => None,
    }
}

/// The detail blur of one pass: the look stage blur for whole radii (the export, bit-identical), three passes of a
/// box with fractional radius for a reduced preview.
#[derive(Clone, Copy)]
pub(crate) enum Kernel {
    Whole(usize, Blur),
    Fraction(f32),
}

impl Kernel {
    pub(crate) fn new(radius: f32, blur: Blur) -> Self {
        let r = radius.round();
        if (radius - r).abs() < 1e-4 && r >= 1.0 {
            Kernel::Whole(r as usize, blur)
        } else {
            Kernel::Fraction(radius.max(0.0))
        }
    }

    pub(crate) fn blur(&self, t: &[f32], w: usize, h: usize) -> Vec<f32> {
        match *self {
            Kernel::Whole(r, blur) => blur(t, w, h, r),
            Kernel::Fraction(r) => box3_fraction(t, w, h, r),
        }
    }


    /// Radius of the neighbourhood range of the halo-free limit: one pixel wider than the blur (at full size r + 1;
    /// scaled down in the preview, at least one pixel).
    pub(crate) fn range_radius(&self) -> usize {
        match *self {
            Kernel::Whole(r, _) => r + 1,
            Kernel::Fraction(r) => ((r * 2.0).round() as usize).max(1),
        }
    }

    /// Pixels at the edge of the white-noise field left out of the response measurement.
    fn margin(&self) -> usize {
        match *self {
            Kernel::Whole(r, _) => 3 * r + 2,
            Kernel::Fraction(r) => 3 * (r.ceil() as usize + 1) + 2,
        }
    }
}

/// Whole taps `n` and edge weight `a` of a box with fractional radius `r`: the weight is chosen so the box has the
/// variance of a continuous box of that radius, r(r + 1)/3 (exact for whole radii, where a = 0), so the blur scales
/// with the image (a quarter-size image with a quarter radius blurs alike).
pub(crate) fn fractional_taps(r: f32) -> (isize, f64) {
    let r = r.max(0.0) as f64;
    let n = r.floor();
    let v = r * (r + 1.0) / 3.0;
    let s = n * (n + 1.0) * (2.0 * n + 1.0) / 3.0;
    let a = ((v * (2.0 * n + 1.0) - s) / (2.0 * (n + 1.0).powi(2) - 2.0 * v)).clamp(0.0, 1.0);
    (n as isize, a)
}

/// Three passes of a box with fractional radius `r` = n + a (taps −n … n whole, ±(n + 1) with weight a, see
/// [`fractional_taps`]), separable, edges replicated, f64 running sums.
pub(crate) fn box3_fraction(src: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    let (n, a) = fractional_taps(r);
    let norm = (2 * n + 1) as f64 + 2.0 * a;
    let line = |get: &dyn Fn(isize) -> f64, len: usize, out: &mut dyn FnMut(usize, f32)| {
        let mut sum: f64 = (-n..=n).map(get).sum();
        for x in 0..len as isize {
            let edge = if a > 0.0 { a * (get(x - n - 1) + get(x + n + 1)) } else { 0.0 };
            out(x as usize, ((sum + edge) / norm) as f32);
            sum += get(x + n + 1) - get(x - n);
        }
    };
    let mut cur = src.to_vec();
    let mut tmp = vec![0f32; w * h];
    if w == 0 || h == 0 {
        return cur;
    }
    for _ in 0..3 {
        tmp.par_chunks_mut(w).zip(cur.par_chunks(w)).for_each(|(o, row)| {
            line(&|x| row[x.clamp(0, w as isize - 1) as usize] as f64, w, &mut |x, v| o[x] = v);
        });
        let cols: Vec<Vec<f32>> = (0..w)
            .into_par_iter()
            .map(|x| {
                let mut col = vec![0f32; h];
                line(&|y| tmp[y.clamp(0, h as isize - 1) as usize * w + x] as f64, h, &mut |y, v| col[y] = v);
                col
            })
            .collect();
        for (x, col) in cols.into_iter().enumerate() {
            for (y, v) in col.into_iter().enumerate() {
                cur[y * w + x] = v;
            }
        }
    }
    cur
}

/// Edge mask of the classic method (gradient magnitude, ramp at `mask · 0.08`); `None` without masking.
fn edge_weight(t: &[f32], w: usize, h: usize, mask: f32) -> Option<Vec<f32>> {
    let mask = mask.clamp(0.0, 1.0);
    if mask <= 0.0 {
        return None;
    }
    let thr = mask * 0.08;
    Some(
        (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let at = |xx: usize, yy: usize| t[yy * w + xx];
                let gx = at((x + 1).min(w - 1), y) - at(x.saturating_sub(1), y);
                let gy = at(x, (y + 1).min(h - 1)) - at(x, y.saturating_sub(1));
                let e = (gx * gx + gy * gy).sqrt();
                ((e - thr * 0.5) / thr.max(1e-4)).clamp(0.0, 1.0)
            })
            .collect(),
    )
}

/// Strength of the halo-free method relative to the classic one at the same amount (1.8, tuned on a Bayer and a
/// Foveon photo: mean change against the unsharpened image within −11 … +18 % of the classic method). Each step is
/// limited to the range of the neighbourhood of radius r + 1 (one pixel wider than the blur): wide enough for the
/// edge to steepen, too narrow for a visible rim.
pub(crate) const HALO_FREE_GAIN: f32 = 2.2;

/// Number of diffusion steps of the halo-free method.
pub(crate) const STEPS: usize = 4;

/// Halo-free sharpening: reversed diffusion in [`STEPS`] steps, each limited to the neighbourhood range of the
/// unsharpened image (see the module text).
#[allow(clippy::too_many_arguments)]
fn halo_free(t: &mut [f32], w: usize, h: usize, kernel: &Kernel, amount: f32, kappa: f32, edge: Option<&[f32]>, noise: Option<&NoiseLevel>) {
    // range of the neighbourhood (radius r + 1) of the original: the variance limit
    let (lo, hi) = min_max(t, w, h, kernel.range_radius());
    // conductance scale `kappa` (median gradient × 4 of the photo, [`gradient_scale`]): gradients far above the
    // median are edges, the step there is small
    let k = amount / STEPS as f32 * HALO_FREE_GAIN;
    for _ in 0..STEPS {
        let base = kernel.blur(t, w, h);
        let cur = t.to_vec();
        t.par_iter_mut().enumerate().for_each(|(i, v)| {
            let (x, y) = (i % w, i / w);
            let at = |xx: usize, yy: usize| cur[yy * w + xx];
            let gx = at((x + 1).min(w - 1), y) - at(x.saturating_sub(1), y);
            let gy = at(x, (y + 1).min(h - 1)) - at(x, y.saturating_sub(1));
            let c = 1.0 / (1.0 + (gx * gx + gy * gy) / (kappa * kappa));
            let d = cur[i] - base[i];
            let d = noise.map_or(d, |n| n.shrink(d, cur[i]));
            let m = edge.map_or(1.0, |e| e[i]);
            *v = (cur[i] + k * m * (0.35 + 0.65 * c) * d).clamp(lo[i], hi[i]);
        });
    }
}

/// Median gradient magnitude × 4 (at least 0.01): the scale of the conductance.
pub(crate) fn gradient_scale(t: &[f32], w: usize, h: usize) -> f32 {
    let step = gradient_step(w * h);
    let g: Vec<f32> = (0..w * h)
        .step_by(step)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let gx = t[y * w + (x + 1).min(w - 1)] - t[y * w + x.saturating_sub(1)];
            let gy = t[(y + 1).min(h - 1) * w + x] - t[y.saturating_sub(1) * w + x];
            (gx * gx + gy * gy).sqrt()
        })
        .collect();
    gradient_scale_from(g)
}

/// Pixels between two samples of [`gradient_scale`].
pub(crate) fn gradient_step(pixels: usize) -> usize {
    (pixels / 20_000).max(1)
}

/// [`gradient_scale`] from its sampled gradient magnitudes.
pub(crate) fn gradient_scale_from(mut g: Vec<f32>) -> f32 {
    if g.is_empty() {
        return 0.01;
    }
    let mid = g.len() / 2;
    let (_, m, _) = g.select_nth_unstable_by(mid, f32::total_cmp);
    (*m * 4.0).max(0.01)
}

/// Minimum and maximum over the square neighbourhood of radius `r` (separable).
pub(crate) fn min_max(t: &[f32], w: usize, h: usize, r: usize) -> (Vec<f32>, Vec<f32>) {
    let pass = |src: &[f32], f: fn(f32, f32) -> f32| -> Vec<f32> {
        // horizontal, then vertical
        let mut a = vec![0f32; w * h];
        a.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let (x0, x1) = (x.saturating_sub(r), (x + r).min(w - 1));
                *o = src[y * w + x0..=y * w + x1].iter().copied().reduce(f).unwrap_or(0.0);
            }
        });
        let mut b = vec![0f32; w * h];
        b.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let (y0, y1) = (y.saturating_sub(r), (y + r).min(h - 1));
            for (x, o) in row.iter_mut().enumerate() {
                *o = (y0..=y1).map(|yy| a[yy * w + x]).reduce(f).unwrap_or(0.0);
            }
        });
        b
    };
    (pass(t, f32::min), pass(t, f32::max))
}

/// Noise of the detail layer at one detail size: `σ_d(Y) = response · sqrt(a·Y + b)`, threshold = factor × σ_d.
#[derive(Debug, Clone, Copy)]
pub struct NoiseLevel {
    a: f32,
    b: f32,
    response: f32,
    factor: f32,
}

impl NoiseLevel {
    /// Measures the model on `t` and the response of the detail layer (`x − blur(x, r)`) to white noise.
    pub fn measure(t: &[f32], w: usize, h: usize, r: usize, blur: Blur, factor: f32) -> Self {
        Self::measure_kernel(t, w, h, &Kernel::Whole(r, blur), factor)
    }

    /// As [`Self::measure`], for a whole or fractional detail blur.
    pub(crate) fn measure_kernel(t: &[f32], w: usize, h: usize, kernel: &Kernel, factor: f32) -> Self {
        let (a, b) = crate::lift::noise_model(t, w, h);
        // without a usable model (tiny image) the fallback (0, 1) would mean σ = 1: no threshold instead
        let (a, b) = if a == 0.0 && b == 1.0 { (0.0, 0.0) } else { (a, b) };
        Self::from_model((a, b), kernel, factor)
    }

    /// From a known noise model `var = a·Y + b` (e.g. [`crate::detail_stats::DetailStats::noise_at`]).
    pub(crate) fn from_model((a, b): (f32, f32), kernel: &Kernel, factor: f32) -> Self {
        NoiseLevel { a, b, response: kernel_response(kernel), factor }
    }

    /// The model `[a, b, response, factor]` (for the GPU version of the threshold).
    pub(crate) fn model(&self) -> [f32; 4] {
        [self.a, self.b, self.response, self.factor]
    }

    /// Noise σ of the detail layer at brightness `y`.
    pub fn sigma(&self, y: f32) -> f32 {
        self.response * (self.a * y.max(0.0) + self.b).max(0.0).sqrt()
    }

    /// Soft threshold of one detail value at brightness `y`.
    pub fn shrink(&self, d: f32, y: f32) -> f32 {
        let thr = self.factor * self.sigma(y);
        d.signum() * (d.abs() - thr).max(0.0)
    }
}

/// Hard reach (pixels) of a sharpening pass `p`: how far a pixel of the result can depend on the input (the halo-free
/// method: [`STEPS`] blurs of three box passes plus the gradient, and the neighbourhood range; the edge mask one pixel).
pub fn support(p: &Params) -> usize {
    if !p.active() {
        return 0;
    }
    let r = p.radius.ceil().max(1.0) as usize;
    STEPS * (3 * (r + 1) + 1) + r + 3
}

/// Reach of the sharpening at `radius` pixels: the coarsest period (pixels) at which it still adds at least half of
/// its strongest boost (classic unsharp mask: the detail against a box blur applied three times). With
/// [`crate::local_contrast::texture_reach`] it places texture and sharpening on one scale (detail graph).
pub fn reach(radius: f32) -> f32 {
    let n = 2.0 * radius.max(0.5).round().max(1.0) + 1.0;
    let boost = |f: f32| {
        let s = (std::f32::consts::PI * f).sin();
        let b = if s.abs() < 1e-6 { 1.0 } else { (std::f32::consts::PI * f * n).sin() / (n * s) };
        1.0 - b * b * b
    };
    half_reach(&boost)
}

/// Coarsest period (pixels, 2 … 1024, log steps) at which `boost(frequency in cycles per pixel)` is still at least half
/// of its maximum over that range.
pub fn half_reach(boost: &dyn Fn(f32) -> f32) -> f32 {
    const STEPS: usize = 400;
    let period = |i: usize| 2.0f32 * 512.0f32.powf(i as f32 / STEPS as f32);
    let v: Vec<f32> = (0..=STEPS).map(|i| boost(1.0 / period(i))).collect();
    let max = v.iter().cloned().fold(0.0f32, f32::max);
    let mut reach = period(0);
    for i in 0..STEPS {
        if v[i] >= max / 2.0 && v[i + 1] < max / 2.0 {
            let t = (v[i] - max / 2.0) / (v[i] - v[i + 1]);
            reach = (period(i).ln() + t * (period(i + 1).ln() - period(i).ln())).exp();
        }
    }
    reach
}

/// σ of `x − blur(x, r)` for white noise of σ = 1: the share of pixel noise in the detail layer of radius `r`.
/// Measured once per radius on a fixed pseudo-random field (deterministic, a few ms).
pub fn detail_response(r: usize, blur: Blur) -> f32 {
    kernel_response(&Kernel::Whole(r, blur))
}

fn kernel_response(kernel: &Kernel) -> f32 {
    const N: usize = 96;
    let mut state = 0x9e37_79b9_u32;
    let field: Vec<f32> = (0..N * N)
        .map(|_| {
            // sum of four uniforms, normalised to σ = 1
            let mut s = 0f32;
            for _ in 0..4 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                s += state as f32 / u32::MAX as f32 - 0.5;
            }
            s * (3.0f32).sqrt()
        })
        .collect();
    let base = kernel.blur(&field, N, N);
    // inner region only (edge replication would bias it)
    let m = kernel.margin();
    let (mut s, mut s2, mut n) = (0f64, 0f64, 0f64);
    let (mut f1, mut f2) = (0f64, 0f64);
    for y in m..N - m {
        for x in m..N - m {
            let i = y * N + x;
            let d = (field[i] - base[i]) as f64;
            s += d;
            s2 += d * d;
            f1 += field[i] as f64;
            f2 += (field[i] as f64).powi(2);
            n += 1.0;
        }
    }
    let var_d = s2 / n - (s / n).powi(2);
    let var_f = f2 / n - (f1 / n).powi(2);
    (var_d / var_f.max(1e-12)).sqrt() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box3(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
        // the look stage blur is private there; a plain three-pass box blur with edge replication
        let mut a = src.to_vec();
        for _ in 0..3 {
            let mut b = vec![0f32; w * h];
            for y in 0..h {
                for x in 0..w {
                    let mut s = 0.0;
                    for k in -(r as isize)..=(r as isize) {
                        s += a[y * w + (x as isize + k).clamp(0, w as isize - 1) as usize];
                    }
                    b[y * w + x] = s / (2 * r + 1) as f32;
                }
            }
            let mut c = vec![0f32; w * h];
            for y in 0..h {
                for x in 0..w {
                    let mut s = 0.0;
                    for k in -(r as isize)..=(r as isize) {
                        s += b[(y as isize + k).clamp(0, h as isize - 1) as usize * w + x];
                    }
                    c[y * w + x] = s / (2 * r + 1) as f32;
                }
            }
            a = c;
        }
        a
    }

    fn step_edge(w: usize, h: usize) -> Vec<f32> {
        // soft step 0.3 → 0.7 (a slightly blurred edge, as in a photo)
        (0..w * h).map(|i| if i % w < w / 2 { 0.3 } else { 0.7 }).collect::<Vec<_>>()
    }

    /// Mean of `f × f` blocks.
    fn shrink(t: &[f32], w: usize, h: usize, f: usize) -> (Vec<f32>, usize, usize) {
        let (sw, sh) = (w / f, h / f);
        let v = (0..sw * sh)
            .map(|i| {
                let (x, y) = (i % sw * f, i / sw * f);
                (0..f * f).map(|k| t[(y + k / f) * w + x + k % f]).sum::<f32>() / (f * f) as f32
            })
            .collect();
        (v, sw, sh)
    }

    /// Scale-true preview: sharpening the reduced image with the scaled-down radius comes much closer to the reduced
    /// export than the radius clamped to one preview pixel did, for both methods; the export path is unchanged.
    #[test]
    fn preview_matches_reduced_export() {
        let (w, h, f) = (256, 256, 4);
        // soft detail at several sizes (texture a few full pixels wide, as in a photo)
        let full: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                0.5 + 0.12 * (x * 0.31).sin() * (y * 0.23).cos() + 0.08 * (x * 0.9 + y * 0.7).sin() + if x > 128.0 { 0.15 } else { 0.0 }
            })
            .collect();
        let (small, sw, sh) = shrink(&full, w, h, f);
        for method in [Method::Classic, Method::HaloFree] {
            let s = crate::Settings { sharpen: 1.0, sharpen_radius: 1.0, sharpen_mask: 0.0, sharpen_method: method, sharpen_noise: 0.0, ..crate::Settings::default() };
            let mut exp = full.clone();
            apply(&mut exp, w, h, Params::from_settings(&s, 1.0), box3, None);
            let (want, ..) = shrink(&exp, w, h, f);
            let mut prev = small.clone();
            let p = Params::from_settings(&s, f as f32);
            assert!((p.radius - 0.25).abs() < 1e-6 && p.active());
            apply(&mut prev, sw, sh, p, box3, None);
            let mut old = small.clone();
            apply(&mut old, sw, sh, Params { radius: 1.0, ..p }, box3, None);
            let err = |v: &[f32]| (v.iter().zip(&want).map(|(a, b)| ((a - b) as f64).powi(2)).sum::<f64>() / v.len() as f64).sqrt();
            let (e_new, e_old, e_none) = (err(&prev), err(&old), err(&small));
            assert!(e_new < 0.5 * e_old, "{method:?}: preview {e_new:.5} vs clamped {e_old:.5} vs none {e_none:.5}");
            assert!(e_new <= e_none + 1e-6, "{method:?}: preview {e_new:.5} vs unsharpened {e_none:.5}");
        }
        // full size: whole radii through the look blur, as before
        let s = crate::Settings { sharpen: 1.0, sharpen_radius: 1.4, ..crate::Settings::default() };
        assert!(matches!(Kernel::new(Params::from_settings(&s, 1.0).radius, box3), Kernel::Whole(1, _)));
    }

    /// The fractional box equals the whole box at whole radii and the identity at 0.
    #[test]
    fn fractional_box_matches_whole_box() {
        let (w, h) = (37, 23);
        let t: Vec<f32> = (0..w * h).map(|i| ((i * 7919) % 101) as f32 / 101.0).collect();
        for r in [1usize, 2] {
            let a = box3(&t, w, h, r);
            let b = box3_fraction(&t, w, h, r as f32);
            assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5));
        }
        assert_eq!(box3_fraction(&t, w, h, 0.0), t);
    }

    fn params(method: Method, noise: f32) -> Params {
        Params { amount: 1.0, radius: 2.0, mask: 0.0, method, noise, scale: 1.0 }
    }

    #[test]
    fn classic_overshoots_halo_free_does_not() {
        let (w, h) = (64, 16);
        let src = box3(&step_edge(w, h), w, h, 1);
        let mut classic = src.clone();
        apply(&mut classic, w, h, params(Method::Classic, 0.0), box3, None);
        let mut free = src.clone();
        apply(&mut free, w, h, params(Method::HaloFree, 0.0), box3, None);
        let (mn, mx) = (classic.iter().copied().fold(1.0, f32::min), classic.iter().copied().fold(0.0, f32::max));
        assert!(mn < 0.29 && mx > 0.71, "classic sharpening rings: {mn} {mx}");
        let (mn, mx) = (free.iter().copied().fold(1.0, f32::min), free.iter().copied().fold(0.0, f32::max));
        assert!(mn >= 0.3 - 1e-6 && mx <= 0.7 + 1e-6, "halo-free stays in range: {mn} {mx}");
        // and it does sharpen: the edge gets steeper
        let row = |v: &[f32]| v[8 * w + w / 2] - v[8 * w + w / 2 - 1];
        assert!(row(&free) > row(&src) * 1.2, "{} vs {}", row(&free), row(&src));
    }

    #[test]
    fn noise_threshold_spares_noise_keeps_edges() {
        let (w, h) = (128, 128);
        // flat grey with noise σ = 0.01 on the left, a strong edge on the right
        let mut state = 12345u32;
        let mut rnd = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as f32 / u32::MAX as f32 - 0.5
        };
        let src: Vec<f32> = (0..w * h)
            .map(|i| {
                let x = i % w;
                let base = if x < 96 { 0.5 } else { 0.8 };
                base + 0.01 * (rnd() + rnd() + rnd() + rnd()) * 3f32.sqrt()
            })
            .collect();
        let std = |v: &[f32]| {
            let pts: Vec<f32> = (0..h).flat_map(|y| (8..80).map(move |x| (x, y))).map(|(x, y)| v[y * w + x]).collect();
            let m = pts.iter().sum::<f32>() / pts.len() as f32;
            (pts.iter().map(|p| (p - m).powi(2)).sum::<f32>() / pts.len() as f32).sqrt()
        };
        let mut plain = src.clone();
        apply(&mut plain, w, h, params(Method::Classic, 0.0), box3, None);
        let mut thr = src.clone();
        apply(&mut thr, w, h, params(Method::Classic, 1.5), box3, None);
        let (s0, s1, s2) = (std(&src), std(&plain), std(&thr));
        assert!(s1 > s0 * 1.3, "plain sharpening amplifies noise: {s0} → {s1}");
        assert!(s2 < s0 * 1.12, "threshold keeps the noise: {s0} → {s2}");
        // the edge still gets sharpened
        let e = |v: &[f32]| v[64 * w + 96] - v[64 * w + 95];
        assert!(e(&thr) > e(&src) * 1.05, "{} vs {}", e(&thr), e(&src));
    }

    #[test]
    fn detail_response_falls_with_the_radius_and_is_below_one() {
        let r1 = detail_response(1, box3);
        let r3 = detail_response(3, box3);
        assert!(r1 > 0.6 && r1 < 1.0, "{r1}");
        assert!(r3 > r1 && r3 < 1.0, "a wider blur leaves more of the noise in the detail: {r1} {r3}");
    }

    #[test]
    fn inactive_and_defaults() {
        let s = crate::Settings::default();
        let p = Params::from_settings(&s, 1.0);
        assert!(!p.active() && p.method.is_classic() && p.noise == NOISE_AUTO);
        let mut v = vec![0.5f32; 64];
        apply(&mut v, 8, 8, p, box3, None);
        assert!(v.iter().all(|&x| x == 0.5));
    }
}
