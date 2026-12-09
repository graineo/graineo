//! Small building blocks of neural networks on the CPU, for graineo's own model implementations (TOPIQ today).
//! Matrix products go through [`crate::linalg`] (Accelerate on macOS, `matrixmultiply` elsewhere).
//!
//! Layout: activations are row-major `[tokens × channels]`; a feature map of `h × w` pixels is the same with
//! `tokens = h·w` (row by row), so a 1×1 convolution is a [`linear`] layer.

/// y[m×out] = x[m×inn] · Wᵀ + b, W stored `[out × inn]` (like `nn.Linear` and a 1×1 `nn.Conv2d`).
pub fn linear(x: &[f32], m: usize, w: &[f32], out: usize, inn: usize, b: Option<&[f32]>) -> Vec<f32> {
    assert_eq!(x.len(), m * inn, "linear: input does not match");
    assert_eq!(w.len(), out * inn, "linear: weight does not match");
    let mut y = vec![0f32; m * out];
    if m > 0 {
        crate::linalg::sgemm(false, true, m, out, inn, x, inn, w, inn, &mut y, out);
    }
    if let Some(b) = b {
        assert_eq!(b.len(), out, "linear: bias does not match");
        for r in y.chunks_mut(out) {
            r.iter_mut().zip(b).for_each(|(v, bb)| *v += bb);
        }
    }
    y
}

/// Layer normalization over rows of width `d`.
pub fn layer_norm(x: &mut [f32], d: usize, g: &[f32], b: &[f32], eps: f32) {
    for r in x.chunks_mut(d) {
        let mean = r.iter().map(|&v| v as f64).sum::<f64>() / d as f64;
        let var = r.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / d as f64;
        let inv = 1.0 / (var + eps as f64).sqrt();
        for (i, v) in r.iter_mut().enumerate() {
            *v = ((*v as f64 - mean) * inv) as f32 * g[i] + b[i];
        }
    }
}

/// GELU, exact form (error function), as `nn.GELU()`.
pub fn gelu(v: &mut [f32]) {
    for x in v.iter_mut() {
        *x = 0.5 * *x * (1.0 + unsafe { crate::semantic::erff(*x * std::f32::consts::FRAC_1_SQRT_2) });
    }
}

pub fn sigmoid(v: &mut [f32]) {
    for x in v.iter_mut() {
        *x = 1.0 / (1.0 + (-*x).exp());
    }
}

/// Softmax over rows of width `n`, in place.
pub fn softmax_rows(s: &mut [f32], n: usize) {
    for row in s.chunks_mut(n) {
        let m = row.iter().fold(f32::MIN, |a, &b| a.max(b));
        let mut sum = 0.0;
        for v in row.iter_mut() {
            *v = (*v - m).exp();
            sum += *v;
        }
        let inv = 1.0 / sum;
        row.iter_mut().for_each(|v| *v *= inv);
    }
}

/// Scaled dot-product attention of `heads` heads: `q` `[nq × d]`, `k`/`v` `[nk × d]` (rows with leading
/// dimension `ld`), optional additive `bias` per head `[heads × nq × nk]`. Returns the context `[nq × d]`.
#[allow(clippy::too_many_arguments)]
pub fn attend(q: &[f32], nq: usize, k: &[f32], v: &[f32], nk: usize, d: usize, ld: usize, heads: usize, bias: Option<&[f32]>) -> Vec<f32> {
    let hd = d / heads;
    let scale = 1.0 / (hd as f32).sqrt();
    let mut ctx = vec![0f32; nq * d];
    let mut s = vec![0f32; nq * nk];
    let mut out = vec![0f32; nq * hd];
    for h in 0..heads {
        crate::linalg::sgemm(false, true, nq, nk, hd, &q[h * hd..], ld, &k[h * hd..], ld, &mut s, nk);
        match bias {
            Some(b) => s.iter_mut().zip(&b[h * nq * nk..(h + 1) * nq * nk]).for_each(|(x, b)| *x = *x * scale + b),
            None => s.iter_mut().for_each(|x| *x *= scale),
        }
        softmax_rows(&mut s, nk);
        crate::linalg::sgemm(false, false, nq, hd, nk, &s, nk, &v[h * hd..], ld, &mut out, hd);
        for i in 0..nq {
            ctx[i * d + h * hd..i * d + (h + 1) * hd].copy_from_slice(&out[i * hd..(i + 1) * hd]);
        }
    }
    ctx
}

/// Weights of `nn.MultiheadAttention` (packed input projection `[3d × d]`: queries, keys, values).
pub struct MultiHead<'a> {
    pub in_w: &'a [f32],
    pub in_b: &'a [f32],
    pub out_w: &'a [f32],
    pub out_b: &'a [f32],
    pub heads: usize,
}

impl MultiHead<'_> {
    /// Attention of the queries `[nq × d]` over `kv` `[nk × d]` (keys and values from the same rows).
    pub fn forward(&self, q: &[f32], nq: usize, kv: &[f32], nk: usize, d: usize) -> Vec<f32> {
        let qq = linear(q, nq, &self.in_w[..d * d], d, d, Some(&self.in_b[..d]));
        let kk = linear(kv, nk, &self.in_w[d * d..2 * d * d], d, d, Some(&self.in_b[d..2 * d]));
        let vv = linear(kv, nk, &self.in_w[2 * d * d..], d, d, Some(&self.in_b[2 * d..]));
        let ctx = attend(&qq, nq, &kk, &vv, nk, d, d, self.heads, None);
        linear(&ctx, nq, self.out_w, d, d, Some(self.out_b))
    }
}

