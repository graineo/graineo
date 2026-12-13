//! The joint wavelet denoising ([`crate::foveon_wavelet`]) on the graphics card, the whole stage: the image goes up
//! once, every step runs on the card (clipping at 0, stripes, noise measurement, colour ratios, single pixels, levels,
//! back to RGB, mean restoration), the result comes back once. The noise of a level is measured as on the processor
//! (25 % quantile of |detail| per brightness bin), but from a histogram on the card (8 buckets per octave, linear in the
//! log inside a bucket) instead of an exact selection: the deviations agree within about 1 %.
//!
//! Pipelines on the shared compute device (`pools::gpu_device`), only where "Grafikkarte verwenden" allows it
//! (`pools::gpu_allowed`) and `GRAINEO_FW_GPU=0` is not set (measuring aid). Any error, a cancel or an image larger than
//! the card's buffers: `None`, the processor computes (nothing of a failed run is used). Equality with the processor:
//! tests below (`scripts/gpu-equivalence.sh`, Metal and lavapipe).

use std::sync::atomic::{AtomicBool, Ordering};

use crate::foveon_wavelet::{ModelNoise, Params, LEVELS};

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipes: Vec<(&'static str, wgpu::ComputePipeline)>,
    max_buffer: u64,
    dev: &'static pools::GpuDevice,
    /// buffers of the last run, reused by the next one of the same size (moving a slider runs the stage again)
    pool: pools::BufferPool,
}

static GPU: pools::GpuPath<Gpu> = pools::GpuPath::new("foveon wavelet");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "foveon wavelet", formats: &[pools::WarmFormat::Any], run: || { let _ = gpu(); } };

const ENTRIES: [&str; 22] = [
    "clear_hist", "sample", "quantile", "fill", "floor_of", "grey", "to_ratio", "add_detail", "from_ratio", "count_clipped", "clip_parts", "unclip", "box_bc", "box_cb", "stripe_raw",
    "stripe_fix", "stripe_apply", "speckle", "level", "floor_colour", "keep_first", "restore_diff",
];
const MORE: [&str; 5] = ["block_mean", "restore_apply", "clip_end", "clip_switch", "stripe_agree"];

// layout of the shader's tables and buffers (foveon_wavelet_gpu.wgsl)
const BINS: usize = crate::foveon_wavelet::BINS;
const T_MODEL: usize = 96;
/// first measurement slot (measured table, then capped table, 24 bins each)
const T_SLOTS: usize = T_MODEL + LEVELS * 3;
/// measurements of one run: clipped share, stripes, floor, speckle, the levels, post speckle
const POINTS: usize = 4 + LEVELS + 1;
const TABLE: usize = T_SLOTS + POINTS * 2 * BINS;
const HIST: usize = 27_648;
const OFF: usize = 64;
const WINDOW: usize = 256;
const SAMPLE: usize = 7;
const WG: u32 = 256;

impl Gpu {
    fn new(dev: &'static pools::GpuDevice) -> Result<Gpu, pools::NoDevice> {
        let (device, queue) = (dev.device.clone(), dev.queue.clone());
        let entries: Vec<_> = (0..7u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding == 0 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("foveon wavelet"), entries: &entries });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        // SAFETY (loops of `foveon_wavelet_gpu.wgsl`): bounded by fixed counts (taps, bins, buckets, ≤ 511 window values)
        // or by the image size.
        let module = unsafe { pools::trusted_shader(&device, "foveon wavelet", include_str!("foveon_wavelet_gpu.wgsl")) };
        let pipes = ENTRIES
            .iter()
            .chain(MORE.iter())
            .map(|e| (*e, device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(e), layout: Some(&pl), module: &module, entry_point: Some(e), compilation_options: Default::default(), cache: pools::pipeline_cache() })))
            .collect();
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(pools::NoDevice::Failed(format!("shader not usable: {e}")));
        }
        Ok(Gpu { device, queue, layout, pipes, max_buffer: dev.max_buffer, dev, pool: pools::BufferPool::new() })
    }

    fn pipe(&self, name: &str) -> &wgpu::ComputePipeline {
        &self.pipes.iter().find(|p| p.0 == name).expect("entry point").1
    }
}

fn gpu() -> Option<&'static Gpu> {
    if !pools::gpu_allowed() || std::env::var("GRAINEO_FW_GPU").is_ok_and(|v| v == "0") {
        return None;
    }
    GPU.get(Gpu::new)
}

