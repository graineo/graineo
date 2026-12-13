//! TOPIQ-IAA (C. Chen et al., "TOPIQ: A Top-down Approach from Semantics to Distortions for Image Quality
//! Assessment", IEEE TIP 2024, arXiv:2308.03060): an aesthetic rating 1–10 learned on AVA, computed from the
//! pixels of the unedited preview. graineo's own implementation of the network after the paper and the tensor names
//! and shapes of the published weights (module `topiq-iaa`, CC BY-NC-SA 4.0, non-commercial only).
//!
//! Network (variant with a Swin backbone):
//! - **Backbone** Swin-B (patch 4, window 12, input 384×384, ImageNet normalisation): stages of 2, 2, 18 and 2
//!   blocks with 128, 256, 512, 1024 channels and 4, 8, 16, 32 heads; window attention with a learned relative
//!   position bias, every second block on windows shifted by half a window (with a mask between the wrapped
//!   regions); patch merging at the end of the first three stages. The outputs of the four stages are the features
//!   (256 @ 48², 512 @ 24², 1024 @ 12², 1024 @ 12²).
//! - **Per stage:** gated pooling (1×1 split into a value and a gate path; gate = 1×1 → GELU → 3×3 → GELU → 3×3 →
//!   sigmoid), average pooling to 12×12, 1×1 reduction to 512 channels + GELU, a learned separable position
//!   embedding (32 rows, 32 columns, resampled bicubically to 12) and one self-attention layer (pre-norm, 8 heads,
//!   feed-forward 2048).
//! - **Top-down:** the coarsest stage is the query; three cross-attention layers attend to the next finer stage
//!   each, then one self-attention layer, the mean over the 144 tokens and an MLP to a distribution over the
//!   ratings 1–10. The score is its mean.

use std::collections::HashMap;
use std::path::Path;

use crate::nn::{self, MultiHead};
use crate::semantic::Tensor;

/// File of the network in the module folder of `topiq-iaa` (Safetensors, made from the checkpoint at installation).
pub const FILE: &str = "topiq-iaa.safetensors";

/// Scorer ID (`aesthetic_score.scorer`).
pub const ID: &str = "topiq:cfanet_iaa_ava_swin";

/// Version of the stored values: weights and preprocessing.
pub const VERSION: &str = "cfanet_iaa_ava_swin-393b41b4@384";

/// Side of the (square) network input.
pub const SIDE: usize = 384;
/// Shorter side of the preview the scorer asks for (the input is resized to 384×384 anyway).
pub const PREVIEW_SIDE: u32 = 512;

pub(crate) const DIMS: [usize; 4] = [128, 256, 512, 1024];
pub(crate) const HEADS: [usize; 4] = [4, 8, 16, 32];
pub(crate) const DEPTHS: [usize; 4] = [2, 2, 18, 2];
pub(crate) const WINDOW: usize = 12;
pub(crate) const PATCH: usize = 4;
pub(crate) const INTER: usize = 512;
pub(crate) const INTER_HEADS: usize = 8;
pub(crate) const FEED: usize = 2048;
const CLASSES: usize = 10;
pub(crate) const EPS: f32 = 1e-5;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// Is this tensor of the checkpoint needed (the classification head and the backbone's final norm are not; index
/// buffers and masks are recomputed)?
pub fn is_needed(name: &str) -> bool {
    !(name.starts_with("semantic_model.head.") || name.starts_with("semantic_model.norm.") || name.ends_with("relative_position_index") || name.ends_with("attn_mask"))
}

