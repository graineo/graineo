//! TOPIQ-IAA on the graphics card: the network of [`super::topiq`] (the processor reference) recorded on the network
//! block `nn_gpu` (its kernel set, recording, memory booking and failure detection).
//!
//! - **Built once per scorer:** [`TopiqGpu::new`] uploads the weights (≈ 490 MB in f32), the relative position biases
//!   and the position embedding, makes every work buffer (≈ 80 MB) and records the whole computation as a fixed list of
//!   passes with their bindings. A photo then only uploads its patches (`[96² × 48]`), replays the list (one submission
//!   per backbone block, so no single submission comes near the Windows watchdog) and reads back the output of the last
//!   self-attention (`[144 × 512]`); the small score MLP at the end runs on the processor ([`super::topiq::Tail`]).
//! - **Kernels** (`nn_gpu`): the tiled matrix product (bias, GELU or residual add), layer norm, attention with
//!   relative bias, window gather and region mask, patch merging, im2col for the 3×3 convolutions, gated pooling and an
//!   elementwise add. f32 throughout.
//! - **Failures:** any GPU error during a photo (counted by `pools`: validation, out of memory, lost device, discarded
//!   work), a replaced device, values that are not finite: `Err`, and the caller computes the photo on the processor
//!   ([`super::topiq_engine`]). Results differ from the processor only by rounding (order of sums, `exp`, the error
//!   function), see the tests and docs/analyse-topiq-tempo-2026-12-11.md.

use std::collections::HashMap;

use nn_gpu::{Act, Attention, Graph, Out, View};
use pools::GpuError;

use super::topiq::{self, Tail, TopiqIaa, DEPTHS, DIMS, EPS, FEATURES, FEATURE_SIDES, FEED, GRID, HEADS, INTER, INTER_HEADS, PATCH, SIDE, WINDOW};

/// The network on the card, ready for photos.
pub struct TopiqGpu {
    model: nn_gpu::Model,
    /// the patches of the photo `[96² × 48]`
    input: wgpu::Buffer,
    /// output of the last self-attention `[144 × 512]`
    output: wgpu::Buffer,
    /// the four backbone features (read back only by the tests)
    feats: Vec<wgpu::Buffer>,
    tail: Tail,
    /// bytes on the card (weights and work buffers), booked in the device's memory book
    pub bytes: u64,
}

/// Records TOPIQ on a graph: the weights by name (uploaded on first use).
struct Builder<'a> {
    g: Graph,
    weights: HashMap<String, wgpu::Buffer>,
    net: &'a TopiqIaa,
}

/// `mode` of the old kernel interface: 0 store, 1 GELU, 2 add.
fn out(mode: u32) -> Out {
    match mode {
        1 => Out::Store(Act::Gelu),
        2 => Out::Add,
        _ => Out::Store(Act::None),
    }
}

impl Builder<'_> {
    fn buffer(&mut self, values: usize) -> wgpu::Buffer {
        self.g.buffer(values)
    }

    /// The weight tensor `name` on the card (uploaded on first use).
    fn w(&mut self, name: &str) -> wgpu::Buffer {
        if let Some(b) = self.weights.get(name) {
            return b.clone();
        }
        let b = self.g.upload(self.net.tensor(name));
        self.weights.insert(name.to_string(), b.clone());
        b
    }

    /// out[m × n] (row stride `ldo`) = x[m × k] (row stride `lda`, first column `aoff`) · W[n × k]ᵀ (rows from `woff`)
    /// + bias (from `boff`); `mode` 0 store, 1 GELU, 2 add to `out`.
    #[allow(clippy::too_many_arguments)]
    fn gemm(&mut self, x: &wgpu::Buffer, m: usize, lda: usize, aoff: usize, w: &wgpu::Buffer, woff: usize, n: usize, k: usize, bias: Option<(&wgpu::Buffer, usize)>, o: &wgpu::Buffer, ldo: usize, mode: u32) {
        self.g.gemm(x, m, lda, aoff, w, woff, n, k, bias, o, ldo, out(mode));
    }

    /// A linear layer by name (`<p>.weight`, `<p>.bias`) on `rows` rows of width `k` → width `n`.
    #[allow(clippy::too_many_arguments)]
    fn linear(&mut self, x: &wgpu::Buffer, rows: usize, k: usize, p: &str, n: usize, o: &wgpu::Buffer, mode: u32) {
        let (w, b) = (self.w(&format!("{p}.weight")), self.w(&format!("{p}.bias")));
        self.gemm(x, rows, k, 0, &w, 0, n, k, Some((&b, 0)), o, n, mode);
    }

    fn layer_norm(&mut self, x: &wgpu::Buffer, rows: usize, d: usize, p: &str, o: &wgpu::Buffer) {
        let (g, b) = (self.w(&format!("{p}.weight")), self.w(&format!("{p}.bias")));
        self.g.layer_norm(x, rows, d, &g, &b, EPS, o);
    }

    /// Attention of `windows` windows of `n` queries over `nk` keys each, `heads` heads of `hd`; `tables`: tokens and
    /// regions of the windows (see [`topiq::window_tokens`]), `bias`: relative position bias.
    #[allow(clippy::too_many_arguments)]
    fn attention(&mut self, q: (&wgpu::Buffer, usize, usize), k: (&wgpu::Buffer, usize, usize), v: (&wgpu::Buffer, usize, usize), o: &wgpu::Buffer, o_ld: usize, windows: usize, n: usize, nk: usize, heads: usize, hd: usize, tables: Option<(&[u32], &[u32], bool)>, bias: Option<&wgpu::Buffer>) {
        self.g.attention(&Attention { q: (View::at(q.0, q.1), q.2), k: (View::at(k.0, k.1), k.2), v: (View::at(v.0, v.1), v.2), out: o, o_ld, windows, n, nk, heads, hd, tables, bias, scale: None });
    }

    fn submit(&mut self) {
        self.g.submit();
    }
}

