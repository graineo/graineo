//! graineo addition (not part of x3fuse-core): SPP tile noise reduction
//! (tiled path: `Pipeline::process_tile` + blending + sharpening) as a
//! wgpu/WGSL compute pipeline.
//!
//! Structure: the tile structure of the CPU version (8×8 tiles with a 40-pixel halo) is
//! kept so that tile borders, counter peculiarities and band-wise column means
//! behave exactly the same. Tiles are sent through all stages in batches (`BATCH` tiles, `gid.z`);
//! each stage is a separate kernel in `gpu.wgsl`. The
//! tile setup (`TileLayout::source_of`) and the blending
//! (`TileLayout::blend_pixel`) run over the whole image per pixel.
//!
//! Deviations from the CPU: f32 instead of f64 in the weight and mixing formulas, different
//! rounding of individual additions (FMA). The result is not bit-identical but
//! very close to the CPU version.
//!
//! At internal scale `<= 0.54` (high ISO) the whole-image prefilter runs first (reduced image:
//! resample, bilateral, edge map, local mean), and each tile takes its share of the result in
//! place of the per-tile filter stages, as on the CPU.

use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use super::params::NoiseParams;
use super::pipeline::Pipeline;
use super::tiling::TileLayout;
use super::ResampleParams;
use crate::{Control, Error, Result};

const SHADER: &str = include_str!("gpu.wgsl");

/// graineo addition: the last stages of the Merrill preparation on this card (fast way).
pub mod prepare;
const ENTRIES: &[&str] = &[
    "init_tiles",
    "resample_down",
    "resample_up",
    "kmap_mean",
    "kmap_radius",
    "bilateral",
    "border_copy",
    "edge_median",
    "edge_energy",
    "edge_final",
    "iir_rows",
    "iir_cols",
    "dbilateral",
    "col_means",
    "col_apply",
    "luma",
    "diffuse_nm",
    "diffuse_k",
    "osf_ratio",
    "mm_h",
    "mm_v",
    "rc_count",
    "rc_prefix",
    "rc_rows",
    "rc_cols",
    "rc_blend",
    "copy_mono",
    "mix_mono",
    "mix_color",
    "matrix_dq",
    "sharp_l",
    "apply_mono",
    "apply_color",
    "compose",
    "bilateral_image",
    "copy_prefiltered",
    "ca_shift",
    "copy_rgb",
    "restore_chroma",
    "tex_log",
    "tex_h1",
    "tex_v1",
    "tex_h2",
    "tex_v2",
    "tex_h4",
    "tex_v4",
    "tex_h8",
    "tex_v8",
    "tex_combine",
];
/// Tiles per batch (default); adjustable via `X3F_SPP_GPU_BATCH`.
const BATCH: usize = 8;
/// Spacing of the parameter blocks per batch in the parameter buffer (binding alignment).
const PARAM_STRIDE: usize = 1024;
/// Maximum number of 40-row bands per tile (buffer for column means).
const MAX_BANDS: usize = 16;
/// Spare table entries (see `Context::buffers`).
const TABS_RESERVE: usize = 1 << 20;

/// Largest grid, tile and border sizes (pixels) the parameter blocks may carry: every loop of `gpu.wgsl` ends for any
/// buffer contents as long as these hold (see [`trusted_module`]).
const LOOP_LIMIT: u32 = 1 << 20;

/// A shader module of this file without wgpu's loop counters (`force_loop_bounding: false`); bounds checks stay on.
///
/// wgpu otherwise puts a 64-bit countdown into every loop so that a loop that never ends cannot become undefined
/// behaviour for the backend compiler; it costs 6–8 % of the noise reduction's GPU time. Without it every loop must
/// end by construction. Checked for every loop of `gpu.wgsl` (graineo, December 2026):
/// - counting loops `for (k = a; k < n; k++)` (resample taps, kernel-map blocks, IIR forward passes, compose with
///   constant 3/5/9 bounds, `tex_pass`, matrix and residual loops): strict upper bound, step ≥ 1 – end after at most
///   `n` steps whatever `n` is;
/// - strided loops `for (i = lid; i < n; i += WG)` (bilateral shared load): constant bound;
/// - window loops of `bilateral` (`yy <= last`, inner `loop` until `xx > lx + half`): radius clamped to 9 in the
///   shader (`min(…, BH)`), rows below `frows` (early return), so `last` and `lx + half` stay small;
/// - `bilateral_image` (radius `bil_start` from the parameters): `last ≤ frows − 1`, `x + half ≤ x + bil_start` –
///   finite while `fcols`, `frows`, `bil_start` ≤ 2²⁰ (`Params::loops_end`);
/// - IIR backward passes `for (q = i32(hi) − 2; q >= i32(lo); q--)`: end while `lo` (`lm_border`) < 2³¹ – kept ≤ 2²⁰;
/// - window extremes `kx < 2 * f + 1`: `f` ≤ 2²⁰, so the bound never wraps;
/// - `compose` (descending tile loops from `cy + 1` to `cy − 1`): `cy = y / core_h` ≤ the invocation index – small.
///
/// Parameter blocks outside these limits are refused before the upload (the processor computes instead).
fn trusted_module(device: &wgpu::Device, label: &str, source: &str) -> wgpu::ShaderModule {
    let mut checks = wgpu::ShaderRuntimeChecks::checked();
    checks.force_loop_bounding = false;
    // SAFETY: every loop of the shaders of this file ends for any buffer contents within the parameter limits that
    // `Params::loops_end` enforces before each upload (audit above); bounds checks stay on.
    unsafe {
        device.create_shader_module_trusted(
            wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) },
            checks,
        )
    }
}

fn gpu_error(error: impl std::fmt::Display) -> Error {
    Error::Gpu(error.to_string())
}

/// Parameter block, field by field like `struct Params` in `gpu.wgsl` (4-byte fields only).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Params {
    cols: u32,
    rows: u32,
    fcols: u32,
    frows: u32,
    core_w: u32,
    core_h: u32,
    halo_x: u32,
    halo_y: u32,
    grid_x: u32,
    grid_y: u32,
    img_w: u32,
    img_h: u32,
    img_stride: u32,
    tile_base: u32,
    batch: u32,
    bil_start: u32,
    kstep: u32,
    kcols: u32,
    krows: u32,
    subsample: u32,
    filter_half: u32,
    scaled: u32,
    smooth_edge: u32,
    accumulate: u32,
    match_first0: u32,
    match_last_cut: u32,
    db_radius: u32,
    db_end: u32,
    corr_radius: u32,
    color_mode: u32,
    perm_half: u32,
    perm_len: u32,
    dq_mask: u32,
    blend_border: u32,
    rcps_on: u32,
    /// Unused by `gpu.wgsl` (the residual is always scaled in the log domain); kept so that the block layout is unchanged.
    power: u32,
    d_taps: u32,
    d_phases: u32,
    d_tail: i32,
    d_half: u32,
    u_taps: u32,
    u_phases: u32,
    u_tail: i32,
    u_half: u32,
    off_exp: u32,
    off_edge: u32,
    off_dq: u32,
    off_perm: u32,
    off_dtab: u32,
    off_dhcol: u32,
    off_dhph: u32,
    off_dvrow: u32,
    off_utab: u32,
    off_uhcol: u32,
    off_uhph: u32,
    off_uvrow: u32,
    iso: f32,
    lut_scale: f32,
    edge_bias: f32,
    edge_max: f32,
    edge_factor: f32,
    db_weight: f32,
    w0: f32,
    w1: f32,
    w2: f32,
    epsilon: f32,
    nm0: f32,
    nm1: f32,
    nm2: f32,
    lambda: f32,
    kscale: f32,
    rcps_thr: f32,
    rcps_map_thr: f32,
    rcps_blend: f32,
    mixing: f32,
    color_mixing: f32,
    strength: f32,
    sharp_limit: f32,
    sharpen_amount: f32,
    /// graineo: blend after the bilateral filter (colour slider step 0/1), otherwise 1
    alpha: f32,
    model: [f32; 9],
    edge_model: [f32; 6],
    matrix: [f32; 9],
    /// `1 − alpha`, computed in f64
    alpha_rest: f32,
    /// Remap border of the edge map (8 per tile, 0 for the prefilter)
    edge_border: u32,
    /// Border of the local mean (8 per tile, 4 for the prefilter)
    lm_border: u32,
    /// Prefiltered image and its tile geometry (`copy_prefiltered`)
    pre_w: u32,
    pre_h: u32,
    pre_core_x: u32,
    pre_core_y: u32,
    pre_halo_x: u32,
    pre_halo_y: u32,
    /// graineo: colour slider "Off" (`restore_chroma`), 0/1
    chroma_off: u32,
    /// graineo: CA correction (`ca_shift`), 0/1, and its values (`CaTransform::gpu_values`)
    ca_on: u32,
    ca_v: [f32; 8],
    ca_flags: [f32; 6],
    ca_c: [f32; 12],
    /// graineo: residual band gains (`residual::texture_bands`), 0/1, fine and structure gain
    tex_on: u32,
    tex_fine: f32,
    tex_structure: f32,
}

// SAFETY: only u32/i32/f32 fields and arrays of f32 fields, `repr(C)`, no padding.
unsafe impl bytemuck::Zeroable for Params {}
unsafe impl bytemuck::Pod for Params {}

impl Params {
    /// Do the loops of `gpu.wgsl` end for this block (see [`trusted_module`])?
    fn loops_end(&self) -> bool {
        [self.cols, self.rows, self.fcols, self.frows, self.img_w, self.img_h, self.lm_border, self.bil_start, self.edge_border]
            .iter()
            .all(|&v| v <= LOOP_LIMIT)
            && self.core_w > 0
            && self.core_h > 0
    }
}

