//! Full resolution on the GPU (wgpu/WGSL): noise reduction, base sharpening and lens correction –
//! the most expensive steps after demosaicing (together ≈ 2 s at 24 MP on the CPU). The image goes
//! up once and back once; everything in between stays on the GPU.
//!
//! The CPU version in `crates/raw` remains the reference (tests: [`compare`]). Without a GPU – or with
//! `GRAINEO_GPU=0` – the CPU computes automatically. Not used for the Sigma path (SPP hashes untouched).

use pools::compute_path;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};


pub mod false_color;
pub mod rcd;
pub mod xtrans;

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipelines: Mutex<HashMap<&'static str, wgpu::ComputePipeline>>,
    module_main: wgpu::ShaderModule,
    module_output: wgpu::ShaderModule,
    module_xtrans: wgpu::ShaderModule,
    module_rcd: wgpu::ShaderModule,
    pub name: String,
    max_buffer: u64,
    /// unified memory (Apple Silicon): write and read image buffers directly
    direct: bool,
    /// timestamp queries available (profiling per kernel)
    timestamps: bool,
}

static GPU: pools::GpuPath<Gpu> = pools::GpuPath::new("rawdev");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub static WARM: pools::Warm = pools::Warm { label: "rawdev", formats: &[pools::WarmFormat::Mosaic], run: || warm_up() };

/// The GPU, if present and allowed (`GRAINEO_GPU=0` disables it).
pub fn gpu() -> Option<&'static Gpu> {
    // setting "Grafikkarte verwenden" (and `GRAINEO_GPU=0`): processor path
    if !pools::gpu_allowed() {
        return None;
    }
    if pools::gpu_timing::enabled() {
        STAGE_TIMING.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    GPU.get(Gpu::new)
}

/// For tests: the GPU, `None` (skip) without a card or with GPU computing switched off; shaders that do not build
/// panic instead of skipping the comparison.
pub fn gpu_for_test() -> Option<&'static Gpu> {
    if !pools::gpu_allowed() {
        return None;
    }
    GPU.for_test(Gpu::new)
}

/// The main shader: `gpu.wgsl` with the shared lens kernels (`raw::lens::GRID_WGSL`) appended.
/// The output stage: its own kernels plus the tone equalizer shared with the Sigma output stage.
static OUT_WGSL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{}\n{}", include_str!("gpu_out.wgsl"), [develop::tone_eq::GPU_WGSL, develop::fog::GPU_WGSL].join("\n")));
static MAIN_WGSL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{}\n{}", include_str!("gpu.wgsl"), raw::lens::GRID_WGSL));

/// Names of the compute entry points (`@compute … fn name(`) of a shader.
fn entry_points(source: &'static str) -> impl Iterator<Item = &'static str> {
    source.split("@compute").skip(1).filter_map(|t| {
        let t = &t[t.find("fn ")? + 3..];
        Some(t[..t.find('(')?].trim())
    })
}

impl Gpu {
    /// Shaders and pipelines on the shared compute device (`pools::gpu_device`); a shader the driver rejects is a
    /// setup failure (the CPU computes, tests fail).
    fn new(dev: &'static pools::GpuDevice) -> Result<Gpu, pools::NoDevice> {
        let (device, queue) = (dev.device.clone(), dev.queue.clone());
        let timestamps = device.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let direct = dev.direct_mapping();

        // SAFETY (loops of the four files, audited December 2026; `gpu_rcd.wgsl` only has constant bounds): constant bounds (`< 3`, `< 4`, `−2 ≤ t ≤ 2`,
        // `−1 ≤ d ≤ 1`, radius 1 or 2), counting loops `t < n`/`x < x1` with step 1, and inclusive bounds built from
        // invocation indices and image sizes clamped with `min(…, h − 1)` – none can wrap or run forever.
        let (module_main, module_output, module_xtrans, module_rcd) = unsafe {
            (
                pools::trusted_shader(&device, "rawdev", &MAIN_WGSL),
                pools::trusted_shader(&device, "rawdev-ausgabe", &OUT_WGSL),
                pools::trusted_shader(&device, "rawdev-xtrans", include_str!("gpu_xtrans.wgsl")),
                pools::trusted_shader(&device, "rawdev-rcd", include_str!("gpu_rcd.wgsl")),
            )
        };
        let entry = |binding: u32, read_only_flag: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: read_only_flag }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let entries: Vec<_> = (0..7).map(|i| entry(i, i == 0)).collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("rawdev"), entries: &entries });
        let max_buffer = dev.max_buffer;
        let name = dev.info.name.clone();
        let gpu = Gpu { device, queue, layout, pipelines: Mutex::new(HashMap::new()), module_main, module_output, module_xtrans, module_rcd, name, max_buffer, direct, timestamps };
        // Compile all shaders right here: if one fails (e.g. in the driver's compiler), the CPU computes –
        // instead of crashing later in the middle of developing with a validation error.
        let scope = pools::gpu_scope::ErrorScope::open(&gpu.device);
        for e in entry_points(&MAIN_WGSL).chain(entry_points(&OUT_WGSL)).chain(entry_points(include_str!("gpu_xtrans.wgsl"))).chain(entry_points(include_str!("gpu_rcd.wgsl"))) {
            gpu.pipeline(e);
        }
        if let Some(f) = scope.pop() {
            return Err(pools::NoDevice::Failed(format!("shaders not usable ({}): {f}", gpu.name)));
        }
        Ok(gpu)
    }

    fn pipeline(&self, entry: &'static str) -> wgpu::ComputePipeline {
        let mut m = self.pipelines.lock().unwrap();
        if let Some(p) = m.get(entry) {
            return p.clone();
        }
        let pl = self.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&self.layout)], immediate_size: 0 });
        let p = self.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&pl),
            module: if entry.starts_with("aus_") {
                &self.module_output
            } else if entry.starts_with("xt_") {
                &self.module_xtrans
            } else if entry.starts_with("rcd_") {
                &self.module_rcd
            } else {
                &self.module_main
            },
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: pools::pipeline_cache(),
        });
        m.insert(entry, p.clone());
        p
    }

    fn buffer(&self, n: usize) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (n.max(1) * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Image buffer: with unified memory directly writable and readable (no copy via staging buffers).
    fn image_buffer(&self, data: Option<&[f32]>, n: usize) -> wgpu::Buffer {
        if !self.direct {
            return match data {
                Some(d) => self.buffer_with(d),
                None => self.buffer(n),
            };
        }
        let b = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("image"),
            size: (n.max(1) * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: data.is_some(),
        });
        if let Some(d) = data {
            // out of memory or a lost device: counted as a GPU error, the job computes on the processor (no panic)
            match b.slice(..).get_mapped_range_mut() {
                Ok(mut m) => m.copy_from_slice(bytemuck::cast_slice(d)),
                Err(e) => {
                    pools::gpu_error("rawdev", &format!("image buffer: {e:?}"));
                    return b;
                }
            }
            b.unmap();
        }
        b
    }

    /// Buffer with 16-bit values, two per word (as the output buffer of [`output_kernels`]); the last word is padded with 0.
    fn packed_u16_buffer(&self, data: &[u16]) -> wgpu::Buffer {
        let words = data.len().div_ceil(2).max(1);
        let usage = if self.direct {
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST
        } else {
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST
        };
        let b = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("image u16"), size: (words * 4) as u64, usage, mapped_at_creation: true });
        {
            let Ok(mut m) = b.slice(..).get_mapped_range_mut() else {
                pools::gpu_error("rawdev", "image buffer u16 could not be mapped");
                return b;
            };
            let bytes: &[u8] = bytemuck::cast_slice(data);
            m.slice(..bytes.len()).copy_from_slice(bytes); // the padding stays 0 (mapped at creation = zeroed)
        }
        b.unmap();
        b
    }

    fn buffer_with(&self, data: &[f32]) -> wgpu::Buffer {
        pools::buffer_init(&self.device, None, bytemuck::cast_slice(if data.is_empty() { &[0f32] } else { data }), wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST)
    }
}

/// One graphics adapter of this computer (performance report).
#[derive(Clone, Debug)]
pub struct AdapterSummary {
    pub name: String,
    /// "Metal", "Vulkan", "Dx12", "Gl"
    pub backend: String,
    /// "IntegratedGpu", "DiscreteGpu", "VirtualGpu", "Cpu" (software renderer), "Other"
    pub device_type: String,
    pub driver: String,
    pub driver_info: String,
}

/// All graphics adapters wgpu finds on any backend (a fresh instance; does not open a device). For the
/// performance report only: costs a few hundred milliseconds on some systems.
pub fn adapters() -> Vec<AdapterSummary> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(desc);
    pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()))
        .into_iter()
        .map(|a| {
            let i = a.get_info();
            AdapterSummary { name: i.name, backend: format!("{:?}", i.backend), device_type: format!("{:?}", i.device_type), driver: i.driver, driver_info: i.driver_info }
        })
        .collect()
}

/// Name of the adapter the development uses, if one is open already (never opens one).
pub fn adapter_in_use() -> Option<String> {
    GPU.ready().map(|g| g.name.clone())
}