/// Every tensor the computation reads, with its shape (checked on load).
fn expected() -> Vec<(String, Vec<usize>)> {
    let mut v: Vec<(String, Vec<usize>)> = Vec::new();
    let mut add = |n: String, s: &[usize]| v.push((n, s.to_vec()));
    add("semantic_model.patch_embed.proj.weight".into(), &[DIMS[0], 3, PATCH, PATCH]);
    for n in ["proj.bias", "norm.weight", "norm.bias"] {
        add(format!("semantic_model.patch_embed.{n}"), &[DIMS[0]]);
    }
    for (s, &c) in DIMS.iter().enumerate() {
        for b in 0..DEPTHS[s] {
            let p = |n: &str| format!("semantic_model.layers.{s}.blocks.{b}.{n}");
            for n in ["norm1.weight", "norm1.bias", "norm2.weight", "norm2.bias", "attn.proj.bias", "mlp.fc2.bias"] {
                add(p(n), &[c]);
            }
            add(p("attn.relative_position_bias_table"), &[(2 * WINDOW - 1) * (2 * WINDOW - 1), HEADS[s]]);
            add(p("attn.qkv.weight"), &[3 * c, c]);
            add(p("attn.qkv.bias"), &[3 * c]);
            add(p("attn.proj.weight"), &[c, c]);
            add(p("mlp.fc1.weight"), &[4 * c, c]);
            add(p("mlp.fc1.bias"), &[4 * c]);
            add(p("mlp.fc2.weight"), &[c, 4 * c]);
        }
        if s < 3 {
            add(format!("semantic_model.layers.{s}.downsample.norm.weight"), &[4 * c]);
            add(format!("semantic_model.layers.{s}.downsample.norm.bias"), &[4 * c]);
            add(format!("semantic_model.layers.{s}.downsample.reduction.weight"), &[2 * c, 4 * c]);
        }
    }
    let attn = |v: &mut Vec<(String, Vec<usize>)>, p: &str, cross: bool| {
        let mut names = vec!["self_attn"];
        if cross {
            names = vec!["multihead_attn"];
        }
        for a in names {
            v.push((format!("{p}.{a}.in_proj_weight"), vec![3 * INTER, INTER]));
            v.push((format!("{p}.{a}.in_proj_bias"), vec![3 * INTER]));
            v.push((format!("{p}.{a}.out_proj.weight"), vec![INTER, INTER]));
            v.push((format!("{p}.{a}.out_proj.bias"), vec![INTER]));
        }
        v.push((format!("{p}.linear1.weight"), vec![FEED, INTER]));
        v.push((format!("{p}.linear1.bias"), vec![FEED]));
        v.push((format!("{p}.linear2.weight"), vec![INTER, FEED]));
        v.push((format!("{p}.linear2.bias"), vec![INTER]));
        for n in if cross { &["norm1", "norm2", "norm3"][..] } else { &["norm1", "norm2"][..] } {
            v.push((format!("{p}.{n}.weight"), vec![INTER]));
            v.push((format!("{p}.{n}.bias"), vec![INTER]));
        }
    };
    for (i, &d) in FEATURES.iter().enumerate() {
        v.push((format!("weight_pool.{i}.splitconv.weight"), vec![2 * d, d, 1, 1]));
        v.push((format!("weight_pool.{i}.splitconv.bias"), vec![2 * d]));
        v.push((format!("weight_pool.{i}.weight_blk.0.weight"), vec![64, d, 1, 1]));
        v.push((format!("weight_pool.{i}.weight_blk.0.bias"), vec![64]));
        v.push((format!("weight_pool.{i}.weight_blk.2.weight"), vec![64, 64, 3, 3]));
        v.push((format!("weight_pool.{i}.weight_blk.2.bias"), vec![64]));
        v.push((format!("weight_pool.{i}.weight_blk.4.weight"), vec![1, 64, 3, 3]));
        v.push((format!("weight_pool.{i}.weight_blk.4.bias"), vec![1]));
        v.push((format!("dim_reduce.{i}.0.weight"), vec![INTER, d, 1, 1]));
        v.push((format!("dim_reduce.{i}.0.bias"), vec![INTER]));
        attn(&mut v, &format!("sa_attn_blks.{i}.layers.0"), false);
        if i < 3 {
            attn(&mut v, &format!("attn_blks.{i}.layers.0"), true);
        }
    }
    attn(&mut v, "attn_pool", false);
    v.push(("h_emb".into(), vec![1, INTER / 2, 32, 1]));
    v.push(("w_emb".into(), vec![1, INTER / 2, 1, 32]));
    for n in ["0", "3"] {
        v.push((format!("score_linear.{n}.weight"), vec![INTER]));
        v.push((format!("score_linear.{n}.bias"), vec![INTER]));
    }
    for n in ["1", "4"] {
        v.push((format!("score_linear.{n}.weight"), vec![INTER, INTER]));
        v.push((format!("score_linear.{n}.bias"), vec![INTER]));
    }
    v.push(("score_linear.6.weight".into(), vec![CLASSES, INTER]));
    v.push(("score_linear.6.bias".into(), vec![CLASSES]));
    v
}

