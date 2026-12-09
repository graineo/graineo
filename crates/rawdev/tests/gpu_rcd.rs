//! RCD (Bayer) on the GPU against the CPU (reference), per stage and end to end.
//! `GRAINEO_TEST_BAYER="<file>;<file>…" cargo test -p rawdev --release --test gpu_rcd -- --ignored --nocapture --test-threads 1`
//! `GRAINEO_RCD_CROPS=<folder>`: also writes 1:1 and 3× crops (CPU, GPU, difference ×50) of the sharpest and the
//! darkest flat area as JPEG.

use std::time::Instant;

fn lab_from_srgb16(p: [u16; 3]) -> [f32; 3] {
    let lin = |v: u16| {
        let c = v as f32 / 65535.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(p[0]), lin(p[1]), lin(p[2]));
    let x = 0.4124564 * r + 0.3575761 * g + 0.1804375 * b;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = 0.0193339 * r + 0.1191920 * g + 0.9503041 * b;
    let w = [0.95047, 1.0, 1.08883];
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x / w[0]), f(y / w[1]), f(z / w[2]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

pub fn de2000(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (l1, a1, b1) = (a[0] as f64, a[1] as f64, a[2] as f64);
    let (l2, a2, b2) = (b[0] as f64, b[1] as f64, b[2] as f64);
    let c1 = (a1 * a1 + b1 * b1).sqrt();
    let c2 = (a2 * a2 + b2 * b2).sqrt();
    let cm = (c1 + c2) / 2.0;
    let g = 0.5 * (1.0 - (cm.powi(7) / (cm.powi(7) + 25f64.powi(7))).sqrt());
    let a1p = (1.0 + g) * a1;
    let a2p = (1.0 + g) * a2;
    let c1p = (a1p * a1p + b1 * b1).sqrt();
    let c2p = (a2p * a2p + b2 * b2).sqrt();
    let hp = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            let h = b.atan2(a).to_degrees();
            if h < 0.0 {
                h + 360.0
            } else {
                h
            }
        }
    };
    let h1p = hp(b1, a1p);
    let h2p = hp(b2, a2p);
    let dlp = l2 - l1;
    let dcp = c2p - c1p;
    let dhp = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let dhp_big = 2.0 * (c1p * c2p).sqrt() * (dhp.to_radians() / 2.0).sin();
    let lpm = (l1 + l2) / 2.0;
    let cpm = (c1p + c2p) / 2.0;
    let hpm = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (hpm - 30.0).to_radians().cos() + 0.24 * (2.0 * hpm).to_radians().cos() + 0.32 * (3.0 * hpm + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hpm - 63.0).to_radians().cos();
    let dtheta = 30.0 * (-((hpm - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cpm.powi(7) / (cpm.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lpm - 50.0).powi(2) / (20.0 + (lpm - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cpm;
    let sh = 1.0 + 0.015 * cpm * t;
    let rt = -(2.0 * dtheta.to_radians()).sin() * rc;
    let v = (dlp / sl).powi(2) + (dcp / sc).powi(2) + (dhp_big / sh).powi(2) + rt * (dcp / sc) * (dhp_big / sh);
    v.max(0.0).sqrt() as f32
}


fn files() -> Vec<std::path::PathBuf> {
    std::env::var("GRAINEO_TEST_BAYER").map(|v| v.split(';').filter(|s| !s.is_empty()).map(Into::into).collect()).unwrap_or_default()
}

fn pct(v: &mut [f32], q: f64) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * q) as usize]
}

struct Stats {
    p99: f32,
    max: f32,
    edge_p99: f32,
    dark_p99: f32,
}

/// ΔE00 between two demosaiced images (camera RGB, displayed as linear sRGB with exposure `k`), in total, at edges
/// (strongest 5 % of the local green gradient) and in dark flat areas (L < 25, weakest 50 % gradient).
fn stats(a: &[[f32; 3]], b: &[[f32; 3]], w: usize, h: usize, k: f32) -> (Stats, Vec<f32>, Vec<f32>) {
    let enc = |p: [f32; 3]| p.map(|v| (raw::srgb_oetf((v * k).clamp(0.0, 1.0)) * 65535.0 + 0.5) as u16);
    let de: Vec<f32> = (0..w * h).map(|i| de2000(lab_from_srgb16(enc(a[i])), lab_from_srgb16(enc(b[i])))).collect();
    let grad: Vec<f32> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            if x == 0 || y == 0 || x + 1 >= w || y + 1 >= h {
                return 0.0;
            }
            ((a[i + 1][1] - a[i - 1][1]).abs() + (a[i + w][1] - a[i - w][1]).abs()) * k
        })
        .collect();
    let mut g = grad.clone();
    let g95 = pct(&mut g, 0.95);
    let g50 = pct(&mut g, 0.50);
    let mut all = de.clone();
    let mut edge: Vec<f32> = (0..w * h).filter(|&i| grad[i] >= g95).map(|i| de[i]).collect();
    let mut dark: Vec<f32> = (0..w * h).filter(|&i| grad[i] <= g50 && lab_from_srgb16(enc(a[i]))[0] < 25.0).map(|i| de[i]).collect();
    let max = all.iter().cloned().fold(0.0, f32::max);
    (Stats { p99: pct(&mut all, 0.99), max, edge_p99: pct(&mut edge, 0.99), dark_p99: pct(&mut dark, 0.99) }, de, grad)
}

