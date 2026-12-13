//! Speed of TOPIQ-IAA on the processor (measurement for docs/analyse-topiq-tempo-2026-12-11.md). Runs only with the
//! files at hand, in the release profile:
//!
//! - `GRAINEO_TOPIQ_NET`: the converted network (`topiq-iaa.safetensors`), or `GRAINEO_TOPIQ_SOURCE`: the checkpoint
//!   (converted into the temp folder first)
//! - `GRAINEO_TOPIQ_PHOTOS`: folder with photos (read recursively; person-free photos only)
//! - optional `GRAINEO_TOPIQ_SHEET`: PNG file for a contact sheet of the previews (to check the set by eye)
//! - optional `GRAINEO_TOPIQ_PARTS`: comma list of `decode`, `split`, `threads`, `photos`, `native`, `card` (default:
//!   all)
//! - optional `GRAINEO_TOPIQ_N`: photos per configuration of `photos`/`native` (default 8)
//!
//! `cargo test --release -p library --test topiq_speed -- --nocapture`

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use library::aesthetic::topiq::TopiqIaa;
use library::linalg::{self, Backend};

fn photos(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if library::format_from_extension(&p.to_string_lossy()).is_some_and(|f| f != "VIDEO") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Resident memory of this process now (MB), from `ps`.
fn rss_mb() -> f64 {
    let o = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output();
    o.ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<f64>().ok()).unwrap_or(0.0) / 1024.0
}

/// Highest resident memory while `f` runs (sampled every 50 ms), in MB.
fn peak_while<R>(f: impl FnOnce() -> R) -> (R, f64) {
    let stop = AtomicBool::new(false);
    let peak = AtomicU64::new(0);
    let r = std::thread::scope(|s| {
        s.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                peak.fetch_max(rss_mb() as u64, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let r = f();
        stop.store(true, Ordering::Relaxed);
        r
    });
    (r, peak.load(Ordering::Relaxed) as f64)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() {
        0.0
    } else {
        v[v.len() / 2]
    }
}

/// Throughput of `p` photos at once with `t` linalg threads each (portable backend, or Accelerate with `native`):
/// photos per second over `inputs` (each worker takes the next one), and the peak memory.
fn throughput(net: &TopiqIaa, inputs: &[Vec<f32>], p: usize, t: usize, backend: Backend) -> (f64, f64, Vec<f32>) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(vec![f32::NAN; inputs.len()]);
    let start = Instant::now();
    let ((), peak) = peak_while(|| {
        std::thread::scope(|s| {
            for _ in 0..p {
                s.spawn(|| {
                    pools::platform::set_priority(pools::platform::Priority::Utility);
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= inputs.len() {
                            break;
                        }
                        let d = linalg::with_backend(backend, || linalg::with_threads(t, || net.distribution(&inputs[i])));
                        results.lock().unwrap()[i] = library::aesthetic::topiq::mean_rating(&d);
                    }
                });
            }
        })
    });
    let secs = start.elapsed().as_secs_f64();
    (inputs.len() as f64 / secs, peak, results.into_inner().unwrap())
}

