//! TOPIQ-IAA on the graphics card against the processor (the reference). Runs only with the network at hand:
//!
//! - `GRAINEO_TOPIQ_NET`: the converted network (`topiq-iaa.safetensors`, made from `GRAINEO_TOPIQ_SOURCE` when
//!   missing)
//! - optional `GRAINEO_TOPIQ_PHOTOS`: folder with person-free photos (read recursively); without it 60 synthetic images
//!
//! Criterion (docs/analyse-topiq-tempo-2026-12-11.md): per photo |Δ score| ≤ 0.01 (scores 1–10; the library's ranks
//! are percentiles, a step of the rank is ≈ 0.02 in the middle of a typical library), mean |Δ| ≤ 0.002, every
//! |Δ distribution| ≤ 0.002, and the order of the photos the same (Spearman ≥ 0.9995). Also: the card fails in the
//! middle of a run (work discarded, macOS) → the scorer computes the rest on the processor, no value is lost.
//!
//! `cargo test --release -p library --test topiq_gpu_equivalence -- --nocapture --test-threads=1`

use std::path::{Path, PathBuf};
use std::time::Instant;

use library::aesthetic::topiq::{mean_rating, TopiqIaa};
use library::aesthetic::topiq_engine::TopiqScorer;
use library::aesthetic::topiq_gpu::TopiqGpu;

/// Largest |Δ score| of one photo.
const MAX_SCORE: f64 = 0.01;
/// Largest mean |Δ score| over all photos.
const MEAN_SCORE: f64 = 0.002;
/// Largest |Δ| of one probability of the distribution.
const MAX_DIST: f64 = 0.002;
/// Smallest rank correlation over all photos.
const MIN_SPEARMAN: f64 = 0.9995;

fn network() -> Option<PathBuf> {
    let net = PathBuf::from(std::env::var_os("GRAINEO_TOPIQ_NET")?);
    if !net.is_file() {
        let src = std::env::var_os("GRAINEO_TOPIQ_SOURCE")?;
        library::module::convert_topiq(Path::new(&src), &net).ok()?;
    }
    Some(net)
}

/// Prepared inputs: the photos of `GRAINEO_TOPIQ_PHOTOS` (512 px previews, as the scorer gets them), else synthetic
/// images (gradients, stripes, noise).
fn inputs() -> Vec<(String, Vec<f32>)> {
    if let Some(dir) = std::env::var_os("GRAINEO_TOPIQ_PHOTOS") {
        let mut files = Vec::new();
        let mut stack = vec![PathBuf::from(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if library::format_from_extension(&p.to_string_lossy()).is_some_and(|f| f != "VIDEO") {
                    files.push(p);
                }
            }
        }
        files.sort();
        return files
            .iter()
            .filter_map(|p| {
                let f = library::format_from_extension(&p.to_string_lossy())?;
                let (img, _) = library::preview::load_upright(p, f, 512, None).ok()?;
                Some((p.file_name()?.to_string_lossy().into_owned(), TopiqIaa::prepare(&img)))
            })
            .collect();
    }
    (0..60u32)
        .map(|i| {
            let mut s = i.wrapping_mul(2_654_435_761).wrapping_add(1);
            let img = image::RgbImage::from_fn(512, 384, |x, y| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let n = (s >> 24) as f32 / 255.0;
                let f = (i % 7 + 1) as f32;
                let v = |c: f32| ((0.5 + 0.5 * ((x as f32 * f * 0.01 + c) + (y as f32 * (i % 5) as f32 * 0.013)).sin()) * 0.8 + n * 0.2 * (i % 3) as f32) * 255.0;
                image::Rgb([v(0.0) as u8, v(2.0 + i as f32 * 0.1) as u8, v(4.0) as u8])
            });
            (format!("synthetic-{i:02}"), TopiqIaa::prepare(&img))
        })
        .collect()
}

/// Spearman rank correlation (ties get their mean rank).
fn spearman(a: &[f64], b: &[f64]) -> f64 {
    fn ranks(v: &[f64]) -> Vec<f64> {
        let mut idx: Vec<usize> = (0..v.len()).collect();
        idx.sort_by(|&i, &j| v[i].partial_cmp(&v[j]).unwrap());
        let mut r = vec![0.0; v.len()];
        let mut i = 0;
        while i < idx.len() {
            let mut j = i;
            while j + 1 < idx.len() && v[idx[j + 1]] == v[idx[i]] {
                j += 1;
            }
            for k in i..=j {
                r[idx[k]] = (i + j) as f64 / 2.0;
            }
            i = j + 1;
        }
        r
    }
    let (ra, rb) = (ranks(a), ranks(b));
    let n = a.len() as f64;
    let (ma, mb) = (ra.iter().sum::<f64>() / n, rb.iter().sum::<f64>() / n);
    let cov: f64 = ra.iter().zip(&rb).map(|(x, y)| (x - ma) * (y - mb)).sum();
    let va: f64 = ra.iter().map(|x| (x - ma).powi(2)).sum();
    let vb: f64 = rb.iter().map(|y| (y - mb).powi(2)).sum();
    cov / (va * vb).sqrt()
}

