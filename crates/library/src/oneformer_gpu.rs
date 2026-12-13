//! OneFormer on the graphics card: the network of [`crate::oneformer`] (the processor reference) recorded on the
//! network block `nn_gpu`, together with the semantic result and the grouping of the classes (the mask preparation of
//! [`crate::scene_classes`]).
//!
//! - **Built once per input size:** [`OneFormerGpu::new`] uploads the weights (≈ 200 MB in f32) and the constants of
//!   the size (sine positions, window tables, level embeddings), makes every work buffer and records the whole
//!   computation: Swin-T (window attention with relative bias and shifted-window regions, zero padding to whole
//!   windows), the pixel decoder (group norm on planar maps through transposes, six layers of multi-scale deformable
//!   attention, the FPN step with a 3×3 convolution), the query transformer and the nine layers of masked attention
//!   (the mask of each layer made on the card from the mask logits of the one before), the semantic scores and their
//!   sums per class group. A photo uploads its patches and reads back one small result: per cell of the stride-4 grid
//!   the score sum of every group and of all classes (`[cells × (groups + 1)]`).
//! - **Kernels** (`nn_gpu`): matrix product, layer and group norm, softmax, attention (windows, bias), deformable
//!   attention, mask bias, rectangular patch merging, transpose, resize, 3×3/1×1 convolution, elementwise steps.
//! - **Failures:** any GPU error during a photo (counted by `pools`), a replaced device, values that are not finite:
//!   `Err`, and the caller computes the photo on the processor. Results differ from the processor only by rounding;
//!   where a mask logit of the masked attention sits at 0 the two ways may block a key differently (see the test).

use std::collections::HashMap;

use nn_gpu::{Act, Attention, Conv, Graph, Out, View};
use pools::GpuError;

use crate::oneformer::{self as of, OneFormer, CLASSES, D, DEC_LAYERS, DEPTHS, EMBED, ENC_FFN, EPS, FFN, HEADS, LEVELS, NHEAD, POINTS, QUERIES, QUERY_LAYERS, STRIDE, WINDOW};

const HD: usize = D / NHEAD;

/// The network on the card for one input size.
pub struct OneFormerGpu {
    model: nn_gpu::Model,
    pub w: usize,
    pub h: usize,
    /// rows of the group matrix (groups + 1 for the total)
    rows: usize,
    input: wgpu::Buffer,
    output: wgpu::Buffer,
    /// class and mask logits of the last layer (read back only by the tests)
    class: wgpu::Buffer,
    masks: wgpu::Buffer,
    /// intermediate results (read back only by the tests): the four Swin features, the mask features, the levels
    stages: Vec<(wgpu::Buffer, usize)>,
    /// bytes on the card (weights and work buffers), booked in the device's memory book
    pub bytes: u64,
}

struct Builder<'a> {
    g: Graph,
    weights: HashMap<String, wgpu::Buffer>,
    net: &'a OneFormer,
}

