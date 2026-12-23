//! Look-stage kernels of process 2 on the GPU for large images (export, large crops): clarity and texture
//! ([`crate::local_contrast`]) and the colour mixer ([`crate::color_eq`]). The image goes up once, all passes run on the
//! graphics card, the result comes back; the arithmetic follows the processor paths (same tables, same approximations of
//! exp2/log2/atan2/sin/cos, same filter taps), so both give the same picture within rounding.
//!
//! Own small wgpu device (like the export scaling), only when the setting "Grafikkarte verwenden" allows it
//! (`pools::gpu_allowed`, which is also off in the software mode and after a lost device), one job at a time (a second
//! job meanwhile computes on the processor). Work is split into several submits (one per pyramid level, one per band of
//! the colour mixer), so no single submit runs long on a slow card (Windows TDR). Every failure – no adapter, shader not
//! usable, buffers too large for the card, out of memory, a GPU error during the job – returns `false` and the caller
//! computes on the processor. `GRAINEO_LOOK_GPU=0` switches the path off (comparisons); `GRAINEO_LOOK_GPU_TIMING=1`
//! prints upload, computation and download times.

use std::sync::{Mutex, OnceLock};
use sysdirs::clock::Instant;

/// Workgroup size of every kernel (1D, see `look_gpu_common.wgsl`).
const WG: u32 = 256;
/// Slots of storage buffers in the shaders (`f0` … `f7`, `u0`).
const SLOTS: usize = 9;
/// Parameter words per dispatch (`P` in `look_gpu_common.wgsl`); word 15 is the thread stride, 16 … the filter taps.
const PARAM_WORDS: usize = 64;
pub(crate) const TAPS: usize = PARAM_WORDS - 16;

const ENTRIES: &[(&str, &str)] = &[
    ("blur", "blur_h_1_0"),
    ("blur", "blur_h_1_1"),
    ("blur", "blur_h_1_2"),
    ("blur", "blur_h_2_0"),
    ("blur", "blur_h_2_1"),
    ("blur", "blur_h_2_2"),
    ("blur", "blur_h_3_0"),
    ("blur", "blur_h_3_1"),
    ("blur", "blur_h_3_2"),
    ("blur", "blur_h_4_0"),
    ("blur", "blur_h_4_1"),
    ("blur", "blur_h_4_2"),
    ("blur", "blur_v_1_0"),
    ("blur", "blur_v_1_1"),
    ("blur", "blur_v_1_2"),
    ("blur", "blur_v_2_0"),
    ("blur", "blur_v_2_1"),
    ("blur", "blur_v_2_2"),
    ("blur", "blur_v_3_0"),
    ("blur", "blur_v_3_1"),
    ("blur", "blur_v_3_2"),
    ("blur", "blur_v_4_0"),
    ("blur", "blur_v_4_1"),
    ("blur", "blur_v_4_2"),
    ("contrast", "lc_lum_u16"),
    ("contrast", "lc_lum_f32"),
    ("contrast", "lc_moments"),
    ("contrast", "lc_moments_down"),
    ("contrast", "lc_level"),
    ("contrast", "lc_apply_u16"),
    ("contrast", "lc_apply_f32"),
    ("mixer", "eq_input"),
    ("mixer", "eq_prefilter_slopes"),
    ("mixer", "eq_prefilter_hsb"),
    ("mixer", "eq_scharr"),
    ("mixer", "eq_corrections"),
    ("mixer", "eq_guide_slopes"),
    ("mixer", "eq_output"),
    ("chain", "ch_luma_u16"),
    ("chain", "ch_box_h"),
    ("chain", "ch_box_v"),
    ("chain", "ch_clarity"),
    ("chain", "ch_sharpen"),
    ("chain", "ch_luma_apply_u16"),
    ("chain", "ch_glow_knee"),
    ("chain", "ch_glow_down"),
    ("chain", "ch_glow_add"),
    ("chain", "ch_glow_apply_u16"),
    ("chain", "ch_pre"),
    ("chain", "ch_skin_weight"),
    ("chain", "ch_gf_prep"),
    ("chain", "ch_gf_ab"),
    ("chain", "ch_gf_out"),
    ("chain", "ch_harmony"),
    ("chain", "ch_luma_f32"),
    ("chain", "ch_luma_apply_f32"),
    ("chain", "ch_glow_knee_f32"),
    ("chain", "ch_glow_apply_f32"),
    ("chain", "ch_pre_f32"),
    ("detail", "dt_minmax_h"),
    ("detail", "dt_minmax_v"),
    ("detail", "db_grad_samples"),
    ("detail", "db_blocks"),
    ("detail", "db_blur_h"),
    ("detail", "db_step"),
    ("detail", "hf_edge"),
    ("detail", "hf_step"),
    ("detail", "df_pack"),
    ("detail", "df_run_h"),
    ("detail", "df_sum_h"),
    ("detail", "df_apply_u16"),
    ("detail", "df_pack_f32"),
    ("detail", "df_apply_f32"),
    ("grain", "fg_hashed_u16"),
    ("grain", "fg_hashed_f32"),
    ("grain", "fg_class_u16"),
    ("grain", "fg_class_f32"),
    ("grain", "fg_add"),
    ("grain", "fg_blur_h"),
    ("grain", "fg_blur_v"),
    ("grain", "fg_apply_u16"),
    ("grain", "fg_apply_f32"),
];

/// WGSL source of one shader module (the shared part in front of the kernels).
pub fn shader_source(module: &str) -> String {
    let body = match module {
        "blur" => return format!("{}\n{}", include_str!("look_gpu_common.wgsl"), blur_source()),
        "contrast" => include_str!("look_gpu_contrast.wgsl"),
        "chain" => include_str!("look_gpu_chain.wgsl"),
        "detail" => include_str!("look_gpu_detail.wgsl"),
        "grain" => include_str!("look_gpu_grain.wgsl"),
        _ => include_str!("look_gpu_mixer.wgsl"),
    };
    format!("{}\n{}", include_str!("look_gpu_common.wgsl"), body)
}

/// Kernel of the separable blurs (see [`blur_source`]): direction (0 horizontal, 1 vertical), channels 1 … 4, mode.
fn blur_entry(vertical: bool, ch: usize, mode: usize) -> &'static str {
    const NAMES: [&str; 24] = ["blur_h_1_0", "blur_h_1_1", "blur_h_1_2", "blur_h_2_0", "blur_h_2_1", "blur_h_2_2", "blur_h_3_0", "blur_h_3_1", "blur_h_3_2", "blur_h_4_0", "blur_h_4_1", "blur_h_4_2", "blur_v_1_0", "blur_v_1_1", "blur_v_1_2", "blur_v_2_0", "blur_v_2_1", "blur_v_2_2", "blur_v_3_0", "blur_v_3_1", "blur_v_3_2", "blur_v_4_0", "blur_v_4_1", "blur_v_4_2"];
    NAMES[(vertical as usize * 4 + ch - 1) * 3 + mode]
}

