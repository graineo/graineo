//! OneFormer (J. Jain, J. Li, M. Chiu, A. Hassani, N. Orlov, H. Shi, "OneFormer: One Transformer to Rule Universal
//! Image Segmentation", CVPR 2023) with a Swin-T backbone, trained on ADE20K (150 classes), task "semantic":
//! graineo's own implementation of the network after the paper and the tensor names and shapes of the published
//! weights (module `scene-classes`; weights MIT, the ADE20K terms allow non-commercial use only). Computed on the
//! CPU with the building blocks of [`crate::nn`] (matrix products through [`crate::linalg`]).
//!
//! Network:
//! - **Backbone** Swin-T (patch 4, window 7, channels 96/192/384/768, depths 2/2/6/2, heads 3/6/12/24); the
//!   outputs of the four stages before patch merging, each layer-normed, are the features (strides 4 … 32). Stages
//!   whose size is not a multiple of the window are padded with zeros for the attention, as the reference does.
//! - **Pixel decoder:** the three coarsest features, 1×1 + group norm to 256 channels, six layers of multi-scale
//!   deformable attention (8 heads, 3 levels, 4 points) with sine position embeddings; one FPN step to stride 4
//!   (lateral 1×1 + group norm, bilinear upsampling, 3×3 + group norm + ReLU); a 1×1 to the mask features.
//! - **Transformer decoder:** a task token from the text "the task is semantic" (token ids through a small MLP);
//!   149 object queries initialised by a two-layer query transformer over the mask features, plus the task token;
//!   nine layers of masked cross-attention (the levels in turn, keys outside the previous mask prediction blocked),
//!   self-attention and feed-forward (post-norm); class logits (150 + "no object") and mask logits per query.
//!
//! The semantic result per class is `Σ_q softmax(class_q)[c] · sigmoid(mask_q)` at stride 4.

use std::collections::HashMap;
use std::path::Path;

use crate::nn::{self, Level};
use crate::semantic::Tensor;

/// File of the network in the module folder (Safetensors, made from the checkpoint at installation).
pub const FILE: &str = "oneformer-ade20k-swin-tiny.safetensors";

pub(crate) const EMBED: usize = 96;
pub(crate) const DEPTHS: [usize; 4] = [2, 2, 6, 2];
pub(crate) const HEADS: [usize; 4] = [3, 6, 12, 24];
pub(crate) const WINDOW: usize = 7;
pub(crate) const D: usize = 256;
pub(crate) const NHEAD: usize = 8;
pub(crate) const ENC_LAYERS: usize = 6;
pub(crate) const ENC_FFN: usize = 1024;
pub(crate) const LEVELS: usize = 3;
pub(crate) const POINTS: usize = 4;
pub(crate) const DEC_LAYERS: usize = 9;
pub(crate) const QUERY_LAYERS: usize = 2;
pub(crate) const FFN: usize = 2048;
pub(crate) const QUERIES: usize = 150;
/// Number of ADE20K classes (the logits have one more: "no object").
pub const CLASSES: usize = 150;
pub(crate) const TASK_LEN: usize = 77;
pub(crate) const EPS: f32 = 1e-5;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];
/// Sides of the input must be multiples of this (patch embedding and three patch mergings).
pub const STRIDE: usize = 32;

/// Token ids (CLIP tokenizer, padded to 77) of the task text "the task is semantic", as the reference processor
/// gives them; the network reads them as numbers.
const TASK_IDS: [f32; 7] = [49406.0, 518.0, 10549.0, 533.0, 29119.0, 1550.0, 49407.0];

/// Is this tensor of the checkpoint needed? (The text mapper and the loss belong to training; index buffers are
/// recomputed.)
pub fn is_needed(name: &str) -> bool {
    name.starts_with("model.") && !name.contains("text_mapper") && !name.ends_with("relative_position_index") && true
}

