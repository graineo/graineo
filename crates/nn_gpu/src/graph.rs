//! Recording a network once ([`Graph`]) and running it many times ([`Model`]).
//!
//! A model uploads its weights and makes its work buffers once, records every layer as a pass of the kernel set and
//! marks where one submission ends ([`Graph::submit`]); a run then only writes its inputs, replays the passes and
//! reads its outputs back. Between two submissions a GPU job of higher precedence (the photo on screen) gets the card
//! first (`pools::card`), and a long run never holds the card for more than about one submission.
//!
//! Buffers are plain `wgpu::Buffer`s with value offsets ([`View`]): a concatenation is two layers writing into channel
//! ranges of one buffer, a reshape or transpose that only renames dimensions is the same buffer read differently.
//! Which buffers a network may share is the model's choice (see [`crate::plan`]).

use std::sync::Mutex;

use pools::{GpuDevice, GpuError};

use crate::kernels::{kernels, Kernel, Kernels, BINDINGS, GROUP};

/// An activation fused into a kernel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    None,
    /// exact GELU (error function)
    Gelu,
    Relu,
    /// LeakyReLU with this slope for negative values
    Leaky(f32),
    Sigmoid,
}

impl Act {
    fn code(self) -> (u32, u32) {
        match self {
            Act::None => (0, 0),
            Act::Gelu => (1, 0),
            Act::Relu => (2, 0),
            Act::Leaky(s) => (3, s.to_bits()),
            Act::Sigmoid => (4, 0),
        }
    }
}

/// A place in a buffer: the buffer and the first value (f32).
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub buffer: &'a wgpu::Buffer,
    pub offset: usize,
}

impl<'a> View<'a> {
    pub fn at(buffer: &'a wgpu::Buffer, offset: usize) -> View<'a> {
        View { buffer, offset }
    }
}

impl<'a> From<&'a wgpu::Buffer> for View<'a> {
    fn from(buffer: &'a wgpu::Buffer) -> View<'a> {
        View { buffer, offset: 0 }
    }
}

/// A convolution of planar maps (`channels × h × w`): k×k with stride 1 and zero padding k/2 (k 1 or 3), or the
/// transposed 2×2 convolution with stride 2 ([`Conv::up`]). BatchNorm before it folds into `weights` and `bias`
/// ([`fold_batch_norm`]).
pub struct Conv<'a> {
    pub input: View<'a>,
    pub output: View<'a>,
    /// side of the input plane (w a multiple of 4)
    pub h: usize,
    pub w: usize,
    pub cin: usize,
    pub cout: usize,
    /// 1 or 3; ignored for `up`
    pub k: usize,
    /// `cout × (cin · k · k)` row-major (k×k); for `up`: `(cout · 4) × cin` (row = output channel and sub-position
    /// dy · 2 + dx)
    pub weights: &'a [f32],
    pub bias: &'a [f32],
    pub act: Act,
    /// transposed 2×2 convolution, stride 2 (output plane 2h × 2w)
    pub up: bool,
}

/// A convolution of pixel-major maps (`[h·w × channels]`, the layout of token maps) of any plane size: k × k with
/// stride 1 or 2 and zero padding k/2, or the transposed k × k convolution with stride k ([`ConvMap::up`], output
/// plane `k·h × k·w`). No width has to divide by anything: the heads of vision transformers (DPT) work on planes of
/// `patches × factor`.
pub struct ConvMap<'a> {
    pub input: &'a wgpu::Buffer,
    pub output: &'a wgpu::Buffer,
    /// added to the result (same layout as the output)
    pub residual: Option<&'a wgpu::Buffer>,
    /// input plane
    pub ih: usize,
    pub iw: usize,
    pub cin: usize,
    pub cout: usize,
    /// kernel size (odd), for `up` the factor
    pub k: usize,
    /// 1 or 2; ignored for `up`
    pub stride: usize,
    pub up: bool,
    /// as the ONNX operators store them: `[cout][cin][k][k]`, for `up` `[cin][cout][k][k]`
    pub weights: &'a [f32],
    pub bias: Option<&'a [f32]>,
    /// ReLU on the input / on the result (before the residual is added)
    pub relu_in: bool,
    pub relu_out: bool,
}

/// Output plane of a [`ConvMap`].
pub fn conv_map_plane(ih: usize, iw: usize, k: usize, stride: usize, up: bool) -> (usize, usize) {
    if up {
        (ih * k, iw * k)
    } else {
        let pad = k / 2;
        ((ih + 2 * pad - k) / stride + 1, (iw + 2 * pad - k) / stride + 1)
    }
}

