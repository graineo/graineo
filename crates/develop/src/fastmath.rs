//! Elementary functions in f32 without library calls, for hot loops: plain arithmetic and bit operations only, so the
//! compiler can keep them inline and vectorise loops around them. Every function is deterministic (no fused
//! operations), the same on every platform.

/// `exp(x)` for `x ≤ 0` (values below −87 count as −87, where the result is below 2⁻¹²⁵): `x = n·ln 2 + r` with the
/// Cody–Waite split of ln 2, `e^r` by the minimax polynomial of the Cephes `expf` (S. L. Moshier, Cephes Math Library;
/// relative error below 2·10⁻⁷ on |r| ≤ ln 2 / 2), `2^n` written into the exponent bits.
#[inline(always)]
pub fn exp_neg(x: f32) -> f32 {
    const C1: f32 = 0.693_359_4;
    const C2: f32 = -2.121_944_4e-4;
    let x = x.max(-87.0);
    let n = (x * std::f32::consts::LOG2_E).round();
    let r = x - n * C1 - n * C2;
    let mut p = 1.987_569_1e-4_f32;
    p = p * r + 1.398_199_9e-3;
    p = p * r + 8.333_452e-3;
    p = p * r + 4.166_579_6e-2;
    p = p * r + 1.666_666_5e-1;
    p = p * r + 5.000_000_1e-1;
    let e = p * r * r + r + 1.0;
    e * f32::from_bits(((n as i32 + 127) as u32) << 23)
}

/// Cube root of `x > 0` (finite, normal): a first guess from the exponent bits (Kahan's division of the bit pattern by
/// three) and two Halley steps `y ← y·(y³ + 2x)/(2y³ + x)`, cubic convergence; relative error about 1 ulp. Zero and
/// negative input give garbage, the callers only pass values above the linear part of L*.
#[inline(always)]
pub fn cbrt_pos(x: f32) -> f32 {
    let mut y = f32::from_bits(x.to_bits() / 3 + 709_921_077);
    for _ in 0..2 {
        let y3 = y * y * y;
        y = y * (y3 + 2.0 * x) / (2.0 * y3 + x);
    }
    y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exp_neg_relative_error() {
        let mut worst = 0f64;
        let mut x = 0.0f32;
        while x > -80.0 {
            let want = (x as f64).exp();
            let got = exp_neg(x) as f64;
            worst = worst.max(((got - want) / want).abs());
            x -= 0.000_37;
        }
        assert!(worst < 3e-7, "{worst}");
        assert_eq!(exp_neg(0.0), 1.0);
        assert!(exp_neg(-1000.0) >= 0.0 && exp_neg(-1000.0) < 1e-37);
    }

    #[test]
    fn cbrt_relative_error() {
        let mut worst = 0f64;
        let mut x = 0.008f32;
        while x < 40.0 {
            let want = (x as f64).cbrt();
            worst = worst.max(((cbrt_pos(x) as f64 - want) / want).abs());
            x *= 1.000_37;
        }
        assert!(worst < 3e-7, "{worst}");
    }
}
