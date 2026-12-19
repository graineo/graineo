//! Every kernel of nn_gpu against a plain processor reference written here (sums in f64). Skipped without a card.
//!
//! `cargo test --release -p nn_gpu --test kernels -- --nocapture`; on a second backend through
//! `scripts/gpu-equivalence.sh` (Metal and lavapipe).

use nn_gpu::{Act, Attention, Conv, ConvMap, Graph, Out, View};

fn data(len: usize, seed: u32) -> Vec<f32> {
    let mut s = seed.wrapping_mul(2654435761).wrapping_add(1);
    (0..len)
        .map(|_| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (s >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        })
        .collect()
}

fn close(got: &[f32], want: &[f32], tol: f32, what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: length");
    let worst = got.iter().zip(want).map(|(g, w)| (g - w).abs() / (1.0 + w.abs())).fold(0.0f32, f32::max);
    eprintln!("{what}: worst relative difference {worst:.2e}");
    assert!(worst <= tol, "{what}: worst relative difference {worst}");
}

fn act(x: f64, a: Act) -> f64 {
    match a {
        Act::None => x,
        Act::Relu => x.max(0.0),
        Act::Leaky(s) => {
            if x < 0.0 {
                x * s as f64
            } else {
                x
            }
        }
        Act::Sigmoid => 1.0 / (1.0 + (-x).exp()),
        Act::Gelu => 0.5 * x * (1.0 + erf(x / std::f64::consts::SQRT_2)),
    }
}

fn erf(x: f64) -> f64 {
    // Abramowitz & Stegun 7.1.26 is not precise enough for a reference: series / continued fraction via libm-free
    // integration (Simpson) is plenty for the test's tolerance
    let n = 2000;
    let h = x / n as f64;
    let f = |t: f64| (-t * t).exp();
    let mut s = f(0.0) + f(x);
    for i in 1..n {
        s += f(i as f64 * h) * if i % 2 == 1 { 4.0 } else { 2.0 };
    }
    s * h / 3.0 * 2.0 / std::f64::consts::PI.sqrt()
}

/// Reference convolution of planar maps (k×k, stride 1, zero padding k/2).
#[allow(clippy::too_many_arguments)]
fn conv_ref(x: &[f32], h: usize, w: usize, cin: usize, cout: usize, k: usize, wt: &[f32], bias: &[f32], a: Act) -> Vec<f32> {
    let r = (k / 2) as isize;
    let mut out = vec![0f32; cout * h * w];
    for o in 0..cout {
        for y in 0..h {
            for xx in 0..w {
                let mut s = bias[o] as f64;
                for c in 0..cin {
                    for ky in 0..k {
                        for kx in 0..k {
                            let (sy, sx) = (y as isize + ky as isize - r, xx as isize + kx as isize - r);
                            if sy >= 0 && sy < h as isize && sx >= 0 && sx < w as isize {
                                s += wt[o * cin * k * k + c * k * k + ky * k + kx] as f64 * x[c * h * w + sy as usize * w + sx as usize] as f64;
                            }
                        }
                    }
                }
                out[o * h * w + y * w + xx] = act(s, a) as f32;
            }
        }
    }
    out
}

/// Runs a recording and reads `n` values of `out` from `offset`.
fn run(g: Graph, out: &wgpu::Buffer, offset: usize, n: usize) -> Vec<f32> {
    let m = g.finish_for_test();
    m.run(&[], &[(out, offset, n)]).expect("run").remove(0)
}

#[test]
fn convolutions_match() {
    // shapes of the denoiser (first layer of 3 channels, narrow and wide layers, offsets into larger buffers)
    for &(h, w, cin, cout, k, a) in &[(20usize, 24usize, 3usize, 32usize, 3usize, Act::Leaky(0.2)), (16, 16, 32, 32, 3, Act::Leaky(0.2)), (8, 12, 64, 130, 3, Act::None), (12, 8, 40, 3, 1, Act::Relu), (33, 36, 16, 96, 3, Act::None)] {
        let Some(mut g) = Graph::for_test("nn test") else { return };
        let (x, wt, bias) = (data(cin * h * w, 1), data(cout * cin * k * k, 2), data(cout, 3));
        let xb = g.upload(&[vec![9.0; 7], x.clone()].concat());
        let out = g.buffer(5 + cout * h * w);
        g.conv(&Conv { input: View::at(&xb, 7), output: View::at(&out, 5), h, w, cin, cout, k, weights: &wt, bias: &bias, act: a, up: false });
        let narrow = g.narrow_kernel();
        let got = run(g, &out, 5, cout * h * w);
        close(&got, &conv_ref(&x, h, w, cin, cout, k, &wt, &bias, a), 2e-5, &format!("conv {k}×{k} {cin}→{cout} {h}×{w} {a:?} (narrow kernel {narrow})"));
    }
}

