use crate::image::ImageBuf;
use crate::precision::{Scalar, ZERO, from_f32, from_f64};
use rayon::prelude::*;

/// Separable Gaussian blur on an ImageBuf.
///
/// Uses FIR convolution for small sigma (<= 3.0) and recursive IIR
/// (Young-van Vliet) for larger sigma. Each channel is processed independently.
/// Processes rows in parallel via rayon.
/// Single-channel 2D Gaussian blur. Same separable FIR (σ ≤ 3) +
/// Young-van Vliet IIR (σ > 3) dispatch as `gaussian_blur`, just on a
/// `Vec<Scalar>` of length `w * h`. Used by callers that need
/// per-channel σ — extracting channels and processing each
/// independently avoids the 3x-redundant work of blurring a 3-channel
/// ImageBuf where all channels are identical.
pub fn gaussian_blur_channel(data: &[Scalar], w: u32, h: u32, sigma: f32) -> Vec<Scalar> {
    let wu = w as usize;
    let hu = h as usize;
    assert_eq!(data.len(), wu * hu);
    if sigma <= 0.0 {
        return data.to_vec();
    }
    let sigma_s = from_f32(sigma);
    let mut chan = data.to_vec();
    let mut tmp = vec![ZERO; wu * hu];
    blur_1d_parallel(&chan, &mut tmp, wu, hu, sigma_s, true);
    blur_1d_parallel(&tmp, &mut chan, wu, hu, sigma_s, false);
    chan
}

/// Sum-of-3-Gaussians approximation of an isotropic 2D exponential PSF
/// `exp(-r / decay) / (2π · decay²)`. Matches Python's
/// `fast_exponential_filter` with `n_gaussians=3` bit-for-bit (same
/// amplitudes and σ/λ ratios; relies on `gaussian_blur_channel`'s
/// FIR/IIR dispatch matching Python's). Used for the scatter-tail
/// component of halation.
pub fn exponential_filter_channel(
    data: &[Scalar],
    w: u32,
    h: u32,
    decay_constant: f32,
) -> Vec<Scalar> {
    // Python `_EXPONENTIAL_GAUSSIAN_FITS[3]` — amplitude, σ / decay.
    const FIT: [(f64, f64); 3] = [(0.1633, 0.5360), (0.6496, 1.5236), (0.1870, 2.7684)];
    let n = data.len();
    let mut result = vec![ZERO; n];
    let decay_f64 = decay_constant as f64;
    for &(amp, ratio) in &FIT {
        let sigma_k = (ratio * decay_f64) as f32;
        let component = gaussian_blur_channel(data, w, h, sigma_k);
        let amp_s = from_f64(amp);
        for (r, &v) in result.iter_mut().zip(component.iter()) {
            *r += amp_s * v;
        }
    }
    result
}

pub fn gaussian_blur(img: &ImageBuf, sigma: f32) -> ImageBuf {
    if sigma <= 0.0 {
        return img.clone();
    }

    let w = img.width as usize;
    let h = img.height as usize;
    let sigma_s = from_f32(sigma);

    // Process each channel separately for cache-friendly access
    let mut channels: Vec<Vec<Scalar>> = (0..3).map(|c| img.extract_channel(c)).collect();

    channels.par_iter_mut().for_each(|chan| {
        // Horizontal pass
        let mut tmp = vec![ZERO; w * h];
        blur_1d_parallel(chan, &mut tmp, w, h, sigma_s, true);
        // Vertical pass
        blur_1d_parallel(&tmp, chan, w, h, sigma_s, false);
    });

    let mut out = ImageBuf::new(img.width, img.height);
    for c in 0..3 {
        out.write_channel(c, &channels[c]);
    }
    out
}

/// 1D blur pass — either horizontal (along rows) or vertical (along columns).
fn blur_1d_parallel(
    src: &[Scalar],
    dst: &mut [Scalar],
    w: usize,
    h: usize,
    sigma: Scalar,
    horizontal: bool,
) {
    // Python `_dispatch_2d`: `sigma >= SMALL_SIGMA_MAX (=3.0) → IIR`,
    // strictly less → FIR. We use the same `>=` boundary so σ exactly
    // at 3.0 doesn't pick a different branch than Python.
    if sigma < from_f64(3.0) {
        fir_blur_1d(src, dst, w, h, sigma, horizontal);
    } else {
        iir_blur_1d(src, dst, w, h, sigma, horizontal);
    }
}

