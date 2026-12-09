//! Remove lens blur ("Objektiv-Unschärfe entfernen" in the Sharpen section, 1.8): a deconvolution of the slight
//! blur every lens and the anti-aliasing filter leave, instead of only raising edge contrast.
//!
//! The blur is modelled as the look stage blur of radius one output pixel (three box passes, σ ≈ 1.4 px). It is
//! undone with a damped Van Cittert iteration, `x ← x + β·c·shrink(y − B·x)`: each step adds back what the blurred
//! estimate still misses of the photo. Three guards from the halo-free sharpening ([`crate::detail_sharpen`]) keep it
//! clean:
//! - the conductance `c` (Perona–Malik, falling with the local gradient) slows it down at hard edges;
//! - every step is limited to the range of the neighbourhood of the photo (radius 2), so no bright or dark rim can
//!   form next to an edge;
//! - the residual goes through a non-negative garrote at the photo's own noise level ([`crate::detail_sharpen::NoiseLevel`]), with the
//!   noise threshold of the Sharpen section (at 0 the automatic level), so noise is not pulled up.
//!
//! Idea after the "lens deblur" presets of darktable's "diffuse or sharpen" (src/iop/diffuse.c, GPL-3.0-or-later,
//! © Aurélien Pierre and the darktable developers): deblurring as reversed diffusion with a variance limit. Own,
//! reduced form (Van Cittert steps with the look stage blur), not a port.

use rayon::prelude::*;

use crate::detail_sharpen::{Blur, NoiseLevel, NOISE_AUTO, NOISE_MAX};

/// Number of iterations (tuned: more steps add little and cost time).
pub(crate) const STEPS: usize = 8;
/// Step size at amount 1.
pub(crate) const BETA: f32 = 1.0;
/// Factor on the noise threshold of the Sharpen section (tuned: noise in flat areas rises by < 10 %).
pub(crate) const NOISE_STRICT: f32 = 1.5;

/// Parameters from the settings; `scale` = full image pixels per output pixel.
#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub amount: f32,
    pub noise: f32,
    /// blur radius of the lens in output pixels
    pub radius: f32,
}

impl Params {
    pub fn from_settings(s: &crate::Settings, scale: f32) -> Self {
        let noise = if s.sharpen_noise > 0.0 { s.sharpen_noise.min(NOISE_MAX) } else { NOISE_AUTO };
        Params { amount: s.lens_deblur.clamp(0.0, 1.0), noise, radius: 1.0 / scale.max(1.0) }
    }

    /// Visible only from ≈ half an output pixel on, as the sharpening (in a strongly reduced preview the lens blur is
    /// below one pixel).
    pub fn active(&self) -> bool {
        self.amount > 0.0 && self.radius >= 0.45
    }
}

/// Hard reach (pixels) of the deblurring: [`STEPS`] steps of the 7-tap blur plus the gradient, and the range of radius 2.
pub fn support(p: &Params) -> usize {
    if !p.active() {
        return 0;
    }
    STEPS * 4 + 2
}

/// Deblurs the luminance `t` (0 … 1) in place.
pub fn apply(t: &mut [f32], w: usize, h: usize, p: Params, blur: Blur) {
    if !p.active() || w < 4 || h < 4 {
        return;
    }
    let r = 1usize;
    let y = t.to_vec();
    let (lo, hi) = crate::detail_sharpen::min_max(&y, w, h, r + 1);
    let kappa = crate::detail_sharpen::gradient_scale(&y, w, h);
    // deconvolution lifts noise more than one sharpening step: a stricter threshold at the same setting
    let noise = NoiseLevel::measure(&y, w, h, r, blur, 1.0);
    let k_noise = p.noise * NOISE_STRICT;
    // below one output pixel the model blur is narrower: weaker steps
    let beta = BETA * p.amount * p.radius.min(1.0);
    let mut cur = t.to_vec();
    let mut tmp = vec![0f32; w * h];
    for _ in 0..STEPS {
        // the model blur (three box passes of radius 1 = the 7-tap kernel 1 3 6 7 6 3 1 / 27), horizontal ...
        tmp.par_chunks_mut(w).zip(cur.par_chunks(w)).for_each(|(o, row)| {
            for (x, v) in o.iter_mut().enumerate() {
                *v = taps(|k| row[(x as isize + k).clamp(0, w as isize - 1) as usize]);
            }
        });
        // ... then vertical, fused with the update of each row
        t.par_chunks_mut(w).enumerate().for_each(|(yy, out)| {
            let row = |k: isize| (yy as isize + k).clamp(0, h as isize - 1) as usize * w;
            let rows = [row(-3), row(-2), row(-1), row(0), row(1), row(2), row(3)];
            let (up, down) = (row(-1), row(1));
            for x in 0..w {
                let i = rows[3] + x;
                let b = taps(|k| tmp[rows[(k + 3) as usize] + x]);
                let gx = cur[rows[3] + (x + 1).min(w - 1)] - cur[rows[3] + x.saturating_sub(1)];
                let gy = cur[down + x] - cur[up + x];
                let c = 1.0 / (1.0 + (gx * gx + gy * gy) / (kappa * kappa));
                let res = garrote(y[i] - b, k_noise * noise.sigma(y[i]));
                out[x] = (cur[i] + beta * (0.7 + 0.3 * c) * res).clamp(lo[i], hi[i]);
            }
        });
        cur.copy_from_slice(t);
    }
}