/// Every tensor the computation reads, with its shape (checked on load). Names without the prefix `model.`.
fn expected() -> Vec<(String, Vec<usize>)> {
    let mut v: Vec<(String, Vec<usize>)> = Vec::new();
    let mut add = |n: String, s: &[usize]| v.push((n, s.to_vec()));
    let sw = "pixel_level_module.encoder";
    add(format!("{sw}.embeddings.patch_embeddings.projection.weight"), &[EMBED, 3, 4, 4]);
    add(format!("{sw}.embeddings.patch_embeddings.projection.bias"), &[EMBED]);
    add(format!("{sw}.embeddings.norm.weight"), &[EMBED]);
    add(format!("{sw}.embeddings.norm.bias"), &[EMBED]);
    for s in 0..4 {
        let c = EMBED << s;
        for b in 0..DEPTHS[s] {
            let p = |n: &str| format!("{sw}.encoder.layers.{s}.blocks.{b}.{n}");
            for n in ["attention.self.query", "attention.self.key", "attention.self.value", "attention.output.dense"] {
                add(p(&format!("{n}.weight")), &[c, c]);
                add(p(&format!("{n}.bias")), &[c]);
            }
            add(p("attention.self.relative_position_bias_table"), &[(2 * WINDOW - 1) * (2 * WINDOW - 1), HEADS[s]]);
            for n in ["layernorm_before", "layernorm_after"] {
                add(p(&format!("{n}.weight")), &[c]);
                add(p(&format!("{n}.bias")), &[c]);
            }
            add(p("intermediate.dense.weight"), &[4 * c, c]);
            add(p("intermediate.dense.bias"), &[4 * c]);
            add(p("output.dense.weight"), &[c, 4 * c]);
            add(p("output.dense.bias"), &[c]);
        }
        if s < 3 {
            add(format!("{sw}.encoder.layers.{s}.downsample.norm.weight"), &[4 * c]);
            add(format!("{sw}.encoder.layers.{s}.downsample.norm.bias"), &[4 * c]);
            add(format!("{sw}.encoder.layers.{s}.downsample.reduction.weight"), &[2 * c, 4 * c]);
        }
        add(format!("pixel_level_module.encoder.hidden_states_norms.stage{}.weight", s + 1), &[c]);
        add(format!("pixel_level_module.encoder.hidden_states_norms.stage{}.bias", s + 1), &[c]);
    }
    let pd = "pixel_level_module.decoder";
    for (l, cin) in [768, 384, 192].into_iter().enumerate() {
        add(format!("{pd}.input_projections.{l}.0.weight"), &[D, cin, 1, 1]);
        add(format!("{pd}.input_projections.{l}.0.bias"), &[D]);
        add(format!("{pd}.input_projections.{l}.1.weight"), &[D]);
        add(format!("{pd}.input_projections.{l}.1.bias"), &[D]);
    }
    add(format!("{pd}.level_embed"), &[LEVELS, D]);
    for l in 0..ENC_LAYERS {
        let p = |n: &str| format!("{pd}.encoder.layers.{l}.{n}");
        add(p("self_attn.sampling_offsets.weight"), &[NHEAD * LEVELS * POINTS * 2, D]);
        add(p("self_attn.sampling_offsets.bias"), &[NHEAD * LEVELS * POINTS * 2]);
        add(p("self_attn.attention_weights.weight"), &[NHEAD * LEVELS * POINTS, D]);
        add(p("self_attn.attention_weights.bias"), &[NHEAD * LEVELS * POINTS]);
        for n in ["value_proj", "output_proj"] {
            add(p(&format!("self_attn.{n}.weight")), &[D, D]);
            add(p(&format!("self_attn.{n}.bias")), &[D]);
        }
        for n in ["self_attn_layer_norm", "final_layer_norm"] {
            add(p(&format!("{n}.weight")), &[D]);
            add(p(&format!("{n}.bias")), &[D]);
        }
        add(p("fc1.weight"), &[ENC_FFN, D]);
        add(p("fc1.bias"), &[ENC_FFN]);
        add(p("fc2.weight"), &[D, ENC_FFN]);
        add(p("fc2.bias"), &[D]);
    }
    add(format!("{pd}.adapter_1.0.weight"), &[D, EMBED, 1, 1]);
    add(format!("{pd}.adapter_1.1.weight"), &[D]);
    add(format!("{pd}.adapter_1.1.bias"), &[D]);
    add(format!("{pd}.layer_1.0.weight"), &[D, D, 3, 3]);
    add(format!("{pd}.layer_1.1.weight"), &[D]);
    add(format!("{pd}.layer_1.1.bias"), &[D]);
    add(format!("{pd}.mask_projection.weight"), &[D, D, 1, 1]);
    add(format!("{pd}.mask_projection.bias"), &[D]);
    add("task_encoder.task_mlp.layers.0.0.weight".into(), &[D, TASK_LEN]);
    add("task_encoder.task_mlp.layers.0.0.bias".into(), &[D]);
    add("task_encoder.task_mlp.layers.1.0.weight".into(), &[D, D]);
    add("task_encoder.task_mlp.layers.1.0.bias".into(), &[D]);
    let tm = "transformer_module";
    add(format!("{tm}.level_embed.weight"), &[LEVELS, D]);
    add(format!("{tm}.queries_embedder.weight"), &[QUERIES, D]);
    let de = format!("{tm}.decoder");
    add(format!("{de}.decoder_norm.weight"), &[D]);
    add(format!("{de}.decoder_norm.bias"), &[D]);
    add(format!("{de}.class_embed.weight"), &[CLASSES + 1, D]);
    add(format!("{de}.class_embed.bias"), &[CLASSES + 1]);
    for i in 0..3 {
        add(format!("{de}.mask_embed.layers.{i}.0.weight"), &[D, D]);
        add(format!("{de}.mask_embed.layers.{i}.0.bias"), &[D]);
    }
    add(format!("{de}.query_input_projection.weight"), &[D, D, 1, 1]);
    add(format!("{de}.query_input_projection.bias"), &[D]);
    let qt = format!("{de}.query_transformer.decoder");
    for l in 0..QUERY_LAYERS {
        let p = |n: &str| format!("{qt}.layers.{l}.{n}");
        for a in ["self_attn", "multihead_attn"] {
            add(p(&format!("{a}.in_proj_weight")), &[3 * D, D]);
            add(p(&format!("{a}.in_proj_bias")), &[3 * D]);
            add(p(&format!("{a}.out_proj.weight")), &[D, D]);
            add(p(&format!("{a}.out_proj.bias")), &[D]);
        }
        for n in ["norm1", "norm2", "norm3"] {
            add(p(&format!("{n}.weight")), &[D]);
            add(p(&format!("{n}.bias")), &[D]);
        }
        add(p("linear1.weight"), &[FFN, D]);
        add(p("linear1.bias"), &[FFN]);
        add(p("linear2.weight"), &[D, FFN]);
        add(p("linear2.bias"), &[D]);
    }
    add(format!("{qt}.norm.weight"), &[D]);
    add(format!("{qt}.norm.bias"), &[D]);
    for l in 0..DEC_LAYERS {
        let p = |n: &str| format!("{de}.layers.{l}.{n}");
        add(p("cross_attn.multihead_attn.in_proj_weight"), &[3 * D, D]);
        add(p("cross_attn.multihead_attn.in_proj_bias"), &[3 * D]);
        add(p("cross_attn.multihead_attn.out_proj.weight"), &[D, D]);
        add(p("cross_attn.multihead_attn.out_proj.bias"), &[D]);
        for n in ["q_proj", "k_proj", "v_proj", "out_proj"] {
            add(p(&format!("self_attn.self_attn.{n}.weight")), &[D, D]);
            add(p(&format!("self_attn.self_attn.{n}.bias")), &[D]);
        }
        for n in ["cross_attn.norm", "self_attn.norm", "ffn.norm"] {
            add(p(&format!("{n}.weight")), &[D]);
            add(p(&format!("{n}.bias")), &[D]);
        }
        add(p("ffn.linear1.weight"), &[FFN, D]);
        add(p("ffn.linear1.bias"), &[FFN]);
        add(p("ffn.linear2.weight"), &[D, FFN]);
        add(p("ffn.linear2.bias"), &[D]);
    }
    v
}