#[test]
fn transposed_convolution_matches() {
    let (h, w, cin, cout) = (6usize, 8usize, 24usize, 10usize);
    let Some(mut g) = Graph::for_test("nn test") else { return };
    let (x, wt, bias) = (data(cin * h * w, 4), data(4 * cout * cin, 5), data(cout, 6));
    let xb = g.upload(&x);
    let out = g.buffer(cout * 4 * h * w);
    g.conv(&Conv { input: (&xb).into(), output: (&out).into(), h, w, cin, cout, k: 2, weights: &wt, bias: &bias, act: Act::None, up: true });
    let got = run(g, &out, 0, cout * 4 * h * w);
    let mut want = vec![0f32; cout * 4 * h * w];
    for o in 0..cout {
        for y in 0..2 * h {
            for xx in 0..2 * w {
                let sub = (y % 2) * 2 + xx % 2;
                let s: f64 = (0..cin).map(|c| wt[(o * 4 + sub) * cin + c] as f64 * x[c * h * w + (y / 2) * w + xx / 2] as f64).sum();
                want[o * 4 * h * w + y * 2 * w + xx] = (s + bias[o] as f64) as f32;
            }
        }
    }
    close(&got, &want, 2e-5, "transposed 2×2 convolution");
}

#[test]
fn batch_norm_folds_into_the_convolution() {
    let (cout, per) = (3usize, 4usize);
    let (mut wt, mut bias) = (data(cout * per, 7), data(cout, 8));
    let (gamma, beta, mean, var) = (data(cout, 9), data(cout, 10), data(cout, 11), data(cout, 12).iter().map(|v| v.abs() + 0.1).collect::<Vec<_>>());
    let x = data(per, 13);
    let before: Vec<f32> = (0..cout).map(|o| {
        let s: f32 = (0..per).map(|i| wt[o * per + i] * x[i]).sum::<f32>() + bias[o];
        (s - mean[o]) / (var[o] + 1e-5).sqrt() * gamma[o] + beta[o]
    }).collect();
    nn_gpu::fold_batch_norm(&mut wt, &mut bias, &gamma, &beta, &mean, &var, 1e-5);
    let after: Vec<f32> = (0..cout).map(|o| (0..per).map(|i| wt[o * per + i] * x[i]).sum::<f32>() + bias[o]).collect();
    close(&after, &before, 1e-5, "batch norm folded");
}

#[test]
fn pooling_matches() {
    let (c, h, w) = (3usize, 4usize, 5usize);
    for (k, mean) in [(2usize, false), (2, true), (3, true)] {
        let Some(mut g) = Graph::for_test("nn test") else { return };
        let x = data(c * h * k * w * k, 14);
        let xb = g.upload(&x);
        let out = g.buffer(c * h * w);
        g.pool((&xb).into(), (&out).into(), c, h, w, k, mean);
        let got = run(g, &out, 0, c * h * w);
        let mut want = vec![0f32; c * h * w];
        for ch in 0..c {
            for y in 0..h {
                for xx in 0..w {
                    let v: Vec<f32> = (0..k * k).map(|i| x[ch * h * k * w * k + (y * k + i / k) * w * k + xx * k + i % k]).collect();
                    want[ch * h * w + y * w + xx] = if mean { v.iter().sum::<f32>() / (k * k) as f32 } else { v.iter().cloned().fold(f32::MIN, f32::max) };
                }
            }
        }
        close(&got, &want, 1e-6, &format!("pool {k}×{k} mean {mean}"));
    }
}