/// Settings of one dispatch (layout of `Cfg` in the shader).
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Cfg {
    w: u32,
    h: u32,
    step: u32,
    count: u32,
    white: f32,
    k_edge: f32,
    chroma_edges: f32,
    lambda_c: f32,
    lambda_y: f32,
    protect: f32,
    row_threads: u32,
    mode: u32,
    dest: u32,
    level: u32,
    margin: f32,
    aux: f32,
    cap: u32,
    oy: u32,
    i0: u32,
    i1: u32,
    s0: u32,
    total: u32,
    pad: [u32; 2],
}

/// Rows of one band (whole rows of the image): the band `[top, bottom)` goes up, its interior `[i0, i1)` (global rows)
/// is what it contributes – samples of the measurements and rows of the result.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Band {
    top: usize,
    bottom: usize,
    i0: usize,
    i1: usize,
}

/// Rows a band reaches beyond its interior. Everything a band computes wrongly at its own edges (mirroring at the band
/// border instead of the neighbour's rows) travels inwards by at most: clipping box 6, column stripes 2½ windows
/// (640: the window at the edge, the agreement with its neighbouring windows and the interpolation), row stripes 6,
/// speckle 1, levels Σ 2·2^l = 254, post speckle 1, mean restoration ≈ 210 (8-pixel blocks, three box passes of 8
/// blocks, interpolation) – 1118 rows; a multiple of the stripe window keeps the windows of a band those of the whole
/// image.
const OVERLAP: usize = 5 * WINDOW;

/// Bands of at most `rows` rows (the last one up to two windows more) for an image of `h` rows, or `None` when one band is too small to have an interior.
/// Every cut is a multiple of the stripe window that is a window boundary of the whole image (the rest of the image
/// joins the last window there, so the last cut is at most `(h / WINDOW − 1) · WINDOW`).
fn bands(h: usize, rows: usize) -> Option<Vec<Band>> {
    if rows >= h {
        return Some(vec![Band { top: 0, bottom: h, i0: 0, i1: h }]);
    }
    let inner = rows.checked_sub(2 * OVERLAP)? / WINDOW * WINDOW;
    if inner == 0 {
        return None;
    }
    let last_cut = (h / WINDOW).max(1).saturating_sub(1) * WINDOW;
    let cut = |r: usize| if r >= last_cut { h } else { r };
    let mut out = Vec::new();
    let mut i0 = 0;
    while i0 < h {
        let i1 = cut(i0 + inner);
        out.push(Band { top: i0.saturating_sub(OVERLAP), bottom: cut(i1 + OVERLAP), i0, i1 });
        i0 = i1;
    }
    Some(out)
}

/// How a pass of the steps treats the measurements: all of them in place (the whole image in one band), or the bands of
/// a larger image: run up to measurement `k` and only sample it (its tables come after all bands), or run everything
/// with every table known.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Inline,
    UpTo(usize),
    Final,
}

/// What a measurement fills once its samples (or counts) of all bands are in.
#[derive(Clone, Copy)]
enum Finish {
    /// the clipped share: the switch of `unclip`
    Clipped,
    /// noise tables in `slot`; `cap`: also the capped table (`Some(margin)` with the calibration of `level`, `None`
    /// without one: a copy); `then`: the follow-up entry on the measured table (`floor_of`, `keep_first`, `floor_colour`)
    Noise { slot: u32, cap: Option<(u32, Option<f32>)>, then: Option<&'static str> },
}

fn slot(k: usize) -> u32 {
    (T_SLOTS + k * 2 * BINS) as u32
}

/// Records the dispatches of one pass into one encoder.
struct Run<'g> {
    g: &'g Gpu,
    enc: wgpu::CommandEncoder,
    job: pools::gpu_buffers::Job<'g>,
    tab: wgpu::Buffer,
    hist: wgpu::Buffer,
    m: wgpu::Buffer,
    dummy: wgpu::Buffer,
    mode: Mode,
    /// index of the next measurement in this pass
    point: usize,
    /// rows of the band and pixels of the whole image (in every `Cfg`)
    band: Band,
    width: usize,
    total: usize,
    /// measuring aid (`GRAINEO_FW_TIMING=steps`): every phase submitted and waited for on its own, its time printed
    steps: Option<sysdirs::clock::Instant>,
}