impl Builder<'_> {
    fn w(&mut self, name: &str) -> wgpu::Buffer {
        if let Some(b) = self.weights.get(name) {
            return b.clone();
        }
        let b = self.g.upload(self.net.tensor(name));
        self.weights.insert(name.to_string(), b.clone());
        b
    }

    /// A linear layer `<p>.weight` `[n × k]` (+ `<p>.bias` if there is one) on `rows` rows.
    #[allow(clippy::too_many_arguments)]
    fn linear(&mut self, x: &wgpu::Buffer, rows: usize, k: usize, p: &str, n: usize, o: &wgpu::Buffer, how: Out) {
        let w = self.w(&format!("{p}.weight"));
        let b = self.net.has(&format!("{p}.bias")).then(|| self.w(&format!("{p}.bias")));
        self.g.gemm(x, rows, k, 0, &w, 0, n, k, b.as_ref().map(|b| (b, 0)), o, n, how);
    }

    fn layer_norm(&mut self, x: &wgpu::Buffer, rows: usize, d: usize, p: &str, o: &wgpu::Buffer) {
        let (g, b) = (self.w(&format!("{p}.weight")), self.w(&format!("{p}.bias")));
        self.g.layer_norm(x, rows, d, &g, &b, EPS, o);
    }

    /// Group norm (32 groups) of a token map `[n × D]` in place of `x`, through a planar copy (`plane`, `plane2`
    /// hold `n × D` values); `act` after it.
    fn group_norm_tokens(&mut self, x: View, n: usize, p: &str, plane: &wgpu::Buffer, plane2: &wgpu::Buffer, act: Act) {
        let (g, b) = (self.w(&format!("{p}.weight")), self.w(&format!("{p}.bias")));
        self.g.transpose(x, n, D, plane.into());
        self.g.group_norm(plane, plane2, 1, D, 32, n, &g, &b, EPS, act);
        self.g.transpose(plane2.into(), D, n, x);
    }

    /// Multi-head attention with the packed input projection `<p>.in_proj_*` and `<p>.out_proj`: queries from `q`,
    /// keys from `k`, values from `v`; the result is added to `out` (residual). `bias`: blocked keys.
    #[allow(clippy::too_many_arguments)]
    fn mha(&mut self, p: &str, q: &wgpu::Buffer, nq: usize, k: &wgpu::Buffer, v: &wgpu::Buffer, nk: usize, bias: Option<&wgpu::Buffer>, wk: &Work, out: &wgpu::Buffer) {
        let (w, b) = (self.w(&format!("{p}.in_proj_weight")), self.w(&format!("{p}.in_proj_bias")));
        self.g.gemm(q, nq, D, 0, &w, 0, D, D, Some((&b, 0)), &wk.qq, D, Out::Store(Act::None));
        self.g.gemm(k, nk, D, 0, &w, D * D, D, D, Some((&b, D)), &wk.kk, D, Out::Store(Act::None));
        self.g.gemm(v, nk, D, 0, &w, 2 * D * D, D, D, Some((&b, 2 * D)), &wk.vv, D, Out::Store(Act::None));
        self.attend(&wk.qq, nq, &wk.kk, &wk.vv, nk, bias, &wk.ctx);
        self.linear(&wk.ctx, nq, D, &format!("{p}.out_proj"), D, out, Out::Add);
    }

    #[allow(clippy::too_many_arguments)]
    fn attend(&mut self, q: &wgpu::Buffer, nq: usize, k: &wgpu::Buffer, v: &wgpu::Buffer, nk: usize, bias: Option<&wgpu::Buffer>, ctx: &wgpu::Buffer) {
        self.g.attention(&Attention { q: (q.into(), D), k: (k.into(), D), v: (v.into(), D), out: ctx, o_ld: D, windows: 1, n: nq, nk, heads: NHEAD, hd: HD, tables: None, bias, scale: None });
    }
}

/// Work buffers of the decoders.
struct Work {
    qq: wgpu::Buffer,
    kk: wgpu::Buffer,
    vv: wgpu::Buffer,
    ctx: wgpu::Buffer,
}

/// Bytes the model needs on the card at `w × h` (weights, constants, work buffers; a little above the count).
fn need(w: usize, h: usize) -> u64 {
    let cells = (w / 4) * (h / 4);
    // weights ≈ 200 MB; the largest work buffers scale with the stride-4 grid (stage 1, mask features, keys and values
    // of the query transformer, scores)
    // measured at 768 × 512 (24 576 cells): 909 MB
    (260 << 20) + (cells * 4 * 7000) as u64
}

impl OneFormerGpu {
    /// Records the network for an input of `w × h` (multiples of [`STRIDE`], at least 7 · 32) with the group matrix
    /// `groups` (`[rows × CLASSES]`: the score sums the result holds per cell). `Err(Unavailable)` without a usable
    /// card (setting, no device, too little memory), `Err(Failed)` when building it failed.
    pub fn new(net: &OneFormer, w: usize, h: usize, groups: &[f32]) -> Result<OneFormerGpu, GpuError> {
        if !pools::gpu_allowed() || !pools::exec::stage(pools::Stage::SceneClasses) {
            return Err(GpuError::Unavailable);
        }
        assert!(w % STRIDE == 0 && h % STRIDE == 0 && w >= WINDOW * STRIDE && h >= WINDOW * STRIDE, "OneFormer input size");
        let bytes = need(w, h);
        let booking = nn_gpu::book(bytes, ((w / 4) * (h / 4) * QUERIES * 4 * 8) as u64, pools::gpu_ledger::Class::Work)?;
        let g = Graph::new("scene classes oneformer")?;
        Self::record(Builder { g, weights: HashMap::new(), net }, w, h, groups, |g| g.finish(booking))
    }

