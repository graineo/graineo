//! The neural denoising on the graphics card (`rawdev::ai_denoise_gpu`) against the processor (`raw::ai_denoise`, the
//! reference). Runs only with the network at hand:
//!
//! - `GRAINEO_AI_DENOISE_NET`: the network (`model_linear.onnx` of the module `ai-denoise`)
//! - optional `GRAINEO_TEST_AI_PHOTOS=<raw>:<raw>…`: person-free RAWs (Bayer/X-Trans), denoised at full resolution
//!   with both engines; `GRAINEO_TEST_AI_OUT=<dir>`: 100 % crops of both (most structured, flattest, worst block) for
//!   the eye
//!
//! Criterion: the finished images (linear result, exposed to a mean of 18 %, sRGB 16 bit) are visually
//! indistinguishable (`develop::visual_equivalence::LIMITS`), and the linear values differ by at most [`MAX_ABS`]
//! (white = 1). The only difference is rounding: the card sums the 3×3 taps in another order than the processor's
//! matrix library, in f32 over up to 4608 terms, ≈ 10⁻⁶ relative per layer, through 23 layers.
//! Also: discarded GPU work (macOS, as a driver may do) makes the card report an error, never a wrong tile.
//!
//! `cargo test --release -p rawdev --test ai_denoise_gpu_equivalence -- --nocapture --test-threads=1`

use std::path::{Path, PathBuf};
use std::time::Instant;

use develop::visual_equivalence::{compare, crop8, LIMITS};
use develop::Rgb16;
use raw::ai_denoise::{denoise, Net, TileEngine};
use rawdev::ai_denoise_gpu::AiDenoiseGpu;

/// Largest difference of one linear value (white = 1).
const MAX_ABS: f32 = 2e-3;

fn network() -> Option<Net> {
    let Some(p) = std::env::var_os("GRAINEO_AI_DENOISE_NET") else {
        eprintln!("ai denoise network: GRAINEO_AI_DENOISE_NET not set (test skipped)");
        return None;
    };
    Some(Net::load(Path::new(&p)).expect("network"))
}

fn card(net: &Net) -> Option<AiDenoiseGpu> {
    match AiDenoiseGpu::new(net) {
        Ok(g) => Some(g),
        Err(e) => {
            eprintln!("skipped: no graphics card for the ai denoise ({e:?})");
            None
        }
    }
}

struct Card<'a>(&'a AiDenoiseGpu);
impl TileEngine for Card<'_> {
    fn run_tile(&self, x: &[f32], _h: usize, _w: usize) -> Result<Vec<f32>, String> {
        self.0.run(x).map_err(|e| format!("{e:?}"))
    }
}

/// Linear RGB → sRGB 16 bit, exposed so the mean luminance is 18 %.
fn finished(px: &[[f32; 3]], w: usize, h: usize, gain: f32) -> Rgb16 {
    let enc = |v: f32| {
        let v = (v * gain).clamp(0.0, 1.0);
        let s = if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (s * 65535.0).round() as u16
    };
    Rgb16 { width: w, height: h, data: px.iter().flat_map(|p| [enc(p[0]), enc(p[1]), enc(p[2])]).collect() }
}

fn exposure(px: &[[f32; 3]]) -> f32 {
    let mean = px.iter().map(|p| (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]) as f64).sum::<f64>() / px.len() as f64;
    (0.18 / mean.max(1e-6)) as f32
}

/// Compares the two results; returns the worst linear difference.
fn check(name: &str, cpu: &[[f32; 3]], gpu: &[[f32; 3]], w: usize, h: usize, out: Option<&Path>) -> f32 {
    let worst = cpu.iter().zip(gpu).flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs())).fold(0.0f32, f32::max);
    let mean = cpu.iter().zip(gpu).map(|(a, b)| (0..3).map(|c| (a[c] - b[c]).abs() as f64).sum::<f64>()).sum::<f64>() / (3 * cpu.len()) as f64;
    let g = exposure(cpu);
    let (a, b) = (finished(cpu, w, h, g), finished(gpu, w, h, g));
    let r = compare(&a, &b).expect("compare");
    let v = r.violations(&LIMITS);
    eprintln!(
        "ai denoise {name} ({w}×{h}): linear |Δ| max {worst:.2e} mean {mean:.2e}; ΔE00 mean {:.4} p99 {:.3} p99.9 {:.3} max {:.3}, block16 {:.3}, SSIM {:.5}, identical {:.1} % – {}",
        r.de_mean,
        r.de_p99,
        r.de_p999,
        r.de_max,
        r.block16_max,
        r.ssim_mean,
        100.0 * r.identical,
        if v.is_empty() { "indistinguishable".to_string() } else { v.join(", ") }
    );
    if let Some(dir) = out {
        std::fs::create_dir_all(dir).unwrap();
        for (what, at) in [("texture", r.texture_at), ("flat", r.flat_at), ("worst", r.worst_at)] {
            for (engine, img) in [("cpu", &a), ("gpu", &b)] {
                let side = 256.min(w).min(h);
                let (_, _, px) = crop8(img, at, side);
                image::RgbImage::from_raw(side as u32, side as u32, px).unwrap().save(dir.join(format!("{name}-{what}-{engine}.png"))).unwrap();
            }
        }
    }
    assert!(v.is_empty(), "{name}: {v:?}");
    assert!(worst <= MAX_ABS, "{name}: linear difference {worst}");
    worst
}