impl Run<'_> {
    /// One dispatch of `entry` with `threads` threads (workgroup size `wg`), buffers in the roles a, b, c.
    fn go(&mut self, entry: &str, mut cfg: Cfg, threads: usize, wg: u32, a: &wgpu::Buffer, b: &wgpu::Buffer, c: &wgpu::Buffer) {
        let groups = threads.div_ceil(wg as usize).max(1);
        let x = groups.min(65_535);
        let y = groups.div_ceil(x);
        cfg.count = threads as u32;
        cfg.row_threads = (x as u32) * wg;
        let cfg_b = self.job.filled(&self.g.queue, "fw cfg", bytemuck::bytes_of(&cfg), wgpu::BufferUsages::STORAGE);
        let bind = self.g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.g.layout,
            entries: &[&cfg_b, &self.tab, a, b, c, &self.hist, &self.m].iter().enumerate().map(|(i, buf)| wgpu::BindGroupEntry { binding: i as u32, resource: buf.as_entire_binding() }).collect::<Vec<_>>(),
        });
        let mut pass = self.enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(entry), timestamp_writes: None });
        pass.set_bind_group(0, &bind, &[]);
        pass.set_pipeline(self.g.pipe(entry));
        pass.dispatch_workgroups(x as u32, y as u32, 1);
    }

    /// The settings every dispatch of this band shares.
    fn base(&self, white: f32) -> Cfg {
        let b = self.band;
        Cfg {
            w: self.width as u32,
            h: (b.bottom - b.top) as u32,
            white,
            oy: b.top as u32,
            i0: (b.i0 - b.top) as u32,
            i1: (b.i1 - b.top) as u32,
            total: self.total as u32,
            ..Default::default()
        }
    }

    /// End of a phase: with step timing, submits what is recorded, waits and prints the time since the last mark.
    fn mark(&mut self, phase: &str) {
        let Some(t) = self.steps else { return };
        let enc = std::mem::replace(&mut self.enc, self.g.device.create_command_encoder(&Default::default()));
        let _ = pools::gpu_queue::submit_and_wait(&self.g.device, &self.g.queue, enc.finish(), pools::gpu_stage::PATIENCE, "foveon wavelet");
        eprintln!("foveon wavelet gpu: {phase} {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        self.steps = Some(sysdirs::clock::Instant::now());
    }

    fn clear(&mut self, base: Cfg) {
        let d = self.dummy.clone();
        self.go("clear_hist", base, HIST + 25, WG, &d, &d, &d);
    }

    /// The samples of the band's interior rows: noise of `src` at dilation `step`, or (`step` 0) its clipped values.
    fn sample(&mut self, base: Cfg, src: &wgpu::Buffer, step: u32) {
        let d = self.dummy.clone();
        let b = self.band;
        if step == 0 {
            self.go("count_clipped", base, (b.i1 - b.i0) * self.width, WG, src, &d, &d);
        } else {
            let (s0, s1) = ((b.i0 * self.width).div_ceil(SAMPLE), (b.i1 * self.width).div_ceil(SAMPLE));
            self.go("sample", Cfg { step, s0: s0 as u32, ..base }, s1 - s0, WG, src, &d, &d);
        }
    }

    /// Fills the tables of a measurement whose samples are all in the histogram.
    fn finish(&mut self, base: Cfg, f: Finish) {
        let d = self.dummy.clone();
        match f {
            Finish::Clipped => self.go("clip_switch", base, 1, 1, &d, &d, &d),
            Finish::Noise { slot, cap, then } => {
                self.go("quantile", Cfg { dest: slot, ..base }, BINS, 32, &d, &d, &d);
                let (mode, level, margin) = match cap {
                    None => (0, 0, 0.0),
                    Some((l, Some(mg))) => (1, l, mg),
                    Some((l, None)) => (2, l, 0.0),
                };
                self.go("fill", Cfg { dest: slot, cap: slot + BINS as u32, mode, level, margin, ..base }, BINS, 32, &d, &d, &d);
                if let Some(e) = then {
                    self.go(e, Cfg { dest: slot, ..base }, BINS, 32, &d, &d, &d);
                }
            }
        }
    }

    /// The next measurement of the steps, on `src` (`step` 0: the clipped values). Returns `true` when this pass ends
    /// here (it only samples this measurement for the bands).
    fn measure(&mut self, base: Cfg, src: &wgpu::Buffer, step: u32, f: Finish, pending: &mut Option<Finish>) -> bool {
        let k = self.point;
        self.point += 1;
        match self.mode {
            Mode::Final => false,
            Mode::UpTo(t) if k < t => false,
            Mode::UpTo(_) => {
                self.sample(base, src, step);
                *pending = Some(f);
                true
            }
            Mode::Inline => {
                self.clear(base);
                self.sample(base, src, step);
                self.finish(base, f);
                false
            }
        }
    }
}

/// Buffers of one band (all of the size of the largest band).
struct Bufs {
    img: wgpu::Buffer,
    p: wgpu::Buffer,
    q: wgpu::Buffer,
    r: wgpu::Buffer,
    s1: wgpu::Buffer,
    s2: wgpu::Buffer,
}

