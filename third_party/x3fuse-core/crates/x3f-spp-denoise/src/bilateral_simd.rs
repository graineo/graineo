//! graineo addition: the RGB bilateral filter of the SPP noise reduction for runs of pixels with the same radius.
//!
//! Two precisions ([`BilateralPrecision`]):
//! - **Exact:** four neighbouring output pixels in the lanes of one register (AArch64 NEON). Each lane walks its own
//!   window in the reference order with the reference arithmetic (distance in f64, the same fused multiply-adds, the
//!   same rounding trick for the table index, weights and sums in f32, invalid neighbours selected away instead of
//!   skipped), so every output value equals [`Window::filter`] bit for bit. Elsewhere the scalar reference runs.
//! - **Fast:** like Exact, but the distance in f32 and the table index by rounding to nearest (weight 0 outside the
//!   table). Not bit-exact; the fast way of computing (`SppEngine::Fast`) holds it to the visual criterion.
//!   Scalar f32 where NEON is missing.

use crate::wasm_fma::bilateral::Fma as _;
use super::pixmap::Window;

/// Arithmetic of the bilateral filter, chosen by the way of computing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BilateralPrecision {
    /// Bit-identical to the reference.
    #[default]
    Exact,
    /// Distances in f32 (visually identical, about twice as fast on the processor).
    Fast,
}

/// The rounding bias of the table index (added before the 1.5 · 2^52 rounding).
const INDEX_BIAS: u64 = 0x3e50_1b2b_29a4_692b;

impl Window<'_> {
    /// Filter the pixels `x0..x1` of row `y`, all with radius `r` and column skip `skip`, into `out` (the destination
    /// row; pixel `x` at `3 * x`).
    pub(super) fn filter_run(&self, y: u32, x0: u32, x1: u32, r: u32, skip: u32, precision: BilateralPrecision, out: &mut [f32]) {
        let mut x = x0;
        #[cfg(target_arch = "aarch64")]
        {
            // Groups of four pixels whose windows stay inside `source` (checked here, so the loads below need no
            // further bounds checks); others take the scalar way.
            if r >= 1 && x0 >= r && y >= r {
                let last_row = (y + r).min(self.height - 1) as usize;
                while x + 4 <= x1 {
                    let end = last_row * self.stride + 3 * (x as usize + 3 + r as usize) + 3;
                    if end > self.source.len() || out.len() < 3 * x as usize + 12 {
                        break;
                    }
                    // SAFETY: every read lies in rows y - r ..= last_row and columns x - r ..= x + 3 + r (checked
                    // above); the write covers out[3x .. 3x + 12] (checked above).
                    unsafe {
                        match precision {
                            BilateralPrecision::Exact => neon::filter4_exact(self, x, y, r, skip, out.as_mut_ptr().add(3 * x as usize)),
                            BilateralPrecision::Fast => neon::filter4_fast(self, x, y, r, skip, out.as_mut_ptr().add(3 * x as usize)),
                        }
                    }
                    x += 4;
                }
            }
        }
        while x < x1 {
            let value = match precision {
                BilateralPrecision::Exact => self.filter(x, y, r, skip),
                BilateralPrecision::Fast => self.filter_f32(x, y, r, skip),
            };
            out[3 * x as usize..3 * x as usize + 3].copy_from_slice(&value);
            x += 1;
        }
    }

    /// Scalar form of the fast arithmetic (one pixel), same window walk as [`Window::filter`].
    pub(super) fn filter_f32(&self, x: u32, y: u32, r: u32, skip: u32) -> [f32; 3] {
        let (source, stride) = (self.source, self.stride);
        let center = y as usize * stride + 3 * x as usize;
        let p: [f32; 3] = source[center..center + 3].try_into().unwrap();
        let first_row = y.wrapping_sub(r);
        let last_row = (y + r).min(self.height - 1);
        if first_row > last_row {
            return p;
        }
        let inv = self.inverse_variance(p).map(|v| v as f32);
        let bias = f64::from_bits(INDEX_BIAS) as f32;
        let span = (2 * r).wrapping_sub(skip);
        let mut half = r;
        let (mut sum, mut acc) = (0.0_f32, [0.0_f32; 3]);
        for yy in first_row..=last_row {
            let (left, right) = (x.wrapping_sub(half), x.wrapping_add(half));
            let mut xx = left;
            while xx <= right {
                let i = yy as usize * stride + 3 * xx as usize;
                let q: [f32; 3] = source[i..i + 3].try_into().unwrap();
                let d: [f32; 3] = std::array::from_fn(|c| q[c] - p[c]);
                let e = (d[0] * d[0]).fma(inv[0], inv[1] * (d[1] * d[1]));
                let e = (d[2] * d[2]).fma(inv[2], e);
                let index = (e + bias).round_ties_even();
                if (0.0..=2047.0).contains(&index) {
                    let weight = self.lut[index as usize];
                    sum += weight;
                    for c in 0..3 {
                        acc[c] = q[c].fma(weight, acc[c]);
                    }
                }
                xx += 1 + skip;
            }
            half = span.wrapping_sub(half);
        }
        if sum != 0.0 {
            acc.map(|a| a / sum)
        } else {
            p
        }
    }

    /// `scale / variance(p)` per channel in f64, the reference arithmetic.
    pub(super) fn inverse_variance(&self, p: [f32; 3]) -> [f64; 3] {
        let model = self.model;
        let pd = p.map(f64::from);
        std::array::from_fn(|c| self.scale / ((pd[c].abs() * model[1][c] + model[0][c]) + (model[2][c] * pd[c]) * pd[c]))
    }
}