/// Result of one run: per class a score map at stride 4 (`h × w`, row-major per class), not normalised.
pub struct Scores {
    pub w: usize,
    pub h: usize,
    /// `[CLASSES × h·w]`
    pub classes: Vec<f32>,
}

/// The loaded network.
pub struct OneFormer {
    t: HashMap<String, Tensor>,
    /// relative position bias per Swin block `[heads × 49 × 49]`
    rel: Vec<Vec<f32>>,
    /// the task token after the task MLP `[256]`
    task: Vec<f32>,
}

impl OneFormer {
    pub fn load(file: &Path) -> Result<OneFormer, String> {
        let raw = crate::semantic::safetensors(file, &|n| is_needed(n))?;
        let t: HashMap<String, Tensor> = raw.into_iter().map(|(k, v)| (k.strip_prefix("model.").unwrap_or(&k).to_string(), v)).collect();
        for (name, form) in expected() {
            let x = t.get(&name).ok_or_else(|| format!("OneFormer: tensor {name} missing"))?;
            if x.form != form {
                return Err(format!("OneFormer: {name} has shape {:?}, expected {form:?}", x.form));
            }
        }
        let mut rel = Vec::new();
        for s in 0..4 {
            for b in 0..DEPTHS[s] {
                let table = &t[&format!("pixel_level_module.encoder.encoder.layers.{s}.blocks.{b}.attention.self.relative_position_bias_table")].data;
                rel.push(relative_bias(table, HEADS[s]));
            }
        }
        let mut me = OneFormer { t, rel, task: Vec::new() };
        let mut ids = [0f32; TASK_LEN];
        ids[..TASK_IDS.len()].copy_from_slice(&TASK_IDS);
        let mut h = me.lin(&ids, 1, "task_encoder.task_mlp.layers.0.0", D, TASK_LEN);
        nn::relu(&mut h);
        me.task = me.lin(&h, 1, "task_encoder.task_mlp.layers.1.0", D, D);
        Ok(me)
    }

    fn w(&self, name: &str) -> &[f32] {
        &self.t[name].data
    }

    /// A weight tensor by its name without `model.` (the card path uploads them).
    pub(crate) fn tensor(&self, name: &str) -> &[f32] {
        self.w(name)
    }

    /// Is there a tensor of this name?
    pub(crate) fn has(&self, name: &str) -> bool {
        self.t.contains_key(name)
    }

    /// The task token after the task MLP `[256]`.
    pub(crate) fn task(&self) -> &[f32] {
        &self.task
    }

    /// Relative position bias of Swin block `block` (counted over all stages) `[heads × 49 × 49]`.
    pub(crate) fn rel_bias(&self, block: usize) -> &[f32] {
        &self.rel[block]
    }

    fn lin(&self, x: &[f32], m: usize, p: &str, out: usize, inn: usize) -> Vec<f32> {
        let b = self.t.get(&format!("{p}.bias")).map(|t| t.data.as_slice());
        nn::linear(x, m, self.w(&format!("{p}.weight")), out, inn, b)
    }

    fn ln(&self, x: &mut [f32], p: &str, d: usize) {
        nn::layer_norm(x, d, self.w(&format!("{p}.weight")), self.w(&format!("{p}.bias")), EPS);
    }

    fn gn(&self, x: &mut [f32], p: &str) {
        nn::group_norm(x, D, 32, self.w(&format!("{p}.weight")), self.w(&format!("{p}.bias")), EPS);
    }

    /// Network input from an image of `w × h` (both multiples of [`STRIDE`]): ImageNet normalisation, channels first.
    pub fn prepare(img: &image::RgbImage) -> Vec<f32> {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let mut out = vec![0f32; 3 * w * h];
        for (i, p) in img.pixels().enumerate() {
            for c in 0..3 {
                out[c * w * h + i] = (p.0[c] as f32 / 255.0 - MEAN[c]) / STD[c];
            }
        }
        out
    }

    /// Class scores of an image whose sides are multiples of [`STRIDE`].
    pub fn run(&self, img: &image::RgbImage) -> Result<Scores, String> {
        let (w, h) = (img.width() as usize, img.height() as usize);
        if w % STRIDE != 0 || h % STRIDE != 0 || w < WINDOW * STRIDE || h < WINDOW * STRIDE {
            return Err(format!("OneFormer: input {w}×{h} is not a multiple of {STRIDE}"));
        }
        let feats = self.backbone(&Self::prepare(img), h, w);
        let (mask_features, levels) = self.pixel_decoder(&feats, h, w);
        Ok(self.decode(&mask_features, &levels, h / 4, w / 4))
    }

    // ─────────────────────────────────────────── backbone (Swin-T)

    /// The four features `[h_s·w_s × c_s]` of a prepared input (`[3 × h × w]`), strides 4, 8, 16, 32.
    pub fn backbone(&self, input: &[f32], h: usize, w: usize) -> Vec<Vec<f32>> {
        let sw = "pixel_level_module.encoder";
        let (mut gh, mut gw) = (h / 4, w / 4);
        let patches = patches(input, h, w);
        let mut x = self.lin(&patches, gh * gw, &format!("{sw}.embeddings.patch_embeddings.projection"), EMBED, 48);
        self.ln(&mut x, &format!("{sw}.embeddings.norm"), EMBED);
        let mut feats = Vec::with_capacity(4);
        let mut block = 0;
        for s in 0..4 {
            let c = EMBED << s;
            for b in 0..DEPTHS[s] {
                // a stage not larger than the window: one window, no shift
                let small = gh.min(gw) <= WINDOW;
                let shift = if b % 2 == 1 && !small { WINDOW / 2 } else { 0 };
                self.swin_block(&mut x, s, b, gh, gw, shift, block);
                block += 1;
            }
            let mut f = x.clone();
            self.ln(&mut f, &format!("pixel_level_module.encoder.hidden_states_norms.stage{}", s + 1), c);
            feats.push(f);
            if s < 3 {
                x = self.merge(&x, s, gh, gw);
                gh /= 2;
                gw /= 2;
            }
        }
        feats
    }