/// Records the steps for the band of `run` (its input already in `b.img`) as far as `run.mode` asks. Returns the buffer
/// with the result (complete only when no measurement stopped the pass) and the measurement it stopped at.
fn steps<'a>(run: &mut Run, b: &'a Bufs, white: f32, p: &Params, model: Option<&ModelNoise>, cancel: &AtomicBool) -> Option<(&'a wgpu::Buffer, Option<Finish>)> {
    let base = run.base(white);
    let (w, h) = (run.width, base.h as usize);
    let n = w * h;
    let d = run.dummy.clone();
    let mut pending = None;
    let model_margin = |l: usize| Some((l as u32, model.map(|_| p.model_margin)));
    // 1. clipping at 0: share and mean of zeros in 13 × 13 boxes, shift where clipped
    if p.unclip {
        if run.measure(base, &b.img, 0, Finish::Clipped, &mut pending) {
            return Some((&b.img, pending));
        }
        run.mark("count clipped");
        run.go("clip_parts", base, n, WG, &b.img, &b.p, &b.q);
        run.mark("clip parts");
        for src in [&b.p, &b.q] {
            run.go("box_bc", Cfg { mode: 0, margin: 6.0, aux: 1.0, ..base }, n, WG, &d, src, &b.r);
            run.go("box_cb", Cfg { mode: 1, margin: 6.0, aux: 1.0, ..base }, n, WG, &d, src, &b.r);
        }
        run.mark("boxes");
        run.go("unclip", base, n, WG, &b.img, &b.p, &b.q);
        run.mark("unclip");
    }
    // 2. column and row stripes, with the Y noise of the whole image
    if p.destripe > 0.0 {
        run.go("grey", base, n, WG, &b.img, &b.p, &d);
        let s = slot(run.point);
        if run.measure(base, &b.p, 1, Finish::Noise { slot: s, cap: None, then: None }, &mut pending) {
            return Some((&b.img, pending));
        }
        for pass in 0..2u32 {
            let (len, across) = if pass == 0 { (h, w) } else { (w, h) };
            let count = (len / WINDOW).max(1) * across;
            run.go("stripe_raw", Cfg { dest: pass, cap: s, margin: p.destripe, ..base }, count * WG as usize, WG, &b.img, &d, &d);
            run.go("stripe_fix", Cfg { dest: pass, ..base }, count, WG, &d, &d, &d);
            run.go("stripe_agree", Cfg { dest: pass, ..base }, count, WG, &d, &d, &d);
            run.go("stripe_apply", Cfg { dest: pass, aux: count as f32, cap: s, margin: p.destripe, ..base }, n, WG, &b.img, &d, &d);
            run.mark(if pass == 0 { "stripes (columns)" } else { "stripes (rows)" });
        }
    }
    // 3. brightness floor of the colour ratios, ratios
    run.go("grey", base, n, WG, &b.img, &b.p, &d);
    if run.measure(base, &b.p, 1, Finish::Noise { slot: slot(run.point), cap: None, then: Some("floor_of") }, &mut pending) {
        return Some((&b.img, pending));
    }
    run.go("to_ratio", base, n, WG, &b.img, &b.p, &d);
    let (mut cur, mut other) = (&b.p, &b.q);
    run.mark("ratios");
    // 4. single pixels of the input
    if p.speckle > 0.0 {
        let s = slot(run.point);
        if run.measure(base, cur, 1, Finish::Noise { slot: s, cap: model_margin(0), then: None }, &mut pending) {
            return Some((cur, pending));
        }
        run.go("speckle", Cfg { dest: s + BINS as u32, margin: p.speckle, ..base }, n, WG, &d, cur, other);
        std::mem::swap(&mut cur, &mut other);
        run.mark("speckle");
    }
    // 5. levels; the summed detail in r
    run.enc.clear_buffer(&b.r, 0, None);
    for lvl in 0..LEVELS {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let step = 1u32 << lvl;
        let s = slot(run.point);
        let then = if lvl == 0 { Some("keep_first") } else { None };
        if run.measure(base, cur, step, Finish::Noise { slot: s, cap: model_margin(lvl), then }, &mut pending) {
            return Some((cur, pending));
        }
        let shrink_y = lvl < p.y_levels && p.lambda_y > 0.0;
        let cfg = Cfg {
            step,
            dest: s,
            cap: s + BINS as u32,
            k_edge: 1.0 / (p.edge * p.edge),
            chroma_edges: if lvl < p.colour_edges_from { 0.0 } else { 1.0 },
            lambda_c: p.lambda_c,
            lambda_y: if !shrink_y { 0.0 } else if lvl == 0 { p.lambda_y * p.y0_factor } else { p.lambda_y },
            protect: p.protect,
            ..base
        };
        run.go("level", cfg, n, WG, &b.r, cur, other);
        std::mem::swap(&mut cur, &mut other);
    }
    run.go("add_detail", base, n, WG, &d, cur, &b.r);
    run.mark("levels");
    // 6. single pixels left by the shrinkage
    if p.post_speckle > 0.0 {
        let s = slot(run.point);
        if run.measure(base, cur, 1, Finish::Noise { slot: s, cap: None, then: Some("floor_colour") }, &mut pending) {
            return Some((cur, pending));
        }
        run.go("speckle", Cfg { dest: s, margin: p.post_speckle, ..base }, n, WG, &d, cur, other);
        std::mem::swap(&mut cur, &mut other);
    }
    // 7. back to RGB, colour means of the input restored, clipped at 0
    run.go("from_ratio", base, n, WG, &b.img, cur, &d);
    if p.restore > 0 {
        let fs = 8usize;
        let (sw, sh) = (w.div_ceil(fs), h.div_ceil(fs));
        run.go("restore_diff", base, n, WG, &b.img, cur, &b.r);
        let small = Cfg { w: sw as u32, h: sh as u32, step: fs as u32, level: w as u32, dest: h as u32, ..base };
        run.go("block_mean", small, sw * sh, WG, &b.s1, &d, &b.r);
        let r = (p.restore / fs).max(1) as f32;
        for _ in 0..3 {
            run.go("box_bc", Cfg { mode: 0, margin: r, ..small }, sw * sh, WG, &d, &b.s1, &b.s2);
            run.go("box_cb", Cfg { mode: 1, margin: r, ..small }, sw * sh, WG, &d, &b.s1, &b.s2);
        }
        run.go("restore_apply", Cfg { step: fs as u32, level: sw as u32, dest: sh as u32, ..base }, n, WG, &d, cur, &b.s1);
    }
    run.go("clip_end", base, n, WG, &d, cur, &d);
    run.mark("post speckle, restore");
    Some((cur, None))
}

