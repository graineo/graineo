//! Run-time choice of the AVX2+FMA builds of hot loops (x86_64 only).
//!
//! The package is built for a baseline instruction set; a few loops also exist as `#[target_feature(enable =
//! "avx2,fma")]` builds. They are used when the CPU reports both features, decided once per process. Test switch
//! `GRAINEO_SIMD=base` forces the baseline everywhere (for measuring the gain); without it the choice is automatic.
//! On other architectures there is nothing to choose.

/// True when the switch value asks for the baseline (`base`, any case).
pub fn wants_base(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("base"))
}

/// Whether the AVX2+FMA builds run in this process (read once; `GRAINEO_SIMD=base` turns them off).
#[cfg(target_arch = "x86_64")]
pub fn avx2_fma() -> bool {
    use std::sync::atomic::{AtomicU8, Ordering};
    static STATE: AtomicU8 = AtomicU8::new(0); // 0 unknown, 1 baseline, 2 AVX2+FMA
    match STATE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            let on = !wants_base(std::env::var("GRAINEO_SIMD").ok().as_deref())
                && std::is_x86_feature_detected!("avx2")
                && std::is_x86_feature_detected!("fma");
            STATE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
    }
}

/// Whether the AVX2+FMA builds run in this process: never outside x86_64.
#[cfg(not(target_arch = "x86_64"))]
pub fn avx2_fma() -> bool {
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn switch_values() {
        assert!(super::wants_base(Some("base")));
        assert!(super::wants_base(Some(" BASE ")));
        assert!(!super::wants_base(Some("auto")));
        assert!(!super::wants_base(Some("")));
        assert!(!super::wants_base(None));
    }

    #[cfg(not(target_arch = "x86_64"))]
    #[test]
    fn no_effect_outside_x86() {
        assert!(!super::avx2_fma());
    }
}