/// Synthetic noisy scene (gradients, edges, fine stripes, dark corner, photon and read noise), linear, white ≈ 1.
fn synthetic(w: usize, h: usize) -> Vec<[f32; 3]> {
    let mut s = 0x2545_f491u32;
    let mut rnd = move || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        // sum of four uniforms ≈ normal
        let mut t = 0.0;
        for _ in 0..4 {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            t += s as f32 / u32::MAX as f32 - 0.5;
        }
        t * 1.73
    };
    (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            let base = 0.02 + 0.5 * x * y + if (x - 0.5).abs() < 0.1 { 0.3 } else { 0.0 } + if y > 0.7 { 0.05 * ((x * 200.0).sin() + 1.0) } else { 0.0 };
            let c = [base * 1.1, base, base * (0.6 + 0.5 * x)];
            c.map(|v| (v + (0.0004 + 0.01 * v).sqrt() * 0.15 * rnd()).max(0.0))
        })
        .collect()
}

#[test]
fn card_matches_processor() {
    let Some(net) = network() else { return };
    let Some(g) = card(&net) else { return };
    let out = std::env::var_os("GRAINEO_TEST_AI_OUT").map(PathBuf::from);
    let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    // three by three tiles, the last ones cut (mirrored border, seams)
    let (w, h) = (1100, 1000);
    let px = synthetic(w, h);
    // one tile directly: the engines agree up to rounding, and they really are two engines
    {
        let n = raw::ai_denoise::TILE;
        let tile: Vec<f32> = (0..3 * n * n).map(|i| px[i % (n * n) / n * w + i % n][i / (n * n)]).collect();
        let a = net.run(&tile, n, n).unwrap();
        let b = g.run(&tile).unwrap();
        let worst = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max);
        let same = a.iter().zip(&b).filter(|(x, y)| x == y).count();
        eprintln!("ai denoise one tile: |Δ| max {worst:.2e}, identical values {:.1} %, sample {:?} / {:?}", 100.0 * same as f64 / a.len() as f64, &a[1000..1003], &b[1000..1003]);
        assert!(worst <= MAX_ABS);
    }
    let t = Instant::now();
    let cpu = denoise(&net, &px, w, h, &id, &id, &|_, _| {}, &|| true).unwrap().unwrap();
    let tc = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let gpu = denoise(&Card(&g), &px, w, h, &id, &id, &|_, _| {}, &|| true).unwrap().unwrap();
    let tg = t.elapsed().as_secs_f64();
    eprintln!("ai denoise synthetic: processor {tc:.2} s, card {tg:.2} s, {} MB on the card", g.bytes >> 20);
    check("synthetic", &cpu, &gpu, w, h, out.as_deref());

    // real photos at full resolution
    let photos = std::env::var("GRAINEO_TEST_AI_PHOTOS").unwrap_or_default();
    for p in photos.split(':').filter(|p| !p.is_empty()) {
        let path = PathBuf::from(p);
        let doc = rawdev::RawDoc::open(&path, &|| true).unwrap().unwrap();
        let (cpu, w, h, tc) = rawdev::ai_denoise::denoise_with(&doc, &net, false).unwrap();
        let (gpu, _, _, tg) = rawdev::ai_denoise::denoise_with(&doc, &net, true).unwrap();
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        eprintln!("ai denoise {name}: processor {tc:.2} s, card {tg:.2} s ({:.1}×)", tc / tg);
        check(&name, &cpu, &gpu, w, h, out.as_deref());
    }

    // discarded work (a driver that drops command buffers without an error): the card must report it (the test
    // hook sits in the Metal backend)
    #[cfg(target_os = "macos")]
    if pools::shared_gpu().is_ok_and(|d| d.info.backend == wgpu::Backend::Metal) {
        let tile = vec![0.1f32; 3 * raw::ai_denoise::TILE * raw::ai_denoise::TILE];
        pools::set_discard_gpu_work(true);
        let r = g.run(&tile);
        pools::set_discard_gpu_work(false);
        assert!(r.is_err(), "discarded GPU work went unnoticed");
        eprintln!("ai denoise: discarded work reported ({:?})", r.err().unwrap());
    }
}
