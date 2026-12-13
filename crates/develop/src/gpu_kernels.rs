//! A small set of compute kernels on the shared device with one fixed binding layout, for GPU stages made of many
//! simple passes (`analysis_gpu`, `denoise_gpu`).
//!
//! Every kernel sees the same seven bindings (WGSL header [`HEADER`]): `P` parameters, `A`…`D` inputs (read only),
//! `O` and `O2` outputs. A pass binds what it uses and a one-word dummy elsewhere. Buffers stay on the card between
//! passes; one stage = one upload and one read back.

use pools::{GpuDevice, GpuError};

/// Bindings every kernel declares (prepended to each source).
pub const HEADER: &str = r#"
@group(0) @binding(0) var<storage, read> P: array<f32>;
@group(0) @binding(1) var<storage, read> A: array<f32>;
@group(0) @binding(2) var<storage, read> B: array<f32>;
@group(0) @binding(3) var<storage, read> C: array<f32>;
@group(0) @binding(4) var<storage, read> D: array<f32>;
@group(0) @binding(5) var<storage, read_write> O: array<f32>;
@group(0) @binding(6) var<storage, read_write> O2: array<f32>;
// linear invocation index of a 1-D dispatch split over x and y (more than 65535 groups)
fn lin(id: vec3<u32>) -> u32 { return id.x + id.y * 16776960u; }
"#;

/// Threads per group of every kernel (`@workgroup_size(256)`).
pub const GROUP: u32 = 256;

pub struct Kernels {
    layout: wgpu::BindGroupLayout,
    pipes: Vec<(&'static str, wgpu::ComputePipeline)>,
    dummy: wgpu::Buffer,
    /// work buffers of finished jobs, for the next job ([`Kernels::job`])
    pool: pools::BufferPool,
}

/// The work buffers of one job of a [`Kernels`] set, taken from its pool: a series of jobs of the same size (the next
/// photo of the same camera, a slider that recomputes the stage) does not allocate and page-fault hundreds of MB again.
/// Buffers that leave the job (its result) come from [`Kernels::buffer`] instead.
pub struct KernelJob<'a> {
    job: pools::gpu_buffers::Job<'a>,
    queue: &'a wgpu::Queue,
}

impl KernelJob<'_> {
    /// A work buffer of `values` f32 (contents undefined: written before read).
    pub fn buffer(&mut self, values: usize) -> wgpu::Buffer {
        self.job.buffer("stage work", (values.max(1) * 4) as u64, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST)
    }

    /// Parameters of one pass.
    pub fn params(&mut self, p: &[f32]) -> wgpu::Buffer {
        self.job.filled(self.queue, "stage parameters", bytemuck::cast_slice(p), wgpu::BufferUsages::STORAGE)
    }

    /// `data` uploaded into a work buffer.
    pub fn upload(&mut self, label: &str, data: &[u8]) -> wgpu::Buffer {
        self.job.filled(self.queue, label, data, wgpu::BufferUsages::STORAGE)
    }

    /// The card is done with the job (waited for): `ok` gives its buffers back to the pool, otherwise they go.
    pub fn finish(self, ok: bool) {
        self.job.finish(ok);
    }
}