/// Channels of the four backbone features (outputs of the stages, after patch merging).
pub(crate) const FEATURES: [usize; 4] = [256, 512, 1024, 1024];
/// Side of the four features.
pub(crate) const FEATURE_SIDES: [usize; 4] = [48, 24, 12, 12];
/// Side of the token grid of the heads (the coarsest feature).
pub(crate) const GRID: usize = 12;

/// The loaded TOPIQ-IAA network.
pub struct TopiqIaa {
    t: HashMap<String, Tensor>,
    /// relative position bias per backbone block `[heads × N × N]` (N = window², without mask)
    bias: Vec<Vec<f32>>,
    /// position embedding of the heads `[144 × 512]`
    pos: Vec<f32>,
}

impl TopiqIaa {
    pub fn load(file: &Path) -> Result<TopiqIaa, String> {
        let t = crate::semantic::safetensors(file, &is_needed)?;
        for (name, form) in expected() {
            let x = t.get(&name).ok_or_else(|| format!("TOPIQ: tensor {name} missing"))?;
            if x.form != form {
                return Err(format!("TOPIQ: {name} has shape {:?}, expected {form:?}", x.form));
            }
        }
        let mut bias = Vec::new();
        for (s, &heads) in HEADS.iter().enumerate() {
            let ws = WINDOW.min(stage_side(s));
            for b in 0..DEPTHS[s] {
                let table = &t[&format!("semantic_model.layers.{s}.blocks.{b}.attn.relative_position_bias_table")].data;
                bias.push(relative_bias(table, ws, heads));
            }
        }
        // separable position embedding: rows from h_emb, columns from w_emb, each resampled 32 → 12
        let (he, we) = (&t["h_emb"].data, &t["w_emb"].data);
        let half = INTER / 2;
        let hr: Vec<Vec<f32>> = (0..half).map(|c| nn::bicubic_1d(&he[c * 32..(c + 1) * 32], GRID)).collect();
        let wr: Vec<Vec<f32>> = (0..half).map(|c| nn::bicubic_1d(&we[c * 32..(c + 1) * 32], GRID)).collect();
        let mut pos = vec![0f32; GRID * GRID * INTER];
        for y in 0..GRID {
            for x in 0..GRID {
                let row = &mut pos[(y * GRID + x) * INTER..][..INTER];
                for c in 0..half {
                    row[c] = hr[c][y];
                    row[half + c] = wr[c][x];
                }
            }
        }
        Ok(TopiqIaa { t, bias, pos })
    }

    fn w(&self, name: &str) -> &[f32] {
        &self.t[name].data
    }

    /// A weight tensor of the network by its checkpoint name (the card path uploads them).
    pub(crate) fn tensor(&self, name: &str) -> &[f32] {
        self.w(name)
    }

    /// Relative position bias of backbone block `block` (counted over all stages) `[heads × N × N]`.
    pub(crate) fn rel_bias(&self, block: usize) -> &[f32] {
        &self.bias[block]
    }