/// Most rows of one band: every big buffer (input, three working images) below the largest buffer, all of them with
/// the read-back within the card's budget for one job. `GRAINEO_FW_BAND_ROWS` (with `GRAINEO_DATA_DIR`, and in tests)
/// lowers it, to try the bands on small photos.
fn band_rows(g: &Gpu, w: usize, h: usize) -> usize {
    let row = (w * 12) as u64;
    let by_buffer = g.max_buffer / row;
    let job = (pools::gpu_job_pixels() as u64).saturating_mul(pools::GPU_BYTES_PER_PIXEL);
    let by_budget = job.min(g.dev.ledger.budget()) / (row * 5);
    let mut rows = by_buffer.min(by_budget) as usize;
    if let Some(t) = test_band_rows() {
        rows = rows.min(t);
    }
    if rows >= h {
        return h;
    }
    // the last band may take up to two windows more (the rest of the image joins its last window)
    rows.saturating_sub(2 * WINDOW)
}

#[cfg(test)]
static TEST_BAND_ROWS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn test_band_rows() -> Option<usize> {
    #[cfg(test)]
    {
        let t = TEST_BAND_ROWS.load(Ordering::Relaxed);
        if t > 0 {
            return Some(t);
        }
    }
    std::env::var_os("GRAINEO_DATA_DIR")?;
    std::env::var("GRAINEO_FW_BAND_ROWS").ok()?.parse().ok()
}