    /// The same for a test (`None` without a card).
    #[doc(hidden)]
    pub fn for_test(net: &OneFormer, w: usize, h: usize, groups: &[f32]) -> Option<OneFormerGpu> {
        let g = Graph::for_test("scene classes test")?;
        Some(Self::record(Builder { g, weights: HashMap::new(), net }, w, h, groups, |g| Ok(g.finish_for_test())).expect("recording"))
    }

    fn record(mut b: Builder, w: usize, h: usize, groups: &[f32], finish: impl FnOnce(Graph) -> Result<nn_gpu::Model, GpuError>) -> Result<OneFormerGpu, GpuError> {
        let rows = groups.len() / CLASSES;
        let (h4, w4) = (h / 4, w / 4);
        let cells = h4 * w4;
        let input = b.g.buffer(cells * 48);
        let feats = backbone(&mut b, &input, h4, w4);
        let (mask_features, levels) = pixel_decoder(&mut b, &feats, h4, w4);
        let (class, masks) = decoder(&mut b, &mask_features, &levels, h4, w4);
        let output = groups_of(&mut b, &class, &masks, cells, groups, rows);
        let mut stages: Vec<(wgpu::Buffer, usize)> = feats.iter().enumerate().map(|(s, f)| (f.clone(), (cells >> (2 * s)) * (EMBED << s))).collect();
        stages.push((mask_features.clone(), cells * D));
        let nq: usize = levels.1.iter().map(|l| l.0 * l.1).sum();
        stages.push((levels.0.clone(), nq * D));
        let model = finish(b.g)?;
        Ok(OneFormerGpu { bytes: model.bytes, model, w, h, rows, input, output, class, masks, stages })
    }

    /// Score sums `[cells × rows]` (rows of the group matrix) of an image of the recorded size.
    pub fn run(&self, img: &image::RgbImage) -> Result<Vec<f32>, GpuError> {
        assert_eq!((img.width() as usize, img.height() as usize), (self.w, self.h));
        let patches = of::patches(&OneFormer::prepare(img), self.h, self.w);
        let cells = (self.w / 4) * (self.h / 4);
        Ok(self.model.run(&[(&self.input, 0, &patches)], &[(&self.output, 0, cells * self.rows)])?.remove(0))
    }

    /// Tests: the four Swin features, the mask features and the three levels (token maps) of the last run.
    #[doc(hidden)]
    pub fn stages_for_test(&self) -> Result<Vec<Vec<f32>>, GpuError> {
        let list: Vec<(&wgpu::Buffer, usize, usize)> = self.stages.iter().map(|(b, n)| (b, 0, *n)).collect();
        self.model.read(&list)
    }

    /// Tests: class logits `[150 × 151]` and mask logits `[150 × cells]` of the last run.
    #[doc(hidden)]
    pub fn logits_for_test(&self) -> Result<(Vec<f32>, Vec<f32>), GpuError> {
        let cells = (self.w / 4) * (self.h / 4);
        let mut r = self.model.read(&[(&self.class, 0, QUERIES * (CLASSES + 1)), (&self.masks, 0, QUERIES * cells)])?;
        let m = r.remove(1);
        Ok((r.remove(0), m))
    }
}

// ─────────────────────────────────────────── backbone (Swin-T)