    /// Position embedding of the heads `[144 × 512]`.
    pub(crate) fn pos(&self) -> &[f32] {
        &self.pos
    }

    /// The small end of the heads (score MLP), for a computation of the rest elsewhere (the card).
    pub(crate) fn tail(&self) -> Tail {
        Tail(self.t.iter().filter(|(n, _)| n.starts_with("score_linear.")).map(|(n, t)| (n.clone(), t.data.clone())).collect())
    }

    /// Network input from an image: resized to 384×384 (antialiased bilinear, aspect not kept, as trained), ImageNet
    /// normalisation, channels first.
    pub fn prepare(img: &image::RgbImage) -> Vec<f32> {
        let f = image::DynamicImage::ImageRgb8(img.clone()).to_rgb32f();
        let r = image::imageops::resize(&f, SIDE as u32, SIDE as u32, image::imageops::FilterType::Triangle);
        let mut out = vec![0f32; 3 * SIDE * SIDE];
        for (i, p) in r.pixels().enumerate() {
            for c in 0..3 {
                out[c * SIDE * SIDE + i] = (p.0[c] - MEAN[c]) / STD[c];
            }
        }
        out
    }

    /// Score of one image (mean rating 1–10).
    pub fn score(&self, img: &image::RgbImage) -> f32 {
        mean_rating(&self.distribution(&Self::prepare(img)))
    }

    /// Distribution over the ratings 1–10 for a prepared input (`[3 × 384 × 384]`, see [`TopiqIaa::prepare`]).
    pub fn distribution(&self, input: &[f32]) -> Vec<f32> {
        assert_eq!(input.len(), 3 * SIDE * SIDE);
        let feats = self.backbone(input);
        self.heads(&feats)
    }

    // ─────────────────────────────────────────── backbone (Swin-B)

    /// The four backbone features of a prepared input (public for measurements, see `tests/topiq_speed.rs`).
    pub fn backbone(&self, input: &[f32]) -> Vec<Vec<f32>> {
        // patch embedding: 4×4 patches → 128 channels (weight order: channel, y, x) + layer norm
        let side = SIDE / PATCH;
        let k = 3 * PATCH * PATCH;
        let patches = patches(input);
        let mut x = nn::linear(&patches, side * side, self.w("semantic_model.patch_embed.proj.weight"), DIMS[0], k, Some(self.w("semantic_model.patch_embed.proj.bias")));
        nn::layer_norm(&mut x, DIMS[0], self.w("semantic_model.patch_embed.norm.weight"), self.w("semantic_model.patch_embed.norm.bias"), EPS);
        let mut feats = Vec::with_capacity(4);
        let mut block = 0;
        for s in 0..4 {
            let r = stage_side(s);
            for b in 0..DEPTHS[s] {
                let ws = WINDOW.min(r);
                let shift = if b % 2 == 1 && r > WINDOW { WINDOW / 2 } else { 0 };
                self.swin_block(&mut x, s, b, r, ws, shift, &self.bias[block]);
                block += 1;
            }
            if s < 3 {
                x = self.merge(&x, s, r);
            }
            feats.push(x.clone());
        }
        feats
    }

