//! The depth network (Depth Anything V2: a DINOv2 encoder and a DPT head, [`crate::depth`]) on the graphics card, built
//! on the network block `nn_gpu`. The processor reference stays what [`crate::runtime`] (tract) runs from the same
//! ONNX file; this engine reads the weights of that file and records the computation of the export once for the
//! plane size of the photo in use.
//!
//! - **Weights from the ONNX file** by the names the export gives them (`pretrained.blocks.<i>…`, `depth_head…`; the
//!   linear layers' matrices by the node that uses them). The layer scales are folded into the output projections of
//!   the blocks. The position embedding (a bicubic resize of the trained 37 × 37 grid to the photo's patch grid, as the
//!   ONNX `Resize`) is made once per size on the processor.
//! - **Encoder**: patch embedding as a matrix product over the 14 × 14 patches, twelve blocks (layer norm, attention
//!   of 1 + patches tokens with heads of 64, GELU MLP), the output of blocks 2, 5, 8 and 11 through the final norm.
//! - **Head**: per level a 1 × 1 projection, the resampling layer (transposed 4 × 4, transposed 2 × 2, none, or 3 × 3
//!   with stride 2), the 3 × 3 convolution to 64 channels, then the four fusion blocks (two residual units, bilinear
//!   resize with corners on corners, 1 × 1) and the output convolutions. Maps are pixel-major (`[pixels × channels]`),
//!   so the planes are `patches × factor` wide with no divisor in common with a tile ([`nn_gpu::ConvMap`]).
//! - **Memory**: booked for the life of the recording (`pools::gpu_ledger`, class work); one recording is kept, for the
//!   size last used (≈ 0.3 GB), and given back on memory pressure or after ten idle minutes ([`relieve`], [`trim_idle`]).
//! - **Failures:** any GPU error during a run (validation, out of memory, lost device, discarded work), a replaced
//!   device, values that are not finite: the processor computes this photo and every later one ([`estimate`] answers
//!   `None`). Results differ from the processor only by rounding (order of sums, the error function), see
//!   `tests/depth_gpu_equivalence.rs`.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use nn_gpu::{Act, Attention, ConvMap, Graph, Out, View};
use pools::GpuError;
use tract_onnx::prelude::*;

use crate::depth::PATCH;

/// Blocks whose output feeds the head.
const TAPS: [usize; 4] = [2, 5, 8, 11];
const BLOCKS: usize = 12;
/// Features of the fusion blocks.
const FEATURES: usize = 64;
/// Trained side of the position grid.
const TRAINED_GRID: usize = 37;

/// Unused this long, the recording leaves the card.
const IDLE: Duration = Duration::from_secs(10 * 60);

// ───────────────────────────────────────────────────────────── the ONNX file

/// The float tensors of the ONNX file by name, and which tensor each node reads.
struct Weights {
    tensors: HashMap<String, (Vec<usize>, Vec<f32>)>,
    /// node output name → names of its inputs
    inputs: HashMap<String, Vec<String>>,
}

impl Weights {
    fn read(path: &Path) -> Result<Weights, String> {
        let onnx = tract_onnx::onnx();
        let proto = onnx.proto_model_for_path(path).map_err(|e| format!("{e:#}"))?;
        let graph = proto.graph.ok_or("onnx: no graph")?;
        let mut tensors = HashMap::new();
        for t in &graph.initializer {
            // f32 only (the shape constants are integers)
            if t.data_type != 1 {
                continue;
            }
            // the values are in the file itself (a model with external data is not one this engine takes)
            let values: Vec<f32> = if !t.raw_data.is_empty() { t.raw_data.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect() } else { t.float_data.clone() };
            let shape: Vec<usize> = t.dims.iter().map(|d| *d as usize).collect();
            if shape.iter().product::<usize>() != values.len() {
                return Err(format!("depth: tensor {} without its values in the file", t.name));
            }
            tensors.insert(t.name.clone(), (shape, values));
        }
        let mut inputs = HashMap::new();
        for n in &graph.node {
            for o in &n.output {
                inputs.insert(o.clone(), n.input.clone());
            }
        }
        Ok(Weights { tensors, inputs })
    }

    fn get(&self, name: &str) -> Result<&(Vec<usize>, Vec<f32>), String> {
        self.tensors.get(name).ok_or_else(|| format!("depth: tensor {name} not in the model"))
    }