/// The four features (token maps, strides 4 … 32), each layer-normed.
fn backbone(b: &mut Builder, input: &wgpu::Buffer, h4: usize, w4: usize) -> Vec<wgpu::Buffer> {
    let sw = "pixel_level_module.encoder";
    let t0 = h4 * w4;
    // the largest token map of any stage (padded to whole windows) times its channels
    let pad = |v: usize| v.div_ceil(WINDOW) * WINDOW;
    let most = (0..4).map(|s| pad(h4 >> s) * pad(w4 >> s) * (EMBED << s)).max().unwrap_or(0);
    let x = b.g.buffer(t0 * EMBED);
    let xn = b.g.buffer(most);
    let (q, k, v, ctx, tmp) = (b.g.buffer(most), b.g.buffer(most), b.g.buffer(most), b.g.buffer(most), b.g.buffer(most));
    let hid = b.g.buffer(4 * t0 * EMBED);
    b.linear(input, t0, 48, &format!("{sw}.embeddings.patch_embeddings.projection"), EMBED, &xn, Out::Store(Act::None));
    b.layer_norm(&xn, t0, EMBED, &format!("{sw}.embeddings.norm"), &x);
    let mut feats = Vec::new();
    let (mut gh, mut gw) = (h4, w4);
    let mut block = 0;
    for s in 0..4 {
        let c = EMBED << s;
        let heads = HEADS[s];
        let (ph, pw) = (pad(gh), pad(gw));
        let padded = (ph, pw) != (gh, gw);
        // a zeroed buffer of the padded map (only the rows of the map are written, the padding stays 0)
        let padbuf = padded.then(|| b.g.buffer(ph * pw * c));
        let l = ph * pw;
        let small = gh.min(gw) <= WINDOW;
        for blk in 0..DEPTHS[s] {
            let p = |n: &str| format!("{sw}.encoder.layers.{s}.blocks.{blk}.{n}");
            b.layer_norm(&x, gh * gw, c, &p("layernorm_before"), &xn);
            let src = match &padbuf {
                Some(pb) => {
                    for y in 0..gh {
                        b.g.copy(View::at(&xn, y * gw * c), View::at(pb, y * pw * c), gw * c);
                    }
                    pb.clone()
                }
                None => xn.clone(),
            };
            b.linear(&src, l, c, &p("attention.self.query"), c, &q, Out::Store(Act::None));
            b.linear(&src, l, c, &p("attention.self.key"), c, &k, Out::Store(Act::None));
            b.linear(&src, l, c, &p("attention.self.value"), c, &v, Out::Store(Act::None));
            let shift = if blk % 2 == 1 && !small { WINDOW / 2 } else { 0 };
            let (tokens, regions) = of::window_tokens(ph, pw, shift);
            let regions: Vec<u32> = regions.iter().map(|&r| r as u32).collect();
            let bias = b.g.upload(b.net.rel_bias(block));
            let n = WINDOW * WINDOW;
            b.g.attention(&Attention { q: ((&q).into(), c), k: ((&k).into(), c), v: ((&v).into(), c), out: &ctx, o_ld: c, windows: l / n, n, nk: n, heads, hd: c / heads, tables: Some((&tokens, &regions, shift > 0)), bias: Some(&bias), scale: None });
            if padded {
                b.linear(&ctx, l, c, &p("attention.output.dense"), c, &tmp, Out::Store(Act::None));
                for y in 0..gh {
                    b.g.add(View::at(&tmp, y * pw * c), View::at(&x, y * gw * c), gw * c);
                }
            } else {
                b.linear(&ctx, l, c, &p("attention.output.dense"), c, &x, Out::Add);
            }
            b.layer_norm(&x, gh * gw, c, &p("layernorm_after"), &xn);
            b.linear(&xn, gh * gw, c, &p("intermediate.dense"), 4 * c, &hid, Out::Store(Act::Gelu));
            b.linear(&hid, gh * gw, 4 * c, &p("output.dense"), c, &x, Out::Add);
            b.g.submit();
            block += 1;
        }
        let f = b.g.buffer(gh * gw * c);
        b.layer_norm(&x, gh * gw, c, &format!("pixel_level_module.encoder.hidden_states_norms.stage{}", s + 1), &f);
        feats.push(f);
        if s < 3 {
            b.g.merge_rect(&x, gh, gw, c, &tmp);
            let dp = format!("{sw}.encoder.layers.{s}.downsample");
            b.layer_norm(&tmp, (gh / 2) * (gw / 2), 4 * c, &format!("{dp}.norm"), &xn);
            let red = b.w(&format!("{dp}.reduction.weight"));
            b.g.gemm(&xn, (gh / 2) * (gw / 2), 4 * c, 0, &red, 0, 2 * c, 4 * c, None, &x, 2 * c, Out::Store(Act::None));
            gh /= 2;
            gw /= 2;
        }
    }
    feats
}