/// The 7-tap kernel of three box passes of radius 1, over offsets −3 … 3.
#[inline(always)]
fn taps(at: impl Fn(isize) -> f32) -> f32 {
    (at(-3) + at(3) + 3.0 * (at(-2) + at(2)) + 6.0 * (at(-1) + at(1)) + 7.0 * at(0)) * (1.0 / 27.0)
}

/// Non-negative garrote: small (noise) values go to 0, large ones (edges, detail) stay almost whole, `d − T²/d`.
fn garrote(d: f32, thr: f32) -> f32 {
    if d.abs() <= thr {
        0.0
    } else {
        d - thr * thr / d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box3(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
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
            for y in 0..h {
                for x in 0..w {
                    let mut s = 0.0;
                    for k in -(r as isize)..=(r as isize) {
                        s += b[(y as isize + k).clamp(0, h as isize - 1) as usize * w + x];
                    }
                    a[y * w + x] = s / (2 * r + 1) as f32;
                }
            }
        }
        a
    }

    fn noisy(w: usize, h: usize, sigma: f32) -> Vec<f32> {
        let mut state = 777u32;
        let mut rnd = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as f32 / u32::MAX as f32 - 0.5
        };
        (0..w * h).map(|_| sigma * (rnd() + rnd() + rnd() + rnd()) * 3f32.sqrt()).collect()
    }

    fn params(amount: f32) -> Params {
        Params { amount, noise: NOISE_AUTO, radius: 1.0 }
    }

    /// A lens-blurred edge with noise: the edge gets steeper, no value leaves the range of the photo (no rims), and
    /// the noise in the flat area is not pulled up.
    #[test]
    fn edges_sharper_without_rims_noise_kept() {
        let (w, h) = (128, 96);
        let step: Vec<f32> = (0..w * h).map(|i| if i % w < 64 { 0.3 } else { 0.7 }).collect();
        let blurred = box3(&step, w, h, 1);
        let n = noisy(w, h, 0.004);
        let src: Vec<f32> = blurred.iter().zip(&n).map(|(a, b)| a + b).collect();
        let mut out = src.clone();
        apply(&mut out, w, h, params(1.0), box3);
        let slope = |v: &[f32]| (8..h - 8).map(|y| v[y * w + 64] - v[y * w + 63]).sum::<f32>() / (h - 16) as f32;
        assert!(slope(&out) > slope(&src) * 1.25, "edge: {} → {}", slope(&src), slope(&out));
        let (mn, mx) = (out.iter().copied().fold(1.0, f32::min), out.iter().copied().fold(0.0, f32::max));
        let (smn, smx) = (src.iter().copied().fold(1.0, f32::min), src.iter().copied().fold(0.0, f32::max));
        assert!(mn >= smn - 1e-6 && mx <= smx + 1e-6, "no rims: {mn} {mx} vs {smn} {smx}");
        let std = |v: &[f32]| {
            let pts: Vec<f32> = (8..h - 8).flat_map(|y| (8..48).map(move |x| (x, y))).map(|(x, y)| v[y * w + x]).collect();
            let m = pts.iter().sum::<f32>() / pts.len() as f32;
            (pts.iter().map(|p| (p - m).powi(2)).sum::<f32>() / pts.len() as f32).sqrt()
        };
        assert!(std(&out) < std(&src) * 1.1, "noise: {} → {}", std(&src), std(&out));
    }

    #[test]
    fn inactive_by_default_and_in_small_previews() {
        let s = crate::Settings::default();
        assert!(!Params::from_settings(&s, 1.0).active());
        let s = crate::Settings { lens_deblur: 0.5, ..s };
        assert!(Params::from_settings(&s, 1.0).active());
        assert!(!Params::from_settings(&s, 4.0).active());
        let mut v = vec![0.5f32; 64];
        apply(&mut v, 8, 8, Params::from_settings(&crate::Settings::default(), 1.0), box3);
        assert!(v.iter().all(|&x| x == 0.5));
    }
}