/// Process-wide shared GPU device with compiled pipelines and buffer cache.
struct Context {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: HashMap<&'static str, wgpu::ComputePipeline>,
    /// graineo: crop of the active area (image and detail image) for results kept on the card
    crop: (wgpu::BindGroupLayout, wgpu::ComputePipeline),
    /// graineo: readback buffers of the cropped result (counts, detail image), kept for the next call of that size
    crop_read: Mutex<Option<(u64, wgpu::Buffer, wgpu::Buffer, Option<x3f_base::gpu_host::Booking>)>>,
    /// graineo: the newest results handed to the host (`Cropped::card`), reused in turn: a new buffer of that size
    /// costs more than the whole crop (≈ 70 ms on an M1 Pro). The host keeps only the newest (see `Cropped::card`);
    /// the one reused is three results old, so a result handed over while another computation ran is safe too.
    /// Only while the host reads the result on the card (`x3f_base::gpu_host::keep_result`, a measuring switch in
    /// graineo); the host books the one it keeps.
    cards: Mutex<(usize, Vec<wgpu::Buffer>)>,
    layout0: wgpu::BindGroupLayout,
    layout1: wgpu::BindGroupLayout,
    dummies: Vec<wgpu::Buffer>,
    failure: Arc<Mutex<Option<String>>>,
    buffers: Option<(Key, Buffers)>,
    /// Work buffers of the whole-image prefilter (reduced size), only while needed.
    pre_buffers: Option<([usize; 2], PreBuffers)>,
    name: String,
    timestamps: bool,
    /// Image buffers directly mappable (shared memory), otherwise staging + readback buffer.
    mappable: bool,
    /// graineo: host GPU error count at the start of the current job (see `check`)
    job_errors: u64,
    /// graineo: on the host's device (`x3f_base::shared_device`): results may stay on the card for the host
    shared: bool,
    /// graineo: number of this context; images kept on the card belong to one (see `CardImage`)
    generation: u64,
    /// graineo: the kernels of the preparation on the card (`prepare`), built with the warm-up or on first use
    prepare: Option<std::result::Result<prepare::Kernels, String>>,
    /// graineo: start of the newest job (see [`cached`])
    used: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Key {
    image: usize,
    tiles: usize,
    tile_pixels: usize,
    batch: usize,
    cols: usize,
    rows: usize,
    sharp: usize,
}

struct Buffers {
    params: wgpu::Buffer,
    tabs: wgpu::Buffer,
    tabs_len: usize,
    image: wgpu::Buffer,
    /// Whole-image readback for results returned to the host's slice (`Output::Host`); graineo: made on the first
    /// such job, so the resident way (`Output::Crop`) never allocates it (≈ 193 MB for a Merrill)
    readback: std::sync::OnceLock<wgpu::Buffer>,
    store: wgpu::Buffer,
    sharp: wgpu::Buffer,
    work: wgpu::Buffer,
    smooth: wgpu::Buffer,
    filt: wgpu::Buffer,
    tmp: wgpu::Buffer,
    mono: wgpu::Buffer,
    mono2: wgpu::Buffer,
    aux: wgpu::Buffer,
    edge: wgpu::Buffer,
    nf: wgpu::Buffer,
    kbuf: wgpu::Buffer,
    means: wgpu::Buffer,
    rcbuf: wgpu::Buffer,
    /// graineo: unsmoothed tile B for the colour slider "Off"
    raw: wgpu::Buffer,
    /// graineo: the buffers above in the host's memory book (`x3f_base::gpu_host`); the whole-image readback books
    /// its own when it is made
    _booking: Option<x3f_base::gpu_host::Booking>,
    readback_booking: std::sync::OnceLock<Option<x3f_base::gpu_host::Booking>>,
}

impl Buffers {
    /// graineo: card memory of the buffers above without the readback: one list for what is booked and for what the
    /// owner reports.
    fn bytes(&self) -> u64 {
        [&self.params, &self.tabs, &self.image, &self.store, &self.sharp, &self.work, &self.smooth, &self.filt, &self.tmp, &self.mono, &self.mono2, &self.aux, &self.edge, &self.nf, &self.kbuf, &self.means, &self.rcbuf, &self.raw].iter().map(|b| b.size()).sum::<u64>()
    }
}

/// Buffers of the whole-image prefilter (RGB or mono at the reduced size).
struct PreBuffers {
    down: wgpu::Buffer,
    filt: wgpu::Buffer,
    tmp: wgpu::Buffer,
    aux: wgpu::Buffer,
    edge: wgpu::Buffer,
    nf: wgpu::Buffer,
    /// graineo: the buffers above in the host's memory book
    _booking: Option<x3f_base::gpu_host::Booking>,
}

type Shared = Mutex<Option<std::result::Result<Context, String>>>;
static GPU: Shared = Mutex::new(None);

impl Context {
    /// graineo: the host's device when it shares one (`x3f_base::shared_device`), otherwise an own device.
    fn new() -> std::result::Result<Self, String> {
        match x3f_base::shared_device::shared_device() {
            Some(host) => Self::on_device(host.device, host.queue, host.name, host.mappable, None),
            // graineo: a host that installed its device but has none now (no card, card switched off): no own device
            None if x3f_base::shared_device::installed() => Err(x3f_base::shared_device::NO_HOST_DEVICE.into()),
            None => Self::own(),
        }
    }

    /// graineo: the process's context, made on first use; a context refused only because the host had no device
    /// right now is not kept (the next job asks again).
    fn get(guard: &mut Option<std::result::Result<Context, String>>) -> &mut std::result::Result<Context, String> {
        if matches!(guard, Some(Err(e)) if e == x3f_base::shared_device::NO_HOST_DEVICE) {
            *guard = None;
        }
        // graineo: the host replaced its device after a loss: build again on the new one
        static BUILT_ON: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let generation = x3f_base::shared_device::generation();
        if BUILT_ON.swap(generation, std::sync::atomic::Ordering::AcqRel) != generation {
            *guard = None;
        }
        guard.get_or_insert_with(Context::new)
    }

    /// An own device on the chosen (or high-performance) card, with its own error and loss callbacks.
    fn own() -> std::result::Result<Self, String> {
        let instance = wgpu::Instance::new({
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu::Backends::METAL | wgpu::Backends::VULKAN | wgpu::Backends::DX12;
            desc
        });
        // graineo: the card chosen by the host program, if it is there
        let adapter = match x3f_base::adapter_pick::picked(&instance) {
            Some(a) => a,
            None => pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .map_err(|e| e.to_string())?,
        };
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu {
            return Err("adapter is a software renderer".into());
        }
        let supported = adapter.limits();
        let limits = wgpu::Limits {
            max_buffer_size: supported.max_buffer_size,
            max_storage_buffer_binding_size: supported.max_storage_buffer_binding_size,
            max_storage_buffers_per_shader_stage: 8,
            ..wgpu::Limits::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("SPP noise reduction"),
            // Timestamps only for the measuring mode (`X3F_SPP_GPU_PROFILE`); mappable
            // main buffers allow upload/readback without intermediate buffers with shared
            // memory (Apple).
            required_features: adapter.features()
                & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::MAPPABLE_PRIMARY_BUFFERS),
            required_limits: limits,
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let failure = Arc::new(Mutex::new(None));
        let errors = failure.clone();
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            errors
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert_with(|| error.to_string());
        }));
        let lost = failure.clone();
        device.set_device_lost_callback(move |reason, message| {
            // graineo: a lost device (driver reset, watchdog) is reported to the application
            if reason != wgpu::DeviceLostReason::Destroyed {
                x3f_base::GPU_DEVICE_LOST.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            *lost.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(format!("device lost ({reason:?}): {message}"));
        });
        let mappable = device
            .features()
            .contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS)
            && info.device_type == wgpu::DeviceType::IntegratedGpu;
        Self::on_device(device, queue, format!("{} ({:?})", info.name, info.backend), mappable, Some(failure))
    }

    /// Compiles the pipelines on `device`. `failure`: the error slot the own device's callbacks fill; `None` on the
    /// host's device, whose callbacks stay the host's (setup is checked in a validation scope, jobs through the
    /// host's error count).
    fn on_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        name: String,
        mappable: bool,
        failure: Option<Arc<Mutex<Option<String>>>>,
    ) -> std::result::Result<Self, String> {
        let limits = device.limits();
        if limits.max_storage_buffers_per_shader_stage < 8 {
            return Err("device allows too few storage buffers".into());
        }
        let shared = failure.is_none();
        let failure = failure.unwrap_or_default();
        let scope = shared.then(|| x3f_base::error_scope::ErrorScope::open(&device));
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SPP parameters"),
            entries: &[storage(0, true), storage(1, true)],
        });
        let layout1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SPP work buffers"),
            entries: &(0..6).map(|i| storage(i, false)).collect::<Vec<_>>(),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SPP"),
            bind_group_layouts: &[Some(&layout0), Some(&layout1)],
            immediate_size: 0,
        });
        let t_pipelines = Instant::now();
        let module = trusted_module(&device, "SPP gpu.wgsl", SHADER);
        let check = |failure: &Arc<Mutex<Option<String>>>| match failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        };
        check(&failure)?;
        // All pipelines once per device, built in parallel (the backend compiles each entry point on its own; on
        // Windows with DXC that is seconds when done one after the other).
        let build = |entry: &'static str, module: &wgpu::ShaderModule| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
        let jobs: Vec<(&'static str, &wgpu::ShaderModule)> =
            ENTRIES.iter().map(|&e| (e, &module)).collect();
        let built: Vec<(&'static str, wgpu::ComputePipeline)> = std::thread::scope(|scope| {
            let workers: Vec<_> = jobs
                .chunks(jobs.len().div_ceil(threads))
                .map(|part| {
                    scope.spawn(|| {
                        // graineo: on the host's device each worker checks its pipelines in its own validation scope
                        // (scopes belong to the thread that pushed them)
                        let scope = shared.then(|| x3f_base::error_scope::ErrorScope::open(&device));
                        let built = part.iter().map(|&(e, m)| (e, build(e, m))).collect::<Vec<_>>();
                        match scope.and_then(|s| s.pop()) {
                            Some(_) => Vec::new(),
                            None => built,
                        }
                    })
                })
                .collect();
            workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
        });
        check(&failure)?;
        if built.len() != jobs.len() {
            return Err("building the SPP pipelines failed".into());
        }
        let pipelines: HashMap<&'static str, wgpu::ComputePipeline> = built.into_iter().collect();
        if super::prof::enabled() {
            eprintln!(
                "SPP GPU   pipelines: {} built in {:.1} ms ({threads} threads)",
                jobs.len(),
                t_pipelines.elapsed().as_secs_f64() * 1e3
            );
        }
        let crop = {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SPP crop"),
                entries: &[storage(0, true), storage(1, true), storage(2, false), storage(3, true), storage(4, false)],
            });
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("SPP crop"), source: wgpu::ShaderSource::Wgsl(CROP_SHADER.into()) });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("SPP crop"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("SPP crop"),
                layout: Some(&pl),
                module: &module,
                entry_point: Some("crop"),
                compilation_options: Default::default(),
                cache: None,
            });
            (layout, pipeline)
        };
        let dummies = (0..6)
            .map(|i| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("SPP placeholder {i}")),
                    size: 16,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                })
            })
            .collect();
        let timestamps = device.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        if let Some(scope) = scope {
            if let Some(error) = scope.pop() {
                return Err(format!("{error:?}"));
            }
        }
        Ok(Self {
            device,
            queue,
            pipelines,
            crop,
            crop_read: Mutex::new(None),
            cards: Mutex::new((0, Vec::new())),
            layout0,
            layout1,
            dummies,
            failure,
            buffers: None,
            pre_buffers: None,
            name,
            timestamps,
            shared,
            mappable,
            job_errors: x3f_base::gpu_error_count::count(),
            generation: GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            prepare: None,
            used: Instant::now(),
        })
    }

    /// graineo: start of a job; GPU errors counted by the host from now on fail it (see `check`).
    fn begin_job(&mut self) {
        self.job_errors = x3f_base::gpu_error_count::count();
        self.used = Instant::now();
    }

    /// graineo: card memory of the cached buffers (work buffers, prefilter, readbacks; not the results handed out,
    /// which the host books).
    fn cached_bytes(&self) -> u64 {
        let work = self.buffers.as_ref().map_or(0, |(_, b)| {
            b.bytes()
                + b.readback.get().map_or(0, |r| r.size())
        });
        let pre = self.pre_buffers.as_ref().map_or(0, |(_, b)| [&b.down, &b.filt, &b.tmp, &b.aux, &b.edge, &b.nf].iter().map(|b| b.size()).sum::<u64>());
        let read = self.crop_read.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |(_, r, s, _)| r.size() + s.size());
        let prepared = prepare::READBACK.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |(b, _)| b.size());
        work + pre + read + prepared
    }

    /// graineo: drops every cached buffer (the next job makes them again).
    fn drop_cached(&mut self) {
        self.buffers = None;
        self.pre_buffers = None;
        *self.crop_read.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.cards.lock().unwrap_or_else(|e| e.into_inner()).1.clear();
        *prepare::READBACK.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn check(&self) -> Result<()> {
        match self
            .failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            Some(error) => Err(gpu_error(error)),
            // graineo: GPU work of this job was discarded (e.g. a command buffer aborted by the driver, which wgpu
            // does not report): the buffers may hold stale data, so the job fails and the CPU computes
            None if x3f_base::gpu_error_count::count() != self.job_errors => {
                Err(gpu_error("GPU work was discarded during this job"))
            }
            None => Ok(()),
        }
    }

    fn buffers(&mut self, key: Key, tabs_len: usize) -> &Buffers {
        let fits = matches!(&self.buffers, Some((k, b)) if *k == key && b.tabs_len >= tabs_len);
        if !fits {
            // Free old buffers first (memory!).
            self.buffers = None;
            let device = &self.device;
            let mappable = self.mappable;
            let make = |label: &str, floats: usize, usage: wgpu::BufferUsages| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: (floats.max(4) * 4) as u64,
                    usage,
                    mapped_at_creation: false,
                })
            };
            use wgpu::BufferUsages as U;
            let rw = U::STORAGE | U::COPY_DST | U::COPY_SRC;
            let tile_rgb = key.batch * key.tile_pixels * 3;
            let tile_mono = key.batch * key.tile_pixels;
            let kmap = 2 * key.batch * (key.cols.div_ceil(32) * key.rows.div_ceil(32));
            let buffers = Buffers {
                params: make(
                    "SPP parameters",
                    // one block per batch (at most 64) plus one for the prefilter
                    65 * PARAM_STRIDE / 4,
                    U::STORAGE | U::COPY_DST,
                ),
                // Room to spare: with and without prefilter the table lengths differ, and a
                // change must not rebuild all work buffers.
                tabs: make(
                    "SPP tables",
                    tabs_len + TABS_RESERVE,
                    U::STORAGE | U::COPY_DST,
                ),
                tabs_len: tabs_len + TABS_RESERVE,
                image: make(
                    "SPP image",
                    key.image,
                    // graineo: COPY_DST for a prepared image kept on the card (`CardImage`)
                    if mappable {
                        U::STORAGE | U::MAP_WRITE | U::COPY_SRC | U::COPY_DST
                    } else {
                        rw
                    },
                ),
                // Readback via a separate buffer: reading from the mapped image buffer
                // itself was measured to be considerably slower (≈ 70 instead of ≈ 10 ms).
                readback: std::sync::OnceLock::new(),
                store: make("SPP tile store", key.tiles * key.tile_pixels * 3, rw),
                sharp: make("SPP sharpening image", key.sharp, rw),
                work: make("SPP work", tile_rgb, rw),
                smooth: make("SPP smooth", tile_rgb, rw),
                filt: make("SPP filt", tile_rgb, rw),
                tmp: make("SPP tmp", tile_rgb, rw),
                mono: make("SPP mono", tile_mono, rw),
                mono2: make("SPP mono2", tile_mono, rw),
                aux: make("SPP aux", tile_mono, rw),
                edge: make("SPP edge", tile_mono, rw),
                nf: make("SPP nf", tile_mono, rw),
                kbuf: make("SPP kernel map", kmap, rw),
                means: make("SPP column means", key.batch * MAX_BANDS * key.cols * 6, rw),
                rcbuf: make("SPP RCPS counters", key.batch * (key.rows + key.cols), rw),
                raw: make("SPP raw (colour off)", tile_rgb, rw),
                _booking: None,
                readback_booking: std::sync::OnceLock::new(),
            };
            let bytes = buffers.bytes();
            let buffers = Buffers { _booking: x3f_base::gpu_host::book(bytes, false), ..buffers };
            self.buffers = Some((key, buffers));
        }
        &self.buffers.as_ref().unwrap().1
    }

    /// Prepares the prefilter buffers for the reduced size (kept between calls).
    fn pre_buffers(&mut self, size: [usize; 2]) {
        if matches!(&self.pre_buffers, Some((s, _)) if *s == size) {
            return;
        }
        self.pre_buffers = None;
        let device = &self.device;
        let [w, h] = size;
        let make = |label: &str, floats: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: (floats.max(4) * 4) as u64,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        let buffers = PreBuffers {
            down: make("SPP prefilter down", w * h * 3),
            filt: make("SPP prefilter result", w * h * 3),
            tmp: make("SPP prefilter tmp", w * h * 3),
            aux: make("SPP prefilter aux", w * h),
            edge: make("SPP prefilter edge", w * h),
            nf: make("SPP prefilter nf", w * h),
            _booking: None,
        };
        let b = &buffers;
        let bytes: u64 = [&b.down, &b.filt, &b.tmp, &b.aux, &b.edge, &b.nf].iter().map(|b| b.size()).sum();
        let buffers = PreBuffers { _booking: x3f_base::gpu_host::book(bytes, false), ..buffers };
        self.pre_buffers = Some((size, buffers));
    }
}