#[test]
fn matrix_product_matches() {
    for &(m, n, k, how) in &[(130usize, 70usize, 48usize, Out::Store(Act::None)), (64, 64, 16, Out::Store(Act::Gelu)), (9, 1, 576, Out::Store(Act::Sigmoid)), (200, 96, 33, Out::Add), (31, 17, 5, Out::Store(Act::Leaky(0.1)))] {
        let Some(mut g) = Graph::for_test("nn test") else { return };
        let (x, w, bias, start) = (data(m * k, 15), data(n * k, 16), data(n, 17), data(m * n, 18));
        let (xb, wb, bb) = (g.upload(&x), g.upload(&w), g.upload(&bias));
        let out = g.upload(&start);
        g.gemm(&xb, m, k, 0, &wb, 0, n, k, Some((&bb, 0)), &out, n, how);
        let got = run(g, &out, 0, m * n);
        let mut want = vec![0f32; m * n];
        for i in 0..m {
            for j in 0..n {
                let s = bias[j] as f64 + (0..k).map(|q| x[i * k + q] as f64 * w[j * k + q] as f64).sum::<f64>();
                want[i * n + j] = match how {
                    Out::Store(a) => act(s, a) as f32,
                    Out::Add => (s + start[i * n + j] as f64) as f32,
                };
            }
        }
        close(&got, &want, 1e-5, &format!("gemm {m}×{n}×{k} {how:?}"));
    }
}

#[test]
fn normalisations_and_softmax_match() {
    let Some(mut g) = Graph::for_test("nn test") else { return };
    // layer norm
    let (rows, d) = (37usize, 300usize);
    let (x, gamma, beta) = (data(rows * d, 19), data(d, 20), data(d, 21));
    let (xb, gb, bb) = (g.upload(&x), g.upload(&gamma), g.upload(&beta));
    let ln = g.buffer(rows * d);
    g.layer_norm(&xb, rows, d, &gb, &bb, 1e-5, &ln);
    // group norm: 2 images, 12 channels in 4 groups, planes of 7 × 9, then GELU
    let (images, ch, groups, plane) = (2usize, 12usize, 4usize, 63usize);
    let (y, gg, gbt) = (data(images * ch * plane, 22), data(ch, 23), data(ch, 24));
    let (yb, ggb, gbb) = (g.upload(&y), g.upload(&gg), g.upload(&gbt));
    let gn = g.buffer(images * ch * plane);
    g.group_norm(&yb, &gn, images, ch, groups, plane, &ggb, &gbb, 1e-5, Act::Gelu);
    // softmax
    let (srows, sd) = (5usize, 1000usize);
    let z: Vec<f32> = data(srows * sd, 25).iter().map(|v| v * 20.0).collect();
    let zb = g.upload(&z);
    let sm = g.buffer(srows * sd);
    g.softmax(&zb, srows, sd, &sm);
    let m = g.finish_for_test();
    let got = m.run(&[], &[(&ln, 0, rows * d), (&gn, 0, images * ch * plane), (&sm, 0, srows * sd)]).unwrap();
    let norm = |v: &[f32]| {
        let mean = v.iter().map(|x| *x as f64).sum::<f64>() / v.len() as f64;
        let var = v.iter().map(|x| (*x as f64 - mean).powi(2)).sum::<f64>() / v.len() as f64;
        (mean, 1.0 / (var + 1e-5).sqrt())
    };
    let mut want = vec![0f32; rows * d];
    for r in 0..rows {
        let (mean, inv) = norm(&x[r * d..(r + 1) * d]);
        for i in 0..d {
            want[r * d + i] = ((x[r * d + i] as f64 - mean) * inv * gamma[i] as f64 + beta[i] as f64) as f32;
        }
    }
    close(&got[0], &want, 1e-5, "layer norm");
    let cg = ch / groups;
    let mut want = vec![0f32; images * ch * plane];
    for im in 0..images {
        for gr in 0..groups {
            let base = im * ch * plane + gr * cg * plane;
            let (mean, inv) = norm(&y[base..base + cg * plane]);
            for i in 0..cg * plane {
                let c = gr * cg + i / plane;
                want[base + i] = act((y[base + i] as f64 - mean) * inv * gg[c] as f64 + gbt[c] as f64, Act::Gelu) as f32;
            }
        }
    }
    close(&got[1], &want, 1e-5, "group norm + GELU");
    let mut want = vec![0f32; srows * sd];
    for r in 0..srows {
        let row = &z[r * sd..(r + 1) * sd];
        let mx = row.iter().cloned().fold(f32::MIN, f32::max) as f64;
        let s: f64 = row.iter().map(|v| (*v as f64 - mx).exp()).sum();
        for i in 0..sd {
            want[r * sd + i] = ((row[i] as f64 - mx).exp() / s) as f32;
        }
    }
    close(&got[2], &want, 1e-5, "softmax");
}