    fn vec(&self, name: &str) -> Result<&[f32], String> {
        Ok(&self.get(name)?.1)
    }

    /// The matrix `[in × out]` the linear layer's MatMul node reads (the node by its output name).
    fn matmul(&self, node_output: &str) -> Result<&(Vec<usize>, Vec<f32>), String> {
        let ins = self.inputs.get(node_output).ok_or_else(|| format!("depth: node {node_output} not in the model"))?;
        self.get(ins.get(1).ok_or("depth: MatMul without a matrix")?)
    }

    /// The linear layer `<prefix>/MatMul` as `[out × in]` (the card's layout), its rows scaled by `scale`, plus the bias
    /// `bias_name` scaled the same way.
    fn linear(&self, node_output: &str, bias_name: &str, scale: Option<&[f32]>) -> Result<(Vec<f32>, Vec<f32>), String> {
        let (shape, m) = self.matmul(node_output)?;
        let (k, n) = (shape[0], shape[1]);
        let bias = self.vec(bias_name)?;
        if bias.len() != n || scale.is_some_and(|s| s.len() != n) {
            return Err(format!("depth: layer {node_output}: bias or scale of the wrong size"));
        }
        let mut w = vec![0f32; n * k];
        for i in 0..k {
            for o in 0..n {
                w[o * k + i] = m[i * n + o] * scale.map_or(1.0, |s| s[o]);
            }
        }
        let b = bias.iter().enumerate().map(|(o, b)| b * scale.map_or(1.0, |s| s[o])).collect();
        Ok((w, b))
    }
}

// ───────────────────────────────────────────────────────────── position embedding

/// Cubic convolution weights of ONNX `Resize` (coefficient −0.75) for the four taps around `x`.
fn cubic(t: f64) -> [f64; 4] {
    const A: f64 = -0.75;
    [((A * (t + 1.0) - 5.0 * A) * (t + 1.0) + 8.0 * A) * (t + 1.0) - 4.0 * A, ((A + 2.0) * t - (A + 3.0)) * t * t + 1.0, ((A + 2.0) * (1.0 - t) - (A + 3.0)) * (1.0 - t) * (1.0 - t) + 1.0, ((A * (2.0 - t) - 5.0 * A) * (2.0 - t) + 8.0 * A) * (2.0 - t) - 4.0 * A]
}

/// Taps (index, weight) of output position `o` of `n_out` over `n_in` input positions: ONNX `Resize`, cubic, half-pixel
/// centres, indices clamped to the edge.
fn cubic_taps(o: usize, n_in: usize, n_out: usize) -> [(usize, f64); 4] {
    let x = (o as f64 + 0.5) * n_in as f64 / n_out as f64 - 0.5;
    let f = x.floor();
    let w = cubic(x - f);
    let at = |d: i64| ((f as i64 + d).clamp(0, n_in as i64 - 1)) as usize;
    [(at(-1), w[0]), (at(0), w[1]), (at(1), w[2]), (at(2), w[3])]
}

/// The position embedding for `1 + ph · pw` tokens: row 0 the class token's, the rest the trained grid `[D × g × g]`
/// resized to `ph × pw`, token-major. The class token itself is added to row 0 as well (the model adds it to the
/// position before the first block).
fn position_embedding(grid: &[f32], d: usize, g: usize, cls_pos: &[f32], cls: &[f32], ph: usize, pw: usize) -> Vec<f32> {
    let n = 1 + ph * pw;
    let mut out = vec![0f32; n * d];
    for c in 0..d {
        out[c] = cls_pos[c] + cls[c];
    }
    let ty: Vec<_> = (0..ph).map(|y| cubic_taps(y, g, ph)).collect();
    let tx: Vec<_> = (0..pw).map(|x| cubic_taps(x, g, pw)).collect();
    for y in 0..ph {
        for x in 0..pw {
            for c in 0..d {
                let mut s = 0f64;
                for (iy, wy) in ty[y] {
                    for (ix, wx) in tx[x] {
                        s += grid[(c * g + iy) * g + ix] as f64 * wy * wx;
                    }
                }
                out[(1 + y * pw + x) * d + c] = s as f32;
            }
        }
    }
    out
}

// ───────────────────────────────────────────────────────────── buffers