#[test]
fn topiq_speed() {
    // the network: GRAINEO_TOPIQ_NET (made from GRAINEO_TOPIQ_SOURCE when missing), or converted into the temp folder
    let src = std::env::var_os("GRAINEO_TOPIQ_SOURCE").map(PathBuf::from);
    let net_file = std::env::var_os("GRAINEO_TOPIQ_NET").map(PathBuf::from).or_else(|| src.as_ref().map(|_| std::env::temp_dir().join(format!("graineo-topiq-speed-{}.safetensors", std::process::id()))));
    let Some(net_file) = net_file else {
        eprintln!("GRAINEO_TOPIQ_NET/GRAINEO_TOPIQ_SOURCE not set: skipped");
        return;
    };
    if !net_file.is_file() {
        library::module::convert_topiq(src.as_deref().expect("GRAINEO_TOPIQ_SOURCE"), &net_file).unwrap();
    }
    let Some(dir) = std::env::var_os("GRAINEO_TOPIQ_PHOTOS") else {
        eprintln!("GRAINEO_TOPIQ_PHOTOS not set: skipped");
        return;
    };
    let parts = std::env::var("GRAINEO_TOPIQ_PARTS").unwrap_or_else(|_| "decode,split,threads,photos,native,card".into());
    let want = |p: &str| parts.split(',').any(|x| x.trim() == p);
    let n_each: usize = std::env::var("GRAINEO_TOPIQ_N").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
    eprintln!("cores: {:?}, linalg::threads() = {}", std::thread::available_parallelism(), linalg::threads());

    let rss0 = rss_mb();
    let t = Instant::now();
    let net = TopiqIaa::load(&net_file).unwrap();
    eprintln!("network loaded in {:.0} ms, resident {:.0} → {:.0} MB", ms(t.elapsed()), rss0, rss_mb());

    // ───────────── previews: from the file (512 px, as without a cache) and from a cached JPEG of the same size
    let files = photos(Path::new(&dir));
    let mut previews: Vec<(String, image::RgbImage)> = Vec::new();
    let (mut t_file, mut t_cache, mut t_prep) = (Vec::new(), Vec::new(), Vec::new());
    for p in &files {
        let fmt = library::format_from_extension(&p.to_string_lossy()).unwrap_or("JPG");
        let t = Instant::now();
        let Ok((img, _)) = library::preview::load_upright(p, fmt, 512, None) else {
            eprintln!("unreadable: {}", p.display());
            continue;
        };
        t_file.push((fmt.to_string(), ms(t.elapsed())));
        let mut jpg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 85).encode_image(&img).unwrap();
        let t = Instant::now();
        let _ = image::load_from_memory_with_format(&jpg, image::ImageFormat::Jpeg).unwrap().to_rgb8();
        t_cache.push(ms(t.elapsed()));
        let t = Instant::now();
        let _ = TopiqIaa::prepare(&img);
        t_prep.push(ms(t.elapsed()));
        previews.push((p.file_name().unwrap().to_string_lossy().into_owned(), img));
    }
    eprintln!("photos: {} of {} readable", previews.len(), files.len());
    if want("decode") {
        let mut fmts: Vec<String> = t_file.iter().map(|x| x.0.clone()).collect();
        fmts.sort();
        fmts.dedup();
        for f in fmts {
            let v: Vec<f64> = t_file.iter().filter(|x| x.0 == f).map(|x| x.1).collect();
            eprintln!("preview from file {f:<5} n={:<3} median {:>7.1} ms  max {:>7.1} ms", v.len(), median(v.clone()), v.iter().cloned().fold(0.0, f64::max));
        }
        eprintln!("preview from cache (JPEG 512)  median {:.1} ms", median(t_cache.clone()));
        eprintln!("prepare (resize 384², normalise) median {:.1} ms", median(t_prep.clone()));
    }
    if let Some(sheet) = std::env::var_os("GRAINEO_TOPIQ_SHEET") {
        let cols = 10u32;
        let cell = 160u32;
        let rows = (previews.len() as u32).div_ceil(cols);
        let mut out = image::RgbImage::new(cols * cell, rows * cell);
        for (i, (_, img)) in previews.iter().enumerate() {
            let th = image::imageops::thumbnail(img, cell - 4, cell - 4);
            image::imageops::overlay(&mut out, &th, ((i as u32 % cols) * cell) as i64, ((i as u32 / cols) * cell) as i64);
        }
        out.save(&sheet).unwrap();
        for (i, (n, _)) in previews.iter().enumerate() {
            eprintln!("sheet {i:>3}: {n}");
        }
    }
    let inputs: Vec<Vec<f32>> = previews.iter().map(|(_, i)| TopiqIaa::prepare(i)).collect();
    assert!(!inputs.is_empty());

    // ───────────── network parts: backbone and heads, share of the matrix products
    if want("split") {
        for (name, be, th) in [("Accelerate (native)", Backend::Native, 0usize), ("portable, 1 thread", Backend::Portable, 1), ("portable, 8 threads", Backend::Portable, 8)] {
            if be == Backend::Native && !cfg!(target_os = "macos") {
                continue;
            }
            let run = |x: &Vec<f32>| {
                linalg::with_backend(be, || {
                    let f = |g: &dyn Fn()| if th > 0 { linalg::with_threads(th, g) } else { g() };
                    let mut r = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
                    f(&|| {});
                    let t = Instant::now();
                    linalg::take_gemm_time();
                    linalg::measure_gemm(true);
                    let feats = if th > 0 { linalg::with_threads(th, || net.backbone(x)) } else { net.backbone(x) };
                    let tb = t.elapsed();
                    let t = Instant::now();
                    let _ = if th > 0 { linalg::with_threads(th, || net.heads(&feats)) } else { net.heads(&feats) };
                    let th_ = t.elapsed();
                    linalg::measure_gemm(false);
                    r.0 = tb;
                    r.1 = th_;
                    r.2 = linalg::take_gemm_time();
                    r
                })
            };
            pools::platform::set_priority(pools::platform::Priority::Utility);
            run(&inputs[0]);
            let reps = if th == 1 { 1 } else { 3 };
            let (mut b, mut h, mut g) = (0.0, 0.0, 0.0);
            for x in inputs.iter().cycle().skip(1).take(reps) {
                let r = run(x);
                b += ms(r.0);
                h += ms(r.1);
                g += ms(r.2);
            }
            let k = reps as f64;
            eprintln!("{name:<22} backbone {:>7.0} ms  heads {:>6.0} ms  total {:>7.0} ms  in matrix products {:>7.0} ms ({:.0} %)", b / k, h / k, (b + h) / k, g / k, 100.0 * g / (b + h));
        }
    }

    // ───────────── one photo, more threads (portable backend)
    if want("threads") {
        pools::platform::set_priority(pools::platform::Priority::Utility);
        for th in [1usize, 2, 4, 8] {
            linalg::with_backend(Backend::Portable, || linalg::with_threads(th, || net.distribution(&inputs[0])));
            let reps = 2;
            let t = Instant::now();
            for x in inputs.iter().skip(1).take(reps) {
                linalg::with_backend(Backend::Portable, || linalg::with_threads(th, || net.distribution(x)));
            }
            eprintln!("portable, one photo, {th} threads: {:.0} ms per photo", ms(t.elapsed()) / reps as f64);
        }
    }

    // ───────────── several photos at once: photos × threads each
    let sample: Vec<Vec<f32>> = inputs.iter().cycle().take(n_each).cloned().collect();
    if want("photos") {
        let mut reference: Option<Vec<f32>> = None;
        for (p, t) in [(1usize, 8usize), (2, 4), (4, 2), (8, 1), (1, 4), (2, 2), (4, 1), (2, 1), (1, 1)] {
            let (rate, peak, vals) = throughput(&net, &sample, p, t, Backend::Portable);
            eprintln!("portable, {p} photos × {t} threads: {:>6.0} ms per photo ({:.2} photos/s), peak memory {peak:.0} MB", 1000.0 / rate, rate);
            match &reference {
                None => reference = Some(vals),
                Some(r) => assert!(r.iter().zip(&vals).all(|(a, b)| a.to_bits() == b.to_bits()), "values depend on the parallelism"),
            }
        }
    }
    if want("native") && cfg!(target_os = "macos") {
        let mut reference: Option<Vec<f32>> = None;
        for p in [1usize, 2, 3, 4, 6, 8] {
            let (rate, peak, vals) = throughput(&net, &sample, p, 1, Backend::Native);
            eprintln!("Accelerate, {p} photos at once: {:>6.0} ms per photo ({:.2} photos/s), peak memory {peak:.0} MB", 1000.0 / rate, rate);
            match &reference {
                None => reference = Some(vals),
                Some(r) => assert!(r.iter().zip(&vals).all(|(a, b)| a.to_bits() == b.to_bits()), "values depend on the parallelism (Accelerate)"),
            }
        }
    }

    // ───────────── the graphics card: one photo after the other, and two workers (one prepares while the other
    // computes on the card)
    if want("card") {
        let Ok(dev) = pools::shared_gpu() else {
            eprintln!("no graphics card");
            return;
        };
        let rss = rss_mb();
        let t = Instant::now();
        let gpu = match library::aesthetic::topiq_gpu::TopiqGpu::new(&net) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("card path not usable: {e:?}");
                return;
            }
        };
        eprintln!("card {} ({:?}): built in {:.0} ms, {} MB on the card, resident {:.0} → {:.0} MB", dev.info.name, dev.info.backend, ms(t.elapsed()), gpu.bytes >> 20, rss, rss_mb());
        gpu.distribution(&inputs[0]).unwrap();
        let t = Instant::now();
        for x in &sample {
            gpu.distribution(x).unwrap();
        }
        eprintln!("card, one photo after the other: {:.0} ms per photo", ms(t.elapsed()) / sample.len() as f64);
        let imgs: Vec<&image::RgbImage> = previews.iter().map(|p| &p.1).cycle().take(sample.len()).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let t = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= imgs.len() {
                        break;
                    }
                    gpu.distribution(&TopiqIaa::prepare(imgs[i])).unwrap();
                });
            }
        });
        eprintln!("card, two workers (prepare + network): {:.0} ms per photo", ms(t.elapsed()) / sample.len() as f64);
    }
}