#[test]
fn attention_matches() {
    // global attention of any length (queries and keys not multiples of the chunks), heads of 16, 32 and 64, and
    // windowed attention with a gather table, region mask and relative bias
    for &(n, nk, heads, hd, windowed) in &[(50usize, 37usize, 3usize, 16usize, false), (130, 130, 2, 32, false), (65, 20, 2, 64, false), (16, 16, 2, 32, true)] {
        let Some(mut g) = Graph::for_test("nn test") else { return };
        let c = heads * hd;
        let windows = if windowed { 4 } else { 1 };
        let (q, kv) = (data(windows * n * c, 26), data(windows * nk * 2 * c, 27));
        let bias = data(heads * n * nk, 28);
        // windows: tokens of window w are a permutation of the map; regions alternate per 3 tokens
        let tokens: Vec<u32> = (0..(windows * n) as u32).map(|i| (i * 7) % (windows * n) as u32).collect();
        let regions: Vec<u32> = (0..(windows * n) as u32).map(|i| (i / 3) % 2).collect();
        let (qb, kvb, bb) = (g.upload(&q), g.upload(&kv), g.upload(&bias));
        let out = g.buffer(windows * n * c);
        g.attention(&Attention {
            q: (View::at(&qb, 0), c),
            k: (View::at(&kvb, 0), 2 * c),
            v: (View::at(&kvb, c), 2 * c),
            out: &out,
            o_ld: c,
            windows,
            n,
            nk,
            heads,
            hd,
            tables: windowed.then_some((&tokens[..], &regions[..], true)),
            bias: windowed.then_some(&bb),
            scale: None,
        });
        let got = run(g, &out, 0, windows * n * c);
        let mut want = vec![0f32; windows * n * c];
        let tok = |w: usize, j: usize| if windowed { tokens[w * n + j] as usize } else { w * n + j };
        for w in 0..windows {
            for h in 0..heads {
                for i in 0..n {
                    let ti = tok(w, i);
                    let mut s: Vec<f64> = (0..nk)
                        .map(|j| {
                            let tj = tok(w, j);
                            let mut d: f64 = (0..hd).map(|e| q[ti * c + h * hd + e] as f64 * kv[tj * 2 * c + h * hd + e] as f64).sum::<f64>() / (hd as f64).sqrt();
                            if windowed {
                                d += bias[(h * n + i) * nk + j] as f64;
                                if regions[w * n + i] != regions[w * n + j] {
                                    d -= 100.0;
                                }
                            }
                            d
                        })
                        .collect();
                    let mx = s.iter().cloned().fold(f64::MIN, f64::max);
                    s.iter_mut().for_each(|v| *v = (*v - mx).exp());
                    let sum: f64 = s.iter().sum();
                    for e in 0..hd {
                        want[ti * c + h * hd + e] = ((0..nk).map(|j| s[j] * kv[tok(w, j) * 2 * c + c + h * hd + e] as f64).sum::<f64>() / sum) as f32;
                    }
                }
            }
        }
        close(&got, &want, 1e-5, &format!("attention {n}×{nk}, {heads} heads of {hd}, windowed {windowed}"));
    }
}