// ─────────────────────────────────────────── pixel decoder

/// Mask features `[cells × D]` (token map) and the three levels (strides 32, 16, 8) as (buffer, first token, h, w)
/// of one buffer.
#[allow(clippy::type_complexity)]
fn pixel_decoder(b: &mut Builder, feats: &[wgpu::Buffer], h4: usize, w4: usize) -> (wgpu::Buffer, (wgpu::Buffer, Vec<(usize, usize, usize)>)) {
    let pd = "pixel_level_module.decoder";
    let shapes: Vec<(usize, usize)> = [3usize, 2, 1].iter().map(|&s| (h4 >> s, w4 >> s)).collect();
    let mut levels = Vec::new();
    let mut start = 0;
    for &(lh, lw) in &shapes {
        levels.push((lh, lw, start));
        start += lh * lw;
    }
    let nq = start;
    let cells = h4 * w4;
    let big = cells.max(nq) * D;
    let x = b.g.buffer(nq * D);
    let x2 = b.g.buffer(nq * D);
    let tmp = b.g.buffer(big);
    let (plane, plane2) = (b.g.buffer(big), b.g.buffer(big));
    // positions with the level embeddings (constants of the size)
    let le = b.net.tensor(&format!("{pd}.level_embed")).to_vec();
    let mut pos = Vec::with_capacity(nq * D);
    for (l, &(lh, lw)) in shapes.iter().enumerate() {
        let mut p = of::sine_position(lh, lw);
        for r in p.chunks_mut(D) {
            r.iter_mut().zip(&le[l * D..(l + 1) * D]).for_each(|(a, b)| *a += b);
        }
        pos.extend(p);
    }
    let pos = b.g.upload(&pos);
    for (l, s) in [3usize, 2, 1].into_iter().enumerate() {
        let (lh, lw, st) = levels[l];
        let cin = EMBED << s;
        b.linear(&feats[s], lh * lw, cin, &format!("{pd}.input_projections.{l}.0"), D, &tmp, Out::Store(Act::None));
        b.g.copy((&tmp).into(), View::at(&x, st * D), lh * lw * D);
        b.group_norm_tokens(View::at(&x, st * D), lh * lw, &format!("{pd}.input_projections.{l}.1"), &plane, &plane2, Act::None);
    }
    let qin = b.g.buffer(nq * D);
    let value = b.g.buffer(nq * D);
    let off = b.g.buffer(nq * NHEAD * LEVELS * POINTS * 2);
    let aw = b.g.buffer(nq * NHEAD * LEVELS * POINTS);
    let aw2 = b.g.buffer(nq * NHEAD * LEVELS * POINTS);
    let sampled = b.g.buffer(nq * D);
    let hid = b.g.buffer(nq * ENC_FFN);
    for l in 0..of::ENC_LAYERS {
        let p = |n: &str| format!("{pd}.encoder.layers.{l}.{n}");
        b.g.sum((&x).into(), (&pos).into(), (&qin).into(), nq * D, Act::None);
        b.linear(&x, nq, D, &p("self_attn.value_proj"), D, &value, Out::Store(Act::None));
        b.linear(&qin, nq, D, &p("self_attn.sampling_offsets"), NHEAD * LEVELS * POINTS * 2, &off, Out::Store(Act::None));
        b.linear(&qin, nq, D, &p("self_attn.attention_weights"), NHEAD * LEVELS * POINTS, &aw, Out::Store(Act::None));
        b.g.softmax(&aw, nq * NHEAD, LEVELS * POINTS, &aw2);
        b.g.deform_attention(&value, &off, &aw2, nq, D, NHEAD, POINTS, &levels, &sampled);
        b.linear(&sampled, nq, D, &p("self_attn.output_proj"), D, &x, Out::Add);
        b.layer_norm(&x, nq, D, &p("self_attn_layer_norm"), &x2);
        b.linear(&x2, nq, D, &p("fc1"), ENC_FFN, &hid, Out::Store(Act::Relu));
        b.linear(&hid, nq, ENC_FFN, &p("fc2"), D, &x2, Out::Add);
        b.layer_norm(&x2, nq, D, &p("final_layer_norm"), &x);
        b.g.submit();
    }
    // FPN step to stride 4: lateral (1×1, group norm) + the finest level upsampled, 3×3 + group norm + ReLU, 1×1
    let (fh, fw, fs) = levels[2];
    b.g.transpose(View::at(&x, fs * D), fh * fw, D, (&plane2).into());
    let up = b.g.buffer(D * cells);
    b.g.resize_bilinear((&plane2).into(), D, fh, fw, (&up).into(), h4, w4, false);
    let lat = b.g.buffer(cells * D);
    b.linear(&feats[0], cells, EMBED, &format!("{pd}.adapter_1.0"), D, &lat, Out::Store(Act::None));
    let (g1, b1) = (b.w(&format!("{pd}.adapter_1.1.weight")), b.w(&format!("{pd}.adapter_1.1.bias")));
    b.g.transpose((&lat).into(), cells, D, (&plane).into());
    b.g.group_norm(&plane, &plane2, 1, D, 32, cells, &g1, &b1, EPS, Act::None);
    b.g.sum((&plane2).into(), (&up).into(), (&plane).into(), D * cells, Act::None);
    let zeros = vec![0f32; D];
    b.g.conv(&Conv { input: (&plane).into(), output: (&plane2).into(), h: h4, w: w4, cin: D, cout: D, k: 3, weights: b.net.tensor(&format!("{pd}.layer_1.0.weight")), bias: &zeros, act: Act::None, up: false });
    let (g2, b2) = (b.w(&format!("{pd}.layer_1.1.weight")), b.w(&format!("{pd}.layer_1.1.bias")));
    b.g.group_norm(&plane2, &plane, 1, D, 32, cells, &g2, &b2, EPS, Act::Relu);
    b.g.conv(&Conv { input: (&plane).into(), output: (&plane2).into(), h: h4, w: w4, cin: D, cout: D, k: 1, weights: b.net.tensor(&format!("{pd}.mask_projection.weight")), bias: b.net.tensor(&format!("{pd}.mask_projection.bias")), act: Act::None, up: false });
    let mask = b.g.buffer(cells * D);
    b.g.transpose((&plane2).into(), D, cells, (&mask).into());
    b.g.submit();
    (mask, (x, levels))
}