#[test]
fn card_matches_processor() {
    let Some(file) = network() else {
        eprintln!("GRAINEO_TOPIQ_NET not set: TOPIQ network missing, skipped");
        return;
    };
    let net = TopiqIaa::load(&file).unwrap();
    let Ok(dev) = pools::shared_gpu() else {
        eprintln!("no graphics card: skipped");
        return;
    };
    eprintln!("adapter: {} ({:?})", dev.info.name, dev.info.backend);
    let t = Instant::now();
    let gpu = TopiqGpu::new(&net).unwrap_or_else(|e| panic!("TOPIQ on the card could not be built: {e:?}"));
    eprintln!("built in {:.0} ms, {} MB on the card", t.elapsed().as_secs_f64() * 1e3, gpu.bytes >> 20);
    let inputs = inputs();
    {
        // the backbone features first (where a difference starts)
        let x = &inputs[0].1;
        gpu.distribution(x).unwrap();
        let fg = gpu.features_for_test().unwrap();
        let fc = net.backbone(x);
        for (s, (a, b)) in fc.iter().zip(&fg).enumerate() {
            let m = a.iter().zip(b).map(|(p, q)| (p - q).abs()).fold(0.0f32, f32::max);
            let scale = a.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
            eprintln!("feature {s}: max |Δ| {m:.6} (largest value {scale:.3})");
        }
    }
    assert!(inputs.len() >= 50, "need at least 50 images, have {}", inputs.len());
    gpu.distribution(&inputs[0].1).unwrap();
    let (mut cpu_s, mut gpu_s) = (Vec::new(), Vec::new());
    let (mut t_cpu, mut t_gpu, mut worst_dist, mut worst) = (0.0, 0.0, 0.0f64, (0.0f64, String::new()));
    for (name, x) in &inputs {
        let t = Instant::now();
        let dc = net.distribution(x);
        t_cpu += t.elapsed().as_secs_f64();
        let t = Instant::now();
        let dg = gpu.distribution(x).unwrap();
        t_gpu += t.elapsed().as_secs_f64();
        let (sc, sg) = (mean_rating(&dc) as f64, mean_rating(&dg) as f64);
        let dd = dc.iter().zip(&dg).map(|(a, b)| (*a as f64 - *b as f64).abs()).fold(0.0, f64::max);
        worst_dist = worst_dist.max(dd);
        if (sg - sc).abs() > worst.0 {
            worst = ((sg - sc).abs(), name.clone());
        }
        eprintln!("{name:<40} processor {sc:.5}  card {sg:.5}  Δ {:+.6}  max Δ dist {dd:.6}", sg - sc);
        cpu_s.push(sc);
        gpu_s.push(sg);
    }
    let n = inputs.len() as f64;
    let mean = cpu_s.iter().zip(&gpu_s).map(|(a, b)| (a - b).abs()).sum::<f64>() / n;
    let rho = spearman(&cpu_s, &gpu_s);
    let spread = {
        let m = cpu_s.iter().sum::<f64>() / n;
        (cpu_s.iter().map(|v| (v - m).powi(2)).sum::<f64>() / n).sqrt()
    };
    eprintln!("images {}: |Δ score| max {:.6} ({}), mean {mean:.6}; |Δ distribution| max {worst_dist:.6}; Spearman {rho:.6}; spread of the scores (σ) {spread:.3}", inputs.len(), worst.0, worst.1);
    eprintln!("time per photo: processor {:.0} ms, card {:.0} ms", t_cpu / n * 1e3, t_gpu / n * 1e3);
    assert!(worst.0 <= MAX_SCORE, "card differs too much: {} at {}", worst.0, worst.1);
    assert!(mean <= MEAN_SCORE, "card differs too much on average: {mean}");
    assert!(worst_dist <= MAX_DIST, "distribution differs too much: {worst_dist}");
    assert!(rho >= MIN_SPEARMAN, "order of the photos differs: Spearman {rho}");
    drop(gpu);
    // in the same test: discarding GPU work is a switch of the whole process (Metal only: the patched wgpu-hal)
    #[cfg(target_os = "macos")]
    if dev.info.backend == wgpu::Backend::Metal {
        failing_card_loses_no_value(&file, &inputs[..4]);
    }
}

/// The card fails in the middle of a run (macOS: work discarded unrun, as a driver does under pressure): every photo
/// still gets its value, from the processor, equal to the processor's own.
#[cfg(target_os = "macos")]
fn failing_card_loses_no_value(file: &Path, inputs: &[(String, Vec<f32>)]) {
    let reference = TopiqIaa::load(file).unwrap();
    let scorer = TopiqScorer::new(TopiqIaa::load(file).unwrap(), Some(file.to_path_buf()), true);
    assert!(scorer.on_card(), "the card engine should be in use");
    let first = scorer.distribution(&inputs[0].1);
    let want = reference.distribution(&inputs[0].1);
    assert!((mean_rating(&first) - mean_rating(&want)).abs() <= MAX_SCORE as f32);
    pools::set_discard_gpu_work(true);
    for (name, x) in &inputs[1..] {
        let got = mean_rating(&scorer.distribution(x));
        let want = mean_rating(&reference.distribution(x));
        eprintln!("{name}: after the failure {got:.6}, processor {want:.6}");
        assert_eq!(got.to_bits(), want.to_bits(), "after the card failed the processor must compute ({name})");
    }
    pools::set_discard_gpu_work(false);
    assert!(!scorer.on_card(), "a failed card stays off for the scorer");
}