#[test]
fn resampling_and_elementwise_match() {
    let Some(mut g) = Graph::for_test("nn test") else { return };
    let (c, ih, iw, oh, ow) = (2usize, 5usize, 7usize, 12usize, 9usize);
    let x = data(c * ih * iw, 29);
    let xb = g.upload(&x);
    let half = g.buffer(c * oh * ow);
    let corners = g.buffer(c * oh * ow);
    g.resize_bilinear((&xb).into(), c, ih, iw, (&half).into(), oh, ow, false);
    g.resize_bilinear((&xb).into(), c, ih, iw, (&corners).into(), oh, ow, true);
    let pts: Vec<f32> = vec![0.5, 0.5, 3.2, 1.7, -0.3, 2.0, 6.9, 4.9, 7.4, 0.1];
    let pb = g.upload(&pts);
    let samples = g.buffer(c * 5);
    g.sample_bilinear((&xb).into(), c, ih, iw, &pb, 5, (&samples).into());
    let (a, b) = (data(100, 30), data(100, 31));
    let (ab, bb) = (g.upload(&a), g.upload(&b));
    let prod = g.buffer(100);
    g.mul((&ab).into(), (&bb).into(), (&prod).into(), 100, Act::Sigmoid);
    let sum = g.buffer(100);
    g.sum((&ab).into(), (&bb).into(), (&sum).into(), 100, Act::Relu);
    g.add((&ab).into(), (&sum).into(), 100);
    let m = g.finish_for_test();
    let got = m.run(&[], &[(&half, 0, c * oh * ow), (&corners, 0, c * oh * ow), (&samples, 0, c * 5), (&prod, 0, 100), (&sum, 0, 100)]).unwrap();
    let at = |ch: usize, fy: f64, fx: f64| {
        let (y0, x0) = ((fy.floor() as usize).min(ih - 1), (fx.floor() as usize).min(iw - 1));
        let (y1, x1) = ((y0 + 1).min(ih - 1), (x0 + 1).min(iw - 1));
        let (ty, tx) = (fy - y0 as f64, fx - x0 as f64);
        let v = |y: usize, xx: usize| x[ch * ih * iw + y * iw + xx] as f64;
        (v(y0, x0) * (1.0 - tx) + v(y0, x1) * tx) * (1.0 - ty) + (v(y1, x0) * (1.0 - tx) + v(y1, x1) * tx) * ty
    };
    let mut want_half = vec![0f32; c * oh * ow];
    let mut want_corners = vec![0f32; c * oh * ow];
    for ch in 0..c {
        for y in 0..oh {
            for xx in 0..ow {
                let fy = ((y as f64 + 0.5) * ih as f64 / oh as f64 - 0.5).max(0.0);
                let fx = ((xx as f64 + 0.5) * iw as f64 / ow as f64 - 0.5).max(0.0);
                want_half[ch * oh * ow + y * ow + xx] = at(ch, fy, fx) as f32;
                want_corners[ch * oh * ow + y * ow + xx] = at(ch, y as f64 * (ih - 1) as f64 / (oh - 1) as f64, xx as f64 * (iw - 1) as f64 / (ow - 1) as f64) as f32;
            }
        }
    }
    close(&got[0], &want_half, 1e-5, "resize bilinear (half-pixel)");
    close(&got[1], &want_corners, 1e-5, "resize bilinear (corners)");
    let mut want = vec![0f32; c * 5];
    for ch in 0..c {
        for p in 0..5 {
            let (fx, fy) = (pts[2 * p] as f64 - 0.5, pts[2 * p + 1] as f64 - 0.5);
            let (x0, y0) = (fx.floor() as isize, fy.floor() as isize);
            let mut s = 0.0;
            for dy in 0..2isize {
                for dx in 0..2isize {
                    let (yy, xx) = (y0 + dy, x0 + dx);
                    if yy >= 0 && yy < ih as isize && xx >= 0 && xx < iw as isize {
                        let wy = if dy == 1 { fy - y0 as f64 } else { 1.0 - (fy - y0 as f64) };
                        let wx = if dx == 1 { fx - x0 as f64 } else { 1.0 - (fx - x0 as f64) };
                        s += wy * wx * x[ch * ih * iw + yy as usize * iw + xx as usize] as f64;
                    }
                }
            }
            want[ch * 5 + p] = s as f32;
        }
    }
    close(&got[2], &want, 1e-5, "bilinear samples");
    let want: Vec<f32> = a.iter().zip(&b).map(|(x, y)| act((*x * *y) as f64, Act::Sigmoid) as f32).collect();
    close(&got[3], &want, 1e-6, "mul + sigmoid");
    let want: Vec<f32> = a.iter().zip(&b).map(|(x, y)| (*x + *y).max(0.0) + x).collect();
    close(&got[4], &want, 1e-6, "sum + relu, add");
}

