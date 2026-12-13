//! Halos of Shadows/Highlights at edges (process 3: through the tone equalizer's mask).
//! Images (PPM, preview stage, CPU and GPU): `GRAINEO_TONE_HALO_OUT=<dir> GRAINEO_BENCH_RAW=<file>
//! cargo test -p rawdev --release --test tone_halo -- --ignored --nocapture`

fn write_ppm(path: &std::path::Path, img: &develop::Rgb16) {
    let mut out = format!("P6 {} {} 255\n", img.width, img.height).into_bytes();
    out.extend(img.data.iter().map(|v| (v >> 8) as u8));
    sysdirs::vfs::write(path, out).unwrap();
}

/// Slider states: name, exposure, shadows, highlights (−1 … 1).
const STATES: [(&str, f64, f64, f64); 6] = [
    ("neutral", 0.74, 0.0, 0.0),
    ("neutral0", 0.0, 0.0, 0.0),
    ("forum", 0.74, -0.04, -0.62),
    ("hl-100", 0.0, 0.0, -1.0),
    ("sh+100", 0.0, 1.0, 0.0),
    ("both", 0.0, 1.0, -1.0),
];

#[test]
#[ignore]
fn tone_halo_images() {
    let (Ok(p), Ok(dir)) = (std::env::var("GRAINEO_BENCH_RAW"), std::env::var("GRAINEO_TONE_HALO_OUT")) else { return };
    let dir = std::path::PathBuf::from(dir);
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    let stem = std::path::Path::new(&p).file_stem().unwrap().to_string_lossy().to_string();
    let doc = rawdev::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap();
    // processes 1 and 2 must stay bit-identical; `GRAINEO_TONE_HALO_PROCESSES=1,2,3` renders them too
    let processes: Vec<u8> = std::env::var("GRAINEO_TONE_HALO_PROCESSES").map_or(vec![develop::process::CURRENT], |v| v.split(',').filter_map(|p| p.parse().ok()).collect());
    for (name, ev, sh, hl) in STATES.iter().flat_map(|st| processes.iter().map(move |p| (st, *p))).map(|(&(n, e, s, h), p)| ((n, p), e, s, h)) {
        let (name, process) = name;
        let name = if process == develop::process::CURRENT { name.to_string() } else { format!("{name}_p{process}") };
        let mut s = develop::Settings { process, ..Default::default() };
        s.exposure = ev;
        s.shadow = sh;
        s.highlight = hl;
        let st = doc.preview_stage(&s);
        let t = sysdirs::clock::Instant::now();
        let img = doc.render_stage(&st, &s);
        println!("{name}: CPU {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
        write_ppm(&dir.join(format!("{stem}_{name}_cpu.ppm")), &img);
        if rawdev::gpu::gpu_for_test().is_some() {
            if let Some(g) = doc.render_stage_gpu(&st, &s) {
                write_ppm(&dir.join(format!("{stem}_{name}_gpu.ppm")), &g);
            }
        }
    }
}

/// The tone equalizer at a strength comparable to Shadows/Highlights (bright zones −1.5 EV, dark zones +1.5 EV), for
/// the same crops: `GRAINEO_TONE_HALO_OUT=<dir> GRAINEO_BENCH_RAW=<file> … tone_eq_images`
#[test]
#[ignore]
fn tone_eq_images() {
    let (Ok(p), Ok(dir)) = (std::env::var("GRAINEO_BENCH_RAW"), std::env::var("GRAINEO_TONE_HALO_OUT")) else { return };
    let dir = std::path::PathBuf::from(dir);
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    let stem = std::path::Path::new(&p).file_stem().unwrap().to_string_lossy().to_string();
    let doc = rawdev::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap();
    let states: [(&str, f64, [f32; 9]); 3] = [
        ("teq-forum", 0.74, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -0.3, -0.6, -1.0]),
        ("teq-hl", 0.0, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -0.5, -1.0, -1.5]),
        ("teq-both", 0.0, [1.5, 1.5, 1.5, 1.3, 0.9, 0.4, -0.5, -1.0, -1.5]),
    ];
    for (name, ev, zones) in states {
        let mut s = develop::Settings { process: develop::process::CURRENT, ..Default::default() };
        s.exposure = ev;
        s.tone_eq.zones = zones;
        let st = doc.preview_stage(&s);
        let img = doc.render_stage(&st, &s);
        write_ppm(&dir.join(format!("{stem}_{name}_cpu.ppm")), &img);
        // process 3: the GPU output stage applies the equalizer too
        if let Some(g) = doc.render_stage_gpu(&st, &s) {
            write_ppm(&dir.join(format!("{stem}_{name}_gpu.ppm")), &g);
        }
    }
}