/// One kernel invocation: entry point, buffer assignment b0…b5, grid size.
struct Step<'a> {
    entry: &'static str,
    slots: Vec<&'a wgpu::Buffer>,
    groups: [u32; 3],
}

fn step<'a>(
    entry: &'static str,
    slots: Vec<&'a wgpu::Buffer>,
    groups: [u32; 3],
    stage: &'static str,
) -> (Step<'a>, &'static str) {
    (
        Step {
            entry,
            slots,
            groups,
        },
        stage,
    )
}

fn groups2(w: usize, h: usize, batch: usize) -> [u32; 3] {
    [w.div_ceil(16) as u32, h.div_ceil(16) as u32, batch as u32]
}

fn groups1(n: usize, batch: usize) -> [u32; 3] {
    [n.div_ceil(64) as u32, 1, batch as u32]
}

/// Precomputed column/row starts of one `resample_image` direction.
struct ResampleTables {
    hcol: Vec<f32>,
    hph: Vec<f32>,
    vrow: Vec<f32>,
}

fn resample_tables(params: &ResampleParams, width: usize, rows: usize) -> ResampleTables {
    let taps = params.kernel_x as usize;
    let phases = params.kernel_y as usize;
    let half = taps / 2;
    let mut hcol = Vec::with_capacity((half + 1) * width);
    let mut hph = Vec::with_capacity((half + 1) * width);
    // Kind 0: normal row (phase 0); kind k ≥ 1: k-th initial row whose phase
    // continues across row boundaries as in the CPU version.
    for kind in 0..=half {
        let mut phase = if kind == 0 {
            0
        } else {
            ((kind - 1) * width) % phases
        };
        let mut column = i64::from(params.tail);
        for _ in 0..width {
            hcol.push(column as f32);
            hph.push(phase as f32);
            column += i64::from(params.offsets[phase]);
            phase = (phase + 1) % phases;
        }
    }
    let mut vrow = Vec::with_capacity(rows);
    let mut start = i64::from(params.tail);
    for y in 0..rows {
        vrow.push(start as f32);
        start += i64::from(params.offsets[y % phases]);
    }
    ResampleTables { hcol, hph, vrow }
}

fn scaled_dimension(dimension: usize, scale: f32) -> usize {
    (((dimension as f32) as f64 * f64::from(scale)).ceil() as usize + 1) & !1
}

/// Large `memcpy` (upload/readback). Runs on the calling thread on purpose: it is called while the global GPU lock is
/// held, and a rayon parallel loop there lets the waiting thread steal another job that wants the same lock – the
/// thread then waits for itself (deadlock seen with two offline copies and a foreground image at once).
/// graineo: large copies split over a few scoped threads of their own (no rayon, see above; one memcpy stream
/// reaches only part of the memory bandwidth of unified-memory machines).
const COPY_PART: usize = 8 << 20;

fn copy_threads(len: usize) -> usize {
    (len / COPY_PART).clamp(1, 4)
}

fn parallel_copy(destination: &mut [u8], source: &[u8]) {
    let part = source.len().div_ceil(copy_threads(source.len())).max(1);
    if part >= source.len() {
        destination.copy_from_slice(source);
        return;
    }
    std::thread::scope(|scope| {
        for (d, s) in destination.chunks_mut(part).zip(source.chunks(part)) {
            scope.spawn(move || d.copy_from_slice(s));
        }
    });
}

/// graineo: [`parallel_copy`] into memory not yet initialised (every byte of `destination` is written).
fn parallel_copy_uninit(destination: &mut [std::mem::MaybeUninit<u8>], source: &[u8]) {
    assert_eq!(destination.len(), source.len());
    fn fill(d: &mut [std::mem::MaybeUninit<u8>], s: &[u8]) {
        // SAFETY: same length, distinct allocations; writing initialises the destination
        unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), d.as_mut_ptr().cast::<u8>(), s.len()) };
    }
    let part = source.len().div_ceil(copy_threads(source.len())).max(1);
    std::thread::scope(|scope| {
        for (d, s) in destination.chunks_mut(part).zip(source.chunks(part)) {
            scope.spawn(move || fill(d, s));
        }
    });
}

/// [`parallel_copy`] into a write-only mapped view (upload).
fn parallel_upload(mut destination: wgpu::WriteOnly<'_, [u8]>, source: &[u8]) {
    let part = source.len().div_ceil(copy_threads(source.len())).max(1);
    if part >= source.len() {
        destination.copy_from_slice(source);
        return;
    }
    // a disjoint part of the mapped bytes, sent like a `&mut [u8]` (wgpu requires a sized `T` for `Send`)
    struct Part<'a>(wgpu::WriteOnly<'a, [u8]>);
    // SAFETY: exclusive access to bytes no other part covers, as `&mut [u8]`, which is `Send`
    unsafe impl Send for Part<'_> {}
    fn fill(mut d: Part<'_>, s: &[u8]) {
        d.0.copy_from_slice(s);
    }
    std::thread::scope(|scope| {
        for s in source.chunks(part) {
            let (d, rest) = destination.split_at(s.len());
            destination = rest;
            let d = Part(d);
            scope.spawn(move || fill(d, s));
        }
    });
}

/// Is the GPU path implemented for these parameters?
pub fn supports(noise: &NoiseParams) -> bool {
    // graineo: all parameter combinations are implemented: the whole-image prefilter
    // (`scale <= 0.54`), the blend after the bilateral filter (colour slider step 0/1,
    // `alpha ≠ 1`), colour slider "Off" (`chroma_off`, kernel `restore_chroma`) and the CA
    // correction (`ca_shift`). RCPS (`rcps_blending ≠ 0`) runs on the GPU as well:
    // not bit-exact, because a mask bit flipped by f32 rounding shifts the
    // scrambling up to the end of the tile, but only different noise in the finished image
    // (ΔE00 mean ≤ 0.012 over ISO 800–6400).
    // graineo: the alternative CA form (test switch) runs on the CPU only
    noise.alpha.is_finite() && !x3f_base::merrill_new::active("ca")
}