    #[allow(clippy::too_many_arguments)]
    fn swin_block(&self, x: &mut [f32], s: usize, b: usize, gh: usize, gw: usize, shift: usize, block: usize) {
        let c = EMBED << s;
        let heads = HEADS[s];
        let p = |n: &str| format!("pixel_level_module.encoder.encoder.layers.{s}.blocks.{b}.{n}");
        let mut xn = x.to_vec();
        self.ln(&mut xn, &p("layernorm_before"), c);
        // zero padding to whole windows (after the norm, as the reference)
        let (ph, pw) = (gh.div_ceil(WINDOW) * WINDOW, gw.div_ceil(WINDOW) * WINDOW);
        let mut padded = vec![0f32; ph * pw * c];
        for y in 0..gh {
            padded[y * pw * c..(y * pw + gw) * c].copy_from_slice(&xn[y * gw * c..(y + 1) * gw * c]);
        }
        let l = ph * pw;
        let q = self.lin(&padded, l, &p("attention.self.query"), c, c);
        let k = self.lin(&padded, l, &p("attention.self.key"), c, c);
        let v = self.lin(&padded, l, &p("attention.self.value"), c, c);
        let n = WINDOW * WINDOW;
        let (tokens, regions) = window_tokens(ph, pw, shift);
        let rel = &self.rel[block];
        let mut ctx = vec![0f32; l * c];
        let (mut gq, mut gk, mut gv) = (vec![0f32; n * c], vec![0f32; n * c], vec![0f32; n * c]);
        let mut bias = vec![0f32; heads * n * n];
        for wi in 0..l / n {
            let idx = &tokens[wi * n..(wi + 1) * n];
            let ids = &regions[wi * n..(wi + 1) * n];
            for (t, &o) in idx.iter().enumerate() {
                let o = o as usize;
                gq[t * c..(t + 1) * c].copy_from_slice(&q[o * c..(o + 1) * c]);
                gk[t * c..(t + 1) * c].copy_from_slice(&k[o * c..(o + 1) * c]);
                gv[t * c..(t + 1) * c].copy_from_slice(&v[o * c..(o + 1) * c]);
            }
            let mixed = ids.iter().any(|&r| r != ids[0]);
            let bias_ref: &[f32] = if mixed {
                for h in 0..heads {
                    for a in 0..n {
                        for bb in 0..n {
                            bias[(h * n + a) * n + bb] = rel[(h * n + a) * n + bb] + if ids[a] != ids[bb] { -100.0 } else { 0.0 };
                        }
                    }
                }
                &bias
            } else {
                rel
            };
            let out = nn::attend(&gq, n, &gk, &gv, n, c, c, heads, Some(bias_ref));
            for (t, &o) in idx.iter().enumerate() {
                let o = o as usize;
                ctx[o * c..(o + 1) * c].copy_from_slice(&out[t * c..(t + 1) * c]);
            }
        }
        let proj = self.lin(&ctx, l, &p("attention.output.dense"), c, c);
        for y in 0..gh {
            for xx in 0..gw {
                let (dst, src) = ((y * gw + xx) * c, (y * pw + xx) * c);
                x[dst..dst + c].iter_mut().zip(&proj[src..src + c]).for_each(|(a, b)| *a += b);
            }
        }
        let mut xn = x.to_vec();
        self.ln(&mut xn, &p("layernorm_after"), c);
        let mut hdn = self.lin(&xn, gh * gw, &p("intermediate.dense"), 4 * c, c);
        nn::gelu(&mut hdn);
        let y = self.lin(&hdn, gh * gw, &p("output.dense"), c, 4 * c);
        x.iter_mut().zip(&y).for_each(|(a, b)| *a += b);
    }