/// Largest storage buffer (bytes) a kernel can bind.
pub fn max_buffer() -> Option<u64> {
    gpu().map(|g| g.max_buffer)
}

/// Open the GPU and compile all kernels (in the background at startup; otherwise the first image
/// at full resolution costs 1–2 s more).
pub fn warm_up() {
    if let Some(g) = gpu() {
        for k in ["yuv_vor", "yuv_rueck", "nr_y_ref", "filt_h", "filt_v", "nr_v_detail", "nr_v_schrumpfen", "addieren", "umlegen", "gauss_h", "gauss_v", "luminanz", "teilen", "mal_begrenzt", "schaerfen", "vignette", "geometrie", "zuschneiden", "aus_mask_summe", "aus_box_h", "aus_box_v", "aus_pixel", "aus_szene", "aus_pixel_teq", "aus_szene_teq", "aus_bb_klein", "aus_bb_box_h", "aus_bb_box_v", "aus_bb_ab", "aus_bb_basis", "xt_fuellen", "xt_gminmax", "xt_gruen", "xt_gruen2_a", "xt_gruen2_b", "xt_rb1", "xt_rb2", "xt_g22", "xt_kopie", "xt_drv", "xt_homo", "xt_h5", "xt_v5", "xt_fertig", "aus_fc_yuv", "aus_fc_median"] {
            let _ = g.pipeline(k);
        }
    }
}

/// A job: many kernels in sequence in one command buffer.
struct Run<'a> {
    /// the card's turn for this job (`pools::card`); `None` when the wait ran out (the job runs beside the other)
    _turn: Option<pools::card::Turn>,
    g: &'a Gpu,
    enc: wgpu::CommandEncoder,
    w: usize,
    h: usize,
    empty: wgpu::Buffer,
    params: Vec<wgpu::Buffer>,
    /// Start of the running stage (measurement with `GRAINEO_GPU_STAGES=1`)
    started: sysdirs::clock::Instant,
    /// Timestamps per kernel (`GRAINEO_GPU_PROFILE=1`, if the GPU supports it)
    timestamp_qs: Option<wgpu::QuerySet>,
    timer_names: Vec<&'static str>,
    /// one open compute pass for many kernels in a row (saves ≈ 1 ms of pass switching per kernel)
    cpass: Option<wgpu::ComputePass<'static>>,
    /// GPU errors caught before the job ([`pools::gpu_errors`]); one more at the end = discard the result
    errors_before: u64,
    /// work recorded since the last submit, in invocations (x·y·z of each dispatch), see [`chunk_limit`]
    pending_work: u64,
    /// longest wait for one submitted chunk in this job (log line with `GRAINEO_LOG`)
    longest_chunk: std::time::Duration,
}

/// Card time per invocation of this path, learnt from its slices: a submit holds about `pools::gpu_budget::SLICE`
/// of card time (never more than [`chunk_limit`]), so a job of higher purpose waits at most that long.
static PACER: pools::gpu_budget::SlicePacer = pools::gpu_budget::SlicePacer::new();

/// Work per submit before the job hands its command buffer to the GPU and waits for it, in invocations (default
/// 48 M ≈ two kernels over a 24-MP image).
///
/// Why: a Windows tester's laptop (GeForce GTX 1050, 1.7.0) lost its graphics device with
/// `DXGI_ERROR_DEVICE_HUNG` right after "full resolution ahead … ready in 27s" on a finished 24-MP JPEG: the whole
/// detail stage (noise reduction: ≈ 60 kernels over the full image, ≈ 1 GB of buffers) went to the GPU as one
/// command buffer. Windows resets the driver when one GPU packet runs longer than ≈ 2 s (TDR), and a slow or
/// memory-starved card gets there, taking the window's device down with it. In chunks, every submit stays short
/// (a 24-MP kernel is ≈ 10–40 ms on such a card) and the display's work gets its turn between them.
/// `GRAINEO_GPU_CHUNK_MPX=<n>` sets the limit in millions (0 = one submit per job, the old behaviour; measurements).
fn chunk_limit() -> u64 {
    static L: OnceLock<u64> = OnceLock::new();
    *L.get_or_init(|| parse_chunk_limit(std::env::var("GRAINEO_GPU_CHUNK_MPX").ok().as_deref()))
}

/// Limit from the variable's value (`None`/unreadable: default; 0: off = `u64::MAX`).
fn parse_chunk_limit(v: Option<&str>) -> u64 {
    match v.and_then(|v| v.trim().parse::<f64>().ok()) {
        Some(m) if m <= 0.0 => u64::MAX,
        Some(m) => ((m * 1e6) as u64).max(1),
        None => 48_000_000,
    }
}

/// This many kernels per job are recorded when profiling.
const MAX_TIMESTAMPS: usize = 1024;

/// `GRAINEO_GPU_STAGES=1`: submit and wait after each stage so that the time per stage can be measured
/// (the total time rises slightly; for measurements only).
fn stage_timing() -> bool {
    STAGE_TIMING.load(std::sync::atomic::Ordering::Relaxed)
}

fn profiling() -> bool {
    static P: OnceLock<bool> = OnceLock::new();
    *P.get_or_init(|| std::env::var("GRAINEO_GPU_PROFILE").as_deref() == Ok("1"))
}

static STAGE_TIMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Switch stage timing on/off (measurements; default off or `GRAINEO_GPU_STAGES=1`).
pub fn set_stage_timing(on: bool) {
    STAGE_TIMING.store(on, std::sync::atomic::Ordering::Relaxed);
}