#[test]
fn token_map_kernels_match() {
    let Some(mut g) = Graph::for_test("nn test") else { return };
    let (r, c) = (6usize, 5usize);
    let x = data(r * r * c, 32);
    let xb = g.upload(&x);
    let merged = g.buffer(r * r * c);
    g.merge(&xb, r, c, &merged);
    let cols = g.buffer(r * r * c * 9);
    g.im2col(&xb, r, r, c, &cols);
    let d = 3usize;
    let (split, gate) = (data(r * r * 2 * d, 33), data(r * r, 34));
    let (sb, gb) = (g.upload(&split), g.upload(&gate));
    let pooled = g.buffer(9 * d);
    g.gate_pool(&sb, &gb, r, d, 2, &pooled);
    let m = g.finish_for_test();
    let got = m.run(&[], &[(&merged, 0, r * r * c), (&cols, 0, r * r * c * 9), (&pooled, 0, 9 * d)]).unwrap();
    let h = r / 2;
    let mut want = vec![0f32; r * r * c];
    for i in 0..h {
        for j in 0..h {
            for (q, (dy, dx)) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
                let o = (2 * i + dy) * r + 2 * j + dx;
                want[(i * h + j) * 4 * c + q * c..][..c].copy_from_slice(&x[o * c..(o + 1) * c]);
            }
        }
    }
    close(&got[0], &want, 0.0, "merge");
    let mut want = vec![0f32; r * r * c * 9];
    for p in 0..r * r {
        for ch in 0..c {
            for kk in 0..9 {
                let (sy, sx) = ((p / r) as isize + (kk / 3) as isize - 1, (p % r) as isize + (kk % 3) as isize - 1);
                if sy >= 0 && sy < r as isize && sx >= 0 && sx < r as isize {
                    want[p * c * 9 + ch * 9 + kk] = x[(sy as usize * r + sx as usize) * c + ch];
                }
            }
        }
    }
    close(&got[1], &want, 0.0, "im2col");
    let mut want = vec![0f32; 9 * d];
    for oy in 0..3 {
        for ox in 0..3 {
            for dd in 0..d {
                let mut s = 0.0;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let t = (oy * 2 + dy) * r + ox * 2 + dx;
                        s += act(split[t * 2 * d + dd] as f64, Act::Gelu) * act(gate[t] as f64, Act::Sigmoid);
                    }
                }
                want[(oy * 3 + ox) * d + dd] = (s / 4.0) as f32;
            }
        }
    }
    close(&got[2], &want, 1e-5, "gated pooling");
}

#[test]
fn rectangular_merge_and_transpose_match() {
    let Some(mut g) = Graph::for_test("nn test") else { return };
    let (h, w, c) = (4usize, 6usize, 3usize);
    let x = data(h * w * c, 40);
    let xb = g.upload(&x);
    let merged = g.buffer(h * w * c);
    g.merge_rect(&xb, h, w, c, &merged);
    let (rows, cols) = (7usize, 5usize);
    let y = data(rows * cols + 3, 41);
    let yb = g.upload(&y);
    let t = g.buffer(rows * cols + 2);
    g.transpose(View::at(&yb, 3), rows, cols, View::at(&t, 2));
    let m = g.finish_for_test();
    let got = m.run(&[], &[(&merged, 0, h * w * c), (&t, 2, rows * cols)]).unwrap();
    let (h2, w2) = (h / 2, w / 2);
    let mut want = vec![0f32; h * w * c];
    for i in 0..h2 {
        for j in 0..w2 {
            for (q, (dy, dx)) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
                let o = (2 * i + dy) * w + 2 * j + dx;
                want[(i * w2 + j) * 4 * c + q * c..][..c].copy_from_slice(&x[o * c..(o + 1) * c]);
            }
        }
    }
    close(&got[0], &want, 0.0, "rectangular merge");
    let want: Vec<f32> = (0..cols).flat_map(|cc| (0..rows).map(move |r| (r, cc))).map(|(r, cc)| y[3 + r * cols + cc]).collect();
    close(&got[1], &want, 0.0, "transpose");
}

#[test]
fn deformable_attention_matches() {
    let Some(mut g) = Graph::for_test("nn test") else { return };
    let (d, heads, points) = (8usize, 2usize, 3usize);
    let levels = [(2usize, 3usize, 0usize), (4, 5, 6)];
    let tokens = 6 + 20;
    let nl = levels.len();
    let values = data(tokens * d, 50);
    // offsets of a few cells, some outside the level
    let offsets: Vec<f32> = data(tokens * heads * nl * points * 2, 51).iter().map(|v| v * 5.0).collect();
    let mut weights = data(tokens * heads * nl * points, 52);
    weights.iter_mut().for_each(|v| *v = v.abs());
    let (vb, ob, wb) = (g.upload(&values), g.upload(&offsets), g.upload(&weights));
    let out = g.buffer(tokens * d);
    g.deform_attention(&vb, &ob, &wb, tokens, d, heads, points, &levels, &out);
    let got = run(g, &out, 0, tokens * d);
    let hd = d / heads;
    let mut want = vec![0f32; tokens * d];
    for q in 0..tokens {
        let &(qh, qw, qs) = levels.iter().find(|l| q >= l.2 && q < l.2 + l.0 * l.1).unwrap();
        let (rx, ry) = ((((q - qs) % qw) as f64 + 0.5) / qw as f64, (((q - qs) / qw) as f64 + 0.5) / qh as f64);
        for h in 0..heads {
            for (l, &(lh, lw, ls)) in levels.iter().enumerate() {
                for p in 0..points {
                    let i = ((q * heads + h) * nl + l) * points + p;
                    let px = (rx + offsets[2 * i] as f64 / lw as f64) * lw as f64 - 0.5;
                    let py = (ry + offsets[2 * i + 1] as f64 / lh as f64) * lh as f64 - 0.5;
                    let (x0, y0) = (px.floor(), py.floor());
                    let (tx, ty) = (px - x0, py - y0);
                    for (dy, dx, f) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (0, 1, tx * (1.0 - ty)), (1, 0, (1.0 - tx) * ty), (1, 1, tx * ty)] {
                        let (xx, yy) = (x0 as isize + dx, y0 as isize + dy);
                        if xx < 0 || yy < 0 || xx >= lw as isize || yy >= lh as isize {
                            continue;
                        }
                        for c in 0..hd {
                            want[q * d + h * hd + c] += (weights[i] as f64 * f * values[(ls + yy as usize * lw + xx as usize) * d + h * hd + c] as f64) as f32;
                        }
                    }
                }
            }
        }
    }
    close(&got, &want, 1e-5, "deformable attention");
}