/// Work buffers handed out and taken back in recording order: a buffer is reused once no later pass reads it.
struct Pool {
    free: Vec<(usize, wgpu::Buffer)>,
}

/// A work buffer in use.
struct Slot(usize, wgpu::Buffer);

impl Pool {
    fn take(&mut self, g: &mut Graph, values: usize) -> Slot {
        // the smallest free buffer that holds `values`
        let best = self.free.iter().enumerate().filter(|(_, (s, _))| *s >= values).min_by_key(|(_, (s, _))| *s).map(|(i, _)| i);
        match best {
            Some(i) => {
                let (s, b) = self.free.swap_remove(i);
                Slot(s, b)
            }
            None => Slot(values, g.buffer(values)),
        }
    }

    fn give(&mut self, s: Slot) {
        self.free.push((s.0, s.1));
    }
}

// ───────────────────────────────────────────────────────────── the recording

/// What the network needs of the file besides the weights.
struct Config {
    d: usize,
    heads: usize,
    eps: f32,
    /// output channels of the four projections
    out_channels: [usize; 4],
}

fn config(w: &Weights) -> Result<Config, String> {
    let (shape, _) = w.get("pretrained.patch_embed.proj.weight")?;
    if shape.len() != 4 || shape[1] != 3 || shape[2] != PATCH as usize || shape[3] != PATCH as usize || shape[0] % 64 != 0 {
        return Err(format!("depth: patch embedding {shape:?} is not one this engine takes"));
    }
    let d = shape[0];
    let mut out_channels = [0usize; 4];
    for (i, c) in out_channels.iter_mut().enumerate() {
        *c = w.get(&format!("depth_head.projects.{i}.weight"))?.0[0];
    }
    let eps = *w.vec("/blocks.0/norm1/Constant_1_output_0")?.first().ok_or("depth: no epsilon")?;
    if w.get("pretrained.blocks.12.norm1.weight").is_ok() || w.get(&format!("pretrained.blocks.{}.norm1.weight", BLOCKS - 1)).is_err() {
        return Err("depth: not a model of twelve blocks".into());
    }
    Ok(Config { d, heads: d / 64, eps, out_channels })
}

/// Bytes on the card of the weights (for the booking before the recording): every float tensor of the file, a little
/// more for the convolutions' padding to blocks of 8 output channels.
fn weight_bytes(w: &Weights) -> u64 {
    let values: usize = w.tensors.values().map(|t| t.1.len()).sum();
    (4 * values as u64) / 100 * 104 + (2 << 20)
}

/// Values of every work buffer without reuse, an upper bound for the booking.
fn work_values(c: &Config, ph: usize, pw: usize) -> usize {
    let n = 1 + ph * pw;
    let d = c.d;
    let (l0, l1, l2) = (16 * ph * pw, 4 * ph * pw, ph * pw);
    let l3 = ph.div_ceil(2) * pw.div_ceil(2);
    let (l4, hw) = (4 * l0, 14 * ph * 14 * pw);
    // encoder: input patches, patch tokens, position, x, xn, qkv, ctx, hidden
    let vit = ph * pw * 3 * 196 + ph * pw * d + 2 * n * d + n * d * (1 + 3 + 1 + 4) + ph * pw * d;
    // head: lateral maps (64 channels each), projections and resampled maps, fusion temporaries, output stages
    let lat = FEATURES * (l0 + l1 + l2 + l3);
    let proj = c.out_channels[0] * l0 + c.out_channels[1] * l1 + c.out_channels[2] * l2 + c.out_channels[3] * l3 + 2 * FEATURES * l0;
    let fuse = 6 * FEATURES * l0 + 4 * FEATURES * l1 + 4 * FEATURES * l2;
    let out = 2 * FEATURES * l4 + 3 * FEATURES / 2 * hw + hw;
    vit + lat + proj + fuse + out
}

/// Everything the network is made of on the card, ready for photos of one patch grid.
pub struct DepthGpu {
    model: nn_gpu::Model,
    /// the 14 × 14 patches of the photo `[patches × 588]`
    input: wgpu::Buffer,
    /// disparity `[14 · ph × 14 · pw]`
    output: wgpu::Buffer,
    /// patch grid
    pub ph: usize,
    pub pw: usize,
    /// bytes on the card (weights and work buffers), booked in the device's memory book
    pub bytes: u64,
}

