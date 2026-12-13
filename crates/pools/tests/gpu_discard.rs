//! GPU work the driver discards without a wgpu error (an aborted Metal command buffer) must reach
//! `pools::gpu_errors`, before the job's wait returns, so the job discards its stale result.
//!
//! The test hook `pools::set_discard_gpu_work` drops compute submissions unrun, exactly as an abort does: the fence
//! advances, the mapping succeeds, the buffer keeps its old contents and wgpu reports nothing. Own test binary: the
//! hook is process-wide. macOS only (Metal); skipped without a GPU.

#![cfg(target_os = "macos")]

const SHADER: &str = "
@group(0) @binding(0) var<storage, read_write> out: array<u32>;
@group(0) @binding(1) var<uniform> value: vec4<u32>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x < arrayLength(&out)) { out[id.x] = value.x + id.x; }
}";

const N: u64 = 4096;

/// The discard hook and the error count are process-wide: the tests of this binary must not run at the same time
/// (a job of the other test, submitted while the hook is on, would be dropped and counted).
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    out: wgpu::Buffer,
    value: wgpu::Buffer,
    read: wgpu::Buffer,
    group: wgpu::BindGroup,
}

fn gpu() -> Option<Gpu> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(pools::request_adapter(&instance, wgpu::Backends::all())).ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    device.on_uncaptured_error(std::sync::Arc::new(|e: wgpu::Error| pools::gpu_error("test", &e.to_string())));
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: None, layout: None, module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
    let out = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: N * 4, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
    let value = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let read = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: N * 4, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: out.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: value.as_entire_binding() }],
    });
    Some(Gpu { device, queue, pipeline, out, value, read, group })
}

impl Gpu {
    /// One job as the app's GPU paths run it: upload, compute, copy back, wait, read; `None` when the error count moved.
    fn job(&self, value: u32) -> (Vec<u32>, bool) {
        let before = pools::gpu_errors();
        self.queue.write_buffer(&self.value, 0, bytemuck_u32(&[value, 0, 0, 0]));
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.dispatch_workgroups((N / 64) as u32, 1, 1);
        }
        enc.copy_buffer_to_buffer(&self.out, 0, &self.read, 0, N * 4);
        self.queue.submit([enc.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        self.read.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        assert!(matches!(rx.recv(), Ok(Ok(()))), "mapping");
        let ok = pools::gpu_errors() == before;
        let data = self.read.slice(..).get_mapped_range().expect("mapped").chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        self.read.unmap();
        (data, ok)
    }
}

fn bytemuck_u32(v: &[u32]) -> &[u8] {
    // SAFETY: u32 has no padding; the slice covers exactly the bytes of `v`
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
}

#[test]
fn discarded_gpu_work_is_counted_before_the_wait_returns() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(g) = gpu() else {
        eprintln!("no GPU, skipped");
        return;
    };
    // normal job: right values, no error counted
    let (a, ok) = g.job(1000);
    assert!(ok, "a normal job counted an error");
    assert!(a.iter().enumerate().all(|(i, &v)| v == 1000 + i as u32));

    // the driver drops the work: the buffer keeps the previous job's values (the silent case), and the count moved
    // already when the wait returned
    pools::set_discard_gpu_work(true);
    let errors = pools::gpu_errors();
    let (b, ok) = g.job(5000);
    pools::set_discard_gpu_work(false);
    assert_eq!(b, a, "discarded work should leave the old contents (test hook not active?)");
    assert!(!ok, "discarded GPU work was not counted: the stale result would be taken");
    assert!(pools::gpu_errors() > errors);

    // afterwards the GPU works again, and nothing is counted any more
    let (c, ok) = g.job(7);
    assert!(ok);
    assert!(c.iter().enumerate().all(|(i, &v)| v == 7 + i as u32));
}

/// Cost of the check in the normal case: time of a small job (upload, one dispatch, readback, wait), median of 500
/// after a warm-up. Compare with a build against upstream wgpu-hal (the check adds < 1 ms per job, measured ≈ µs).
#[test]
fn normal_job_cost() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(g) = gpu() else {
        eprintln!("no GPU, skipped");
        return;
    };
    for i in 0..50 {
        g.job(i);
    }
    let mut times: Vec<f64> = (0..500)
        .map(|i| {
            let t = sysdirs::clock::Instant::now();
            let (_, ok) = g.job(i);
            assert!(ok);
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    times.sort_by(f64::total_cmp);
    eprintln!("small GPU job: median {:.0} µs, p10 {:.0} µs, p90 {:.0} µs", times[250], times[50], times[450]);
}