/// WGSL of the separable blurs of interleaved buffers with clamped edges, one kernel per direction, channel count
/// (1 … 4) and mode, as the processor paths compute them:
/// - mode 0: symmetric Gaussian of `color_eq::gauss` (centre weight first, then the pairs at distance j),
/// - mode 1: Gaussian of `local_contrast::gauss_small` (taps from left to right),
/// - mode 2: box blur of `local_contrast::box_blur` (sum of 2r+1 taps divided by their number).
/// One thread per pixel on a grid of rows (workgroups 64 × 4). Parameters: 0 width, 1 height, 3 radius; weights from
/// word 16 on (mode 0: centre, distance 1, 2 …; mode 1: all 2r+1 taps). Binding f0 = source, f1 = destination.
fn blur_source() -> String {
    let mut src = String::new();
    for (vertical, dir) in [(false, 'h'), (true, 'v')] {
        for ch in 1..=4usize {
            let ty = if ch == 1 { "f32".to_string() } else { format!("vec{ch}<f32>") };
            let load = if ch == 1 {
                "f0[p]".to_string()
            } else {
                format!("{ty}({})", (0..ch).map(|c| format!("f0[p * {ch}u + {c}u]")).collect::<Vec<_>>().join(", "))
            };
            let store = if ch == 1 {
                "    f1[o] = acc;\n".to_string()
            } else {
                (0..ch).map(|c| format!("    f1[o * {ch}u + {c}u] = acc[{c}];\n")).collect::<String>()
            };
            // index of the pixel at position q along the pass
            let at = if vertical { "u32(clamp(q, 0, last)) * w + g.x" } else { "g.y * w + u32(clamp(q, 0, last))" };
            let (pos, last) = if vertical { ("i32(g.y)", "i32(h) - 1") } else { ("i32(g.x)", "i32(w) - 1") };
            for mode in 0..3 {
                let body = match mode {
                    0 => format!(
                        "    var acc = pf(16u) * ld_{dir}{ch}(g, {pos}, last, w);\n    for (var j = 1; j <= r; j = j + 1) {{\n        acc = acc + pf(16u + u32(j)) * (ld_{dir}{ch}(g, {pos} - j, last, w) + ld_{dir}{ch}(g, {pos} + j, last, w));\n    }}\n"
                    ),
                    1 => format!(
                        "    var acc = {ty}(0.0);\n    for (var j = 0; j <= 2 * r; j = j + 1) {{\n        acc = acc + pf(16u + u32(j)) * ld_{dir}{ch}(g, {pos} + j - r, last, w);\n    }}\n"
                    ),
                    _ => format!(
                        "    var acc = {ty}(0.0);\n    for (var j = -r; j <= r; j = j + 1) {{\n        acc = acc + ld_{dir}{ch}(g, {pos} + j, last, w);\n    }}\n    acc = acc / f32(2 * r + 1);\n"
                    ),
                };
                src += &format!(
                    "@compute @workgroup_size(64, 4)\nfn blur_{dir}_{ch}_{mode}(@builtin(global_invocation_id) g: vec3<u32>) {{\n    let w = pu(0u);\n    let h = pu(1u);\n    if g.x >= w || g.y >= h {{\n        return;\n    }}\n    let r = i32(min(pu(3u), 1048576u));\n    let last = {last};\n{body}    let o = g.y * w + g.x;\n{store}}}\n\n"
                );
            }
            src += &format!("fn ld_{dir}{ch}(g: vec3<u32>, q: i32, last: i32, w: u32) -> {ty} {{\n    let p = {at};\n    return {load};\n}}\n\n");
        }
    }
    src
}

/// Names of the shader modules ([`shader_source`]).
pub const MODULES: [&str; 6] = ["blur", "contrast", "mixer", "chain", "detail", "grain"];

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipelines: Vec<(&'static str, wgpu::ComputePipeline)>,
    /// small buffers for the slots a kernel does not use
    dummies: Vec<wgpu::Buffer>,
    max_binding: u64,
    max_buffer: u64,
    /// buffers of the last jobs, kept for the next one for a short while (fresh buffers cost the first submit of a
    /// job a lot: clearing and mapping in hundreds of MB; see `pools::gpu_buffers`)
    pool: pools::BufferPool,
    /// the buffers the running job took
    /// buffers of the running jobs, per thread: a job that gives the card to a job of higher purpose between two slices
    /// (`pools::card::between_slices`) keeps its buffers while the other one runs
    job: Mutex<Vec<(std::thread::ThreadId, pools::gpu_buffers::Job<'static>)>>,
}

static GPU: pools::GpuPath<Gpu> = pools::GpuPath::new("look stage");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "look stage", formats: &[pools::WarmFormat::Any], run: || { let _ = gpu(); } };

impl Gpu {
    /// Shaders and pipelines on the shared compute device (`pools::gpu_device`). A card with fewer storage buffers
    /// per stage than the kernels bind counts as no card; a shader the driver rejects is a setup failure.
    fn new(dev: &'static pools::GpuDevice) -> Result<Gpu, pools::NoDevice> {
        if dev.limits.max_storage_buffers_per_shader_stage < SLOTS as u32 {
            return Err(pools::NoDevice::NoCard);
        }
        let (device, queue) = (dev.device.clone(), dev.queue.clone());
        let mut entries = vec![wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        }];
        entries.extend((1..=SLOTS as u32).map(|binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        }));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("look stage"), entries: &entries });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        // compile inside an error scope: if the driver cannot build a shader, the processor computes
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let modules: Vec<(&str, wgpu::ShaderModule)> = MODULES
            .iter()
            // SAFETY (loops, audited December 2026): `look_gpu_contrast.wgsl` counts with strict bounds and step 1
            // (block rows/columns, 2 and 3 constant passes); `look_gpu_mixer.wgsl` and `look_gpu_common.wgsl` have no
            // loops; the generated blur kernels loop `j ≤ r`, `j ≤ 2r`, `−r ≤ j ≤ r` with `r` clamped to 2²⁰ in the
            // shader, so no bound can wrap; `look_gpu_chain.wgsl` loops over constant counts or over radii and cells
            // clamped in the shader (`ch_box_*` ≤ 2²⁰ taps, `ch_glow_down` ≤ 4096 × 4096 cells), step 1;
            // `look_gpu_detail.wgsl` loops over constant counts (16 × 16 blocks, 3 × 3 means, six values) or over
            // windows clamped to the image with radii ≤ 4096, step 1; `look_gpu_grain.wgsl` loops twice per word (the two
            // 16-bit values), nothing else.
            .map(|m| (*m, unsafe { pools::trusted_shader(&device, m, &shader_source(m)) }))
            .collect();
        let pipelines = ENTRIES
            .iter()
            .map(|(m, entry)| {
                let module = &modules.iter().find(|(n, _)| n == m).expect("module listed").1;
                let p = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pl),
                    module,
                    entry_point: Some(entry),
                    // no kernel uses workgroup memory; its zeroing is not needed
                    compilation_options: wgpu::PipelineCompilationOptions { zero_initialize_workgroup_memory: false, ..Default::default() },
                    cache: pools::pipeline_cache(),
                });
                (*entry, p)
            })
            .collect();
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(pools::NoDevice::Failed(format!("shader not usable: {e}")));
        }
        let dummies = (0..SLOTS).map(|_| device.create_buffer(&wgpu::BufferDescriptor { label: Some("look dummy"), size: 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false })).collect();
        let max_binding = dev.limits.max_storage_buffer_binding_size;
        let max_buffer = dev.limits.max_buffer_size;
        Ok(Gpu { device, queue, layout, pipelines, dummies, max_binding, max_buffer, pool: pools::BufferPool::new(), job: Mutex::new(Vec::new()) })
    }

    fn pipeline(&self, entry: &str) -> &wgpu::ComputePipeline {
        &self.pipelines.iter().find(|(n, _)| *n == entry).expect("entry point listed").1
    }

    /// A buffer of at least `bytes` with `usage`, from the pool when one of the right size is there (its content is
    /// whatever the last job left: callers write before they read, or clear).
    fn take(&'static self, label: &str, bytes: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let mut jobs = self.job.lock().unwrap_or_else(|e| e.into_inner());
        let me = std::thread::current().id();
        let i = match jobs.iter().position(|(t, _)| *t == me) {
            Some(i) => i,
            None => {
                jobs.push((me, self.pool.job(&self.device)));
                jobs.len() - 1
            }
        };
        jobs[i].1.buffer(label, bytes, usage)
    }

    /// A storage buffer of at least `bytes`, usable as copy source and destination (content undefined, see [`Self::take`]).
    fn buffer(&'static self, label: &str, bytes: u64) -> wgpu::Buffer {
        self.take(label, bytes, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST)
    }

    /// A buffer that can only be copied from, holding `data` (a mapped staging buffer from the pool, filled by several
    /// threads; a fresh staging buffer per job would cost the page faults of hundreds of MB every time).
    fn staged(&'static self, label: &str, data: &[u8]) -> Option<wgpu::Buffer> {
        let b = self.take(label, data.len() as u64, wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC);
        let size = (data.len() as u64).div_ceil(4) * 4;
        let sl = b.slice(..size);
        // a pooled staging buffer is idle (its job was waited for): mapped at the next poll, no wait for the queue
        pools::gpu_queue::map_idle(&self.device, sl, wgpu::MapMode::Write, "look staging").ok()?;
        {
            let mut m = sl.get_mapped_range_mut().ok()?;
            let data = pad4(data);
            par_write(m.slice(..), &data);
        }
        b.unmap();
        Some(b)
    }

    /// A storage buffer holding `data` (copied from a staging buffer before the job's first submit). `None`: the
    /// staging buffer could not be mapped.
    fn upload(&'static self, label: &str, data: &[u8]) -> Option<wgpu::Buffer> {
        let st = self.staged("look staging", data)?;
        let b = self.buffer(label, data.len() as u64);
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("look upload") });
        enc.copy_buffer_to_buffer(&st, 0, &b, 0, (data.len() as u64).div_ceil(4) * 4);
        self.queue.submit([enc.finish()]);
        Some(b)
    }

    /// The running job is over: its buffers go back to the pool (`keep`) or are dropped (after a failure). The pool
    /// gives its idle buffers back after `pools::gpu_buffers::KEEP` without a job (the memory book, `pools::gpu_ledger`).
    fn end_job(&'static self, keep: bool) {
        let me = std::thread::current().id();
        let job = {
            let mut jobs = self.job.lock().unwrap_or_else(|e| e.into_inner());
            jobs.iter().position(|(t, _)| *t == me).map(|i| jobs.swap_remove(i).1)
        };
        if let Some(job) = job {
            job.finish(keep);
        }
    }

    /// Does this thread run a job of the look stage already (a nested one computes on the processor)?
    fn running_here(&self) -> bool {
        let me = std::thread::current().id();
        self.job.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(t, _)| *t == me)
    }
}

