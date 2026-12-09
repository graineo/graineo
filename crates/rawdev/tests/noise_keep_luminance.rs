//! Colour noise reduction that keeps the luminance (process 3, `raw::noise::apply` with weights): GPU against CPU on a
//! synthetic image, times, and the process versions on a real RAW.
//!
//! - `gpu_matches_cpu`: always (skipped without a GPU).
//! - times: `cargo test -p rawdev --release --test noise_keep_luminance -- --ignored --nocapture times`
//! - real RAW: `GRAINEO_TEST_RAF=<copy of a RAW> cargo test … -- --ignored --nocapture processes` prints a hash of the
//!   detail stage per process version and path (compare process 1/2 with a build before the change).

use raw::noise::{self, NoiseModel, NoiseReduction};
use std::time::{Duration, Instant};

const HIGH_ISO: NoiseModel = NoiseModel { a: [0.005, 0.0025, 0.004], b: [2e-5, 1e-5, 1.6e-5] };

/// Grey with small saturated details, edges and noise (deterministic).
fn image(w: usize, h: usize) -> Vec<[f32; 3]> {
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    let mut rnd = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 40) as f32 / (1u64 << 24) as f32
    };
    let colours = [[0.03f32, 0.06, 0.65], [0.06, 0.45, 0.04], [0.6, 0.05, 0.04], [0.45, 0.28, 0.2], [0.0005, 0.001, 0.02]];
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let base = if (x / 37 + y / 23) % 5 == 0 { colours[(x / 37 + y / 23) / 5 % colours.len()] } else { [0.18; 3] };
            let dot = (x % 11 == 3 && y % 9 == 4).then(|| colours[(x / 11 + y / 9) % colours.len()]);
            let p = dot.unwrap_or(base);
            std::array::from_fn(|c| {
                let sigma = (HIGH_ISO.a[c] * p[c] + HIGH_ISO.b[c]).max(0.0).sqrt();
                // sum of uniforms ≈ Gaussian
                let g = (0..4).map(|_| rnd()).sum::<f32>() - 2.0;
                p[c] + sigma * g * 1.73
            })
        })
        .collect()
}

#[test]
fn gpu_matches_cpu() {
    if rawdev::gpu::gpu_for_test().is_none() {
        eprintln!("no GPU");
        return;
    }
    let (w, h) = (512, 384);
    let src = image(w, h);
    let profile = noise::image_profile_exact(HIGH_ISO, 1.0);
    let weights = Some(noise::luminance_weights([0.30, 0.62, 0.08]));
    for (luminance, color) in [(0.0f32, 25.0f32), (0.0, 100.0), (30.0, 25.0), (30.0, 0.0)] {
        let r = NoiseReduction { luminance, color, ..Default::default() };
        for keep in [None, weights] {
            let mut cpu = src.clone();
            noise::apply(&mut cpu, w, h, &profile, &r, keep);
            let job = rawdev::gpu::Job { noise: noise::parameter(&profile, &r, w, h, keep), sharpen: None, lens: None };
            let gpu = rawdev::gpu::detail(&src, w, h, &job).expect("GPU result");
            let (max, mean) = rawdev::gpu::compare(&gpu, &cpu);
            eprintln!("luminance {luminance} colour {color} keep {}: CPU vs GPU largest {max:.2e}, mean {mean:.2e}", keep.is_some());
            assert!(max <= 5e-4, "luminance {luminance}, colour {color}, keep {}: {max:.2e}", keep.is_some());
        }
    }
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

#[test]
#[ignore]
fn times() {
    let profile = noise::image_profile_exact(HIGH_ISO, 1.0);
    let r = NoiseReduction::default(); // luminance 0, colour 25
    let weights = Some(noise::luminance_weights([0.30, 0.62, 0.08]));
    for (name, w, h) in [("24 MP", 6000usize, 4000usize), ("2.8 MP", 2048, 1366)] {
        let src = image(w, h);
        for keep in [None, weights] {
            let label = if keep.is_some() { "with" } else { "before" };
            let cpu = median(
                (0..5)
                    .map(|_| {
                        let mut px = src.clone();
                        let t = Instant::now();
                        noise::apply(&mut px, w, h, &profile, &r, keep);
                        t.elapsed()
                    })
                    .collect(),
            );
            let gpu = rawdev::gpu::gpu_for_test().map(|_| {
                let job = rawdev::gpu::Job { noise: noise::parameter(&profile, &r, w, h, keep), sharpen: None, lens: None };
                let _ = rawdev::gpu::detail(&src, w, h, &job); // shaders compiled
                median(
                    (0..5)
                        .map(|_| {
                            let t = Instant::now();
                            let _ = rawdev::gpu::detail(&src, w, h, &job).expect("GPU");
                            t.elapsed()
                        })
                        .collect(),
                )
            });
            println!("TIME\t{name}\t{label}\tCPU {:.1} ms\tGPU (with up/download) {}", cpu.as_secs_f64() * 1e3, gpu.map_or("-".into(), |d| format!("{:.1} ms", d.as_secs_f64() * 1e3)));
        }
    }
}

fn hash(px: &[[f32; 3]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in px.iter().flatten() {
        for b in v.to_bits().to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

#[test]
#[ignore]
fn processes() {
    let Ok(p) = std::env::var("GRAINEO_TEST_RAF") else { return };
    let p = std::path::PathBuf::from(p);
    for (luma, color) in [(0.0f32, 25.0f32), (20.0, 100.0)] {
        for process in [develop::process::LEGACY, develop::process::MODERN, develop::process::CURRENT] {
            let mut s = develop::Settings { process, ..develop::Settings::default() };
            s.raw.nr_luma = luma;
            s.raw.nr_color = color;
            let doc = rawdev::RawDoc::open(&p, &|| true).unwrap().unwrap();
            let preview = doc.preview_stage(&s);
            pools::set_gpu_allowed(true);
            let gpu = doc.full_stage_fresh(&s).unwrap();
            pools::set_gpu_allowed(false);
            let cpu = doc.full_stage_fresh(&s).unwrap();
            pools::set_gpu_allowed(true);
            let (max, mean) = rawdev::gpu::compare(&gpu.px, &cpu.px);
            println!(
                "PROCESS\tluminance {luma} colour {color}\tP{process}\tpreview {:016x}\tGPU {:016x}\tCPU {:016x}\tCPU vs GPU largest {max:.2e} mean {mean:.2e}",
                hash(&preview.px),
                hash(&gpu.px),
                hash(&cpu.px)
            );
        }
    }
}