impl DepthGpu {
    /// Records the network of the model file for a photo of `ph × pw` patches. `Err(Unavailable)` without a usable card
    /// (setting, switch, no device), `Err(TooLarge)` when the book has no room, `Err(Failed)` when the file is not a
    /// network this engine takes or the recording failed.
    pub fn new(file: &Path, ph: usize, pw: usize) -> Result<DepthGpu, GpuError> {
        if !pools::gpu_allowed() || !pools::exec::stage(pools::Stage::Depth) {
            return Err(GpuError::Unavailable);
        }
        let fail = |e: String| GpuError::Failed(e);
        let w = Weights::read(file).map_err(fail)?;
        let c = config(&w).map_err(fail)?;
        if (14 * ph) * (14 * pw) > 4_000_000 {
            // beyond what one dispatch of the output convolution covers: the processor
            return Err(GpuError::TooLarge);
        }
        let need = weight_bytes(&w) + 4 * work_values(&c, ph, pw) as u64;
        // the largest buffer: the full-size maps of the output stage
        let largest = 4 * (FEATURES / 2 * 14 * ph * 14 * pw) as u64;
        let booking = nn_gpu::book(need, largest, pools::gpu_ledger::Class::Work)?;
        let mut g = Graph::new("depth")?;
        let (input, output) = record(&mut g, &w, &c, ph, pw).map_err(fail)?;
        if g.bytes() > need {
            return Err(GpuError::Failed(format!("depth: the recording needs {} bytes, booked {need}", g.bytes())));
        }
        let model = g.finish(booking)?;
        Ok(DepthGpu { bytes: model.bytes, model, input, output, ph, pw })
    }

    /// Disparity `[14 · ph × 14 · pw]` of a normalised input (`3 × H × W`, planar, as [`crate::depth`] prepares it).
    pub fn run(&self, data: &[f32]) -> Result<Vec<f32>, GpuError> {
        let (h, w) = (self.ph * PATCH as usize, self.pw * PATCH as usize);
        if data.len() != 3 * h * w {
            return Err(GpuError::Failed("depth: input size".into()));
        }
        let p = PATCH as usize;
        let k = 3 * p * p;
        let mut patches = vec![0f32; self.ph * self.pw * k];
        for py in 0..self.ph {
            for px in 0..self.pw {
                let row = &mut patches[(py * self.pw + px) * k..][..k];
                for c in 0..3 {
                    for ky in 0..p {
                        let src = c * h * w + (py * p + ky) * w + px * p;
                        row[(c * p + ky) * p..][..p].copy_from_slice(&data[src..src + p]);
                    }
                }
            }
        }
        let mut out = self.model.run(&[(&self.input, 0, &patches)], &[(&self.output, 0, h * w)])?;
        Ok(out.remove(0))
    }

    /// Measurement: card time of every pass of the last run.
    #[doc(hidden)]
    pub fn profile(&self) -> Result<Vec<(String, f64)>, GpuError> {
        self.model.profile()
    }
}

/// A linear layer on the card.
struct Linear {
    w: wgpu::Buffer,
    b: wgpu::Buffer,
}

fn upload_linear(g: &mut Graph, l: (Vec<f32>, Vec<f32>)) -> Linear {
    Linear { w: g.upload(&l.0), b: g.upload(&l.1) }
}