impl<'a> Run<'a> {
    fn new(g: &'a Gpu, w: usize, h: usize) -> Self {
        let enc = g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("rawdev") });
        let timestamp_qs = (profiling() && g.timestamps).then(|| g.device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("time"), ty: wgpu::QueryType::Timestamp, count: (2 * MAX_TIMESTAMPS) as u32 }));
        let errors_before = pools::gpu_errors();
        let _turn = pools::card::turn("rawdev");
        Run { _turn, g, enc, w, h, empty: g.buffer(1), params: Vec::new(), started: sysdirs::clock::Instant::now(), timestamp_qs, timer_names: Vec::new(), cpass: None, errors_before, pending_work: 0, longest_chunk: std::time::Duration::ZERO }
    }

    /// Kernel `name` with parameters (p[0..2] = width, height are set) on buffers a…f.
    fn dispatch(&mut self, name: &'static str, extra: &[(usize, f32)], bufs: &[&wgpu::Buffer]) {
        self.dispatch_dim(name, (self.w, self.h), extra, bufs);
    }

    /// Kernel with a finished parameter vector and its own work size (x, y, z).
    fn dispatch_p(&mut self, name: &'static str, p: &[f32], (dx, dy, dz): (usize, usize, usize), bufs: &[&wgpu::Buffer]) {
        // workgroup size: X-Trans kernels 32×8 (wide, contiguous rows), the others 16×16
        let (wgx, wgy) = if name.starts_with("xt_") { (32, 8) } else { (16, 16) };
        let pb = self.g.buffer_with(p);
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: pb.as_entire_binding() }];
        for i in 0..6 {
            let b = bufs.get(i).copied().unwrap_or(&self.empty);
            entries.push(wgpu::BindGroupEntry { binding: i as u32 + 1, resource: b.as_entire_binding() });
        }
        let bg = self.g.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.g.layout, entries: &entries });
        let pl = self.g.pipeline(name);
        // measurement per kernel (`GRAINEO_GPU_PROFILE=1`): GPU timestamps at the start and end of the pass
        let tw = self.timestamp_qs.as_ref().filter(|_| self.timer_names.len() < MAX_TIMESTAMPS).map(|qs| {
            let k = self.timer_names.len() as u32;
            wgpu::ComputePassTimestampWrites { query_set: qs, beginning_of_pass_write_index: Some(2 * k), end_of_pass_write_index: Some(2 * k + 1) }
        });
        let timed = tw.is_some();
        if timed {
            // measurement: one separate pass with timestamps per kernel
            self.cpass = None;
            let mut pass = self.enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(name), timestamp_writes: tw });
            pass.set_pipeline(&pl);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(dx.div_ceil(wgx) as u32, dy.div_ceil(wgy) as u32, dz.max(1) as u32);
            drop(pass);
            self.timer_names.push(name);
        } else {
            if self.cpass.is_none() && std::env::var_os("GRAINEO_GPU_SINGLE").is_none() {
                self.cpass = Some(self.enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("rawdev"), timestamp_writes: None }).forget_lifetime());
            }
            match self.cpass.as_mut() {
                Some(pass) => {
                    pass.set_pipeline(&pl);
                    pass.set_bind_group(0, &bg, &[]);
                    pass.dispatch_workgroups(dx.div_ceil(wgx) as u32, dy.div_ceil(wgy) as u32, dz.max(1) as u32);
                }
                None => {
                    // fallback (`GRAINEO_GPU_SINGLE=1`): one pass per kernel
                    let mut pass = self.enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(name), timestamp_writes: None });
                    pass.set_pipeline(&pl);
                    pass.set_bind_group(0, &bg, &[]);
                    pass.dispatch_workgroups(dx.div_ceil(wgx) as u32, dy.div_ceil(wgy) as u32, dz.max(1) as u32);
                }
            }
        }
        self.params.push(pb);
        self.pending_work += (dx * dy * dz.max(1)) as u64;
        // (not while profiling: the timestamps of one job are resolved from one encoder at the end)
        let limit = PACER.units_per_slice().map_or(chunk_limit(), |u| u.min(chunk_limit()));
        if self.pending_work >= limit && self.timestamp_qs.is_none() {
            self.flush();
        }
    }

    /// Submit what is recorded so far and wait for it; the job continues with a new command buffer (buffers stay on
    /// the GPU). Keeps every submit short (see [`chunk_limit`]).
    fn flush(&mut self) {
        self.end_pass();
        let new = self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("rawdev") });
        let prev = std::mem::replace(&mut self.enc, new);
        let t = sysdirs::clock::Instant::now();
        if pools::gpu_queue::submit_and_wait(&self.g.device, &self.g.queue, prev.finish(), pools::gpu_stage::PATIENCE, "rawdev").is_ok() {
            PACER.learn(self.pending_work, t.elapsed());
        }
        self.longest_chunk = self.longest_chunk.max(t.elapsed());
        self.pending_work = 0;
        // between two slices: a job of higher purpose (the slider of the photo on screen while this one computes
        // ahead) gets the card first (`pools::card`)
        let _ = pools::card::between_slices();
    }

    /// End the open pass (before any other work on the command encoder).
    fn end_pass(&mut self) {
        self.cpass = None;
    }

    /// Fill a buffer with 0 (between two kernels).
    fn clear(&mut self, b: &wgpu::Buffer, bytes: u64) {
        self.end_pass();
        self.enc.clear_buffer(b, 0, Some(bytes));
    }

    /// Write the timestamp results (GPU time per kernel) into the collector; call before submitting.
    fn resolve_timestamps(&mut self) -> Option<(wgpu::Buffer, usize)> {
        self.end_pass();
        let qs = self.timestamp_qs.as_ref()?;
        let n = self.timer_names.len();
        if n == 0 {
            return None;
        }
        let large = (2 * n * 8) as u64;
        let res = self.g.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: large, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let readback = self.g.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: large, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        self.enc.resolve_query_set(qs, 0..(2 * n) as u32, &res, 0);
        self.enc.copy_buffer_to_buffer(&res, 0, &readback, 0, large);
        Some((readback, n))
    }

    /// After waiting: fetch the times from the readback buffer.
    fn read_timestamps(g: &Gpu, names: &[&'static str], readback: wgpu::Buffer, n: usize, index: &wgpu::SubmissionIndex) {
        let sl = readback.slice(..);
        if pools::gpu_queue::map_read(&g.device, sl, index, pools::gpu_stage::PATIENCE, "rawdev timestamps").is_err() {
            return;
        }
        let Ok(data) = sl.get_mapped_range() else { return };
        let t: &[u64] = bytemuck::cast_slice(&data);
        let period = g.queue.get_timestamp_period() as f64; // ns per tick
        for k in 0..n {
            let (a, b) = (t[2 * k], t[2 * k + 1]);
            let ns = b.saturating_sub(a) as f64 * period;
            crate::timings::lap(&format!("kern {}", names[k]), std::time::Duration::from_nanos(ns as u64));
        }
        drop(data);
        readback.unmap();
    }

    /// Like [`Run::dispatch`], but with its own work size (e.g. the small grid of the luminance map).
    fn dispatch_dim(&mut self, name: &'static str, (dw, dh): (usize, usize), extra: &[(usize, f32)], bufs: &[&wgpu::Buffer]) {
        let mut p = vec![0f32; 100];
        p[0] = dw as f32;
        p[1] = dh as f32;
        for &(i, v) in extra {
            p[i] = v;
        }
        self.dispatch_p(name, &p, (dw, dh, 1), bufs);
    }

    /// Stage boundary for measurements: submit, wait, record time (only with `GRAINEO_GPU_STAGES=1`).
    fn stage_boundary(&mut self, name: &'static str) {
        if !stage_timing() {
            return;
        }
        self.end_pass();
        let new = self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("rawdev") });
        let prev = std::mem::replace(&mut self.enc, new);
        let _ = pools::gpu_queue::submit_and_wait(&self.g.device, &self.g.queue, prev.finish(), pools::gpu_stage::PATIENCE, "rawdev");
        crate::timings::lap(name, self.started.elapsed());
        self.started = sysdirs::clock::Instant::now();
    }

    /// Submit what is recorded so far, wait and read back the first `n` values of `buf`; the job continues with a
    /// new command buffer (buffers stay on the GPU). For small intermediate results the CPU needs mid-job.
    /// `None`: the GPU did not deliver (device lost, out of memory) – the caller falls back to the CPU.
    fn read_back(&mut self, buf: &wgpu::Buffer, n: usize) -> Option<Vec<f32>> {
        self.end_pass();
        let bytes = (n.max(1) * 4) as u64;
        let readback = self.g.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let new = self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("rawdev") });
        let mut prev = std::mem::replace(&mut self.enc, new);
        prev.copy_buffer_to_buffer(buf, 0, &readback, 0, bytes);
        let index = self.g.queue.submit([prev.finish()])?;
        let sl = readback.slice(..);
        pools::gpu_queue::map_read(&self.g.device, sl, &index, pools::gpu_stage::PATIENCE, "rawdev").ok()?;
        // a GPU error during the job (caught instead of a panic): the result is not trustworthy
        if pools::gpu_errors() != self.errors_before {
            return None;
        }
        let data = sl.get_mapped_range().ok()?;
        let v: Vec<f32> = bytemuck::cast_slice::<u8, f32>(&data).get(..n)?.to_vec();
        drop(data);
        readback.unmap();
        Some(v)
    }

    /// Submit and read back the buffer `rgb` (3·w·h).
    fn finish_rgb(mut self, rgb: &wgpu::Buffer) -> Option<Vec<[f32; 3]>> {
        let n = self.w * self.h * 3;
        let log = std::env::var_os("GRAINEO_LOG").is_some();
        let t = sysdirs::clock::Instant::now();
        let zt = self.resolve_timestamps();
        let index = self.g.queue.submit([self.enc.finish()])?;
        let _ = pools::gpu_queue::wait_for(&self.g.device, &index, pools::gpu_stage::PATIENCE, "rawdev");
        if log {
            eprintln!("gpu: longest submit {:.0?} (last {:.0?})", self.longest_chunk.max(t.elapsed()), t.elapsed());
        }
        if let Some((l, n)) = zt {
            Run::read_timestamps(self.g, &self.timer_names, l, n, &index);
        }
        if !stage_timing() {
            crate::timings::lap("GPU Rechnen (Detail, ein Auftrag)", self.started.elapsed());
        }
        if log {
            eprintln!("gpu: compute {:.0?}", t.elapsed());
        }
        let t = sysdirs::clock::Instant::now();
        let readback = self.g.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (n * 4) as u64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut enc = self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback") });
        enc.copy_buffer_to_buffer(rgb, 0, &readback, 0, (n * 4) as u64);
        let index = self.g.queue.submit([enc.finish()])?;
        let sl = readback.slice(..);
        pools::gpu_queue::map_read(&self.g.device, sl, &index, pools::gpu_stage::PATIENCE, "rawdev").ok()?;
        // a GPU error during the job (caught instead of a panic): the result is not trustworthy
        if pools::gpu_errors() != self.errors_before {
            return None;
        }
        if log {
            eprintln!("gpu: copy back {:.0?}", t.elapsed());
        }
        let t = sysdirs::clock::Instant::now();
        let data = sl.get_mapped_range().ok()?;
        let out: Vec<[f32; 3]> = bytemuck::cast_slice::<u8, [f32; 3]>(&data).to_vec();
        drop(data);
        readback.unmap();
        if log {
            eprintln!("gpu: read out {:.0?}", t.elapsed());
        }
        Some(out)
    }
}