#[cfg(target_arch = "aarch64")]
mod neon {
    use super::{Window, INDEX_BIAS};
    use std::arch::aarch64::*;

    /// Per-lane `scale / variance` of four centre values in f64 (low, high pair), the reference arithmetic.
    #[inline(always)]
    unsafe fn inverse_variance(w: &Window, p: [float32x4_t; 3]) -> [[float64x2_t; 2]; 3] {
        let scale = vdupq_n_f64(w.scale);
        std::array::from_fn(|c| {
            let (m0, m1, m2) = (vdupq_n_f64(w.model[0][c]), vdupq_n_f64(w.model[1][c]), vdupq_n_f64(w.model[2][c]));
            let half = |pd: float64x2_t| {
                let lin = vaddq_f64(vmulq_f64(vabsq_f64(pd), m1), m0);
                let quad = vmulq_f64(vmulq_f64(m2, pd), pd);
                vdivq_f64(scale, vaddq_f64(lin, quad))
            };
            [half(vcvt_f64_f32(vget_low_f32(p[c]))), half(vcvt_high_f64_f32(p[c]))]
        })
    }

    /// Four table weights (indices are below 2048 by construction).
    #[inline(always)]
    unsafe fn gather(lut: &[f32; 2048], index: uint32x4_t) -> float32x4_t {
        let w = [
            *lut.get_unchecked(vgetq_lane_u32::<0>(index) as usize),
            *lut.get_unchecked(vgetq_lane_u32::<1>(index) as usize),
            *lut.get_unchecked(vgetq_lane_u32::<2>(index) as usize),
            *lut.get_unchecked(vgetq_lane_u32::<3>(index) as usize),
        ];
        vld1q_f32(w.as_ptr())
    }

    /// The common window walk of four pixels `x..x+4`; `weights(q, p)` returns (valid lanes, weights).
    #[inline(always)]
    unsafe fn walk(
        w: &Window,
        x: u32,
        y: u32,
        r: u32,
        skip: u32,
        out: *mut f32,
        mut weights: impl FnMut(&float32x4x3_t, &float32x4x3_t) -> (uint32x4_t, float32x4_t),
    ) {
        let src = w.source.as_ptr();
        let stride = w.stride;
        let p = vld3q_f32(src.add(y as usize * stride + 3 * x as usize));
        let first_row = y - r;
        let last_row = (y + r).min(w.height - 1);
        let span = (2 * r).wrapping_sub(skip);
        let mut half = r;
        let mut sum = vdupq_n_f32(0.0);
        let mut acc = [vdupq_n_f32(0.0); 3];
        for yy in first_row..=last_row {
            let row = src.add(yy as usize * stride);
            let mut xx = x - half;
            let right = x + half;
            while xx <= right {
                let q = vld3q_f32(row.add(3 * xx as usize));
                let (valid, weight) = weights(&q, &p);
                sum = vbslq_f32(valid, vaddq_f32(sum, weight), sum);
                acc[0] = vbslq_f32(valid, vfmaq_f32(acc[0], q.0, weight), acc[0]);
                acc[1] = vbslq_f32(valid, vfmaq_f32(acc[1], q.1, weight), acc[1]);
                acc[2] = vbslq_f32(valid, vfmaq_f32(acc[2], q.2, weight), acc[2]);
                xx += 1 + skip;
            }
            half = span.wrapping_sub(half);
        }
        // `sum != 0` (a NaN sum also divides)
        let zero = vceqq_f32(sum, vdupq_n_f32(0.0));
        let result = float32x4x3_t(
            vbslq_f32(zero, p.0, vdivq_f32(acc[0], sum)),
            vbslq_f32(zero, p.1, vdivq_f32(acc[1], sum)),
            vbslq_f32(zero, p.2, vdivq_f32(acc[2], sum)),
        );
        vst3q_f32(out, result);
    }