// ─────────────────────────────────────────── transformer decoder

/// Class logits `[Q × 151]` and mask logits `[Q × cells]` of the last layer.
#[allow(clippy::type_complexity)]
fn decoder(b: &mut Builder, mask_features: &wgpu::Buffer, levels: &(wgpu::Buffer, Vec<(usize, usize, usize)>), h4: usize, w4: usize) -> (wgpu::Buffer, wgpu::Buffer) {
    let tm = "transformer_module";
    let de = format!("{tm}.decoder");
    let cells = h4 * w4;
    let (xl, shapes) = levels;
    let most = shapes.iter().map(|l| l.0 * l.1).max().unwrap_or(0).max(cells);
    let wk = Work { qq: b.g.buffer(QUERIES * D), kk: b.g.buffer(most * D), vv: b.g.buffer(most * D), ctx: b.g.buffer(QUERIES * D) };
    // features of the levels with their level embedding, and features + positions (the keys), constant per photo
    let le = b.net.tensor(&format!("{tm}.level_embed.weight")).to_vec();
    let mut feats = Vec::new();
    let mut keys = Vec::new();
    for (i, &(lh, lw, st)) in shapes.iter().enumerate() {
        let n = lh * lw;
        let emb: Vec<f32> = (0..n).flat_map(|_| le[i * D..(i + 1) * D].iter().copied()).collect();
        let emb = b.g.upload(&emb);
        let f = b.g.buffer(n * D);
        b.g.sum(View::at(xl, st * D), (&emb).into(), (&f).into(), n * D, Act::None);
        let pos = b.g.upload(&of::sine_position(lh, lw));
        let k = b.g.buffer(n * D);
        b.g.sum((&f).into(), (&pos).into(), (&k).into(), n * D, Act::None);
        feats.push(f);
        keys.push(k);
    }
    let qemb_v = b.net.tensor(&format!("{tm}.queries_embedder.weight")).to_vec();
    let qemb = b.g.upload(&qemb_v);
    // the task token after the decoder norm (constant)
    let mut task = b.net.task().to_vec();
    crate::nn::layer_norm(&mut task, D, b.net.tensor(&format!("{de}.decoder_norm.weight")), b.net.tensor(&format!("{de}.decoder_norm.bias")), EPS);
    let nobj = QUERIES - 1;
    let init: Vec<f32> = (0..nobj).flat_map(|_| task.iter().copied()).chain(task.iter().copied()).collect();
    let init = b.g.upload(&init);
    // query transformer over the mask features: memory = sine positions, its "position" = projected mask features
    let memory = b.g.upload(&of::sine_position(h4, w4));
    let proj = b.g.buffer(cells * D);
    b.linear(mask_features, cells, D, &format!("{de}.query_input_projection"), D, &proj, Out::Store(Act::None));
    let memk = b.g.buffer(cells * D);
    b.g.sum((&memory).into(), (&proj).into(), (&memk).into(), cells * D, Act::None);
    let out = b.g.buffer(QUERIES * D);
    let out2 = b.g.buffer(QUERIES * D);
    let qk = b.g.buffer(QUERIES * D);
    let hid = b.g.buffer(QUERIES * FFN);
    b.g.copy((&init).into(), (&out).into(), QUERIES * D);
    let qt = format!("{de}.query_transformer.decoder");
    for l in 0..QUERY_LAYERS {
        let p = |n: &str| format!("{qt}.layers.{l}.{n}");
        b.g.sum((&out).into(), (&qemb).into(), (&qk).into(), nobj * D, Act::None);
        b.mha(&p("self_attn"), &qk, nobj, &qk, &out, nobj, None, &wk, &out);
        b.layer_norm(&out, nobj, D, &p("norm1"), &out2);
        b.g.sum((&out2).into(), (&qemb).into(), (&qk).into(), nobj * D, Act::None);
        b.mha(&p("multihead_attn"), &qk, nobj, &memk, &memory, cells, None, &wk, &out2);
        b.layer_norm(&out2, nobj, D, &p("norm2"), &out);
        b.linear(&out, nobj, D, &p("linear1"), FFN, &hid, Out::Store(Act::Relu));
        b.linear(&hid, nobj, FFN, &p("linear2"), D, &out, Out::Add);
        b.layer_norm(&out, nobj, D, &p("norm3"), &out2);
        b.g.copy((&out2).into(), (&out).into(), nobj * D);
        b.g.submit();
    }
    b.layer_norm(&out, nobj, D, &format!("{qt}.norm"), &out2);
    b.g.copy((&out2).into(), (&out).into(), nobj * D);
    // row 149 is the task token (written by the first copy, never touched since)
    let class = b.g.buffer(QUERIES * (CLASSES + 1));
    let masks = b.g.buffer(QUERIES * cells);
    let resized = b.g.buffer(QUERIES * most);
    let bias = b.g.buffer(NHEAD * QUERIES * most);
    let dn = b.g.buffer(QUERIES * D);
    let (e1, e2) = (b.g.buffer(QUERIES * D), b.g.buffer(QUERIES * D));
    let heads = |b: &mut Builder, next: Option<usize>| {
        b.layer_norm(&out, QUERIES, D, &format!("{de}.decoder_norm"), &dn);
        b.linear(&dn, QUERIES, D, &format!("{de}.class_embed"), CLASSES + 1, &class, Out::Store(Act::None));
        b.linear(&dn, QUERIES, D, &format!("{de}.mask_embed.layers.0.0"), D, &e1, Out::Store(Act::Relu));
        b.linear(&e1, QUERIES, D, &format!("{de}.mask_embed.layers.1.0"), D, &e2, Out::Store(Act::Relu));
        b.linear(&e2, QUERIES, D, &format!("{de}.mask_embed.layers.2.0"), D, &e1, Out::Store(Act::None));
        b.g.gemm(&e1, QUERIES, D, 0, mask_features, 0, cells, D, None, &masks, cells, Out::Store(Act::None));
        if let Some(lv) = next {
            let (lh, lw, _) = shapes[lv];
            b.g.resize_bilinear((&masks).into(), QUERIES, h4, w4, (&resized).into(), lh, lw, false);
            b.g.mask_bias(&resized, QUERIES, lh * lw, NHEAD, &bias);
        }
    };
    heads(b, Some(0));
    for l in 0..DEC_LAYERS {
        let lv = l % LEVELS;
        let (lh, lw, _) = shapes[lv];
        let nk = lh * lw;
        let p = |n: &str| format!("{de}.layers.{l}.{n}");
        b.g.sum((&out).into(), (&qemb).into(), (&qk).into(), QUERIES * D, Act::None);
        b.mha(&p("cross_attn.multihead_attn"), &qk, QUERIES, &keys[lv], &feats[lv], nk, Some(&bias), &wk, &out);
        b.layer_norm(&out, QUERIES, D, &p("cross_attn.norm"), &out2);
        // self-attention, DETR style: positions on queries and keys, not on values
        b.g.sum((&out2).into(), (&qemb).into(), (&qk).into(), QUERIES * D, Act::None);
        b.linear(&qk, QUERIES, D, &p("self_attn.self_attn.q_proj"), D, &wk.qq, Out::Store(Act::None));
        b.linear(&qk, QUERIES, D, &p("self_attn.self_attn.k_proj"), D, &wk.kk, Out::Store(Act::None));
        b.linear(&out2, QUERIES, D, &p("self_attn.self_attn.v_proj"), D, &wk.vv, Out::Store(Act::None));
        b.attend(&wk.qq, QUERIES, &wk.kk, &wk.vv, QUERIES, None, &wk.ctx);
        b.linear(&wk.ctx, QUERIES, D, &p("self_attn.self_attn.out_proj"), D, &out2, Out::Add);
        b.layer_norm(&out2, QUERIES, D, &p("self_attn.norm"), &out);
        b.linear(&out, QUERIES, D, &p("ffn.linear1"), FFN, &hid, Out::Store(Act::Relu));
        b.linear(&hid, QUERIES, FFN, &p("ffn.linear2"), D, &out, Out::Add);
        b.layer_norm(&out, QUERIES, D, &p("ffn.norm"), &out2);
        b.g.copy((&out2).into(), (&out).into(), QUERIES * D);
        heads(b, (l + 1 < DEC_LAYERS).then_some((l + 1) % LEVELS));
        b.g.submit();
    }
    (class, masks)
}