/// graineo: scipy.ndimage `mode='reflect'` index (d c b a | a b c d | d c b a), as the original's
/// `fast_gaussian_filter._reflect`; the port clamped to the edge pixel.
#[inline]
fn reflect_index(i: isize, n: usize) -> usize {
    let n = n as isize;
    let period = 2 * n;
    let mut j = i.rem_euclid(period);
    if j >= n {
        j = period - 1 - j;
    }
    j as usize
}

/// FIR Gaussian blur (truncated kernel). Good for small sigma.
fn fir_blur_1d(
    src: &[Scalar],
    dst: &mut [Scalar],
    w: usize,
    h: usize,
    sigma: Scalar,
    horizontal: bool,
) {
    // Python `_gaussian_kernel_1d`: `radius = int(truncate * sigma + 0.5)`
    // with `truncate=3.0`. `int(x)` on a non-negative float truncates
    // toward zero, which for `truncate·sigma + 0.5` is the standard
    // "round half up" rule. `(x + 0.5) as usize` produces the same
    // value as Python's `int(x + 0.5)` for all positive inputs we
    // care about. Rust used to use `.ceil()` here, which biases the
    // radius up by 1 when `truncate·sigma` lands at a half-integer
    // and changes the FIR kernel size — measurable parity drift.
    let radius = (from_f64(3.0) * sigma + from_f64(0.5)) as usize;
    let kernel = make_gaussian_kernel(sigma, radius);

    if horizontal {
        dst.par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row_dst)| fir_row_horizontal(&src[y * w..(y + 1) * w], row_dst, &kernel, radius));
    } else {
        dst.par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row_dst)| fir_row_vertical(src, row_dst, &kernel, radius, y, w, h));
    }
}

/// One row of the horizontal FIR pass. Every output sums its taps in ascending kernel order starting from zero, as
/// the plain per-pixel loop did (same bits); the interior runs the taps as the outer loop so the pixels vectorize.
/// On x86_64 also compiled for AVX2+FMA and chosen at run time (graineo, see MODIFICATIONS.md).
#[inline(always)]
fn fir_row_horizontal_impl(row_src: &[Scalar], row_dst: &mut [Scalar], kernel: &[Scalar], radius: usize) {
    let w = row_src.len();
    let border = |x: usize| {
        let mut sum = ZERO;
        for (ki, &kv) in kernel.iter().enumerate() {
            let sx = reflect_index(x as isize + ki as isize - radius as isize, w);
            sum += row_src[sx] * kv;
        }
        sum
    };
    if w <= 2 * radius {
        for (x, d) in row_dst.iter_mut().enumerate() {
            *d = border(x);
        }
        return;
    }
    for x in (0..radius).chain(w - radius..w) {
        row_dst[x] = border(x);
    }
    let inner = &mut row_dst[radius..w - radius];
    inner.fill(ZERO);
    for (ki, &kv) in kernel.iter().enumerate() {
        for (d, &v) in inner.iter_mut().zip(&row_src[ki..ki + w - 2 * radius]) {
            *d += v * kv;
        }
    }
}