/// Work buffers of the backbone and the heads, sized for the largest stage.
struct Work {
    x: wgpu::Buffer,
    x2: wgpu::Buffer,
    xn: wgpu::Buffer,
    qkv: wgpu::Buffer,
    ctx: wgpu::Buffer,
    h: wgpu::Buffer,
}

impl TopiqGpu {
    /// Uploads the network `net` to the shared device. `Err(Unavailable)` without a usable card (setting, no device,
    /// too little memory), `Err(Failed)` when building it failed.
    pub fn new(net: &TopiqIaa) -> Result<TopiqGpu, GpuError> {
        if !pools::gpu_allowed() || !pools::exec::stage(pools::Stage::Aesthetic) {
            return Err(GpuError::Unavailable);
        }
        // weights + work buffers, a little above what the builder counts (see the measurement in the analysis)
        const NEED: u64 = 600 << 20;
        let booking = nn_gpu::book(NEED, 20 << 20, pools::gpu_ledger::Class::Resident)?;
        let mut b = Builder { g: Graph::new("aesthetic topiq")?, weights: HashMap::new(), net };
        let tokens0 = (SIDE / PATCH) * (SIDE / PATCH);
        let input = b.buffer(tokens0 * 3 * PATCH * PATCH);
        let most = tokens0 * DIMS[0];
        let work = Work { x: b.buffer(most), x2: b.buffer(most), xn: b.buffer(most), qkv: b.buffer(3 * most), ctx: b.buffer(most), h: b.buffer(4 * most) };
        let feats = backbone(&mut b, &input, &work);
        let output = heads(&mut b, &feats, &work);
        let model = b.g.finish(booking)?;
        Ok(TopiqGpu { bytes: model.bytes, model, input, output, feats, tail: net.tail() })
    }

    /// Distribution over the ratings 1–10 for a prepared input (`[3 × 384 × 384]`, see [`TopiqIaa::prepare`]).
    pub fn distribution(&self, input: &[f32]) -> Result<Vec<f32>, GpuError> {
        let patches = topiq::patches(input);
        let query = self.model.run(&[(&self.input, 0, &patches)], &[(&self.output, 0, GRID * GRID * INTER)])?.remove(0);
        Ok(self.tail.distribution(&query))
    }

    /// Tests: the four backbone features of the last photo.
    #[doc(hidden)]
    pub fn features_for_test(&self) -> Result<Vec<Vec<f32>>, GpuError> {
        let outs: Vec<(&wgpu::Buffer, usize, usize)> = self.feats.iter().zip(FEATURES.iter().zip(FEATURE_SIDES)).map(|(f, (d, r))| (f, 0, d * r * r)).collect();
        self.model.read(&outs)
    }
}