impl Run<'_> {
    /// Submit and read back the 16-bit output buffer (two values per word) as 3·n u16.
    fn finish_u16(self, out: &wgpu::Buffer, n: usize) -> Option<Vec<u16>> {
        let v = self.finish_words(out, (n * 3).div_ceil(2))?;
        Some(bytemuck::cast_slice::<u32, u16>(&v)[..n * 3].to_vec())
    }

    /// Submit and read back the output: 16-bit encoded, or the scene (f32, three per pixel) for the film; with `keep`
    /// it stays on the card.
    fn finish_out(self, out: &wgpu::Buffer, n: usize, kind: OutKind, keep: bool) -> Option<Developed> {
        if keep {
            let (w, h) = (self.w, self.h);
            let format = if kind == OutKind::Encoded { pools::GpuFormat::U16 } else { pools::GpuFormat::F32 };
            return self.finish_card(out, w, h, format).map(Developed::Card);
        }
        let floats = |v: Vec<u32>| v.into_iter().map(f32::from_bits).collect();
        match kind {
            OutKind::Encoded => Some(Developed::Encoded(self.finish_u16(out, n)?)),
            OutKind::Scene => Some(Developed::Scene(floats(self.finish_words(out, n * 3)?))),
            OutKind::Wide => Some(Developed::Wide(floats(self.finish_words(out, n * 3)?))),
        }
    }

    /// Submit and wait without reading back: the output `out` of a `w` × `h` job (16-bit packed or extended floats, as
    /// `format` says) stays on the card as a [`pools::GpuImage`] (same device as the look chain, `pools::shared_gpu`).
    /// `None` after a GPU error during the job.
    fn finish_card(mut self, out: &wgpu::Buffer, w: usize, h: usize, format: pools::GpuFormat) -> Option<pools::GpuImage> {
        let zt = self.resolve_timestamps();
        let index = self.g.queue.submit([self.enc.finish()])?;
        let _ = pools::gpu_queue::wait_for(&self.g.device, &index, pools::gpu_stage::PATIENCE, "rawdev");
        if let Some((l, n)) = zt {
            Run::read_timestamps(self.g, &self.timer_names, l, n, &index);
        }
        if !stage_timing() {
            crate::timings::lap("GPU Rechnen (Detail + Ausgabe, ein Auftrag)", self.started.elapsed());
        }
        if pools::gpu_errors() != self.errors_before {
            return None;
        }
        Some(pools::GpuImage { buffer: out.clone(), width: w as u32, height: h as u32, channels: 3, format, key: 0, booking: None })
    }

    /// Submit and read back the first `words` 32-bit words of `out`.
    fn finish_words(mut self, out: &wgpu::Buffer, words: usize) -> Option<Vec<u32>> {
        let log = std::env::var_os("GRAINEO_LOG").is_some();
        let t = sysdirs::clock::Instant::now();
        let zt = self.resolve_timestamps();
        let index = self.g.queue.submit([self.enc.finish()])?;
        let _ = pools::gpu_queue::wait_for(&self.g.device, &index, pools::gpu_stage::PATIENCE, "rawdev");
        if let Some((l, n)) = zt {
            Run::read_timestamps(self.g, &self.timer_names, l, n, &index);
        }
        if !stage_timing() {
            crate::timings::lap("GPU Rechnen (Detail + Ausgabe, ein Auftrag)", self.started.elapsed());
        }
        if log {
            eprintln!("gpu: compute {:.0?}", t.elapsed());
        }
        let t = sysdirs::clock::Instant::now();
        let readback = self.g.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (words * 4) as u64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut enc = self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback") });
        enc.copy_buffer_to_buffer(out, 0, &readback, 0, (words * 4) as u64);
        let index = self.g.queue.submit([enc.finish()])?;
        let sl = readback.slice(..);
        pools::gpu_queue::map_read(&self.g.device, sl, &index, pools::gpu_stage::PATIENCE, "rawdev").ok()?;
        // a GPU error during the job (caught instead of a panic): the result is not trustworthy
        if pools::gpu_errors() != self.errors_before {
            return None;
        }
        let data = sl.get_mapped_range().ok()?;
        let v: Vec<u32> = bytemuck::cast_slice::<u8, u32>(&data).get(..words)?.to_vec();
        drop(data);
        readback.unmap();
        crate::timings::lap("GPU Zurücklesen", t.elapsed());
        if log {
            eprintln!("gpu: copy back+read out {:.0?}", t.elapsed());
        }
        Some(v)
    }
}

/// What [`detail`] should do.
pub struct Job<'a> {
    pub noise: Option<raw::noise::Parameter>,
    /// Base sharpening: (strength, PSF kernel, iterations, threshold, clip)
    pub sharpen: Option<(f32, Vec<f32>, usize, f32, f32)>,
    pub lens: Option<&'a raw::lens::Grid>,
}

const B3: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];
const BOX: [f32; 5] = [0.2; 5];

/// Queue the kernels of the detail stage (noise reduction, base sharpening, lens correction) into job `l`.
/// `rgb` is the image (interleaved, 3·w·h); returns: buffer with the result (may be a new one).
fn detail_kernels(g: &Gpu, l: &mut Run, rgb: wgpu::Buffer, w: usize, h: usize, a: &Job) -> wgpu::Buffer {
    let n = w * h;
    let only = std::env::var("GRAINEO_GPU_ONLY").unwrap_or_default();
    let part = |t: &str| only.is_empty() || only == t;
    // --- Noise reduction (rauschen.rs: anwenden / ebene_entrauschen) ---
    if let Some(r) = a.noise.as_ref().filter(|_| part("nr")) {
        let ans = [(3usize, r.a), (4, r.s2), (5, if r.gauss.is_some() { 1.0 } else { 0.0 }), (6, r.gauss.unwrap_or(1.0))];
        // keeping the luminance: flag and weights for `nr_y_ref` / `yuv_rueck` (p[7], p[8..11]), reference from the
        // input when there is no luminance step (p[11])
        let mut ans_keep = ans.to_vec();
        if let Some(wt) = r.keep_luminance {
            ans_keep.extend([(7usize, 1.0), (8, wt[0]), (9, wt[1]), (10, wt[2]), (11, if r.y.is_empty() { 1.0 } else { 0.0 })]);
        }
        let planes = [g.buffer(n), g.buffer(n), g.buffer(n)];
        // reference luminance (only with `keep_luminance`)
        let y_ref = r.keep_luminance.map(|_| g.buffer(n));
        l.dispatch("yuv_vor", &ans, &[&rgb, &planes[0], &planes[1], &planes[2]]);
        let (cur, next, tmp, en) = (g.buffer(n), g.buffer(n), g.buffer(n), g.buffer(n));
        for (k, thresholds) in [&r.y, &r.u, &r.v].into_iter().enumerate() {
            // after the luminance step, before the colour step
            if k == 1 {
                if let Some(yr) = &y_ref {
                    l.dispatch("nr_y_ref", &ans_keep, &[&rgb, &planes[0], &planes[1], &planes[2], yr]);
                }
            }
            if thresholds.is_empty() {
                continue;
            }
            let p = &planes[k];
            // cur = p, p = 0
            l.dispatch("umlegen", &[], &[p, &cur]);
            let (mut cur, mut next) = (&cur, &next);
            for (lv, &t) in thresholds.iter().enumerate() {
                let step = (1usize << lv) as f32;
                let taps = |kk: &[f32; 5], extra: &[(usize, f32)]| -> Vec<(usize, f32)> {
                    let mut v = vec![(2usize, step)];
                    v.extend(kk.iter().enumerate().map(|(i, &x)| (8 + i, x)));
                    v.extend_from_slice(extra);
                    v
                };
                // smoothed = B3 horizontal, then vertical; detail and energy in the same pass
                l.dispatch("filt_h", &taps(&B3, &[]), &[cur, &tmp]);
                l.dispatch("nr_v_detail", &taps(&B3, &[(3, if t > 0.0 { 1.0 } else { 0.0 })]), &[&tmp, cur, next, &en, p]);
                if t > 0.0 {
                    l.dispatch("filt_h", &taps(&BOX, &[]), &[&en, &tmp]);
                    l.dispatch("nr_v_schrumpfen", &taps(&BOX, &[(3, t * t)]), &[&tmp, cur, p]);
                }
                std::mem::swap(&mut cur, &mut next);
            }
            l.dispatch("addieren", &[], &[cur, &en, p]);
        }
        match &y_ref {
            Some(yr) => l.dispatch("yuv_rueck", &ans_keep, &[&rgb, &planes[0], &planes[1], &planes[2], yr]),
            None => l.dispatch("yuv_rueck", &ans, &[&rgb, &planes[0], &planes[1], &planes[2]]),
        }
        l.stage_boundary("GPU Rauschminderung");
    }
    // --- Base sharpening (schaerfe.rs: anwenden) ---
    if let Some((strength, kernel, iter, threshold, clip)) = a.sharpen.as_ref().filter(|_| part("schaerfe")) {
        let (y, est, tmp, bb, b2) = (g.buffer(n), g.buffer(n), g.buffer(n), g.buffer(n), g.buffer(n));
        let mut kp = vec![(4usize, kernel.len() as f32)];
        kp.extend(kernel.iter().enumerate().map(|(i, &x)| (16 + i, x)));
        l.dispatch("luminanz", &[], &[&rgb, &y, &est]);
        for _ in 0..*iter {
            l.dispatch("gauss_h", &kp, &[&est, &tmp]);
            l.dispatch("gauss_v", &kp, &[&tmp, &bb]);
            l.dispatch("teilen", &[], &[&y, &bb]);
            l.dispatch("gauss_h", &kp, &[&bb, &tmp]);
            l.dispatch("gauss_v", &kp, &[&tmp, &b2]);
            l.dispatch("mal_begrenzt", &[], &[&est, &b2]);
        }
        l.dispatch("schaerfen", &[(5, *strength), (6, *threshold), (7, *clip)], &[&rgb, &y, &est]);
        l.stage_boundary("GPU Schärfe");
    }
    // --- Lens correction (objektiv.rs: anwenden_skaliert, full resolution) ---
    let mut result_buf = rgb;
    if let Some(gi) = a.lens.filter(|_| part("objektiv")) {
        let gp = [(3usize, gi.advance as f32), (4, gi.gw as f32), (5, gi.gh as f32), (6, gi.split[0].0 as f32), (7, gi.split[0].1 as f32), (8, gi.split[1].0 as f32), (9, gi.split[1].1 as f32)];
        if let Some(fk) = &gi.factor {
            let fb = g.buffer_with(fk);
            l.dispatch("vignette", &gp, &[&result_buf, &fb]);
        }
        if let Some(q) = &gi.source {
            let qf: Vec<f32> = q.iter().flatten().copied().collect();
            let qb = g.buffer_with(&qf);
            let lz: Vec<f32> = raw::lens::lanczos_weights().iter().flatten().copied().collect();
            let lb = g.buffer_with(&lz);
            let dest = g.image_buffer(None, n * 3);
            l.dispatch("geometrie", &gp, &[&result_buf, &qb, &dest, &lb]);
            result_buf = dest;
        }
        l.stage_boundary("GPU Objektiv");
    }
    result_buf
}