    #[allow(clippy::too_many_arguments)]
    fn swin_block(&self, x: &mut [f32], s: usize, b: usize, r: usize, ws: usize, shift: usize, rel: &[f32]) {
        let c = DIMS[s];
        let heads = HEADS[s];
        let l = r * r;
        let p = |n: &str| format!("semantic_model.layers.{s}.blocks.{b}.{n}");
        let mut xn = x.to_vec();
        nn::layer_norm(&mut xn, c, self.w(&p("norm1.weight")), self.w(&p("norm1.bias")), EPS);
        let qkv = nn::linear(&xn, l, self.w(&p("attn.qkv.weight")), 3 * c, c, Some(self.w(&p("attn.qkv.bias"))));
        let n = ws * ws;
        let nw = r / ws;
        let mut ctx = vec![0f32; l * c];
        let mut gathered = vec![0f32; n * 3 * c];
        let mut bias = vec![0f32; heads * n * n];
        let (tokens, regions) = window_tokens(r, ws, shift);
        for w in 0..nw * nw {
            let idx = &tokens[w * n..(w + 1) * n];
            let ids = &regions[w * n..(w + 1) * n];
            for (t, &o) in idx.iter().enumerate() {
                let o = o as usize;
                gathered[t * 3 * c..(t + 1) * 3 * c].copy_from_slice(&qkv[o * 3 * c..(o + 1) * 3 * c]);
            }
            let mixed = ids.iter().any(|&v| v != ids[0]);
            let bias_ref: &[f32] = if mixed {
                for h in 0..heads {
                    for a in 0..n {
                        for bb in 0..n {
                            let m = if ids[a] != ids[bb] { -100.0 } else { 0.0 };
                            bias[(h * n + a) * n + bb] = rel[(h * n + a) * n + bb] + m;
                        }
                    }
                }
                &bias
            } else {
                rel
            };
            let out = nn::attend(&gathered, n, &gathered[c..], &gathered[2 * c..], n, c, 3 * c, heads, Some(bias_ref));
            for (t, &o) in idx.iter().enumerate() {
                let o = o as usize;
                ctx[o * c..(o + 1) * c].copy_from_slice(&out[t * c..(t + 1) * c]);
            }
        }
        let proj = nn::linear(&ctx, l, self.w(&p("attn.proj.weight")), c, c, Some(self.w(&p("attn.proj.bias"))));
        x.iter_mut().zip(&proj).for_each(|(a, b)| *a += b);
        let mut xn = x.to_vec();
        nn::layer_norm(&mut xn, c, self.w(&p("norm2.weight")), self.w(&p("norm2.bias")), EPS);
        let mut h = nn::linear(&xn, l, self.w(&p("mlp.fc1.weight")), 4 * c, c, Some(self.w(&p("mlp.fc1.bias"))));
        nn::gelu(&mut h);
        let y = nn::linear(&h, l, self.w(&p("mlp.fc2.weight")), c, 4 * c, Some(self.w(&p("mlp.fc2.bias"))));
        x.iter_mut().zip(&y).for_each(|(a, b)| *a += b);
    }