    /// Patch merging: 2×2 neighbours side by side (order (0,0), (1,0), (0,1), (1,1) as (row, column)), layer norm,
    /// linear 4C → 2C without bias.
    fn merge(&self, x: &[f32], s: usize, gh: usize, gw: usize) -> Vec<f32> {
        let c = EMBED << s;
        let (h2, w2) = (gh / 2, gw / 2);
        let mut cat = vec![0f32; h2 * w2 * 4 * c];
        for i in 0..h2 {
            for j in 0..w2 {
                let dst = &mut cat[(i * w2 + j) * 4 * c..][..4 * c];
                for (q, (dy, dx)) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
                    let o = (2 * i + dy) * gw + 2 * j + dx;
                    dst[q * c..(q + 1) * c].copy_from_slice(&x[o * c..(o + 1) * c]);
                }
            }
        }
        let p = format!("pixel_level_module.encoder.encoder.layers.{s}.downsample");
        self.ln(&mut cat, &format!("{p}.norm"), 4 * c);
        nn::linear(&cat, h2 * w2, self.w(&format!("{p}.reduction.weight")), 2 * c, 4 * c, None)
    }

    // ─────────────────────────────────────────── pixel decoder

    /// Mask features `[(h/4)·(w/4) × 256]` and the three multi-scale features (strides 32, 16, 8) `(values, h, w)`.
    pub fn pixel_decoder(&self, feats: &[Vec<f32>], h: usize, w: usize) -> (Vec<f32>, Vec<(Vec<f32>, usize, usize)>) {
        let pd = "pixel_level_module.decoder";
        let sizes: Vec<(usize, usize)> = (0..4).map(|s| (h >> (2 + s), w >> (2 + s))).collect();
        // levels: coarsest first (stage 4, 3, 2)
        let mut src = Vec::new();
        let mut pos = Vec::new();
        let mut shapes = Vec::new();
        for (l, s) in [3usize, 2, 1].into_iter().enumerate() {
            let (sh, sw) = sizes[s];
            let cin = EMBED << s;
            let mut x = nn::linear(&feats[s], sh * sw, self.w(&format!("{pd}.input_projections.{l}.0.weight")), D, cin, Some(self.w(&format!("{pd}.input_projections.{l}.0.bias"))));
            self.gn(&mut x, &format!("{pd}.input_projections.{l}.1"));
            let mut pe = sine_position(sh, sw);
            let le = &self.w(&format!("{pd}.level_embed"))[l * D..(l + 1) * D];
            for r in pe.chunks_mut(D) {
                r.iter_mut().zip(le).for_each(|(a, b)| *a += b);
            }
            src.push(x);
            pos.push(pe);
            shapes.push((sh, sw));
        }
        let mut x: Vec<f32> = src.concat();
        let pos: Vec<f32> = pos.concat();
        let nq = x.len() / D;
        // reference points: centres of the cells of each level, the same on all levels
        let mut refs = Vec::with_capacity(nq * 2);
        for &(sh, sw) in &shapes {
            for i in 0..sh {
                for j in 0..sw {
                    refs.push((j as f32 + 0.5) / sw as f32);
                    refs.push((i as f32 + 0.5) / sh as f32);
                }
            }
        }
        for l in 0..ENC_LAYERS {
            let p = |n: &str| format!("{pd}.encoder.layers.{l}.{n}");
            let qin: Vec<f32> = x.iter().zip(&pos).map(|(a, b)| a + b).collect();
            let value = self.lin(&x, nq, &p("self_attn.value_proj"), D, D);
            let off = self.lin(&qin, nq, &p("self_attn.sampling_offsets"), NHEAD * LEVELS * POINTS * 2, D);
            let mut aw = self.lin(&qin, nq, &p("self_attn.attention_weights"), NHEAD * LEVELS * POINTS, D);
            nn::softmax_rows(&mut aw, LEVELS * POINTS);
            let mut loc = vec![0f32; off.len()];
            for q in 0..nq {
                for hh in 0..NHEAD {
                    for (lv, &(sh, sw)) in shapes.iter().enumerate() {
                        for pt in 0..POINTS {
                            let i = ((q * NHEAD + hh) * LEVELS + lv) * POINTS + pt;
                            loc[2 * i] = refs[2 * q] + off[2 * i] / sw as f32;
                            loc[2 * i + 1] = refs[2 * q + 1] + off[2 * i + 1] / sh as f32;
                        }
                    }
                }
            }
            let mut start = 0;
            let lvls: Vec<Level> = shapes
                .iter()
                .map(|&(sh, sw)| {
                    let lv = Level { values: &value[start * D..(start + sh * sw) * D], h: sh, w: sw };
                    start += sh * sw;
                    lv
                })
                .collect();
            let sampled = nn::deformable_sample(&lvls, D, NHEAD, POINTS, &loc, &aw);
            let out = self.lin(&sampled, nq, &p("self_attn.output_proj"), D, D);
            x.iter_mut().zip(&out).for_each(|(a, b)| *a += b);
            self.ln(&mut x, &p("self_attn_layer_norm"), D);
            let mut hdn = self.lin(&x, nq, &p("fc1"), ENC_FFN, D);
            nn::relu(&mut hdn);
            let y = self.lin(&hdn, nq, &p("fc2"), D, ENC_FFN);
            x.iter_mut().zip(&y).for_each(|(a, b)| *a += b);
            self.ln(&mut x, &p("final_layer_norm"), D);
        }
        let mut levels = Vec::new();
        let mut start = 0;
        for &(sh, sw) in &shapes {
            levels.push((x[start * D..(start + sh * sw) * D].to_vec(), sh, sw));
            start += sh * sw;
        }
        // FPN step to stride 4
        let (h4, w4) = sizes[0];
        let mut lat = nn::linear(&feats[0], h4 * w4, self.w(&format!("{pd}.adapter_1.0.weight")), D, EMBED, None);
        self.gn(&mut lat, &format!("{pd}.adapter_1.1"));
        let (fine, fh, fw) = &levels[2];
        let up = nn::resize_bilinear(fine, *fh, *fw, D, h4, w4);
        lat.iter_mut().zip(&up).for_each(|(a, b)| *a += b);
        let mut y = nn::conv3x3(&lat, h4, w4, D, self.w(&format!("{pd}.layer_1.0.weight")), &[0f32; D], D);
        self.gn(&mut y, &format!("{pd}.layer_1.1"));
        nn::relu(&mut y);
        let mask = nn::linear(&y, h4 * w4, self.w(&format!("{pd}.mask_projection.weight")), D, D, Some(self.w(&format!("{pd}.mask_projection.bias"))));
        (mask, levels)
    }

    // ─────────────────────────────────────────── transformer decoder

    /// Multi-head attention with packed input projection (`nn.MultiheadAttention`): queries from `q`, keys from
    /// `k`, values from `v`.
    #[allow(clippy::too_many_arguments)]
    fn mha(&self, p: &str, q: &[f32], nq: usize, k: &[f32], v: &[f32], nk: usize, blocked: Option<&[bool]>) -> Vec<f32> {
        let (w, b) = (self.w(&format!("{p}.in_proj_weight")), self.w(&format!("{p}.in_proj_bias")));
        let qq = nn::linear(q, nq, &w[..D * D], D, D, Some(&b[..D]));
        let kk = nn::linear(k, nk, &w[D * D..2 * D * D], D, D, Some(&b[D..2 * D]));
        let vv = nn::linear(v, nk, &w[2 * D * D..], D, D, Some(&b[2 * D..]));
        let ctx = nn::attend_blocked(&qq, nq, &kk, &vv, nk, D, NHEAD, blocked);
        self.lin(&ctx, nq, &format!("{p}.out_proj"), D, D)
    }

    fn add_norm(&self, x: &mut [f32], y: &[f32], p: &str) {
        x.iter_mut().zip(y).for_each(|(a, b)| *a += b);
        self.ln(x, p, D);
    }

    fn ffn(&self, x: &mut [f32], n: usize, l1: &str, l2: &str, norm: &str) {
        let mut hdn = self.lin(x, n, l1, FFN, D);
        nn::relu(&mut hdn);
        let y = self.lin(&hdn, n, l2, D, FFN);
        self.add_norm(x, &y, norm);
    }

    /// Class logits `[Q × 151]` and mask logits `[Q × hw]` of the queries.
    fn heads(&self, out: &[f32], mask_features: &[f32], hw: usize) -> (Vec<f32>, Vec<f32>) {
        let de = "transformer_module.decoder";
        let mut dn = out.to_vec();
        self.ln(&mut dn, &format!("{de}.decoder_norm"), D);
        let class = self.lin(&dn, QUERIES, &format!("{de}.class_embed"), CLASSES + 1, D);
        let mut e = dn;
        for i in 0..3 {
            e = self.lin(&e, QUERIES, &format!("{de}.mask_embed.layers.{i}.0"), D, D);
            if i < 2 {
                nn::relu(&mut e);
            }
        }
        let mut masks = vec![0f32; QUERIES * hw];
        crate::linalg::sgemm(false, true, QUERIES, hw, D, &e, D, mask_features, D, &mut masks, hw);
        (class, masks)
    }

    /// Blocked keys of the next masked cross-attention: the mask logits resized to the level, sigmoid < 0.5; a query
    /// whose whole row would be blocked sees everything.
    fn blocked(masks: &[f32], h4: usize, w4: usize, lh: usize, lw: usize) -> Vec<bool> {
        let n = lh * lw;
        let mut out = vec![false; QUERIES * n];
        for q in 0..QUERIES {
            let r = nn::resize_bilinear(&masks[q * h4 * w4..(q + 1) * h4 * w4], h4, w4, 1, lh, lw);
            let row = &mut out[q * n..(q + 1) * n];
            // sigmoid(x) < 0.5  ⇔  x < 0
            row.iter_mut().zip(&r).for_each(|(o, v)| *o = *v < 0.0);
            if row.iter().all(|b| *b) {
                row.iter_mut().for_each(|b| *b = false);
            }
        }
        out
    }

    /// Transformer decoder: semantic class scores at stride 4.
    pub fn decode(&self, mask_features: &[f32], levels: &[(Vec<f32>, usize, usize)], h4: usize, w4: usize) -> Scores {
        let (class, masks) = self.decode_logits(mask_features, levels, h4, w4);
        Scores { w: w4, h: h4, classes: semantic(&class, &masks, h4 * w4) }
    }

    /// Class logits `[150 × 151]` and mask logits `[150 × h4·w4]` of the last layer.
    pub fn decode_logits(&self, mask_features: &[f32], levels: &[(Vec<f32>, usize, usize)], h4: usize, w4: usize) -> (Vec<f32>, Vec<f32>) {
        let tm = "transformer_module";
        let de = format!("{tm}.decoder");
        let hw = h4 * w4;
        // features of the levels with their level embedding, and their position embeddings
        let mut feats = Vec::new();
        let mut poss = Vec::new();
        for (i, (v, lh, lw)) in levels.iter().enumerate() {
            let le = &self.w(&format!("{tm}.level_embed.weight"))[i * D..(i + 1) * D];
            let mut f = v.clone();
            for r in f.chunks_mut(D) {
                r.iter_mut().zip(le).for_each(|(a, b)| *a += b);
            }
            feats.push(f);
            poss.push(sine_position(*lh, *lw));
        }
        let query_emb = self.w(&format!("{tm}.queries_embedder.weight"));
        let mut task = self.task.clone();
        self.ln(&mut task, &format!("{de}.decoder_norm"), D);
        // query transformer: memory = sine positions of the mask features, its "position" = projected mask features
        let memory = sine_position(h4, w4);
        let proj = self.lin(mask_features, hw, &format!("{de}.query_input_projection"), D, D);
        let mem_k: Vec<f32> = memory.iter().zip(&proj).map(|(a, b)| a + b).collect();
        let nobj = QUERIES - 1;
        let qpos = &query_emb[..nobj * D];
        let mut obj: Vec<f32> = (0..nobj).flat_map(|_| task.iter().copied()).collect();
        let qt = format!("{de}.query_transformer.decoder");
        for l in 0..QUERY_LAYERS {
            let p = |n: &str| format!("{qt}.layers.{l}.{n}");
            let qk: Vec<f32> = obj.iter().zip(qpos).map(|(a, b)| a + b).collect();
            let sa = self.mha(&p("self_attn"), &qk, nobj, &qk, &obj, nobj, None);
            self.add_norm(&mut obj, &sa, &p("norm1"));
            let qk: Vec<f32> = obj.iter().zip(qpos).map(|(a, b)| a + b).collect();
            let ca = self.mha(&p("multihead_attn"), &qk, nobj, &mem_k, &memory, hw, None);
            self.add_norm(&mut obj, &ca, &p("norm2"));
            self.ffn(&mut obj, nobj, &p("linear1"), &p("linear2"), &p("norm3"));
        }
        self.ln(&mut obj, &format!("{qt}.norm"), D);
        let mut out = obj;
        out.extend_from_slice(&task);
        let (mut class, mut masks) = self.heads(&out, mask_features, hw);
        let mut blocked = {
            let (_, lh, lw) = &levels[0];
            Self::blocked(&masks, h4, w4, *lh, *lw)
        };
        for l in 0..DEC_LAYERS {
            let lv = l % LEVELS;
            let p = |n: &str| format!("{de}.layers.{l}.{n}");
            let nk = feats[lv].len() / D;
            let qk: Vec<f32> = out.iter().zip(query_emb).map(|(a, b)| a + b).collect();
            let kin: Vec<f32> = feats[lv].iter().zip(&poss[lv]).map(|(a, b)| a + b).collect();
            let ca = self.mha(&p("cross_attn.multihead_attn"), &qk, QUERIES, &kin, &feats[lv], nk, Some(&blocked));
            self.add_norm(&mut out, &ca, &p("cross_attn.norm"));
            // self-attention (DETR style: position added to queries and keys, not to values)
            let qk: Vec<f32> = out.iter().zip(query_emb).map(|(a, b)| a + b).collect();
            let q = self.lin(&qk, QUERIES, &p("self_attn.self_attn.q_proj"), D, D);
            let k = self.lin(&qk, QUERIES, &p("self_attn.self_attn.k_proj"), D, D);
            let v = self.lin(&out, QUERIES, &p("self_attn.self_attn.v_proj"), D, D);
            let ctx = nn::attend_blocked(&q, QUERIES, &k, &v, QUERIES, D, NHEAD, None);
            let sa = self.lin(&ctx, QUERIES, &p("self_attn.self_attn.out_proj"), D, D);
            self.add_norm(&mut out, &sa, &p("self_attn.norm"));
            self.ffn(&mut out, QUERIES, &p("ffn.linear1"), &p("ffn.linear2"), &p("ffn.norm"));
            (class, masks) = self.heads(&out, mask_features, hw);
            if l + 1 < DEC_LAYERS {
                let (_, lh, lw) = &levels[(l + 1) % LEVELS];
                blocked = Self::blocked(&masks, h4, w4, *lh, *lw);
            }
        }
        (class, masks)
    }
}