/// Output channels padded to blocks of 8 (the kernel computes 8 per thread).
fn map_cout_padded(cout: usize) -> usize {
    cout.div_ceil(8) * 8
}

/// Bytes on the card of a [`ConvMap`]'s weights and bias.
pub fn conv_map_bytes(cin: usize, cout: usize, k: usize) -> u64 {
    4 * (cin * k * k * map_cout_padded(cout) + cout) as u64
}

/// Weights of a [`ConvMap`] for the kernel: `[taps · cin × coutp]` (k index = tap · cin + channel).
fn map_weights(weights: &[f32], cin: usize, cout: usize, k: usize, up: bool) -> Vec<f32> {
    let coutp = map_cout_padded(cout);
    let mut out = vec![0f32; k * k * cin * coutp];
    for co in 0..cout {
        for ci in 0..cin {
            for tap in 0..k * k {
                let w = if up { weights[(ci * cout + co) * k * k + tap] } else { weights[(co * cin + ci) * k * k + tap] };
                out[(tap * cin + ci) * coutp + co] = w;
            }
        }
    }
    out
}

/// What the matrix product does with its result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Out {
    /// store it, after the activation
    Store(Act),
    /// add it to the output (residual)
    Add,
}

/// Attention of `windows` windows of `n` queries over `nk` keys each, `heads` heads of `hd` (16, 32 or 64): rows of
/// queries, keys and values with their leading dimension and first column.
pub struct Attention<'a> {
    pub q: (View<'a>, usize),
    pub k: (View<'a>, usize),
    pub v: (View<'a>, usize),
    pub out: &'a wgpu::Buffer,
    pub o_ld: usize,
    pub windows: usize,
    pub n: usize,
    pub nk: usize,
    pub heads: usize,
    pub hd: usize,
    /// tokens of every window and, if the third is true, a region id per token (keys of another region get −100)
    pub tables: Option<(&'a [u32], &'a [u32], bool)>,
    /// additive bias `[heads × n × nk]` (relative positions)
    pub bias: Option<&'a wgpu::Buffer>,
    /// 1 / √hd unless given
    pub scale: Option<f32>,
}

/// One recorded step.
enum Step {
    Pass(Kernel, wgpu::BindGroup, [u32; 2]),
    Copy(wgpu::Buffer, u64, wgpu::Buffer, u64, u64),
    /// end of a submission
    Submit,
}

/// Records a network on the shared device.
pub struct Graph {
    label: &'static str,
    dev: &'static GpuDevice,
    k: &'static Kernels,
    steps: Vec<Step>,
    keep: Vec<wgpu::Buffer>,
    dummy: wgpu::Buffer,
    bytes: u64,
    /// GPU errors counted when the recording began, and whether one happened since (see [`Graph::upload`])
    errors_before: u64,
    failed: bool,
}

const STORAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::COPY_SRC).union(wgpu::BufferUsages::COPY_DST);

/// Groups of a 1-D dispatch of `n` threads (split over x and y beyond 65535 groups, see `lin` in the shaders).
fn threads(n: usize) -> [u32; 2] {
    let groups = (n as u32).div_ceil(GROUP).max(1);
    [groups.min(65535), groups.div_ceil(65535)]
}

/// K step of the convolution kernels and the padding of their weight matrix (see `conv.wgsl`).
const BK: usize = 8;
const MP: usize = 128;

/// Weights of a convolution for the kernels: transposed (`[kp × mp]`, k = channel · taps + tap as in `wt`),
/// zero-padded to multiples of [`BK`] and [`MP`]. `wt` is `m × k` row-major.
fn conv_weights(wt: &[f32], m: usize, k: usize) -> (Vec<f32>, usize) {
    let (kp, mp) = (k.div_ceil(BK) * BK, m.div_ceil(MP) * MP);
    let mut out = vec![0f32; kp * mp];
    for r in 0..m {
        for (i, w) in wt[r * k..(r + 1) * k].iter().enumerate() {
            out[i * mp + r] = *w;
        }
    }
    (out, mp)
}

/// Bytes on the card of a convolution's weights and bias ([`Graph::conv`] pads them).
pub fn conv_bytes(cin: usize, cout: usize, k: usize, up: bool) -> u64 {
    let (m, kk) = if up { (4 * cout, cin) } else { (cout, cin * k * k) };
    4 * (kk.div_ceil(BK) * BK * m.div_ceil(MP) * MP + cout) as u64
}

/// Folds a BatchNorm (`gamma`, `beta`, running `mean` and `var`, `eps`) that follows a convolution into its weights
/// (`cout` rows) and bias.
pub fn fold_batch_norm(weights: &mut [f32], bias: &mut [f32], gamma: &[f32], beta: &[f32], mean: &[f32], var: &[f32], eps: f32) {
    let cout = bias.len();
    let per = weights.len() / cout;
    for o in 0..cout {
        let s = gamma[o] / (var[o] + eps).sqrt();
        weights[o * per..(o + 1) * per].iter_mut().for_each(|w| *w *= s);
        bias[o] = (bias[o] - mean[o]) * s + beta[o];
    }
}

impl Graph {
    /// A recording on the shared device. `Err(Unavailable)` without a usable card (setting, no device).
    pub fn new(label: &'static str) -> Result<Graph, GpuError> {
        if !pools::gpu_allowed() {
            return Err(GpuError::Unavailable);
        }
        let dev = pools::shared_gpu().map_err(|_| GpuError::Unavailable)?;
        let k = kernels()?;
        Ok(Self::on(label, dev, k))
    }

    /// A recording for a test (`None` without a card: the test counts as skipped).
    #[doc(hidden)]
    pub fn for_test(label: &'static str) -> Option<Graph> {
        let Some(dev) = pools::shared_gpu().ok() else {
            eprintln!("{label}: skipped, no graphics card");
            return None;
        };
        let k = crate::kernels::kernels_for_test()?;
        Some(Self::on(label, dev, k))
    }

    fn on(label: &'static str, dev: &'static GpuDevice, k: &'static Kernels) -> Graph {
        let dummy = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("unused binding"), size: 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        Graph { label, dev, k, steps: Vec::new(), keep: Vec::new(), dummy, bytes: 0, errors_before: pools::gpu_errors(), failed: false }
    }

    /// The device the recording is on.
    pub fn device(&self) -> &'static GpuDevice {
        self.dev
    }

    /// The narrow convolution kernel (32 × 256 per group) is there (enough group memory).
    pub fn narrow_kernel(&self) -> bool {
        self.k.narrow
    }

    /// Bytes on the card so far (weights, work buffers, parameters).
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// A work buffer of `values` f32.
    pub fn buffer(&mut self, values: usize) -> wgpu::Buffer {
        let size = (values.max(1) * 4) as u64;
        self.bytes += size;
        let b = self.dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some(self.label), size, usage: STORAGE, mapped_at_creation: false });
        self.keep.push(b.clone());
        b
    }

    /// `data` in a new buffer on the card. After the first failed upload (card memory, a lost device) nothing more is
    /// uploaded: the recording is given up anyway ([`Graph::finish`] fails), and every further failure would count as
    /// one more out-of-memory and shrink the card's budget for every other path.
    pub fn upload(&mut self, data: &[f32]) -> wgpu::Buffer {
        self.upload_bytes(bytemuck::cast_slice(data))
    }

    pub fn upload_u32(&mut self, data: &[u32]) -> wgpu::Buffer {
        self.upload_bytes(bytemuck::cast_slice(data))
    }

    fn upload_bytes(&mut self, data: &[u8]) -> wgpu::Buffer {
        if self.failed || pools::gpu_errors() != self.errors_before {
            self.failed = true;
            return self.dummy.clone();
        }
        self.bytes += data.len().max(4) as u64;
        let b = pools::buffer_init(&self.dev.device, Some(self.label), data, STORAGE);
        self.keep.push(b.clone());
        b
    }

    fn pass(&mut self, k: Kernel, params: &[u32], inputs: [Option<&wgpu::Buffer>; 4], out: &wgpu::Buffer, groups: [u32; 2]) {
        let p = self.upload_u32(params);
        let mut bufs: [&wgpu::Buffer; BINDINGS as usize] = [&p, &self.dummy, &self.dummy, &self.dummy, &self.dummy, out];
        for (i, b) in inputs.iter().enumerate() {
            if let Some(b) = b {
                bufs[1 + i] = b;
            }
        }
        let bind = self.dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.k.layout,
            entries: &bufs.iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect::<Vec<_>>(),
        });
        self.steps.push(Step::Pass(k, bind, groups));
    }

    /// Ends a submission here: between two submissions the card serves jobs of higher precedence.
    pub fn submit(&mut self) {
        if !matches!(self.steps.last(), Some(Step::Submit) | None) {
            self.steps.push(Step::Submit);
        }
    }

    /// Copies `values` f32 from one place to another.
    pub fn copy(&mut self, from: View, to: View, values: usize) {
        self.steps.push(Step::Copy(from.buffer.clone(), (from.offset * 4) as u64, to.buffer.clone(), (to.offset * 4) as u64, (values * 4) as u64));
    }

    /// A convolution of planar maps (see [`Conv`]); input and output must not share a buffer.
    pub fn conv(&mut self, c: &Conv) {
        let (m, k, taps) = if c.up { (4 * c.cout, c.cin, 1) } else { (c.cout, c.cin * c.k * c.k, c.k * c.k) };
        assert!(c.up || c.k == 1 || c.k == 3, "convolutions of 1×1 or 3×3");
        assert!(c.w.is_multiple_of(4), "planes of a width divisible by 4");
        assert!(k < 1 << 16, "convolution: at most 2^16 terms per output (the kernel divides by multiply and shift)");
        assert_eq!(c.weights.len(), m * k, "weights of the convolution");
        let (wt, mp) = conv_weights(c.weights, m, k);
        let n = c.h * c.w;
        let (act, slope) = c.act.code();
        // the kernel's own activation: LeakyRelu (slope) and ReLU (slope 0); others not fused
        let (leaky, slope) = match act {
            0 => (0, 0),
            2 => (1, 0f32.to_bits()),
            3 => (1, slope),
            _ => panic!("convolution: fused activation {:?} not offered", c.act),
        };
        let params = [m, n, k, c.h, c.w, taps, c.input.offset, c.output.offset, c.up as usize, 0, 0, c.cin, mp].map(|v| v as u32);
        let mut params = params.to_vec();
        params[9] = slope;
        params[10] = leaky;
        let wb = self.upload(&wt);
        let bb = self.upload(c.bias);
        let (kernel, groups) = if m <= 32 && self.k.narrow {
            (Kernel::Conv32, [(n as u32).div_ceil(256), (m as u32).div_ceil(32)])
        } else if m > 64 {
            (Kernel::Conv128, [(n as u32).div_ceil(128), (m as u32).div_ceil(128)])
        } else {
            (Kernel::Conv64, [(n as u32).div_ceil(128), (m as u32).div_ceil(64)])
        };
        self.pass(kernel, &params, [Some(c.input.buffer), Some(&wb), Some(&bb), None], c.output.buffer, groups);
    }

    /// k × k pooling with stride k of `channels` planes of `h × w` (output side) – maximum or mean.
    #[allow(clippy::too_many_arguments)]
    pub fn pool(&mut self, input: View, output: View, channels: usize, h: usize, w: usize, k: usize, mean: bool) {
        let n = channels * h * w;
        let params = [n, h, w, input.offset, output.offset, k, mean as usize].map(|v| v as u32);
        self.pass(Kernel::Pool, &params, [Some(input.buffer), None, None, None], output.buffer, threads(n));
    }

    /// out[m × n] (row stride `ldo`) = x[m × k] (row stride `lda`, first column `aoff`) · W[n × k]ᵀ (rows from `woff`)
    /// + bias (from its offset).
    #[allow(clippy::too_many_arguments)]
    pub fn gemm(&mut self, x: &wgpu::Buffer, m: usize, lda: usize, aoff: usize, w: &wgpu::Buffer, woff: usize, n: usize, k: usize, bias: Option<(&wgpu::Buffer, usize)>, out: &wgpu::Buffer, ldo: usize, how: Out) {
        let (mode, (act, slope)) = match how {
            Out::Store(Act::None) => (0, (0, 0)),
            Out::Store(a) => (1, a.code()),
            Out::Add => (2, (0, 0)),
        };
        let p = [m, n, k, lda, aoff, woff, bias.map_or(0, |b| b.1), ldo].map(|v| v as u32);
        let params = [p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7], mode, bias.is_some() as u32, act, slope];
        let groups = [(n as u32).div_ceil(64), (m as u32).div_ceil(64)];
        self.pass(Kernel::Gemm, &params, [Some(x), Some(w), bias.map(|b| b.0), None], out, groups);
    }

    /// Layer normalisation of `rows` rows of width `d` (scale `g`, shift `b`).
    #[allow(clippy::too_many_arguments)]
    pub fn layer_norm(&mut self, x: &wgpu::Buffer, rows: usize, d: usize, g: &wgpu::Buffer, b: &wgpu::Buffer, eps: f32, out: &wgpu::Buffer) {
        self.pass(Kernel::LayerNorm, &[rows as u32, d as u32, eps.to_bits()], [Some(x), Some(g), Some(b), None], out, [rows as u32, 1]);
    }

    /// Group normalisation of `images` planar maps of `channels × plane`, `groups` groups of channels, scale `g` and
    /// shift `b` per channel, then the activation.
    #[allow(clippy::too_many_arguments)]
    pub fn group_norm(&mut self, x: &wgpu::Buffer, out: &wgpu::Buffer, images: usize, channels: usize, groups: usize, plane: usize, g: &wgpu::Buffer, b: &wgpu::Buffer, eps: f32, act: Act) {
        assert!(channels.is_multiple_of(groups), "group norm: channels in whole groups");
        let (a, slope) = act.code();
        let params = [groups as u32, (channels / groups) as u32, plane as u32, eps.to_bits(), a, slope, channels as u32];
        self.pass(Kernel::GroupNorm, &params, [Some(x), Some(g), Some(b), None], out, [(images * groups) as u32, 1]);
    }

    /// Softmax over each of `rows` rows of width `d`.
    pub fn softmax(&mut self, x: &wgpu::Buffer, rows: usize, d: usize, out: &wgpu::Buffer) {
        self.pass(Kernel::Softmax, &[rows as u32, d as u32], [Some(x), None, None, None], out, [(rows as u32).min(65535), (rows as u32).div_ceil(65535)]);
    }

    /// Scaled dot-product attention (see [`Attention`]).
    pub fn attention(&mut self, a: &Attention) {
        let kernel = match a.hd {
            16 => Kernel::Attention16,
            32 => Kernel::Attention32,
            64 => Kernel::Attention64,
            _ => panic!("attention: heads of 16, 32 or 64"),
        };
        let groups = a.windows * a.heads;
        let flags = a.bias.is_some() as u32 | if a.tables.is_some() { 2 } else { 0 } | if a.tables.is_some_and(|t| t.2) { 4 } else { 0 };
        let tokens = a.tables.map_or(0, |t| t.0.len());
        let scale = a.scale.unwrap_or(1.0 / (a.hd as f32).sqrt()).to_bits();
        let mut p = vec![a.windows as u32, a.n as u32, a.nk as u32, a.hd as u32, a.heads as u32, a.q.1 as u32, a.q.0.offset as u32, a.k.1 as u32, a.k.0.offset as u32, a.v.1 as u32, a.v.0.offset as u32, a.o_ld as u32, scale, flags, tokens as u32, groups as u32];
        if let Some((t, r, _)) = a.tables {
            p.extend_from_slice(t);
            p.extend_from_slice(r);
        }
        self.pass(kernel, &p, [Some(a.q.0.buffer), Some(a.k.0.buffer), Some(a.v.0.buffer), a.bias], a.out, [(a.n as u32).div_ceil(64), groups as u32]);
    }

    /// Patch merging of a token map `[r² × c]` → `[(r/2)² × 4c]` (2×2 neighbours side by side, Swin order).
    pub fn merge(&mut self, x: &wgpu::Buffer, r: usize, c: usize, out: &wgpu::Buffer) {
        self.merge_rect(x, r, r, c, out);
    }

    /// Patch merging of a token map of `h × w` tokens (both even) `[h·w × c]` → `[(h/2)·(w/2) × 4c]`.
    pub fn merge_rect(&mut self, x: &wgpu::Buffer, h: usize, w: usize, c: usize, out: &wgpu::Buffer) {
        let n = (h / 2) * (w / 2) * 4 * c;
        self.pass(Kernel::Merge, &[h as u32, w as u32, c as u32, n as u32], [Some(x), None, None, None], out, threads(n));
    }

    /// `out` `[cols × rows]` = `x` `[rows × cols]` transposed (token map ↔ planar map).
    pub fn transpose(&mut self, x: View, rows: usize, cols: usize, out: View) {
        let n = rows * cols;
        let params = [rows, cols, x.offset, out.offset, n].map(|v| v as u32);
        self.pass(Kernel::Transpose, &params, [Some(x.buffer), None, None, None], out.buffer, threads(n));
    }

    /// Multi-scale deformable attention, the sampling part (Deformable DETR): `values` `[tokens × d]` of the levels
    /// one after the other (`levels`: h, w, first token), `offsets` `[queries × heads × levels × points × 2]` in cells
    /// of each level, `weights` `[queries × heads × levels × points]` after the softmax; the queries are the tokens
    /// themselves (reference point = centre of their own cell) → `out` `[queries × d]`.
    #[allow(clippy::too_many_arguments)]
    pub fn deform_attention(&mut self, values: &wgpu::Buffer, offsets: &wgpu::Buffer, weights: &wgpu::Buffer, queries: usize, d: usize, heads: usize, points: usize, levels: &[(usize, usize, usize)], out: &wgpu::Buffer) {
        let mut params = vec![queries as u32, d as u32, heads as u32, levels.len() as u32, points as u32];
        for &(h, w, s) in levels {
            params.extend_from_slice(&[h as u32, w as u32, s as u32]);
        }
        self.pass(Kernel::Deform, &params, [Some(values), Some(offsets), Some(weights), None], out, threads(queries * d));
    }

    /// Additive attention bias `[heads × rows × n]` from mask logits `[rows × n]` (masked attention, Mask2Former): a
    /// key is blocked (−1e30) where its logit is below 0, unless the whole row would be blocked.
    pub fn mask_bias(&mut self, logits: &wgpu::Buffer, rows: usize, n: usize, heads: usize, out: &wgpu::Buffer) {
        self.pass(Kernel::MaskBias, &[rows as u32, n as u32, heads as u32], [Some(logits), None, None, None], out, [(rows as u32).min(65535), (rows as u32).div_ceil(65535)]);
    }

    /// im2col of a 3×3 convolution with padding 1 of a token map `[h·w × cin]` → `[h·w × cin·9]`.
    pub fn im2col(&mut self, x: &wgpu::Buffer, h: usize, w: usize, cin: usize, out: &wgpu::Buffer) {
        let n = h * w * cin * 9;
        self.pass(Kernel::Im2col, &[h as u32, w as u32, cin as u32, n as u32], [Some(x), None, None, None], out, threads(n));
    }

    /// Gated pooling of a token map: mean over blocks of f × f tokens of GELU(value) · sigmoid(gate), value = the
    /// first `d` columns of `split` `[r² × 2d]`, gate one value per token → `[(r/f)² × d]`.
    pub fn gate_pool(&mut self, split: &wgpu::Buffer, gate: &wgpu::Buffer, r: usize, d: usize, f: usize, out: &wgpu::Buffer) {
        let n = (r / f) * (r / f) * d;
        self.pass(Kernel::GatePool, &[r as u32, d as u32, f as u32, n as u32], [Some(split), Some(gate), None, None], out, threads(n));
    }

    /// `out += a` over `values` values.
    pub fn add(&mut self, a: View, out: View, values: usize) {
        self.eltwise(0, a, None, out, values, Act::None);
    }

    /// `out = act(a · b)`.
    pub fn mul(&mut self, a: View, b: View, out: View, values: usize, act: Act) {
        self.eltwise(1, a, Some(b), out, values, act);
    }

    /// `out = act(a + b)`.
    pub fn sum(&mut self, a: View, b: View, out: View, values: usize, act: Act) {
        self.eltwise(3, a, Some(b), out, values, act);
    }

    /// `out = act(a)`.
    pub fn activate(&mut self, a: View, out: View, values: usize, act: Act) {
        self.eltwise(2, a, None, out, values, act);
    }

    fn eltwise(&mut self, op: u32, a: View, b: Option<View>, out: View, values: usize, act: Act) {
        let (act, slope) = act.code();
        let params = [values as u32, op, act, slope, a.offset as u32, b.map_or(0, |b| b.offset as u32), out.offset as u32];
        self.pass(Kernel::Eltwise, &params, [Some(a.buffer), b.map(|b| b.buffer), None, None], out.buffer, threads(values));
    }

    /// Bilinear resampling of `channels` planes `ih × iw` → `oh × ow` (half-pixel centres as ONNX/PyTorch, or
    /// `align_corners`).
    #[allow(clippy::too_many_arguments)]
    pub fn resize_bilinear(&mut self, x: View, channels: usize, ih: usize, iw: usize, out: View, oh: usize, ow: usize, align_corners: bool) {
        let n = channels * oh * ow;
        let params = [n, ih, iw, oh, ow, align_corners as usize, x.offset, out.offset].map(|v| v as u32);
        self.pass(Kernel::Resize, &params, [Some(x.buffer), None, None, None], out.buffer, threads(n));
    }

    /// A convolution of pixel-major maps (see [`ConvMap`]); input and output must not share a buffer.
    pub fn conv_map(&mut self, c: &ConvMap) {
        assert!(c.up || (c.k % 2 == 1 && (c.stride == 1 || c.stride == 2)), "convolutions of odd size with stride 1 or 2");
        assert_eq!(c.weights.len(), c.cin * c.cout * c.k * c.k, "weights of the convolution");
        let (oh, ow) = conv_map_plane(c.ih, c.iw, c.k, c.stride, c.up);
        let pixels = oh * ow;
        let coutp = map_cout_padded(c.cout);
        assert!(pixels.div_ceil(64) <= 65535, "convolution of maps: at most 4 million output pixels");
        let wb = self.upload(&map_weights(c.weights, c.cin, c.cout, c.k, c.up));
        let bias = c.bias.map_or_else(|| vec![0f32; c.cout], |b| b.to_vec());
        assert_eq!(bias.len(), c.cout, "bias of the convolution");
        let bb = self.upload(&bias);
        let flags = c.relu_in as u32 | (c.relu_out as u32) << 1 | (c.residual.is_some() as u32) << 2;
        let pad = if c.up { 0 } else { c.k / 2 };
        let params = [c.ih, c.iw, c.cin, oh, ow, c.cout, coutp, c.up as usize, c.k, if c.up { c.k } else { c.stride }, pad, flags as usize, pixels].map(|v| v as u32);
        self.pass(Kernel::ConvMap, &params, [Some(c.input), Some(&wb), Some(&bb), c.residual], c.output, [pixels.div_ceil(64) as u32, (coutp / 8) as u32]);
    }

    /// Bilinear resampling of a pixel-major map `ih × iw × channels` → `oh × ow × channels` (half-pixel centres as
    /// ONNX/PyTorch, or `align_corners`).
    #[allow(clippy::too_many_arguments)]
    pub fn resize_map(&mut self, x: &wgpu::Buffer, channels: usize, ih: usize, iw: usize, out: &wgpu::Buffer, oh: usize, ow: usize, align_corners: bool) {
        let n = channels * oh * ow;
        let params = [n, ih, iw, oh, ow, channels, align_corners as usize].map(|v| v as u32);
        self.pass(Kernel::ResizeMap, &params, [Some(x), None, None, None], out, threads(n));
    }

    /// Bilinear samples of `channels` planes `h × w` at `points` points (`[points × 2]`, x and y in pixels, pixel
    /// centres at +0.5, zero outside) → `[channels × points]`.
    #[allow(clippy::too_many_arguments)]
    pub fn sample_bilinear(&mut self, x: View, channels: usize, h: usize, w: usize, points: &wgpu::Buffer, n: usize, out: View) {
        let total = channels * n;
        let params = [total, h, w, n, x.offset, out.offset].map(|v| v as u32);
        self.pass(Kernel::Sample, &params, [Some(x.buffer), Some(points), None, None], out.buffer, threads(total));
    }

    /// The finished recording, its card memory held by `booking`. `Err` when an upload failed.
    pub fn finish(mut self, booking: pools::gpu_ledger::Booking) -> Result<Model, GpuError> {
        if self.failed || pools::gpu_errors() != self.errors_before {
            return Err(GpuError::Failed(format!("{}: uploading the network failed", self.label)));
        }
        self.submit();
        Ok(Model { label: self.label, generation: self.dev.generation, steps: self.steps, busy: Mutex::new(()), bytes: self.bytes, _booking: booking, _keep: self.keep })
    }

    /// For tests of single kernels: finish without a booking.
    #[doc(hidden)]
    pub fn finish_for_test(self) -> Model {
        let booking = self.dev.ledger.book_anyway(pools::gpu_ledger::Class::Work, 0);
        self.finish(booking).expect("recording")
    }
}