    /// Patch merging: 2×2 neighbours side by side (order: (0,0), (1,0), (0,1), (1,1) as (row, column)), layer norm,
    /// linear 4C → 2C without bias.
    fn merge(&self, x: &[f32], s: usize, r: usize) -> Vec<f32> {
        let c = DIMS[s];
        let h = r / 2;
        let mut cat = vec![0f32; h * h * 4 * c];
        for i in 0..h {
            for j in 0..h {
                let dst = &mut cat[(i * h + j) * 4 * c..][..4 * c];
                for (q, (dy, dx)) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
                    let o = (2 * i + dy) * r + 2 * j + dx;
                    dst[q * c..(q + 1) * c].copy_from_slice(&x[o * c..(o + 1) * c]);
                }
            }
        }
        let p = |n: &str| format!("semantic_model.layers.{s}.downsample.{n}");
        nn::layer_norm(&mut cat, 4 * c, self.w(&p("norm.weight")), self.w(&p("norm.bias")), EPS);
        nn::linear(&cat, h * h, self.w(&p("reduction.weight")), 2 * c, 4 * c, None)
    }

    // ─────────────────────────────────────────── TOPIQ heads

    /// The distribution over the ratings from the four backbone features (public for measurements).
    pub fn heads(&self, feats: &[Vec<f32>]) -> Vec<f32> {
        let n = GRID * GRID;
        let mut tokens: Vec<Vec<f32>> = Vec::with_capacity(4);
        for i in (0..4).rev() {
            let (d, r) = (FEATURES[i], FEATURE_SIDES[i]);
            let l = r * r;
            // gated pooling
            let split = nn::linear(&feats[i], l, self.w(&format!("weight_pool.{i}.splitconv.weight")), 2 * d, d, Some(self.w(&format!("weight_pool.{i}.splitconv.bias"))));
            let mut value = vec![0f32; l * d];
            let mut gate_in = vec![0f32; l * d];
            for t in 0..l {
                value[t * d..(t + 1) * d].copy_from_slice(&split[t * 2 * d..t * 2 * d + d]);
                gate_in[t * d..(t + 1) * d].copy_from_slice(&split[t * 2 * d + d..(t + 1) * 2 * d]);
            }
            let wb = |k: usize, n: &str| format!("weight_pool.{i}.weight_blk.{k}.{n}");
            let mut g = nn::linear(&gate_in, l, self.w(&wb(0, "weight")), 64, d, Some(self.w(&wb(0, "bias"))));
            nn::gelu(&mut g);
            let mut g = nn::conv3x3(&g, r, r, 64, self.w(&wb(2, "weight")), self.w(&wb(2, "bias")), 64);
            nn::gelu(&mut g);
            let mut g = nn::conv3x3(&g, r, r, 64, self.w(&wb(4, "weight")), self.w(&wb(4, "bias")), 1);
            nn::sigmoid(&mut g);
            nn::gelu(&mut value);
            for t in 0..l {
                value[t * d..(t + 1) * d].iter_mut().for_each(|v| *v *= g[t]);
            }
            if r > GRID {
                value = nn::avg_pool(&value, r, r, d, r / GRID);
            }
            let mut x = nn::linear(&value, n, self.w(&format!("dim_reduce.{i}.0.weight")), INTER, d, Some(self.w(&format!("dim_reduce.{i}.0.bias"))));
            nn::gelu(&mut x);
            x.iter_mut().zip(&self.pos).for_each(|(a, b)| *a += b);
            self.encoder(&mut x, &format!("sa_attn_blks.{i}.layers.0"));
            tokens.push(x);
        }
        // coarse to fine: the coarsest stage asks the finer ones
        let mut query = tokens[0].clone();
        for (i, kv) in tokens.iter().enumerate().skip(1) {
            self.decoder(&mut query, kv, &format!("attn_blks.{}.layers.0", i - 1));
        }
        self.encoder(&mut query, "attn_pool");
        mean_and_score(&query, |n| self.w(n))
    }

    fn attention(&self, p: &str, a: &str) -> MultiHead<'_> {
        MultiHead {
            in_w: self.w(&format!("{p}.{a}.in_proj_weight")),
            in_b: self.w(&format!("{p}.{a}.in_proj_bias")),
            out_w: self.w(&format!("{p}.{a}.out_proj.weight")),
            out_b: self.w(&format!("{p}.{a}.out_proj.bias")),
            heads: INTER_HEADS,
        }
    }

    fn feed_forward(&self, x: &mut [f32], p: &str, norm: &str) {
        let n = x.len() / INTER;
        let mut xn = x.to_vec();
        nn::layer_norm(&mut xn, INTER, self.w(&format!("{p}.{norm}.weight")), self.w(&format!("{p}.{norm}.bias")), EPS);
        let mut h = nn::linear(&xn, n, self.w(&format!("{p}.linear1.weight")), FEED, INTER, Some(self.w(&format!("{p}.linear1.bias"))));
        nn::gelu(&mut h);
        let y = nn::linear(&h, n, self.w(&format!("{p}.linear2.weight")), INTER, FEED, Some(self.w(&format!("{p}.linear2.bias"))));
        x.iter_mut().zip(&y).for_each(|(a, b)| *a += b);
    }

    /// Self-attention layer, pre-norm.
    fn encoder(&self, x: &mut [f32], p: &str) {
        let n = x.len() / INTER;
        let mut xn = x.to_vec();
        nn::layer_norm(&mut xn, INTER, self.w(&format!("{p}.norm1.weight")), self.w(&format!("{p}.norm1.bias")), EPS);
        let a = self.attention(p, "self_attn").forward(&xn, n, &xn, n, INTER);
        x.iter_mut().zip(&a).for_each(|(v, b)| *v += b);
        self.feed_forward(x, p, "norm2");
    }

    /// Cross-attention layer, pre-norm (queries `norm1`, keys/values `norm2`, feed-forward `norm3`).
    fn decoder(&self, query: &mut [f32], kv: &[f32], p: &str) {
        let (nq, nk) = (query.len() / INTER, kv.len() / INTER);
        let mut m = kv.to_vec();
        nn::layer_norm(&mut m, INTER, self.w(&format!("{p}.norm2.weight")), self.w(&format!("{p}.norm2.bias")), EPS);
        let mut q = query.to_vec();
        nn::layer_norm(&mut q, INTER, self.w(&format!("{p}.norm1.weight")), self.w(&format!("{p}.norm1.bias")), EPS);
        let a = self.attention(p, "multihead_attn").forward(&q, nq, &m, nk, INTER);
        query.iter_mut().zip(&a).for_each(|(v, b)| *v += b);
        self.feed_forward(query, p, "norm3");
    }
}