impl Kernels {
    /// Builds the entry points `entries` of `source` (without [`HEADER`]); `Err` when the driver rejects the shader.
    ///
    /// # Safety
    /// Every loop of `source` must end (no runtime loop bounding, see `pools::trusted_shader`).
    pub unsafe fn new(dev: &'static GpuDevice, label: &str, source: &str, entries: &[&'static str]) -> Result<Kernels, pools::NoDevice> {
        let src = format!("{HEADER}\n{source}");
        pools::gpu_device::validated(&dev.device, || {
            // SAFETY: passed on from the caller
            let module = unsafe { pools::trusted_shader(&dev.device, label, &src) };
            let layout_entries: Vec<_> = (0..7u32)
                .map(|binding| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding < 5 }, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                })
                .collect();
            let layout = dev.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries: &layout_entries });
            let pl = dev.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipes = entries
                .iter()
                .map(|e| (*e, dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(e), layout: Some(&pl), module: &module, entry_point: Some(e), compilation_options: Default::default(), cache: pools::pipeline_cache() })))
                .collect();
            let dummy = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("unused binding"), size: 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
            Kernels { layout, pipes, dummy, pool: pools::BufferPool::new() }
        })
    }

    /// Starts a job whose work buffers come from this set's pool ([`KernelJob`]).
    pub fn job<'a>(&'a self, dev: &'a GpuDevice) -> KernelJob<'a> {
        KernelJob { job: self.pool.job(&dev.device), queue: &dev.queue }
    }

    /// A work buffer of `values` f32 on the card (contents undefined), not pooled (a result that leaves the job).
    pub fn buffer(&self, dev: &GpuDevice, values: usize) -> wgpu::Buffer {
        dev.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage work"),
            size: (values.max(1) * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Parameters of one pass.
    pub fn params(&self, dev: &GpuDevice, p: &[f32]) -> wgpu::Buffer {
        pools::buffer_init(&dev.device, Some("stage parameters"), bytemuck::cast_slice(p), wgpu::BufferUsages::STORAGE)
    }

    /// Records kernel `entry` over `threads` invocations (1-D) into `enc`. `inputs`: `A`…`D` (missing ones unused),
    /// `out`, `out2`.
    pub fn pass(&self, dev: &GpuDevice, enc: &mut wgpu::CommandEncoder, entry: &str, params: &wgpu::Buffer, inputs: &[&wgpu::Buffer], out: &wgpu::Buffer, out2: Option<&wgpu::Buffer>, threads: u32) {
        let pipe = &self.pipes.iter().find(|(e, _)| *e == entry).expect("kernel entry").1;
        let mut bufs: [&wgpu::Buffer; 7] = [params, &self.dummy, &self.dummy, &self.dummy, &self.dummy, out, out2.unwrap_or(&self.dummy)];
        for (i, b) in inputs.iter().enumerate().take(4) {
            bufs[1 + i] = b;
        }
        // read-write bindings must not alias a dummy also bound elsewhere: the second output gets its own word
        let own_dummy;
        if out2.is_none() {
            own_dummy = self.buffer(dev, 4);
            bufs[6] = &own_dummy;
        }
        let bind = dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &bufs.iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect::<Vec<_>>(),
        });
        let groups = threads.div_ceil(GROUP).max(1);
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(entry), timestamp_writes: None });
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(groups.min(65535), groups.div_ceil(65535), 1);
    }

    pub fn encoder(dev: &GpuDevice) -> wgpu::CommandEncoder {
        dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("stage") })
    }

    /// Submits `enc` (one submit per call keeps every job far below the Windows watchdog) and checks for errors
    /// since `errors_before`; the index is for waiting on exactly this submission ([`pools::gpu_queue::wait_for`]).
    pub fn submit(dev: &GpuDevice, enc: wgpu::CommandEncoder, errors_before: u64, what: &str) -> Result<wgpu::SubmissionIndex, GpuError> {
        let index = pools::gpu_queue::submit(&dev.queue, [enc.finish()], what)?;
        if pools::gpu_errors() != errors_before {
            return Err(GpuError::Failed(format!("{what}: GPU error")));
        }
        Ok(index)
    }
}

/// Reads `values` f32 of `buffer` back (worker threads only: waits).
pub fn read_f32(dev: &GpuDevice, buffer: &wgpu::Buffer, values: usize) -> Result<Vec<f32>, GpuError> {
    let _t = pools::gpu_timing::Span::start("read back");
    pools::read_buffer(dev, buffer, 0, values as u64 * 4, pools::GpuFormat::F32).wait_f32(dev, pools::gpu_stage::PATIENCE)
}