/// 3×3 convolution with padding 1 and stride 1 on a feature map `[h·w × cin]`; weight `[cout × cin × 3 × 3]`.
pub fn conv3x3(x: &[f32], h: usize, w: usize, cin: usize, weight: &[f32], bias: &[f32], cout: usize) -> Vec<f32> {
    assert_eq!(x.len(), h * w * cin);
    // im2col: one row per pixel, columns in the weight's order (channel, ky, kx)
    let k = cin * 9;
    let mut cols = vec![0f32; h * w * k];
    for y in 0..h {
        for xx in 0..w {
            let row = &mut cols[(y * w + xx) * k..(y * w + xx + 1) * k];
            for ky in 0..3 {
                let sy = y as isize + ky as isize - 1;
                if sy < 0 || sy >= h as isize {
                    continue;
                }
                for kx in 0..3 {
                    let sx = xx as isize + kx as isize - 1;
                    if sx < 0 || sx >= w as isize {
                        continue;
                    }
                    let src = &x[(sy as usize * w + sx as usize) * cin..][..cin];
                    for (c, v) in src.iter().enumerate() {
                        row[c * 9 + ky * 3 + kx] = *v;
                    }
                }
            }
        }
    }
    linear(&cols, h * w, weight, cout, k, Some(bias))
}

/// Mean over blocks of `f × f` pixels: `[h·w × c]` → `[(h/f)·(w/f) × c]` (adaptive average pooling when the size
/// divides evenly).
pub fn avg_pool(x: &[f32], h: usize, w: usize, c: usize, f: usize) -> Vec<f32> {
    let (oh, ow) = (h / f, w / f);
    let mut out = vec![0f32; oh * ow * c];
    let inv = 1.0 / (f * f) as f32;
    for oy in 0..oh {
        for ox in 0..ow {
            let o = &mut out[(oy * ow + ox) * c..][..c];
            for dy in 0..f {
                for dx in 0..f {
                    let s = &x[((oy * f + dy) * w + ox * f + dx) * c..][..c];
                    o.iter_mut().zip(s).for_each(|(a, b)| *a += b);
                }
            }
            o.iter_mut().for_each(|a| *a *= inv);
        }
    }
    out
}

/// Bicubic resampling of a 1-D signal to `n` samples, as `F.interpolate(mode='bicubic', align_corners=False)`
/// (cubic convolution with a = −0.75, borders repeated, no antialiasing).
pub fn bicubic_1d(src: &[f32], n: usize) -> Vec<f32> {
    let a = -0.75f64;
    let cubic1 = |x: f64| ((a + 2.0) * x - (a + 3.0)) * x * x + 1.0;
    let cubic2 = |x: f64| ((a * x - 5.0 * a) * x + 8.0 * a) * x - 4.0 * a;
    let len = src.len() as isize;
    let scale = src.len() as f64 / n as f64;
    (0..n)
        .map(|i| {
            let real = scale * (i as f64 + 0.5) - 0.5;
            let i0 = real.floor();
            let t = real - i0;
            let w = [cubic2(t + 1.0), cubic1(t), cubic1(1.0 - t), cubic2(2.0 - t)];
            (0..4)
                .map(|k| {
                    let idx = (i0 as isize - 1 + k as isize).clamp(0, len - 1) as usize;
                    w[k] * src[idx] as f64
                })
                .sum::<f64>() as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conv3x3_matches_direct_sum() {
        let (h, w, cin, cout) = (4, 5, 3, 2);
        let x: Vec<f32> = (0..h * w * cin).map(|i| (i as f32 * 0.37).sin()).collect();
        let wt: Vec<f32> = (0..cout * cin * 9).map(|i| (i as f32 * 0.11).cos()).collect();
        let b = [0.5, -0.25];
        let y = conv3x3(&x, h, w, cin, &wt, &b, cout);
        for oy in 0..h {
            for ox in 0..w {
                for o in 0..cout {
                    let mut s = b[o] as f64;
                    for c in 0..cin {
                        for ky in 0..3 {
                            for kx in 0..3 {
                                let (sy, sx) = (oy as isize + ky as isize - 1, ox as isize + kx as isize - 1);
                                if sy >= 0 && sy < h as isize && sx >= 0 && sx < w as isize {
                                    s += (wt[((o * cin + c) * 3 + ky) * 3 + kx] * x[(sy as usize * w + sx as usize) * cin + c]) as f64;
                                }
                            }
                        }
                    }
                    assert!((y[(oy * w + ox) * cout + o] as f64 - s).abs() < 1e-4);
                }
            }
        }
    }

    #[test]
    fn bicubic_keeps_constants_and_matches_known_values() {
        assert!(bicubic_1d(&[2.0; 32], 12).iter().all(|v| (v - 2.0).abs() < 1e-6));
        // same size: identity
        let s: Vec<f32> = (0..8).map(|i| (i * i) as f32).collect();
        assert!(bicubic_1d(&s, 8).iter().zip(&s).all(|(a, b)| (a - b).abs() < 1e-5));
        // a linear ramp stays linear inside (cubic convolution reproduces lines away from the borders)
        let r: Vec<f32> = (0..32).map(|i| i as f32).collect();
        let o = bicubic_1d(&r, 16);
        for (i, v) in o.iter().enumerate().take(14).skip(2) {
            assert!((v - (2.0 * i as f32 + 0.5)).abs() < 1e-4, "{i}: {v}");
        }
    }

    #[test]
    fn avg_pool_means_blocks() {
        let x: Vec<f32> = (0..16).map(|i| i as f32).collect();
        assert_eq!(avg_pool(&x, 4, 4, 1, 2), vec![2.5, 4.5, 10.5, 12.5]);
    }
}
