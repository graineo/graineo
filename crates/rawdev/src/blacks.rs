//! The blacks slider on a scene-linear pixel, robust against colour noise.
//!
//! Lifting the blacks ([`masks::blacks_ev`]) is a gain that grows without bound towards black (≈ √(b / Y)): a
//! pixel with a luminance close to zero gets a huge gain. In the deep shadows of a high-ISO shot many pixels are
//! pure noise: their luminance is near zero (or below), while single channels are far from it (one channel up,
//! another one negative). The same gain on all three channels turned exactly these pixels into bright, strongly
//! coloured dots (12/2026, ISO 6400, blacks +52). A real colour never has a negative channel in the working space,
//! so the size of the negative part is a measure of the noise in that pixel.
//!
//! Here the luminance keeps the slider's curve exactly, but the gain on the colour (the difference of the channels
//! to the luminance) is the one of a pixel that is at least as bright as its noise:
//! `Y_c = max(Y, 0) + NOISE_WEIGHT · max(0, −min(R, G, B))`. Without a negative channel `Y_c = Y` and the result is
//! the plain gain as before, bit for bit; pixels at or below black only get the colour gain. Lowering the blacks
//! (gain ≤ 1) stays a plain gain. The GPU output stage computes the same (`gpu_out.wgsl`, `blacks_scale`).

/// Weight of the negative part of a pixel in the luminance its colour gain is computed from.
pub const NOISE_WEIGHT: f32 = masks::BLACKS_NOISE_WEIGHT;