/// Runs the AVX2+FMA build of [`fir_row_horizontal_impl`] when the CPU has both (x86_64, chosen once per process;
/// `GRAINEO_SIMD=base` forces the baseline), otherwise the baseline.
#[allow(clippy::too_many_arguments)]
fn fir_row_horizontal(row_src: &[Scalar], row_dst: &mut [Scalar], kernel: &[Scalar], radius: usize) {
    #[cfg(target_arch = "x86_64")]
    if crate::simd::avx2_fma() {
        // SAFETY: AVX2 and FMA were detected at run time.
        return unsafe { fir_row_horizontal_avx2(row_src, row_dst, kernel, radius) };
    }
    fir_row_horizontal_impl(row_src, row_dst, kernel, radius)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn fir_row_horizontal_avx2(row_src: &[Scalar], row_dst: &mut [Scalar], kernel: &[Scalar], radius: usize) {
    fir_row_horizontal_impl(row_src, row_dst, kernel, radius)
}

/// One row of the vertical FIR pass: taps outer, pixels inner (vectorizes), each output summed in ascending kernel
/// order from zero as before (same bits). AVX2+FMA version on x86_64 chosen at run time.
#[inline(always)]
fn fir_row_vertical_impl(src: &[Scalar], row_dst: &mut [Scalar], kernel: &[Scalar], radius: usize, y: usize, w: usize, h: usize) {
    row_dst.fill(ZERO);
    for (ki, &kv) in kernel.iter().enumerate() {
        let sy = reflect_index(y as isize + ki as isize - radius as isize, h);
        for (d, &v) in row_dst.iter_mut().zip(&src[sy * w..sy * w + w]) {
            *d += v * kv;
        }
    }
}

/// Runs the AVX2+FMA build of [`fir_row_vertical_impl`] when the CPU has both (x86_64, chosen once per process;
/// `GRAINEO_SIMD=base` forces the baseline), otherwise the baseline.
#[allow(clippy::too_many_arguments)]
fn fir_row_vertical(src: &[Scalar], row_dst: &mut [Scalar], kernel: &[Scalar], radius: usize, y: usize, w: usize, h: usize) {
    #[cfg(target_arch = "x86_64")]
    if crate::simd::avx2_fma() {
        // SAFETY: AVX2 and FMA were detected at run time.
        return unsafe { fir_row_vertical_avx2(src, row_dst, kernel, radius, y, w, h) };
    }
    fir_row_vertical_impl(src, row_dst, kernel, radius, y, w, h)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn fir_row_vertical_avx2(src: &[Scalar], row_dst: &mut [Scalar], kernel: &[Scalar], radius: usize, y: usize, w: usize, h: usize) {
    fir_row_vertical_impl(src, row_dst, kernel, radius, y, w, h)
}

/// Young-van Vliet recursive IIR Gaussian blur. Good for large sigma.
///
/// Reference: I.T. Young, L.J. van Vliet, "Recursive implementation of the
/// Gaussian filter", Signal Processing 44 (1995) 139-151.
fn iir_blur_1d(
    src: &[Scalar],
    dst: &mut [Scalar],
    w: usize,
    h: usize,
    sigma: Scalar,
    horizontal: bool,
) {
    // Compute IIR coefficients (Young-van Vliet, 3rd order)
    let q = if sigma >= from_f64(2.5) {
        from_f64(0.98711) * sigma - from_f64(0.96330)
    } else {
        from_f64(3.97156) - from_f64(4.14554) * (from_f64(1.0) - from_f64(0.26891) * sigma).sqrt()
    };

    let q2 = q * q;
    let q3 = q2 * q;

    let b0 =
        from_f64(1.57825) + from_f64(2.44413) * q + from_f64(1.4281) * q2 + from_f64(0.422205) * q3;
    let b1 = (from_f64(2.44413) * q + from_f64(2.85619) * q2 + from_f64(1.26661) * q3) / b0;
    let b2 = -(from_f64(1.4281) * q2 + from_f64(1.26661) * q3) / b0;
    let b3 = (from_f64(0.422205) * q3) / b0;
    let a = from_f64(1.0) - b1 - b2 - b3;

    if horizontal {
        dst.par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row_dst)| {
                let row_src = &src[y * w..(y + 1) * w];
                iir_filter_row(row_src, row_dst, a, b1, b2, b3);
            });
    } else {
        // Vertical recursive filtering has a true dependency down each column,
        // so columns are independent work items. Store them column-major first
        // to keep parallel writes contiguous, then transpose back to row-major.
        let mut col_major = vec![ZERO; w * h];
        col_major
            .par_chunks_exact_mut(h)
            .enumerate()
            .for_each(|(x, col_dst)| {
                let col_src: Vec<Scalar> = (0..h).map(|y| src[y * w + x]).collect();
                iir_filter_row(&col_src, col_dst, a, b1, b2, b3);
            });
        dst.par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row_dst)| {
                for x in 0..w {
                    row_dst[x] = col_major[x * h + y];
                }
            });
    }
}

/// Apply Young-van Vliet IIR filter to a 1D signal (forward + backward pass).
fn iir_filter_row(
    src: &[Scalar],
    dst: &mut [Scalar],
    a: Scalar,
    b1: Scalar,
    b2: Scalar,
    b3: Scalar,
) {
    let n = src.len();
    if n == 0 {
        return;
    }

    // Python parity (`_iir_horizontal` in `fast_gaussian_filter.py`):
    //
    //   forward:
    //     w1 = w2 = w3 = src[0]              (sample-replication border)
    //     for j in 0..n:
    //         w = a*src[j] + b1*w1 + b2*w2 + b3*w3
    //         dst[j] = w
    //         w3 = w2; w2 = w1; w1 = w
    //   backward:
    //     w1 = w2 = w3 = dst[n-1]            (sample-replication border)
    //     for j in (0..n).rev():
    //         w = a*dst[j] + b1*w1 + b2*w2 + b3*w3
    //         dst[j] = w
    //         w3 = w2; w2 = w1; w1 = w
    //
    // Crucially, the state is initialized to the FIRST sample (not zero),
    // and the iteration covers EVERY index in both directions (not
    // n-3..0). The previous Rust code zeroed the state and skipped the
    // last three positions in the backward pass — which produced a
    // small but visible edge bias vs. Python at every halation σ.
    let x0 = src[0];
    let mut w1 = x0;
    let mut w2 = x0;
    let mut w3 = x0;
    for j in 0..n {
        let w = a * src[j] + b1 * w1 + b2 * w2 + b3 * w3;
        dst[j] = w;
        w3 = w2;
        w2 = w1;
        w1 = w;
    }
    let xn = dst[n - 1];
    w1 = xn;
    w2 = xn;
    w3 = xn;
    for j in (0..n).rev() {
        let w = a * dst[j] + b1 * w1 + b2 * w2 + b3 * w3;
        dst[j] = w;
        w3 = w2;
        w2 = w1;
        w1 = w;
    }
}