/// Records the backbone (patch embedding, the four Swin stages); returns the four features.
fn backbone(b: &mut Builder, input: &wgpu::Buffer, w: &Work) -> Vec<wgpu::Buffer> {
    let side = SIDE / PATCH;
    let l0 = side * side;
    b.linear(input, l0, 3 * PATCH * PATCH, "semantic_model.patch_embed.proj", DIMS[0], &w.xn, 0);
    b.layer_norm(&w.xn, l0, DIMS[0], "semantic_model.patch_embed.norm", &w.x);
    let (mut x, mut x2) = (w.x.clone(), w.x2.clone());
    let mut feats = Vec::with_capacity(4);
    let mut block = 0;
    for s in 0..4 {
        let r = topiq::stage_side(s);
        let (c, heads) = (DIMS[s], HEADS[s]);
        let l = r * r;
        let ws = WINDOW.min(r);
        let n = ws * ws;
        let bias: Vec<wgpu::Buffer> = (0..DEPTHS[s]).map(|i| b.g.upload(b.net.rel_bias(block + i))).collect();
        for (bi, rel) in bias.iter().enumerate() {
            let shift = if bi % 2 == 1 && r > WINDOW { WINDOW / 2 } else { 0 };
            let (tokens, regions) = topiq::window_tokens(r, ws, shift);
            let p = |n: &str| format!("semantic_model.layers.{s}.blocks.{bi}.{n}");
            b.layer_norm(&x, l, c, &p("norm1"), &w.xn);
            b.linear(&w.xn, l, c, &p("attn.qkv"), 3 * c, &w.qkv, 0);
            b.attention((&w.qkv, 0, 3 * c), (&w.qkv, c, 3 * c), (&w.qkv, 2 * c, 3 * c), &w.ctx, c, l / n, n, n, heads, c / heads, Some((&tokens, &regions, shift > 0)), Some(rel));
            b.linear(&w.ctx, l, c, &p("attn.proj"), c, &x, 2);
            b.layer_norm(&x, l, c, &p("norm2"), &w.xn);
            b.linear(&w.xn, l, c, &p("mlp.fc1"), 4 * c, &w.h, 1);
            b.linear(&w.h, l, 4 * c, &p("mlp.fc2"), c, &x, 2);
            b.submit();
        }
        block += DEPTHS[s];
        let (out_l, out_c) = if s < 3 {
            // patch merging: gather 2×2 → layer norm → 4C → 2C without bias
            let h = r / 2;
            b.g.merge(&x, r, c, &w.h);
            let p = |n: &str| format!("semantic_model.layers.{s}.downsample.{n}");
            b.layer_norm(&w.h, h * h, 4 * c, &p("norm"), &w.xn);
            let red = b.w(&p("reduction.weight"));
            b.gemm(&w.xn, h * h, 4 * c, 0, &red, 0, 2 * c, 4 * c, None, &x2, 2 * c, 0);
            std::mem::swap(&mut x, &mut x2);
            (h * h, 2 * c)
        } else {
            (l, c)
        };
        let f = b.buffer(out_l * out_c);
        b.g.copy((&x).into(), (&f).into(), out_l * out_c);
        feats.push(f);
        b.submit();
    }
    feats
}

/// Records the TOPIQ heads; returns the buffer with the output of the last self-attention `[144 × 512]`.
fn heads(b: &mut Builder, feats: &[wgpu::Buffer], w: &Work) -> wgpu::Buffer {
    let n = GRID * GRID;
    let pos = b.g.upload(b.net.pos());
    let mut tokens = Vec::with_capacity(4);
    for i in (0..4).rev() {
        let (d, r) = (FEATURES[i], FEATURE_SIDES[i]);
        let l = r * r;
        let wb = |k: usize| format!("weight_pool.{i}.weight_blk.{k}");
        // gated pooling: split → gate (1×1, GELU, 3×3, GELU, 3×3, sigmoid) × GELU(value), mean to 12×12
        b.linear(&feats[i], l, d, &format!("weight_pool.{i}.splitconv"), 2 * d, &w.h, 0);
        let (w0, b0) = (b.w(&format!("{}.weight", wb(0))), b.w(&format!("{}.bias", wb(0))));
        b.gemm(&w.h, l, 2 * d, d, &w0, 0, 64, d, Some((&b0, 0)), &w.xn, 64, 1);
        b.g.im2col(&w.xn, r, r, 64, &w.qkv);
        b.linear(&w.qkv, l, 576, &wb(2), 64, &w.ctx, 1);
        b.g.im2col(&w.ctx, r, r, 64, &w.qkv);
        b.linear(&w.qkv, l, 576, &wb(4), 1, &w.x2, 0);
        let pooled = b.buffer(n * d);
        b.g.gate_pool(&w.h, &w.x2, r, d, r / GRID, &pooled);
        let t = b.buffer(n * INTER);
        b.linear(&pooled, n, d, &format!("dim_reduce.{i}.0"), INTER, &t, 1);
        b.g.add((&pos).into(), (&t).into(), n * INTER);
        encoder(b, &t, &format!("sa_attn_blks.{i}.layers.0"), w);
        tokens.push(t);
        b.submit();
    }
    let query = tokens[0].clone();
    for (i, kv) in tokens.iter().enumerate().skip(1) {
        decoder(b, &query, kv, &format!("attn_blks.{}.layers.0", i - 1), w);
    }
    encoder(b, &query, "attn_pool", w);
    query
}