/// graineo addition: can this device bind an image of `floats` f32 whole (the kernels, the preparation and the cropping
/// bind the image as one storage buffer)?
pub fn fits_binding(device: &wgpu::Device, floats: usize) -> bool {
    let bytes = (floats.max(1) * 4) as u64;
    let limits = device.limits();
    bytes <= limits.max_buffer_size && bytes <= u64::from(limits.max_storage_buffer_binding_size)
}

/// Name of the GPU adapter or error message (for diagnostics and the measuring tool).
pub fn adapter() -> std::result::Result<String, String> {
    let name = {
        let mut guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
        match Context::get(&mut guard) {
            Ok(ctx) => Ok(ctx.name.clone()),
            Err(e) => Err(e.clone()),
        }
    };
    // graineo: the preparation's kernels too, so that the first Merrill of a session does not build them
    prepare::warm_up();
    name
}

/// Frees the cached work buffers (≈ 0.9 GB at 4928×3264), waiting for a running job;
/// device and compiled shaders are kept.
pub fn release() {
    let mut guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_mut() {
        Some(Ok(ctx)) => ctx.drop_cached(),
        _ => *prepare::READBACK.lock().unwrap_or_else(|e| e.into_inner()) = None,
    }
}

/// graineo addition: the cached buffers as the host's memory owner sees them: their bytes on the card and the start of
/// the newest job that used them. `None` when nothing is cached or a job runs right now (they are busy).
pub fn cached() -> Option<(u64, Instant)> {
    let guard = GPU.try_lock().ok()?;
    let Some(Ok(ctx)) = guard.as_ref() else { return None };
    let bytes = ctx.cached_bytes();
    (bytes > 0).then_some((bytes, ctx.used))
}

/// graineo addition: frees the cached buffers unless a job runs right now (the host's memory owner, which must never
/// wait for a job: it may be called while one books its buffers); the bytes freed.
pub fn release_if_idle() -> u64 {
    let Ok(mut guard) = GPU.try_lock() else { return 0 };
    let Some(Ok(ctx)) = guard.as_mut() else { return 0 };
    let bytes = ctx.cached_bytes();
    ctx.drop_cached();
    bytes
}

/// graineo addition: results of the noise reduction left on the card for the host right now (tests: 0 while the
/// host does not read them there).
pub fn results_on_card() -> usize {
    let guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(Ok(ctx)) => ctx.cards.lock().unwrap_or_else(|e| e.into_inner()).1.len(),
        _ => 0,
    }
}

/// GPU version of `process::spp::denoise_image` (same contract: `data` is only
/// overwritten on success).
#[allow(clippy::too_many_arguments)]
pub fn denoise_image(
    data: &mut [f32],
    stride: usize,
    size: [usize; 2],
    active: [usize; 4],
    noise: &NoiseParams,
    pipeline: &Pipeline,
    control: Control<'_>,
) -> Result<Vec<i16>> {
    let len = data.len();
    match run(Input::Host, Output::Host(data), len, stride, size, active, noise, pipeline, control)? {
        Done::Host(sharp) => Ok(sharp),
        Done::Crop(_) => unreachable!("a host output returns the sharpening image"),
    }
}

/// graineo: copies the active area of the finished image (RGB f32, `stride` floats per row) and of the detail image
/// (i32, `width` per row) into buffers of the area's size. p: left, top, width, height, stride, image width.
const CROP_SHADER: &str = r#"
@group(0) @binding(0) var<storage, read> p: array<u32, 6>;
@group(0) @binding(1) var<storage, read> image: array<f32>;
@group(0) @binding(2) var<storage, read_write> counts: array<f32>;
@group(0) @binding(3) var<storage, read> sharp: array<i32>;
@group(0) @binding(4) var<storage, read_write> sharp_out: array<i32>;
@compute @workgroup_size(16, 16)
fn crop(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= p[2] || g.y >= p[3]) { return; }
    let y = p[1] + g.y;
    let x = p[0] + g.x;
    let s = y * p[4] + x * 3u;
    let d = (g.y * p[2] + g.x) * 3u;
    counts[d] = image[s];
    counts[d + 1u] = image[s + 1u];
    counts[d + 2u] = image[s + 2u];
    sharp_out[g.y * p[2] + g.x] = sharp[y * p[5] + x];
}
"#;

/// graineo: results on the card reused in turn (see `Context::cards`).
const CARDS: usize = 3;

/// graineo: the buffer type of results left on the card (`Cropped::card`).
pub use wgpu::Buffer as CardBuffer;

/// graineo addition: the prepared sensor image (interleaved RGB, `stride` floats per row) kept on the card of the
/// noise reduction, uploaded once per photo ([`upload_prepared`]) so that every later noise reduction of the photo
/// starts from it without a processor copy and an upload.
pub struct CardImage {
    buffer: wgpu::Buffer,
    len: usize,
    /// the context the buffer belongs to (a new device after a failure needs a new upload)
    generation: u64,
    /// graineo: brightness of the uploaded image ([`level`])
    level: f32,
    /// graineo: the buffer in the host's memory book (resident: kept for the photo's later jobs)
    _booking: Option<x3f_base::gpu_host::Booking>,
}

/// graineo: mean of every 997th value of an image, `NAN` when one of them is not a number.
fn level(data: &[f32]) -> f32 {
    let (sum, n) = data.iter().step_by(997).fold((0f64, 0u32), |(s, n), v| (s + f64::from(*v), n + 1));
    (sum / f64::from(n.max(1))) as f32
}

/// graineo: refuses a result whose brightness has nothing to do with that of its input. A driver can translate a
/// kernel wrongly without any error (Radeon R9 M370X with Direct3D: black images); the noise reduction keeps the
/// brightness, so such a result is told apart safely and the processor computes the photo.
fn plausible(input: f32, result: &[f32]) -> Result<()> {
    let result = level(result);
    let near = result.is_finite() && result < input.abs().max(DARK) * FAR && result > input / FAR;
    if near || (input < DARK && result.is_finite() && result.abs() < DARK * FAR) {
        return Ok(());
    }
    Err(gpu_error(format!("implausible result (brightness {result} from {input}): the graphics card computed wrongly")))
}

/// Brightness (counts) below which a dark image says nothing about its result, and the factor a result may lie apart.
const DARK: f32 = 50.0;
const FAR: f32 = 20.0;

impl CardImage {
    /// Card memory held (bytes).
    pub fn bytes(&self) -> usize {
        self.len * 4
    }

    /// Is the buffer on the device the noise reduction uses now?
    pub fn current(&self) -> bool {
        let guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
        matches!(guard.as_ref(), Some(Ok(ctx)) if ctx.generation == self.generation)
    }
}

static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// graineo addition: uploads the prepared sensor image to the card of the noise reduction, to be kept
/// ([`CardImage`]). Only on the host's device (`x3f_base::shared_device`), where the card's memory is accounted by
/// the host; an own device keeps the per-call upload.
pub fn upload_prepared(data: &[f32]) -> Result<CardImage> {
    let mut guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let ctx = Context::get(&mut guard).as_mut().map_err(|e| gpu_error(e.clone()))?;
    if !ctx.shared {
        return Err(gpu_error("no shared device"));
    }
    ctx.check()?;
    ctx.begin_job();
    let bytes = (data.len().max(1) * 4) as u64;
    // the preparation and the cropping bind the kept image whole: it must also fit one storage binding (software
    // renderers allow 128 MiB, less than a Merrill image); larger images are prepared on the processor
    if !fits_binding(&ctx.device, data.len()) {
        return Err(gpu_error("prepared image larger than a buffer binding"));
    }
    let buffer = ctx.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("SPP prepared image (kept)"),
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    ctx.queue.write_buffer(&buffer, 0, bytemuck::cast_slice(data));
    ctx.check()?;
    Ok(CardImage { _booking: x3f_base::gpu_host::book(buffer.size(), true), buffer, len: data.len(), level: level(data), generation: ctx.generation })
}

/// graineo addition: the result of [`denoise_kept`]: the active area as RGB counts and the detail image "L" of the
/// same size, read back, and – on the host's device – the same counts left on the card (`card`, f32 interleaved,
/// `width × height × 3`) for the host's next stages.
pub struct Cropped {
    pub data: Vec<f32>,
    pub sharp_l: Vec<i16>,
    pub width: usize,
    pub height: usize,
    /// Reused for the third result after this one: the host keeps only the newest result on the card.
    pub card: Option<wgpu::Buffer>,
}

/// graineo addition: the noise reduction of the prepared image kept on the card (`kept`, the whole sensor area of
/// `size`, `stride` floats per row), returning only the active area (left, top, right, bottom). Same stages and
/// arithmetic as [`denoise_image`]; the kept image is not changed.
#[allow(clippy::too_many_arguments)]
pub fn denoise_kept(
    kept: &CardImage,
    stride: usize,
    size: [usize; 2],
    active: [usize; 4],
    noise: &NoiseParams,
    pipeline: &Pipeline,
    control: Control<'_>,
) -> Result<Cropped> {
    match run(Input::Card(kept), Output::Crop(active), kept.len, stride, size, active, noise, pipeline, control)? {
        Done::Crop(c) => {
            plausible(kept.level, &c.data)?;
            Ok(c)
        }
        Done::Host(_) => unreachable!("a cropped output returns the active area"),
    }
}

/// Where the prepared image of a job comes from.
enum Input<'a> {
    /// the host's slice (the `Output::Host` buffer, uploaded per call)
    Host,
    /// kept on the card
    Card(&'a CardImage),
}

/// What a job returns.
enum Output<'a> {
    /// the whole image written back into the host's slice, the whole detail image
    Host(&'a mut [f32]),
    /// the active area only (left, top, right, bottom)
    Crop([usize; 4]),
}

enum Done {
    Host(Vec<i16>),
    Crop(Cropped),
}