/// Create normalized Gaussian kernel of given radius.
fn make_gaussian_kernel(sigma: Scalar, radius: usize) -> Vec<Scalar> {
    let size = 2 * radius + 1;
    let mut kernel = Vec::with_capacity(size);
    let s2 = from_f64(2.0) * sigma * sigma;

    for i in 0..size {
        let x = from_f64(i as f64) - from_f64(radius as f64);
        kernel.push((-x * x / s2).exp());
    }

    let sum: Scalar = kernel.iter().sum();
    for v in &mut kernel {
        *v /= sum;
    }
    kernel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gaussian_kernel_normalized() {
        let k = make_gaussian_kernel(from_f64(1.0), 3);
        let sum: Scalar = k.iter().sum();
        assert!((sum - from_f64(1.0)).abs() < from_f64(1e-6));
    }

    #[test]
    fn test_gaussian_blur_identity_zero_sigma() {
        let img = ImageBuf::from_data(4, 4, vec![from_f64(0.5); 4 * 4 * 3]);
        let out = gaussian_blur(&img, 0.0);
        assert_eq!(img.data, out.data);
    }

    #[test]
    fn test_gaussian_blur_uniform_image() {
        // Blurring a uniform image should return the same image
        let img = ImageBuf::from_data(8, 8, vec![from_f64(0.42); 8 * 8 * 3]);
        let out = gaussian_blur(&img, 2.0);
        for (a, b) in img.data.iter().zip(out.data.iter()) {
            assert!((a - b).abs() < from_f64(1e-4), "expected {a}, got {b}");
        }
    }
}

/// The FIR row kernels (taps outer, pixels inner; on x86_64 the AVX2+FMA version chosen at run time) against the
/// plain per-pixel loop: same order of additions per output, so the bits are the same on every machine (graineo).
#[cfg(test)]
mod fir_row_tests {
    use super::*;

    fn reference(src: &[Scalar], w: usize, h: usize, kernel: &[Scalar], radius: usize, horizontal: bool) -> Vec<Scalar> {
        let mut out = vec![ZERO; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut sum = ZERO;
                for (ki, &kv) in kernel.iter().enumerate() {
                    let v = if horizontal {
                        src[y * w + reflect_index(x as isize + ki as isize - radius as isize, w)]
                    } else {
                        src[reflect_index(y as isize + ki as isize - radius as isize, h) * w + x]
                    };
                    sum += v * kv;
                }
                out[y * w + x] = sum;
            }
        }
        out
    }

    #[test]
    fn fir_rows_match_the_per_pixel_loop() {
        for (w, h, sigma) in [(53usize, 17usize, 1.7f64), (5, 9, 2.4), (40, 3, 0.6)] {
            let src: Vec<Scalar> = (0..w * h).map(|i| from_f64(((i * 7919) % 1000) as f64 / 997.0 - 0.3)).collect();
            let sigma = from_f64(sigma);
            let radius = (from_f64(3.0) * sigma + from_f64(0.5)) as usize;
            let kernel = make_gaussian_kernel(sigma, radius);
            for horizontal in [true, false] {
                let mut got = vec![ZERO; w * h];
                for y in 0..h {
                    let row = &mut got[y * w..(y + 1) * w];
                    if horizontal {
                        fir_row_horizontal(&src[y * w..(y + 1) * w], row, &kernel, radius);
                    } else {
                        fir_row_vertical(&src, row, &kernel, radius, y, w, h);
                    }
                }
                let want = reference(&src, w, h, &kernel, radius, horizontal);
                assert!(got.iter().zip(&want).all(|(a, b)| a.to_bits() == b.to_bits()), "{w}x{h} sigma {sigma:?} horizontal {horizontal}");
            }
        }
    }
}