/// The input cut into 4×4 patches, one row of `3·4·4` values (channel, y, x: the order of the patch embedding's
/// weight) per patch, patches row by row: `[96² × 48]`.
pub fn patches(input: &[f32]) -> Vec<f32> {
    let side = SIDE / PATCH;
    let k = 3 * PATCH * PATCH;
    let mut patches = vec![0f32; side * side * k];
    for py in 0..side {
        for px in 0..side {
            let row = &mut patches[(py * side + px) * k..][..k];
            for c in 0..3 {
                for dy in 0..PATCH {
                    for dx in 0..PATCH {
                        row[(c * PATCH + dy) * PATCH + dx] = input[c * SIDE * SIDE + (py * PATCH + dy) * SIDE + px * PATCH + dx];
                    }
                }
            }
        }
    }
    patches
}

/// The end of the heads: mean over the 144 tokens of the last self-attention, layer norm, MLP to the 10 ratings,
/// softmax. `w` gives a tensor by its name.
fn mean_and_score<'a>(query: &[f32], w: impl Fn(&str) -> &'a [f32]) -> Vec<f32> {
    let n = query.len() / INTER;
    let mut f = vec![0f32; INTER];
    for t in 0..n {
        f.iter_mut().zip(&query[t * INTER..(t + 1) * INTER]).for_each(|(a, b)| *a += b);
    }
    f.iter_mut().for_each(|a| *a /= n as f32);
    nn::layer_norm(&mut f, INTER, w("score_linear.0.weight"), w("score_linear.0.bias"), EPS);
    let mut f = nn::linear(&f, 1, w("score_linear.1.weight"), INTER, INTER, Some(w("score_linear.1.bias")));
    nn::gelu(&mut f);
    nn::layer_norm(&mut f, INTER, w("score_linear.3.weight"), w("score_linear.3.bias"), EPS);
    let mut f = nn::linear(&f, 1, w("score_linear.4.weight"), INTER, INTER, Some(w("score_linear.4.bias")));
    nn::gelu(&mut f);
    let mut logits = nn::linear(&f, 1, w("score_linear.6.weight"), CLASSES, INTER, Some(w("score_linear.6.bias")));
    nn::softmax_rows(&mut logits, CLASSES);
    logits
}

/// The weights of [`mean_and_score`], kept apart from the network (the card path computes everything before it).
pub(crate) struct Tail(HashMap<String, Vec<f32>>);

impl Tail {
    /// Distribution over the ratings from the output of the last self-attention `[144 × 512]`.
    pub(crate) fn distribution(&self, query: &[f32]) -> Vec<f32> {
        mean_and_score(query, |n| &self.0[n])
    }
}