/// Semantic scores `Σ_q softmax(class_q)[c] · sigmoid(mask_q)` per cell and class, summed over the rows of the
/// group matrix → `[cells × rows]`.
fn groups_of(b: &mut Builder, class: &wgpu::Buffer, masks: &wgpu::Buffer, cells: usize, groups: &[f32], rows: usize) -> wgpu::Buffer {
    let probs = b.g.buffer(QUERIES * (CLASSES + 1));
    b.g.softmax(class, QUERIES, CLASSES + 1, &probs);
    let probs_t = b.g.buffer(QUERIES * (CLASSES + 1));
    b.g.transpose((&probs).into(), QUERIES, CLASSES + 1, (&probs_t).into());
    let sig = b.g.buffer(QUERIES * cells);
    b.g.activate(masks.into(), (&sig).into(), QUERIES * cells, Act::Sigmoid);
    let sig_t = b.g.buffer(QUERIES * cells);
    b.g.transpose((&sig).into(), QUERIES, cells, (&sig_t).into());
    let scores = b.g.buffer(cells * CLASSES);
    // [cells × Q] · [classes × Q]ᵀ (the first 150 rows of the transposed probabilities: "no object" left out)
    b.g.gemm(&sig_t, cells, QUERIES, 0, &probs_t, 0, CLASSES, QUERIES, None, &scores, CLASSES, Out::Store(Act::None));
    let gm = b.g.upload(groups);
    let out = b.g.buffer(cells * rows);
    b.g.gemm(&scores, cells, CLASSES, 0, &gm, 0, rows, CLASSES, None, &out, rows, Out::Store(Act::None));
    out
}
