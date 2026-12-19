//! The depth network on the card (`segment::depth_gpu`) against the processor (tract, the reference) on person-free
//! photos: rank correlation (Spearman) of the disparities, the mean difference of the nearness ranks (what masks and
//! the atmosphere read, 0 … 65535 over the picture) and of the raw disparity relative to its range.
//!
//! Needs the module file and photos (PNG copies, upright, person-free):
//! `GRAINEO_TEST_DEPTH=<folder with model.onnx> GRAINEO_TEST_DEPTH_PHOTOS=<folder of PNGs> cargo test --release -p segment
//! --test depth_gpu_equivalence -- --nocapture --test-threads=1`; without them the tests are listed as skipped. On a
//! second backend through `scripts/gpu-equivalence.sh` (Metal and lavapipe).
//!
//! Tolerance (criterion as `develop::visual_equivalence`: not distinguishable by eye, here for a rank map): Spearman at
//! least 0.999, the mean rank difference at most 0.5 % of the scale, the mean raw difference at most 1 % of the range.
//! The card sums in another order and takes the error function from a series (1.5e-7), twelve blocks and a decoder add
//! these up to a few 1e-4 of the range.
use std::path::{Path, PathBuf};
use std::time::Instant;

use segment::depth::{estimate_steps, nearness_ranks, SHORT_SIDE};
use segment::depth_gpu;