/// Noise reduction, base sharpening, lens correction on the GPU. None: no GPU or image too large
/// (then the CPU computes).
pub fn detail(px: &[[f32; 3]], w: usize, h: usize, a: &Job) -> Option<Vec<[f32; 3]>> {
    detail_resident(px, w, h, a).map(|(px, _)| px)
}

/// [`detail`], with the result also kept on the GPU ([`Resident`]) for the output kernels of later renderings of the
/// same detail state ([`output_resident`], [`output_resident_region`]).
pub fn detail_resident(px: &[[f32; 3]], w: usize, h: usize, a: &Job) -> Option<(Vec<[f32; 3]>, Resident)> {
    compute_path::on_card(pools::Stage::RawDetail, || detail_resident_job(px, w, h, a))
}

fn detail_resident_job(px: &[[f32; 3]], w: usize, h: usize, a: &Job) -> Option<(Vec<[f32; 3]>, Resident)> {
    let g = gpu()?;
    let n = w * h;
    if (n * 3 * 4) as u64 > g.max_buffer || w < 16 || h < 16 || !pools::gpu_fits_memory(n) {
        return None;
    }
    let log = std::env::var_os("GRAINEO_LOG").is_some();
    let t0 = sysdirs::clock::Instant::now();
    let flatten_table: &[f32] = bytemuck::cast_slice(px);
    let rgb = g.image_buffer(Some(flatten_table), n * 3);
    let mut l = Run::new(g, w, h);
    crate::timings::lap("GPU Hochladen", t0.elapsed());
    l.started = sysdirs::clock::Instant::now();
    if log {
        eprintln!("gpu: upload {:.0?}", t0.elapsed());
    }
    let result_buf = detail_kernels(g, &mut l, rgb, w, h, a);
    if log {
        eprintln!("gpu: built {:.0?} ({} kernels)", t0.elapsed(), l.params.len());
    }
    let r = l.finish_rgb(&result_buf)?;
    if log {
        eprintln!("gpu: done {:.0?}", t0.elapsed());
    }
    Some((r, Resident { _booking: book_resident(&result_buf, false).flatten(), buf: result_buf, w, h, tone: Mutex::new(None) }))
}

/// Mosaic (X-Trans: Markesteijn, Bayer: RCD) → demosaic → crop → detail stage → output stage in one job, without the
/// demosaiced image ever coming back to the CPU. `None`: no GPU, pattern/buffers do not fit – the CPU computes.
pub fn full_mosaic(m: &raw::development::MosaicPart, a: &Job, out_data: &OutputData) -> Option<(Developed, Resident)> {
    compute_path::on_card(pools::Stage::RawFusion, || full_mosaic_job(m, a, out_data))
}

fn full_mosaic_job(m: &raw::development::MosaicPart, a: &Job, out_data: &OutputData) -> Option<(Developed, Resident)> {
    let g = gpu()?;
    if !matches!(m.sensor, raw::Sensor::XTrans | raw::Sensor::Bayer) || m.norm.len() != m.w * m.h {
        return None;
    }
    let r = m.crop;
    let n = r.w * r.h;
    if (n * 3 * 4) as u64 > g.max_buffer || r.w < 16 || r.h < 16 || !pools::gpu_fits_memory(n) {
        return None;
    }
    let log = std::env::var_os("GRAINEO_LOG").is_some();
    let t0 = sysdirs::clock::Instant::now();
    let mos = g.image_buffer(Some(m.norm.as_slice()), m.w * m.h);
    crate::timings::lap("GPU Hochladen", t0.elapsed());
    let mut l = Run::new(g, r.w, r.h);
    l.started = sysdirs::clock::Instant::now();
    let full = match m.sensor {
        raw::Sensor::Bayer => rcd::kernels(g, &mut l, &mos, m.w, m.h, [[m.pat[0][0], m.pat[0][1]], [m.pat[1][0], m.pat[1][1]]])?,
        _ => xtrans::kernels(g, &mut l, &mos, m.w, m.h, m.pat)?,
    };
    l.stage_boundary("GPU Demosaik");
    let rgb = if (r.x, r.y, r.w, r.h) == (0, 0, m.w, m.h) {
        full
    } else {
        let z = g.image_buffer(None, n * 3);
        l.dispatch("zuschneiden", &[(3, r.x as f32), (4, r.y as f32), (5, m.w as f32)], &[&full, &z]);
        z
    };
    let result_buf = detail_kernels(g, &mut l, rgb, r.w, r.h, a);
    let out = output_kernels(g, &mut l, &result_buf, r.w, r.h, out_data)?;
    if log {
        eprintln!("gpu: built {:.0?} ({} kernels)", t0.elapsed(), l.params.len());
    }
    let res = l.finish_out(&out, n, out_data.kind, out_data.keep)?;
    if log {
        eprintln!("gpu: done {:.0?}", t0.elapsed());
    }
    Some((res, Resident { _booking: book_resident(&result_buf, false).flatten(), buf: result_buf, w: r.w, h: r.h, tone: Mutex::new(None) }))
}

/// Everything the output stage needs from the sliders (see `render::Params`).
pub struct OutputData {
    /// camera → working space incl. white balance and exposure (row by row)
    pub m: [[f32; 3]; 3],
    /// luminance weights of the working space
    pub lum: [f32; 3],
    /// working space → linear sRGB
    pub ws_srgb: [[f32; 3]; 3],
    /// luminance weights on the camera RGB (luminance map)
    pub camera_lum: [f32; 3],
    /// tone curve (8193 values) and its hue/saturation parameters
    pub tone: Vec<f32>,
    pub hue: f32,
    pub curve_saturation: f32,
    /// primaries handling of the sigmoid (process 2): working → rendering and back ([`raw::tone::Primaries`])
    pub primaries: Option<([[f32; 3]; 3], [[f32; 3]; 3])>,
    pub ev: f32,
    pub shadows: f32,
    pub highlights: f32,
    pub whites: f32,
    /// highlight roll of a lowered Whites slider: reach in stops (0 = off) and scene white
    pub roll_reach: f32,
    pub roll_white: f32,
    pub blacks: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub mono: bool,
    /// standard look (33³ × 3, absolute)
    pub std_look: Option<Vec<f32>>,
    /// camera look: edge length and differences (n³ × 3)
    pub look: Option<(usize, Vec<f32>)>,
    pub look_amount: f32,
    /// tetrahedral instead of trilinear interpolation of the camera look (learned looks)
    pub look_tetrahedral: bool,
    /// Dehaze: global parameters of `develop::dehaze::Dehaze`
    pub haze: Option<develop::dehaze::Dehaze>,
    /// Fill Light of the whole stage ([`crate::fill_light::FillField::pack`])
    pub fill: Option<Vec<f32>>,
    /// The fog of the whole stage ([`develop::fog::pack`]); the output kernels apply it first, on the camera RGB
    pub fog: Option<Vec<f32>>,
    /// Tone equalizer of process 3 including its Shadows/Highlights ([`develop::tone_eq::Apply::pack`]): then the
    /// output kernels `aus_pixel_teq`/`aus_szene_teq` run without the luminance map (`None`: the map kernels)
    pub toneq: Option<Vec<f32>>,
    /// Noise brake (render.rs `prepare`): the base layer is computed on the GPU from the image of this job
    pub brake: Option<GpuBrake>,
    /// What the stage delivers: 16-bit sRGB, the scene for the film, or extended sRGB for the wide-gamut display
    pub kind: OutKind,
    /// Leave the result on the card ([`Developed::Card`]) for the look chain (`develop::look::apply_on_card`, or
    /// `develop::look::wide::apply_on_card` for [`OutKind::Wide`]) or the film (`develop::film::on_card`, for [`OutKind::Scene`]) instead of reading it
    /// back
    pub keep: bool,
    /// X-Trans false colour suppression with this strength (`crate::false_color`) on the finished output, in the same
    /// job (16-bit and wide output; ignored for the scene: they follow the film, on the processor). Only for output pixels
    /// that are image pixels (full resolution or a crop of it), see [`crate::RawDoc::false_color_strength`].
    pub false_color: Option<f32>,
    /// A finished image (JPEG, HEIC, TIFF, PNG) or the linear rendering of a RAW: instead of the tone curve only the
    /// contrast around middle gray with this slider value (render.rs `contrast_finished`)
    pub finished: Option<f32>,
}

