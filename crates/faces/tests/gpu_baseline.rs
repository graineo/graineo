//! Baseline timings on the CPU (before moving networks to the GPU). Runs only with `GRAINEO_MEASURE_IMAGE=<png>`
//! (SFace also with `GRAINEO_MEASURE_MODULES=<module folder>`, read only). Prints `measure …` lines.
use std::time::Instant;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[test]
fn measure_faces() {
    let Some(p) = std::env::var_os("GRAINEO_MEASURE_IMAGE") else { return };
    let img = image::open(p).unwrap().to_rgb8();
    let runs: usize = std::env::var("GRAINEO_MEASURE_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    for long in [1600u32, 6016] {
        let s = long as f32 / img.width().max(img.height()) as f32;
        let im = if s >= 1.0 { img.clone() } else { image::imageops::resize(&img, (img.width() as f32 * s) as u32, (img.height() as f32 * s) as u32, image::imageops::FilterType::Triangle) };
        for _ in 0..runs {
            let t = Instant::now();
            let n = faces::yunet::detect(&im).unwrap().len();
            let y = ms(t);
            #[cfg(target_os = "macos")]
            let v = {
                let t = Instant::now();
                let _ = faces::vision::detect(&im);
                ms(t)
            };
            #[cfg(not(target_os = "macos"))]
            let v = 0.0;
            println!("measure faces-detect long {long} yunet_ms {y:.0} faces {n} vision_ms {v:.0}");
        }
    }
    if let Some(m) = std::env::var_os("GRAINEO_MEASURE_MODULES") {
        let f = std::path::Path::new(&m).join("faces").join(faces::sface::FILE_NAME);
        let t = Instant::now();
        let net = faces::sface::Sface::load(&f).unwrap();
        println!("measure sface load_ms {:.0}", ms(t));
        let face: Vec<u8> = (0..112 * 112 * 3).map(|i| (i * 7 % 251) as u8).collect();
        for _ in 0..runs * 3 {
            let t = Instant::now();
            let v = net.embedding(&face).unwrap();
            println!("measure sface embedding_ms {:.1} len {}", ms(t), v.len());
        }
    }
}