    /// Four pixels, reference arithmetic (see the module documentation).
    pub(super) unsafe fn filter4_exact(w: &Window, x: u32, y: u32, r: u32, skip: u32, out: *mut f32) {
        let p = vld3q_f32(w.source.as_ptr().add(y as usize * w.stride + 3 * x as usize));
        let inv = inverse_variance(w, [p.0, p.1, p.2]);
        let pd: [[float64x2_t; 2]; 3] =
            [p.0, p.1, p.2].map(|v| [vcvt_f64_f32(vget_low_f32(v)), vcvt_high_f64_f32(v)]);
        let bias = vdupq_n_f64(f64::from_bits(INDEX_BIAS));
        let round = vdupq_n_f64(6_755_399_441_055_744.0);
        let high_bits = vdupq_n_u64(0xffff_f800);
        let low_bits = vdupq_n_u64(0x7ff);
        let lut = w.lut;
        walk(w, x, y, r, skip, out, |q, _| {
            let q = [q.0, q.1, q.2];
            let pair = |h: usize| -> (uint64x2_t, uint64x2_t) {
                let d: [float64x2_t; 3] = std::array::from_fn(|c| {
                    let qd = if h == 0 { vcvt_f64_f32(vget_low_f32(q[c])) } else { vcvt_high_f64_f32(q[c]) };
                    vsubq_f64(qd, pd[c][h])
                });
                // (d0²)·inv0 + inv1·(d1²) fused, then (d2²)·inv2 + e fused – as the reference
                let e = vfmaq_f64(vmulq_f64(inv[1][h], vmulq_f64(d[1], d[1])), vmulq_f64(d[0], d[0]), inv[0][h]);
                let e = vfmaq_f64(e, vmulq_f64(d[2], d[2]), inv[2][h]);
                let bits = vreinterpretq_u64_f64(vaddq_f64(vaddq_f64(e, bias), round));
                (vtstq_u64(bits, high_bits), vandq_u64(bits, low_bits))
            };
            let (bad_lo, idx_lo) = pair(0);
            let (bad_hi, idx_hi) = pair(1);
            let invalid = vcombine_u32(vmovn_u64(bad_lo), vmovn_u64(bad_hi));
            let index = vcombine_u32(vmovn_u64(idx_lo), vmovn_u64(idx_hi));
            (vmvnq_u32(invalid), gather(lut, index))
        });
    }