/// The result of the output stage ([`OutputData::kind`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OutKind {
    /// finished 16-bit sRGB (render.rs `Params::pixel`)
    Encoded,
    /// scene-linear sRGB for the film simulation (render.rs `scene_linear`)
    Scene,
    /// extended sRGB-encoded floats, unclipped (render.rs `Params::pixel_extended`): the wide-gamut display
    Wide,
}

/// Result of the output stage on the GPU.
pub enum Developed {
    /// finished 16-bit sRGB (3·w·h)
    Encoded(Vec<u16>),
    /// scene-linear sRGB for the film simulation (3·w·h, [`OutputData::scene`])
    Scene(Vec<f32>),
    /// extended sRGB-encoded floats (3·w·h, [`OutKind::Wide`])
    Wide(Vec<f32>),
    /// the result still on the card ([`OutputData::keep`]): 16-bit sRGB packed two per word (`GpuFormat::U16`) or
    /// floats (`GpuFormat::F32`, [`OutKind::Wide`] and [`OutKind::Scene`]); computed and checked, not read back
    Card(pools::GpuImage),
}

impl Developed {
    pub fn encoded(self) -> Option<Vec<u16>> {
        match self {
            Developed::Encoded(v) => Some(v),
            _ => None,
        }
    }
    pub fn scene(self) -> Option<Vec<f32>> {
        match self {
            Developed::Scene(v) => Some(v),
            _ => None,
        }
    }
}

/// Noise-brake parameters for the GPU output stage (see `develop::lift::Brake`).
#[derive(Clone, Copy)]
pub struct GpuBrake {
    /// exposure slider in EV (the part of the brightening that comes from exposure)
    pub exposure: f32,
    pub luma_exp: f32,
    pub chroma_exp: f32,
}

/// Detail stage and output stage in one job: the image goes up once, what comes back is the finished
/// 16-bit sRGB (3·w·h values). None: no GPU, image too large – then the CPU computes.
/// Also returns the detail stage, still on the GPU ([`Resident`]): with it the next rendering of the same detail state
/// runs only the output kernels ([`output_resident`]), with the same result.
pub fn full(px: &[[f32; 3]], w: usize, h: usize, a: &Job, out_data: &OutputData) -> Option<(Developed, Resident)> {
    compute_path::on_card(pools::Stage::RawFusion, || full_job(px, w, h, a, out_data))
}

fn full_job(px: &[[f32; 3]], w: usize, h: usize, a: &Job, out_data: &OutputData) -> Option<(Developed, Resident)> {
    let g = gpu()?;
    let n = w * h;
    if (n * 3 * 4) as u64 > g.max_buffer || w < 16 || h < 16 || !pools::gpu_fits_memory(n) {
        return None;
    }
    let log = std::env::var_os("GRAINEO_LOG").is_some();
    let t0 = sysdirs::clock::Instant::now();
    let flatten_table: &[f32] = bytemuck::cast_slice(px);
    let rgb = g.image_buffer(Some(flatten_table), n * 3);
    let mut l = Run::new(g, w, h);
    if log {
        eprintln!("gpu: upload {:.0?}", t0.elapsed());
    }
    crate::timings::lap("GPU Hochladen", t0.elapsed());
    l.started = sysdirs::clock::Instant::now();
    let result_buf = detail_kernels(g, &mut l, rgb, w, h, a);
    let out = output_kernels(g, &mut l, &result_buf, w, h, out_data)?;
    if log {
        eprintln!("gpu: built {:.0?} ({} kernels)", t0.elapsed(), l.params.len());
    }
    let r = l.finish_out(&out, n, out_data.kind, out_data.keep)?;
    if log {
        eprintln!("gpu: done {:.0?}", t0.elapsed());
    }
    Some((r, Resident { _booking: book_resident(&result_buf, false).flatten(), buf: result_buf, w, h, tone: Mutex::new(None) }))
}

/// Output stage only, for a detail stage that is already computed (cached stage, zoomed view): the same kernels as
/// in [`full`], so the result equals the export bit for bit when the stage came from [`detail`]. None: no GPU.
pub fn output(px: &[[f32; 3]], w: usize, h: usize, out_data: &OutputData) -> Option<Developed> {
    let g = gpu()?;
    let n = w * h;
    if (n * 3 * 4) as u64 > g.max_buffer || w < 16 || h < 16 || !pools::gpu_fits_memory(n) {
        return None;
    }
    let t0 = sysdirs::clock::Instant::now();
    let rgb = g.image_buffer(Some(bytemuck::cast_slice(px)), n * 3);
    crate::timings::lap("GPU Hochladen", t0.elapsed());
    output_from(g, &rgb, w, h, None, out_data, None)
}

/// The output stage of the rectangle `rect` (x, y, w, h) of a `stage` (w × h) from that rectangle's pixels alone
/// (`px`, the rectangle's size): the same kernels and pixels as the rectangle of [`output`] on the whole stage, for a
/// stage that does not fit the card as a whole (the export of a large photo on a small card). Its pixel kernel reads
/// only the pixel itself; what it reads of the whole stage comes along: `grid`, the smooth part of the stage's
/// luminance map (`MaskGrid` of the stage, ⌈w/k⌉ × ⌈h/k⌉ cells; `None` when no Shadows/Highlights of processes 1 and 2
/// read it), the tone equalizer and dehaze in `out_data`. `None`: no GPU, too large, or a slider state that needs the
/// whole stage on the card (the noise brake's base layer) – the caller computes on the processor. `keep`: leave the
/// result on the card (in place of [`OutputData::keep`], which belongs to the whole stage).
pub fn output_window(px: &[[f32; 3]], rect: [usize; 4], stage: [usize; 2], grid: Option<&[f32]>, out_data: &OutputData, keep: bool) -> Option<Developed> {
    compute_path::on_card(pools::Stage::RawFusion, || output_window_job(px, rect, stage, grid, out_data, keep))
}

fn output_window_job(px: &[[f32; 3]], rect: [usize; 4], stage: [usize; 2], grid: Option<&[f32]>, out_data: &OutputData, keep: bool) -> Option<Developed> {
    let [x, y, rw, rh] = rect;
    let [w, h] = stage;
    if out_data.brake.is_some() {
        compute_path::refuse(pools::Stage::RawFusion, compute_path::Cause::Planned("noise brake of a picture too large for the card"));
    }
    if out_data.brake.is_some() || rw == 0 || rh == 0 || x + rw > w || y + rh > h || px.len() != rw * rh {
        return None;
    }
    let g = gpu()?;
    let n = rw * rh;
    if (n * 3 * 4) as u64 > g.max_buffer || !pools::gpu_fits_memory(n) {
        return None;
    }
    let t0 = sysdirs::clock::Instant::now();
    let buf = g.image_buffer(Some(bytemuck::cast_slice(px)), n * 3);
    crate::timings::lap("GPU Hochladen (Fenster)", t0.elapsed());
    let mut l = Run::new(g, rw, rh);
    l.started = sysdirs::clock::Instant::now();
    let out = output_kernels_with(g, &mut l, Source::Window { buf: &buf, grid }, w, h, Some(rect), out_data, None)?;
    l.finish_out(&out, n, out_data.kind, keep)
}

/// Does a job on a whole image of `pixels` pixels fit the card now (its largest buffer, three floats per pixel, and
/// the budget, [`pools::gpu_job_fits`])? A plain question; `false` without a card. Where it does not, the detail and
/// output stages of large images run on the card in parts ([`detail_in_bands`], [`output_window`]).
pub fn whole_fits(pixels: usize) -> bool {
    gpu().is_some_and(|g| (pixels * 3 * 4) as u64 <= g.max_buffer) && pools::gpu_job_fits(pixels)
}

/// Rows of a band of a `w`-wide image whose job, with `margin` rows above and below, fits the card: `None` when the
/// band would be thinner than half a margin (the card would compute more than five times the band) or than 16 rows.
/// The noise reduction reaches 256 rows: a 50-MP photo on a card with 400 MB gets bands of about 320 rows and computes
/// 2.6 times its pixels, still several times faster than the processor (measured on an M1 Pro with 4 threads:
/// 6.1 s on the processor).
pub fn band_rows(w: usize, margin: usize) -> Option<usize> {
    // three quarters of what one job may hold: room for what is booked besides (resident stages, the pools)
    let rows = (pools::gpu_job_pixels() / 4 * 3 / w.max(1)).checked_sub(2 * margin)?;
    (rows >= 16 && 2 * rows >= margin).then_some(rows)
}

/// [`detail`] without the lens correction (noise reduction and base sharpening, `a.lens` must be `None`) for an image
/// that does not fit the card as a whole: in bands of rows, each computed with `margin` rows above and below (the reach
/// of the steps, `raw::bands::Margins`) and kept without them, as `raw::noise::apply_banded` does on the processor.
/// Every pixel kept sees the same neighbourhood as in the whole image (the mirrored borders of a band lie in its
/// margin). `None`: no card, a band failed or the bands would be all margin – the caller computes on the processor.
pub fn detail_in_bands(px: &[[f32; 3]], w: usize, h: usize, a: &Job, margin: usize) -> Option<Vec<[f32; 3]>> {
    compute_path::on_card(pools::Stage::RawDetail, || detail_in_bands_job(px, w, h, a, margin))
}