/// Semantic scores `[CLASSES × hw]` from class logits `[Q × 151]` and mask logits `[Q × hw]`:
/// `Σ_q softmax(class_q)[c] · sigmoid(mask_q)`.
pub fn semantic(class: &[f32], masks: &[f32], hw: usize) -> Vec<f32> {
    let q = class.len() / (CLASSES + 1);
    let mut probs = class.to_vec();
    nn::softmax_rows(&mut probs, CLASSES + 1);
    let mut cls = vec![0f32; q * CLASSES];
    for i in 0..q {
        cls[i * CLASSES..(i + 1) * CLASSES].copy_from_slice(&probs[i * (CLASSES + 1)..i * (CLASSES + 1) + CLASSES]);
    }
    let mut sig = masks.to_vec();
    nn::sigmoid(&mut sig);
    let mut out = vec![0f32; CLASSES * hw];
    crate::linalg::sgemm(true, false, CLASSES, hw, q, &cls, CLASSES, &sig, hw, &mut out, hw);
    out
}

/// 4×4 patches of a `[3 × h × w]` input, one row per patch in the weight's order (channel, y, x).
pub(crate) fn patches(input: &[f32], h: usize, w: usize) -> Vec<f32> {
    let (gh, gw) = (h / 4, w / 4);
    let mut out = vec![0f32; gh * gw * 48];
    for i in 0..gh {
        for j in 0..gw {
            let row = &mut out[(i * gw + j) * 48..][..48];
            for c in 0..3 {
                for dy in 0..4 {
                    for dx in 0..4 {
                        row[c * 16 + dy * 4 + dx] = input[c * h * w + (4 * i + dy) * w + 4 * j + dx];
                    }
                }
            }
        }
    }
    out
}

