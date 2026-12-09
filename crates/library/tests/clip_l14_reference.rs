//! CLIP ViT-L/14 + improved-aesthetic against a Python reference (open_clip `ViT-L-14` / `openai` and the
//! improved-aesthetic MLP), on synthetic and person-free photos. Runs only with the model files at hand:
//!
//! - `GRAINEO_L14_SOURCE`: the full `model.safetensors` of `openai/clip-vit-large-patch14` (module revision)
//! - `GRAINEO_L14_MLP`: `sac+logos+ava1-l14-linearMSE.pth`
//! - `GRAINEO_L14_REF`: folder with `<name>.png`, `<name>.pre.f32` (the reference's preprocessed input) and
//!   `ref.json` (`[{name, vec, score}]`)
//! - optional `GRAINEO_L14_IMAGE_OUT`: where to write the derived image part (to pin size and SHA-256 in `module.rs`)
//!
//! Two comparisons per image: the network alone (same preprocessed input as the reference) and the whole way from
//! the PNG (graineo's own resize, Catmull-Rom instead of PIL's bicubic).

use std::path::PathBuf;

use library::aesthetic::improved::ImprovedAesthetic;
use library::semantic::{ImageEncoder, VIT_L14};

fn cosine(a: &[f32], b: &[f32]) -> f64 {
    let dot: f64 = a.iter().zip(b).map(|(x, y)| *x as f64 * *y as f64).sum();
    let na: f64 = a.iter().map(|x| (*x as f64).powi(2)).sum::<f64>().sqrt();
    let nb: f64 = b.iter().map(|x| (*x as f64).powi(2)).sum::<f64>().sqrt();
    dot / (na * nb)
}

#[test]
fn l14_and_improved_match_reference() {
    let (Some(src), Some(mlp), Some(dir)) = (std::env::var_os("GRAINEO_L14_SOURCE"), std::env::var_os("GRAINEO_L14_MLP"), std::env::var_os("GRAINEO_L14_REF")) else {
        eprintln!("GRAINEO_L14_SOURCE/GRAINEO_L14_MLP/GRAINEO_L14_REF not set: skipped");
        return;
    };
    let dir = PathBuf::from(dir);
    let image = std::env::var_os("GRAINEO_L14_IMAGE_OUT").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(format!("graineo-l14-{}.safetensors", std::process::id())));
    library::semantic::safetensors_subset(&PathBuf::from(src), &image, &library::semantic::is_image_tensor).unwrap();
    eprintln!("image part: {} bytes at {}", std::fs::metadata(&image).unwrap().len(), image.display());
    let enc = ImageEncoder::load_file(&image, VIT_L14).unwrap();
    let head = ImprovedAesthetic::load(&PathBuf::from(mlp)).unwrap();
    let refs: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("ref.json")).unwrap()).unwrap();
    let (mut worst_net, mut worst_full, mut worst_score_net, mut worst_score_full) = (1.0f64, 1.0f64, 0.0f64, 0.0f64);
    eprintln!("{:<14} {:>10} {:>10} {:>8} {:>8} {:>8}", "image", "cos net", "cos full", "ref", "Δ net", "Δ full");
    for r in refs.as_array().unwrap() {
        let name = r["name"].as_str().unwrap();
        let want: Vec<f32> = r["vec"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
        let score = r["score"].as_f64().unwrap();
        let pre: Vec<f32> = std::fs::read(dir.join(format!("{name}.pre.f32"))).unwrap().chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let net = enc.embed_prepared(&pre);
        let img = image::open(dir.join(format!("{name}.png"))).unwrap().to_rgb8();
        let full = enc.embed(&img);
        let (cn, cf) = (cosine(&net, &want), cosine(&full, &want));
        let (sn, sf) = (head.score(&net) as f64 - score, head.score(&full) as f64 - score);
        eprintln!("{name:<14} {cn:>10.6} {cf:>10.6} {score:>8.4} {sn:>+8.4} {sf:>+8.4}");
        worst_net = worst_net.min(cn);
        worst_full = worst_full.min(cf);
        worst_score_net = worst_score_net.max(sn.abs());
        worst_score_full = worst_score_full.max(sf.abs());
    }
    let img = image::open(dir.join("DP3M0454.png")).unwrap().to_rgb8();
    let t = std::time::Instant::now();
    for _ in 0..5 {
        enc.embed(&img);
    }
    eprintln!("time per photo: {} ms (default linalg)", t.elapsed().as_millis() / 5);
    let t = std::time::Instant::now();
    for _ in 0..3 {
        library::linalg::with_backend(library::linalg::Backend::Portable, || library::linalg::with_quiet(|| enc.embed(&img)));
    }
    eprintln!("time per photo: {} ms (portable backend, quiet pool of 2 threads, as on Windows/Linux in the background)", t.elapsed().as_millis() / 3);
    eprintln!("worst: cos net {worst_net:.8}, cos full {worst_full:.6}, |Δ score| net {worst_score_net:.6}, full {worst_score_full:.4}");
    if std::env::var_os("GRAINEO_L14_IMAGE_OUT").is_none() {
        let _ = std::fs::remove_file(&image);
    }
    assert!(worst_net > 0.9999, "network differs from the reference");
    assert!(worst_score_net < 0.01, "improved-aesthetic differs from the reference");
    assert!(worst_full > 0.99 && worst_score_full < 0.1, "preprocessing differs too much from the reference");
}
