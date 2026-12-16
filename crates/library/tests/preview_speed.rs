//! Measurement (not run by default): preview time per file through the real path (`library::preview::load`),
//! split into its parts for TIFF (structural check, ImageIO thumbnail, properties).
//!
//! `GRAINEO_PREVIEW_SPEED_DIR=<folder with copies> cargo test --release -p library --test preview_speed -- --ignored --nocapture`
//! Optional `GRAINEO_PREVIEW_SPEED_RUNS=<n>` (median of n runs, default 3), `GRAINEO_PREVIEW_SPEED_PARALLEL=<n>`
//! (additionally all files n at a time, wall time).

use std::path::PathBuf;
use std::time::Instant;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn files() -> Option<Vec<PathBuf>> {
    let dir = std::env::var("GRAINEO_PREVIEW_SPEED_DIR").ok()?;
    let mut f: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    f.sort();
    Some(f)
}

fn format(p: &std::path::Path) -> &'static str {
    library::format_from_extension(&p.to_string_lossy()).unwrap_or("JPG")
}

#[test]
#[ignore]
fn preview_speed() {
    let Some(files) = files() else { return };
    let runs: usize = std::env::var("GRAINEO_PREVIEW_SPEED_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    println!("{:<28} {:>7} {:>9} {:>9} {:>8} {:>8} {:>8}", "file", "MB", "load 512", "load 2560", "check", "thumb512", "props");
    for p in &files {
        let f = format(p);
        let mb = std::fs::metadata(p).map(|m| m.len() as f64 / 1e6).unwrap_or(0.0);
        let time = |g: &dyn Fn()| median((0..runs).map(|_| {
            let t = Instant::now();
            g();
            t.elapsed().as_secs_f64() * 1000.0
        }).collect());
        let small = time(&|| { library::preview::load(p, f, 512).expect("preview"); });
        let large = time(&|| { library::preview::load(p, f, 2560).expect("preview"); });
        let check = time(&|| { let _ = library::tiff_check::check(p); });
        let thumb = time(&|| { library::imageio::thumb(p, 512, false); });
        let props = time(&|| { library::imageio::properties(p); });
        println!("{:<28} {mb:>7.1} {small:>9.0} {large:>9.0} {check:>8.1} {thumb:>8.0} {props:>8.1}", p.file_name().unwrap().to_string_lossy());
    }
    if let Some(n) = std::env::var("GRAINEO_PREVIEW_SPEED_PARALLEL").ok().and_then(|v| v.parse::<usize>().ok()) {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let t = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..n {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(p) = files.get(i) else { break };
                    library::preview::load(p, format(p), 512).expect("preview");
                });
            }
        });
        println!("parallel {n}: {} files at 512 in {:.0} ms", files.len(), t.elapsed().as_secs_f64() * 1000.0);
    }
}

#[test]
#[ignore]
fn tiff_crate_speed() {
    let Some(files) = files() else { return };
    for p in files.iter().filter(|p| p.extension().is_some_and(|e| e == "tif")) {
        let t = Instant::now();
        let mut d = tiff::decoder::Decoder::new(std::io::BufReader::new(std::fs::File::open(p).unwrap())).unwrap().with_limits(tiff::decoder::Limits::unlimited());
        let n = match d.get_chunk_type() { tiff::decoder::ChunkType::Strip => d.strip_count().unwrap(), _ => d.tile_count().unwrap() };
        let _ = d.read_image().unwrap();
        let serial = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        let next = std::sync::atomic::AtomicU32::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let mut d = tiff::decoder::Decoder::new(std::io::BufReader::new(std::fs::File::open(p).unwrap())).unwrap().with_limits(tiff::decoder::Limits::unlimited());
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= n { break }
                        let _ = d.read_chunk(i).unwrap();
                    }
                });
            }
        });
        let par = t.elapsed().as_secs_f64() * 1000.0;
        println!("{:<28} chunks {n:>6} serial {serial:>6.0} ms  4 threads {par:>6.0} ms", p.file_name().unwrap().to_string_lossy());
    }
}

fn lab(p: [u8; 3]) -> [f64; 3] {
    let lin = |c: u8| {
        let c = c as f64 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(p[0]), lin(p[1]), lin(p[2]));
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    [116.0 * f(y) - 16.0, 500.0 * (f(x) - f(y)), 200.0 * (f(y) - f(z))]
}