/// Relative position bias of a window `[heads × 49 × 49]` from the table `[(2·7−1)² × heads]`.
fn relative_bias(table: &[f32], heads: usize) -> Vec<f32> {
    let n = WINDOW * WINDOW;
    let span = 2 * WINDOW - 1;
    let mut out = vec![0f32; heads * n * n];
    for a in 0..n {
        for b in 0..n {
            let (ya, xa) = (a / WINDOW, a % WINDOW);
            let (yb, xb) = (b / WINDOW, b % WINDOW);
            let idx = (ya + WINDOW - 1 - yb) * span + (xa + WINDOW - 1 - xb);
            for h in 0..heads {
                out[(h * n + a) * n + b] = table[idx * heads + h];
            }
        }
    }
    out
}

/// For a (padded) grid of `gh × gw` and a cyclic shift: the tokens of every window (row-major windows, row-major
/// inside) as indices into the unshifted grid, and the region of every token for the attention mask of shifted
/// windows (the three bands per axis of the reference).
pub(crate) fn window_tokens(gh: usize, gw: usize, shift: usize) -> (Vec<u32>, Vec<u8>) {
    let (nh, nw) = (gh / WINDOW, gw / WINDOW);
    let band = |v: usize, n: usize| -> u8 {
        if shift == 0 || v < n - WINDOW {
            0
        } else if v < n - shift {
            1
        } else {
            2
        }
    };
    let mut tokens = Vec::with_capacity(gh * gw);
    let mut regions = Vec::with_capacity(gh * gw);
    for wy in 0..nh {
        for wx in 0..nw {
            for i in 0..WINDOW {
                for j in 0..WINDOW {
                    // position in the shifted grid → position in the original grid
                    let (sy, sx) = (wy * WINDOW + i, wx * WINDOW + j);
                    let (oy, ox) = ((sy + shift) % gh, (sx + shift) % gw);
                    tokens.push((oy * gw + ox) as u32);
                    regions.push(band(sy, gh) * 3 + band(sx, gw));
                }
            }
        }
    }
    (tokens, regions)
}