/// Books `bytes` of card memory for a model in the device's book (`largest`: its largest buffer). `Err(TooLarge)`
/// when the card or the book has no room.
pub fn book(bytes: u64, largest: u64, class: pools::gpu_ledger::Class) -> Result<pools::gpu_ledger::Booking, GpuError> {
    let dev = pools::shared_gpu().map_err(|_| GpuError::Unavailable)?;
    if !dev.would_fit(bytes, largest, 0) {
        return Err(GpuError::TooLarge);
    }
    dev.ledger.book(class, bytes).ok_or(GpuError::TooLarge)
}

/// A recorded network on the card.
pub struct Model {
    label: &'static str,
    generation: u64,
    steps: Vec<Step>,
    /// one run at a time (the work buffers are shared by all passes)
    busy: Mutex<()>,
    /// bytes on the card, booked in the device's memory book
    pub bytes: u64,
    _booking: pools::gpu_ledger::Booking,
    _keep: Vec<wgpu::Buffer>,
}

impl Model {
    /// One run: writes `inputs` (buffer, first value, values), replays the recording, reads `outputs` (buffer, first
    /// value, count) back. Any GPU error during the run (validation, out of memory, a lost device, discarded work –
    /// counted by `pools`), a replaced device, values that are not finite: `Err`, and the caller computes on the
    /// processor.
    pub fn run(&self, inputs: &[(&wgpu::Buffer, usize, &[f32])], outputs: &[(&wgpu::Buffer, usize, usize)]) -> Result<Vec<Vec<f32>>, GpuError> {
        let _one = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        if !pools::gpu_allowed() {
            return Err(GpuError::Unavailable);
        }
        let dev = pools::shared_gpu().map_err(|_| GpuError::Unavailable)?;
        if dev.generation != self.generation {
            return Err(GpuError::Failed(format!("{}: the device was replaced", self.label)));
        }
        let k = kernels()?;
        let mut turn = pools::card::turn(self.label).ok_or(GpuError::Unavailable)?;
        let errors_before = pools::gpu_errors();
        for (b, off, data) in inputs {
            dev.queue.write_buffer(b, (*off * 4) as u64, bytemuck::cast_slice(data));
        }
        replay(dev, k, &self.steps, self.label, &mut turn)?;
        let mut out = Vec::with_capacity(outputs.len());
        for (b, off, n) in outputs {
            out.push(pools::read_buffer(dev, b, (*off * 4) as u64, (*n * 4) as u64, pools::GpuFormat::F32).wait_f32(dev, pools::gpu_stage::PATIENCE)?);
        }
        if pools::gpu_errors() != errors_before {
            return Err(GpuError::Failed(format!("{}: a GPU error happened during the run", self.label)));
        }
        if !out.iter().all(|o| o.iter().all(|v| v.is_finite())) {
            return Err(GpuError::Failed(format!("{}: values that are not finite", self.label)));
        }
        Ok(out)
    }