fn detail_in_bands_job(px: &[[f32; 3]], w: usize, h: usize, a: &Job, margin: usize) -> Option<Vec<[f32; 3]>> {
    if a.lens.is_some() || px.len() != w * h {
        return None;
    }
    let rows = band_rows(w, margin)?;
    let t = sysdirs::clock::Instant::now();
    let mut out = Vec::with_capacity(w * h);
    let bands = raw::bands::bands(h, rows);
    for &(y0, y1) in &bands {
        let b = raw::bands::grow([0, y0, w, y1 - y0], margin, w, h);
        let part = detail(&px[b[1] * w..(b[1] + b[3]) * w], w, b[3], a)?;
        out.extend_from_slice(&part[(y0 - b[1]) * w..(y1 - b[1]) * w]);
    }
    crate::timings::lap("GPU Detailstufe in Bändern", t.elapsed());
    if std::env::var_os("GRAINEO_LOG").is_some() {
        eprintln!("gpu: detail stage {w}×{h} in {} bands of {rows} rows (margin {margin}): {:.0?}", bands.len(), t.elapsed());
    }
    Some(out)
}

/// Where the output kernels read the detail stage.
#[derive(Clone, Copy)]
enum Source<'a> {
    /// the whole stage on the card
    Stage(&'a wgpu::Buffer),
    /// only the rectangle the kernels cover ([`output_window`]), with the smooth part of the stage's luminance map
    Window { buf: &'a wgpu::Buffer, grid: Option<&'a [f32]> },
}

/// A stage kept on the GPU (the editable preview while sliders move): each slider step then only uploads the
/// parameters and tables instead of the whole image. The output kernels only read it.
pub struct Resident {
    buf: wgpu::Buffer,
    pub w: usize,
    pub h: usize,
    /// tone table of this stage: only the table (32 KB) is written per step; the lock is held until the result is
    /// back, so that concurrent renders do not overwrite each other's table.
    tone: Mutex<Option<wgpu::Buffer>>,
    /// its bytes in the device's memory book (`pools::gpu_ledger`)
    _booking: Option<pools::gpu_ledger::Booking>,
}

impl Resident {
    /// Card memory it holds.
    pub fn bytes(&self) -> u64 {
        self.buf.size()
    }
}

/// Books a resident stage of `buf`'s size in the memory book: `refuse` = only when it fits (a new upload; else the
/// processor computes), otherwise a stage that is on the card already is booked as it is.
fn book_resident(buf: &wgpu::Buffer, refuse: bool) -> Option<Option<pools::gpu_ledger::Booking>> {
    let Ok(dev) = pools::shared_gpu() else { return Some(None) };
    if refuse {
        dev.ledger.book(pools::gpu_ledger::Class::Resident, buf.size()).map(Some)
    } else {
        Some(Some(dev.ledger.book_anyway(pools::gpu_ledger::Class::Resident, buf.size())))
    }
}

/// Upload a stage once for [`output_resident`]. None: no GPU or image too large.
pub fn upload(px: &[[f32; 3]], w: usize, h: usize) -> Option<Resident> {
    let g = gpu()?;
    if (w * h * 3 * 4) as u64 > g.max_buffer || w < 16 || h < 16 || px.len() != w * h || !pools::gpu_fits_memory(w * h) {
        return None;
    }
    let t0 = sysdirs::clock::Instant::now();
    let buf = g.image_buffer(Some(bytemuck::cast_slice(px)), w * h * 3);
    crate::timings::lap("GPU Hochladen (einmal je Stufe)", t0.elapsed());
    let _booking = book_resident(&buf, true)?;
    Some(Resident { buf, w, h, tone: Mutex::new(None), _booking })
}

/// Like [`output`] on a stage already on the GPU ([`upload`]): the same kernels, the same result.
pub fn output_resident(r: &Resident, out_data: &OutputData) -> Option<Developed> {
    output_resident_region(r, None, out_data)
}

/// [`output_resident`] for the rectangle `region` (x, y, w, h, inside the stage) only: the pixels of the whole-stage
/// output there (luminance map, noise brake and tone equalizer of the whole stage), result of the rectangle's size.
pub fn output_resident_region(r: &Resident, region: Option<[usize; 4]>, out_data: &OutputData) -> Option<Developed> {
    if region.is_some_and(|[x, y, w, h]| w == 0 || h == 0 || x + w > r.w || y + h > r.h) {
        return None;
    }
    let g = gpu()?;
    let mut cached = r.tone.lock().unwrap_or_else(|e| e.into_inner());
    match cached.as_ref() {
        Some(b) if b.size() == (out_data.tone.len() * 4) as u64 => g.queue.write_buffer(b, 0, bytemuck::cast_slice(&out_data.tone)),
        _ => *cached = Some(g.buffer_with(&out_data.tone)),
    }
    let buf = cached.clone();
    output_from(g, &r.buf, r.w, r.h, region, out_data, buf.as_ref())
}

fn output_from(g: &Gpu, rgb: &wgpu::Buffer, w: usize, h: usize, region: Option<[usize; 4]>, out_data: &OutputData, tone_buf: Option<&wgpu::Buffer>) -> Option<Developed> {
    compute_path::on_card(pools::Stage::RawFusion, || output_from_job(g, rgb, w, h, region, out_data, tone_buf))
}

fn output_from_job(g: &Gpu, rgb: &wgpu::Buffer, w: usize, h: usize, region: Option<[usize; 4]>, out_data: &OutputData, tone_buf: Option<&wgpu::Buffer>) -> Option<Developed> {
    let [_, _, rw, rh] = region.unwrap_or([0, 0, w, h]);
    let mut l = Run::new(g, rw, rh);
    l.started = sysdirs::clock::Instant::now();
    let out = output_kernels_with(g, &mut l, Source::Stage(rgb), w, h, region, out_data, tone_buf)?;
    l.finish_out(&out, rw * rh, out_data.kind, out_data.keep)
}

/// Base layer of the noise brake on the GPU (`develop::lift::base_layer`, radius 6, k 3; above 4 MP at half size
/// with radius 3). The noise model is estimated on the CPU from the small luminance (one short readback mid-job).
/// Returns: buffer (4 values per pixel), width, height, factor.
fn brake_base_kernels(g: &Gpu, l: &mut Run, rgb: &wgpu::Buffer, w: usize, h: usize) -> Option<(wgpu::Buffer, usize, usize, usize)> {
    let half = w * h > develop::lift::BASE_HALF_ABOVE;
    let (f, r) = if half { (2, 3usize) } else { (1, 6usize) };
    let (sw, sh) = (w / f, h / f);
    let sn = sw * sh;
    let (sb, qb, tb, yb) = (g.buffer(sn * 4), g.buffer(sn * 4), g.buffer(sn * 4), g.buffer(sn));
    let dim = (sw, sh);
    l.dispatch_dim("aus_bb_klein", dim, &[(2, w as f32), (3, f as f32)], &[rgb, &sb, &qb, &yb]);
    // noise model on the CPU from the small luminance (exactly as `develop::lift`; reading back costs a few ms)
    let t = sysdirs::clock::Instant::now();
    let yv = l.read_back(&yb, sn)?;
    let (na, nb) = develop::lift::noise_model(&yv, sw, sh);
    crate::timings::lap("GPU Rauschbremse: Rauschmodell (CPU)", t.elapsed());
    if std::env::var_os("GRAINEO_LIFT_INFO").is_some() {
        eprintln!("GPU base layer {sw}×{sh}: noise var(Y) = {na:.4e}·Y + {nb:.4e}");
    }
    let boxed = |l: &mut Run, b: &wgpu::Buffer| {
        l.dispatch_dim("aus_bb_box_h", dim, &[(2, r as f32)], &[b, &tb]);
        l.dispatch_dim("aus_bb_box_v", dim, &[(2, r as f32)], &[&tb, b]);
    };
    boxed(l, &sb);
    boxed(l, &qb);
    l.dispatch_dim("aus_bb_ab", dim, &[(2, 3.0), (3, na), (4, nb)], &[&sb, &qb]);
    boxed(l, &sb);
    boxed(l, &qb);
    l.dispatch_dim("aus_bb_basis", dim, &[], &[&sb, &qb, &yb]);
    l.stage_boundary("GPU Rauschbremse (Basisebene)");
    Some((sb, sw, sh, f))
}

/// Luminance map and pixel kernel of the output stage; returns: output buffer (16 bit, two per word).
fn output_kernels(g: &Gpu, l: &mut Run, rgb: &wgpu::Buffer, w: usize, h: usize, out_data: &OutputData) -> Option<wgpu::Buffer> {
    output_kernels_with(g, l, Source::Stage(rgb), w, h, None, out_data, None)
}