/// Sine position embedding (DETR, normalised, 128 + 128 features: rows, then columns) of an `h × w` map, `[h·w × 256]`.
pub(crate) fn sine_position(h: usize, w: usize) -> Vec<f32> {
    let half = D / 2;
    let scale = 2.0 * std::f32::consts::PI;
    let dim_t: Vec<f32> = (0..half).map(|k| 10000f32.powf(2.0 * (k / 2) as f32 / half as f32)).collect();
    let enc = |v: f32, out: &mut [f32]| {
        for k in 0..half {
            let a = v / dim_t[k];
            out[k] = if k % 2 == 0 { a.sin() } else { a.cos() };
        }
    };
    let mut out = vec![0f32; h * w * D];
    for y in 0..h {
        let ye = (y + 1) as f32 / (h as f32 + 1e-6) * scale;
        for x in 0..w {
            let xe = (x + 1) as f32 / (w as f32 + 1e-6) * scale;
            let row = &mut out[(y * w + x) * D..][..D];
            enc(ye, &mut row[..half]);
            enc(xe, &mut row[half..]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_tokens_cover_the_grid_once() {
        for shift in [0, 3] {
            let (t, r) = window_tokens(14, 21, shift);
            let mut seen = vec![false; 14 * 21];
            for &i in &t {
                assert!(!seen[i as usize]);
                seen[i as usize] = true;
            }
            assert!(seen.iter().all(|s| *s));
            assert_eq!(r.iter().any(|&v| v != 0), shift > 0);
        }
    }

    #[test]
    fn sine_position_matches_known_values() {
        let p = sine_position(2, 3);
        // first row, first column: y = 1/2·2π, k = 0 → sin(π)
        assert!(p[0].abs() < 1e-5);
        // channel 1: cos(π / 10000^0) = −1
        assert!((p[1] + 1.0).abs() < 1e-5);
    }

    /// Against the reference implementation: GRAINEO_TEST_ONEFORMER=<safetensors> GRAINEO_TEST_ONEFORMER_REF=<folder
    /// with input.png, enc*.f32, pd*.f32, cls.f32, mask.f32 of the reference>; skipped otherwise.
    #[test]
    fn matches_the_reference() {
        let (Some(file), Some(dir)) = (std::env::var_os("GRAINEO_TEST_ONEFORMER"), std::env::var_os("GRAINEO_TEST_ONEFORMER_REF")) else { return };
        let dir = std::path::PathBuf::from(dir);
        let read = |n: &str| -> Vec<f32> { std::fs::read(dir.join(n)).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect() };
        let mut file = std::path::PathBuf::from(file);
        if file.extension().is_some_and(|e| e == "bin") {
            // the checkpoint as downloaded: convert like the installation does
            let out = std::env::temp_dir().join(format!("oneformer-test-{}.safetensors", std::process::id()));
            crate::pth::to_safetensors(&file, &out, &is_needed).unwrap();
            file = out;
        }
        let t0 = sysdirs::clock::Instant::now();
        let m = OneFormer::load(&file).unwrap();
        eprintln!("load {:?}", t0.elapsed());
        let img = image::open(dir.join("input.png")).unwrap().to_rgb8();
        let (w, h) = (img.width() as usize, img.height() as usize);
        let t = sysdirs::clock::Instant::now();
        let feats = m.backbone(&OneFormer::prepare(&img), h, w);
        eprintln!("backbone {:?}", t.elapsed());
        // the reference is channels first: compare after transposing
        let cmp = |name: &str, mine: &[f32], c: usize| {
            let r = read(name);
            let n = r.len() / c;
            let mut worst = 0f32;
            let mut scale = 0f32;
            for ch in 0..c {
                for p in 0..n {
                    worst = worst.max((mine[p * c + ch] - r[ch * n + p]).abs());
                    scale = scale.max(r[ch * n + p].abs());
                }
            }
            eprintln!("{name}: max diff {worst:.2e} (scale {scale:.2})");
            assert!(worst < 2e-3 * scale.max(1.0), "{name}");
        };
        for (s, f) in feats.iter().enumerate() {
            cmp(&format!("enc{s}.f32"), f, EMBED << s);
        }
        let t = sysdirs::clock::Instant::now();
        let (mask, levels) = m.pixel_decoder(&feats, h, w);
        eprintln!("pixel decoder {:?}", t.elapsed());
        cmp("pd0.f32", &mask, D);
        for (i, (v, _, _)) in levels.iter().enumerate() {
            cmp(&format!("pd{}.f32", i + 1), v, D);
        }
        let t = sysdirs::clock::Instant::now();
        let (class, masks) = m.decode_logits(&mask, &levels, h / 4, w / 4);
        eprintln!("decoder {:?}", t.elapsed());
        let (rc, rm) = (read("cls.f32"), read("mask.f32"));
        let dc = class.iter().zip(&rc).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        let dm = masks.iter().zip(&rm).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        eprintln!("class logits max diff {dc:.2e}, mask logits max diff {dm:.2e}");
        // the semantic argmax must agree almost everywhere
        let hw = h / 4 * (w / 4);
        let (a, b) = (semantic(&class, &masks, hw), semantic(&rc, &rm, hw));
        let arg = |s: &[f32], p: usize| (0..CLASSES).max_by(|&x, &y| s[x * hw + p].total_cmp(&s[y * hw + p])).unwrap();
        let differ = (0..hw).filter(|&p| arg(&a, p) != arg(&b, p)).count();
        eprintln!("argmax differs on {differ} of {hw} pixels");
        assert!(differ * 1000 < hw, "{differ}");
        let dp = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
        eprintln!("semantic scores max diff {dp:.2e}");
        assert!(dp < 0.02);
        eprintln!("total {:?}", t0.elapsed());
    }
}