/// The whole stage on the card for `data` (interleaved RGB, w × h, in place). `None`: the processor computes.
///
/// An image larger than the card's buffers or budget runs in bands of whole rows ([`bands`]): the measurements need
/// statistics of the whole image, so each one is a pass over all bands (the steps before it again, with the tables
/// already known, then only its samples of the band's interior); its tables follow once all bands are in. A last pass
/// runs every step and keeps each band's interior rows. The result is that of the whole image at once (same samples,
/// same tables, every interior row out of reach of the band's edges, see [`OVERLAP`]).
pub(crate) fn denoise(data: &mut [f32], w: usize, h: usize, white: f32, p: &Params, model: Option<&ModelNoise>, cancel: &AtomicBool) -> Option<()> {
    let n = w * h;
    if n < 64 || w < 9 || h < 9 || data.len() != n * 3 {
        return None;
    }
    let g = gpu()?;
    let list = bands(h, band_rows(g, w, h))?;
    // every measurement is a pass over the bands: with much overlap the processor is faster (sd Quattro H, 6192 × 4128,
    // four bands of 1024 interior rows: 6.9 s on the card against 4.6 s on the processor; whole on the card 0.85 s)
    let rows_sum: usize = list.iter().map(|b| b.bottom - b.top).sum();
    if list.len() > 1 && rows_sum * 2 > h * 3 && test_band_rows().is_none() {
        return None;
    }
    let rows = list.iter().map(|b| b.bottom - b.top).max()?;
    let timing = std::env::var_os("GRAINEO_DATA_DIR").is_some() && std::env::var_os("GRAINEO_FW_TIMING").is_some();
    let t0 = sysdirs::clock::Instant::now();
    let _turn = pools::card::turn("foveon wavelet")?;
    let errors_before = pools::gpu_errors();
    let dev = &g.device;
    let rw = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
    let bytes = (w * rows * 12) as u64;
    let pairs = (rows / WINDOW).max(1) * w + (w / WINDOW).max(1) * rows;
    let m_len = OFF + 12 * pairs;
    let (sw, sh) = (w.div_ceil(8), rows.div_ceil(8));
    let mut job = g.pool.job(dev);
    let mut empty = |label: &str, size: u64| job.buffer(label, size.max(16), rw);
    let bufs = Bufs {
        img: empty("fw image", bytes),
        p: empty("fw p", bytes),
        q: empty("fw q", bytes),
        r: empty("fw r", bytes),
        s1: empty("fw small 1", (sw * sh * 12) as u64),
        s2: empty("fw small 2", (sw * sh * 12) as u64),
    };
    let hist = empty("fw hist", ((HIST + 32) * 4) as u64);
    let m = empty("fw scalars", (m_len * 4) as u64);
    let dummy = empty("fw dummy", 16);
    let inner = list.iter().map(|b| b.i1 - b.i0).max()?;
    let read = job.buffer("fw read", (w * inner * 12) as u64, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let mut table = vec![[0f32; 4]; TABLE];
    if let Some(md) = model {
        for l in 0..LEVELS {
            for c in 0..3 {
                table[T_MODEL + l * 3 + c] = [md[l][c][0], md[l][c][1], 0.0, 0.0];
            }
        }
    }
    let tab = job.filled(&g.queue, "fw tables", bytemuck::cast_slice(&table), rw);
    let scope = dev.push_error_scope(wgpu::ErrorFilter::Validation);
    let steps_timing = (timing && std::env::var_os("GRAINEO_FW_TIMING").is_some_and(|v| v == "steps")).then(sysdirs::clock::Instant::now);
    let mut run = Run {
        g,
        enc: dev.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("foveon wavelet") }),
        job,
        tab,
        hist,
        m,
        dummy,
        mode: Mode::Inline,
        point: 0,
        band: list[0],
        width: w,
        total: n,
        steps: steps_timing,
    };
    let upload = |data: &[f32], b: Band| g.queue.write_buffer(&bufs.img, 0, bytemuck::cast_slice(&data[b.top * w * 3..b.bottom * w * 3]));
    let submit = |run: &mut Run| -> Option<()> {
        let enc = std::mem::replace(&mut run.enc, dev.create_command_encoder(&Default::default()));
        let index = pools::gpu_queue::submit(&g.queue, [enc.finish()], "foveon wavelet").ok()?;
        pools::gpu_queue::wait_for(dev, &index, pools::gpu_stage::PATIENCE, "foveon wavelet").ok()
    };
    // the measurements, each a pass over the bands (none with a single band: they run in place)
    if list.len() > 1 {
        let points = usize::from(p.unclip) + usize::from(p.destripe > 0.0) + 1 + usize::from(p.speckle > 0.0) + LEVELS + usize::from(p.post_speckle > 0.0);
        for k in 0..points {
            run.mode = Mode::UpTo(k);
            let mut finish = None;
            for (i, &b) in list.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                run.band = b;
                run.point = 0;
                if i == 0 {
                    let base = run.base(white);
                    run.clear(base);
                }
                upload(data, b);
                let (_, f) = steps(&mut run, &bufs, white, p, model, cancel)?;
                finish = f;
                submit(&mut run)?;
            }
            let f = finish?;
            let base = run.base(white);
            run.finish(base, f);
        }
        run.mode = Mode::Final;
    }
    let single = list.len() == 1;
    let mut out = if single { Vec::new() } else { vec![0f32; data.len()] };
    for &b in &list {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        run.band = b;
        run.point = 0;
        upload(data, b);
        run.mark("upload");
        let (cur, f) = steps(&mut run, &bufs, white, p, model, cancel)?;
        debug_assert!(f.is_none());
        let (from, len) = (((b.i0 - b.top) * w * 12) as u64, ((b.i1 - b.i0) * w * 12) as u64);
        run.enc.copy_buffer_to_buffer(cur, from, &read, 0, len);
        let enc = std::mem::replace(&mut run.enc, dev.create_command_encoder(&Default::default()));
        let index = pools::gpu_queue::submit(&g.queue, [enc.finish()], "foveon wavelet").ok()?;
        let sl = read.slice(..len);
        pools::gpu_queue::map_read(dev, sl, &index, pools::gpu_stage::PATIENCE, "foveon wavelet").ok()?;
        if single {
            // one band: the result stays mapped until the errors are checked, then goes straight into `data`
            break;
        }
        {
            let view = sl.get_mapped_range().ok()?;
            out[b.i0 * w * 3..b.i1 * w * 3].copy_from_slice(bytemuck::cast_slice(&view));
        }
        read.unmap();
        run.mark("download");
    }
    if let Some(e) = pollster::block_on(scope.pop()) {
        eprintln!("foveon wavelet on the GPU failed, the processor computes: {e}");
        return None;
    }
    if cancel.load(Ordering::Relaxed) || pools::gpu_errors() != errors_before {
        return None;
    }
    if single {
        let view = read.slice(..(n * 12) as u64).get_mapped_range().ok()?;
        let res: &[f32] = bytemuck::cast_slice(&view);
        if !res.iter().all(|v| v.is_finite()) {
            return None;
        }
        data.copy_from_slice(res);
        drop(view);
        read.unmap();
        run.mark("download");
    } else {
        if !out.iter().all(|v| v.is_finite()) {
            return None;
        }
        data.copy_from_slice(&out);
    }
    run.job.finish(true);
    if timing {
        eprintln!("foveon wavelet gpu: whole stage {:.0} ms ({} band{})", t0.elapsed().as_secs_f64() * 1e3, list.len(), if list.len() > 1 { "s" } else { "" });
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use crate::foveon_wavelet::{denoise_on, Params};

    /// A synthetic photo with what every step acts on: flat areas and edges, noise mostly along green against red and
    /// blue, a dark corner clipped at 0, column stripes, single bright and dark pixels.
    fn photo(w: usize, h: usize) -> Vec<f32> {
        let mut seed = 99u64;
        let mut rnd = || {
            let mut s = 0f32;
            for _ in 0..4 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s += ((seed >> 40) as f32 / (1u64 << 24) as f32) - 0.5;
            }
            s * 1.732
        };
        let stripes: Vec<f32> = (0..w).map(|_| 0.0).collect::<Vec<_>>().iter().enumerate().map(|(x, _)| ((x * 7919) % 13) as f32 - 6.0).collect();
        let mut data = Vec::with_capacity(w * h * 3);
        for i in 0..w * h {
            let (x, y) = (i % w, i / w);
            let dark = x < w / 4 && y < h / 4;
            let base = if dark { 30.0 } else if x > w / 2 { 9000.0 } else { 2500.0 } + if y > h / 3 { 1500.0 } else { 0.0 };
            let (a, n) = (rnd() * if dark { 40.0 } else { 300.0 }, rnd() * if dark { 30.0 } else { 120.0 });
            let s = 4.0 * stripes[x];
            let mut p = [base - 0.5 * a + n + s, base * 0.8 + a + n + s, base * 0.6 - 0.5 * a + n + s];
            if i % 997 == 0 {
                p = p.map(|v| v * 1.6);
            }
            if i % 1009 == 0 {
                p = p.map(|v| v * 0.5);
            }
            data.extend(p.map(|v| v.max(0.0)));
        }
        data
    }

    /// Card against processor for one set of parameters: the same result up to the histogram quantile of the card
    /// (about 1 % in the noise deviations) and f32 rounding.
    fn same(name: &str, p: Params) {
        if super::gpu().is_none() {
            eprintln!("foveon wavelet gpu equivalence: skipped (no graphics card)");
            return;
        }
        let (w, h) = (600, 520);
        let data = photo(w, h);
        let never = AtomicBool::new(false);
        let mut cpu = data.clone();
        denoise_on(&mut cpu, w, h, 32766.0, &p, None, &never, false).unwrap();
        let mut card = data;
        assert!(super::denoise(&mut card, w, h, 32766.0, &p, None, &never).is_some(), "{name}: computed on the card");
        let mut rel: Vec<f32> = cpu.iter().zip(&card).map(|(a, b)| (a - b).abs() / (a.abs() + 100.0)).collect();
        rel.sort_by(f32::total_cmp);
        let p99 = rel[rel.len() * 99 / 100];
        let p999 = rel[rel.len() * 999 / 1000];
        let mean_c: f32 = cpu.iter().sum::<f32>() / cpu.len() as f32;
        let mean_g: f32 = card.iter().sum::<f32>() / card.len() as f32;
        eprintln!("foveon wavelet gpu {name}: p99 {p99:.2e} p99.9 {p999:.2e} means {mean_c:.2} / {mean_g:.2}");
        assert!(p99 < 0.01 && p999 < 0.05, "{name}: p99 {p99} p99.9 {p999}");
        assert!((mean_c - mean_g).abs() < 0.002 * mean_c, "{name}: means {mean_c} {mean_g}");
    }

    fn only() -> Params {
        Params { lambda_c: 0.0, lambda_y: 0.0, speckle: 0.0, post_speckle: 0.0, destripe: 0.0, unclip: false, restore: 0, ..Params::for_strengths(50, 40, None) }
    }

    #[test]
    fn gpu_equivalence_all_steps() {
        same("all", Params { destripe: 0.35, post_speckle: 6.0, ..Params::for_strengths(50, 40, None) });
    }

    #[test]
    fn gpu_equivalence_levels() {
        let base = Params::for_strengths(50, 40, None);
        same("levels", Params { lambda_c: base.lambda_c, lambda_y: base.lambda_y, ..only() });
    }

    #[test]
    fn gpu_equivalence_quattro() {
        same("quattro", Params::for_strengths(50, 20, Some(crate::foveon_noise_model::Family::DpQuattro)));
    }

    #[test]
    fn gpu_equivalence_unclip() {
        same("unclip", Params { unclip: true, ..only() });
    }

    #[test]
    fn gpu_equivalence_stripes() {
        same("stripes", Params { destripe: 0.35, ..only() });
    }

    #[test]
    fn gpu_equivalence_speckles() {
        same("speckles", Params { speckle: 2.0, post_speckle: 6.0, ..only() });
    }

    #[test]
    fn gpu_equivalence_restore() {
        let base = Params::for_strengths(50, 40, None);
        same("restore", Params { lambda_c: base.lambda_c, restore: 64, ..only() });
    }

    #[test]
    fn bands_cover_the_image_on_window_boundaries() {
        use super::{bands, OVERLAP, WINDOW};
        assert_eq!(bands(1000, 1000).unwrap().len(), 1);
        assert!(bands(10_000, 2 * OVERLAP + 100).is_none(), "no interior");
        for (h, rows) in [(3600, 2 * OVERLAP + 512), (6000, 2 * OVERLAP + 700), (3200, 2 * OVERLAP + 256), (8768, 4000)] {
            let list = bands(h, rows).unwrap();
            assert!(list.len() > 1);
            let last_cut = (h / WINDOW - 1) * WINDOW;
            let mut next = 0;
            for b in &list {
                assert_eq!(b.i0, next, "interiors follow each other");
                assert!(b.top <= b.i0 && b.i1 <= b.bottom && b.bottom - b.top <= rows + 2 * WINDOW);
                for cut in [b.top, b.bottom, b.i0, b.i1] {
                    assert!(cut == h || (cut % WINDOW == 0 && cut <= last_cut), "{h} {rows}: cut {cut}");
                }
                assert!(b.i0 - b.top >= OVERLAP.min(b.i0) && b.bottom - b.i1 >= OVERLAP.min(h - b.i1));
                next = b.i1;
            }
            assert_eq!(next, h);
        }
    }

    /// A photo in bands (forced small limit) gives what the whole photo at once gives on the card.
    #[test]
    fn gpu_equivalence_bands() {
        if super::gpu().is_none() {
            eprintln!("foveon wavelet gpu bands: skipped (no graphics card)");
            return;
        }
        let (w, h) = (320, 3600);
        let data = photo(w, h);
        let never = AtomicBool::new(false);
        let p = Params { destripe: 0.35, post_speckle: 6.0, ..Params::for_strengths(50, 40, None) };
        let mut whole = data.clone();
        denoise_on(&mut whole, w, h, 32766.0, &p, None, &never, true).unwrap();
        super::TEST_BAND_ROWS.store(2 * super::OVERLAP + 1024, std::sync::atomic::Ordering::Relaxed);
        let mut banded = data.clone();
        let ok = super::denoise(&mut banded, w, h, 32766.0, &p, None, &never);
        super::TEST_BAND_ROWS.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(ok.is_some(), "bands computed on the card");
        let worst = whole.iter().zip(&banded).map(|(a, b)| (a - b).abs() / (a.abs() + 100.0)).fold(0f32, f32::max);
        let differ = whole.iter().zip(&banded).filter(|(a, b)| a != b).count();
        eprintln!("foveon wavelet gpu bands: {differ} of {} values differ, largest relative {worst:.2e}", whole.len());
        assert!(worst < 1e-5, "bands differ from the whole image: {worst}");
        let mut cpu = data;
        denoise_on(&mut cpu, w, h, 32766.0, &p, None, &never, false).unwrap();
        let mut rel: Vec<f32> = cpu.iter().zip(&banded).map(|(a, b)| (a - b).abs() / (a.abs() + 100.0)).collect();
        rel.sort_by(f32::total_cmp);
        assert!(rel[rel.len() * 99 / 100] < 0.01 && rel[rel.len() * 999 / 1000] < 0.05);
    }
}
