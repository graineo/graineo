//! The neural denoising (`raw::ai_denoise`, the processor reference) on the graphics card, built on the network block
//! `nn_gpu`.
//!
//! - **Built once per computation** ([`AiDenoiseGpu::new`], one photo): uploads the weights (≈ 31 MB), plans the
//!   buffers of one 512 tile and records every layer as a pass. A tile then uploads its input, replays the passes
//!   (one submission per level of the U-net, so the window gets the card in between) and reads back the output;
//!   tiling, seams and the brightness match stay with the reference ([`raw::ai_denoise::denoise`]), so both engines
//!   see the same tiles.
//! - **Layers** (after vkdt's jddcnn/oidn, Sassie et al., ACM CGIT 2026; vkdt BSD-2-Clause): convolution with its
//!   activation fused, as an implicit matrix product (on the card's matrix units where it has them); the transposed
//!   2×2 convolution writes its four sub-positions directly; a concatenation costs nothing: its inputs are written
//!   into channel ranges of one buffer. Buffers are reused once no later layer reads them (`nn_gpu::plan`).
//! - **f32 throughout**: f16 storage would halve the bandwidth, but the network runs on linear light down to the
//!   deepest shadows (values around 10⁻³ with noise far below), where f16's 11 bits lose the shadow detail.
//! - **Memory** is booked in the device's book (`pools::gpu_ledger`) for the life of the computation.
//! - **Failures:** any GPU error during a tile, a replaced device, values that are not finite: `Err`, and the caller
//!   computes this tile and the rest on the processor (`crate::ai_denoise`). Results differ from the processor only by
//!   rounding (order of the sums).

use pools::GpuError;
use raw::ai_denoise::{Net, Op, TILE};

/// Where a slot lives: buffer (index into the plan's buffers) and first value.
#[derive(Clone, Copy)]
struct Place {
    buffer: usize,
    offset: usize,
}

/// The buffer plan of one tile: per slot its place, channels and side; per buffer its size in values.
struct Plan {
    place: Vec<Place>,
    channels: Vec<usize>,
    side: Vec<usize>,
    sizes: Vec<usize>,
}

/// Plans the buffers of a `tile × tile` input: shapes of every slot, concatenations as channel ranges of one buffer,
/// buffers reused once no later layer reads them. `Err` for a graph this engine does not take (the processor does).
fn plan(net: &Net, tile: usize) -> Result<Plan, String> {
    let (slots, input, output) = net.slots();
    let ops = net.ops();
    let mut channels = vec![0usize; slots];
    let mut side = vec![0usize; slots];
    channels[input] = 3;
    side[input] = tile;
    for op in ops {
        match op {
            Op::Conv { input, output, cout, .. } => {
                channels[*output] = *cout;
                side[*output] = side[*input];
            }
            Op::MaxPool { input, output } => {
                channels[*output] = channels[*input];
                side[*output] = side[*input] / 2;
            }
            Op::Up { input, output, cout, .. } => {
                channels[*output] = *cout;
                side[*output] = side[*input] * 2;
            }
            Op::Concat { inputs, output } => {
                channels[*output] = inputs.iter().map(|i| channels[*i]).sum();
                side[*output] = side[inputs[0]];
                if inputs.iter().any(|i| side[*i] != side[*output]) {
                    return Err("concat of different sizes".into());
                }
            }
        }
    }
    // root of every slot: (root slot, channel offset); a concatenation's inputs live in its output
    let mut root: Vec<(usize, usize)> = (0..slots).map(|s| (s, 0)).collect();
    let mut aliased = vec![false; slots];
    for op in ops.iter().rev() {
        if let Op::Concat { inputs, output } = op {
            let mut c = 0;
            for i in inputs {
                if *i == input || aliased[*i] {
                    return Err("a tensor in two concatenations or the input in one".into());
                }
                aliased[*i] = true;
                root[*i] = (*output, c);
                c += channels[*i];
            }
        }
    }
    // follow chains (a concatenation inside another)
    let resolve = |s: usize| {
        let (mut r, mut off) = root[s];
        while root[r].0 != r {
            off += root[r].1;
            r = root[r].0;
        }
        (r, off)
    };
    // life of every root: first write, last read (op index); the input from before the first op, the output to the end
    let n = ops.len();
    let mut first = vec![usize::MAX; slots];
    let mut last = vec![0usize; slots];
    let mut touch = |s: usize, k: usize, first: &mut Vec<usize>, last: &mut Vec<usize>| {
        let (r, _) = resolve(s);
        first[r] = first[r].min(k);
        last[r] = last[r].max(k);
    };
    for (k, op) in ops.iter().enumerate() {
        let (reads, out): (Vec<usize>, usize) = match op {
            Op::Conv { input, output, .. } | Op::MaxPool { input, output } | Op::Up { input, output, .. } => (vec![*input], *output),
            Op::Concat { output, .. } => (vec![], *output),
        };
        for r in reads {
            touch(r, k, &mut first, &mut last);
        }
        touch(out, k, &mut first, &mut last);
    }
    let (ri, _) = resolve(input);
    first[ri] = 0;
    let (ro, _) = resolve(output);
    last[ro] = n;
    // tensors whose lives do not overlap share a buffer
    let roots: Vec<usize> = (0..slots).filter(|s| resolve(*s).0 == *s && first[*s] != usize::MAX).collect();
    let lives: Vec<nn_gpu::plan::Life> = roots.iter().map(|r| nn_gpu::plan::Life { first: first[*r], last: last[*r], values: channels[*r] * side[*r] * side[*r] }).collect();
    let (of, sizes) = nn_gpu::plan::assign(&lives);
    let mut buffer_of = vec![usize::MAX; slots];
    for (i, r) in roots.iter().enumerate() {
        buffer_of[*r] = of[i];
    }
    let mut place = vec![Place { buffer: usize::MAX, offset: 0 }; slots];
    for s in 0..slots {
        let (r, c) = resolve(s);
        if buffer_of[r] != usize::MAX {
            place[s] = Place { buffer: buffer_of[r], offset: c * side[s] * side[s] };
        }
    }
    Ok(Plan { place, channels, side, sizes })
}

