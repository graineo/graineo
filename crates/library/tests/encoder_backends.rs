//! The image encoders give the same vectors on every compute backend (Accelerate on macOS, the portable
//! `matrixmultiply` path of Windows/Linux, the naive loops) and how long each takes per photo.
//! Runs only when the models are there; otherwise the tests return at once.
//!
//! SIGLIP_MODEL=<folder with model.safetensors, tokenizer.model> (SigLIP 2)
//! CLIP_IMAGE=<folder of the CLIP image encoder (module `image-encoder`)>
//! ENCODER_NAIVE=0 skips the slow naive reference (only portable vs. native)

use library::linalg::{with_backend, Backend};
use std::path::PathBuf;
use std::time::Instant;

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let d: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    d / (a.iter().map(|x| x * x).sum::<f32>().sqrt() * b.iter().map(|x| x * x).sum::<f32>().sqrt())
}

/// Synthetic photo: gradients, edges and noise (structure in every frequency band).
fn photo(seed: u32, w: u32, h: u32) -> image::RgbImage {
    let mut s = seed;
    image::RgbImage::from_fn(w, h, |x, y| {
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let n = (s >> 26) as u32;
        let r = (x * 255 / w + n) as u8;
        let g = (y * 255 / h) as u8 ^ if (x / 37 + y / 23) % 2 == 0 { 0x40 } else { 0 };
        let b = (((x as f32 * 0.05).sin() * (y as f32 * 0.07).cos() + 1.0) * 120.0) as u8;
        image::Rgb([r, g, b.wrapping_add(n as u8)])
    })
}

fn backends() -> Vec<Backend> {
    let mut v = vec![Backend::Native, Backend::Portable];
    if std::env::var("ENCODER_NAIVE").as_deref() != Ok("0") {
        v.push(Backend::Naive);
    }
    v
}

/// Vectors and ms per photo of `embed` on each backend; asserts cosine > 0.9999 against the first.
fn compare(name: &str, n: usize, embed: &dyn Fn(&[image::RgbImage]) -> Vec<Vec<f32>>) {
    // macOS keeps background threads on the efficiency cores; measure the kernels on the performance cores
    // (Windows/Linux only lower the priority, they do not restrict the cores)
    library::platform::background_as_utility(true);
    let imgs: Vec<image::RgbImage> = (0..n as u32).map(|i| photo(i + 1, 512, 341)).collect();
    let mut first: Option<Vec<Vec<f32>>> = None;
    for be in backends() {
        // the naive loops take minutes per photo: one photo is enough as a reference
        let k = if be == Backend::Naive { 1 } else { n };
        if be != Backend::Naive {
            with_backend(be, || embed(&imgs[..1])); // warm-up (thread pool, caches)
        }
        let t = Instant::now();
        let v = with_backend(be, || embed(&imgs[..k]));
        let ms = t.elapsed().as_secs_f64() * 1000.0 / k as f64;
        let worst = first.as_ref().map(|f| f.iter().zip(&v).map(|(a, b)| cosine(a, b)).fold(1.0f32, f32::min));
        eprintln!("{name} {be:?}: {ms:.0} ms per photo ({k} photos, {} threads){}", library::linalg::threads(), worst.map(|w| format!(", lowest cosine to Native {w:.7}")).unwrap_or_default());
        if let Some(w) = worst {
            assert!(w > 0.9999, "{name} {be:?}: cosine {w}");
        } else {
            first = Some(v);
        }
    }
}

#[test]
fn siglip_image_same_on_all_backends() {
    let Some(m) = std::env::var_os("SIGLIP_MODEL").map(PathBuf::from) else { return };
    let tower = library::siglip::ImageTower::load(&m).unwrap();
    // in batches of 4 like the reading-in job
    compare("SigLIP image", 8, &|imgs| imgs.chunks(4).flat_map(|c| tower.embed(&c.iter().collect::<Vec<_>>())).collect());
}

#[test]
fn clip_image_same_on_all_backends() {
    let Some(m) = std::env::var_os("CLIP_IMAGE").map(PathBuf::from) else { return };
    let enc = library::semantic::ImageEncoder::load(&m).unwrap();
    compare("CLIP image", 16, &|imgs| imgs.iter().map(|i| enc.embed(i)).collect());
}
