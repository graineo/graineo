//! graineo addition: the RGB bilateral filter window (`Window::filter`) with WebAssembly SIMD.
//!
//! Only compiled for the Relaxed SIMD web package (`cfg(x3f_web_simd)` with `relaxed-simd`, see `crate::web_simd`);
//! native builds and the fallback package keep the scalar loop. The arithmetic per neighbour is the same as the scalar loop of the same build, in the same order:
//!
//! - each neighbour is one vector load (RGB in lanes 0..3); two neighbours of a window row at a time in `f64x2`
//!   (difference to the centre, the weighted squared distance with the same multiply-add form, the rounding bias);
//!   the weights and the accumulation stay in neighbour order, so the sums are the same as the scalar ones,
//! - the accumulation of the three channels in one `f32x4` relaxed multiply-add, the form the scalar loop uses per
//!   channel (`web_simd::madd32`),
//! - one bounds check per window row instead of one per neighbour.
//!
//! The output is bit-identical to the scalar filter of the same wasm build (checked with the web-probe checksums).

use crate::pixmap::Window;
use super::{madd32, madd64};
use core::arch::wasm32::*;

/// Running weighted sum of one window: the weight sum and the RGB sums in lanes 0..3 (lane 3 is ignored).
struct Acc {
    sum: f32,
    rgb: v128,
}

impl Acc {
    #[inline(always)]
    fn new() -> Self {
        Acc { sum: 0.0, rgb: f32x4_splat(0.0) }
    }

    /// `sum += w; rgb[c] = q[c] * w + rgb[c]` with the multiply-add of `wasm_fma::fast32` per lane.
    #[inline(always)]
    fn add(&mut self, q: v128, w: f32) {
        self.sum += w;
        self.rgb = madd32(q, f32x4_splat(w), self.rgb);
    }

    #[inline(always)]
    fn rgb(&self) -> [f32; 3] {
        [f32x4_extract_lane::<0>(self.rgb), f32x4_extract_lane::<1>(self.rgb), f32x4_extract_lane::<2>(self.rgb)]
    }
}

/// The web form of `Window::filter`: same contract and result as the scalar filter of the same wasm build.
#[inline(always)]
pub(crate) fn filter(w: &Window, x: u32, y: u32, r: u32, skip: u32) -> [f32; 3] {
    let (source, stride, model) = (w.source, w.stride, w.model);
    let center = y as usize * stride + 3 * x as usize;
    let p: [f32; 3] = source[center..center + 3].try_into().unwrap();
    let first_row = y.wrapping_sub(r);
    let last_row = (y + r).min(w.height - 1);
    if first_row > last_row {
        return p;
    }
    let pd = p.map(f64::from);
    let inv: [f64; 3] = std::array::from_fn(|c| {
        w.scale / ((pd[c].abs() * model[1][c] + model[0][c]) + (model[2][c] * pd[c]) * pd[c])
    });
    let pv = pd.map(|v| f64x2_splat(v));
    let iv = inv.map(|v| f64x2_splat(v));
    let bias = f64x2_splat(f64::from_bits(0x3e50_1b2b_29a4_692b));
    let round = f64x2_splat(6_755_399_441_055_744.0);
    let lut = w.lut;
    let step = 1 + skip as usize;
    let span = (2 * r).wrapping_sub(skip);
    let mut half = r;
    let mut acc = Acc::new();
    // Weighted squared distance of two neighbours a and b (RGB in lanes 0..3), rounded with the 1.5 * 2^52 bias;
    // returns the bits.
    let distance = |a: v128, b: v128| -> (u64, u64) {
        let d0 = f64x2_sub(f64x2_promote_low_f32x4(i32x4_shuffle::<0, 4, 0, 4>(a, b)), pv[0]);
        let d1 = f64x2_sub(f64x2_promote_low_f32x4(i32x4_shuffle::<1, 5, 1, 5>(a, b)), pv[1]);
        let d2 = f64x2_sub(f64x2_promote_low_f32x4(i32x4_shuffle::<2, 6, 2, 6>(a, b)), pv[2]);
        let e = madd64(f64x2_mul(d0, d0), iv[0], f64x2_mul(iv[1], f64x2_mul(d1, d1)));
        let e = madd64(f64x2_mul(d2, d2), iv[2], e);
        let t = f64x2_add(f64x2_add(e, bias), round);
        (u64x2_extract_lane::<0>(t), u64x2_extract_lane::<1>(t))
    };
    for yy in first_row..=last_row {
        let (left, right) = (x.wrapping_sub(half), x.wrapping_add(half));
        if left <= right {
            let n = (right - left) as usize / step + 1;
            let begin = yy as usize * stride + 3 * left as usize;
            let len = 3 * (n - 1) * step + 3;
            // one sample more than the window reads where the buffer has it, for whole-vector loads
            let seg = &source[begin..(begin + len + 1).min(source.len())];
            assert!(seg.len() >= len);
            let s = 3 * step;
            let at = |k: usize| -> v128 {
                let i = k * s;
                // SAFETY: k < n, so i + 2 < len <= seg.len(); the vector load needs i + 4 <= seg.len().
                unsafe {
                    if i + 4 <= seg.len() {
                        v128_load(seg.as_ptr().add(i) as *const v128)
                    } else {
                        f32x4(*seg.get_unchecked(i), *seg.get_unchecked(i + 1), *seg.get_unchecked(i + 2), 0.0)
                    }
                }
            };
            let mut k = 0;
            while k + 1 < n {
                let (a, b) = (at(k), at(k + 1));
                let (ba, bb) = distance(a, b);
                // Bits 11 to 31 must be clear; the upper word is ignored.
                if ba & 0xffff_f800 == 0 {
                    acc.add(a, lut[(ba & 0x7ff) as usize]);
                }
                if bb & 0xffff_f800 == 0 {
                    acc.add(b, lut[(bb & 0x7ff) as usize]);
                }
                k += 2;
            }
            if k < n {
                let a = at(k);
                let (ba, _) = distance(a, a);
                if ba & 0xffff_f800 == 0 {
                    acc.add(a, lut[(ba & 0x7ff) as usize]);
                }
            }
        }
        half = span.wrapping_sub(half);
    }
    // A NaN sum also divides.
    if acc.sum != 0.0 {
        acc.rgb().map(|a| a / acc.sum)
    } else {
        p
    }
}