#[test]
fn mask_bias_matches() {
    let Some(mut g) = Graph::for_test("nn test") else { return };
    let (rows, n, heads) = (3usize, 300usize, 2usize);
    let mut logits = data(rows * n, 60);
    // the last row is blocked everywhere: it must stay open
    logits[2 * n..].iter_mut().for_each(|v| *v = -v.abs() - 0.1);
    let lb = g.upload(&logits);
    let out = g.buffer(heads * rows * n);
    g.mask_bias(&lb, rows, n, heads, &out);
    let got = run(g, &out, 0, heads * rows * n);
    let mut want = vec![0f32; heads * rows * n];
    for r in 0..rows {
        let any = logits[r * n..(r + 1) * n].iter().any(|v| *v >= 0.0);
        for j in 0..n {
            let v = if any && logits[r * n + j] < 0.0 { -1e30 } else { 0.0 };
            for h in 0..heads {
                want[(h * rows + r) * n + j] = v;
            }
        }
    }
    assert_eq!(got, want, "mask bias");
}

/// Reference convolution of pixel-major maps (k×k, stride 1 or 2, zero padding k/2), weights `[cout][cin][k][k]`.
#[allow(clippy::too_many_arguments)]
fn conv_map_ref(x: &[f32], ih: usize, iw: usize, cin: usize, cout: usize, k: usize, stride: usize, wt: &[f32], bias: &[f32], relu_in: bool, relu_out: bool, res: Option<&[f32]>) -> Vec<f32> {
    let pad = k / 2;
    let (oh, ow) = ((ih + 2 * pad - k) / stride + 1, (iw + 2 * pad - k) / stride + 1);
    let mut out = vec![0f32; oh * ow * cout];
    for oy in 0..oh {
        for ox in 0..ow {
            for o in 0..cout {
                let mut s = bias[o] as f64;
                for ky in 0..k {
                    for kx in 0..k {
                        let (sy, sx) = ((oy * stride + ky) as isize - pad as isize, (ox * stride + kx) as isize - pad as isize);
                        if sy < 0 || sy >= ih as isize || sx < 0 || sx >= iw as isize {
                            continue;
                        }
                        for c in 0..cin {
                            let v = x[(sy as usize * iw + sx as usize) * cin + c];
                            let v = if relu_in { v.max(0.0) } else { v };
                            s += wt[((o * cin + c) * k + ky) * k + kx] as f64 * v as f64;
                        }
                    }
                }
                let mut v = s as f32;
                if relu_out {
                    v = v.max(0.0);
                }
                let i = (oy * ow + ox) * cout + o;
                out[i] = v + res.map_or(0.0, |r| r[i]);
            }
        }
    }
    out
}