#[allow(clippy::too_many_arguments)]
fn run(
    input: Input<'_>,
    output: Output<'_>,
    len: usize,
    stride: usize,
    size: [usize; 2],
    active: [usize; 4],
    noise: &NoiseParams,
    pipeline: &Pipeline,
    control: Control<'_>,
) -> Result<Done> {
    control.check()?;
    if !supports(noise) {
        return Err(gpu_error(
            "these parameters are not implemented on the GPU",
        ));
    }
    let timing = super::prof::enabled();
    let profile = x3f_base::spp_switches::gpu_profile();
    let t0 = Instant::now();
    let mut guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = guard.is_none();
    let ctx = Context::get(&mut guard)
        .as_mut()
        .map_err(|e| gpu_error(e.clone()))?;
    if timing && fresh {
        eprintln!(
            "SPP GPU   initialisation (device + compiling {} shaders): {:.1} ms [{}]",
            ENTRIES.len(),
            t0.elapsed().as_secs_f64() * 1e3,
            ctx.name
        );
    }
    ctx.check()?;
    // graineo: the kernels bind the whole image; a device with smaller storage bindings (software renderers: 128 MiB)
    // is refused here instead of raising invalid bind groups for every tile
    if !fits_binding(&ctx.device, len) {
        return Err(gpu_error("image larger than a storage buffer binding of this device"));
    }
    ctx.begin_job();
    let view = pipeline.gpu_view();
    let p = view.params;
    let layout = TileLayout::new(size, crate::tiling::TILE_GRID, [crate::tiling::TILE_HALO; 2])?;
    let [cols, rows] = layout.tile;
    let scaled = p.scale != 1.0;
    let (fcols, frows) = if scaled {
        (
            scaled_dimension(cols, p.scale),
            scaled_dimension(rows, p.scale),
        )
    } else {
        (cols, rows)
    };
    let half_filter = p.filter_size as usize / 2;
    if cols <= p.filter_size as usize + 1 || rows / 40 > MAX_BANDS || stride * size[1] > len
    {
        return Err(gpu_error("tile geometry not supported"));
    }
    // Whole-image prefilter, same condition as on the CPU: reduced size and tile halo.
    let prefilter = f64::from(p.scale) <= 0.54;
    let pre_size = size.map(|n| scaled_dimension(n, p.scale));
    let pre_halo = layout.halo.map(|h| (h as f64 * f64::from(p.scale)) as usize);
    let pre_core = [pre_size[0] / layout.grid[0], pre_size[1] / layout.grid[1]];
    if prefilter {
        let tile = [fcols, frows];
        let invalid = stride % 3 != 0
            || pre_size[1] < 5
            || p.filter_size as usize / 2 >= pre_size[0]
            || (0..2).any(|i| {
                pre_halo[i] > pre_core[i]
                    || pre_core[i] == 0
                    || tile[i] < pre_core[i] + 2 * pre_halo[i]
            });
        if invalid {
            return Err(gpu_error("prefilter geometry not supported"));
        }
    }
    let batch = x3f_base::spp_switches::gpu_batch()
        .unwrap_or(BATCH)
        .clamp(1, 64);
    let tiles = layout.grid[0] * layout.grid[1];

    // Tables: exp LUT, edge LUT, ColorDQ, permutation, resampling.
    let mut tabs: Vec<f32> = Vec::new();
    let mut prm = Params::default();
    let mut pre_off = [0_u32; 3];
    prm.off_exp = tabs.len() as u32;
    tabs.extend_from_slice(view.exp_lut);
    prm.off_edge = tabs.len() as u32;
    tabs.extend_from_slice(view.edge_lut);
    prm.off_dq = tabs.len() as u32;
    for table in view.color_dq {
        tabs.extend(table.iter().map(|&v| f32::from(v)));
    }
    prm.dq_mask = (view.color_dq[0].len() - 1) as u32;
    prm.off_perm = tabs.len() as u32;
    tabs.extend(view.permutation.iter().map(|&v| v as f32));
    prm.perm_len = view.permutation.len() as u32;
    if scaled {
        let (down, up) = view
            .resample
            .ok_or_else(|| gpu_error("resampling parameters missing"))?;
        let dt = resample_tables(down, fcols, frows);
        let ut = resample_tables(up, cols, rows);
        let mut push = |values: &[f32]| {
            let offset = tabs.len() as u32;
            tabs.extend_from_slice(values);
            offset
        };
        prm.off_dtab = push(&down.table);
        if prefilter {
            let whole = resample_tables(down, pre_size[0], pre_size[1]);
            pre_off = [push(&whole.hcol), push(&whole.hph), push(&whole.vrow)];
        }
        prm.off_dhcol = push(&dt.hcol);
        prm.off_dhph = push(&dt.hph);
        prm.off_dvrow = push(&dt.vrow);
        prm.off_utab = push(&up.table);
        prm.off_uhcol = push(&ut.hcol);
        prm.off_uhph = push(&ut.hph);
        prm.off_uvrow = push(&ut.vrow);
        (prm.d_taps, prm.d_phases, prm.d_tail, prm.d_half) =
            (down.kernel_x, down.kernel_y, down.tail, down.kernel_x / 2);
        (prm.u_taps, prm.u_phases, prm.u_tail, prm.u_half) =
            (up.kernel_x, up.kernel_y, up.tail, up.kernel_x / 2);
    }
    prm.cols = cols as u32;
    prm.rows = rows as u32;
    prm.fcols = fcols as u32;
    prm.frows = frows as u32;
    prm.core_w = layout.core[0] as u32;
    prm.core_h = layout.core[1] as u32;
    prm.halo_x = layout.halo[0] as u32;
    prm.halo_y = layout.halo[1] as u32;
    prm.grid_x = layout.grid[0] as u32;
    prm.grid_y = layout.grid[1] as u32;
    prm.img_w = size[0] as u32;
    prm.img_h = size[1] as u32;
    prm.img_stride = stride as u32;
    prm.bil_start = half_filter as u32;
    prm.kstep = 32;
    prm.kcols = fcols.div_ceil(32) as u32;
    prm.krows = frows.div_ceil(32) as u32;
    prm.subsample = u32::from(p.subsample);
    prm.filter_half = if p.filter_size >= 2 {
        half_filter as u32
    } else {
        0
    };
    prm.scaled = u32::from(scaled);
    prm.smooth_edge = u32::from(p.smooth_edge);
    prm.accumulate = u32::from(p.accumulate);
    prm.match_first0 = active[1] as u32;
    prm.match_last_cut = (size[1] - active[3]) as u32;
    // match_col_offsets: the window follows the banding step (27 in the middle), phase 2.
    let match_filter = p.banding_filter_size();
    prm.db_radius = (match_filter / 2) as u32;
    prm.db_end = (cols + match_filter / 2).saturating_sub(match_filter | 1) as u32;
    prm.corr_radius = (match_filter.saturating_sub(1) / 2) as u32;
    prm.color_mode = u32::from(p.color_mixing > 0.0);
    prm.perm_half = p.perm_half;
    prm.blend_border = 4;
    prm.rcps_on = u32::from(p.rcps_blending != 0.0);
    prm.iso = p.iso;
    prm.lut_scale = view.lut_scale;
    prm.edge_bias = p.edge_bias;
    prm.edge_max = view.edge_max;
    prm.edge_factor = view.edge_factor;
    prm.db_weight = 2047.0 / (8.0 / p.column_noise_scale);
    [prm.w0, prm.w1, prm.w2] = view.channel_weights;
    prm.epsilon = p.epsilon;
    let nm = p.intensity_model.map(|v| v * p.aniso_noise_scale);
    [prm.nm0, prm.nm1, prm.nm2] = nm;
    prm.lambda = p.lambda;
    let k = (p.aniso_k as i32).wrapping_mul(p.aniso_k as i32);
    prm.kscale = 1.0 / k as f32;
    // Note the naming: the mask (mm_v) uses `rcps_map_threshold`, the blending
    // (rc_blend) `rcps_threshold`, as in `Pipeline::process_tile`.
    prm.rcps_thr = p.rcps_map_threshold;
    prm.rcps_map_thr = p.rcps_threshold;
    prm.rcps_blend = p.rcps_blending;
    prm.mixing = p.mixing;
    prm.color_mixing = p.color_mixing;
    prm.strength = p.residual_strength;
    prm.sharp_limit = p.iso;
    prm.sharpen_amount = p.sharpen_amount;
    prm.alpha = p.alpha;
    prm.alpha_rest = (1.0 - f64::from(p.alpha)) as f32;
    prm.edge_border = 8;
    prm.lm_border = 8;
    prm.pre_w = pre_size[0] as u32;
    prm.pre_h = pre_size[1] as u32;
    prm.pre_core_x = pre_core[0] as u32;
    prm.pre_core_y = pre_core[1] as u32;
    prm.pre_halo_x = pre_halo[0] as u32;
    prm.pre_halo_y = pre_halo[1] as u32;
    prm.chroma_off = u32::from(p.chroma_off);
    if p.texture != [1.0, 1.0] {
        prm.tex_on = 1;
        [prm.tex_fine, prm.tex_structure] = p.texture;
    }
    if let Some(ca) = view.ca {
        prm.ca_on = 1;
        (prm.ca_v, prm.ca_flags, prm.ca_c) = ca.gpu_values();
    }
    for k in 0..3 {
        for c in 0..3 {
            prm.model[k * 3 + c] = p.color_model[k][c] as f32;
            prm.matrix[k * 3 + c] = view.matrix[k][c] as f32;
        }
    }
    for k in 0..2 {
        for c in 0..3 {
            prm.edge_model[k * 3 + c] = view.edge_model[k][c] as f32;
        }
    }

    let key = Key {
        image: stride * size[1],
        tiles,
        tile_pixels: cols * rows,
        batch,
        cols,
        rows,
        sharp: size[0] * size[1],
    };
    let t_setup = Instant::now();
    let tabs_len = tabs.len();
    ctx.buffers(key, tabs_len);
    if prefilter {
        ctx.pre_buffers(pre_size);
    }
    let ctx = &*ctx;
    let b = &ctx.buffers.as_ref().unwrap().1;
    let pre = (prefilter).then(|| &ctx.pre_buffers.as_ref().unwrap().1);
    let device = &ctx.device;
    let queue = &ctx.queue;
    queue.write_buffer(&b.tabs, 0, bytemuck::cast_slice(&tabs));
    let wait = |what: &str| -> Result<()> {
        let started = Instant::now();
        loop {
            control.check()?;
            ctx.check()?;
            match device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_millis(5)),
            }) {
                Ok(status) if status.is_queue_empty() => return Ok(()),
                Ok(_) | Err(wgpu::PollError::Timeout) => {}
                Err(error) => return Err(gpu_error(error)),
            }
            if started.elapsed() > Duration::from_secs(60) {
                return Err(gpu_error(format!("GPU timeout during {what}")));
            }
        }
    };
    // Mapping a buffer (blocking, cancellable).
    // graineo: waits for the buffer's own last use (the mapping's callback), not for an empty queue: on the host's
    // shared device other paths keep the queue busy, and waiting for it to run empty held this job behind all of
    // them. A cancelled or failed wait aborts the pending mapping (see `map_cancellable`).
    let map = |buffer: &wgpu::Buffer, bytes: u64, mode: wgpu::MapMode| -> Result<()> {
        map_cancellable(device, buffer, bytes, mode, || {
            control.check()?;
            ctx.check()
        })
    };
    // graineo: submits of the tile batches in flight at most (the next one is recorded while these run): the queue of
    // the shared device holds little of this job, so a cancelled job stops after the batches in flight and a job
    // of another path does not wait behind the whole photo
    let mut in_flight: std::collections::VecDeque<wgpu::SubmissionIndex> = std::collections::VecDeque::new();
    let image_bytes = (stride * size[1] * 4) as u64;
    // Upload (≈ 193 MB), copied in parallel: directly into the mapped image buffer
    // or into the staging area of the queue.
    if let Input::Card(kept) = input {
        // graineo: the kept prepared image is copied on the card (it stays unchanged for the next call)
        if kept.generation != ctx.generation {
            return Err(gpu_error("kept image from another device"));
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&kept.buffer, 0, &b.image, 0, image_bytes);
        queue.submit([encoder.finish()]);
    } else if let (true, Output::Host(data)) = (ctx.mappable, &output) {
        map(&b.image, image_bytes, wgpu::MapMode::Write)?;
        {
            let mut view = b.image.slice(..image_bytes).get_mapped_range_mut().map_err(gpu_error)?;
            parallel_upload(view.slice(..), bytemuck::cast_slice(&data[..stride * size[1]]));
        }
        b.image.unmap();
    } else if let Output::Host(data) = &output {
        let mut view = queue
            .write_buffer_with(&b.image, 0, wgpu::BufferSize::new(image_bytes).unwrap())
            .ok_or_else(|| gpu_error("staging buffer not available"))?;
        parallel_upload(view.slice(..), bytemuck::cast_slice(&data[..stride * size[1]]));
    } else {
        return Err(gpu_error("no input image"));
    }
    // Parameter blocks of all batches (separate offset per batch → a single submit).
    let n = batch;
    let batches: Vec<usize> = (0..tiles).step_by(n).collect();
    let mut block = vec![0_u8; (batches.len() + 1) * PARAM_STRIDE];
    if !prm.loops_end() {
        return Err(gpu_error("parameters outside the range the shader loops are checked for"));
    }
    for (i, &first) in batches.iter().enumerate() {
        prm.tile_base = first as u32;
        prm.batch = n.min(tiles - first) as u32;
        block[i * PARAM_STRIDE..][..std::mem::size_of::<Params>()]
            .copy_from_slice(bytemuck::bytes_of(&prm));
    }
    if prefilter {
        // Parameter block of the prefilter: the reduced image as "filter grid", the source
        // as full grid, one batch, borders of the whole-image variant.
        let mut whole = prm;
        whole.cols = (stride / 3) as u32;
        whole.rows = size[1] as u32;
        whole.fcols = pre_size[0] as u32;
        whole.frows = pre_size[1] as u32;
        whole.tile_base = 0;
        whole.batch = 1;
        whole.edge_border = 0;
        whole.lm_border = 4;
        [whole.off_dhcol, whole.off_dhph, whole.off_dvrow] = pre_off;
        if !whole.loops_end() {
            return Err(gpu_error("prefilter parameters outside the range the shader loops are checked for"));
        }
        block[batches.len() * PARAM_STRIDE..][..std::mem::size_of::<Params>()]
            .copy_from_slice(bytemuck::bytes_of(&whole));
    }
    queue.write_buffer(&b.params, 0, &block);
    let group0: Vec<wgpu::BindGroup> = (0..=batches.len())
        .map(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("SPP group 0"),
                layout: &ctx.layout0,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &b.params,
                            offset: (i * PARAM_STRIDE) as u64,
                            size: wgpu::BufferSize::new(std::mem::size_of::<Params>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: b.tabs.as_entire_binding(),
                    },
                ],
            })
        })
        .collect();
    // Process tiles directly in the store if their batch ranges are suitably
    // aligned (otherwise work buffer + copy).
    let tile_bytes = (cols * rows * 3 * 4) as u64;
    let align = u64::from(device.limits().min_storage_buffer_offset_alignment);
    let in_store = (n as u64 * tile_bytes) % align == 0;
    let mut bind_cache: HashMap<(Vec<usize>, usize), wgpu::BindGroup> = HashMap::new();
    // `batch`: batch index; only relevant for the slot `work` (→ range of the tile store).
    let mut bind = |slots: &[&wgpu::Buffer], batch: usize| -> wgpu::BindGroup {
        let ids: Vec<usize> = slots.iter().map(|b| *b as *const _ as usize).collect();
        let uses_work = in_store && slots.iter().any(|s| std::ptr::eq(*s, &b.work));
        bind_cache
            .entry((ids, if uses_work { batch } else { usize::MAX }))
            .or_insert_with(|| {
                let first = batches[batch] as u64;
                let count = n.min(tiles - batches[batch]) as u64;
                let entries: Vec<_> = (0..6)
                    .map(|i| wgpu::BindGroupEntry {
                        binding: i as u32,
                        resource: match slots.get(i).copied() {
                            Some(s) if uses_work && std::ptr::eq(s, &b.work) => {
                                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: &b.store,
                                    offset: first * tile_bytes,
                                    size: wgpu::BufferSize::new(count * tile_bytes),
                                })
                            }
                            Some(s) => s.as_entire_binding(),
                            None => ctx.dummies[i].as_entire_binding(),
                        },
                    })
                    .collect();
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &ctx.layout1,
                    entries: &entries,
                })
            })
            .clone()
    };

    // Stage sequence of one batch (see `Pipeline::process_tile`).
    let full = groups2(cols, rows, n);
    let filt_grid = groups2(fcols, frows, n);
    let mut steps: Vec<(Step, &'static str)> = Vec::new();
    steps.push(step(
        "init_tiles",
        vec![&b.image, &b.work],
        full,
        "set up tiles",
    ));
    if let Some(pre) = pre {
        // Prefiltered: the tile takes its share of the whole-image result and upsamples it.
        steps.push(step(
            "copy_prefiltered",
            vec![&pre.filt, &b.filt],
            filt_grid,
            "Resampling",
        ));
        steps.push(step(
            "resample_up",
            vec![&b.filt, &b.smooth],
            full,
            "Resampling",
        ));
    } else {
        let (fsrc, fdst) = if scaled {
            steps.push(step(
                "resample_down",
                vec![&b.work, &b.smooth],
                filt_grid,
                "Resampling",
            ));
            (&b.smooth, &b.filt)
        } else {
            (&b.work, &b.smooth)
        };
        let kblocks = (prm.kcols * prm.krows) as usize;
        steps.push(step(
            "kmap_mean",
            vec![fsrc, &b.kbuf],
            groups1(kblocks, n),
            "KernelMap+Bilateral",
        ));
        // kmap_radius uses only b1 → assignment [placeholder, kbuf].
        steps.push(step(
            "kmap_radius",
            vec![&ctx.dummies[0], &b.kbuf],
            groups1(kblocks, n),
            "KernelMap+Bilateral",
        ));
        steps.push(step(
            "bilateral",
            vec![fsrc, fdst, &b.kbuf],
            filt_grid,
            "KernelMap+Bilateral",
        ));
        if !scaled {
            steps.push(step(
                "border_copy",
                vec![&b.work],
                full,
                "KernelMap+Bilateral",
            ));
        }
        steps.push(step(
            "edge_median",
            vec![fdst, &b.tmp],
            filt_grid,
            "EdgeMap+Remap",
        ));
        steps.push(step(
            "edge_energy",
            vec![&b.tmp, &b.aux],
            filt_grid,
            "EdgeMap+Remap",
        ));
        steps.push(step(
            "edge_final",
            vec![&b.aux, &b.edge],
            filt_grid,
            "EdgeMap+Remap",
        ));
        steps.push(step(
            "iir_rows",
            vec![fdst, &b.edge, &b.tmp, &b.nf],
            groups1(frows, n),
            "LocalMean (IIR)",
        ));
        steps.push(step(
            "iir_cols",
            vec![&b.tmp, &b.edge, fdst, &b.nf],
            groups1(fcols, n),
            "LocalMean (IIR)",
        ));
        if scaled {
            steps.push(step(
                "resample_up",
                vec![&b.filt, &b.smooth],
                full,
                "Resampling",
            ));
        }
    }
    // Column offset matching (stripe correction of the sensor columns).
    steps.push(step(
        "dbilateral",
        vec![&b.work, &b.filt],
        [cols.div_ceil(64) as u32, rows.div_ceil(4) as u32, n as u32],
        "MatchColOffsets",
    ));
    steps.push(step(
        "col_means",
        vec![&b.work, &b.filt, &b.means],
        [cols.div_ceil(64) as u32, MAX_BANDS as u32, n as u32],
        "MatchColOffsets",
    ));
    steps.push(step(
        "col_apply",
        vec![&b.work, &ctx.dummies[1], &b.means],
        full,
        "MatchColOffsets",
    ));
    // graineo step colour "Off": keep the unsmoothed tile B (after the banding correction).
    if prm.chroma_off != 0 {
        steps.push(step("copy_rgb", vec![&b.work, &b.raw], full, "colour off"));
    }
    steps.push(step(
        "luma",
        vec![&b.work, &b.mono],
        full,
        "Luma+Diffusion+OSF+Ratio",
    ));
    steps.push(step(
        "diffuse_nm",
        vec![&b.mono, &b.mono2],
        full,
        "Luma+Diffusion+OSF+Ratio",
    ));
    steps.push(step(
        "diffuse_k",
        vec![&b.mono2, &b.mono],
        full,
        "Luma+Diffusion+OSF+Ratio",
    ));
    steps.push(step(
        "osf_ratio",
        vec![&b.mono, &b.mono2, &b.smooth],
        full,
        "Luma+Diffusion+OSF+Ratio",
    ));
    // graineo: residual band gains (skipped at [1, 1], as on the CPU). Free here: edge, nf
    // (tile mono), tmp (tile RGB, used as mono), aux (written again by `sharp_l`).
    if prm.tex_on != 0 {
        let stage = "texture bands";
        steps.push(step("tex_log", vec![&b.mono2, &b.edge], full, stage));
        // log (edge) → 1 → 2 (fine/structure boundary, kept in tmp) → 4 → 8 (broad rest in nf)
        let passes: [(&'static str, &wgpu::Buffer, &wgpu::Buffer); 8] = [
            ("tex_h1", &b.edge, &b.aux),
            ("tex_v1", &b.aux, &b.nf),
            ("tex_h2", &b.nf, &b.aux),
            ("tex_v2", &b.aux, &b.tmp),
            ("tex_h4", &b.tmp, &b.aux),
            ("tex_v4", &b.aux, &b.nf),
            ("tex_h8", &b.nf, &b.aux),
            ("tex_v8", &b.aux, &b.nf),
        ];
        for (entry, src, dst) in passes {
            steps.push(step(entry, vec![src, dst], full, stage));
        }
        steps.push(step(
            "tex_combine",
            vec![&b.mono2, &b.edge, &b.tmp, &b.nf],
            full,
            stage,
        ));
    }
    // Pattern suppression of the residual (only with rcps_blending != 0, as on the CPU).
    if prm.rcps_on != 0 {
        steps.push(step("mm_h", vec![&b.mono2, &b.aux, &b.edge], full, "MinMaxMap"));
        steps.push(step("mm_v", vec![&b.aux, &b.edge, &b.nf], full, "MinMaxMap"));
        steps.push(step("rc_count", vec![&b.nf, &b.rcbuf], groups1(rows + cols, n), "RCPS"));
        steps.push(step("rc_prefix", vec![&ctx.dummies[0], &b.rcbuf], [1, 1, n as u32], "RCPS"));
        steps.push(step("copy_mono", vec![&b.mono2, &b.aux], full, "RCPS"));
        steps.push(step("rc_rows", vec![&b.mono2, &b.rcbuf, &b.nf], groups1(rows, n), "RCPS"));
        steps.push(step("rc_cols", vec![&b.mono2, &b.rcbuf, &b.nf], groups1(cols, n), "RCPS"));
        steps.push(step("rc_blend", vec![&b.mono2, &b.aux], full, "RCPS"));
    }
    let color = prm.color_mode != 0;
    if color {
        steps.push(step(
            "mix_color",
            vec![&b.mono2, &b.filt, &b.smooth, &b.work],
            full,
            "residual mix",
        ));
    } else {
        steps.push(step(
            "mix_mono",
            vec![&b.mono2, &b.mono, &b.smooth, &b.work],
            full,
            "residual mix",
        ));
    }
    steps.push(step("matrix_dq", vec![&b.smooth], full, "Matrix+ColorDQ"));
    // graineo: CA shift of the base image (tile-local as on the CPU); `tmp` is free here.
    if prm.ca_on != 0 {
        steps.push(step("ca_shift", vec![&b.smooth, &b.tmp], full, "CA"));
        steps.push(step("copy_rgb", vec![&b.tmp, &b.smooth], full, "CA"));
    }
    steps.push(step(
        "sharp_l",
        vec![&b.mono2, &b.aux, &b.smooth],
        full,
        "SharpL+apply",
    ));
    let scale_buffer = if color { &b.filt } else { &b.mono };
    steps.push(step(
        if color { "apply_color" } else { "apply_mono" },
        vec![&b.aux, &b.mono2, scale_buffer, &b.smooth, &b.work, &b.sharp],
        full,
        "SharpL+apply",
    ));
    // graineo step colour "Off": B through matrix, ColorDQ and CA, then the colour of B
    // with the luminance of the result (`Pipeline::restore_chroma`).
    if prm.chroma_off != 0 {
        steps.push(step("matrix_dq", vec![&b.raw], full, "colour off"));
        let shifted = if prm.ca_on != 0 {
            steps.push(step("ca_shift", vec![&b.raw, &b.tmp], full, "colour off"));
            &b.tmp
        } else {
            &b.raw
        };
        steps.push(step(
            "restore_chroma",
            vec![&b.work, shifted, &b.smooth],
            full,
            "colour off",
        ));
    }
    let bound: Vec<Vec<(wgpu::BindGroup, &wgpu::ComputePipeline)>> = (0..batches.len())
        .map(|k| {
            steps
                .iter()
                .map(|(step, _)| (bind(&step.slots, k), &ctx.pipelines[step.entry]))
                .collect()
        })
        .collect();
    let compose_group = bind(&[&b.image, &b.store, &b.sharp], 0);
    // Whole-image prefilter (one pass, before all tiles).
    let pre_steps: Vec<(wgpu::BindGroup, &wgpu::ComputePipeline, [u32; 3])> = match pre {
        None => Vec::new(),
        Some(pre) => {
            let [w, h] = pre_size;
            let grid = groups2(w, h, 1);
            let list: Vec<(&'static str, Vec<&wgpu::Buffer>, [u32; 3])> = vec![
                ("resample_down", vec![&b.image, &pre.down], grid),
                ("bilateral_image", vec![&pre.down, &pre.filt], grid),
                ("edge_median", vec![&pre.filt, &pre.tmp], grid),
                ("edge_energy", vec![&pre.tmp, &pre.aux], grid),
                ("edge_final", vec![&pre.aux, &pre.edge], grid),
                (
                    "iir_rows",
                    vec![&pre.filt, &pre.edge, &pre.tmp, &pre.nf],
                    groups1(h, 1),
                ),
                (
                    "iir_cols",
                    vec![&pre.tmp, &pre.edge, &pre.filt, &pre.nf],
                    groups1(w, 1),
                ),
            ];
            list.into_iter()
                .map(|(entry, slots, groups)| (bind(&slots, 0), &ctx.pipelines[entry], groups))
                .collect()
        }
    };
    if timing {
        eprintln!(
            "SPP GPU   buffers + upload (queued): {:.1} ms",
            t_setup.elapsed().as_secs_f64() * 1e3
        );
    }

    let mut stage_times: Vec<(&'static str, f64)> = Vec::new();
    let t_tiles = Instant::now();
    let mut longest_batch = 0f64;
    let mut encoder = device.create_command_encoder(&Default::default());
    if !pre_steps.is_empty() {
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_bind_group(0, &group0[batches.len()], &[]);
            for (group, pipeline, groups) in &pre_steps {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(1, group, &[]);
                pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
            }
        }
        // graineo: the whole-image prefilter in its own submit (see the batches below)
        queue.submit([std::mem::replace(
            &mut encoder,
            device.create_command_encoder(&Default::default()),
        )
        .finish()]);
        if timing {
            wait("prefilter")?;
            eprintln!(
                "SPP GPU   whole-image prefilter: {:.1} ms",
                t_tiles.elapsed().as_secs_f64() * 1e3
            );
        }
    }
    for (k, &first) in batches.iter().enumerate() {
        control.check()?;
        ctx.check()?;
        let count = n.min(tiles - first);
        let group0 = &group0[k];
        let bound = &bound[k];
        if profile {
            // Measuring mode: each stage as a separate compute pass with GPU timestamps at
            // start and end; wait for and evaluate batches individually.
            if !ctx.timestamps {
                return Err(gpu_error(
                    "GPU does not support timestamps (TIMESTAMP_QUERY)",
                ));
            }
            let count_q = (2 * steps.len()) as u32;
            let set = device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("SPP timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: count_q,
            });
            let resolve = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(count_q) * 8,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            let read = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(count_q) * 8,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            for (i, ((step, _), (group, pipeline))) in steps.iter().zip(bound).enumerate() {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: None,
                    timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                        query_set: &set,
                        beginning_of_pass_write_index: Some(2 * i as u32),
                        end_of_pass_write_index: Some(2 * i as u32 + 1),
                    }),
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, group0, &[]);
                pass.set_bind_group(1, group, &[]);
                pass.dispatch_workgroups(step.groups[0], step.groups[1], count as u32);
            }
            encoder.resolve_query_set(&set, 0..count_q, &resolve, 0);
            encoder.copy_buffer_to_buffer(&resolve, 0, &read, 0, u64::from(count_q) * 8);
            if !in_store {
                encoder.copy_buffer_to_buffer(
                    &b.work,
                    0,
                    &b.store,
                    first as u64 * tile_bytes,
                    count as u64 * tile_bytes,
                );
            }
            queue.submit([std::mem::replace(
                &mut encoder,
                device.create_command_encoder(&Default::default()),
            )
            .finish()]);
            let slice = read.slice(..);
            slice.map_async(wgpu::MapMode::Read, |_| {});
            wait("timestamps")?;
            {
                let mapped = slice.get_mapped_range().map_err(gpu_error)?;
                let ticks: &[u64] = bytemuck::cast_slice(&mapped);
                let period = f64::from(queue.get_timestamp_period()) * 1e-9;
                for (i, (step, stage)) in steps.iter().enumerate() {
                    let dt = ticks[2 * i + 1].saturating_sub(ticks[2 * i]) as f64 * period;
                    let stage: &'static str = if x3f_base::spp_switches::gpu_kernels() {
                        step.entry
                    } else {
                        stage
                    };
                    match stage_times.iter_mut().find(|(name, _)| *name == stage) {
                        Some(entry) => entry.1 += dt,
                        None => stage_times.push((stage, dt)),
                    }
                }
            }
            read.unmap();
        } else {
            // graineo: one command buffer per batch (parameters at a separate offset per
            // batch, group 0). A single submit for all tiles took ≈ 150 ms on an M1 Pro for a
            // Merrill; on a slow integrated GPU that can outlast the driver's watchdog
            // (Windows TDR ≈ 2 s) and lose the device. Separate submits keep each job short;
            // the queue runs them in order, so the result is the same.
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_bind_group(0, group0, &[]);
                for ((step, _), (group, pipeline)) in steps.iter().zip(bound) {
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(1, group, &[]);
                    pass.dispatch_workgroups(step.groups[0], step.groups[1], count as u32);
                }
            }
            if !in_store {
                encoder.copy_buffer_to_buffer(
                    &b.work,
                    0,
                    &b.store,
                    first as u64 * tile_bytes,
                    count as u64 * tile_bytes,
                );
            }
            // wgpu 31: `None` when the submission never reached the driver (graineo)
            let submitted = queue.submit([std::mem::replace(
                &mut encoder,
                device.create_command_encoder(&Default::default()),
            )
            .finish()]);
            in_flight.push_back(submitted.ok_or_else(|| gpu_error("GPU submission failed"))?);
            while in_flight.len() > BATCHES_IN_FLIGHT {
                let oldest = in_flight.pop_front().expect("in flight");
                wait_submission(device, &oldest, || {
                    control.check()?;
                    ctx.check()
                })?;
            }
            if timing {
                let t_batch = Instant::now();
                wait("batch")?;
                longest_batch = longest_batch.max(t_batch.elapsed().as_secs_f64());
            }
        }
    }
    if timing {
        eprintln!("SPP GPU   longest batch submit: {:.1} ms", longest_batch * 1e3);
        queue.submit([std::mem::replace(
            &mut encoder,
            device.create_command_encoder(&Default::default()),
        )
        .finish()]);
        wait("tiles")?;
        eprintln!(
            "SPP GPU   tiles ({tiles} in batches of {n}): {:.1} ms",
            t_tiles.elapsed().as_secs_f64() * 1e3
        );
        for (stage, dt) in &stage_times {
            eprintln!("SPP GPU     {stage:<26} {:>7.1} ms", dt * 1e3);
        }
    }
    let t_compose = Instant::now();
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&ctx.pipelines["compose"]);
        pass.set_bind_group(0, &group0[0], &[]);
        pass.set_bind_group(1, &compose_group, &[]);
        let g = groups2(size[0], size[1], 1);
        pass.dispatch_workgroups(g[0], g[1], 1);
    }
    if timing {
        queue.submit([std::mem::replace(
            &mut encoder,
            device.create_command_encoder(&Default::default()),
        )
        .finish()]);
        wait("blending")?;
        eprintln!(
            "SPP GPU   blending + sharpening: {:.1} ms",
            t_compose.elapsed().as_secs_f64() * 1e3
        );
    }
    let data = match output {
        Output::Host(data) => data,
        Output::Crop(area) => {
            drop(steps);
            return read_crop(ctx, b, encoder, area, stride, size, timing, t0, &map).map(Done::Crop);
        }
    };
    let source = b.readback.get_or_init(|| {
        b.readback_booking.get_or_init(|| x3f_base::gpu_host::book(b.image.size(), false));
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SPP readback"),
            size: b.image.size(),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    });
    encoder.copy_buffer_to_buffer(&b.image, 0, source, 0, image_bytes);
    // graineo: the detail image "L" (i32 per pixel, value already clamped to i16) is copied in the same submission
    // into its own readback buffer, and both are checked before `data` is overwritten: a failure found after the
    // image had been copied into `data` would leave the CPU fallback a half-processed image (contract above).
    let sharp_bytes = (size[0] * size[1] * 4) as u64;
    let target = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("SPP sharpening image readback"),
        size: sharp_bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    encoder.copy_buffer_to_buffer(&b.sharp, 0, &target, 0, sharp_bytes);
    queue.submit([encoder.finish()]);
    let t_read = Instant::now();
    // graineo: how many of the two readbacks are mapped (a failed mapping is aborted by `map` itself)
    let mapped_n = std::cell::Cell::new(0u8);
    let result: Result<Vec<i16>> = (|| {
        map(source, image_bytes, wgpu::MapMode::Read)?;
        mapped_n.set(1);
        map(&target, sharp_bytes, wgpu::MapMode::Read)?;
        mapped_n.set(2);
        ctx.check()?;
        let t_mapped = Instant::now();
        let mapped = source.slice(..image_bytes).get_mapped_range().map_err(gpu_error)?;
        let sharp_mapped = target.slice(..sharp_bytes).get_mapped_range().map_err(gpu_error)?;
        // `data` still holds the input here
        plausible(level(&data[..stride * size[1]]), bytemuck::cast_slice(&mapped))?;
        parallel_copy(
            bytemuck::cast_slice_mut(&mut data[..stride * size[1]]),
            &mapped,
        );
        let words: &[i32] = bytemuck::cast_slice(&sharp_mapped);
        // no rayon while the GPU lock is held (see `parallel_copy`)
        let sharp = words.iter().map(|&v| v as i16).collect::<Vec<i16>>();
        if timing {
            eprintln!(
                "SPP GPU   readback: wait + map {:.1} ms, copy {:.1} ms",
                (t_mapped - t_read).as_secs_f64() * 1e3,
                t_mapped.elapsed().as_secs_f64() * 1e3
            );
        }
        Ok(sharp)
    })();
    if mapped_n.get() >= 1 {
        source.unmap();
    }
    if mapped_n.get() >= 2 {
        target.unmap();
    }
    drop(steps);
    if timing {
        eprintln!(
            "SPP GPU   readback: {:.1} ms · total {:.1} ms",
            t_read.elapsed().as_secs_f64() * 1e3,
            t0.elapsed().as_secs_f64() * 1e3
        );
    }
    result.map(Done::Host)
}