fn write_crop(path: &std::path::Path, img: &[[f32; 3]], w: usize, cx: usize, cy: usize, size: usize, zoom: usize, k: f32) {
    let s = size * zoom;
    let mut buf = image::RgbImage::new(s as u32, s as u32);
    for y in 0..s {
        for x in 0..s {
            let p = img[(cy + y / zoom) * w + cx + x / zoom];
            let v = p.map(|v| (raw::srgb_oetf((v * k).clamp(0.0, 1.0)) * 255.0 + 0.5) as u8);
            buf.put_pixel(x as u32, y as u32, image::Rgb(v));
        }
    }
    buf.save_with_format(path, image::ImageFormat::Jpeg).unwrap();
}

#[test]
#[ignore]
fn rcd_gpu_vs_cpu() {
    if rawdev::gpu::gpu_for_test().is_none() {
        println!("no GPU");
        return;
    }
    let crops = std::env::var("GRAINEO_RCD_CROPS").ok().map(std::path::PathBuf::from);
    for p in files() {
        let f = raw::RawFile::open(&p).unwrap();
        let b = f.base_mosaic(false).unwrap();
        let m = b.mosaic.expect("Bayer mosaic");
        assert_eq!(m.sensor, raw::Sensor::Bayer, "{}", p.display());
        let (w, h) = (m.w, m.h);
        let p2u = [[m.pat[0][0] as usize, m.pat[0][1] as usize], [m.pat[1][0] as usize, m.pat[1][1] as usize]];
        let p2 = [[m.pat[0][0], m.pat[0][1]], [m.pat[1][0], m.pat[1][1]]];
        let mut tc = Vec::new();
        let mut cpu = Vec::new();
        for _ in 0..3 {
            let t = Instant::now();
            cpu = raw::rcd::demosaic(&m.norm, w, h, p2u).unwrap();
            tc.push(t.elapsed().as_millis());
        }
        let mut tg = Vec::new();
        let mut gpu = None;
        for _ in 0..4 {
            let t = Instant::now();
            gpu = rawdev::gpu::rcd::rcd(&m.norm, w, h, p2);
            tg.push(t.elapsed().as_millis());
        }
        let gpu = gpu.expect("GPU result");
        // compare what the photo shows (the crop; outside lie masked sensor areas)
        let r = m.crop;
        let cut = |v: &[[f32; 3]]| -> Vec<[f32; 3]> { (r.y..r.y + r.h).flat_map(|y| v[y * w + r.x..y * w + r.x + r.w].to_vec()).collect() };
        let (cpu, gpu) = (cut(&cpu), cut(&gpu));
        let (ox, oy) = (r.x, r.y);
        let (w, h) = (r.w, r.h);
        // exposure: mean green to 0.18
        let mean_g = cpu.iter().map(|p| p[1].max(0.0) as f64).sum::<f64>() / (w * h) as f64;
        let k = (0.18 / mean_g.max(1e-6)) as f32;
        let (s, de, grad) = stats(&cpu, &gpu, w, h, k);
        let maxabs = cpu.iter().zip(&gpu).map(|(a, b)| (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max)).fold(0.0, f32::max);
        println!(
            "{}: {w}×{h} ({:.1} MP)  CPU RCD {tc:?} ms, GPU RCD incl. up/readback {tg:?} ms  ΔE00 p99 {:.4} max {:.3} | edges p99 {:.4} | dark flat p99 {:.4} | largest |Δ| {:.2e}",
            p.file_name().unwrap().to_string_lossy(),
            (w * h) as f64 / 1e6,
            s.p99,
            s.max,
            s.edge_p99,
            s.dark_p99,
            maxabs
        );
        // where the largest deviations are: the CPU tiles (176 px step) read a few direction values at their seams as 0
        let mut idx: Vec<usize> = (0..w * h).collect();
        idx.sort_by(|&a, &b| de[b].partial_cmp(&de[a]).unwrap());
        let seam = |v: usize| (v % 176) < 16 || (v % 176) >= 176 - 6;
        let top: Vec<usize> = idx.iter().take_while(|&&i| de[i] > 0.1).cloned().collect();
        let at_seam = top.iter().filter(|&&i| seam(i % w + ox) || seam(i / w + oy)).count();
        let off_seam_max = idx.iter().find(|&&i| !(seam(i % w + ox) || seam(i / w + oy))).map(|&i| de[i]).unwrap_or(0.0);
        println!("  largest ΔE00 away from the CPU tile seams: {off_seam_max:.3}");
        println!("  pixels with ΔE00 > 0.1: {} ({} at CPU tile seams), largest at {},{} (sensor)", top.len(), at_seam, idx[0] % w + ox, idx[0] / w + oy);
        if std::env::var_os("GRAINEO_RCD_DEBUG").is_some() {
            let i = idx[0];
            let (x, y) = (i % w + ox, i / w + oy);
            println!("  cpu {:?} gpu {:?} pat {:?}", cpu[i], gpu[i], p2);
            for yy in y - 3..=y + 3 {
                let row: Vec<String> = (x - 3..=x + 3).map(|xx| format!("{:.5}", m.norm[yy * m.w + xx])).collect();
                println!("   {}", row.join(" "));
            }
        }
        if let Some(dir) = &crops {
            std::fs::create_dir_all(dir).unwrap();
            let stem = p.file_stem().unwrap().to_string_lossy().to_string();
            let size = 256;
            // sharpest window (sum of the gradient on a coarse grid) and darkest flat window
            let mut best = (0usize, 0usize, f32::MIN);
            let mut darkest = (0usize, 0usize, f32::MAX);
            for cy in (16..h - size - 16).step_by(size / 2) {
                for cx in (16..w - size - 16).step_by(size / 2) {
                    let (mut gs, mut ls) = (0f32, 0f32);
                    for y in (cy..cy + size).step_by(4) {
                        for x in (cx..cx + size).step_by(4) {
                            gs += grad[y * w + x];
                            ls += cpu[y * w + x][1].max(0.0) * k + grad[y * w + x] * 4.0;
                        }
                    }
                    if gs > best.2 {
                        best = (cx, cy, gs);
                    }
                    if ls < darkest.2 {
                        darkest = (cx, cy, ls);
                    }
                }
            }
            let diff: Vec<[f32; 3]> = cpu.iter().zip(&gpu).map(|(a, b)| [0, 1, 2].map(|c| ((a[c] - b[c]).abs() * 50.0 * k).min(1.0) / k)).collect();
            for (tag, (cx, cy, _)) in [("edge", best), ("dark", darkest)] {
                let kk = if tag == "dark" { k * 8.0 } else { k };
                write_crop(&dir.join(format!("{stem}-{tag}-1x-cpu.jpg")), &cpu, w, cx, cy, size, 1, kk);
                write_crop(&dir.join(format!("{stem}-{tag}-1x-gpu.jpg")), &gpu, w, cx, cy, size, 1, kk);
                write_crop(&dir.join(format!("{stem}-{tag}-3x-cpu.jpg")), &cpu, w, cx + size / 3, cy + size / 3, size / 3, 3, kk);
                write_crop(&dir.join(format!("{stem}-{tag}-3x-gpu.jpg")), &gpu, w, cx + size / 3, cy + size / 3, size / 3, 3, kk);
                write_crop(&dir.join(format!("{stem}-{tag}-diff50.jpg")), &diff, w, cx, cy, size, 1, k);
                let mut d: Vec<f32> = (cy..cy + size).flat_map(|y| (cx..cx + size).map(move |x| y * w + x)).map(|i| de[i]).collect();
                println!("  crop {tag} at {cx},{cy}: ΔE00 p99 {:.4}, max {:.3}", pct(&mut d, 0.99), d.iter().cloned().fold(0.0, f32::max));
            }
        }
        // (at the CPU tile seams the CPU reads a few direction values as 0, the GPU has the real ones: not a GPU error)
        assert!(s.p99 < 0.1 && off_seam_max < 1.0, "{}: GPU RCD deviates (p99 {}, max {off_seam_max})", p.display(), s.p99);
    }
}

