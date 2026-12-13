//! Shadows/Highlights per process version (`rawdev::render::tone_zones`; process 3 through the tone equalizer's mask).
//! GPU against CPU for processes 1–3: `GRAINEO_BENCH_RAW=<file> cargo test -p rawdev --release --test tone_zones -- --ignored --nocapture`
//! Before/after images (process 2 | process 3, PPM): `GRAINEO_TONE_ZONES_OUT=<dir> GRAINEO_BENCH_RAW=<file> … tone_zones_images`

#[path = "gpu.rs"]
#[allow(dead_code)]
mod gpu_common;

fn lab(p: [u16; 3]) -> [f32; 3] {
    let lin = |v: u16| {
        let c = v as f32 / 65535.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(p[0]), lin(p[1]), lin(p[2]));
    let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    [116.0 * f(y) - 16.0, 500.0 * (f(x) - f(y)), 200.0 * (f(y) - f(z))]
}

fn settings(process: u8, shadow: f64, highlight: f64) -> develop::Settings {
    let mut s = develop::Settings { process, ..Default::default() };
    s.shadow = shadow;
    s.highlight = highlight;
    s
}

#[test]
#[ignore]
fn tone_zones_gpu_matches_cpu() {
    let Ok(p) = std::env::var("GRAINEO_BENCH_RAW") else { return };
    if rawdev::gpu::gpu_for_test().is_none() {
        println!("no GPU");
        return;
    }
    let doc = rawdev::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap();
    for process in [develop::process::LEGACY, develop::process::MODERN, develop::process::V18, develop::process::V19] {
        for (sh, hl, eq, brake) in [(1.0, 0.0, false, false), (-1.0, 0.0, false, false), (0.0, -1.0, false, false), (0.0, 1.0, false, false), (1.0, -1.0, false, false), (0.5, -0.5, true, false), (0.6, 0.0, false, true)] {
            let mut s = settings(process, sh, hl);
            if brake {
                // the noise brake counts the brightening by Shadows in process 4 (render.rs prepare, gpu_out.wgsl teq_brake_ev)
                s.noise_brake = develop::NoiseBrake::ColorGrain;
            }
            if eq {
                // the tone equalizer's own sliders on top (process 3: on the GPU as well, gpu_out.wgsl teq_gain)
                s.tone_eq.zones = [1.0, 1.0, 0.8, 0.5, 0.2, 0.0, -0.3, -0.6, -1.0];
                s.tone_eq.amount = 0.4;
                s.tone_eq.mask_exposure = 0.5;
            }
            if eq && process < develop::process::V18 {
                continue;
            }
            let st = doc.preview_stage(&s);
            let cpu = doc.render_stage(&st, &s);
            let Some(gpu) = doc.render_stage_gpu(&st, &s) else { panic!("GPU path refused") };
            let n = cpu.width * cpu.height;
            let (mut de_max, mut de_sum) = (0f32, 0f64);
            for i in 0..n {
                let a = [cpu.data[3 * i], cpu.data[3 * i + 1], cpu.data[3 * i + 2]];
                let b = [gpu.data[3 * i], gpu.data[3 * i + 1], gpu.data[3 * i + 2]];
                let d = gpu_common::de2000(lab(a), lab(b));
                de_max = de_max.max(d);
                de_sum += d as f64;
            }
            println!("process {process} shadows {sh:+} highlights {hl:+} equalizer {eq} brake {brake}: ΔE00 GPU/CPU mean {:.4}, largest {:.3}", de_sum / n as f64, de_max);
            assert!(de_sum / (n as f64) < 0.05);
        }
    }
}

/// The noise brake sees the brightening by Shadows from process 4 on (process 3: Shadows alone leave it idle).
#[test]
#[ignore]
fn noise_brake_counts_shadows() {
    let Ok(p) = std::env::var("GRAINEO_BENCH_RAW") else { return };
    let doc = rawdev::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap();
    for (process, acts) in [(develop::process::V18, false), (develop::process::V19, true)] {
        let off = settings(process, 0.6, 0.0);
        let on = develop::Settings { noise_brake: develop::NoiseBrake::ColorGrain, ..off.clone() };
        // the brake acts at full resolution only (the fitted preview leaves it out, `RawDoc::render_stage`)
        let (a, b) = (doc.render_full(&off).unwrap(), doc.render_full(&on).unwrap());
        let changed = a.data.iter().zip(&b.data).filter(|(x, y)| x != y).count();
        println!("process {process}: noise brake changes {changed} values");
        assert_eq!(changed > 0, acts, "process {process}");
    }
}

/// GPU against CPU at full resolution with the noise brake on (the preview leaves the brake out): process 4 counts
/// the brightening by Shadows on both (render.rs prepare, gpu_out.wgsl teq_brake_ev).
#[test]
#[ignore]
fn noise_brake_gpu_matches_cpu() {
    let Ok(p) = std::env::var("GRAINEO_BENCH_RAW") else { return };
    if rawdev::gpu::gpu_for_test().is_none() {
        println!("no GPU");
        return;
    }
    let doc = rawdev::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap();
    for process in [develop::process::V18, develop::process::V19] {
        let s = develop::Settings { noise_brake: develop::NoiseBrake::ColorGrain, ..settings(process, 0.6, -0.3) };
        let st = doc.full_stage(&s).unwrap();
        let cpu = doc.render_stage(&st, &s);
        let Some(gpu) = doc.render_stage_gpu(&st, &s) else { panic!("GPU path refused") };
        let n = cpu.width * cpu.height;
        let mut de_sum = 0f64;
        let mut de_max = 0f32;
        for i in 0..n {
            let d = gpu_common::de2000(lab([cpu.data[3 * i], cpu.data[3 * i + 1], cpu.data[3 * i + 2]]), lab([gpu.data[3 * i], gpu.data[3 * i + 1], gpu.data[3 * i + 2]]));
            de_sum += d as f64;
            de_max = de_max.max(d);
        }
        println!("process {process} full resolution with noise brake: ΔE00 GPU/CPU mean {:.4}, largest {de_max:.3}", de_sum / n as f64);
        assert!(de_sum / (n as f64) < 0.05);
    }
}

fn write_ppm(path: &std::path::Path, img: &develop::Rgb16) {
    let mut out = format!("P6 {} {} 255\n", img.width, img.height).into_bytes();
    out.extend(img.data.iter().map(|v| (v >> 8) as u8));
    sysdirs::vfs::write(path, out).unwrap();
}

#[test]
#[ignore]
fn tone_zones_images() {
    let (Ok(p), Ok(dir)) = (std::env::var("GRAINEO_BENCH_RAW"), std::env::var("GRAINEO_TONE_ZONES_OUT")) else { return };
    let dir = std::path::PathBuf::from(dir);
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    let stem = std::path::Path::new(&p).file_stem().unwrap().to_string_lossy().to_string();
    let doc = rawdev::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap();
    for (name, sh, hl) in [("neutral", 0.0, 0.0), ("shadows+1", 1.0, 0.0), ("highlights-1", 0.0, -1.0)] {
        for process in [develop::process::MODERN, develop::process::CURRENT] {
            let s = settings(process, sh, hl);
            let st = doc.preview_stage(&s);
            let img = doc.render_stage(&st, &s);
            write_ppm(&dir.join(format!("{stem}_{name}_p{process}.ppm")), &img);
        }
    }
}