#[test]
fn convolutions_of_pixel_major_maps_match() {
    // planes of any size (odd, not a multiple of 4), channels that do not fill a block of 8, stride 1 and 2, the
    // ReLUs and the residual
    for (ih, iw, cin, cout, k, stride, relu_in, relu_out, residual) in [
        (9, 13, 5, 11, 3, 1, false, false, false),
        (9, 13, 5, 11, 3, 2, false, true, false),
        (7, 6, 16, 8, 3, 1, true, true, true),
        (10, 9, 12, 20, 1, 1, false, false, true),
        (5, 7, 3, 1, 1, 1, true, false, false),
        (12, 18, 24, 64, 3, 2, false, false, false),
    ] {
        let Some(mut g) = Graph::for_test("conv map test") else { return };
        let (x, wt, bias) = (data(ih * iw * cin, 21), data(cout * cin * k * k, 22), data(cout, 23));
        let (oh, ow) = nn_gpu::conv_map_plane(ih, iw, k, stride, false);
        let res = data(oh * ow * cout, 24);
        let xb = g.upload(&x);
        let rb = g.upload(&res);
        let o = g.buffer(oh * ow * cout);
        g.conv_map(&ConvMap { input: &xb, output: &o, residual: residual.then_some(&rb), ih, iw, cin, cout, k, stride, up: false, weights: &wt, bias: Some(&bias), relu_in, relu_out });
        let got = run(g, &o, 0, oh * ow * cout);
        let want = conv_map_ref(&x, ih, iw, cin, cout, k, stride, &wt, &bias, relu_in, relu_out, residual.then_some(&res[..]));
        close(&got, &want, 1e-5, &format!("conv map {ih}×{iw} {cin}→{cout} k{k} s{stride}"));
    }
}

#[test]
fn transposed_convolutions_of_pixel_major_maps_match() {
    for (ih, iw, cin, cout, f) in [(5, 7, 6, 9, 4), (4, 3, 10, 16, 2), (3, 5, 2, 1, 4)] {
        let Some(mut g) = Graph::for_test("conv map up test") else { return };
        let (x, wt, bias) = (data(ih * iw * cin, 31), data(cin * cout * f * f, 32), data(cout, 33));
        let xb = g.upload(&x);
        let (oh, ow) = (ih * f, iw * f);
        let o = g.buffer(oh * ow * cout);
        g.conv_map(&ConvMap { input: &xb, output: &o, residual: None, ih, iw, cin, cout, k: f, stride: f, up: true, weights: &wt, bias: Some(&bias), relu_in: false, relu_out: false });
        let got = run(g, &o, 0, oh * ow * cout);
        let mut want = vec![0f32; oh * ow * cout];
        for oy in 0..oh {
            for ox in 0..ow {
                for co in 0..cout {
                    let (iy, ix, dy, dx) = (oy / f, ox / f, oy % f, ox % f);
                    let mut s = bias[co] as f64;
                    for ci in 0..cin {
                        s += x[(iy * iw + ix) * cin + ci] as f64 * wt[((ci * cout + co) * f + dy) * f + dx] as f64;
                    }
                    want[(oy * ow + ox) * cout + co] = s as f32;
                }
            }
        }
        close(&got, &want, 1e-5, &format!("transposed conv map {ih}×{iw} {cin}→{cout} f{f}"));
    }
}

#[test]
fn resizing_of_pixel_major_maps_matches() {
    for (ih, iw, c, oh, ow, align) in [(5, 7, 6, 11, 13, true), (5, 7, 3, 10, 9, false), (6, 4, 5, 3, 2, true)] {
        let Some(mut g) = Graph::for_test("resize map test") else { return };
        let x = data(ih * iw * c, 41);
        let xb = g.upload(&x);
        let o = g.buffer(oh * ow * c);
        g.resize_map(&xb, c, ih, iw, &o, oh, ow, align);
        let got = run(g, &o, 0, oh * ow * c);
        let mut want = vec![0f32; oh * ow * c];
        for oy in 0..oh {
            for ox in 0..ow {
                let src = |o: usize, i: usize, n: usize| -> f64 {
                    if align {
                        if n > 1 { o as f64 * (i - 1) as f64 / (n - 1) as f64 } else { 0.0 }
                    } else {
                        ((o as f64 + 0.5) * i as f64 / n as f64 - 0.5).max(0.0)
                    }
                };
                let (fy, fx) = (src(oy, ih, oh), src(ox, iw, ow));
                let (y0, x0) = ((fy.floor() as usize).min(ih - 1), (fx.floor() as usize).min(iw - 1));
                let (y1, x1) = ((y0 + 1).min(ih - 1), (x0 + 1).min(iw - 1));
                let (ty, tx) = (fy - y0 as f64, fx - x0 as f64);
                for ch in 0..c {
                    let v = |y: usize, xx: usize| x[(y * iw + xx) * c + ch] as f64;
                    want[(oy * ow + ox) * c + ch] = ((v(y0, x0) * (1.0 - tx) + v(y0, x1) * tx) * (1.0 - ty) + (v(y1, x0) * (1.0 - tx) + v(y1, x1) * tx) * ty) as f32;
                }
            }
        }
        close(&got, &want, 1e-5, &format!("resize map {ih}×{iw}→{oh}×{ow} align {align}"));
    }
}
