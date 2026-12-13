//! OneFormer on the graphics card against the processor (the reference): class and mask logits, the semantic class per
//! cell and the score sums of the class groups.
//!
//! `GRAINEO_TEST_ONEFORMER=<oneformer-ade20k-swin-tiny.safetensors> [GRAINEO_TEST_SCENE_PHOTOS=<folder of JPEG/PNG
//! copies>] cargo test --release -p library --test oneformer_gpu_equivalence -- --nocapture`; skipped without the file
//! or without a card. On a second backend through `scripts/gpu-equivalence.sh` (Metal and lavapipe).
//!
//! Tolerances: the card sums in another order and rounds `exp` and the error function differently (relative 1e-5 per
//! step); through 12 Swin blocks, 6 encoder and 11 decoder layers the logits move by about 1e-3. A mask logit next to 0
//! may then block a key in the masked attention on one side only; the class per cell must agree on at least 99.5 % of
//! the cells and the group shares within 0.02.

use library::oneformer::{self, OneFormer, CLASSES};
use library::oneformer_gpu::OneFormerGpu;

fn photos() -> Vec<image::RgbImage> {
    let mut out = Vec::new();
    if let Some(dir) = std::env::var_os("GRAINEO_TEST_SCENE_PHOTOS") {
        let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
        names.sort();
        for p in names.iter().take(3) {
            if let Ok(i) = image::open(p) {
                out.push(i.to_rgb8());
            }
        }
    }
    if out.is_empty() {
        // a synthetic scene: sky, a green hill, water
        out.push(image::RgbImage::from_fn(768, 512, |x, y| {
            let hill = 200.0 + 60.0 * ((x as f32) / 90.0).sin();
            if (y as f32) < hill {
                image::Rgb([120, 160, 220])
            } else if y < 380 {
                image::Rgb([50, 110 + (x % 7) as u8 * 6, 40])
            } else {
                image::Rgb([40, 70, 90 + (y % 5) as u8 * 8])
            }
        }));
    }
    out
}

#[test]
fn card_matches_processor() {
    let Some(file) = std::env::var_os("GRAINEO_TEST_ONEFORMER") else {
        eprintln!("oneformer equivalence: skipped, no network file (GRAINEO_TEST_ONEFORMER)");
        return;
    };
    let mut file = std::path::PathBuf::from(file);
    if file.extension().is_some_and(|e| e == "bin") {
        // the checkpoint as downloaded: convert like the installation does
        let out = std::env::temp_dir().join(format!("oneformer-eq-{}.safetensors", std::process::id()));
        library::pth::to_safetensors(&file, &out, &oneformer::is_needed).unwrap();
        file = out;
    }
    let net = OneFormer::load(&file).unwrap();
    // groups: vegetation, water, buildings (as in library::scene_classes) and all classes
    let sets: [&[usize]; 3] = [&[4, 9, 17, 29, 66, 72], &[21, 26, 60, 104, 109, 113, 128], &[0, 1, 25, 48]];
    let rows = sets.len() + 1;
    let mut groups = vec![0f32; rows * CLASSES];
    for (r, s) in sets.iter().enumerate() {
        for &c in *s {
            groups[r * CLASSES + c] = 1.0;
        }
    }
    groups[sets.len() * CLASSES..].iter_mut().for_each(|v| *v = 1.0);
    for img in photos() {
        let (w, h) = library::scene_classes::input_size(img.width(), img.height(), 512);
        let img = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
        let (w, h) = (w as usize, h as usize);
        let t = std::time::Instant::now();
        let Some(gpu) = OneFormerGpu::for_test(&net, w, h, &groups) else { return };
        eprintln!("{w}×{h}: recorded in {:?} ({} MB on the card)", t.elapsed(), gpu.bytes >> 20);
        let t = std::time::Instant::now();
        let sums = gpu.run(&img).expect("card run");
        let first = t.elapsed();
        let t = std::time::Instant::now();
        let sums2 = gpu.run(&img).expect("card run");
        eprintln!("card: first run {first:?}, second {:?}", t.elapsed());
        assert_eq!(sums, sums2, "the same input gives the same result");
        let (gc, gm) = gpu.logits_for_test().unwrap();
        let t = std::time::Instant::now();
        let feats = net.backbone(&OneFormer::prepare(&img), h, w);
        let (mask, levels) = net.pixel_decoder(&feats, h, w);
        let (cc, cm) = net.decode_logits(&mask, &levels, h / 4, w / 4);
        eprintln!("processor: {:?}", t.elapsed());
        let diff = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
        let st = gpu.stages_for_test().unwrap();
        for (s, f) in feats.iter().enumerate() {
            eprintln!("swin stage {}: max diff {:.2e}", s + 1, diff(&st[s], f));
        }
        eprintln!("mask features: max diff {:.2e}", diff(&st[4], &mask));
        let lv: Vec<f32> = levels.iter().flat_map(|l| l.0.iter().copied()).collect();
        eprintln!("levels: max diff {:.2e}", diff(&st[5], &lv));
        eprintln!("class logits max diff {:.2e}, mask logits max diff {:.2e}", diff(&gc, &cc), diff(&gm, &cm));
        let cells = (w / 4) * (h / 4);
        let (a, b) = (oneformer::semantic(&gc, &gm, cells), oneformer::semantic(&cc, &cm, cells));
        let arg = |s: &[f32], p: usize| (0..CLASSES).max_by(|&x, &y| s[x * cells + p].total_cmp(&s[y * cells + p])).unwrap();
        let differ = (0..cells).filter(|&p| arg(&a, p) != arg(&b, p)).count();
        eprintln!("class per cell differs on {differ} of {cells} cells");
        assert!(differ * 200 <= cells, "{differ} of {cells}");
        // group shares from the card's sums against the processor's scores
        let mut worst = 0f32;
        for p in 0..cells {
            let total: f32 = (0..CLASSES).map(|c| b[c * cells + p]).sum();
            for (r, s) in sets.iter().enumerate() {
                let cpu = s.iter().map(|&c| b[c * cells + p]).sum::<f32>() / total.max(1e-6);
                let card = sums[p * rows + r] / sums[p * rows + rows - 1].max(1e-6);
                worst = worst.max((cpu - card).abs());
            }
        }
        eprintln!("group shares max diff {worst:.2e}");
        assert!(worst < 0.02, "{worst}");
    }
}