thread_local! {
    static CPU_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// a buffer of the job running on this thread failed: its later batches record nothing either (reset by
    /// [`Job::start`])
    static JOB_FAILED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with the GPU path switched off on this thread (comparisons and tests).
pub fn cpu_only<R>(f: impl FnOnce() -> R) -> R {
    let old = CPU_ONLY.with(|c| c.replace(true));
    let r = f();
    CPU_ONLY.with(|c| c.set(old));
    r
}

/// Is the look stage kept on the processor on this thread ([`cpu_only`]) or by the way of computing ([`pools::exec`])? Also asked by the
/// per-pixel loop ([`crate::look_pixel`]).
pub fn cpu_disabled() -> bool {
    CPU_ONLY.with(|c| c.get()) || !pools::exec::stage(pools::Stage::Look)
}

/// May the look stage compute on the card now (allowed, and its device opened, which sets the card's budget)?
pub(crate) fn card_ready() -> bool {
    gpu().is_some()
}

fn gpu() -> Option<&'static Gpu> {
    if !pools::gpu_allowed() || cpu_disabled() {
        return None;
    }
    GPU.get(Gpu::new)
}

fn timing() -> bool {
    static T: OnceLock<bool> = OnceLock::new();
    *T.get_or_init(|| std::env::var_os("GRAINEO_LOOK_GPU_TIMING").is_some())
}

/// `GRAINEO_LOOK_GPU_TIMING=2`: every dispatch timed on its own (slower overall).
fn timing_each() -> bool {
    static T: OnceLock<bool> = OnceLock::new();
    *T.get_or_init(|| std::env::var("GRAINEO_LOOK_GPU_TIMING").as_deref() == Ok("2"))
}

/// Number of workgroups for `n` threads as a 2D grid (x at most 65 535 groups).
fn groups(n: usize) -> (u32, u32) {
    let g = n.div_ceil(WG as usize).max(1);
    let x = g.min(65_535);
    (x as u32, g.div_ceil(x) as u32)
}

/// Parameters of one dispatch (`P` in the shaders).
#[derive(Clone, Copy)]
pub(crate) struct Params([u32; PARAM_WORDS]);

impl Params {
    pub(crate) fn new() -> Self {
        Params([0; PARAM_WORDS])
    }
    pub(crate) fn u(mut self, i: usize, v: usize) -> Self {
        self.0[i] = v as u32;
        self
    }
    pub(crate) fn f(mut self, i: usize, v: f32) -> Self {
        self.0[i] = v.to_bits();
        self
    }
    /// Filter taps from word 16 on.
    pub(crate) fn taps(mut self, k: &[f32]) -> Self {
        for (i, v) in k.iter().enumerate() {
            self.0[16 + i] = v.to_bits();
        }
        self
    }
}

/// Records the dispatches of one submit.
pub(crate) struct Batch<'a> {
    g: &'a Gpu,
    enc: wgpu::CommandEncoder,
    /// bind groups and parameter buffers live until the submit
    keep: Vec<(wgpu::BindGroup, wgpu::Buffer)>,
    /// dispatches not recorded yet (kernel, index into `keep`, workgroups): recorded together in one compute pass
    pending: Vec<(&'static str, usize, (u32, u32))>,
    created: Instant,
    /// threads recorded since the last submit (see [`PACER`])
    units: u64,
    /// a parameter buffer failed: nothing more is recorded (see [`Batch::dispatch`])
    failed: bool,
}

/// Card time per thread of the look stage, learnt from its slices (`pools::gpu_budget`).
static PACER: pools::gpu_budget::SlicePacer = pools::gpu_budget::SlicePacer::new();