/// Records the whole network; returns the input and output buffers.
fn record(g: &mut Graph, w: &Weights, c: &Config, ph: usize, pw: usize) -> Result<(wgpu::Buffer, wgpu::Buffer), String> {
    let (d, heads) = (c.d, c.heads);
    let hw = ph * pw;
    let n = 1 + hw;
    let p = PATCH as usize;
    let mut pool = Pool { free: Vec::new() };

    // position embedding, class token and patch embedding
    let grid = w.tensors.iter().find(|(_, (s, _))| s.len() == 4 && s[0] == 1 && s[1] == d && s[2] == TRAINED_GRID && s[3] == TRAINED_GRID).ok_or("depth: no position grid in the model")?;
    let cls_pos = w.tensors.iter().find(|(k, (s, _))| s.as_slice() == [1, 1, d] && *k != "pretrained.cls_token").ok_or("depth: no class position in the model")?;
    let pos = position_embedding(&grid.1 .1, d, TRAINED_GRID, &cls_pos.1 .1, w.vec("pretrained.cls_token")?, ph, pw);
    let pos = g.upload(&pos);
    let patch_w = g.upload(w.vec("pretrained.patch_embed.proj.weight")?);
    let patch_b = g.upload(w.vec("pretrained.patch_embed.proj.bias")?);
    let input = g.buffer(hw * 3 * p * p);
    let tokens = g.buffer(hw * d);
    let x = g.buffer(n * d);
    g.gemm(&input, hw, 3 * p * p, 0, &patch_w, 0, d, 3 * p * p, Some((&patch_b, 0)), &tokens, d, Out::Store(Act::None));
    g.copy((&pos).into(), (&x).into(), n * d);
    g.add((&tokens).into(), View::at(&x, d), hw * d);

    let (xn, qkv, ctx, hid) = (g.buffer(n * d), g.buffer(n * 3 * d), g.buffer(n * d), g.buffer(n * 4 * d));
    let norm_w = g.upload(w.vec("pretrained.norm.weight")?);
    let norm_b = g.upload(w.vec("pretrained.norm.bias")?);
    let mut laterals: Vec<(wgpu::Buffer, usize, usize)> = Vec::new();
    for i in 0..BLOCKS {
        let p = |s: &str| format!("pretrained.blocks.{i}.{s}");
        let m = |s: &str| format!("/blocks.{i}/{s}/MatMul_output_0");
        let (n1w, n1b) = (g.upload(w.vec(&p("norm1.weight"))?), g.upload(w.vec(&p("norm1.bias"))?));
        let (n2w, n2b) = (g.upload(w.vec(&p("norm2.weight"))?), g.upload(w.vec(&p("norm2.bias"))?));
        let qkv_l = upload_linear(g, w.linear(&m("attn/qkv"), &p("attn.qkv.bias"), None)?);
        // the layer scales go into the projections that feed the residual stream
        let proj = upload_linear(g, w.linear(&m("attn/proj"), &p("attn.proj.bias"), Some(w.vec(&p("ls1.gamma"))?))?);
        let fc1 = upload_linear(g, w.linear(&m("mlp/fc1"), &p("mlp.fc1.bias"), None)?);
        let fc2 = upload_linear(g, w.linear(&m("mlp/fc2"), &p("mlp.fc2.bias"), Some(w.vec(&p("ls2.gamma"))?))?);
        g.layer_norm(&x, n, d, &n1w, &n1b, c.eps, &xn);
        g.gemm(&xn, n, d, 0, &qkv_l.w, 0, 3 * d, d, Some((&qkv_l.b, 0)), &qkv, 3 * d, Out::Store(Act::None));
        g.attention(&Attention { q: (View::at(&qkv, 0), 3 * d), k: (View::at(&qkv, d), 3 * d), v: (View::at(&qkv, 2 * d), 3 * d), out: &ctx, o_ld: d, windows: 1, n, nk: n, heads, hd: 64, tables: None, bias: None, scale: None });
        g.gemm(&ctx, n, d, 0, &proj.w, 0, d, d, Some((&proj.b, 0)), &x, d, Out::Add);
        g.layer_norm(&x, n, d, &n2w, &n2b, c.eps, &xn);
        g.gemm(&xn, n, d, 0, &fc1.w, 0, 4 * d, d, Some((&fc1.b, 0)), &hid, 4 * d, Out::Store(Act::Gelu));
        g.gemm(&hid, n, 4 * d, 0, &fc2.w, 0, d, 4 * d, Some((&fc2.b, 0)), &x, d, Out::Add);
        g.submit();
        if let Some(level) = TAPS.iter().position(|t| *t == i) {
            // the final norm of the class and patch tokens; the patch tokens feed the head's level
            g.layer_norm(&x, n, d, &norm_w, &norm_b, c.eps, &xn);
            g.copy(View::at(&xn, d), (&tokens).into(), hw * d);
            laterals.push(lateral(g, &mut pool, w, c, level, &tokens, ph, pw)?);
            g.submit();
        }
    }

    // fusion blocks, deepest level first
    let lat = |i: usize| &laterals[i];
    let (b4, h4, w4) = fusion(g, &mut pool, w, 4, (&lat(3).0, lat(3).1, lat(3).2), None, (lat(2).1, lat(2).2))?;
    let (b3, h3, w3) = fusion(g, &mut pool, w, 3, (&b4, h4, w4), Some(lat(2)), (lat(1).1, lat(1).2))?;
    g.submit();
    let (b2, h2, w2) = fusion(g, &mut pool, w, 2, (&b3, h3, w3), Some(lat(1)), (lat(0).1, lat(0).2))?;
    let (b1, h1, w1) = fusion(g, &mut pool, w, 1, (&b2, h2, w2), Some(lat(0)), (2 * lat(0).1, 2 * lat(0).2))?;
    g.submit();

    // output stage: 3 × 3 to half the features, bilinear to the photo's size, 3 × 3 + ReLU, 1 × 1 + ReLU
    let half = FEATURES / 2;
    let o1 = pool.take(g, half * h1 * w1);
    conv(g, &b1, &o1.1, (h1, w1), FEATURES, half, 3, 1, w, "depth_head.scratch.output_conv1", false, false)?;
    let (hh, ww) = (ph * p, pw * p);
    let big = pool.take(g, half * hh * ww);
    g.resize_map(&o1.1, half, h1, w1, &big.1, hh, ww, true);
    pool.give(o1);
    let o2 = pool.take(g, half * hh * ww);
    g.submit();
    conv(g, &big.1, &o2.1, (hh, ww), half, half, 3, 1, w, "depth_head.scratch.output_conv2.0", false, true)?;
    pool.give(big);
    let out = g.buffer(hh * ww);
    conv(g, &o2.1, &out, (hh, ww), half, 1, 1, 1, w, "depth_head.scratch.output_conv2.2", false, true)?;
    Ok((input, out))
}