/// graineo: the active area `[left, top, right, bottom]` of the finished image and of the detail image, copied by
/// rows on the card into buffers of that size and read back; on the host's device the counts also stay on the card
/// (`Cropped::card`).
#[allow(clippy::too_many_arguments)]
fn read_crop(
    ctx: &Context,
    b: &Buffers,
    mut encoder: wgpu::CommandEncoder,
    [left, top, right, bottom]: [usize; 4],
    stride: usize,
    size: [usize; 2],
    timing: bool,
    t0: Instant,
    map: &dyn Fn(&wgpu::Buffer, u64, wgpu::MapMode) -> Result<()>,
) -> Result<Cropped> {
    if left >= right || top >= bottom || right > size[0] || bottom > size[1] || right * 3 > stride {
        return Err(gpu_error("active area outside the image"));
    }
    let device = &ctx.device;
    let (width, height) = (right - left, bottom - top);
    let counts_bytes = (width * height * 3 * 4) as u64;
    let sharp_bytes = (width * height * 4) as u64;
    let make = |label: &str, bytes: u64, usage: wgpu::BufferUsages| {
        device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: bytes.max(4), usage, mapped_at_creation: false })
    };
    use wgpu::BufferUsages as U;
    // graineo: the result stays on the card only for a host that reads it there (its next stage on the card);
    // otherwise the active area is cropped into the tile store, which holds nothing of this job any more after the
    // blending (the next job fills it anew) and is larger than the area – no buffer of its own, nothing left behind
    let hand_out = ctx.shared && x3f_base::gpu_host::keep_result();
    let card = if hand_out {
        let mut cards = ctx.cards.lock().unwrap_or_else(|e| e.into_inner());
        cards.1.retain(|c| c.size() == counts_bytes.max(4));
        let (last, list) = &mut *cards;
        if list.len() < CARDS {
            list.push(make("SPP base (resident)", counts_bytes, U::STORAGE | U::COPY_SRC | U::COPY_DST));
            *last = list.len() - 1;
        } else {
            // the oldest one handed out
            *last = (*last + 1) % CARDS;
        }
        list[*last].clone()
    } else {
        // results handed out before (the host read them on the card then) are not reused any more
        ctx.cards.lock().unwrap_or_else(|e| e.into_inner()).1.clear();
        if b.store.size() >= counts_bytes {
            b.store.clone()
        } else {
            make("SPP active area", counts_bytes, U::STORAGE | U::COPY_SRC)
        }
    };
    let sharp_card = make("SPP sharpening image (active area)", sharp_bytes, U::STORAGE | U::COPY_SRC);
    // the readback buffers are reused (a new one costs its clearing); the counts on the card are new every time,
    // the host keeps them
    let (read, read_sharp) = {
        let mut kept = ctx.crop_read.lock().unwrap_or_else(|e| e.into_inner());
        match kept.as_ref() {
            Some((n, r, s, _)) if *n == counts_bytes => (r.clone(), s.clone()),
            _ => {
                *kept = None;
                let r = make("SPP base readback", counts_bytes, U::MAP_READ | U::COPY_DST);
                let s = make("SPP sharpening image readback", sharp_bytes, U::MAP_READ | U::COPY_DST);
                let booking = x3f_base::gpu_host::book(r.size() + s.size(), false);
                *kept = Some((counts_bytes, r.clone(), s.clone(), booking));
                (r, s)
            }
        }
    };
    let geometry = [left, top, width, height, stride, size[0]].map(|v| v as u32);
    let p = make("SPP crop parameters", 24, U::STORAGE | U::COPY_DST);
    ctx.queue.write_buffer(&p, 0, bytemuck::cast_slice(&geometry));
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("SPP crop"),
        layout: &ctx.crop.0,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: p.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: b.image.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: card.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: b.sharp.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: sharp_card.as_entire_binding() },
        ],
    });
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&ctx.crop.1);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((width as u32).div_ceil(16), (height as u32).div_ceil(16), 1);
    }
    encoder.copy_buffer_to_buffer(&card, 0, &read, 0, counts_bytes);
    encoder.copy_buffer_to_buffer(&sharp_card, 0, &read_sharp, 0, sharp_bytes);
    // only a host that reads the counts on the card gets them (see `hand_out`)
    let card = hand_out.then_some(card);
    ctx.queue.submit([encoder.finish()]);
    let t_read = Instant::now();
    if timing {
        let _ = device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(10)) });
        eprintln!("SPP GPU   crop + copies on the card: {:.1} ms", t_read.elapsed().as_secs_f64() * 1e3);
    }
    // graineo: how many of the two readbacks are mapped (a failed mapping is aborted by `map` itself)
    let mapped_n = std::cell::Cell::new(0u8);
    let result: Result<Cropped> = (|| {
        map(&read, counts_bytes, wgpu::MapMode::Read)?;
        mapped_n.set(1);
        map(&read_sharp, sharp_bytes, wgpu::MapMode::Read)?;
        mapped_n.set(2);
        ctx.check()?;
        let n = width * height * 3;
        let mut data: Vec<f32> = Vec::with_capacity(n);
        {
            let mapped = read.slice(..counts_bytes).get_mapped_range().map_err(gpu_error)?;
            // the new vector is written once by the parallel copy (no zeroing pass first)
            let spare = &mut data.spare_capacity_mut()[..n];
            // SAFETY: `MaybeUninit<f32>` has the layout of four `MaybeUninit<u8>`
            let bytes = unsafe { std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast::<std::mem::MaybeUninit<u8>>(), n * 4) };
            parallel_copy_uninit(bytes, &mapped);
        }
        // SAFETY: all `n` values were written above
        unsafe { data.set_len(n) };
        let sharp_l = {
            let mapped = read_sharp.slice(..sharp_bytes).get_mapped_range().map_err(gpu_error)?;
            let words: &[i32] = bytemuck::cast_slice(&mapped);
            words.iter().map(|&v| v as i16).collect::<Vec<i16>>()
        };
        Ok(Cropped { data, sharp_l, width, height, card: None })
    })();
    if mapped_n.get() >= 1 {
        read.unmap();
    }
    if mapped_n.get() >= 2 {
        read_sharp.unmap();
    }
    if timing {
        eprintln!(
            "SPP GPU   readback (active area): {:.1} ms · total {:.1} ms",
            t_read.elapsed().as_secs_f64() * 1e3,
            t0.elapsed().as_secs_f64() * 1e3
        );
    }
    result.map(|c| Cropped { card, ..c })
}