impl<'a> Batch<'a> {
    fn new(g: &'a Gpu) -> Self {
        Batch { g, enc: g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("look stage") }), keep: Vec::new(), pending: Vec::new(), created: Instant::now(), units: 0, failed: false }
    }

    /// One kernel over `threads` threads with the buffers in `slots` (slot number, buffer); free slots get dummies.
    pub(crate) fn run(&mut self, entry: &'static str, p: Params, threads: usize, slots: &[(usize, &wgpu::Buffer)]) {
        let (gx, gy) = groups(threads);
        let p = p.u(15, gx as usize * WG as usize);
        self.dispatch(entry, p, (gx, gy), slots);
    }

    /// One kernel over a w × h grid of threads (workgroups of 64 × 4, see `look_gpu_blur.wgsl`).
    pub(crate) fn run_2d(&mut self, entry: &'static str, p: Params, w: usize, h: usize, slots: &[(usize, &wgpu::Buffer)]) {
        self.dispatch(entry, p, (w.div_ceil(64) as u32, h.div_ceil(4) as u32), slots);
    }

    fn dispatch(&mut self, entry: &'static str, p: Params, (gx, gy): (u32, u32), slots: &[(usize, &wgpu::Buffer)]) {
        // after a failed buffer nothing more is recorded: the job is lost anyway (its read sees the error) and every
        // further dispatch would bind invalid objects again
        if self.failed || JOB_FAILED.with(|f| f.get()) {
            return;
        }
        let Some(pbuf) = pools::try_buffer_init(&self.g.device, Some("look params"), bytemuck::cast_slice(&p.0), wgpu::BufferUsages::UNIFORM) else {
            self.failed = true;
            JOB_FAILED.with(|f| f.set(true));
            return;
        };
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: pbuf.as_entire_binding() }];
        for s in 0..SLOTS {
            let b = slots.iter().find(|(k, _)| *k == s).map_or(&self.g.dummies[s], |(_, b)| *b);
            entries.push(wgpu::BindGroupEntry { binding: s as u32 + 1, resource: b.as_entire_binding() });
        }
        let bind = self.g.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.g.layout, entries: &entries });
        self.keep.push((bind, pbuf));
        self.pending.push((entry, self.keep.len() - 1, (gx, gy)));
        self.units += gx as u64 * gy as u64 * 256;
        if PACER.units_per_slice().is_some_and(|limit| self.units >= limit) && !timing_each() {
            self.slice();
        }
        if timing_each() {
            self.flush();
            // measurement only: every dispatch alone, waited for
            let t = Instant::now();
            let enc = std::mem::replace(&mut self.enc, self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("look stage") }));
            if let Some(index) = self.g.queue.submit([enc.finish()]) {
                let _ = pools::gpu_queue::wait_for(&self.g.device, &index, PATIENCE, "look stage dispatch");
            }
            eprintln!("look gpu:   {entry} {gx}×{gy} groups {:.2} ms", t.elapsed().as_secs_f64() * 1000.0);
        }
    }

    /// Records the pending dispatches in one compute pass (wgpu orders them: each sees the writes of the ones before).
    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let mut pass = self.enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("look stage"), timestamp_writes: None });
        for (entry, k, (gx, gy)) in self.pending.drain(..) {
            pass.set_pipeline(self.g.pipeline(entry));
            pass.set_bind_group(0, &self.keep[k].0, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
    }

    /// Submits what is recorded as one slice of about `pools::gpu_budget::SLICE` card time and waits for it, so the
    /// window can draw between two slices (a whole job in one submit holds the card for up to hundreds of ms).
    fn slice(&mut self) {
        self.flush();
        let enc = std::mem::replace(&mut self.enc, self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("look stage") }));
        let t = Instant::now();
        // a submission that did not reach the card (wgpu 31: no index) is an error of the device and fails the job
        let index = self.g.queue.submit([enc.finish()]);
        if index.is_some_and(|index| pools::gpu_queue::wait_for(&self.g.device, &index, PATIENCE, "look stage slice").is_ok()) {
            PACER.learn(self.units, t.elapsed());
        }
        self.units = 0;
        // a job of higher purpose waiting for the card goes first (the look stage is not cancelled midway: its
        // caller expects a result, and one job is a few slices)
        let _ = pools::card::between_slices().map_err(|_| ());
    }

    /// Buffer copy between the dispatches.
    pub(crate) fn copy(&mut self, src: &wgpu::Buffer, so: u64, dst: &wgpu::Buffer, d_o: u64, bytes: u64) {
        self.flush();
        self.enc.copy_buffer_to_buffer(src, so, dst, d_o, bytes);
    }

    /// Zeroes a buffer between the dispatches.
    pub(crate) fn clear(&mut self, b: &wgpu::Buffer) {
        self.flush();
        self.enc.clear_buffer(b, 0, None);
    }

    pub(crate) fn submit(mut self) {
        self.flush();
        let t = Instant::now();
        let index = self.g.queue.submit([self.enc.finish()]);
        if let (true, Some(index)) = (timing(), index) {
            // measurement only: wait for this submit to see how long the card works on it
            let _ = pools::gpu_queue::wait_for(&self.g.device, &index, PATIENCE, "look stage submit");
            eprintln!("look gpu: submit of {} dispatches: recorded in {:.1} ms, GPU {:.1} ms", self.keep.len(), (t - self.created).as_secs_f64() * 1000.0, t.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

/// Longest wait for the card: a job that is not done by then counts as a lost device (driver hang, sleeping
/// external GPU); the processor computes from then on instead of the stage blocking forever.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(20);

/// Slot numbers of the shaders.
pub(crate) const F0: usize = 0;
pub(crate) const F1: usize = 1;
pub(crate) const F2: usize = 2;
pub(crate) const F3: usize = 3;
pub(crate) const F4: usize = 4;
pub(crate) const F5: usize = 5;
pub(crate) const F6: usize = 6;
pub(crate) const F7: usize = 7;
pub(crate) const U0: usize = 8;

/// Separable blur of an interleaved buffer `buf` (w × h × ch) through the scratch buffer `tmp`, result in `buf`.
enum Blur<'k> {
    /// `color_eq::gauss`: centre weight, then the weights at distance 1, 2 …
    Symmetric(&'k [f32]),
    /// `local_contrast::gauss_small`: all 2r+1 taps
    Taps(&'k [f32]),
    /// `local_contrast::box_blur`, radius
    Box(usize),
}

/// Blurs `buf` (w × h × ch) through the scratch buffer `tmp`; the result ends in `buf` (passed mutably, so a kernel may
/// hand the result over by swapping the two). `false`: not possible on the GPU (too many taps).
fn blur(b: &mut Batch, buf: &mut wgpu::Buffer, tmp: &mut wgpu::Buffer, w: usize, h: usize, ch: usize, kind: Blur) -> bool {
    let (mode, r, taps): (usize, usize, &[f32]) = match kind {
        Blur::Symmetric(k) => (0, k.len() - 1, k),
        Blur::Taps(k) => (1, k.len() / 2, k),
        Blur::Box(r) => (2, r, &[]),
    };
    if taps.len() > TAPS {
        return false;
    }
    let p = Params::new().u(0, w).u(1, h).u(2, ch).u(3, r).u(4, mode).taps(taps);
    if !(1..=4).contains(&ch) {
        return false;
    }
    b.run_2d(blur_entry(false, ch, mode), p, w, h, &[(F0, buf), (F1, tmp)]);
    b.run_2d(blur_entry(true, ch, mode), p, w, h, &[(F0, tmp), (F1, buf)]);
    true
}

pub use crate::local_contrast::Pixels;

/// Holds the GPU for one job and checks it afterwards.
struct Job {
    g: &'static Gpu,
    /// the job's buffers in the memory book (estimated as for every full-size job, `pools::GPU_BYTES_PER_PIXEL`), so
    /// resting buffers of other owners make room first and a card too small for it is never asked
    _booking: pools::gpu_ledger::Booking,
    errors: u64,
    /// out-of-memory and validation errors of this job: one verdict instead of a cascade (`pools::gpu_scope`)
    scope: Option<pools::gpu_scope::JobScope>,
    t: Instant,
    ok: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.g.end_job(self.ok);
    }
}

impl Job {
    /// `bound`: sizes of the largest buffers bound to a kernel; `plain`: of the largest buffers only copied from or to.
    /// Waits for the card's turn (`pools::card`): the processor computes only without a card, over the budget, after a
    /// card error or when this thread runs a look job already.
    fn start(pixels: usize, bound: &[u64], plain: &[u64]) -> Option<(Job, pools::card::Turn)> {
        let g = gpu()?;
        if !pools::gpu_fits_memory(pixels) || bound.iter().any(|&b| b > g.max_binding || b > g.max_buffer) || plain.iter().any(|&b| b > g.max_buffer) {
            return None;
        }
        if g.running_here() {
            return None;
        }
        let booking = pools::gpu_ledger::process_book().book(pools::gpu_ledger::Class::Work, (pixels as u64).saturating_mul(pools::GPU_BYTES_PER_PIXEL))?;
        let guard = pools::card::turn("look stage")?;
        let errors = pools::gpu_errors();
        JOB_FAILED.with(|f| f.set(false));
        let scope = Some(pools::gpu_scope::JobScope::open(&g.device, "look stage"));
        Some((Job { g, _booking: booking, errors, scope, t: Instant::now(), ok: false }, guard))
    }

    fn lap(&mut self, what: &str) {
        if timing() {
            eprintln!("look gpu: {what} {:.1} ms", self.t.elapsed().as_secs_f64() * 1000.0);
        }
        self.t = Instant::now();
    }

    /// A buffer the result is copied into and read back from.
    fn readback(&self, bytes: usize) -> wgpu::Buffer {
        self.g.take("look readback", bytes as u64, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST)
    }

    /// Copies `src` back into `out` (bytes) after all submitted work; `false` on any GPU error.
    fn read(&mut self, src: &wgpu::Buffer, out: &mut [u8]) -> bool {
        let rb = self.readback(out.len());
        let mut enc = self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("look readback") });
        enc.copy_buffer_to_buffer(src, 0, &rb, 0, (out.len() as u64).div_ceil(4) * 4);
        match self.g.queue.submit([enc.finish()]) {
            Some(index) => self.finish_after(&rb, out, &index),
            // the copy did not reach the card: give the buffers back as after a failed mapping
            None => self.copy_out(&rb, out, false),
        }
    }

    /// [`Job::finish`] after submission `index` (the one that copied into `rb`).
    fn finish_after(&mut self, rb: &wgpu::Buffer, out: &mut [u8], index: &wgpu::SubmissionIndex) -> bool {
        let sl = rb.slice(..);
        let mapped = pools::gpu_queue::map_read(&self.g.device, sl, index, PATIENCE, "look stage").is_ok();
        self.copy_out(rb, out, mapped)
    }

    /// Waits until the job's last copy into the readback buffer `rb` is done (not for other paths' later work) and
    /// copies it into `out`; `false` on any GPU error.
    fn finish(&mut self, rb: &wgpu::Buffer, out: &mut [u8]) -> bool {
        let mapped = pools::gpu_queue::map_read_when_done(&self.g.device, rb.slice(..), PATIENCE, "look stage").is_ok();
        self.copy_out(rb, out, mapped)
    }

    fn copy_out(&mut self, rb: &wgpu::Buffer, out: &mut [u8], mapped: bool) -> bool {
        if !mapped {
            return false;
        }
        let sl = rb.slice(..);
        self.lap("computed");
        if let Some(scope) = self.scope.take() {
            if !scope.close() {
                return false;
            }
        }
        if pools::gpu_errors() != self.errors {
            return false;
        }
        let Ok(data) = sl.get_mapped_range() else { return false };
        par_copy(out, &data[..out.len()]);
        drop(data);
        rb.unmap();
        self.lap("downloaded");
        self.ok = true;
        true
    }
}

/// Clarity and texture of process 2 ([`crate::local_contrast::apply`] / `apply_u16`) on the GPU, in place. `false`:
/// not done (no GPU, too large, busy, error) – the caller computes on the processor.
#[allow(clippy::too_many_arguments)]
pub fn local_contrast(px: Pixels, w: usize, h: usize, clarity: f32, texture: f32, full_max: f32, scale: f32, mid: bool, origin: [usize; 2]) -> bool {
    contrast(px, w, h, clarity, texture, full_max, scale, mid, origin, None)
}

/// The two band sums of [`crate::local_contrast`] (coarse = clarity, fine = texture; all levels with `clarity` ≠ 0, else
/// only the fine ones) computed on the GPU into `coarse` and `fine` (w × h each); the pixels stay as they are. `false`:
/// not done.
#[allow(clippy::too_many_arguments)]
pub(crate) fn local_contrast_bands(px: Pixels, w: usize, h: usize, clarity: f32, full_max: f32, scale: f32, mid: bool, origin: [usize; 2], coarse: &mut [f32], fine: &mut [f32]) -> bool {
    contrast(px, w, h, clarity, 0.0, full_max, scale, mid, origin, Some((coarse, fine)))
}

#[allow(clippy::too_many_arguments)]
fn contrast(px: Pixels, w: usize, h: usize, clarity: f32, texture: f32, full_max: f32, scale: f32, mid: bool, origin: [usize; 2], bands: Option<(&mut [f32], &mut [f32])>) -> bool {
    let n = w * h;
    if bands.as_ref().is_some_and(|(c, f)| c.len() != n || f.len() != n) {
        return false;
    }
    let image_bytes = match &px {
        Pixels::U16(d) => (d.len() as u64 * 2).div_ceil(4) * 4,
        Pixels::F32(d) => d.len() as u64 * 4,
    };
    let len = match &px {
        Pixels::U16(d) => d.len(),
        Pixels::F32(d) => d.len(),
    };
    if len != n * 3 {
        return false;
    }
    let Some((mut job, _guard)) = Job::start(n, &[image_bytes, n as u64 * 8], &[]) else { return false };
    let g = job.g;
    let u16 = matches!(px, Pixels::U16(_));
    let image = match &px {
        Pixels::U16(d) => g.upload("look image", bytemuck::cast_slice(d)),
        Pixels::F32(d) => g.upload("look image", bytemuck::cast_slice(d)),
    };
    let Some(image) = image else { return false };
    job.lap("uploaded");
    let Some(sums) = contrast_record(g, &image, u16, w, h, clarity, texture, full_max, scale, mid, origin, bands.is_some()) else { return false };
    if let (Some((coarse, fine)), Some((acc, acc2))) = (bands, sums) {
        return job.read(&acc, bytemuck::cast_slice_mut(coarse)) && job.read(&acc2, bytemuck::cast_slice_mut(fine));
    }
    match px {
        Pixels::U16(d) => job.read(&image, bytemuck::cast_slice_mut(d)),
        Pixels::F32(d) => job.read(&image, bytemuck::cast_slice_mut(d)),
    }
}

/// Records and submits clarity and texture of process 2 on the resident image `image` (16-bit packed when `u16`, else
/// encoded floats, 3 per pixel). `bands`: compute the two band sums (coarse, fine) and return them instead of changing
/// the image. `None`: not possible on the GPU.
#[allow(clippy::too_many_arguments)]
fn contrast_record(g: &'static Gpu, image: &wgpu::Buffer, u16: bool, w: usize, h: usize, clarity: f32, texture: f32, full_max: f32, scale: f32, mid: bool, origin: [usize; 2], bands: bool) -> Option<Option<(wgpu::Buffer, wgpu::Buffer)>> {
    let n = w * h;
    let plan = crate::local_contrast::plan(full_max, scale, clarity == 0.0, mid);
    let (gc, gf) = crate::local_contrast::gains(clarity, texture, mid);
    // tables: decoding (of every 16-bit value or over 0 … 1 in 65 536 steps) and encoding
    let dec = if u16 { g.upload("look decode16", bytemuck::cast_slice(crate::local_contrast::decode16())) } else { g.upload("look decode", bytemuck::cast_slice(crate::ucs::decode_table())) };
    let enc_t = g.upload("look encode", bytemuck::cast_slice(crate::ucs::encode_table()));
    let (Some(dec), Some(enc_t)) = (dec, enc_t) else { return None };
    let mut low = g.buffer("look low", n as u64 * 4);
    let mut next = g.buffer("look next", n as u64 * 4);
    let acc = g.buffer("look bands", n as u64 * 4);
    // second band sum (fine) when both are wanted
    let acc2 = bands.then(|| g.buffer("look bands fine", n as u64 * 4));
    // moments and scratch at the size of the finest level (moments at full resolution are the largest)
    let mut mom_size = 0;
    for lv in &plan.levels {
        let d = crate::local_contrast::moment_step(lv.sigma);
        let [px, py] = crate::local_contrast::phase(origin, d);
        mom_size = mom_size.max((w + px).div_ceil(d) * (h + py).div_ceil(d) * 2);
    }
    let mut mom = g.buffer("look moments", mom_size as u64 * 4);
    let mut tmp = g.buffer("look scratch", mom_size as u64 * 4);
    let mut b = Batch::new(g);
    b.clear(&acc);
    if let Some(a2) = &acc2 {
        b.clear(a2);
    }
    let lum = Params::new().u(0, n).f(1, plan.first_bias);
    if u16 {
        b.run("lc_lum_u16", lum, n, &[(U0, image), (F0, &dec), (F1, &low)]);
    } else {
        b.run("lc_lum_f32", lum, n, &[(F2, image), (F0, &dec), (F1, &low)]);
    }
    // the moments of the next level are already there (written by the level before)
    let mut have_moments = false;
    for (li, lv) in plan.levels.iter().enumerate() {
        let d = crate::local_contrast::moment_step(lv.sigma);
        // the grid of the moments on the whole image ([`crate::local_contrast::phase`])
        let [px, py] = crate::local_contrast::phase(origin, d);
        let (sw, sh) = ((w + px).div_ceil(d), (h + py).div_ceil(d));
        if !have_moments && d == 1 {
            b.run("lc_moments", Params::new().u(0, n).f(1, plan.center), n, &[(F1, &low), (F3, &mom)]);
        } else if !have_moments {
            let p = Params::new().u(0, w).u(1, h).u(2, d).u(3, sw).u(4, sh).f(5, plan.center).u(6, px).u(7, py);
            b.run("lc_moments_down", p, sw * sh, &[(F1, &low), (F3, &mom)]);
        }
        let s = lv.sigma / d as f32;
        if s < 2.0 {
            let k = crate::local_contrast::small_kernel(s);
            if !blur(&mut b, &mut mom, &mut tmp, sw, sh, 2, Blur::Taps(&k)) {
                return None;
            }
        } else {
            let r = crate::local_contrast::box_radius(s);
            if r > 0 {
                for _ in 0..3 {
                    blur(&mut b, &mut mom, &mut tmp, sw, sh, 2, Blur::Box(r));
                }
            }
        }
        let p = Params::new()
            .u(0, w)
            .u(1, h)
            .u(2, d)
            .u(3, sw)
            .u(4, sh)
            .f(5, plan.center)
            .f(6, if acc2.is_some() { lv.wc } else { gc * lv.wc + gf * lv.wf })
            .u(11, acc2.is_some() as usize)
            .f(12, lv.wf)
            .f(7, lv.noise)
            .f(8, lv.diff.unwrap_or(0.0))
            .u(9, lv.diff.is_some() as usize)
            .u(13, px)
            .u(14, py);
        let fuse = lv.diff.is_some() && plan.levels.get(li + 1).is_some_and(|nl| crate::local_contrast::moment_step(nl.sigma) == 1);
        let mut slots = vec![(F1, &low), (F3, &mom), (F4, &tmp), (F6, &acc), (F7, &next)];
        if let Some(a2) = &acc2 {
            slots.push((F5, a2));
        }
        b.run("lc_level", p.u(10, fuse as usize), n, &slots);
        if fuse {
            std::mem::swap(&mut mom, &mut tmp);
        }
        have_moments = fuse;
        // one submit per level (a slow card never runs long on one)
        b.submit();
        b = Batch::new(g);
        std::mem::swap(&mut low, &mut next);
    }
    if let Some(a2) = acc2 {
        b.submit();
        return Some(Some((acc, a2)));
    }
    if u16 {
        let values = n * 3;
        b.run("lc_apply_u16", Params::new().u(0, values), values.div_ceil(2), &[(U0, image), (F0, &dec), (F2, &enc_t), (F6, &acc)]);
    } else {
        b.run("lc_apply_f32", Params::new().u(0, n), n, &[(F2, image), (F0, &dec), (F5, &enc_t), (F6, &acc)]);
    }
    b.submit();
    Some(None)
}

/// Copies `src` into a write-only mapping in pieces of 8 MB on the worker threads.
fn par_write(mut dst: wgpu::WriteOnly<'_, [u8]>, src: &[u8]) {
    use rayon::prelude::*;
    assert_eq!(dst.len(), src.len());
    // the mapping is exclusive to `dst` while it lives, and the pieces do not overlap
    let base = dst.as_raw_ptr().as_ptr() as *mut u8 as usize;
    src.par_chunks(8 << 20).enumerate().for_each(|(i, piece)| {
        // SAFETY: `base + i·8 MB … + piece.len()` lies inside the mapping (same length as `src`), each piece is
        // written by one thread only, and nothing reads the mapping meanwhile
        unsafe { std::ptr::copy_nonoverlapping(piece.as_ptr(), (base as *mut u8).add(i * (8 << 20)), piece.len()) };
    });
}

/// Copies `src` into `dst` in pieces of 8 MB on the worker threads.
fn par_copy(dst: &mut [u8], src: &[u8]) {
    use rayon::prelude::*;
    dst.par_chunks_mut(8 << 20).zip(src.par_chunks(8 << 20)).for_each(|(d, s)| d.copy_from_slice(s));
}

/// Bytes padded with zeros to a multiple of 4.
fn pad4(b: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if b.len().is_multiple_of(4) {
        std::borrow::Cow::Borrowed(b)
    } else {
        let mut v = b.to_vec();
        v.resize(b.len().div_ceil(4) * 4, 0);
        std::borrow::Cow::Owned(v)
    }
}

/// Rows of one colour-mixer band (core, without the overlap): about 2 MP per band, so a band's buffers stay a few
/// hundred MB and one submit short.
const MIXER_BAND_PIXELS: usize = 2_000_000;

/// The static tables of the colour mixer in one buffer (see `look_gpu_mixer.wgsl`): decoding, encoding, gamut boundary,
/// back-conversion table. Built once per device.
fn mixer_tables(g: &Gpu) -> &wgpu::Buffer {
    static T: OnceLock<wgpu::Buffer> = OnceLock::new();
    // the back-conversion table is built in parallel, outside of any OnceLock initialiser
    let back = crate::color_eq::back_table();
    T.get_or_init(|| {
        let mut v: Vec<f32> = Vec::with_capacity(65537 * 2 + crate::ucs::LUT_ELEM + back.len() * 3);
        v.extend_from_slice(crate::ucs::decode_table());
        v.extend_from_slice(crate::ucs::encode_table());
        v.extend_from_slice(crate::ucs::srgb_gamut_lut());
        v.extend(back.iter().flatten());
        // own buffer for the device's lifetime (not from the job pool)
        pools::buffer_init(&g.device, Some("look mixer tables"), bytemuck::cast_slice(&v), wgpu::BufferUsages::STORAGE)
    })
}

/// Colour mixer of processes 2 and 3 ([`crate::color_eq::apply`], the path of large images) on the GPU, in place on the
/// encoded float image `data` (w × h × 3), in bands of rows with the overlap the filters need. `false`: not done – the
/// caller computes on the processor.
pub(crate) fn color_eq(eq: &crate::color_eq::ColorEq, data: &mut [f32], w: usize, h: usize, roi_scale: f32) -> bool {
    use crate::color_eq::Radii;
    let n = w * h;
    if data.len() != n * 3 || w == 0 || h == 0 {
        return false;
    }
    let rad = Radii::at(roi_scale);
    let margin = rad.margin();
    let rows = (MIXER_BAND_PIXELS / w).max(64).min(h);
    let ext_rows = (rows + 2 * margin).min(h);
    let nb = w * ext_rows;
    let Some((mut job, _guard)) = Job::start(n, &[nb as u64 * 16], &[(n * 12) as u64]) else { return false };
    let g = job.g;
    // the whole input goes up once (copied band by band into the working buffers), the result comes back the same way
    let Some(input) = g.staged("look mixer input", bytemuck::cast_slice(data)) else { return false };
    let rb = job.readback(n * 12);
    job.lap("uploaded");
    if !color_eq_record(g, eq, &input, &rb, w, h, roi_scale) {
        return false;
    }
    job.finish(&rb, bytemuck::cast_slice_mut(data))
}

/// Records and submits the colour mixer from `input` (encoded floats, 3 per pixel, any buffer that can be copied from)
/// into `dest` (any buffer that can be copied to; not `input`, the bands read their neighbours' rows). `false`: not
/// possible on the GPU.
fn color_eq_record(g: &'static Gpu, eq: &crate::color_eq::ColorEq, input: &wgpu::Buffer, dest: &wgpu::Buffer, w: usize, h: usize, roi_scale: f32) -> bool {
    use crate::color_eq::{gauss_taps, Radii, FILTER_MIN_SIGMA};
    let rad = Radii::at(roi_scale);
    let margin = rad.margin();
    let rows = (MIXER_BAND_PIXELS / w).max(64).min(h);
    let ext_rows = (rows + 2 * margin).min(h);
    let nb = w * ext_rows;
    let tables = mixer_tables(g);
    let mut et: Vec<f32> = Vec::with_capacity(3 * crate::ucs::LUT_ELEM);
    et.extend_from_slice(&eq.hue);
    et.extend_from_slice(&eq.sat);
    et.extend_from_slice(&eq.bright);
    let Some(eqt) = g.upload("look mixer sliders", bytemuck::cast_slice(&et)) else { return false };
    let buf = |label: &str, ch: usize| g.buffer(label, (nb * ch) as u64 * 4);
    let (rgb, out) = (buf("mixer rgb", 3), g.buffer("mixer out", (w * rows * 3) as u64 * 4));
    let (uv, lstar, mut ss, mut mean, mut cov) = (buf("mixer uv", 2), buf("mixer l", 1), buf("mixer sat", 2), buf("mixer mean", 2), buf("mixer cov", 3));
    let (mut a, mut b4, hsb, mut grad, mut cs, mut bs, mut xc) = (buf("mixer a", 4), buf("mixer b", 2), buf("mixer hsb", 4), buf("mixer grad", 1), buf("mixer cs", 1), buf("mixer bs", 1), buf("mixer xc", 4));
    // scratch buffers per channel count: a blur may hand its result over in the scratch buffer (see [`blur`])
    let mut scratch: [wgpu::Buffer; 4] = std::array::from_fn(|c| buf("mixer scratch", c + 1));
    let white = crate::ucs::y_to_l_star(1.0);
    let lk = (15.932993652962535f32 / white).log2();
    let shift = crate::color_eq::sat_shift();
    let bright_shift = shift + 0.01 * eq.max_brightness;
    let gradient_amp = 4.0 * eq.max_brightness.sqrt() * roi_scale * roi_scale;
    let prefilter = rad.hue > FILTER_MIN_SIGMA;
    let guided = rad.par > FILTER_MIN_SIGMA;
    for y0 in (0..h).step_by(rows) {
        let y1 = (y0 + rows).min(h);
        let (e0, e1) = (y0.saturating_sub(margin), (y1 + margin).min(h));
        let hb = e1 - e0;
        let m = w * hb;
        let mut bt = Batch::new(g);
        bt.copy(input, (e0 * w * 12) as u64, &rgb, 0, (m * 12) as u64);
        let p = Params::new().u(0, m);
        bt.run("eq_input", p.u(1, prefilter as usize), m, &[(F0, &rgb), (F1, &uv), (F2, &lstar), (F3, &ss), (F4, &mean), (F5, &cov), (F7, tables)]);
        let mut ok = true;
        // Gaussian of `color_eq::gauss` (nothing below 0.1 px)
        let mut gauss = |bt: &mut Batch, x: &mut wgpu::Buffer, ch: usize, sigma: f32| {
            if let Some(k) = gauss_taps(sigma) {
                ok &= blur(bt, x, &mut scratch[ch - 1], w, hb, ch, Blur::Symmetric(&k));
            }
        };
        gauss(&mut bt, &mut ss, 2, rad.sat);
        if prefilter {
            // mean and covariance of the guide UV, slopes of the prefilter
            gauss(&mut bt, &mut mean, 2, rad.hue);
            gauss(&mut bt, &mut cov, 3, rad.hue);
            bt.run("eq_prefilter_slopes", p.u(1, eq.steady as usize), m, &[(F1, &mean), (F2, &cov), (F3, &a), (F4, &b4)]);
            gauss(&mut bt, &mut a, 4, rad.hue);
            gauss(&mut bt, &mut b4, 2, rad.hue);
        }
        let ph = p.u(1, prefilter as usize).f(2, shift).f(3, white).u(4, guided as usize);
        bt.run("eq_prefilter_hsb", ph, m, &[(F0, &uv), (F1, &mean), (F2, &lstar), (F3, &a), (F4, &b4), (F5, &ss), (F6, &hsb), (F7, &cov)]);
        if w >= 3 && hb >= 3 {
            bt.run("eq_scharr", p.u(1, w).u(2, hb), m, &[(F0, &ss), (F1, &grad)]);
        } else {
            bt.clear(&grad);
        }
        gauss(&mut bt, &mut grad, 1, rad.scharr);
        bt.run("eq_corrections", p.u(1, guided as usize).u(2, eq.steady as usize), m, &[(F1, &cs), (F2, &bs), (F3, &hsb), (F4, &uv), (F5, &ss), (F6, &eqt), (F7, &xc)]);
        if guided {
            // guided filter of the corrections by the prefiltered chromaticity
            gauss(&mut bt, &mut mean, 2, rad.par);
            gauss(&mut bt, &mut cov, 3, rad.par);
            gauss(&mut bt, &mut cs, 1, rad.par);
            gauss(&mut bt, &mut bs, 1, 0.1 * rad.par);
            gauss(&mut bt, &mut xc, 4, rad.par);
            bt.run("eq_guide_slopes", p.u(1, eq.steady as usize), m, &[(F1, &cs), (F2, &bs), (F3, &xc), (F4, &mean), (F5, &cov), (F6, &a), (F7, &b4)]);
            gauss(&mut bt, &mut a, 4, rad.par);
            gauss(&mut bt, &mut b4, 2, rad.par);
        }
        let core = w * (y1 - y0);
        let po = Params::new().u(0, core).u(1, w).u(2, y0 - e0).f(3, shift).f(4, bright_shift).f(5, gradient_amp).f(6, white).f(7, lk).u(8, guided as usize).u(9, eq.steady as usize);
        let (fa, fb) = if guided { (&a, &b4) } else { (&cs, &bs) };
        bt.run("eq_output", po, core, &[(F0, &rgb), (F1, &out), (F2, fa), (F3, &ss), (F4, &grad), (F5, fb), (F6, &hsb), (F7, tables), (U0, &uv)]);
        bt.copy(&out, 0, dest, (y0 * w * 12) as u64, (core * 12) as u64);
        if !ok {
            return false;
        }
        // one submit per band
        bt.submit();
    }
    true
}

/// The look stage resident on the card ([`crate::look_chain`]): one job of this path holds the card, the image goes up
/// once, every stage records on resident buffers (the kernels of this module, the colour mixer, clarity and texture, and
/// the per-pixel loop of [`crate::look_pixel`] on the same shared device), and the result comes back once.
pub(crate) struct Resident {
    job: Job,
    _guard: pools::card::Turn,
}

impl Resident {
    /// Holds the card for one chain over `pixels` pixels whose largest bound buffer has `largest` bytes; `None`: no card,
    /// not allowed, too large, or busy (the caller computes on the processor).
    pub(crate) fn start(pixels: usize, largest: u64) -> Option<Resident> {
        let (job, guard) = Job::start(pixels, &[largest], &[])?;
        Some(Resident { job, _guard: guard })
    }

    /// A buffer holding `data` (from the pool).
    pub(crate) fn upload(&self, label: &str, data: &[u8]) -> Option<wgpu::Buffer> {
        self.job.g.upload(label, data)
    }

    /// A storage buffer of at least `bytes` (from the pool, content undefined).
    pub(crate) fn buffer(&self, label: &str, bytes: u64) -> wgpu::Buffer {
        self.job.g.buffer(label, bytes)
    }

    /// A batch of kernels of this module (submitted with [`Batch::submit`]).
    pub(crate) fn batch(&self) -> Batch<'static> {
        Batch::new(self.job.g)
    }

    /// Clarity and texture of process 2 on the resident 16-bit image, in place.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn contrast_u16(&self, image: &wgpu::Buffer, w: usize, h: usize, clarity: f32, texture: f32, full_max: f32, scale: f32, mid: bool, origin: [usize; 2]) -> bool {
        contrast_record(self.job.g, image, true, w, h, clarity, texture, full_max, scale, mid, origin, false).is_some()
    }

    /// Clarity and texture of process 2 on the resident float image (3 extended encoded values per pixel), in place.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn contrast_f32(&self, image: &wgpu::Buffer, w: usize, h: usize, clarity: f32, texture: f32, full_max: f32, scale: f32, mid: bool, origin: [usize; 2]) -> bool {
        contrast_record(self.job.g, image, false, w, h, clarity, texture, full_max, scale, mid, origin, false).is_some()
    }

    /// The colour mixer of processes 2 and 3 from the resident encoded floats `input` into `dest`.
    pub(crate) fn color_eq(&self, eq: &crate::color_eq::ColorEq, input: &wgpu::Buffer, dest: &wgpu::Buffer, w: usize, h: usize, roi_scale: f32) -> bool {
        color_eq_record(self.job.g, eq, input, dest, w, h, roi_scale)
    }

    /// Reads `src` back into `out` after all submitted work (blocking: worker threads only).
    pub(crate) fn read(&mut self, src: &wgpu::Buffer, out: &mut [u8]) -> bool {
        self.job.read(src, out)
    }
}