/// A convolution of the head by the name of its tensors (`<prefix>.weight`, `<prefix>.bias` when there is one).
#[allow(clippy::too_many_arguments)]
fn conv(g: &mut Graph, x: &wgpu::Buffer, out: &wgpu::Buffer, plane: (usize, usize), cin: usize, cout: usize, k: usize, stride: usize, w: &Weights, prefix: &str, relu_in: bool, relu_out: bool) -> Result<(), String> {
    conv_res(g, x, out, None, plane, cin, cout, k, stride, w, prefix, relu_in, relu_out)
}

#[allow(clippy::too_many_arguments)]
fn conv_res(g: &mut Graph, x: &wgpu::Buffer, out: &wgpu::Buffer, residual: Option<&wgpu::Buffer>, plane: (usize, usize), cin: usize, cout: usize, k: usize, stride: usize, w: &Weights, prefix: &str, relu_in: bool, relu_out: bool) -> Result<(), String> {
    let (shape, weights) = w.get(&format!("{prefix}.weight"))?;
    if shape.as_slice() != [cout, cin, k, k] {
        return Err(format!("depth: {prefix}: weights {shape:?}, expected [{cout}, {cin}, {k}, {k}]"));
    }
    let bias = w.tensors.get(&format!("{prefix}.bias")).map(|b| b.1.as_slice());
    g.conv_map(&ConvMap { input: x, output: out, residual, ih: plane.0, iw: plane.1, cin, cout, k, stride, up: false, weights, bias, relu_in, relu_out });
    Ok(())
}