/// Self-attention layer, pre-norm, on `x` `[144 × 512]` in place.
fn encoder(b: &mut Builder, x: &wgpu::Buffer, p: &str, w: &Work) {
    let n = GRID * GRID;
    b.layer_norm(x, n, INTER, &format!("{p}.norm1"), &w.xn);
    let a = format!("{p}.self_attn");
    let (iw, ib) = (b.w(&format!("{a}.in_proj_weight")), b.w(&format!("{a}.in_proj_bias")));
    b.gemm(&w.xn, n, INTER, 0, &iw, 0, 3 * INTER, INTER, Some((&ib, 0)), &w.qkv, 3 * INTER, 0);
    b.attention((&w.qkv, 0, 3 * INTER), (&w.qkv, INTER, 3 * INTER), (&w.qkv, 2 * INTER, 3 * INTER), &w.ctx, INTER, 1, n, n, INTER_HEADS, INTER / INTER_HEADS, None, None);
    b.linear(&w.ctx, n, INTER, &format!("{a}.out_proj"), INTER, x, 2);
    feed_forward(b, x, p, "norm2", w);
}

/// Cross-attention layer, pre-norm (queries `norm1`, keys/values `norm2`, feed-forward `norm3`), `query` in place.
fn decoder(b: &mut Builder, query: &wgpu::Buffer, kv: &wgpu::Buffer, p: &str, w: &Work) {
    let n = GRID * GRID;
    b.layer_norm(kv, n, INTER, &format!("{p}.norm2"), &w.x2);
    b.layer_norm(query, n, INTER, &format!("{p}.norm1"), &w.xn);
    let a = format!("{p}.multihead_attn");
    let (iw, ib) = (b.w(&format!("{a}.in_proj_weight")), b.w(&format!("{a}.in_proj_bias")));
    // queries from the first third of the packed projection, keys and values from the other two
    b.gemm(&w.xn, n, INTER, 0, &iw, 0, INTER, INTER, Some((&ib, 0)), &w.x, INTER, 0);
    b.gemm(&w.x2, n, INTER, 0, &iw, INTER * INTER, 2 * INTER, INTER, Some((&ib, INTER)), &w.qkv, 2 * INTER, 0);
    b.attention((&w.x, 0, INTER), (&w.qkv, 0, 2 * INTER), (&w.qkv, INTER, 2 * INTER), &w.ctx, INTER, 1, n, n, INTER_HEADS, INTER / INTER_HEADS, None, None);
    b.linear(&w.ctx, n, INTER, &format!("{a}.out_proj"), INTER, query, 2);
    feed_forward(b, query, p, "norm3", w);
}

fn feed_forward(b: &mut Builder, x: &wgpu::Buffer, p: &str, norm: &str, w: &Work) {
    let n = GRID * GRID;
    b.layer_norm(x, n, INTER, &format!("{p}.{norm}"), &w.xn);
    b.linear(&w.xn, n, INTER, &format!("{p}.linear1"), FEED, &w.h, 1);
    b.linear(&w.h, n, FEED, &format!("{p}.linear2"), INTER, x, 2);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 3×3 convolutions of the heads (im2col + matrix product, the order TOPIQ uses) against the processor's.
    #[test]
    fn conv3x3_through_im2col_matches() {
        let data = |len: usize, seed: u32| -> Vec<f32> {
            let mut s = seed;
            (0..len)
                .map(|_| {
                    s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (s >> 8) as f32 / (1u32 << 24) as f32 - 0.5
                })
                .collect()
        };
        let Some(mut g) = Graph::for_test("topiq test") else { return };
        let (r, cin, cout) = (6usize, 4usize, 3usize);
        let (img, wt, bias) = (data(r * r * cin, 11), data(cout * cin * 9, 12), data(cout, 13));
        let xb = g.upload(&img);
        let cols = g.buffer(r * r * cin * 9);
        g.im2col(&xb, r, r, cin, &cols);
        let (wb, bb) = (g.upload(&wt), g.upload(&bias));
        let o = g.buffer(r * r * cout);
        g.gemm(&cols, r * r, cin * 9, 0, &wb, 0, cout, cin * 9, Some((&bb, 0)), &o, cout, Out::Store(Act::None));
        let got = g.finish_for_test().run(&[], &[(&o, 0, r * r * cout)]).unwrap().remove(0);
        let want = crate::nn::conv3x3(&img, r, r, cin, &wt, &bias, cout);
        let worst = got.iter().zip(&want).map(|(a, b)| (a - b).abs() / (1.0 + b.abs())).fold(0f32, f32::max);
        assert!(worst <= 1e-5, "conv3x3: {worst}");
    }
}
