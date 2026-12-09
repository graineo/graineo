//! Full resolution of a finished 24-MP JPEG ("full resolution ahead" in the app): the GPU detail stage is submitted
//! in chunks (`rawdev::gpu`, `GRAINEO_GPU_CHUNK_MPX`), with the same result as one submit.
//!
//! The image is synthetic (gradients, a pattern and noise), written to a temporary folder. The timing comparison runs
//! with `--ignored --nocapture` (`GRAINEO_LOG=1` adds the longest submit per job).

use develop::Settings;

fn synthetic_jpeg(w: u32, h: u32) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("graineo-gpu-chunks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("synthetic-{w}x{h}.jpg"));
    if !path.exists() {
        let mut seed = 0x9e37_79b9_u32;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % 25) as f32 - 12.0
        };
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let p = 128.0 + 60.0 * (x as f32 / 90.0).sin() * (y as f32 / 70.0).cos();
            let c = |v: f32| v.clamp(0.0, 255.0) as u8;
            image::Rgb([c(fx * 220.0 + noise()), c(fy * 220.0 + noise()), c(p + noise())])
        });
        img.save(&path).unwrap();
    }
    path
}

#[test]
#[ignore]
fn finished_jpeg_full_resolution_timing() {
    let path = synthetic_jpeg(6000, 4000);
    let runs: usize = std::env::var("GRAINEO_BENCH_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let doc = rawdev::RawDoc::open(&path, &|| true).expect("opens").expect("not cancelled");
    assert!(doc.finished);
    let s = Settings::default();
    let mut times = Vec::new();
    for _ in 0..runs {
        let t = std::time::Instant::now();
        let st = doc.full_stage_fresh(&s).expect("full stage");
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(st.w * st.h, 24_000_000);
    }
    times.sort_by(f64::total_cmp);
    eprintln!("finished 24-MP JPEG, detail stage at full resolution: median {:.0} ms, min {:.0} ms ({runs} runs, GRAINEO_GPU_CHUNK_MPX={:?})", times[runs / 2], times[0], std::env::var("GRAINEO_GPU_CHUNK_MPX").ok());
}

#[test]
fn chunked_submits_give_the_same_pixels() {
    if rawdev::gpu::gpu_for_test().is_none() {
        eprintln!("no GPU, skipped");
        return;
    }
    let path = synthetic_jpeg(1200, 800);
    let doc = rawdev::RawDoc::open(&path, &|| true).expect("opens").expect("not cancelled");
    let s = Settings::default();
    // the limit is read once per process: compare against the processor path instead (same kernels, the GPU's
    // result must stay within float rounding of it, whatever the chunking)
    let gpu = doc.full_stage_fresh(&s).expect("gpu");
    pools::set_gpu_allowed(false);
    let cpu = doc.full_stage_fresh(&s).expect("cpu");
    pools::set_gpu_allowed(true);
    let worst = gpu.px.iter().zip(&cpu.px).flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs())).fold(0f32, f32::max);
    assert!(worst < 2e-3, "largest difference {worst}");
}