/// Pixel `v` (scene-linear working space, luminance weights `lum`, which sum to 1) after the equalizer: `ev` = EV
/// of everything but the blacks slider, `blacks` = slider −1 … +1. The shared building block of the local
/// corrections ([`masks::blacks_scale`]); `masks::MID_GRAY` equals `raw::tone::MID_GRAY`.
#[inline]
pub fn scale(v: [f32; 3], lum: [f32; 3], ev: f32, blacks: f32) -> [f32; 3] {
    const _: () = assert!(masks::MID_GRAY == raw::tone::MID_GRAY);
    masks::blacks_scale(v, lum, ev, blacks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::blacks_ev;

    const LUM: [f32; 3] = [0.2627, 0.678, 0.0593];

    fn old(v: [f32; 3], ev: f32, blacks: f32) -> [f32; 3] {
        let y = (LUM[0] * v[0] + LUM[1] * v[1] + LUM[2] * v[2]).max(1e-9);
        let x = (y / masks::MID_GRAY).log2();
        let mut k = ev;
        if blacks != 0.0 {
            k += blacks_ev(blacks, x);
        }
        if k == 0.0 { v } else { v.map(|c| c * k.exp2()) }
    }

    fn y(v: [f32; 3]) -> f32 {
        LUM[0] * v[0] + LUM[1] * v[1] + LUM[2] * v[2]
    }

    /// Pixels without a negative channel, and any pixel with blacks ≤ 0: the plain gain of before (within a rounding
    /// of the log2 of middle gray).
    #[test]
    fn clean_pixels_unchanged() {
        for v in [[0.001f32, 0.0012, 0.0009], [0.02, 0.0, 0.004], [0.18, 0.18, 0.18], [0.5, 0.2, 0.05], [0.0, 0.0, 0.0], [3e-5, 1e-5, 2e-5]] {
            for ev in [0.0f32, 0.4, -0.3] {
                for b in [-1.0f32, -0.3, 0.0, 0.2, 0.52, 1.0] {
                    let (n, o) = (scale(v, LUM, ev, b), old(v, ev, b));
                    for c in 0..3 {
                        assert!((n[c] - o[c]).abs() <= 1e-5 * o[c].abs().max(1e-6), "{v:?} ev {ev} b {b}: {n:?} vs {o:?}");
                    }
                }
            }
        }
        // a noisy pixel with blacks lowered or off: the plain gain too
        let v = [0.004, -0.002, 0.001];
        for b in [-0.6f32, 0.0] {
            assert_eq!(scale(v, LUM, 0.2, b), old(v, 0.2, b));
        }
    }

    /// Noise pixels near black: the luminance follows the slider's curve, the colour is amplified at most like a
    /// pixel as bright as its noise – no more dots hundreds of times brighter than their surroundings.
    #[test]
    fn noise_pixels_bounded() {
        let b = 0.52;
        for v in [[0.004f32, -0.0015, 0.0005], [-0.002, 0.0008, 0.003], [0.0015, -0.0006, -0.0002], [-0.001, -0.0002, 0.006]] {
            let (n, o) = (scale(v, LUM, 0.0, b), old(v, 0.0, b));
            let neg = -v[0].min(v[1]).min(v[2]);
            let gc = old([1.0; 3].map(|c| c * (y(v).max(0.0) + neg)), 0.0, b)[0] / (y(v).max(0.0) + neg);
            let spread = |p: [f32; 3]| p.iter().fold(0f32, |m, c| m.max((c - y(p)).abs()));
            assert!(spread(n) <= gc * spread(v) * 1.0001, "{v:?}: {n:?}");
            assert!(spread(o) > 2.0 * spread(n), "{v:?}: old {o:?} new {n:?}");
            if y(v) > 0.0 {
                // the luminance of before (the slider's curve)
                assert!((y(n) - y(o)).abs() <= 1e-4 * y(o).abs().max(1e-6), "{v:?}: {} vs {}", y(n), y(o));
            }
        }
    }

    /// Continuity: a pixel that gets a slightly negative channel does not jump.
    #[test]
    fn continuous_at_zero_channel() {
        for b in [0.3f32, 1.0] {
            let a = scale([0.003, 0.0, 0.001], LUM, 0.0, b);
            let c = scale([0.003, -1e-7, 0.001], LUM, 0.0, b);
            for k in 0..3 {
                assert!((a[k] - c[k]).abs() < 1e-4, "{a:?} {c:?}");
            }
        }
    }

    /// Regression (12/2026, ISO 6400, blacks +52): a dark, flat patch with colour noise as a high-ISO raw has it
    /// (luminance a little above black, channel noise larger than the luminance, many negative channels). Lifting the
    /// blacks may brighten it but must not turn single pixels into saturated dots: the chroma spread of the brightest
    /// noise pixels stays within a small multiple of the median pixel's.
    #[test]
    fn noise_field_no_dots() {
        // deterministic pseudo-random noise (xorshift), Gaussian by the sum of uniforms
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut uniform = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f32 / (1u64 << 53) as f32
        };
        let mut gauss = || (0..12).map(|_| uniform()).sum::<f32>() - 6.0;
        let field: Vec<[f32; 3]> = (0..100_000).map(|_| [0.0015 + 0.002 * gauss(), 0.0015 + 0.002 * gauss(), 0.0015 + 0.002 * gauss()]).collect();
        let chroma = |p: [f32; 3]| p.iter().fold(0f32, |m, c| m.max((c - y(p)).abs()));
        let spread = |f: &dyn Fn([f32; 3]) -> [f32; 3]| {
            let mut c: Vec<f32> = field.iter().map(|p| chroma(f(*p))).collect();
            c.sort_by(|a, b| a.total_cmp(b));
            (c[c.len() / 2], c[c.len() * 999 / 1000], c[c.len() - 1])
        };
        let (m0, _, _) = spread(&|p| p);
        let (m_new, p_new, max_new) = spread(&|p| scale(p, LUM, 0.0, 0.52));
        let (m_old, p_old, max_old) = spread(&|p| old(p, 0.0, 0.52));
        println!("chroma median/p99.9/max: input {m0:.4}; old {m_old:.4}/{p_old:.4}/{max_old:.4}; new {m_new:.4}/{p_new:.4}/{max_new:.4}");
        assert!(max_new < 12.0 * m_new, "new: dots {max_new} vs median {m_new}");
        assert!(p_new < 6.0 * m_new, "new: {p_new} vs median {m_new}");
        // the old plain gain does produce the dots (the test catches the fault)
        assert!(max_old > 50.0 * m_old, "old: {max_old} vs {m_old}");
        // the lift itself stays: the median luminance rises as before
        let med_y = |f: &dyn Fn([f32; 3]) -> [f32; 3]| {
            let mut v: Vec<f32> = field.iter().map(|p| y(f(*p))).collect();
            v.sort_by(|a, b| a.total_cmp(b));
            v[v.len() / 2]
        };
        let (yn, yo) = (med_y(&|p| scale(p, LUM, 0.0, 0.52)), med_y(&|p| old(p, 0.0, 0.52)));
        assert!((yn - yo).abs() < 0.05 * yo, "median luminance {yn} vs {yo}");
    }
}