/// Cost of a slider move on the preview, process 2 (luminance map) against process 3 (tone equalizer), CPU and GPU: `GRAINEO_BENCH_RAW=<file> cargo test -p rawdev --release --test tone_halo tone_map_speed -- --ignored --nocapture`
#[test]
#[ignore]
fn tone_map_speed() {
    let Ok(p) = std::env::var("GRAINEO_BENCH_RAW") else { return };
    let doc = rawdev::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap();
    let median = |mut v: Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    };
    let s0 = develop::Settings::default();
    let st = doc.preview_stage(&s0);
    for process in [develop::process::MODERN, develop::process::CURRENT] {
        let mut s = develop::Settings { process, exposure: 0.74, shadow: -0.04, highlight: -0.62, ..Default::default() };
        let _ = doc.render_stage(&st, &s);
        let times: Vec<f64> = (0..9)
            .map(|i| {
                s.highlight = -0.5 - 0.01 * i as f64;
                let t = sysdirs::clock::Instant::now();
                std::hint::black_box(doc.render_stage(&st, &s));
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        println!("CPU render process {process}: median {:.1} ms", median(times));
    }
    if rawdev::gpu::gpu_for_test().is_none() {
        return;
    }
    // alternating, so warm-up and clock changes hit both alike
    let mut times = [Vec::new(), Vec::new()];
    for i in 0..40 {
        for (j, process) in [develop::process::MODERN, develop::process::CURRENT].into_iter().enumerate() {
            let mut s = develop::Settings { process, ..Default::default() };
            s.exposure = 0.74;
            s.shadow = -0.04;
            s.highlight = -0.5 - 0.01 * (i % 20) as f64;
            let t = sysdirs::clock::Instant::now();
            if doc.render_stage_gpu(&st, &s).is_none() {
                return;
            }
            if i >= 4 {
                times[j].push(t.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
    for (j, process) in [develop::process::MODERN, develop::process::CURRENT].into_iter().enumerate() {
        let mut s = develop::Settings { process, ..Default::default() };
        s.exposure = 0.74;
        s.shadow = -0.04;
        s.highlight = -0.62;
        let times = std::mem::take(&mut times[j]);
        println!("GPU render process {process}: median {:.1} ms", median(times));
        if std::env::var_os("GRAINEO_TONE_MAP_STAGES").is_some() {
            rawdev::gpu::set_stage_timing(true);
            rawdev::timings::collect(true);
            for _ in 0..10 {
                std::hint::black_box(doc.render_stage_gpu(&st, &s));
            }
            let mut sums: Vec<(String, f64, usize)> = Vec::new();
            for (n, ms) in rawdev::timings::take_all() {
                match sums.iter_mut().find(|e| e.0 == n) {
                    Some(e) => { e.1 += ms; e.2 += 1; }
                    None => sums.push((n, ms, 1)),
                }
            }
            for (n, ms, c) in sums {
                println!("  {n}: {:.2} ms", ms / c as f64);
            }
            rawdev::gpu::set_stage_timing(false);
            rawdev::timings::collect(false);
        }
    }
}