/// The map of one level of the head (projection, resampling layer, 3 × 3 to 64 channels): buffer, height, width.
#[allow(clippy::too_many_arguments)]
fn lateral(g: &mut Graph, pool: &mut Pool, w: &Weights, c: &Config, level: usize, tokens: &wgpu::Buffer, ph: usize, pw: usize) -> Result<(wgpu::Buffer, usize, usize), String> {
    let oc = c.out_channels[level];
    let proj = pool.take(g, ph * pw * oc);
    conv(g, tokens, &proj.1, (ph, pw), c.d, oc, 1, 1, w, &format!("depth_head.projects.{level}"), false, false)?;
    // the resampling layer
    let (map, (h, wd)) = match level {
        0 | 1 => {
            let f = if level == 0 { 4 } else { 2 };
            let (shape, weights) = w.get(&format!("depth_head.resize_layers.{level}.weight"))?;
            if shape.as_slice() != [oc, oc, f, f] {
                return Err(format!("depth: resize layer {level}: weights {shape:?}"));
            }
            let up = pool.take(g, f * ph * f * pw * oc);
            g.conv_map(&ConvMap { input: &proj.1, output: &up.1, residual: None, ih: ph, iw: pw, cin: oc, cout: oc, k: f, stride: f, up: true, weights, bias: w.tensors.get(&format!("depth_head.resize_layers.{level}.bias")).map(|b| b.1.as_slice()), relu_in: false, relu_out: false });
            pool.give(proj);
            (up, (f * ph, f * pw))
        }
        2 => (proj, (ph, pw)),
        _ => {
            let (oh, ow) = nn_gpu::conv_map_plane(ph, pw, 3, 2, false);
            let down = pool.take(g, oh * ow * oc);
            conv(g, &proj.1, &down.1, (ph, pw), oc, oc, 3, 2, w, "depth_head.resize_layers.3", false, false)?;
            pool.give(proj);
            (down, (oh, ow))
        }
    };
    // the lateral map is kept to the end of the head: its own buffer
    let rn = g.buffer(h * wd * FEATURES);
    conv(g, &map.1, &rn, (h, wd), oc, FEATURES, 3, 1, w, &format!("depth_head.scratch.layer{}_rn", level + 1), false, false)?;
    pool.give(map);
    Ok((rn, h, wd))
}

/// One residual unit: `conv2(relu(conv1(relu(x)))) + x` on 64 channels.
fn residual_unit(g: &mut Graph, pool: &mut Pool, w: &Weights, x: &wgpu::Buffer, plane: (usize, usize), prefix: &str, out: &wgpu::Buffer) -> Result<(), String> {
    let t = pool.take(g, plane.0 * plane.1 * FEATURES);
    conv(g, x, &t.1, plane, FEATURES, FEATURES, 3, 1, w, &format!("{prefix}.conv1"), true, true)?;
    conv_res(g, &t.1, out, Some(x), plane, FEATURES, FEATURES, 3, 1, w, &format!("{prefix}.conv2"), false, false)?;
    pool.give(t);
    Ok(())
}

/// Fusion block `level` (4 … 1): `from` is the output of the deeper block (or the deepest lateral map), `skip` the
/// lateral map of this level; the result is resized to `size` (bilinear, corners on corners) and put through the 1 × 1.
fn fusion(g: &mut Graph, pool: &mut Pool, w: &Weights, level: usize, from: (&wgpu::Buffer, usize, usize), skip: Option<&(wgpu::Buffer, usize, usize)>, size: (usize, usize)) -> Result<(wgpu::Buffer, usize, usize), String> {
    let plane = (from.1, from.2);
    let name = format!("depth_head.scratch.refinenet{level}");
    let count = plane.0 * plane.1 * FEATURES;
    let sum = pool.take(g, count);
    match skip {
        Some(s) => {
            if (s.1, s.2) != plane {
                return Err(format!("depth: fusion {level}: planes {:?} and {plane:?} differ", (s.1, s.2)));
            }
            let u1 = pool.take(g, count);
            residual_unit(g, pool, w, &s.0, plane, &format!("{name}.resConfUnit1"), &u1.1)?;
            g.sum(from.0.into(), (&u1.1).into(), (&sum.1).into(), count, Act::None);
            pool.give(u1);
        }
        None => g.copy(from.0.into(), (&sum.1).into(), count),
    }
    let u2 = pool.take(g, count);
    residual_unit(g, pool, w, &sum.1, plane, &format!("{name}.resConfUnit2"), &u2.1)?;
    pool.give(sum);
    let up = pool.take(g, size.0 * size.1 * FEATURES);
    g.resize_map(&u2.1, FEATURES, plane.0, plane.1, &up.1, size.0, size.1, true);
    pool.give(u2);
    // the result outlives the pool's reuse only until the next block has read it: its own buffer keeps it simple
    let out = pool.take(g, size.0 * size.1 * FEATURES);
    conv(g, &up.1, &out.1, size, FEATURES, FEATURES, 1, 1, w, &format!("{name}.out_conv"), false, false)?;
    pool.give(up);
    // `from` is read by this block only; the caller's buffer is given back by the caller
    let Slot(_, buffer) = out;
    Ok((buffer, size.0, size.1))
}

// ───────────────────────────────────────────────────────────── the kept recording