/// [`output_kernels`] with an optional finished tone buffer, for the whole `w` × `h` stage or a rectangle `region`
/// (x, y, w, h) of it: the luminance map, the noise brake's base layer and the tone equalizer are those of the whole
/// stage (so a crop shows exactly the pixels of the whole image), only the pixel kernel runs over the rectangle.
/// `None`: the GPU did not deliver the noise model's readback (device lost) – the CPU computes.
#[allow(clippy::too_many_arguments)]
fn output_kernels_with(g: &Gpu, l: &mut Run, src: Source, w: usize, h: usize, region: Option<[usize; 4]>, out_data: &OutputData, tone_buf: Option<&wgpu::Buffer>) -> Option<wgpu::Buffer> {
    let [ox, oy, rw, rh] = region.unwrap_or([0, 0, w, h]);
    let n = rw * rh;
    // the fog is made of the whole stage's coordinates: a window of it (a part) leaves it to the processor
    if out_data.fog.is_some() && matches!(src, Source::Window { .. }) {
        return None;
    }
    let k = (w.max(h) / 128).max(1);
    let (sw, sh) = (w.div_ceil(k), h.div_ceil(k));
    let kl = out_data.camera_lum;
    let (rgb, window) = match src {
        Source::Stage(b) => (b, None),
        Source::Window { buf, grid } => (buf, Some(grid)),
    };
    let g1 = match (&out_data.toneq, window) {
        // process 3 with the tone equalizer: its packed mask and curves take the place of the luminance map
        (Some(packed), _) => g.buffer_with(packed),
        // a window: the stage's grid as the processor made it (zeros when nothing reads it)
        (None, Some(grid)) => match grid {
            Some(v) if v.len() == sw * sh => g.buffer_with(v),
            Some(_) => return None,
            None => g.buffer_with(&vec![0f32; sw * sh]),
        },
        (None, None) => {
            // luminance map (doc.rs: Stufe::maske): block mean of log2(luminance), 3× box filter
            let (g1, g2) = (g.buffer(sw * sh), g.buffer(sw * sh));
            // work size = grid; image width/height are therefore given explicitly in p[0], p[1] (they override the work size)
            l.dispatch_dim("aus_mask_summe", (sw, sh), &[(0, w as f32), (1, h as f32), (2, k as f32), (3, sw as f32), (4, sh as f32), (5, kl[0]), (6, kl[1]), (7, kl[2])], &[rgb, &g1]);
            for _ in 0..3 {
                l.dispatch_dim("aus_box_h", (sw, sh), &[], &[&g1, &g2]);
                l.dispatch_dim("aus_box_v", (sw, sh), &[], &[&g2, &g1]);
            }
            l.stage_boundary("GPU Helligkeitskarte");
            g1
        }
    };
    // tables
    // tone table (prepared by the caller for a stage kept on the GPU)
    let tone = match tone_buf {
        Some(b) => b.clone(),
        None => g.buffer_with(&out_data.tone),
    };
    // standard look, followed by the camera look in the same buffer
    let std_part: &[f32] = out_data.std_look.as_deref().unwrap_or(&[0.0]);
    let look_offset = std_part.len();
    let mut looks: Vec<f32> = std_part.iter().chain(out_data.look.as_ref().map(|l| l.1.as_slice()).unwrap_or(&[0.0])).copied().collect();
    // Fill Light after the looks in the same buffer (offset in p[95]; 0 = off)
    let fill_offset = out_data.fill.as_ref().map_or(0, |f| {
        let o = looks.len();
        looks.extend_from_slice(f);
        o
    });
    // the fog after Fill Light in the same buffer (offset in p[96]; 0 = off)
    let fog_offset = out_data.fog.as_ref().map_or(0, |f| {
        let o = looks.len();
        looks.extend_from_slice(f);
        o
    });
    let looks = g.buffer_with(&looks);
    let brake = match out_data.brake {
        // the base layer is made of the whole stage
        Some(_) if window.is_some() => return None,
        Some(b) => Some((b, brake_base_kernels(g, l, rgb, w, h)?)),
        None => None,
    };
    let out = g.buffer(if out_data.kind == OutKind::Encoded { (n * 3).div_ceil(2) } else { n * 3 });
    l.end_pass();
    l.enc.clear_buffer(&out, 0, None);
    let mut e: Vec<(usize, f32)> = vec![
        (2, k as f32),
        (3, sw as f32),
        (4, sh as f32),
        (5, kl[0]),
        (6, kl[1]),
        (7, kl[2]),
        (8, out_data.ev),
        (9, out_data.shadows),
        (10, out_data.highlights),
        (11, out_data.whites),
        (12, out_data.blacks),
        (13, out_data.saturation),
        (14, out_data.vibrance),
        (15, out_data.mono as u8 as f32),
        (16, out_data.look.as_ref().map_or(0.0, |l| l.0 as f32)),
        (17, out_data.look_amount),
        (18, out_data.std_look.is_some() as u8 as f32),
        (19, out_data.hue),
        (20, out_data.curve_saturation),
        (21, out_data.lum[0]),
        (22, out_data.lum[1]),
        (23, out_data.lum[2]),
        (61, look_offset as f32),
        (62, out_data.look_tetrahedral as u8 as f32),
        (63, out_data.roll_reach),
        (64, out_data.roll_white),
        // rectangle of the stage the pixel kernel covers (work size = its size in p[0], p[1]) and the stage's size
        (89, ox as f32),
        (90, oy as f32),
        (91, w as f32),
        (92, h as f32),
        (94, window.is_some() as u8 as f32),
        (95, fill_offset as f32),
        (96, fog_offset as f32),
    ];
    if let Some(c) = out_data.finished {
        e.extend_from_slice(&[(42, c), (93, 1.0)]);
    }
    if let Some((b, (_, bw, bh, f))) = &brake {
        e.extend_from_slice(&[(54, 1.0), (55, b.luma_exp), (56, b.chroma_exp), (57, b.exposure), (58, *f as f32), (59, *bw as f32), (60, *bh as f32)]);
    }
    if let Some(hz) = &out_data.haze {
        e.extend_from_slice(&[(43, 1.0), (44, hz.norm[0]), (45, hz.norm[1]), (46, hz.norm[2]), (47, hz.a[0]), (48, hz.a[1]), (49, hz.a[2]), (50, hz.floor), (51, hz.white), (52, hz.strength), (53, hz.t_min), (84, hz.renorm[0]), (85, hz.renorm[1]), (86, hz.renorm[2]), (87, hz.share_exp)]);
    }
    for r in 0..3 {
        for c in 0..3 {
            e.push((24 + r * 3 + c, out_data.m[r][c]));
            e.push((33 + r * 3 + c, out_data.ws_srgb[r][c]));
        }
    }
    if let Some((to_r, back)) = &out_data.primaries {
        e.push((65, 1.0));
        for r in 0..3 {
            for c in 0..3 {
                e.push((66 + r * 3 + c, to_r[r][c]));
                e.push((75 + r * 3 + c, back[r][c]));
            }
        }
    }
    let base_buf = brake.as_ref().map_or(&l.empty, |(_, (buf, ..))| buf).clone();
    let kernel = match (out_data.kind, out_data.toneq.is_some()) {
        (OutKind::Scene, false) => "aus_szene",
        (OutKind::Scene, true) => "aus_szene_teq",
        (OutKind::Encoded, false) => "aus_pixel",
        (OutKind::Encoded, true) => "aus_pixel_teq",
        (OutKind::Wide, false) => "aus_wide",
        (OutKind::Wide, true) => "aus_wide_teq",
    };
    l.dispatch_dim(kernel, (rw, rh), &e, &[rgb, &g1, &tone, &looks, &base_buf, &out]);
    l.stage_boundary("GPU Ausgabe");
    if let Some(strength) = out_data.false_color.filter(|v| *v > 0.0 && out_data.kind != OutKind::Scene && rw >= 5 && rh >= 5) {
        false_color::kernels(g, l, &out, rw, rh, strength, out_data.kind == OutKind::Wide);
    }
    Some(out)
}

/// Largest and mean deviation of two images (for tests and measurements).
pub fn compare(a: &[[f32; 3]], b: &[[f32; 3]]) -> (f32, f32) {
    let mut max = 0f32;
    let mut sum = 0f64;
    for (p, q) in a.iter().zip(b) {
        for c in 0..3 {
            let d = (p[c] - q[c]).abs();
            max = max.max(d);
            sum += d as f64;
        }
    }
    (max, (sum / (a.len() * 3).max(1) as f64) as f32)
}

#[cfg(test)]
mod chunk_tests {
    use super::parse_chunk_limit;

    #[test]
    fn chunk_limit_from_variable() {
        assert_eq!(parse_chunk_limit(None), 48_000_000);
        assert_eq!(parse_chunk_limit(Some("x")), 48_000_000);
        assert_eq!(parse_chunk_limit(Some("0")), u64::MAX);
        assert_eq!(parse_chunk_limit(Some("12.5")), 12_500_000);
        // a 24-MP detail stage (≈ 60 kernels over the image) ends up in ≈ 30 submits, not one
        let (n, kernels) = (6000u64 * 4000, 60u64);
        let chunks = (n * kernels).div_ceil(parse_chunk_limit(None));
        assert!((20..=40).contains(&chunks), "{chunks}");
    }
}
