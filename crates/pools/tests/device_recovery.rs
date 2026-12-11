//! A lost compute device is a normal event (`pools::gpu_health`, 1.9.1): the next job opens a new device and computes
//! on the card again, bit-identical; a job that was running when it happened runs once more; a wait that runs out is
//! not a loss; an out-of-memory loss lowers the budget; only repeated losses move to the other adapter and then to the
//! processor. Own test binary: the card's state is process-wide, so everything runs in one test in a fixed order.
//! Skipped without a graphics card.

use std::time::Duration;

const SHADER: &str = "
@group(0) @binding(0) var<storage, read_write> data: array<f32>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x < arrayLength(&data)) { data[id.x] = data[id.x] * 1.5 + sqrt(f32(id.x)); }
}";

/// A path of this test, built once per device as every path of the app.
struct Path {
    pipeline: wgpu::ComputePipeline,
    generation: u64,
}

static PATH: pools::GpuPath<Path> = pools::GpuPath::new("recovery test");

/// One job as the app's paths run it: the card's turn, upload, compute, read back; `None` when the card failed (the
/// caller would compute on the processor).
fn job(input: &[f32]) -> Option<(Vec<f32>, u64)> {
    if !pools::gpu_allowed() {
        return None;
    }
    let path = PATH.get(|dev| {
        let module = dev.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let pipeline = dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: None, layout: None, module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
        Ok(Path { pipeline, generation: dev.generation })
    })?;
    let dev = pools::shared_gpu().ok()?;
    assert_eq!(path.generation, dev.generation, "the path's state belongs to the device in use");
    let _turn = pools::card::turn("recovery test")?;
    let errors = pools::gpu_errors();
    let bytes = (input.len() * 4) as u64;
    let buf = pools::buffer_init(&dev.device, None, bytemuck_f32(input), wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let read = dev.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let group = dev.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &path.pipeline.get_bind_group_layout(0), entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }] });
    let mut enc = dev.device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&path.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((input.len() as u32).div_ceil(64), 1, 1);
    }
    enc.copy_buffer_to_buffer(&buf, 0, &read, 0, bytes);
    let index = dev.queue.submit([enc.finish()])?;
    pools::gpu_queue::map_read(&dev.device, read.slice(..), &index, Duration::from_secs(20), "recovery test").ok()?;
    if pools::gpu_errors() != errors {
        return None;
    }
    let out: Vec<f32> = read.slice(..).get_mapped_range().ok()?.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    Some((out, dev.generation))
}

fn bytemuck_f32(v: &[f32]) -> &[u8] {
    // SAFETY: f32 has no padding and every byte pattern of the result is read back as bytes only
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), v.len() * 4) }
}

#[test]
fn a_lost_card_comes_back() {
    // `other`: behave as if the computer had a second adapter (here the same card opens again), so the whole chain
    // reopen → other adapter → processor runs on a machine with one card
    // SAFETY: set before any other thread of this test binary reads the environment
    unsafe { std::env::set_var("GRAINEO_GPU_FAIL", "other") };
    let input: Vec<f32> = (0..1 << 16).map(|i| (i % 977) as f32 * 0.25).collect();
    let Some((reference, g1)) = job(&input) else {
        eprintln!("no graphics card, skipped");
        return;
    };

    // 1. a loss between two jobs: the next one opens device g1 + 1, the path builds again, same result
    pools::gpu_device::simulate_loss("Device is lost (test)");
    assert!(pools::gpu_allowed(), "a single loss never switches the card off");
    let (after, g2) = job(&input).expect("on the card again after a loss");
    assert_eq!(g2, g1 + 1, "a new device");
    assert_eq!(after, reference, "bit-identical on the new device");

    // 2. a loss during a job: the job fails, `retry` runs it once more on the new device
    let mut first = true;
    let again = pools::gpu_health::retry("recovery test", || {
        if std::mem::take(&mut first) {
            pools::gpu_device::simulate_loss("Device is lost (test, during the job)");
            return job(&input).filter(|(_, g)| *g == g2);
        }
        job(&input)
    });
    let (again, g3) = again.expect("the job ran once more after the loss");
    assert_eq!((g3, &again), (g2 + 1, &reference));

    // 3. a wait that runs out is not a loss (the budget is lowered: a card that slow pages its memory); the second
    // within the window is (a new device)
    let budget = pools::gpu_ledger::process_book().budget();
    pools::gpu_health::note_timeout(g3, "test wait", Duration::from_secs(20));
    assert!(pools::gpu_health::alive(g3), "one timeout keeps the device");
    assert!(pools::gpu_ledger::process_book().budget() < budget, "a timeout lowers the budget");
    pools::gpu_health::note_timeout(g3, "test wait", Duration::from_secs(20));
    assert!(!pools::gpu_health::alive(g3), "the second timeout counts as a loss");
    // that was the third loss within the window on this "adapter": the session moved to the other adapter
    let (moved, g4) = job(&input).expect("on the other adapter");
    assert_eq!((g4, &moved), (g3 + 1, &reference));
    assert!(pools::gpu_health::summary().unwrap().starts_with("moved to"), "{:?}", pools::gpu_health::summary());

    // 4. wgpu gave the device up after an out-of-memory error inside its own work: a new device (the budget is lowered,
    // here at its floor already after the timeouts)
    pools::gpu_device::simulate_loss("Out of memory (test)");
    assert!(pools::gpu_ledger::process_book().budget() >= pools::gpu_ledger::FLOOR);
    let (_, g5) = job(&input).expect("on the card after the out-of-memory loss");
    assert_eq!(g5, g4 + 1);

    // 5. two more losses on the other adapter: the processor for the rest of the session, and the user is told once
    pools::gpu_device::simulate_loss("Device is lost (test)");
    assert!(job(&input).is_some(), "the second loss on the other adapter still opens a new device");
    pools::gpu_device::simulate_loss("Device is lost (test)");
    assert!(!pools::gpu_allowed(), "given up after repeated losses on every adapter");
    assert!(pools::gpu::lost());
    assert!(job(&input).is_none());
    assert!(pools::shared_gpu().is_err());
    assert!(pools::take_gpu_lost_notice());
    assert!(!pools::take_gpu_lost_notice(), "told once");
    let events = pools::gpu_health::recent_events();
    assert!(events.iter().any(|l| l.contains("timeout (test wait)")), "{events:#?}");
    assert!(events.iter().any(|l| l.contains("Out of memory (test)") && l.contains("out of memory inside wgpu")), "{events:#?}");
    assert!(events.iter().any(|l| l.contains("the processor until the next start")), "{events:#?}");
}