struct Kept {
    file: PathBuf,
    len: u64,
    card: DepthGpu,
    used: Instant,
}

#[derive(Default)]
struct Card {
    /// the card failed: the processor computes from now on
    off: bool,
    kept: Option<Kept>,
}

static CARD: Mutex<Card> = Mutex::new(Card { off: false, kept: None });

fn lock() -> std::sync::MutexGuard<'static, Card> {
    CARD.lock().unwrap_or_else(|e| e.into_inner())
}

fn log_on() -> bool {
    std::env::var_os("GRAINEO_LOG").is_some()
}

/// Is the recording for this model file and patch grid kept (a call of [`estimate`] would not record again)?
pub fn contains(file: &Path, ph: usize, pw: usize) -> bool {
    let len = std::fs::metadata(file).map_or(0, |m| m.len());
    lock().kept.as_ref().is_some_and(|k| k.file == file && k.len == len && (k.card.ph, k.card.pw) == (ph, pw))
}

/// Should [`estimate`] be tried at all (no failure so far, the card allowed and meant for this stage)?
pub fn wanted() -> bool {
    !lock().off && pools::gpu_allowed() && pools::exec::stage(pools::Stage::Depth)
}

/// The disparity of a normalised input (`3 × H × W`, the sides multiples of 14) computed on the card, or `None` when
/// the processor has to do it (no card, switched off, a failure now or before).
pub fn estimate(file: &Path, data: &[f32], w: usize, h: usize) -> Option<Vec<f32>> {
    let p = PATCH as usize;
    if w % p != 0 || h % p != 0 || !wanted() {
        return None;
    }
    let (ph, pw) = (h / p, w / p);
    let len = std::fs::metadata(file).map_or(0, |m| m.len());
    let mut card = lock();
    let t = Instant::now();
    if !card.kept.as_ref().is_some_and(|k| k.file == file && k.len == len && (k.card.ph, k.card.pw) == (ph, pw)) {
        // one recording at a time (its card memory is given back first)
        card.kept = None;
        match DepthGpu::new(file, ph, pw) {
            Ok(m) => {
                if log_on() {
                    eprintln!("depth: recorded for {pw}×{ph} patches in {:.2} s, {} MB on the card", t.elapsed().as_secs_f32(), m.bytes >> 20);
                }
                card.kept = Some(Kept { file: file.to_path_buf(), len, card: m, used: Instant::now() });
            }
            // not an error of the card: the setting or the book says no this time
            Err(GpuError::Unavailable) | Err(GpuError::TooLarge) => return None,
            Err(e) => {
                eprintln!("depth: card not used ({e:?}), processor from now on");
                card.off = true;
                return None;
            }
        }
    }
    let k = card.kept.as_mut()?;
    let t = Instant::now();
    match k.card.run(data) {
        Ok(v) => {
            k.used = Instant::now();
            if log_on() {
                eprintln!("depth: computed on the card in {:.2} s ({w}×{h})", t.elapsed().as_secs_f32());
            }
            Some(v)
        }
        Err(e) => {
            eprintln!("depth: the graphics card failed, the processor computes from now on: {e:?}");
            card.off = true;
            card.kept = None;
            None
        }
    }
}

/// Memory pressure of the system: the recording leaves the card at "critical", otherwise when unused for 30 s. Returns
/// the bytes given back.
pub fn relieve(critical: bool) -> u64 {
    drop_if(|k| critical || k.used.elapsed() >= Duration::from_secs(30))
}

/// Drops the recording unused for ten minutes. Returns the bytes given back.
pub fn trim_idle() -> u64 {
    drop_if(|k| k.used.elapsed() >= IDLE)
}

/// Drops the recording of the model file `file` (the tool was switched off).
pub fn release(file: &Path) {
    drop_if(|k| k.file == file);
}

fn drop_if(f: impl Fn(&Kept) -> bool) -> u64 {
    let mut card = lock();
    match card.kept.as_ref() {
        Some(k) if f(k) => {
            let bytes = k.card.bytes;
            card.kept = None;
            bytes
        }
        _ => 0,
    }
}

/// Tests: forget a failure (the card is tried again).
#[doc(hidden)]
pub fn reset_for_test() {
    let mut card = lock();
    card.off = false;
    card.kept = None;
}