/// Card tests of the look stage run one after the other (the path takes one job at a time; a second one would
/// silently compute on the processor).
#[cfg(test)]
pub(crate) static CARD_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    /// The shaders translate for every backend graineo ships with (Metal, D3D12 via HLSL, Vulkan via SPIR-V), checked
    /// with naga as wgpu does it.
    #[test]
    fn shaders_validate_and_translate() {
        for m in MODULES {
            let src = shader_source(m);
            let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{m}: {}", e.emit_to_string(&src)));
            let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{m}: {e:?}"));
            let mut hlsl = String::new();
            let opts = naga::back::hlsl::Options { shader_model: naga::back::hlsl::ShaderModel::V5_1, ..Default::default() };
            naga::back::hlsl::Writer::new(&mut hlsl, &opts, &Default::default()).write(&module, &info, None).unwrap_or_else(|e| panic!("{m} HLSL: {e:?}"));
            naga::back::spv::write_vec(&module, &info, &Default::default(), None).unwrap_or_else(|e| panic!("{m} SPIR-V: {e:?}"));
            naga::back::msl::write_string(&module, &info, &Default::default(), &Default::default()).unwrap_or_else(|e| panic!("{m} MSL: {e:?}"));
        }
        // every listed entry point exists
        for (m, entry) in ENTRIES {
            assert!(shader_source(m).contains(&format!("fn {entry}(")), "{entry}");
        }
    }

    /// A test picture: smooth gradients, hard edges, fine texture and saturated colour patches (encoded, 0 … 1).
    fn picture(w: usize, h: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let (u, t) = (x as f32 / w as f32, y as f32 / h as f32);
                let tex = 0.04 * (((x * 7 + y * 13) % 17) as f32 / 16.0 - 0.5);
                let edge = if (x / 211 + y / 157) % 2 == 0 { 0.25 } else { 0.0 };
                let r = (0.15 + 0.6 * u + edge + tex).clamp(0.0, 1.0);
                let g = (0.1 + 0.7 * t + tex * 0.5).clamp(0.0, 1.0);
                let b = (0.85 - 0.6 * u * t + edge * 0.5).clamp(0.0, 1.0);
                v.extend_from_slice(&[r, g, b]);
            }
        }
        v
    }

    fn max_diff(a: &[f32], b: &[f32]) -> (f32, f32) {
        let mut worst = 0f32;
        let mut sum = 0f64;
        for (x, y) in a.iter().zip(b) {
            let d = (x - y).abs();
            worst = worst.max(d);
            sum += d as f64;
        }
        (worst, (sum / a.len() as f64) as f32)
    }

    /// GPU and processor give the same picture (skipped without a usable GPU).
    #[test]
    fn gpu_matches_processor() {
        let _card = CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let (w, h) = (2600, 1700);
        let src = picture(w, h);
        // no card: skipped; a shader that does not build fails here
        if !pools::gpu_allowed() || GPU.for_test(Gpu::new).is_none() {
            return;
        }
        // clarity and texture, float and 16-bit pixels
        for (clarity, texture, mid) in [(0.8f32, 0.0f32, false), (0.0, 0.9, false), (-0.6, 0.5, false), (0.0, 0.9, true), (-0.6, -0.7, true)] {
            let mut cpu = src.clone();
            cpu_only(|| crate::local_contrast::apply(&mut cpu, w, h, clarity, texture, w as f32, 1.0, mid, [0, 0]));
            let mut gpu_out = src.clone();
            assert!(local_contrast(Pixels::F32(&mut gpu_out), w, h, clarity, texture, w as f32, 1.0, mid, [0, 0]), "GPU path not taken");
            let (worst, mean) = max_diff(&cpu, &gpu_out);
            eprintln!("contrast f32 {clarity} {texture}: max {worst:.2e}, mean {mean:.2e}");
            assert!(worst < 2e-3 && mean < 2e-5, "contrast f32 {clarity} {texture}: max {worst}, mean {mean}");
            // through the public path twice: the first time the GPU applies, the second time (same image) it fills the
            // band cache and the processor applies
            for pass in 0..2 {
                let mut via = src.clone();
                crate::local_contrast::apply(&mut via, w, h, clarity, texture, w as f32, 1.0, mid, [0, 0]);
                let (worst, mean) = max_diff(&cpu, &via);
                assert!(worst < 2e-3 && mean < 2e-5, "contrast apply pass {pass}: max {worst}, mean {mean}");
            }
            let q: Vec<u16> = src.iter().map(|v| (v * 65535.0 + 0.5) as u16).collect();
            let mut c16 = q.clone();
            cpu_only(|| crate::local_contrast::apply_u16(&mut c16, w, h, clarity, texture, w as f32, 1.0, mid, [0, 0]));
            let mut g16 = q.clone();
            assert!(local_contrast(Pixels::U16(&mut g16), w, h, clarity, texture, w as f32, 1.0, mid, [0, 0]));
            let worst = c16.iter().zip(&g16).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap_or(0);
            let off = c16.iter().zip(&g16).filter(|(a, b)| a != b).count();
            eprintln!("contrast u16 {clarity} {texture}: max {worst} steps, {off} values differ");
            assert!(worst <= 64, "contrast u16: {worst}");
            // a crop with its margin and its position on the GPU equals the same crop of the whole image on the GPU
            let full_max = w.max(h) as f32;
            let region = [1311usize, 677usize, 700usize, 500usize];
            let r = crate::local::expand(region, crate::local_contrast::reach(full_max), [w, h]);
            let mut crop: Vec<u16> = (r[1]..r[1] + r[3]).flat_map(|y| q[(y * w + r[0]) * 3..(y * w + r[0] + r[2]) * 3].to_vec()).collect();
            assert!(local_contrast(Pixels::U16(&mut crop), r[2], r[3], clarity, texture, full_max, 1.0, mid, [r[0], r[1]]));
            let mut worst = 0i32;
            for y in 0..region[3] {
                for x in 0..region[2] * 3 {
                    let a = g16[((region[1] + y) * w + region[0]) * 3 + x] as i32;
                    let b = crop[((region[1] - r[1] + y) * r[2] + region[0] - r[0]) * 3 + x] as i32;
                    worst = worst.max((a - b).abs());
                }
            }
            eprintln!("contrast u16 crop on the GPU {clarity} {texture}: max {worst} steps");
            assert!(worst <= 1, "contrast u16 crop on the GPU: {worst}");
        }
        // colour mixer
        let mut hsl = [[0.0f32; 3]; 8];
        hsl[0] = [0.4, -0.6, 0.3];
        hsl[3] = [-0.5, 0.8, -0.4];
        hsl[5] = [0.3, 0.5, 0.6];
        let mut cpu = src.clone();
        cpu_only(|| crate::color_eq::apply(&mut cpu, w, h, &hsl, &[1.0; 8], false, 1.0));
        let mut gpu_out = src.clone();
        let eq = crate::color_eq::ColorEq::new(&hsl, &[1.0; 8], false).expect("sliders set");
        assert!(color_eq(&eq, &mut gpu_out, w, h, 1.0), "GPU path not taken");
        let (worst, mean) = max_diff(&cpu, &gpu_out);
        let big = cpu.iter().zip(&gpu_out).filter(|(a, b)| (*a - *b).abs() > 1e-3).count();
        eprintln!("mixer: max {worst:.2e}, mean {mean:.2e}, {big} values off by more than 1e-3");
        assert!(mean < 2e-5 && big < cpu.len() / 10_000, "mixer: max {worst}, mean {mean}, {big} values");
        // colour mixer with widths per range and soft weights (1.8, process 3): the same tables on both, so the same agreement
        let width = [1.0, 2.5, 1.0, 0.4, 1.0, 3.0, 1.0, 0.6];
        let mut cpu = src.clone();
        cpu_only(|| crate::color_eq::apply(&mut cpu, w, h, &hsl, &width, true, 1.0));
        let mut gpu_out = src.clone();
        let eq = crate::color_eq::ColorEq::new(&hsl, &width, true).expect("sliders set");
        assert!(color_eq(&eq, &mut gpu_out, w, h, 1.0), "GPU path not taken");
        let (worst, mean) = max_diff(&cpu, &gpu_out);
        let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as i32;
        let off = cpu.iter().zip(&gpu_out).filter(|(a, b)| (q(**a) - q(**b)).abs() > 1).count();
        eprintln!("mixer with widths (process 3): max {:.2} codes, mean {mean:.2e}, {off} 16-bit values off by more than one code", worst * 65535.0);
        // process 3 has no hard thresholds (1.8.1): the rounding differences of the graphics card stay at a code
        // (before 1.8.1: thousands where a threshold flipped)
        assert!(worst * 65535.0 <= 2.0 && off <= cpu.len() / 1_000_000, "mixer with widths: max {} codes, {off} values", worst * 65535.0);
        // process 3 with neutral widths, through the public path (the GPU takes images above the cache size); compared
        // as the 16-bit output sees it (clamped to 0 … 1). Bright saturated colours beyond the back-conversion table
        // (saturation or brightness above 1.6) go through the exact conversion, which is ill-conditioned near the UCS
        // lightness limit: there the different rounding of the graphics card (fused multiply-add) shows as a few codes
        // on a few pixels (before 1.8.1: thousands of codes wherever a threshold flipped)
        for (hsl, width) in [(hsl, [1.0f32; 8]), ([[0.6f32, 1.0, -0.8]; 8], width)] {
            let mut cpu = src.clone();
            cpu_only(|| crate::color_eq::apply(&mut cpu, w, h, &hsl, &width, true, 1.0));
            let mut via = src.clone();
            crate::color_eq::apply(&mut via, w, h, &hsl, &width, true, 1.0);
            let clamp = |v: &[f32]| v.iter().map(|x| x.clamp(0.0, 1.0)).collect::<Vec<f32>>();
            let (worst, _) = max_diff(&clamp(&cpu), &clamp(&via));
            let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as i32;
            let off = cpu.iter().zip(&via).filter(|(a, b)| (q(**a) - q(**b)).abs() > 1).count();
            eprintln!("mixer process 3 via apply: max {:.2} codes (0 … 1), {off} 16-bit values off by more than one code", worst * 65535.0);
            assert!(worst * 65535.0 <= 8.0 && off <= cpu.len() / 20_000, "mixer process 3 via apply: max {} codes, {off} values", worst * 65535.0);
        }
    }
}
