//! Export scaling ([`crate::resize`]) on the GPU (measurement path, see `resize::lanczos3`): the 16-bit image goes up once, the vertical and the horizontal
//! Lanczos3 pass run on the graphics card, the small image comes back. Pipelines on the shared compute device (`pools::gpu_device`), only
//! when the setting "Grafikkarte verwenden" allows it (`pools::gpu_allowed`). `None` everywhere: the processor computes.



use crate::Rgb16;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    vertical: wgpu::ComputePipeline,
    horizontal: wgpu::ComputePipeline,
    max_buffer: u64,
    /// buffers of the last export, reused by the next one of the same size
    pool: pools::BufferPool,
}

static GPU: pools::GpuPath<Gpu> = pools::GpuPath::new("export scaling");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "export scaling", formats: &[pools::WarmFormat::Any], run: || { let _ = gpu(); } };

/// Workgroup size of both kernels (1D, see `resize.wgsl`)
const WG: u32 = 256;

impl Gpu {
    /// Shaders and pipelines on the shared compute device (`pools::gpu_device`); `Err` when the driver cannot build
    /// them (the processor computes; tests fail).
    fn new(dev: &'static pools::GpuDevice) -> Result<Gpu, pools::NoDevice> {
        let (device, queue) = (dev.device.clone(), dev.queue.clone());

        let entries: Vec<_> = (0..6u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding < 4 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("resize"), entries: &entries });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        // compile inside an error scope: if the driver cannot build the shader, the processor computes
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        // SAFETY (loops of `resize.wgsl`): `i < n` and `j < 2` with step 1 – end whatever the tables hold.
        let module = unsafe { pools::trusted_shader(&device, "resize", include_str!("resize.wgsl")) };
        let pipe = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(entry), layout: Some(&pl), module: &module, entry_point: Some(entry), compilation_options: Default::default(), cache: pools::pipeline_cache() })
        };
        let (vertical, horizontal) = (pipe("vertical"), pipe("horizontal"));
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(pools::NoDevice::Failed(format!("shader not usable: {e}")));
        }
        let max_buffer = dev.max_buffer;
        Ok(Gpu { device, queue, layout, vertical, horizontal, max_buffer, pool: pools::BufferPool::new() })
    }
}

fn gpu() -> Option<&'static Gpu> {
    if !pools::gpu_allowed() || std::env::var_os("GRAINEO_RESIZE_CPU").is_some() {
        return None;
    }
    GPU.get(Gpu::new)
}

/// Number of workgroups for `n` threads as a 2D grid (x at most 65 535 groups).
fn groups(n: usize) -> (u32, u32) {
    let g = n.div_ceil(WG as usize).max(1);
    let x = g.min(65_535);
    (x as u32, g.div_ceil(x) as u32)
}

/// `img` → `nw`×`nh` with `filter` on the GPU (the kernel only enters through the weight tables). `None`: no GPU, not allowed, image too small or too large for the buffers.
pub fn resize(img: &Rgb16, nw: usize, nh: usize, filter: crate::resize::ResizeFilter) -> Option<Rgb16> {
    let (w, h) = (img.width, img.height);
    if w == 0 || h == 0 || nw == 0 || nh == 0 || img.data.len() != w * h * 3 {
        return None;
    }
    let g = gpu()?;
    let src_bytes = (w * h * 3).div_ceil(2) * 4;
    let tmp_bytes = w * nh * 3 * 4;
    let dst_words = (nw * nh * 3).div_ceil(2);
    if [src_bytes, tmp_bytes, dst_words * 4].iter().any(|&b| b as u64 > g.max_buffer) {
        return None;
    }
    // one job at a time on the card, by precedence (`pools::card`): the buffers are large
    let _turn = pools::card::turn("export scaling")?;
    let errors_before = pools::gpu_errors();
    let vt = crate::resize::taps(h, nh, filter);
    let ht = crate::resize::taps(w, nw, filter);
    // tables: per output position [first source index (as bits), n weights]
    let table = |t: &crate::resize::Taps| -> Vec<f32> {
        let mut v = Vec::with_capacity(t.left.len() * (t.n + 1));
        for (k, &l) in t.left.iter().enumerate() {
            v.push(f32::from_bits(l));
            v.extend_from_slice(&t.w[k * t.n..(k + 1) * t.n]);
        }
        v
    };
    let storage = wgpu::BufferUsages::STORAGE;
    let mut job = g.pool.job(&g.device);
    let (vx, vy) = groups(w * nh);
    let (hx, hy) = groups(dst_words);
    let cfg: [u32; 8] = [w as u32, h as u32, nw as u32, nh as u32, vt.n as u32, ht.n as u32, vx * WG, hx * WG];
    let cfg_buf = job.filled(&g.queue, "resize settings", bytemuck::cast_slice(&cfg), storage);
    // source: 16-bit values, two per word (`filled` pads the last word with 0)
    let src = job.filled(&g.queue, "resize source", bytemuck::cast_slice(&img.data), storage);
    let vbuf = job.filled(&g.queue, "resize rows", bytemuck::cast_slice(&table(&vt)), storage);
    let hbuf = job.filled(&g.queue, "resize columns", bytemuck::cast_slice(&table(&ht)), storage);
    let tmp = job.buffer("resize tmp", tmp_bytes as u64, storage);
    let dst = job.buffer("resize out", (dst_words * 4) as u64, storage | wgpu::BufferUsages::COPY_SRC);
    let readback = job.buffer("resize readback", (dst_words * 4) as u64, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &g.layout,
        entries: &[&cfg_buf, &src, &vbuf, &hbuf, &tmp, &dst].iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect::<Vec<_>>(),
    });
    let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut enc = g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("resize") });
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("resize"), timestamp_writes: None });
        pass.set_bind_group(0, &bind, &[]);
        pass.set_pipeline(&g.vertical);
        pass.dispatch_workgroups(vx, vy, 1);
        pass.set_pipeline(&g.horizontal);
        pass.dispatch_workgroups(hx, hy, 1);
    }
    enc.copy_buffer_to_buffer(&dst, 0, &readback, 0, (dst_words * 4) as u64);
    let index = g.queue.submit([enc.finish()])?;
    let sl = readback.slice(..(dst_words * 4) as u64);
    let mapped = pools::gpu_queue::map_read(&g.device, sl, &index, pools::gpu_stage::PATIENCE, "export scaling");
    if let Some(e) = pollster::block_on(scope.pop()) {
        eprintln!("export scaling on the GPU failed, the processor computes: {e}");
        return None;
    }
    mapped.ok()?;
    if pools::gpu_errors() != errors_before {
        return None;
    }
    let data = sl.get_mapped_range().ok()?;
    let out: Vec<u16> = bytemuck::cast_slice::<u8, u16>(&data).get(..nw * nh * 3)?.to_vec();
    drop(data);
    readback.unmap();
    job.finish(true);
    Some(Rgb16 { width: nw, height: nh, data: out })
}