    /// Reads `outputs` (buffer, first value, count) as the last run left them (tests).
    #[doc(hidden)]
    pub fn read(&self, outputs: &[(&wgpu::Buffer, usize, usize)]) -> Result<Vec<Vec<f32>>, GpuError> {
        let _one = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        let dev = pools::shared_gpu().map_err(|_| GpuError::Unavailable)?;
        outputs.iter().map(|(b, off, n)| pools::read_buffer(dev, b, (*off * 4) as u64, (*n * 4) as u64, pools::GpuFormat::F32).wait_f32(dev, pools::gpu_stage::PATIENCE)).collect()
    }

    /// Measurement: card time of every pass (each submitted and waited for alone, mean of three), with its kernel and
    /// grid. The work buffers hold whatever the last run left.
    #[doc(hidden)]
    pub fn profile(&self) -> Result<Vec<(String, f64)>, GpuError> {
        let _one = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        let dev = pools::shared_gpu().map_err(|_| GpuError::Unavailable)?;
        let k = kernels()?;
        let mut out = Vec::new();
        for s in &self.steps {
            let Step::Pass(kernel, bind, g) = s else { continue };
            let t = sysdirs::clock::Instant::now();
            for _ in 0..3 {
                let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
                {
                    let mut cp = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
                    cp.set_pipeline(k.pipe(*kernel));
                    cp.set_bind_group(0, bind, &[]);
                    cp.dispatch_workgroups(g[0], g[1], 1);
                }
                dev.queue.submit([enc.finish()]);
            }
            let _ = dev.device.poll(wgpu::PollType::wait_indefinitely());
            out.push((format!("{kernel:?} {}×{}", g[0], g[1]), t.elapsed().as_secs_f64() / 3.0));
        }
        Ok(out)
    }
}

/// Encodes and submits the recorded steps; between two submissions a GPU job of higher precedence (the photo on
/// screen) gets the card first.
fn replay(dev: &GpuDevice, k: &Kernels, steps: &[Step], label: &str, turn: &mut pools::card::Turn) -> Result<(), GpuError> {
    let new = || dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
    let mut enc = new();
    let mut pending = false;
    for s in steps {
        match s {
            Step::Pass(kernel, bind, g) => {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
                pass.set_pipeline(k.pipe(*kernel));
                pass.set_bind_group(0, bind, &[]);
                pass.dispatch_workgroups(g[0], g[1], 1);
                pending = true;
            }
            Step::Copy(from, fo, to, to_off, bytes) => {
                enc.copy_buffer_to_buffer(from, *fo, to, *to_off, *bytes);
                pending = true;
            }
            Step::Submit => {
                if pending {
                    pools::gpu_queue::submit(&dev.queue, [std::mem::replace(&mut enc, new()).finish()], label)?;
                    pending = false;
                }
                // a photo left behind ("abandoned") concerns the display paths only: this job goes on
                let _ = turn.between_slices();
            }
        }
    }
    if pending {
        pools::gpu_queue::submit(&dev.queue, [enc.finish()], label)?;
    }
    Ok(())
}