/// graineo: tile batches of one job submitted ahead of the card at most (see `in_flight` in the tile loop).
const BATCHES_IN_FLIGHT: usize = 2;

/// graineo: one wait step inside wgpu's device lock (other threads destroying a buffer queue behind a waiting thread).
const WAIT_STEP: Duration = Duration::from_millis(2);

/// graineo: waits until submission `index` is done, checking `check` (cancel, discarded work) between steps.
pub(crate) fn wait_submission(device: &wgpu::Device, index: &wgpu::SubmissionIndex, check: impl Fn() -> Result<()>) -> Result<()> {
    let started = Instant::now();
    loop {
        check()?;
        match device.poll(wgpu::PollType::Wait { submission_index: Some(index.clone()), timeout: Some(WAIT_STEP) }) {
            Ok(_) => return Ok(()),
            Err(wgpu::PollError::Timeout) => {}
            Err(error) => return Err(gpu_error(error)),
        }
        if started.elapsed() > Duration::from_secs(60) {
            return Err(gpu_error("GPU timeout"));
        }
    }
}

/// graineo: maps `bytes` of `buffer` once its own last use is done (the mapping's callback; other work on a shared
/// queue is not waited for), checking `check` between wait steps. On a cancel or a failure the pending mapping is
/// aborted again, so the buffer is unmapped and reusable.
pub(crate) fn map_cancellable(device: &wgpu::Device, buffer: &wgpu::Buffer, bytes: u64, mode: wgpu::MapMode, check: impl Fn() -> Result<()>) -> Result<()> {
    let (send, recv) = mpsc::sync_channel(1);
    buffer.slice(..bytes).map_async(mode, move |result| {
        let _ = send.send(result);
    });
    let started = Instant::now();
    // `Err` before the callback came: the mapping is still pending and is aborted below
    let waited: Result<()> = loop {
        if let Err(error) = check() {
            break Err(error);
        }
        if let Err(error) = device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(WAIT_STEP) }) {
            if !matches!(error, wgpu::PollError::Timeout) {
                break Err(gpu_error(error));
            }
        }
        match recv.try_recv() {
            // the callback came: mapped, or the mapping failed by itself (the buffer stays unmapped)
            Ok(result) => return result.map_err(gpu_error),
            Err(mpsc::TryRecvError::Empty) if started.elapsed() < Duration::from_secs(60) => {}
            Err(_) => break Err(gpu_error("mapping failed")),
        }
    };
    // aborts the pending mapping (valid while it waits), so the buffer is unmapped and reusable
    buffer.unmap();
    waited
}
