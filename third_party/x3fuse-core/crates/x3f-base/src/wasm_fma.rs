//! graineo addition: multiply-add of the Foveon processing path, with an unfused form for WebAssembly.
//!
//! Natively every `x.fma(a, b)` below is exactly `x.mul_add(a, b)` (one rounding, the FMA instruction), so native
//! results are bit-identical to calling `mul_add` directly.
//!
//! WebAssembly has no FMA instruction; Rust's `mul_add` falls back to an exact software routine there, which cost
//! most of the time of the Merrill base in the browser probe. Web builds can therefore compute these as
//! `a * b + c` (not bit-identical to native, one extra rounding):
//!
//! - `--cfg graineo_wasm_fast_fma` (only on wasm32): unfused everywhere. `f64`: `a * b + c`. `f32`: through `f64`
//!   (the product is exact in `f64`, then one sum rounding and the rounding back to `f32`), which differs from the
//!   fused result only in rare double-rounding cases.
//! - `--cfg 'graineo_wasm_unfused="<group>"'` (only on wasm32, may be given several times): only these groups
//!   unfused, for timing single groups (e.g. the state of the first probe: `bilateral` only).
//! - `--cfg graineo_wasm_fma_select` (only on wasm32, measurement builds): the groups listed in the environment
//!   variable `GRAINEO_WASM_UNFUSED` (comma separated names of the modules below, or `all`) are unfused, the rest
//!   stays fused; read once per process. Used to attribute checksum changes to each group in one build. Not for
//!   timing: the run-time check is a call per multiply-add and keeps the loops from being vectorised.
//! - with `relaxed-simd` enabled as target feature on top of either, the unfused groups use the relaxed
//!   multiply-add (`f32x4_relaxed_madd` / `f64x2_relaxed_madd`), which the engine may fuse when the hardware has
//!   FMA (V8 on ARM64 and x86 with FMA does).
//!
//! Each call site imports the trait of its group, e.g. `use crate::wasm_fma::cr_offset::Fma as _;`.

#[cfg(all(target_arch = "wasm32", graineo_wasm_fma_select))]
fn selected(bit: u32) -> bool {
    use std::sync::atomic::{AtomicU32, Ordering};
    // bit 31 marks "read"
    static MASK: AtomicU32 = AtomicU32::new(0);
    let mut m = MASK.load(Ordering::Relaxed);
    if m == 0 {
        m = 1 << 31;
        if let Ok(v) = std::env::var("GRAINEO_WASM_UNFUSED") {
            for name in v.split(',').map(str::trim) {
                if name == "all" {
                    m |= !0 >> 1;
                }
                if let Some(i) = GROUPS.iter().position(|g| *g == name) {
                    m |= 1 << i;
                }
            }
        }
        MASK.store(m, Ordering::Relaxed);
    }
    m & (1 << bit) != 0
}

/// Unfused `f64` multiply-add on wasm32 (relaxed SIMD form when available).
#[cfg(target_arch = "wasm32")]
#[inline(always)]
fn fast64(a: f64, b: f64, c: f64) -> f64 {
    #[cfg(target_feature = "relaxed-simd")]
    {
        use core::arch::wasm32::*;
        f64x2_extract_lane::<0>(f64x2_relaxed_madd(f64x2_splat(a), f64x2_splat(b), f64x2_splat(c)))
    }
    #[cfg(not(target_feature = "relaxed-simd"))]
    {
        a * b + c
    }
}

/// Unfused `f32` multiply-add on wasm32: through `f64` (exact product), or relaxed SIMD when available.
#[cfg(target_arch = "wasm32")]
#[inline(always)]
fn fast32(a: f32, b: f32, c: f32) -> f32 {
    #[cfg(target_feature = "relaxed-simd")]
    {
        use core::arch::wasm32::*;
        f32x4_extract_lane::<0>(f32x4_relaxed_madd(f32x4_splat(a), f32x4_splat(b), f32x4_splat(c)))
    }
    #[cfg(not(target_feature = "relaxed-simd"))]
    {
        (f64::from(a) * f64::from(b) + f64::from(c)) as f32
    }
}

macro_rules! groups {
    ($($bit:literal $name:ident $key:literal),* $(,)?) => {
        /// Group names for `GRAINEO_WASM_UNFUSED`, in bit order.
        pub const GROUPS: &[&str] = &[$(stringify!($name)),*];
        $(
            #[doc = concat!("Multiply-add of the group `", stringify!($name), "`.")]
            pub mod $name {
                /// `self * a + b`, fused natively (see the module documentation of `wasm_fma`).
                pub trait Fma: Sized {
                    fn fma(self, a: Self, b: Self) -> Self;
                }
                impl Fma for f64 {
                    #[inline(always)]
                    fn fma(self, a: f64, b: f64) -> f64 {
                        #[cfg(all(target_arch = "wasm32", any(graineo_wasm_fast_fma, graineo_wasm_unfused = $key)))]
                        return super::fast64(self, a, b);
                        #[cfg(all(target_arch = "wasm32", graineo_wasm_fma_select, not(any(graineo_wasm_fast_fma, graineo_wasm_unfused = $key))))]
                        if super::selected($bit) {
                            return super::fast64(self, a, b);
                        }
                        #[allow(unreachable_code)]
                        self.mul_add(a, b)
                    }
                }
                impl Fma for f32 {
                    #[inline(always)]
                    fn fma(self, a: f32, b: f32) -> f32 {
                        #[cfg(all(target_arch = "wasm32", any(graineo_wasm_fast_fma, graineo_wasm_unfused = $key)))]
                        return super::fast32(self, a, b);
                        #[cfg(all(target_arch = "wasm32", graineo_wasm_fma_select, not(any(graineo_wasm_fast_fma, graineo_wasm_unfused = $key))))]
                        if super::selected($bit) {
                            return super::fast32(self, a, b);
                        }
                        #[allow(unreachable_code)]
                        self.mul_add(a, b)
                    }
                }
            }
        )*
    };
}

groups! {
    0 cr_offset "cr_offset",
    1 float_front "float_front",
    2 merrill "merrill",
    3 bilateral "bilateral",
    4 residual "residual",
    5 denoise "denoise",
    6 mono "mono",
    7 process "process",
    8 output "output",
}