    /// Four pixels, fast arithmetic (distance in f32).
    pub(super) unsafe fn filter4_fast(w: &Window, x: u32, y: u32, r: u32, skip: u32, out: *mut f32) {
        let p = vld3q_f32(w.source.as_ptr().add(y as usize * w.stride + 3 * x as usize));
        let inv: [float32x4_t; 3] =
            inverse_variance(w, [p.0, p.1, p.2]).map(|[lo, hi]| vcombine_f32(vcvt_f32_f64(lo), vcvt_f32_f64(hi)));
        let bias = vdupq_n_f32(f64::from_bits(INDEX_BIAS) as f32);
        let (zero, top) = (vdupq_n_f32(0.0), vdupq_n_f32(2047.0));
        let lut = w.lut;
        walk(w, x, y, r, skip, out, |q, p| {
            let d0 = vsubq_f32(q.0, p.0);
            let d1 = vsubq_f32(q.1, p.1);
            let d2 = vsubq_f32(q.2, p.2);
            let e = vfmaq_f32(vmulq_f32(inv[1], vmulq_f32(d1, d1)), vmulq_f32(d0, d0), inv[0]);
            let e = vfmaq_f32(e, vmulq_f32(d2, d2), inv[2]);
            let index = vrndnq_f32(vaddq_f32(e, bias));
            let valid = vandq_u32(vcgeq_f32(index, zero), vcleq_f32(index, top));
            // NaN → 0 by the conversion; out-of-range lanes are clamped and then selected away
            let clamped = vcvtq_u32_f32(vminq_f32(vmaxq_f32(index, zero), top));
            (valid, gather(lut, clamped))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window_data(width: usize, height: usize, seed: u32) -> Vec<f32> {
        let mut s = seed;
        (0..width * height * 3)
            .map(|i| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (s >> 8) as f32 / (1 << 24) as f32;
                // edges and flat areas, some extreme values
                let base = if (i / 3 % width) < width / 2 { 300.0 } else { 2500.0 };
                base + 120.0 * noise
            })
            .collect()
    }

    fn lut() -> [f32; 2048] {
        std::array::from_fn(|i| (i as f32 * f32::from_bits(0xbb80_1002)).exp())
    }

    #[test]
    fn exact_runs_equal_the_scalar_reference_bit_for_bit() {
        let (width, height) = (61_usize, 40_usize);
        let stride = 3 * width;
        let mut source = window_data(width, height, 7);
        source[3 * (20 * width + 30)] = f32::INFINITY;
        source[3 * (22 * width + 33) + 1] = f32::NAN;
        let lut = lut();
        let model = [[40.0, 35.0, 50.0], [0.6, 0.5, 0.7], [1e-4, 2e-4, 1.5e-4]];
        let window = Window { source: &source, stride, height: height as u32, model: &model, scale: 2047.0 / 80.0, lut: &lut };
        for (r, skip) in [(1, 0), (2, 0), (3, 0), (5, 1), (7, 1), (9, 1), (9, 0)] {
            let mut run = vec![0.0_f32; stride];
            for y in [0_u32, r, 15, 20, 21, 22, 39] {
                let (x0, x1) = (r, width as u32 - r - 1);
                run.fill(0.0);
                window.filter_run(y, x0, x1, r, skip, BilateralPrecision::Exact, &mut run);
                for x in x0..x1 {
                    let reference = window.filter(x, y, r, skip);
                    let got = &run[3 * x as usize..3 * x as usize + 3];
                    for c in 0..3 {
                        assert_eq!(got[c].to_bits(), reference[c].to_bits(), "r {r} skip {skip} y {y} x {x} c {c}");
                    }
                }
            }
        }
    }

    #[test]
    fn fast_runs_match_the_scalar_fast_form_and_stay_close_to_the_reference() {
        let (width, height) = (57_usize, 36_usize);
        let stride = 3 * width;
        let source = window_data(width, height, 11);
        let lut = lut();
        let model = [[40.0, 35.0, 50.0], [0.6, 0.5, 0.7], [1e-4, 2e-4, 1.5e-4]];
        let window = Window { source: &source, stride, height: height as u32, model: &model, scale: 2047.0 / 80.0, lut: &lut };
        let mut worst = 0.0_f32;
        for (r, skip) in [(2, 0), (5, 1), (9, 1)] {
            let mut run = vec![0.0_f32; stride];
            for y in r..height as u32 - r {
                let (x0, x1) = (r, width as u32 - r - 1);
                window.filter_run(y, x0, x1, r, skip, BilateralPrecision::Fast, &mut run);
                for x in x0..x1 {
                    let scalar = window.filter_f32(x, y, r, skip);
                    let reference = window.filter(x, y, r, skip);
                    for c in 0..3 {
                        let got = run[3 * x as usize + c];
                        assert_eq!(got.to_bits(), scalar[c].to_bits(), "vector and scalar fast form differ");
                        worst = worst.max(((got - reference[c]) / reference[c]).abs());
                    }
                }
            }
        }
        assert!(worst < 1e-3, "fast filter relative deviation {worst}");
    }
}
