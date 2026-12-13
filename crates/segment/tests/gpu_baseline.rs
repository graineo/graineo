//! Baseline timings of the models on the CPU (before moving them to the GPU). Runs only with
//! `GRAINEO_MEASURE_IMAGE=<png>` and `GRAINEO_MEASURE_MODULES=<module folder>` (read only); repetitions
//! `GRAINEO_MEASURE_RUNS` (default 3), threads `GRAINEO_MEASURE_THREADS` (default 1). Prints `measure …` lines.
use segment::runtime::{Input, Model, Options, Tensor};
use std::path::PathBuf;
use std::time::Instant;

fn setup() -> Option<(image::RgbImage, PathBuf, usize, usize)> {
    let img = std::env::var_os("GRAINEO_MEASURE_IMAGE")?;
    let dir = PathBuf::from(std::env::var_os("GRAINEO_MEASURE_MODULES")?);
    let img = image::open(img).ok()?.to_rgb8();
    let runs = std::env::var("GRAINEO_MEASURE_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    let threads = std::env::var("GRAINEO_MEASURE_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    // the public paths (`sam::encode`, `depth::estimate_steps`) run with the threads of the runtime
    segment::runtime::set_threads(threads);
    Some((img, dir, runs, threads))
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn scaled(img: &image::RgbImage, long: u32) -> image::RgbImage {
    let s = long as f32 / img.width().max(img.height()) as f32;
    image::imageops::resize(img, (img.width() as f32 * s).round() as u32, (img.height() as f32 * s).round() as u32, image::imageops::FilterType::Triangle)
}

#[test]
fn measure_sam() {
    let Some((img, dir, runs, threads)) = setup() else { return };
    let dir = dir.join("mobilesam");
    for _ in 0..runs {
        let t = Instant::now();
        let small = scaled(&img, segment::sam::SIDE);
        let pre = ms(t);
        let (w, h) = (small.width() as usize, small.height() as usize);
        let t = Instant::now();
        let enc = Model::load(&dir.join(segment::sam::ENCODER), &[Input::Shape(vec![h, w, 3])], Options::default()).unwrap();
        let load = ms(t);
        let data: Vec<f32> = small.as_raw().iter().map(|&v| v as f32).collect();
        let t = Instant::now();
        let out = enc.run_threads(threads, vec![Tensor::new([h, w, 3], data).unwrap()]).unwrap();
        let run = ms(t);
        println!("measure sam-encoder in {w}x{h} threads {threads} pre_ms {pre:.0} load_ms {load:.0} run_ms {run:.0} out {:?}", out[0].shape);
        // whole public path (load encoder + run) for reference, then three decoder clicks
        let t = Instant::now();
        let e = segment::sam::encode(&dir, &img).unwrap();
        let whole = ms(t);
        let mut clicks = Vec::new();
        for p in [[0.68f32, 0.75, 1.0], [0.3, 0.2, 1.0], [0.5, 0.9, 1.0]] {
            let t = Instant::now();
            let m = segment::sam::decode(&dir, &e, &[p]).unwrap();
            clicks.push(format!("{:.0}", ms(t)));
            assert!(!m.is_empty());
        }
        println!("measure sam-public encode_ms {whole:.0} decode_ms(load+run, per click) {}", clicks.join(","));
    }
    // decoder net alone (load once, run per click)
    let t = Instant::now();
    let e = segment::sam::encode(&dir, &img).unwrap();
    let _ = ms(t);
    let (w, h) = (e.width as f32, e.height as f32);
    let n = 2;
    let t = Instant::now();
    let dec = Model::load(
        &dir.join(segment::sam::DECODER),
        &[Input::Shape(vec![1, 256, 64, 64]), Input::Shape(vec![1, n, 2]), Input::Shape(vec![1, n]), Input::Shape(vec![1, 1, 256, 256]), Input::Shape(vec![1]), Input::Const(Tensor::new([2], vec![h, w]).unwrap())],
        Options::default(),
    )
    .unwrap();
    let load = ms(t);
    let emb = Tensor::zeros([1, 256, 64, 64]);
    for _ in 0..runs {
        let t = Instant::now();
        let _ = dec
            .run_threads(threads, vec![emb.clone(), Tensor::new([1, n, 2], vec![500.0, 700.0, 0.0, 0.0]).unwrap(), Tensor::new([1, n], vec![1.0, -1.0]).unwrap(), Tensor::zeros([1, 1, 256, 256]), Tensor::new([1], vec![0.0]).unwrap(), Tensor::new([2], vec![h, w]).unwrap()])
            .unwrap();
        println!("measure sam-decoder threads {threads} load_ms {load:.0} run_ms {:.0}", ms(t));
    }
}

#[test]
fn measure_depth() {
    let Some((img, dir, runs, threads)) = setup() else { return };
    for sub in ["depth", "depth-base"] {
        let d = dir.join(sub);
        if !d.join(segment::depth::MODEL).exists() {
            continue;
        }
        // the app hands over the photo at a long side of 1024 (depth_ui::DEPTH_SIDE)
        let t = Instant::now();
        let mid = scaled(&img, 1024);
        let pre24 = ms(t);
        let (w, h) = segment::depth::input_size(mid.width(), mid.height(), segment::depth::SHORT_SIDE);
        let t = Instant::now();
        let model = Model::load(&d.join(segment::depth::MODEL), &[Input::Shape(vec![1, 3, h as usize, w as usize])], Options { lenient: true }).unwrap();
        let load = ms(t);
        for _ in 0..runs {
            let t = Instant::now();
            let small = image::imageops::resize(&mid, w, h, image::imageops::FilterType::CatmullRom);
            let data: Vec<f32> = (0..3).flat_map(|c| small.pixels().map(move |p| p[c] as f32 / 255.0)).collect();
            let pre = ms(t);
            let t = Instant::now();
            let out = model.run_threads(threads, vec![Tensor::new([1, 3, h as usize, w as usize], data).unwrap()]).unwrap();
            let run = ms(t);
            let t = Instant::now();
            let ranks = segment::depth::nearness_ranks(&out[0].data);
            let up = segment::resize(&out[0].data, w as usize, h as usize, mid.width() as usize, mid.height() as usize);
            let post = ms(t);
            assert_eq!(ranks.len(), out[0].data.len());
            assert!(!up.is_empty());
            println!("measure {sub} in {w}x{h} threads {threads} scale24_ms {pre24:.0} pre_ms {pre:.1} load_ms {load:.0} run_ms {run:.0} post_ms {post:.0}");
        }
        // public path as the app calls it (the model cache keeps the plan from the second call on)
        let mut calls = Vec::new();
        for _ in 0..runs {
            let t = Instant::now();
            let e = segment::depth::estimate_steps(&d, &mid, segment::depth::SHORT_SIDE, &mut |_| true).unwrap();
            assert!(!e.disparity.is_empty());
            calls.push(format!("{:.0}", ms(t)));
        }
        println!("measure {sub}-public threads {threads} estimate_ms(per call) {}", calls.join(","));
    }
}

#[test]
fn measure_sky() {
    let Some((img, dir, runs, _)) = setup() else { return };
    let mid = scaled(&img, 1024);
    let est = segment::depth::estimate_steps(&dir.join("depth"), &mid, segment::depth::SHORT_SIDE, &mut |_| true).unwrap();
    let depth = segment::sky::Depth::from_estimate(&est);
    for _ in 0..runs {
        let mut steps = Vec::new();
        let t0 = Instant::now();
        let mut last = Instant::now();
        let f = segment::sky::find(&dir.join("mobilesam"), &mid, Some(&depth), None, &mut |s| {
            steps.push(format!("{s:?}@{:.0}", ms(last)));
            last = Instant::now();
            true
        });
        println!("measure sky total_ms {:.0} ok {} steps {}", ms(t0), f.is_ok(), steps.join(" "));
    }
}

#[test]
fn measure_lama() {
    let Some((img, dir, runs, threads)) = setup() else { return };
    let d = dir.join("lama");
    segment::runtime::set_threads(threads);
    let n = segment::inpaint::SIDE as usize;
    let t = Instant::now();
    let model = Model::load(&d.join(segment::inpaint::MODEL), &[Input::Shape(vec![1, 3, n, n]), Input::Shape(vec![1, 1, n, n])], Options::default()).unwrap();
    println!("measure lama load_ms {:.0}", ms(t));
    for _ in 0..runs {
        let t = Instant::now();
        let _ = model.run_threads(threads, vec![Tensor::zeros([1, 3, n, n]), Tensor::zeros([1, 1, n, n])]).unwrap();
        println!("measure lama-net threads {threads} run_ms {:.0}", ms(t));
    }
    // public path on a 1200 px region around the lighthouse, round marking
    let region = image::imageops::crop_imm(&img, 2400, 3900, 1200, 1200).to_image();
    let mask: Vec<f32> = (0..1200 * 1200).map(|i| { let (x, y) = ((i % 1200) as f32 - 600.0, (i / 1200) as f32 - 600.0); if x * x + y * y < 250.0 * 250.0 { 1.0 } else { 0.0 } }).collect();
    for _ in 0..runs {
        let t = Instant::now();
        let out = segment::inpaint::fill(&d, &region, &mask).unwrap();
        println!("measure lama-fill region 1200 threads {threads} total_ms {:.0} out {}", ms(t), out.width());
    }
    // tiled: a long stroke over 3000 x 600 at scale 0.5 (tiles of 1024 region px)
    let region = image::imageops::crop_imm(&img, 500, 4500, 3000, 600).to_image();
    let mask: Vec<f32> = (0..3000 * 600).map(|i| if (i / 3000) > 250 && (i / 3000) < 350 { 1.0 } else { 0.0 }).collect();
    let t = Instant::now();
    let mut tiles = 0;
    let out = segment::inpaint::fill_tiled(&d, &region, &mask, 0.5, &mut |s| { if matches!(s, segment::Step::Run) { tiles += 1; } true }).unwrap();
    println!("measure lama-tiled 3000x600 scale 0.5 threads {threads} total_ms {:.0} runs {tiles} out {}x{}", ms(t), out.width(), out.height());
}

#[cfg(target_os = "macos")]
#[test]
fn measure_vision() {
    let Some((img, _, runs, _)) = setup() else { return };
    for long in [1024u32, 2048, 6016] {
        let im = if long >= img.width().max(img.height()) { img.clone() } else { scaled(&img, long) };
        for _ in 0..runs {
            let t = Instant::now();
            let r = segment::analyse(&im, segment::Kind::Subject);
            println!("measure vision-subject long {long} total_ms {:.0} instances {}", ms(t), r.map(|i| i.masks.len()).unwrap_or(0));
        }
    }
}
