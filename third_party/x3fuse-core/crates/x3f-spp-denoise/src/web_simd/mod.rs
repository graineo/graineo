//! graineo addition: web-only forms of single stages of the SPP noise reduction, for the WebAssembly packages of the web
//! version (browser, `wasm32-wasip1-threads`). Native builds never compile this module and stay bit-identical.
//!
//! Active with `cfg(x3f_web_simd)`, which `build.rs` sets for wasm32 with `simd128` and `--cfg graineo_wasm_fast_fma`
//! (the web packages: one with Relaxed SIMD, one without, see `crates/web-probe/scripts/build-web.sh` of graineo).
//! Each stage has its own module and exactly one place in the stage that picks it:
//!
//! | module | stage | picked in | result against the scalar loop of the same wasm build |
//! |---|---|---|---|
//! | [`bilateral`] | RGB bilateral filter of the SPP noise reduction; only in the Relaxed SIMD package (without it the per-lane `f64` multiply-add of the accumulation made it slower than the scalar loop in V8) | `pixmap::Window::filter` | bit-identical (opt-out for measurements: `--cfg graineo_wasm_scalar_bilateral`) |
//!
//! Why they differ from the desktop code: WebAssembly has no fused multiply-add and no automatic vectorisation of
//! these loops; the desktop loops are scalar with `mul_add` (one instruction there). The forms here compute the same
//! operations in SIMD lanes, in the order the documentation of each module states, so each stays bit-identical to
//! the scalar loop of the same wasm build. (An `f32` form of the bilateral filter, four neighbours per vector, was
//! tried on 2026-12-04 and dropped: slower in V8 than the `f64x2` form.)

#[cfg(target_feature = "relaxed-simd")]
pub(crate) mod bilateral;

use core::arch::wasm32::*;

/// `a * b + c` on the lanes of `f32x4`, in the form of `wasm_fma::fast32`: the relaxed multiply-add with Relaxed
/// SIMD, otherwise per lane through `f64` (exact product, one rounding of the sum, then to `f32`).
#[inline(always)]
pub(crate) fn madd32(a: v128, b: v128, c: v128) -> v128 {
    #[cfg(target_feature = "relaxed-simd")]
    {
        f32x4_relaxed_madd(a, b, c)
    }
    #[cfg(not(target_feature = "relaxed-simd"))]
    {
        let hi = |v: v128| f64x2_promote_low_f32x4(i32x4_shuffle::<2, 3, 2, 3>(v, v));
        let lo = f64x2_add(f64x2_mul(f64x2_promote_low_f32x4(a), f64x2_promote_low_f32x4(b)), f64x2_promote_low_f32x4(c));
        let up = f64x2_add(f64x2_mul(hi(a), hi(b)), hi(c));
        i32x4_shuffle::<0, 1, 4, 5>(f32x4_demote_f64x2_zero(lo), f32x4_demote_f64x2_zero(up))
    }
}

/// `a * b + c` on the lanes of `f64x2`, in the form of `wasm_fma::fast64` (relaxed multiply-add with Relaxed SIMD).
#[inline(always)]
pub(crate) fn madd64(a: v128, b: v128, c: v128) -> v128 {
    #[cfg(target_feature = "relaxed-simd")]
    {
        f64x2_relaxed_madd(a, b, c)
    }
    #[cfg(not(target_feature = "relaxed-simd"))]
    {
        f64x2_add(f64x2_mul(a, b), c)
    }
}
