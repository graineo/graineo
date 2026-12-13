//! Measurement only (`cargo test --release -p develop --test gpu_speed -- --ignored --nocapture`): time of repeated
//! look-stage jobs on the GPU (clarity/texture), the first one with fresh buffers, the others as during a slider
//! drag or a series of exports. Skipped without a GPU.

use develop::look_gpu::Pixels;
use sysdirs::clock::Instant;

fn picture(w: usize, h: usize) -> Vec<f32> {
    (0..w * h * 3).map(|i| ((i * 7919) % 1000) as f32 / 1000.0 * 0.8 + 0.1).collect()
}

#[test]
#[ignore]
fn look_stage_repeated() {
    for (w, h) in [(2048, 1365), (6000, 4000)] {
        let src = picture(w, h);
        let mut times = Vec::new();
        for k in 0..8 {
            let mut img = src.clone();
            let t = Instant::now();
            if !develop::look_gpu::local_contrast(Pixels::F32(&mut img), w, h, 0.5 + k as f32 * 0.01, 0.3, w as f32, 1.0, false, [0, 0]) {
                eprintln!("no GPU");
                return;
            }
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let rest: Vec<f64> = times[1..].to_vec();
        let mut sorted = rest.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        eprintln!("look {w}×{h}: first {:.1} ms, then median {:.1} ms (min {:.1}, max {:.1})", times[0], sorted[sorted.len() / 2], sorted[0], sorted[sorted.len() - 1]);
    }
}

#[test]
#[ignore]
fn export_scaling_repeated() {
    std::env::set_var("GRAINEO_RESIZE_GPU", "1");
    let (w, h) = (6000, 4000);
    let img = develop::Rgb16 { width: w, height: h, data: (0..w * h * 3).map(|i| ((i * 7919) % 65536) as u16).collect() };
    let mut times = Vec::new();
    for _ in 0..6 {
        let t = Instant::now();
        let out = develop::resize::resize(&img, 3000, 2000, develop::resize::ResizeFilter::Balanced);
        assert_eq!(out.width, 3000);
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    eprintln!("export scaling 6000×4000 → 3000×2000: {}", times.iter().map(|t| format!("{t:.1}")).collect::<Vec<_>>().join(" / "));
}

/// How long a tiny submit of another device (standing in for the window's drawing) waits while a 24-MP look job runs:
/// with slices (`pools::gpu_budget`) it gets the card between two slices. Compare with `GRAINEO_GPU_SLICE_MS=0`.
#[test]
#[ignore]
fn drawing_waits_beside_a_look_job() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })) else { return };
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())) else { return };
    let buf = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 1 << 20, usage: wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let (w, h) = (6000, 4000);
    let src = picture(w, h);
    // warm up (device, pipelines, pool, learnt slice size)
    for _ in 0..3 {
        let mut img = src.clone();
        develop::look_gpu::local_contrast(Pixels::F32(&mut img), w, h, 0.5, 0.3, w as f32, 1.0, false, [0, 0]);
    }
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s2 = stop.clone();
    let job = sysdirs::thread::spawn(move || {
        let t = Instant::now();
        while !s2.load(std::sync::atomic::Ordering::Relaxed) {
            let mut img = src.clone();
            develop::look_gpu::local_contrast(Pixels::F32(&mut img), w, h, 0.5, 0.3, w as f32, 1.0, false, [0, 0]);
        }
        t.elapsed()
    });
    let mut waits = Vec::new();
    let t0 = Instant::now();
    while t0.elapsed().as_secs_f64() < 3.0 {
        let t = Instant::now();
        let mut enc = device.create_command_encoder(&Default::default());
        enc.clear_buffer(&buf, 0, None);
        let i = queue.submit([enc.finish()]);
        let _ = device.poll(wgpu::PollType::Wait { submission_index: i, timeout: None });
        waits.push(t.elapsed().as_secs_f64() * 1000.0);
        sysdirs::thread::sleep(std::time::Duration::from_millis(16));
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = job.join();
    waits.sort_by(|a, b| a.total_cmp(b));
    let p = |q: f64| waits[((waits.len() - 1) as f64 * q) as usize];
    eprintln!("tiny submit beside a 24-MP look job: median {:.1} ms, p95 {:.1} ms, max {:.1} ms ({} submits)", p(0.5), p(0.95), p(1.0), waits.len());
}