/// CIEDE2000.
fn de00(a: [f64; 3], b: [f64; 3]) -> f64 {
    use std::f64::consts::PI;
    let (l1, a1, b1) = (a[0], a[1], a[2]);
    let (l2, a2, b2) = (b[0], b[1], b[2]);
    let c1 = (a1 * a1 + b1 * b1).sqrt();
    let c2 = (a2 * a2 + b2 * b2).sqrt();
    let cm = (c1 + c2) / 2.0;
    let g = 0.5 * (1.0 - (cm.powi(7) / (cm.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = ((a1p * a1p + b1 * b1).sqrt(), (a2p * a2p + b2 * b2).sqrt());
    let h = |b: f64, a: f64| {
        let h = b.atan2(a);
        if h < 0.0 { h + 2.0 * PI } else { h }
    };
    let (h1p, h2p) = (h(b1, a1p), h(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let mut dh = h2p - h1p;
    if c1p * c2p != 0.0 {
        if dh > PI {
            dh -= 2.0 * PI
        } else if dh < -PI {
            dh += 2.0 * PI
        }
    } else {
        dh = 0.0;
    }
    let dhh = 2.0 * (c1p * c2p).sqrt() * (dh / 2.0).sin();
    let lm = (l1 + l2) / 2.0;
    let cmp = (c1p + c2p) / 2.0;
    let mut hm = h1p + h2p;
    if c1p * c2p != 0.0 {
        if (h1p - h2p).abs() > PI {
            hm += if hm < 2.0 * PI { 2.0 * PI } else { -2.0 * PI }
        }
        hm /= 2.0;
    }
    let t = 1.0 - 0.17 * (hm - PI / 6.0).cos() + 0.24 * (2.0 * hm).cos() + 0.32 * (3.0 * hm + PI / 30.0).cos() - 0.20 * (4.0 * hm - 63.0 * PI / 180.0).cos();
    let dtheta = 30.0 * (-((hm * 180.0 / PI - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cmp.powi(7) / (cmp.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lm - 50.0).powi(2) / (20.0 + (lm - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cmp;
    let sh = 1.0 + 0.015 * cmp * t;
    let rt = -(2.0 * dtheta * PI / 180.0).sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dhh / sh).powi(2) + rt * (dc / sc) * (dhh / sh)).sqrt()
}

/// The grid preview made from the large level (one read for both levels) against the grid preview decoded directly:
/// ΔE00 per pixel (mean, p99, max) and the time of both ways, on the TIFFs of the folder.
#[test]
#[ignore]
fn small_from_large() {
    let Some(files) = files() else { return };
    for p in files.iter().filter(|p| format(p) == "TIFF") {
        let t = Instant::now();
        let (direct, _) = library::preview::load(p, "TIFF", 512).unwrap();
        let (large, _) = library::preview::load(p, "TIFF", 2560).unwrap();
        let two_reads = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        let (large, _) = library::preview::load(p, "TIFF", 2560).map(|(l, m)| (l, m)).unwrap_or((large, Default::default()));
        let derived = library::preview::downscale(large, 512);
        let one_read = t.elapsed().as_secs_f64() * 1000.0;
        // the edges may round differently by one pixel: compared over the common area
        let (w, h) = (direct.width().min(derived.width()), direct.height().min(derived.height()));
        assert!(direct.width().abs_diff(derived.width()) <= 1 && direct.height().abs_diff(derived.height()) <= 1, "{}", p.display());
        let mut d: Vec<f64> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| de00(lab(direct.get_pixel(x, y).0), lab(derived.get_pixel(x, y).0))).collect();
        d.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mean = d.iter().sum::<f64>() / d.len() as f64;
        // the same over 4×4 blocks (colour and tone, without the resampling filter's edge differences)
        let block = |img: &image::RgbImage, bx: u32, by: u32| {
            let mut s = [0u32; 3];
            for y in by * 4..by * 4 + 4 {
                for x in bx * 4..bx * 4 + 4 {
                    let p = img.get_pixel(x, y).0;
                    (0..3).for_each(|c| s[c] += p[c] as u32);
                }
            }
            s.map(|v| ((v + 8) / 16) as u8)
        };
        let mut b: Vec<f64> = (0..h / 4).flat_map(|y| (0..w / 4).map(move |x| (x, y))).map(|(x, y)| de00(lab(block(&direct, x, y)), lab(block(&derived, x, y)))).collect();
        b.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "{:<28} two reads {two_reads:>6.0} ms  one read {one_read:>6.0} ms  ΔE00 pixel mean {mean:.3} p99 {:.3} max {:.2}  4×4 p99 {:.3} max {:.2}",
            p.file_name().unwrap().to_string_lossy(),
            d[d.len() * 99 / 100],
            d[d.len() - 1],
            b[b.len() * 99 / 100],
            b[b.len() - 1]
        );
    }
}