/// The network on the card, ready for tiles of [`TILE`].
pub struct AiDenoiseGpu {
    model: nn_gpu::Model,
    input: (wgpu::Buffer, usize),
    output: (wgpu::Buffer, usize),
    /// bytes on the card (weights, buffers), booked in the device's memory book
    pub bytes: u64,
}

/// Bytes the card needs for `net` on tiles of `tile` (weights and buffers; `None`: graph not taken).
pub fn need(net: &Net, tile: usize) -> Option<u64> {
    let p = plan(net, tile).ok()?;
    let weights: u64 = net
        .ops()
        .iter()
        .map(|op| match op {
            Op::Conv { cin, cout, k, .. } => nn_gpu::conv_bytes(*cin, *cout, *k, false),
            Op::Up { cin, cout, .. } => nn_gpu::conv_bytes(*cin, *cout, 2, true),
            _ => 0,
        })
        .sum();
    Some(4 * p.sizes.iter().sum::<usize>() as u64 + weights)
}

impl AiDenoiseGpu {
    /// Uploads `net` to the shared device. `Err(Unavailable)` without a usable card (setting, switch, no device),
    /// `Err(TooLarge)` when the book has no room, `Err(Failed)` when building failed.
    pub fn new(net: &Net) -> Result<AiDenoiseGpu, GpuError> {
        if !pools::gpu_allowed() || !pools::exec::stage(pools::Stage::AiDenoise) {
            return Err(GpuError::Unavailable);
        }
        let p = plan(net, TILE).map_err(|e| GpuError::Failed(format!("ai denoise: {e}")))?;
        let need = need(net, TILE).unwrap_or(0);
        let largest = 4 * *p.sizes.iter().max().unwrap_or(&0) as u64;
        let booking = nn_gpu::book(need, largest, pools::gpu_ledger::Class::Work)?;
        let mut g = nn_gpu::Graph::new("ai denoise")?;
        let bufs: Vec<wgpu::Buffer> = p.sizes.iter().map(|s| g.buffer(*s)).collect();
        let at = |slot: usize| nn_gpu::View::at(&bufs[p.place[slot].buffer], p.place[slot].offset);
        let mut level = TILE;
        for op in net.ops() {
            match op {
                Op::Conv { input, output, cin, cout, k, wt, bias, leaky } => {
                    if p.place[*input].buffer == p.place[*output].buffer {
                        return Err(GpuError::Failed("ai denoise: a layer reads and writes one buffer".into()));
                    }
                    let s = p.side[*input];
                    let act = leaky.map_or(nn_gpu::Act::None, nn_gpu::Act::Leaky);
                    g.conv(&nn_gpu::Conv { input: at(*input), output: at(*output), h: s, w: s, cin: *cin, cout: *cout, k: *k, weights: wt, bias, act, up: false });
                }
                Op::Up { input, output, cin, cout, wt, bias } => {
                    if p.place[*input].buffer == p.place[*output].buffer {
                        return Err(GpuError::Failed("ai denoise: a layer reads and writes one buffer".into()));
                    }
                    let s = p.side[*input];
                    g.conv(&nn_gpu::Conv { input: at(*input), output: at(*output), h: s, w: s, cin: *cin, cout: *cout, k: 2, weights: wt, bias, act: nn_gpu::Act::None, up: true });
                }
                Op::MaxPool { input, output } => {
                    if p.place[*input].buffer == p.place[*output].buffer {
                        return Err(GpuError::Failed("ai denoise: a layer reads and writes one buffer".into()));
                    }
                    let s = p.side[*output];
                    g.pool(at(*input), at(*output), p.channels[*output], s, s, 2, false);
                }
                // written in place by its inputs
                Op::Concat { .. } => {}
            }
            // one submission per level of the U-net (a few ms of card time each)
            let side = match op {
                Op::Conv { output, .. } | Op::MaxPool { output, .. } | Op::Up { output, .. } | Op::Concat { output, .. } => p.side[*output],
            };
            if side != level {
                g.submit();
                level = side;
            }
        }
        let (_, input, output) = net.slots();
        let (pi, po) = (p.place[input], p.place[output]);
        let model = g.finish(booking)?;
        Ok(AiDenoiseGpu { bytes: model.bytes, input: (bufs[pi.buffer].clone(), pi.offset), output: (bufs[po.buffer].clone(), po.offset), model })
    }

    /// One tile (`3 × TILE × TILE`, planar) through the network.
    pub fn run(&self, x: &[f32]) -> Result<Vec<f32>, GpuError> {
        if x.len() != 3 * TILE * TILE {
            return Err(GpuError::Failed("ai denoise: tile size".into()));
        }
        let mut out = self.model.run(&[(&self.input.0, self.input.1, x)], &[(&self.output.0, self.output.1, 3 * TILE * TILE)])?;
        Ok(out.remove(0))
    }

    /// Measurement: card time of every pass of the last tile.
    #[doc(hidden)]
    pub fn profile(&self) -> Result<Vec<(String, f64)>, GpuError> {
        self.model.profile()
    }
}
