//! TOPIQ-IAA against a Python reference (pyiqa `topiq_iaa`, checkpoint `cfanet_iaa_ava_swin-393b41b4.pth`) on
//! synthetic and person-free photos. Runs only with the files at hand:
//!
//! - `GRAINEO_TOPIQ_SOURCE`: the checkpoint as downloaded (module revision)
//! - `GRAINEO_TOPIQ_REF`: folder with `<name>.png`, `<name>.pre.f32` (the reference's resized and normalised input,
//!   3×384×384) and `ref.json` (`[{name, score, dist}]`)
//! - optional `GRAINEO_TOPIQ_OUT`: where to write the converted network (to pin size and SHA-256 in `module.rs`)
//!
//! Two comparisons per image: the network alone (same input as the reference) and the whole way from the PNG
//! (graineo's own resize).

use std::path::PathBuf;

use library::aesthetic::topiq::{mean_rating, TopiqIaa};

#[test]
fn topiq_matches_reference() {
    let (Some(src), Some(dir)) = (std::env::var_os("GRAINEO_TOPIQ_SOURCE"), std::env::var_os("GRAINEO_TOPIQ_REF")) else {
        eprintln!("GRAINEO_TOPIQ_SOURCE/GRAINEO_TOPIQ_REF not set: skipped");
        return;
    };
    let dir = PathBuf::from(dir);
    let out = std::env::var_os("GRAINEO_TOPIQ_OUT").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(format!("graineo-topiq-{}.safetensors", std::process::id())));
    let t = std::time::Instant::now();
    library::module::convert_topiq(&PathBuf::from(src), &out).unwrap();
    eprintln!("converted in {} ms: {} bytes at {}", t.elapsed().as_millis(), std::fs::metadata(&out).unwrap().len(), out.display());
    let t = std::time::Instant::now();
    let net = TopiqIaa::load(&out).unwrap();
    eprintln!("loaded in {} ms", t.elapsed().as_millis());
    let refs: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("ref.json")).unwrap()).unwrap();
    let (mut worst_net, mut worst_full, mut worst_dist) = (0.0f64, 0.0f64, 0.0f64);
    eprintln!("{:<14} {:>8} {:>8} {:>8} {:>10}", "image", "ref", "Δ net", "Δ full", "max Δ dist");
    for r in refs.as_array().unwrap() {
        let name = r["name"].as_str().unwrap();
        let score = r["score"].as_f64().unwrap();
        let want: Vec<f64> = r["dist"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        let pre: Vec<f32> = std::fs::read(dir.join(format!("{name}.pre.f32"))).unwrap().chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let dist = net.distribution(&pre);
        let dn = mean_rating(&dist) as f64 - score;
        let dd = dist.iter().zip(&want).map(|(a, b)| (*a as f64 - b).abs()).fold(0.0, f64::max);
        let img = image::open(dir.join(format!("{name}.png"))).unwrap().to_rgb8();
        let df = net.score(&img) as f64 - score;
        eprintln!("{name:<14} {score:>8.4} {dn:>+8.5} {df:>+8.4} {dd:>10.6}");
        worst_net = worst_net.max(dn.abs());
        worst_full = worst_full.max(df.abs());
        worst_dist = worst_dist.max(dd);
    }
    let img = image::open(dir.join("DP3M0454.png")).unwrap().to_rgb8();
    net.score(&img);
    let t = std::time::Instant::now();
    for _ in 0..3 {
        net.score(&img);
    }
    eprintln!("time per photo: {} ms (default linalg)", t.elapsed().as_millis() / 3);
    let t = std::time::Instant::now();
    for _ in 0..2 {
        library::linalg::with_backend(library::linalg::Backend::Portable, || net.score(&img));
    }
    eprintln!("time per photo: {} ms (portable backend, normal pool)", t.elapsed().as_millis() / 2);
    let t = std::time::Instant::now();
    library::linalg::with_backend(library::linalg::Backend::Portable, || library::linalg::with_quiet(|| net.score(&img)));
    eprintln!("time per photo: {} ms (portable backend, quiet pool of 2 threads, as on Windows/Linux in the background)", t.elapsed().as_millis());
    eprintln!("worst: |Δ score| net {worst_net:.6}, full {worst_full:.4}; |Δ distribution| {worst_dist:.6}");
    if std::env::var_os("GRAINEO_TOPIQ_OUT").is_none() {
        let _ = std::fs::remove_file(&out);
    }
    assert!(worst_net < 1e-3 && worst_dist < 1e-3, "network differs from the reference");
    assert!(worst_full < 0.05, "preprocessing differs too much from the reference");
}