/// First full image end to end (`render_full` on a freshly opened photo, default settings): mosaic path on the GPU
/// against the previous path (CPU RCD, then GPU detail/output) and against the CPU alone.
#[test]
#[ignore]
fn rcd_first_full_image() {
    if rawdev::gpu::gpu_for_test().is_none() {
        return;
    }
    let s = develop::Settings::default();
    let runs: usize = std::env::var("GRAINEO_BENCH_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    for p in files() {
        let first = |label: &str| -> develop::Rgb16 {
            let mut z = Vec::new();
            let mut img = None;
            for _ in 0..runs + 1 {
                let doc = rawdev::RawDoc::open(&p, &|| true).unwrap().unwrap();
                let t = Instant::now();
                img = Some(doc.render_full(&s).unwrap());
                z.push(t.elapsed().as_millis());
            }
            let mut m: Vec<u128> = z[1..].to_vec();
            m.sort();
            println!("  {label}: first full image min {} ms, median {} ms (runs {z:?})", m[0], m[m.len() / 2]);
            img.unwrap()
        };
        println!("{}", p.file_name().unwrap().to_string_lossy());
        let a = first("GPU mosaic path (RCD on the GPU)");
        unsafe { std::env::set_var("GRAINEO_GPU_DEMOSAIC", "0") };
        let b = first("before: CPU RCD + GPU detail/output");
        unsafe { std::env::remove_var("GRAINEO_GPU_DEMOSAIC") };
        pools::set_gpu_allowed(false);
        let c = first("CPU only (reference)");
        pools::set_gpu_allowed(true);
        for (name, x, y) in [("GPU path vs. before", &a, &b), ("GPU path vs. CPU", &a, &c)] {
            let n = x.width * x.height;
            let mut d: Vec<f32> = (0..n)
                .map(|i| de2000(lab_from_srgb16([x.data[3 * i], x.data[3 * i + 1], x.data[3 * i + 2]]), lab_from_srgb16([y.data[3 * i], y.data[3 * i + 1], y.data[3 * i + 2]])))
                .collect();
            let max = d.iter().cloned().fold(0.0, f32::max);
            println!("  ΔE00 {name}: p99 {:.4}, max {:.3}", pct(&mut d, 0.99), max);
        }
    }
}