/// The tokens of every window of a stage with side `r`, window side `ws` and shift `shift`: for window `w` (row by row)
/// and its token `t`, `tokens[w·ws² + t]` is the token of the stage it holds, `regions[…]` the region of the shifted grid
/// (tokens of different regions must not attend to each other: the windows at the end mix wrapped-around pixels; all 0
/// without shift).
pub(crate) fn window_tokens(r: usize, ws: usize, shift: usize) -> (Vec<u32>, Vec<u32>) {
    let n = ws * ws;
    let nw = r / ws;
    let region = |q: usize| if q < r - ws { 0 } else if q < r - shift { 1 } else { 2 };
    let mut tokens = vec![0u32; nw * nw * n];
    let mut regions = vec![0u32; nw * nw * n];
    for wy in 0..nw {
        for wx in 0..nw {
            let w = wy * nw + wx;
            for i in 0..ws {
                for j in 0..ws {
                    let (sy, sx) = (wy * ws + i, wx * ws + j);
                    // the shifted grid at (sy, sx) holds the pixel (sy + shift, sx + shift), wrapped
                    tokens[w * n + i * ws + j] = (((sy + shift) % r) * r + (sx + shift) % r) as u32;
                    regions[w * n + i * ws + j] = if shift > 0 { (3 * region(sy) + region(sx)) as u32 } else { 0 };
                }
            }
        }
    }
    (tokens, regions)
}

/// Side of the token grid in a backbone stage (96, 48, 24, 12).
pub(crate) fn stage_side(s: usize) -> usize {
    SIDE / PATCH >> s
}

/// Relative position bias of a window `[heads × N × N]` from the learned table `[(2ws−1)² × heads]`.
fn relative_bias(table: &[f32], ws: usize, heads: usize) -> Vec<f32> {
    let n = ws * ws;
    let span = 2 * WINDOW - 1;
    let mut out = vec![0f32; heads * n * n];
    for a in 0..n {
        let (ya, xa) = (a / ws, a % ws);
        for b in 0..n {
            let (yb, xb) = (b / ws, b % ws);
            let idx = (ya + WINDOW - 1 - yb) * span + (xa + WINDOW - 1 - xb);
            for h in 0..heads {
                out[(h * n + a) * n + b] = table[idx * heads + h];
            }
        }
    }
    out
}

/// Mean of a distribution over the ratings 1–10.
pub fn mean_rating(dist: &[f32]) -> f32 {
    dist.iter().enumerate().map(|(k, p)| (k + 1) as f32 * p).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_bias_uses_offsets() {
        // table value = its index: bias of (a, b) is the index of their offset
        let span = 2 * WINDOW - 1;
        let table: Vec<f32> = (0..span * span).map(|i| i as f32).collect();
        let b = relative_bias(&table, 2, 1);
        // same token: offset (0, 0) → centre of the table
        let centre = ((WINDOW - 1) * span + WINDOW - 1) as f32;
        assert_eq!(b[0], centre);
        // token 0 = (0,0) vs token 3 = (1,1): offset (−1, −1)
        assert_eq!(b[3], centre - span as f32 - 1.0);
    }

    #[test]
    fn mean_of_distribution() {
        let mut d = vec![0.0; 10];
        d[4] = 0.5;
        d[6] = 0.5;
        assert!((mean_rating(&d) - 6.0).abs() < 1e-6);
    }

    #[test]
    fn needed_tensors() {
        assert!(!is_needed("semantic_model.head.weight"));
        assert!(!is_needed("semantic_model.layers.0.blocks.1.attn_mask"));
        assert!(is_needed("semantic_model.layers.0.blocks.1.attn.qkv.weight"));
        assert!(is_needed("h_emb"));
        assert_eq!(expected().len(), expected().iter().map(|e| &e.0).collect::<std::collections::HashSet<_>>().len());
    }
}