/// Runs `f` on the shared card when GPU computing is allowed and `bytes` fit the budget, with the card's turn
/// ([`pools::card`]); `None` otherwise or on any GPU error (the caller computes on the processor).
pub fn on_card<T>(name: &'static str, bytes: u64, largest: u64, pixels: usize, f: impl FnOnce(&'static GpuDevice) -> Result<T, GpuError>) -> Option<T> {
    if !pools::gpu_allowed() {
        return None;
    }
    let dev = pools::shared_gpu().ok()?;
    if !dev.fits(bytes, largest, pixels) {
        return None;
    }
    let _turn = pools::card::turn(name)?;
    match f(dev) {
        Ok(v) => Some(v),
        Err(GpuError::Unavailable | GpuError::TooLarge) => None,
        Err(e) => {
            eprintln!("{name}: GPU failed, the processor computes: {e:?}");
            None
        }
    }
}

/// [`on_card`] for a job whose host-side work is large (a whole image to upload and to read back): `prepare` (kernels,
/// upload) runs before the card's turn is taken, `run` (encode and submit, start the read back) with the turn, and
/// `finish` (wait for the read back, copy out) after it is given back. So a job of low purpose (an analysis computed
/// ahead in the background) keeps the slider's render waiting only for its submission, never for memory copies or a
/// shader build that can take seconds on a loaded computer (user report 12.12.2026: colour mixer without a new picture
/// for 10 s, a fill light map computed ahead held the card for 45 s mostly while uploading).
pub fn on_card_staged<P, R, T>(
    name: &'static str,
    bytes: u64,
    largest: u64,
    pixels: usize,
    prepare: impl FnOnce(&'static GpuDevice) -> Result<P, GpuError>,
    run: impl FnOnce(&'static GpuDevice, P) -> Result<R, GpuError>,
    finish: impl FnOnce(&'static GpuDevice, R) -> Result<T, GpuError>,
) -> Option<T> {
    if !pools::gpu_allowed() {
        return None;
    }
    let dev = pools::shared_gpu().ok()?;
    if !dev.fits(bytes, largest, pixels) {
        return None;
    }
    let report = |e: GpuError| {
        if !matches!(e, GpuError::Unavailable | GpuError::TooLarge) {
            eprintln!("{name}: GPU failed, the processor computes: {e:?}");
        }
    };
    let prepared = prepare(dev).map_err(report).ok()?;
    let submitted = {
        let _turn = pools::card::turn(name)?;
        run(dev, prepared).map_err(report).ok()?
    };
    finish(dev, submitted).map_err(report).ok()
}

/// Test: `source` (with [`HEADER`]) parses, validates and translates for Metal, D3D12 (HLSL) and Vulkan (SPIR-V).
#[cfg(test)]
pub fn assert_translates(source: &str) {
    let src = format!("{HEADER}\n{source}");
    let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap_or_else(|e| panic!("{e:?}"));
    let mut hlsl = String::new();
    let opts = naga::back::hlsl::Options { shader_model: naga::back::hlsl::ShaderModel::V5_1, ..Default::default() };
    naga::back::hlsl::Writer::new(&mut hlsl, &opts, &Default::default()).write(&module, &info, None).unwrap_or_else(|e| panic!("HLSL: {e:?}"));
    naga::back::spv::write_vec(&module, &info, &Default::default(), None).unwrap_or_else(|e| panic!("SPIR-V: {e:?}"));
    naga::back::msl::write_string(&module, &info, &Default::default(), &Default::default()).unwrap_or_else(|e| panic!("MSL: {e:?}"));
}

#[cfg(test)]
mod staged_tests {
    /// `on_card_staged`: only the submission holds the card's turn; preparing (upload) and finishing (wait for the read
    /// back) run without it, so a job of higher purpose is never kept waiting for host work.
    #[test]
    fn only_the_submission_holds_the_turn() {
        let held = pools::card::held_here;
        let r = super::on_card_staged(
            "staged test",
            1 << 10,
            1 << 10,
            16,
            |_| {
                assert!(!held(), "prepare runs without the turn");
                Ok(1)
            },
            |_, p| {
                assert!(held(), "run holds the turn");
                Ok(p + 1)
            },
            |_, p| {
                assert!(!held(), "finish runs without the turn");
                Ok(p + 1)
            },
        );
        // without a card the stage is skipped (the processor computes); with one all three steps ran in order
        if pools::shared_gpu().is_ok() && pools::gpu_allowed() {
            assert_eq!(r, Some(3));
        }
    }
}
