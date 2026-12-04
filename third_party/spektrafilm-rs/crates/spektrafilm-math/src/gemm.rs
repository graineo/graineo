//! Row-major f64 matrix product `C[m×n] = A[m×k] · B` for the spectral integration (graineo, see
//! MODIFICATIONS.md, item 16).
//!
//! Plain Rust, parallel over rows with rayon; no BLAS library. It replaces `cblas_dgemm`, which needed
//! Accelerate on macOS and a system OpenBLAS (`libopenblas`) at run time on Linux.
//!
//! All products in spektrafilm are tall and thin: many pixels (`m` up to a 256 K-pixel tile or the whole
//! image) against a tiny `B` (3×81, 81×3 or 3×3). Each output is a short sum, which a row loop computes about
//! as fast as a tuned BLAS.
//!
//! Every output is summed in ascending `k` from zero with fused multiply-add where the CPU has it (always on
//! aarch64; on x86_64 when AVX2+FMA are present, chosen at run time like the blur loops, see `simd.rs`). That
//! is the order Accelerate's `dgemm` uses for these shapes, so on Apple Silicon the result is bit-identical to
//! the former Accelerate call (and with it to numpy on macOS). Without FMA (old x86_64, `GRAINEO_SIMD=base`) the
//! sums are rounded after each product, a few ULP away.

use rayon::prelude::*;

/// How `B` is stored (both row-major).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BLayout {
    /// `B` is `k × n` (`C = A · B`).
    KByN,
    /// `B` is `n × k` (`C = A · Bᵀ`).
    NByK,
}

/// Rows per rayon task (≈ 650 KB of output at n = 81).
const ROWS_PER_TASK: usize = 1024;

/// `C = A · B` with `A` `m × k`, `C` `m × n`, `B` laid out as `b_layout` says. Overwrites `c`.
pub fn dgemm(a: &[f64], b: &[f64], c: &mut [f64], m: usize, n: usize, k: usize, b_layout: BLayout) {
    assert_eq!(a.len(), m * k, "gemm::dgemm: a.len() != m*k");
    assert_eq!(b.len(), k * n, "gemm::dgemm: b.len() != k*n");
    assert_eq!(c.len(), m * n, "gemm::dgemm: c.len() != m*n");
    if m == 0 || n == 0 {
        return;
    }
    if k == 0 {
        c.fill(0.0);
        return;
    }
    // `B` is tiny: bring it into k × n once, so every row reads it contiguously.
    let b_kn: std::borrow::Cow<[f64]> = match b_layout {
        BLayout::KByN => std::borrow::Cow::Borrowed(b),
        BLayout::NByK => std::borrow::Cow::Owned((0..k * n).map(|i| b[(i % n) * k + i / n]).collect()),
    };
    let b_kn = &*b_kn;
    c.par_chunks_mut(ROWS_PER_TASK * n)
        .zip(a.par_chunks(ROWS_PER_TASK * k))
        .for_each(|(c_rows, a_rows)| rows(a_rows, b_kn, c_rows, n, k));
}

/// Whether this build has fused multiply-add without a run-time check.
const FMA_ALWAYS: bool = cfg!(any(target_arch = "aarch64", target_feature = "fma"));

/// Runs the FMA build of [`rows_impl`] where the CPU has it, otherwise the unfused baseline.
fn rows(a_rows: &[f64], b_kn: &[f64], c_rows: &mut [f64], n: usize, k: usize) {
    if FMA_ALWAYS {
        return rows_impl::<true>(a_rows, b_kn, c_rows, n, k);
    }
    #[cfg(target_arch = "x86_64")]
    if crate::simd::avx2_fma() {
        // SAFETY: AVX2 and FMA were detected at run time.
        return unsafe { rows_avx2(a_rows, b_kn, c_rows, n, k) };
    }
    rows_impl::<false>(a_rows, b_kn, c_rows, n, k)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn rows_avx2(a_rows: &[f64], b_kn: &[f64], c_rows: &mut [f64], n: usize, k: usize) {
    rows_impl::<true>(a_rows, b_kn, c_rows, n, k)
}

/// `acc + x · y`, fused (one rounding) or not.
#[inline(always)]
fn madd<const FUSED: bool>(x: f64, y: f64, acc: f64) -> f64 {
    if FUSED { x.mul_add(y, acc) } else { x * y + acc }
}

/// A block of output rows: `c[i][j] = Σ_kk a[i][kk] · b[kk][j]`, summed in ascending `kk` from zero.
#[inline(always)]
fn rows_impl<const FUSED: bool>(a_rows: &[f64], b_kn: &[f64], c_rows: &mut [f64], n: usize, k: usize) {
    for (c_row, a_row) in c_rows.chunks_exact_mut(n).zip(a_rows.chunks_exact(k)) {
        if n <= 4 {
            // Few, long sums (n = 3, k = 81): the n accumulators live in registers.
            let mut acc = [0.0f64; 4];
            for (&av, b_row) in a_row.iter().zip(b_kn.chunks_exact(n)) {
                for (s, &bv) in acc.iter_mut().zip(b_row) {
                    *s = madd::<FUSED>(av, bv, *s);
                }
            }
            c_row.copy_from_slice(&acc[..n]);
        } else {
            // Many, short sums (k = 3, n = 81): accumulate whole rows of `B` (vectorises over j).
            c_row.fill(0.0);
            for (&av, b_row) in a_row.iter().zip(b_kn.chunks_exact(n)) {
                for (out, &bv) in c_row.iter_mut().zip(b_row) {
                    *out = madd::<FUSED>(av, bv, *out);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference: textbook triple loop, ascending k, same fusing as the build under test.
    fn naive(a: &[f64], b: &[f64], m: usize, n: usize, k: usize, layout: BLayout, fused: bool) -> Vec<f64> {
        let mut c = vec![0.0; m * n];
        for i in 0..m {
            for j in 0..n {
                let mut s = 0.0f64;
                for kk in 0..k {
                    let bv = match layout {
                        BLayout::KByN => b[kk * n + j],
                        BLayout::NByK => b[j * k + kk],
                    };
                    s = if fused { a[i * k + kk].mul_add(bv, s) } else { a[i * k + kk] * bv + s };
                }
                c[i * n + j] = s;
            }
        }
        c
    }

    fn data(len: usize, seed: u64) -> Vec<f64> {
        let mut s = seed;
        (0..len)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                (s >> 11) as f64 / (1u64 << 53) as f64 * 4.0 - 1.0
            })
            .collect()
    }

    #[test]
    fn matches_triple_loop_bit_for_bit() {
        let fused = FMA_ALWAYS || crate::simd::avx2_fma();
        // (m, n, k): spectral expansion, spectral reduction, 3×3 matrix, odd sizes across task borders
        for &(m, n, k) in &[(3000, 81, 3), (3000, 3, 81), (2500, 3, 3), (1, 81, 3), (0, 3, 3), (1025, 7, 5), (5, 4, 0)] {
            for layout in [BLayout::KByN, BLayout::NByK] {
                let a = data(m * k, 1 + m as u64);
                let b = data(k * n, 7 + n as u64);
                let mut c = vec![f64::NAN; m * n];
                dgemm(&a, &b, &mut c, m, n, k, layout);
                let r = naive(&a, &b, m, n, k, layout, fused);
                assert!(
                    c.iter().zip(&r).all(|(x, y)| x.to_bits() == y.to_bits()),
                    "m={m} n={n} k={k} {layout:?}"
                );
            }
        }
    }
}