fn setup() -> Option<(PathBuf, Vec<PathBuf>)> {
    let Some(dir) = std::env::var_os("GRAINEO_TEST_DEPTH").map(PathBuf::from) else {
        eprintln!("depth gpu equivalence: skipped, GRAINEO_TEST_DEPTH not set");
        return None;
    };
    let Some(photos) = std::env::var_os("GRAINEO_TEST_DEPTH_PHOTOS").map(PathBuf::from) else {
        eprintln!("depth gpu equivalence: skipped, GRAINEO_TEST_DEPTH_PHOTOS not set");
        return None;
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(photos).ok()?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png"))).collect();
    files.sort();
    (!files.is_empty()).then_some((dir, files))
}

/// Spearman rank correlation (ties by their position, which is exact enough for float maps).
fn spearman(a: &[f32], b: &[f32]) -> f64 {
    let rank = |v: &[f32]| -> Vec<f64> {
        let mut i: Vec<u32> = (0..v.len() as u32).collect();
        i.sort_unstable_by(|&x, &y| v[x as usize].total_cmp(&v[y as usize]));
        let mut r = vec![0.0; v.len()];
        for (k, &j) in i.iter().enumerate() {
            r[j as usize] = k as f64;
        }
        r
    };
    let (ra, rb) = (rank(a), rank(b));
    let n = a.len() as f64;
    let (ma, mb) = (ra.iter().sum::<f64>() / n, rb.iter().sum::<f64>() / n);
    let (mut c, mut va, mut vb) = (0.0, 0.0, 0.0);
    for (x, y) in ra.iter().zip(&rb) {
        c += (x - ma) * (y - mb);
        va += (x - ma) * (x - ma);
        vb += (y - mb) * (y - mb);
    }
    c / (va * vb).sqrt()
}

/// The processor reference runs with the performance cores as the app does (`GRAINEO_TEST_DEPTH_THREADS`, default 8).
fn threads() {
    segment::runtime::set_threads(std::env::var("GRAINEO_TEST_DEPTH_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(8));
}

fn with_engine<T>(card: bool, f: impl FnOnce() -> T) -> T {
    std::env::set_var("GRAINEO_DEPTH_GPU", if card { "1" } else { "0" });
    let r = f();
    std::env::remove_var("GRAINEO_DEPTH_GPU");
    r
}

fn estimate(dir: &Path, img: &image::RgbImage) -> (segment::depth::Estimate, f64) {
    let t = Instant::now();
    let e = estimate_steps(dir, img, SHORT_SIDE, &mut |_| true).expect("depth estimate");
    (e, t.elapsed().as_secs_f64())
}

#[test]
fn card_and_processor_agree() {
    let Some((dir, photos)) = setup() else { return };
    threads();
    depth_gpu::reset_for_test();
    let mut worst = (1.0f64, 0.0f64, 0.0f64);
    for p in &photos {
        let img = image::open(p).expect("photo").to_rgb8();
        let (cpu, t_cpu) = with_engine(false, || estimate(&dir, &img));
        // first call: recording + run, second: run only
        let (card, t_first) = with_engine(true, || estimate(&dir, &img));
        let (card2, t_card) = with_engine(true, || estimate(&dir, &img));
        assert!(depth_gpu::contains(&dir.join(segment::depth::MODEL), card.height as usize / 14, card.width as usize / 14), "{}: the card did not compute it", p.display());
        assert_eq!(card.disparity, card2.disparity, "{}: two runs of the card differ", p.display());
        assert_eq!((cpu.width, cpu.height), (card.width, card.height));
        let rho = spearman(&cpu.disparity, &card.disparity);
        let (lo, hi) = cpu.disparity.iter().fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(v), h.max(v)));
        let range = (hi - lo).max(1e-6) as f64;
        let n = cpu.disparity.len() as f64;
        let raw = cpu.disparity.iter().zip(&card.disparity).map(|(a, b)| (a - b).abs() as f64).sum::<f64>() / n / range;
        let (rc, rg) = (nearness_ranks(&cpu.disparity), nearness_ranks(&card.disparity));
        let rank = rc.iter().zip(&rg).map(|(a, b)| (*a as f64 - *b as f64).abs()).sum::<f64>() / n / 65535.0;
        let maxraw = cpu.disparity.iter().zip(&card.disparity).map(|(a, b)| (a - b).abs() as f64).fold(0.0, f64::max) / range;
        println!("depth equivalence {}: {}×{} spearman {rho:.6} mean rank diff {:.4} % mean raw diff {:.4} % (max {:.2} %) | processor {t_cpu:.2} s, card first {t_first:.2} s, card {t_card:.2} s", p.file_stem().unwrap().to_string_lossy(), card.width, card.height, rank * 100.0, raw * 100.0, maxraw * 100.0);
        worst = (worst.0.min(rho), worst.1.max(rank), worst.2.max(raw));
        assert!(rho >= 0.999, "{}: spearman {rho}", p.display());
        assert!(rank <= 0.005, "{}: mean rank difference {rank}", p.display());
        assert!(raw <= 0.01, "{}: mean raw difference {raw}", p.display());
    }
    println!("depth equivalence worst: spearman {:.6}, mean rank diff {:.4} %, mean raw diff {:.4} %", worst.0, worst.1 * 100.0, worst.2 * 100.0);
}

/// Work discarded by the driver (the Metal failure `GRAINEO_GPU_FAIL=discard` simulates): the run answers `None`, the
/// processor computes, and the card is not tried again.
#[test]
fn a_failing_card_falls_back_to_the_processor() {
    // the discard hook only exists on Metal (macOS); on other backends it has no effect
    if !cfg!(target_os = "macos") || std::env::var("WGPU_BACKEND").is_ok_and(|b| b == "vulkan") {
        eprintln!("depth gpu failure test: skipped on this backend (no discard hook)");
        return;
    }
    let Some((dir, photos)) = setup() else { return };
    threads();
    depth_gpu::reset_for_test();
    let img = image::open(&photos[0]).expect("photo").to_rgb8();
    let (reference, _) = with_engine(false, || estimate(&dir, &img));
    pools::set_discard_gpu_work(true);
    let (got, _) = with_engine(true, || estimate(&dir, &img));
    pools::set_discard_gpu_work(false);
    assert!(!depth_gpu::wanted(), "after a failure the card is not tried again");
    assert_eq!(got.disparity, reference.disparity, "the processor's result");
    depth_gpu::reset_for_test();
}

/// Measurement (`GRAINEO_TEST_DEPTH_PROFILE=1`): card time per kind of pass for the first photo.
#[test]
fn profile_of_the_passes() {
    if std::env::var_os("GRAINEO_TEST_DEPTH_PROFILE").is_none() {
        return;
    }
    let Some((dir, photos)) = setup() else { return };
    let img = image::open(&photos[0]).expect("photo").to_rgb8();
    let (w, h) = segment::depth::input_size(img.width(), img.height(), SHORT_SIDE);
    let m = depth_gpu::DepthGpu::new(&dir.join(segment::depth::MODEL), h as usize / 14, w as usize / 14).expect("recording");
    m.run(&vec![0.1f32; 3 * (w * h) as usize]).expect("run");
    let mut by: std::collections::BTreeMap<String, f64> = Default::default();
    let mut total = 0.0;
    for (k, t) in m.profile().expect("profile") {
        *by.entry(k.split(" ").next().unwrap().to_string()).or_default() += t;
        total += t;
    }
    for (k, t) in by {
        println!("profile {k}: {:.0} ms", t * 1000.0);
    }
    println!("profile total {:.0} ms", total * 1000.0);
}
